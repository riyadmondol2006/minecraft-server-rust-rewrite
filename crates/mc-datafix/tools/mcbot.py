# Minimal offline-mode Minecraft client: logs in, answers configuration/keep-alive, idles.
# Used only to make an older official server create a real player file.
import socket, struct, threading, time, uuid, zlib, hashlib

def varint(n):
    n &= 0xFFFFFFFF
    out = b''
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out += bytes([b | 0x80])
        else:
            return out + bytes([b])

def read_varint_sock(s):
    n = 0
    for i in range(5):
        b = s.recv(1)
        if not b:
            raise EOFError
        n |= (b[0] & 0x7F) << (7 * i)
        if not b[0] & 0x80:
            return n
    raise ValueError('varint too long')

def read_varint_buf(buf, pos):
    n = 0
    for i in range(5):
        b = buf[pos]; pos += 1
        n |= (b & 0x7F) << (7 * i)
        if not b & 0x80:
            return n, pos
    raise ValueError

def mcstr(s):
    b = s.encode()
    return varint(len(b)) + b

def offline_uuid(name):
    h = bytearray(hashlib.md5(('OfflinePlayer:' + name).encode()).digest())
    h[6] = (h[6] & 0x0F) | 0x30
    h[8] = (h[8] & 0x3F) | 0x80
    return uuid.UUID(bytes=bytes(h))

# protocol -> ids
def ids(proto):
    d = {}
    if proto >= 766:
        d['cfg_cb'] = {'finish': 3, 'keep_alive': 4, 'ping': 5, 'known_packs': 14, 'code_of_conduct': 19 if proto >= 774 else None}
        d['cfg_sb'] = {'finish': 3, 'keep_alive': 4, 'pong': 5, 'known_packs': 7, 'accept_coc': 9}
    elif proto >= 764:
        d['cfg_cb'] = {'finish': 2, 'keep_alive': 3, 'ping': 4, 'known_packs': None, 'code_of_conduct': None}
        d['cfg_sb'] = {'finish': 2, 'keep_alive': 3, 'pong': 4}
    play = {758: (0x21, 0x0F), 762: (0x23, 0x12), 763: (0x23, 0x12), 766: (38, 24), 767: (38, 24),
            769: (39, 26), 774: (43, 27), 776: (44, 28)}
    d['play_ka'] = play[proto]
    d['player_loaded'] = {769: 42, 774: 43, 776: 44}.get(proto)
    return d

class Bot:
    def __init__(self, host, port, proto, name):
        self.host, self.port, self.proto, self.name = host, port, proto, name
        self.ids = ids(proto)
        self.threshold = -1
        self.state = 'login'
        self.alive = True
        self.lock = threading.Lock()

    def send(self, pid, payload):
        data = varint(pid) + payload
        if self.threshold >= 0:
            if len(data) >= self.threshold:
                comp = zlib.compress(data)
                body = varint(len(data)) + comp
            else:
                body = varint(0) + data
        else:
            body = data
        with self.lock:
            self.s.sendall(varint(len(body)) + body)

    def recv(self):
        length = read_varint_sock(self.s)
        buf = b''
        while len(buf) < length:
            chunk = self.s.recv(length - len(buf))
            if not chunk:
                raise EOFError
            buf += chunk
        if self.threshold >= 0:
            dlen, pos = read_varint_buf(buf, 0)
            buf = zlib.decompress(buf[pos:]) if dlen else buf[pos:]
        pid, pos = read_varint_buf(buf, 0)
        return pid, buf[pos:]

    def connect(self):
        self.s = socket.create_connection((self.host, self.port), timeout=60)
        p = self.proto
        self.send(0, varint(p) + mcstr(self.host) + struct.pack('>H', self.port) + varint(2))
        u = offline_uuid(self.name).bytes
        if p >= 764:
            ls = mcstr(self.name) + u
        elif p >= 761:
            ls = mcstr(self.name) + b'\x01' + u
        elif p == 760:
            ls = mcstr(self.name) + b'\x00' + b'\x01' + u
        elif p == 759:
            ls = mcstr(self.name) + b'\x00'
        else:
            ls = mcstr(self.name)
        self.send(0, ls)
        while True:
            pid, data = self.recv()
            if self.state == 'login':
                if pid == 0x03:
                    self.threshold, _ = read_varint_buf(data, 0)
                elif pid == 0x02:
                    if p >= 764:
                        self.send(0x03, b'')
                        self.state = 'config'
                    else:
                        self.state = 'play'
                        break
                elif pid == 0x00:
                    raise RuntimeError('disconnected during login: %r' % data[:200])
                elif pid == 0x04:
                    mid, _ = read_varint_buf(data, 0)
                    self.send(0x02, varint(mid) + b'\x00')
                elif pid == 0x05 and p >= 766:
                    self.send(0x04, data + b'\x00')  # cookie response: key + no payload
            elif self.state == 'config':
                cb, sb = self.ids['cfg_cb'], self.ids['cfg_sb']
                if pid == cb['finish']:
                    self.send(sb['finish'], b'')
                    self.state = 'play'
                    break
                elif pid == cb['keep_alive']:
                    self.send(sb['keep_alive'], data)
                elif pid == cb['ping']:
                    self.send(sb['pong'], data)
                elif cb.get('known_packs') is not None and pid == cb['known_packs']:
                    self.send(sb['known_packs'], data)  # echo the offered packs: we "know" them all
                elif cb.get('code_of_conduct') is not None and pid == cb['code_of_conduct']:
                    self.send(sb['accept_coc'], b'')
        self.t = threading.Thread(target=self.play_loop, daemon=True)
        self.t.start()

    def play_loop(self):
        ka_cb, ka_sb = self.ids['play_ka']
        sent_loaded = False
        try:
            while self.alive:
                pid, data = self.recv()
                if pid == ka_cb:
                    self.send(ka_sb, data)
                if not sent_loaded and self.ids['player_loaded'] is not None:
                    self.send(self.ids['player_loaded'], b'')
                    sent_loaded = True
        except Exception:
            pass

    def close(self):
        self.alive = False
        try:
            self.s.close()
        except Exception:
            pass
