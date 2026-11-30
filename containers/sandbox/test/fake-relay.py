#!/usr/bin/env python3
"""A stand-in relay for the sandbox container test: it accepts one device
tunnel, announces it as connected and keeps it alive. Nothing else.

    fake-relay.py PORT TOKEN LOG
"""
import base64
import hashlib
import json
import socket
import struct
import sys
import threading
import time

PORT, TOKEN, LOG = int(sys.argv[1]), sys.argv[2], sys.argv[3]
GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'


def log(event):
    with open(LOG, 'a') as out:
        out.write(json.dumps(event) + '\n')


def frame(opcode, payload=b''):
    head = bytes([0x80 | opcode])
    size = len(payload)
    if size < 126:
        head += bytes([size])
    elif size < 65536:
        head += bytes([126]) + struct.pack('!H', size)
    else:
        head += bytes([127]) + struct.pack('!Q', size)
    return head + payload


def read_exact(conn, size):
    data = b''
    while len(data) < size:
        chunk = conn.recv(size - len(data))
        if not chunk:
            raise ConnectionError('closed')
        data += chunk
    return data


def serve(conn):
    request = b''
    while b'\r\n\r\n' not in request:
        chunk = conn.recv(4096)
        if not chunk:
            return
        request += chunk
    lines = request.split(b'\r\n\r\n')[0].decode('latin-1').split('\r\n')
    path = lines[0].split(' ')[1]
    headers = {k.strip().lower(): v.strip() for k, v in (l.split(':', 1) for l in lines[1:] if ':' in l)}
    authorized = headers.get('authorization') == f'Bearer {TOKEN}'
    if path.split('?')[0] != '/supervisor/tunnel' or 'sec-websocket-key' not in headers:
        log({'event': 'http', 'path': path.split('?')[0]})
        conn.sendall(b'HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
        return
    if not authorized:
        log({'event': 'refused'})
        conn.sendall(b'HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
        return
    accept = base64.b64encode(hashlib.sha1((headers['sec-websocket-key'] + GUID).encode()).digest()).decode()
    conn.sendall(('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n'
                  f'Sec-WebSocket-Accept: {accept}\r\n\r\n').encode())
    log({'event': 'tunnel', 'authorized': True})
    lock = threading.Lock()
    hello = {'type': 'relay.connected', 'deviceId': 'dev_pockymoe_sbx_test', 'deviceName': 'Sandbox test'}
    with lock:
        conn.sendall(frame(1, json.dumps(hello).encode()))
    closed = threading.Event()

    def keepalive():
        while not closed.wait(5):
            try:
                with lock:
                    conn.sendall(frame(9, b'k'))
            except OSError:
                return
    threading.Thread(target=keepalive, daemon=True).start()
    try:
        while True:
            first, second = read_exact(conn, 2)
            opcode, size = first & 0x0F, second & 0x7F
            if size == 126:
                size = struct.unpack('!H', read_exact(conn, 2))[0]
            elif size == 127:
                size = struct.unpack('!Q', read_exact(conn, 8))[0]
            mask = read_exact(conn, 4) if second & 0x80 else b'\0\0\0\0'
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(read_exact(conn, size)))
            if opcode == 8:
                break
            if opcode == 9:
                with lock:
                    conn.sendall(frame(10, payload))
            if opcode == 1:
                kind = json.loads(payload).get('type')
                if kind == 'relay.heartbeat':
                    log({'event': 'heartbeat'})
    except (ConnectionError, OSError, ValueError):
        pass
    finally:
        closed.set()
        log({'event': 'closed'})
        conn.close()


listener = socket.socket()
listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
listener.bind(('127.0.0.1', PORT))
listener.listen()
log({'event': 'listening', 'at': time.time()})
while True:
    connection, _ = listener.accept()
    threading.Thread(target=serve, args=(connection,), daemon=True).start()
