#!/usr/bin/env python3
"""Talk to the sandbox Supervisor on its loopback port, from a container that
shares its network namespace.

    probe.py health
    probe.py manage ROUTE CONFIG_JSON   (POST /api/management/supervisor/ROUTE)
"""
import json
import sys
import urllib.request

BASE = 'http://127.0.0.1:8787'
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def call(path, body=None, cookie=None):
    headers = {'Content-Type': 'application/json'}
    if cookie:
        headers['Cookie'] = cookie
    request = urllib.request.Request(BASE + path, data=None if body is None else json.dumps(body).encode(), headers=headers)
    with opener.open(request, timeout=10) as response:
        return response.headers, json.load(response)


if sys.argv[1] == 'health':
    print(json.dumps(call('/healthz')[1]))
elif sys.argv[1] == 'manage':
    saved = json.loads(sys.argv[3])
    value = lambda key: saved.get('POCKYMOE_' + key, saved.get('REMOTE_CODEX_' + key))
    headers, login = call('/api/auth/login', {'username': value('ADMIN_USERNAME'), 'password': value('ADMIN_PASSWORD')})
    cookie = (headers.get('Set-Cookie') or '').split(';')[0]
    print(json.dumps(call('/api/management/supervisor/' + sys.argv[2], {}, cookie)[1]))
