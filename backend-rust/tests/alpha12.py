"""Disposable QA instance with dedicated ag-ops12 and loopback vault only."""
import os
from pathlib import Path
import secrets
import subprocess
import time

import live

root=Path('/var/lib/armguard-qa12')
vault=Path('/run/armguard-qa12/vault')
if not __debug__ or os.getenv('AG_DISPOSABLE')!='yes' or vault.resolve()!=vault or not vault.is_dir():
    raise RuntimeError('isolated alpha.12 instance required')
live.base='http://127.0.0.1:18489'
token=live.login((root/'initial_admin_password').read_text().strip())['token']
def api(url,payload=None):
    return live.check('/'+url,token,'GET' if payload is None else 'POST',payload)
def wait(task,expected='done'):
    for _ in range(120):
        row=api('tasks/'+str(task['task_id']))
        if row['stage'] in ('running','queued'):
            time.sleep(.4)
            continue
        assert row['stage']==expected,row['detail']
        return
    raise TimeoutError('background task')

def database(engine):
    def op(action,**kw):
        return api('operations',dict(engine=engine,action=action,**kw))
    def sql(db,stmt):
        if engine=='mysql':
            cmd=['docker','exec','ag-engine-mysql','mysql','--defaults-extra-file=/run/secrets/client.cnf','-NB']
            if db:cmd+=['ag_'+db]
            cmd+=['-e',stmt]
        else:
            cmd=['docker','exec','-u','postgres','ag-engine-postgres','psql','-XAt','-v','ON_ERROR_STOP=1']
            if db:cmd+=['-d','ag_'+db]
            cmd+=['-c',stmt]
        return subprocess.check_output(cmd,text=True).strip()
    name='agqa12'+secrets.token_hex(5)
    clone=name+'copy'
    target=name+'dst'
    assert not {name,clone,target}.intersection(d['name'] for d in op('list')['list'])
    created=[]
    try:
        op('create',name=name)
        created.append(name)
        sql(name,'CREATE TABLE items (id integer); INSERT INTO items VALUES (712)')
        wait(op('clone',name=name,target=clone))
        created.append(clone)
        assert sql(clone,'SELECT id FROM items')=='712'
        wait(op('backup',name=name))
        backup=next(d['backups'][0] for d in op('list')['list'] if d['name']==name)
        wait(op('ship',name=name,id=backup['id']))
        # Share the encrypted test data read-only with the listing process.
        for p in vault.rglob('*'):p.chmod(0o755 if p.is_dir() else 0o644)
        digest=next(i['id'] for i in api('vault')['list'] if i['name']==name and i['engine']==engine)
        sql(None,'DROP DATABASE ag_'+name)
        created.remove(name)
        wait(op('migrate',name=name,target=target,id=digest))
        created.append(target)
        assert sql(target,'SELECT id FROM items')=='712'
        wait(op('migrate',name=name,target=target,id=digest),'failed')
        assert sql(target,'SELECT id FROM items')=='712'
        print('PASS',engine,'clone, publish, migrate without source, duplicate refusal')
    finally:
        for db in created:sql(None,'DROP DATABASE ag_'+db)

try:
    snap=api('system/overview')
    assert 'alpha.12' in snap['host']['panel_version'] and snap['metrics']['timestamp']
    plan=api('schedules',dict(action='create',engine='panel',name='',minutes=900,retries=0))['id']
    api('schedules',dict(action='run',id=plan))
    for _ in range(25):
        if next(p for p in api('schedules')['list'] if p['id']==plan)['last']=='done':break
        time.sleep(.2)
    else:raise TimeoutError('scheduler')
    api('schedules',dict(action='remove',id=plan))
    print('PASS combined overview, immediate schedule')
    for engine in ['mysql','postgres']:database(engine)
finally:
    live.check('/auth/logout',token,'POST')
