"""Run as root on a disposable Debian test machine with fresh ag-stage-v1 state.
Requires both brokers, test databases, Docker, Nginx and an active inventory timer.
Changes real services, runs container workloads, and leaves staging login policy changed.
"""
import sys,pathlib,time,subprocess,secrets
if not __debug__: raise RuntimeError('assertions required')
import live
root=pathlib.Path('/run/ag-stage-v1')
live.base='http://127.0.0.1:18289'
if root.resolve()!=root or not (root/'panel.sqlite3').is_file() or (root/'backups').is_symlink():
 raise RuntimeError('expected isolated staging state')
pw=(root/'initial_admin_password').read_text().strip()
token=live.login(pw)['token']
def api(url,data=None,status=200):
 return live.check('/'+url,token,'POST' if data!=None else 'GET',data,status)
def op(engine,action,status=200,**args):
 return api('operations',dict(engine=engine,action=action,**args),status)
def wait(job):
 for _ in range(60):
  row=api('tasks/'+str(job['task_id']))
  if row['stage'] not in ('running','queued'):return row
  time.sleep(.6)
 raise RuntimeError('job timed out')
def run(*cmd):return subprocess.check_output(cmd,text=True).strip()

if api('security')['viewers'] or api('security')['sessions']!=1 or list((root/'backups').glob('*')):
 raise RuntimeError('use fresh staging state')

import urllib.request
op('app','install',400,image='other:latest',name='test')
for app,image in [('nginx','nginx:alpine'),('redis','redis:7-alpine')]:
 name='agqa'+secrets.token_hex(4)
 vol=app+'_'+name
 for reuse in (False,True):
  j=op('app','install',name=name,image=image,volume=vol if reuse else None,port=8080 if app=='nginx' else None)
  r=wait(j)
  assert r['stage']=='done',r
  c=next(c for c in op('docker','list')['containers'] if c['name']=='agc-'+name)
  assert c['app']==vol and c['state']=='running'
  cid=c['id']
  if app=='nginx':
   if not reuse:run('docker','exec',cid,'sh','-c','echo persisted >/usr/share/nginx/html/index.html')
   assert urllib.request.urlopen('http://127.0.0.1:8080',timeout=4).read().strip()==b'persisted'
  else:
   if not reuse:
    run('docker','exec',cid,'redis-cli','SET','item','42')
    run('docker','exec',cid,'redis-cli','SAVE')
   assert run('docker','exec',cid,'redis-cli','GET','item')=='42'
  op('docker','stop',id=cid)
  op('docker','remove',id=cid)
 op('volume','remove',name=vol)
 print('PASS',app,'install, data readback, uninstall, reuse and cleanup')

def service(unit='',operation='list',status=200):
 return api('services',dict(unit=unit,operation=operation),status)
timer='armguard-inventory.timer'
units=service()['list']
assert len(units)==7 and next(u for u in units if u['unit']==timer)['active']=='active'
for unit in ['ssh.service','docker.service','armguard-v1.service','*.service']:
 service(unit,'stop',403)
try:
 for operation in ['stop','start','restart']:
  state=next(u for u in service(timer,operation)['list'] if u['unit']==timer)
  assert state['active']==('inactive' if operation=='stop' else 'active'),state
finally:
 subprocess.run(['systemctl','start',timer],check=True)
service('armguard-inventory.service','start')
service('nginx.service','reload')
print('PASS fixed units, stop/start/restart inventory timer, collection, nginx reload, protected units')

import sqlite3,re,hashlib
db=sqlite3.connect('file:/run/ag-stage-v1/panel.sqlite3?mode=ro',uri=True)
def change(action,**args):
 return api('schedules',dict(action=action,**args))['id']
