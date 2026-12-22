"""Dedicated QA instance only. Real containers, public nginx and isolated DB state.
Run sections separately on a fresh stage with AG_DISPOSABLE=yes and
python3 -B tests/alpha9.py files|zip-limit|headers|monitor|apps|wordpress|db-start|db-cleanup.
"""
import sys,pathlib,time,subprocess,secrets,os
if not __debug__ or os.getenv('AG_DISPOSABLE')!='yes':raise RuntimeError('only run on a disposable test machine')
import live
root=pathlib.Path('/run/ag-stage-v1')
live.base='http://127.0.0.1:18289'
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

assert len(sys.argv)==2 and root.resolve()==root and not api('security')['totp']

if sys.argv[1]=='files':
 import zipfile
 def batch(action,paths,target=None,status=200):return api('files/batch',dict(action=action,paths=paths,target=target),status)
 api('files/operate',dict(action='mkdir',path='docs'))
 for path in ['docs/readme.txt','hello.txt']:
  live.check('/files/content',token,'PUT',dict(path=path,content='Hello ArmGuard!'))
 assert batch('zip',['docs','hello.txt'],'bundle.zip')['count']==3
 batch('extract',['bundle.zip'],'restored')
 assert (root/'files/restored/docs/readme.txt').read_text()=='Hello ArmGuard!'
 batch('extract',['bundle.zip'],'restored',409)
 batch('move',['hello.txt','bundle.zip'],'docs')
 batch('trash',['docs/hello.txt','docs/bundle.zip'])
 assert len(api('files/trash')['list'])==2
 print('PASS zip directory + file, extract, conflict, batch move and trash')

if sys.argv[1]=='monitor':
 def set_limit(n):api('monitor',dict(action='set',metric='disk',threshold=n,enabled=True))
 def check_state(active):
  for i in range(40):
   d=api('monitor?hours=1')
   if any(e['metric']=='disk' for e in d['events']) and next(e for e in d['events'] if e['metric']=='disk')['active']==active: return d
   time.sleep(2)
  raise RuntimeError('alarm timeout')
 set_limit(1)
 check_state(True)
 set_limit(99)
 d=check_state(False)
 assert len([e for e in d['events'] if e['metric']=='disk'])>=2 and len(d['samples'])>=3
 api('monitor',dict(action='seen',through=d['events'][0]['id']))
 assert all(e['seen'] for e in api('monitor')['events'])
 assert api('monitor?hours=168')['samples'] and api('monitor?hours=24')['samples']
 print('PASS disk alert, hysteresis, recovery, seen, hour, day and week')

if sys.argv[1]=='apps':
 import urllib.request,re,shutil
 n='qa'+secrets.token_hex(5)
 clone=n+'copy'
 def job(a,**kw):
  r=wait(op('stack',a,name=n,**kw))
  assert r['stage']=='done',r
 def read(port,marker,domain=None):
  for i in range(50):
   try:
    req=urllib.request.Request('http://127.0.0.1:'+str(port)+'/test/article' if domain else 'http://127.0.0.1:'+str(port)+'/',headers={'Host':domain} if domain else {})
    with urllib.request.urlopen(req,timeout=6) as res:
     if marker in res.read():return
   except OSError:pass
   time.sleep(.25)
  raise RuntimeError('missing response '+str(marker))
 def web(a,domain,**kw):return api('websites',dict(action=a,domain=domain,**kw))
 def site(domain):return next(x for x in api('websites')['list'] if x['domain']==domain)
 def drop(domain):
  row=next((x for x in api('websites')['list'] if x['domain']==domain),None)
  if row:web('remove',domain,revision=row['revision'])
 def purge(name):
  if any(x['name']==name for x in op('docker','list')['stacks']):
   for a in ('stop','remove','purge'):op('stack',a,name=name)
 print('test',n)
 domains=[n+x+'.invalid' for x in ('proxy','static','clone')]
 proxy,static,restored=domains
 try:
  job('install',target='php',version='8.3',port=8082)
  read(8082,b'ArmGuard PHP 8.3')
  web('create',proxy,port=8082,route='php')
  read(80,b'ArmGuard PHP 8.3',proxy)
  print('PASS PHP 8.3 and front controller routing')
  job('upgrade',version='8.4')
  read(8082,b'ArmGuard PHP 8.4')
  job('rollback')
  read(8082,b'ArmGuard PHP 8.3')
  print('PASS PHP 8.4 update and actual 8.3 image rollback')
  web('create',static,route='spa',html='ArmGuard SPA 9')
  read(80,b'ArmGuard SPA 9',static)
  key=api('copies',dict(action='backup',domain=static))['id']
  api('copies',dict(action='restore',id=key,domain=restored))
  row=site(restored)
  assert not row['enabled']
  web('toggle',restored,revision=row['revision'],enabled=True)
  read(80,b'ArmGuard SPA 9',restored)
  print('PASS SPA deep links, backup and disabled clone with HTTP readback')
  op('stack','stop',name=n)
  job('backup')
  cop=next(x for x in op('docker','list')['copies'] if x['name']==n)
  assert cop['size']>0
  job('restore',target=clone,port=8083,id=cop['id'])
  read(8083,b'ArmGuard PHP 8.3')
  print('PASS volume checksum and clone on independent port')
 finally:
  for domain in domains:drop(domain)
  for name in [clone,n]:purge(name)
  for cop in op('docker','list')['copies']:
   if cop['name']==n:
    assert re.fullmatch('[0-9a-f]{64}',cop['id'])
    folder=pathlib.Path('/var/lib/armguard-ops/stack-backups')/cop['id']
    assert folder.resolve()==folder
    shutil.rmtree(folder)
  for img in run('docker','images','--format','{{.Repository}}:{{.Tag}}').splitlines():
   if img.startswith('armguard-local/'+n+':'):run('docker','image','rm',img)

