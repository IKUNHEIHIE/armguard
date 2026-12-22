"""Opt-in integration tests. Use only on an isolated Docker host provisioned for tests.
Requires root, two dedicated engines, nginx:alpine, redis:7-alpine and an unused port 8080.
The docker suite removes and re-pulls redis:7-alpine. The databases suite corrupts only a
backup of its fresh, randomly named fixture. Never use against real application data.
"""
import argparse
import os

parser=argparse.ArgumentParser()
parser.add_argument("suite", choices=["docker","databases"])
parser.add_argument("--disposable",action="store_true",required=True)
args=parser.parse_args()
if not __debug__ or os.geteuid()!=0:
    raise SystemExit("requires unoptimized Python and root on a disposable test host")
import socket,json
def op(engine,action,status=0,**kwargs):
 with socket.socket(socket.AF_UNIX) as sock:
  sock.settimeout(60)
  sock.connect('/run/armguard-ops.sock')
  sock.sendall(json.dumps(dict(engine=engine,action=action,**kwargs)).encode())
  sock.shutdown(socket.SHUT_WR)
  r=json.load(sock.makefile('rb'))
  print(engine,action,r['code'],r['message'])
  assert r['code']==status, r['message']
  return r['data']

if args.suite=="docker":
    import urllib.request,time
    db=next(c for c in op('docker','list')['containers'] if c['owner']=='engine-mysql')
    op('docker','stop',403,id=db['id'])
    op('docker','create',400,name='bad',image='nginx:alpine',port=18091)
    op('image','pull',400,image='unknown:latest')
    id=op('docker','create',name='probe',image='nginx:alpine',port=8080)['id']
    try:
     time.sleep(.6)
     assert b'Welcome to nginx' in urllib.request.urlopen('http://127.0.0.1:8080/',timeout=4).read()
     assert 'GET /' in op('docker','logs',id=id)['logs']
     op('docker','restart',id=id)
     op('docker','remove',409,id=id)
     op('docker','stop',id=id)
     op('docker','start',id=id)
    finally:
     op('docker','stop',id=id)
     op('docker','remove',id=id)
    op('compose','create',name='probe',image='nginx:alpine',secondary='redis:7-alpine')
    try:
     assert len([c for c in op('docker','list')['containers'] if c['owner']=='compose-probe' and c['state']=='running'])==2
     op('compose','stop',name='probe')
     op('compose','start',name='probe')
    finally:
     op('compose','remove',name='probe')
    op('image','remove',image='redis:7-alpine')
    op('image','pull',image='redis:7-alpine')
    print('PASS Docker, Compose and image operations')
else:
    import subprocess,os,pathlib,secrets
    suffix=secrets.token_hex(4)
    for engine in ['mysql','postgres']:
     src='qa_'+suffix
     dst='restore_'+suffix
     def sql(db,statement):
      args=['docker','exec','ag-engine-mysql','mysql','--defaults-extra-file=/run/secrets/client.cnf','-NBe',statement,'ag_'+db] if engine=='mysql' else ['docker','exec','-u','postgres','ag-engine-postgres','psql','-XAt','-d','ag_'+db,'-c',statement]
      return subprocess.check_output(args,text=True).strip()
     op(engine,'create',name=src)
     op(engine,'create',409,name=src)
     sql(src,"CREATE TABLE invoices(id int primary key, amount int); INSERT INTO invoices VALUES(41,9581)")
     key=op(engine,'backup',name=src)['id']
     sql(src,"UPDATE invoices SET amount=501")
     op(engine,'restore',409,name=src,target=src,id=key)
     op(engine,'restore',name=src,target=dst,id=key)
     assert sql(src,'select amount from invoices')=='501'
     assert sql(dst,'select amount from invoices')=='9581'
     print('PASS',engine,'restore content, original retained')
     folder=pathlib.Path('/var/lib/armguard-ops/backups',engine,src)
     dump=folder/(key+'.dump')
     with dump.open('ab') as f: f.write(b'corrupt')
     op(engine,'restore',409,name=src,target='invalid_'+suffix,id=key)
     for created in (src,dst):
      statement='DROP DATABASE ag_'+created
      args=['docker','exec','ag-engine-mysql','mysql','--defaults-extra-file=/run/secrets/client.cnf','-e',statement] if engine=='mysql' else ['docker','exec','-u','postgres','ag-engine-postgres','psql','-XAt','-c',statement]
      subprocess.run(args,check=True)
     dump.unlink()
     (folder/(key+'.sha256')).unlink()
     folder.rmdir()
     print('PASS',engine,'corrupt archive rejected and fixture removed')
