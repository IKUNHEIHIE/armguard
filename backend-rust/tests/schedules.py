"""Run only with a disposable staging instance and an empty schedules table."""
import time
from pathlib import Path
import live

live.base = 'http://127.0.0.1:18289'
root = Path('/run/ag-stage-v1')
token = live.login((root/'initial_admin_password').read_text().strip())['token']


def change(action, status=200, **data):
    return live.check('/schedules', token, 'POST', dict(action=action, **data), status)


def plans():
    return live.check('/schedules', token)['list']


assert not plans()
change('create', 400, engine='shell')
change('create', 400, engine='panel', minutes=0)
panel = change('create', engine='panel', minutes=1)['id']
change('create', 409, engine='panel')
change('pause', id=panel)
assert not plans()[0]['enabled']
change('resume', id=panel)
start = time.monotonic()
live.check('/databases', token, 'POST', dict(db_name='schedule_db'))
db = change('create', engine='sqlite', name='schedule_db', daily=720)['id']
change('edit', id=db, minutes=300, retries=0)
change('run', id=db)
bad = change('create', engine='sqlite', name='absent5', minutes=60, retries=2)['id']
change('run', id=bad)
print('Waiting for the real one-minute deadline')
for _ in range(84):
    states = {p['id']:p for p in plans()}
    if states[panel]['last']=='done' and states[bad]['last']=='failed' and states[bad]['attempt']==0:
        break
    time.sleep(1)
else:
    raise AssertionError(states)
assert time.monotonic()-start >= 58
assert states[db]['last']=='done'
assert len(list((root/'databases/backups/schedule_db').glob('*.db')))==1
assert len(list((root/'backups').glob('*.sqlite3')))==1
history = live.check('/tasks',token)['list']
failed = [j for j in history if j['kind']=='schedule_'+str(bad)]
assert len(failed)==3 and all(j['stage']=='failed' for j in failed)
assert failed[0]['created_at']-failed[-1]['created_at'] >= 20
for i in (bad,panel,db):
    change('remove',id=i)
assert not plans()
print('PASS timer, panel + SQLite files, manual trigger, pause/resume/edit/delete, 2 retries, history')