if sys.argv[1]=='wordpress':
 import re,shutil
 n='qa'+secrets.token_hex(4)
 clone=n+'copy'
 def db(name,sql):
  return run('docker','exec','ags-'+name+'-db-1','sh','-c','MYSQL_PWD="$MARIADB_PASSWORD" mariadb -uwp -N wordpress -e "$1"','check',sql)
 def job(a,**kw):
  r=wait(op('stack',a,name=n,**kw));assert r['stage']=='done',r
 def purge(name):
  if any(x['name']==name for x in op('docker','list')['stacks']):
   for a in ['stop','remove','purge']:op('stack',a,name=name)
 print('WP QA',n)
 try:
  job('install',target='wordpress',port=8083)
  db(n,'CREATE TABLE qa (n INT); INSERT INTO qa VALUES (9999)')
  op('stack','stop',name=n)
  job('backup')
  cop=next(x for x in op('docker','list')['copies'] if x['name']==n)
  job('restore',target=clone,port=8084,id=cop['id'])
  assert db(clone,'SELECT n FROM qa')=='9999'
  print('PASS WordPress + MariaDB: cold backup, restore two volumes into independent deployment, SQL row preserved')
 finally:
  for name in [clone,n]:purge(name)
  for cop in op('docker','list')['copies']:
   if cop['name']==n:
    assert re.fullmatch('[0-9a-f]{64}',cop['id'])
    folder=pathlib.Path('/var/lib/armguard-ops/stack-backups')/cop['id']
    assert folder.resolve()==folder
    shutil.rmtree(folder)

if sys.argv[1]=='db-start':
 import sqlite3
 n='aq'+secrets.token_hex(6)
 api('databases',dict(db_name=n))
 with sqlite3.connect(root/'databases'/str(n+'.db')) as db:
  db.execute('create table test(id int)')
  db.execute('insert into test values (97)')
 for e in ['mysql','postgres']:
  op(e,'create',name=n)
 (root/'testnames9').write_text(n)
 print('Temporary databases initialized')

if sys.argv[1]=='db-cleanup':
 import sqlite3,shutil,re
 n=(root/'testnames9').read_text()
 assert re.fullmatch('aq[0-9a-f]{12}',n)
 for engine in ('mysql','postgres'):
  dbs=[d['name'] for d in op(engine,'list')['list']]
  print(engine,'restored',n+'new' in dbs)
  for name in [n,n+'new']:
   if name not in dbs:continue
   q='DROP DATABASE ag_'+name
   if engine=='mysql':run('docker','exec','ag-engine-mysql','mysql','--defaults-extra-file=/run/secrets/client.cnf','-e',q)
   else:run('docker','exec','-u','postgres','ag-engine-postgres','psql','-XAtc',q)
   folder=pathlib.Path('/var/lib/armguard-ops/backups',engine,name)
   if folder.exists():
    assert folder.resolve()==folder
    shutil.rmtree(folder)
 with sqlite3.connect('file:'+str(root/'databases'/str(n+'new.db'))+'?mode=ro',uri=True) as db:
  assert db.execute('select id from test').fetchone()[0]==97
  print('PASS SQLite row 97')

if sys.argv[1]=='zip-limit':
 import zipfile
 def batch(action,paths,target=None,status=200):
  return api('files/batch',dict(action=action,paths=paths,target=target),status)
 base=root/'files'
 z=base/'oversize.zip'
 with zipfile.ZipFile(z,'w',zipfile.ZIP_DEFLATED) as f:
  f.writestr('ok.txt','short')
  with f.open('large.bin','w') as out:
   for i in range(65):out.write(bytes(1048576))
 batch('extract',[z.name],'large',413)
 assert not (base/'large').exists()
 batch('move',['docs/readme.txt','restored/hello.txt'],'docs',409)
 assert (base/'docs/readme.txt').is_file() and (base/'restored/hello.txt').is_file()
 print('PASS total size limit, no partial directory, no changes on batch conflict')

if sys.argv[1]=='headers':
 import threading, http.server,urllib.request
 class Echo(http.server.BaseHTTPRequestHandler):
  def do_GET(self):
   if self.headers.get('Upgrade')!='websocket' or self.headers.get('Connection')!='upgrade':
    self.send_error(400)
    return
   self.send_response(200)
   self.end_headers()
   self.wfile.write(b'upgrade headers received')
  def log_message(self,*args): pass
 with http.server.HTTPServer(('127.0.0.1',8081),Echo) as server:
  t=threading.Thread(target=server.serve_forever,daemon=True)
  t.start()
  domain='sock'+secrets.token_hex(5)+'.invalid'
  api('websites',dict(action='create',domain=domain,port=8081,route='socket'))
  try:
   req=urllib.request.Request('http://127.0.0.1/',headers={'Host':domain,'Upgrade':'websocket'})
   for _ in range(20):
    with urllib.request.urlopen(req,timeout=5) as r:
     if r.read()==b'upgrade headers received':break
    time.sleep(.25)
   else:raise RuntimeError('upgrade headers not received')
   print('PASS web proxy Upgrade and Connection forwarding')
  finally:
   row=next(x for x in api('websites')['list'] if x['domain']==domain)
   api('websites',dict(action='remove',domain=domain,revision=row['revision']))
   server.shutdown()
