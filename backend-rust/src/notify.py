"""One delivery. Started only for configured channels, as the unprivileged panel user."""
import http.client
import json
import smtplib
import ssl
import sys
from email.message import EmailMessage
from urllib.parse import urlsplit

def post(url, body, token=None):
    dest = urlsplit(url)
    if dest.scheme != 'https' or not dest.hostname or dest.username or dest.fragment:
        raise ValueError('Invalid HTTPS endpoint')
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    client = http.client.HTTPSConnection(dest.hostname, dest.port, timeout=8, context=ssl.create_default_context())
    try:
        path = (dest.path or '/') + (('?' + dest.query) if dest.query else '')
        client.request('POST', path, json.dumps(body).encode(), headers)
        if not 200 <= client.getresponse().status < 300:
            raise ValueError('Delivery rejected')
    finally:
        client.close()

def send(path, channel, event, data):
    with open(path, encoding='utf-8') as f:
        config = json.load(f)
    settings = config[channel]
    name = config.get('name', 'MintPanel')
    if event == 'backup_failed':
        text = '计划备份失败 · {} · 计划 #{} · 任务 #{}'.format(data['engine'], data['schedule'], data['job'])
    elif event in ('renewal_failed', 'renewal_recovered'):
        state = '失败，请检查证书中心' if event == 'renewal_failed' else '已恢复'
        text = f"{data['domain']} · SSL 证书续期{state}"
    elif event == 'test':
        text = '通知测试'
    else:
        state = {'alert': '超限', 'recovery': '恢复正常'}[event]
        text = '{} {} · {:.1f}% · 阈值 {}%'.format(data['metric'], state, data['percent'], data['threshold'])
    text = f'[{name}] {text}'
    if channel == 'webhook':
        post(settings['url'], dict(event=event, name=name, data=data, text=text), settings.get('token'))
    elif channel == 'telegram':
        post('https://api.telegram.org/bot' + settings['token'] + '/sendMessage',
             dict(chat_id=settings['chat_id'], text=text))
    elif channel == 'smtp':
        email = EmailMessage()
        email['From'], email['To'], email['Subject'] = settings['from'], settings['to'], text
        email.set_content(text)
        ctx = ssl.create_default_context()
        if settings.get('starttls', False):
            smtp = smtplib.SMTP(settings['host'], int(settings.get('port', 587)), timeout=8)
        else:
            smtp = smtplib.SMTP_SSL(settings['host'], int(settings.get('port', 465)), timeout=8, context=ctx)
        with smtp:
            if settings.get('starttls', False):
                smtp.starttls(context=ctx)
            if settings.get('user'):
                smtp.login(settings['user'], settings['password'])
            smtp.send_message(email)
    else:
        raise ValueError('Unknown delivery channel')

if __name__ == '__main__':
    try:
        send(*sys.argv[1:4], json.loads(sys.argv[4]))
    except Exception:
        sys.exit('Notification failed')