def exercise(engine,n):
 def files():
  if engine=='panel':return set((root/'backups').glob('*.sqlite3'))
  if engine=='sqlite':return set((root/'databases/backups'/n).glob('*.db'))
  return set(pathlib.Path('/var/lib/armguard-ops/backups',engine,n).glob('*.dump'))
 if engine=='panel': assert wait(api('settings/backup/create',{}))['stage']=='done'
 elif engine=='sqlite':
  api('databases',dict(db_name=n))
  api('databases/'+n+'/backup',{})
 else:
  assert wait(op(engine,'backup',name=n))['stage']=='done'
 manual=files()
 assert len(manual)==1
 sid=change('create',engine=engine,name=n,minutes=240,keep=0,retries=0)
 assert sid
 try:
  for seq in range(3):
   if seq==2:change('edit',id=sid,minutes=240,keep=1,retries=0)
   before=files()
   change('run',id=sid)
   for _ in range(90):
    rows=db.execute('SELECT stage,detail FROM jobs WHERE kind=? ORDER BY id DESC',('schedule_'+str(sid),)).fetchall()
    if len(rows)==seq+1 and rows[0][0]!='running':break
    time.sleep(.3)
   assert rows[0][0]=='done',rows
   after=files()
   assert manual<=after and len(after)==[2,3,2][seq] and len(after-before)==1,(engine,len(after),rows)
   if engine in ['mysql','postgres']:
    for f in after:assert f.with_suffix('.sha256').read_text()==hashlib.sha256(f.read_bytes()).hexdigest()
  print('PASS',engine,'keep all -> keep 1; manual preserved, 2 scheduled copies pruned')
 finally:change('remove',id=sid)
api('schedules',dict(action='create',engine='panel',keep=-1),400)
op('mysql','prune',403,name='orders',id='a'*64)
exercise('panel','')
exercise('sqlite','retention')
for engine in ('mysql','postgres'):
 n='aq'+secrets.token_hex(6)
 op(engine,'create',name=n)
 try:exercise(engine,n)
 finally:
  assert re.fullmatch('aq[0-9a-f]{12}',n)
  q='DROP DATABASE ag_'+n
  if engine=='mysql':run('docker','exec','ag-engine-mysql','mysql','--defaults-extra-file=/run/secrets/client.cnf','-e',q)
  else:run('docker','exec','-u','postgres','ag-engine-postgres','psql','-XAtc',q)
  folder=pathlib.Path('/var/lib/armguard-ops/backups',engine,n)
  if folder.exists():
   assert folder.resolve()==folder
   for p in folder.iterdir():
    assert re.fullmatch('[0-9a-f]{64}[.](dump|sha256)',p.name)
    p.unlink()
   folder.rmdir()
assert db.execute("SELECT count(*) FROM audit WHERE action='backup_prune' AND status='success'").fetchone()[0]==8
print('PASS internal-only cleanup and audit')

policy=dict(action='policy',ttl_minutes=15,max_failures=3,lock_minutes=2,single_session=True)
assert api('security')['ttl_minutes']==60
viewer=dict(username='readqa',password=secrets.token_urlsafe(24))
api('users/readonly',viewer)
view=live.login(viewer['password'],viewer['username'])['token']
live.check('/security',view,expected=403)
live.check('/security',view,'POST',policy,403)
live.check('/services',view,'POST',dict(unit='',operation='list'),403)
live.check('/operations',view,'POST',dict(engine='app',action='install',image='redis:7-alpine',name='readonlytest'),403)
api('security',dict(action='viewer',username='admin',enabled=False),400)
api('security',dict(action='viewer',username='readqa',enabled=False))
live.check('/auth/user-info',view,expected=401)
live.login(viewer['password'],'readqa',401)
api('security',dict(action='viewer',username='readqa',enabled=True))
second=live.login(pw)['token']
assert api('security')['sessions']==2
api('security',dict(action='revoke'))
live.check('/auth/user-info',second,expected=401)
api('security',dict(policy,ttl_minutes=1),400)
api('security',policy)
assert api('security')['expires']<=time.time()+901
new=live.login(pw)
assert new['expires_in']==900
live.check('/auth/user-info',token,expected=401)
token=new['token']
for _ in range(3):live.login('incorrect','readqa',401)
live.login(viewer['password'],'readqa',429)
info=api('security')
assert info['single_session'] and info['viewers'][0]['locked_until']>time.time()+110
print('PASS admin-only APIs, viewer disable & revocation, session cap, single login, 3 failures and 2 minute lock')
