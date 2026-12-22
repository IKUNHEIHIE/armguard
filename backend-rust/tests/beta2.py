"""Two disposable installations with a dedicated shared crypt vault, never business data."""
import os
import secrets
import sqlite3
import sys
import time
from pathlib import Path
import live

if not __debug__ or os.getenv('AG_DISPOSABLE')!='yes' or sys.argv[1] not in ('prepare','send','receive'):
    raise SystemExit('use isolated fixtures')
step=sys.argv[1]
trial=step=='send'
root=Path('/var/lib/armguard-trial' if trial else '/var/lib/armguard-v1')
if not trial and not Path('/root/target.conf').is_file():
    raise SystemExit('test fixture missing')
live.base='http://127.0.0.1:'+('18489' if trial else '18089')
token=live.login((root/'initial_admin_password').read_text().strip())['token']
def api(url,body=None,expected=200):
    return live.check('/'+url,token,'GET' if body is None else 'POST',body,expected)
def admin(op,expected=200,**fields):
    return api('admin',dict(op=op,scope='host',**fields),expected)
def prepare():
    if not admin('modules')['web']:
        admin('initialize',name='web',target='agtest.invalid')
    name='test'+secrets.token_hex(4)
    admin('mkdir',name=name)
    path=dict(path=name,name='hello.txt')
    rev=admin('save',content='one',**path)['revision']
    admin('save',revision=rev,content='two',**path)
    admin('save',409,revision=rev,content='stale',**path)
    assert admin('read',**path)['content']=='two'
    admin('rename',**path,target='done.txt')
    assert admin('list',path=name)['entries'][0]['name']=='done.txt'
    print('PASS host directory, UTF-8 edit, revision conflict, rename')
    for _ in range(120):
        data=admin('modules')
        if data['web'] and not data['running']:break
        if data['last'] and not data['running']:raise RuntimeError(data)
        time.sleep(2)
    assert data['web'] and api('websites')['panel']=='agtest.invalid'
    print('PASS website initialization and reserved domain')
def send():
    db='beta2'+secrets.token_hex(4)
    api('databases',dict(db_name=db))
    with sqlite3.connect(root/'databases'/(db+'.db')) as conn:
        conn.execute('create table items (n int)')
        conn.execute('insert into items values(2026)')
    key=api('databases/'+db+'/backup',{})['file_name'][:-3]
    assert api('vault/publish',dict(engine='sqlite',name=db,id=key))['verified']
    print('PASS SQLite backup and verified upload')
    site=db+'.invalid'
    row=api('websites',dict(action='create',domain=site,html='<h1>ArmGuard Beta 2</h1>',enabled=False))
    try:
        key=api('copies',dict(action='backup',domain=site))['id']
        assert api('vault/publish',dict(engine='site',name=site,id=key))['verified']
        print('PASS website backup and verified upload')
    finally:
        api('websites',dict(action='remove',domain=site,revision=row['revision']))
def receive():
    items=api('vault')['list']
    for kind in ('sqlite','site'):
        obj=next(r for r in items if r['engine']==kind)
        copy=api('vault',dict(engine=kind,name=obj['name'],id=obj['id']))['id']
        if kind=='sqlite':
            dst='copy'+secrets.token_hex(3)
            url='databases/'+obj['name']+'/restore'
            params=dict(target=dst,id=copy[:-3])
            api(url,params)
            api(url,params,409)
            with sqlite3.connect(root/'databases'/(dst+'.db')) as conn:
                assert conn.execute('select n from items').fetchone()==(2026,)
        else:
            domain='recover'+secrets.token_hex(3)+'.invalid'
            api('copies',dict(action='restore',domain=domain,id=copy[:-5]))
            new=next(row for row in api('websites')['list'] if row['domain']==domain)
            assert new['enabled'] is False
            assert 'ArmGuard Beta 2' in api('websites',dict(action='read',domain=domain))['html']
        print('PASS',kind,'restore in separate system')
try:
    {'prepare':prepare,'send':send,'receive':receive}[step]()
finally:
    live.check('/auth/logout',token,'POST')
