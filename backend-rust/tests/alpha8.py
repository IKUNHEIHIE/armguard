"""Integration suite for an isolated AWS test host only.
Uses real Docker, database engines, Nginx, temporary accounts and a disposable
cross-host vault. Run with sudo python3 -B tests/alpha8.py on fresh staging.
"""
import sys,pathlib,time,subprocess,secrets
if not __debug__: raise RuntimeError('enable assertions')
import live
root=pathlib.Path('/run/ag-stage-v1')
live.base='http://127.0.0.1:18289'
assert root.resolve()==root and (root/'panel.sqlite3').is_file()
assert pathlib.Path('/run/ag8-vault.conf').is_file()
pw=(root/'initial_admin_password').read_text().strip()
token=live.login(pw)['token']
def api(url,data=None,status=200):
 return live.check('/'+url,token,'POST' if data!=None else 'GET',data,status)
def op(engine,action,status=200,**args):
 return api('operations',dict(engine=engine,action=action,**args),status)
def wait(job):
 for _ in range(480):
  row=api('tasks/'+str(job['task_id']))
  if row['stage'] not in ('running','queued'):return row
  time.sleep(.6)
 raise RuntimeError('job timed out')
def run(*cmd):return subprocess.check_output(cmd,text=True).strip()

assert api('security')['sessions']==1 and not api('schedules')['list'] and not api('security')['totp']

import urllib.request
for kind in ['wordpress','gitea','kuma','openlist']:
 n='qa'+secrets.token_hex(4)
 def action(a,**args):return op('stack',a,name=n,**args)
 def state():return next(x for x in op('docker','list')['stacks'] if x['name']==n)
 def read():
  for t in range(50):
   try:
    with urllib.request.urlopen('http://127.0.0.1:8082/',timeout=4) as response:
     body=response.read()
     if response.status==200 and len(body)>100: return len(body)
   except OSError:pass
   time.sleep(1)
  raise RuntimeError('web service failed to become ready')
 print('testing',kind,n)
 res=wait(action('install',target=kind,port=8082))
 try:
  assert res['stage']=='done',res
  row=state()
  assert row['active']==row['total'] and 'password' not in str(row).lower()
  size=read()
  volume='ags-'+n+'_data'
  vol=run('docker','volume','inspect','--format','{{.Mountpoint}}',volume)
  mark=pathlib.Path(vol)/'.qa'
  mark.write_text(n)
  if kind=='wordpress':
   assert not run('docker','port','ags-'+n+'-db-1')
  action('stop')
  action('remove')
  assert state()['present']==0
  action('start')
  assert read()>100 and mark.read_text()==n
  print('PASS',kind,size,'bytes, stop, preserve, re-create and read')
 finally:
  action('stop')
  action('remove')
  action('purge')
  assert not run('docker','volume','ls','-q','--filter','name=ags-'+n)

import urllib.request
n='agqa'+secrets.token_hex(4)
domain=n+'.invalid'
res=wait(op('app','install',image='nginx:alpine',port=8080,name=n))
assert res['stage']=='done'
cid=next(c['id'] for c in op('docker','list')['containers'] if c['name']=='agc-'+n)
def site(action,**args):return api('websites',dict(action=action,domain=domain,**args))
try:
 run('docker','exec',cid,'sh','-c','echo '+n+' > /usr/share/nginx/html/index.html')
 site('create',port=8080)
 try:
  req=urllib.request.Request('http://127.0.0.1/',headers={'Host':domain})
  for tick in range(30):
   with urllib.request.urlopen(req,timeout=10) as r:
    if r.read().strip()==n.encode(): break
   time.sleep(.25)
  else:raise RuntimeError('proxy not ready')
  print('PASS private application -> managed Nginx virtual host -> HTTP')
 finally:
  row=next(x for x in api('websites')['list'] if x['domain']==domain)
  site('remove',revision=row['revision'],enabled=False)
finally:
 op('docker','stop',id=cid)
 op('docker','remove',id=cid)
 op('volume','remove',name='nginx_'+n)

import hashlib,sqlite3,re
db=sqlite3.connect('file:/run/ag-stage-v1/panel.sqlite3?mode=ro',uri=True)
assert api('schedules')['vault']
for engine in ('panel','sqlite','mysql','postgres'):
 n='' if engine=='panel' else 'aq'+secrets.token_hex(6)
 if engine=='sqlite':api('databases',dict(db_name=n))
 if engine in ('mysql','postgres'):op(engine,'create',name=n)
 try:
  sid=api('schedules',dict(action='create',engine=engine,name=n,keep=1,offsite=True,minutes=240,retries=0))['id']
  try:
   api('schedules',dict(action='run',id=sid))
   for _ in range(300):
    row=db.execute("SELECT stage,detail FROM jobs WHERE kind=? ORDER BY id DESC LIMIT 1",('schedule_'+str(sid),)).fetchone()
    if row and row[0]!='running':break
    time.sleep(.5)
   assert row[0]=='done',row
   item=next(c for c in api('vault')['list'] if c['engine']==engine and c['name']==(n or 'panel'))
   key=api('vault',{k:item[k] for k in ('engine','name','id')})['id']
   if engine=='panel':file=root/'backups'/key
   elif engine=='sqlite':file=root/'databases/backups'/n/key
   else:file=pathlib.Path('/var/lib/armguard-ops/backups',engine,n,key+'.dump')
   assert hashlib.sha256(file.read_bytes()).hexdigest()==item['id']
   print('PASS',engine,'encrypted upload, list, restore and SHA-256')
  finally:api('schedules',dict(action='remove',id=sid))
 finally:
  if engine in ('mysql','postgres'):
   assert re.fullmatch('aq[0-9a-f]{12}',n)
   q='DROP DATABASE ag_'+n
   if engine=='mysql':run('docker','exec','ag-engine-mysql','mysql','--defaults-extra-file=/run/secrets/client.cnf','-e',q)
   else:run('docker','exec','-u','postgres','ag-engine-postgres','psql','-XAtc',q)
   folder=pathlib.Path('/var/lib/armguard-ops/backups',engine,n)
   if folder.exists():
    assert folder.resolve()==folder
    for f in folder.iterdir():
     assert re.fullmatch('[0-9a-f]{64}[.](dump|sha256)',f.name)
     f.unlink()
    folder.rmdir()

import sqlite3
db=sqlite3.connect('file:/run/ag-stage-v1/panel.sqlite3?mode=ro',uri=True)
sid=api('schedules',dict(action='create',engine='panel',keep=1,offsite=True,minutes=240,retries=0))['id']
def one():
 api('schedules',dict(action='run',id=sid))
 for k in range(160):
  row=db.execute('select stage,detail from jobs where kind=? order by id desc limit 1',('schedule_'+str(sid),)).fetchone()
  if k>2 and row and row[0] in ('done','failed') and not db.execute('select running from schedules where id=?',(sid,)).fetchone()[0]:return row[0]
  time.sleep(.4)
 raise RuntimeError('timeout')
try:
 assert one()=='done'
 before=set((root/'backups').glob('*.sqlite3'))
 cfg=pathlib.Path('/run/ag8-vault.conf')
 hidden=cfg.with_suffix('.withheld')
 assert not hidden.exists()
 cfg.rename(hidden)
 try:assert one()=='failed'
 finally:hidden.rename(cfg)
 assert before<set((root/'backups').glob('*.sqlite3'))
 print('PASS failed vault protects all previous local copies')
finally:api('schedules',dict(action='remove',id=sid))

import base64,hmac
def login(code,status=200):
 return live.check('/auth/login',None,'POST',dict(username='admin',password=pw,code=code),status)
def otp(seed,t):
 d=hmac.digest(base64.b32decode(seed),t.to_bytes(8,'big'),'sha1')
 i=d[-1]&15
 return '%06d'%((int.from_bytes(d[i:i+4],'big')&0x7fffffff)%1000000)
def bind():
 seed=api('security/factor',dict(action='begin',password=pw))['secret']
 t=int(time.time())//30
 prev=otp(seed,t-1)
 rescue=api('security/factor',dict(action='confirm',code=prev))['recovery']
 assert api('security')['totp']
 return seed,prev,rescue
extra=login('')['token']
dev=next(x for x in api('security')['devices'] if not x['current'])
api('security',dict(action='device',key=dev['key']))
live.check('/auth/user-info',extra,expected=401)
seed,prev,rescue=bind()
login('',401)
login(prev,401)
current=otp(seed,int(time.time())//30)
test=login(current)
assert test['user']['totp_enabled']
login(current,401)
token=login(rescue)['token']
assert not api('security')['totp']
live.check('/auth/user-info',test['token'],expected=401)
seed,prev,r=bind()
login(rescue,401)
api('security/factor',dict(action='disable',password=pw,code=otp(seed,int(time.time())//30)))
assert not api('security')['totp']
print('PASS device revocation, TOTP, replay prevention, recovery, disable')
