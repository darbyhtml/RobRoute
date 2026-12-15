#!/usr/bin/env python3
"""
robroute-api v1.1: stdlib-only hardened HTTPS API for RobRoute (up to 50 friends + Owner Admin)
- Worker-thread TLS handshake with strict timeouts + concurrency semaphore (no main-thread DoS)
- Inter-process fcntl.flock + SQLite WAL + atomic tempfile rrgame.conf persistence
- One-time invite activation with 1-PC HWID binding + secret cloak_psk delivery
- Live /api/sync (subscription status, days left, remote servers catalog push)
- HMAC-SHA256 + timestamp + single-use nonce authenticated /api/admin/* endpoints
- Signed auto-update manifest (/api/version) & binary streaming (/downloads/RobRoute.exe)
"""
import contextlib
import fcntl
import hashlib
import hmac
import json
import math
import os
import re
import secrets
import sqlite3
import ssl
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

DB_PATH = "/var/lib/robroute/keys.db"
LOCK_PATH = "/var/lib/robroute/state.lock"
RELEASE_JSON = "/var/lib/robroute/release.json"
RELEASE_EXE = "/var/lib/robroute/RobRoute.exe"
SERVERS_JSON = "/etc/robroute/servers.json"
ADMIN_SECRET_FILE = "/etc/robroute/admin.secret"
CLOAK_KEY_FILE = "/etc/wireguard/rrgame.cloak"
WG_CONF = "/etc/wireguard/rrgame.conf"
CERT_FILE = "/etc/robroute/api.crt"
KEY_FILE = "/etc/robroute/api.key"
ENV_FILE = "/etc/robroute/server.env"

WG_PORT = 51843
CLOAK_PORT = 443
MAX_ACTIVE = 50
LISTEN_PORT = 443
MAX_CONCURRENT = 32
ALPHABET = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ"

RE_CODE = re.compile(r"^[A-Z0-9-]{6,32}$")
RE_HWID = re.compile(r"^[0-9a-f]{64}$")
RE_PUBKEY = re.compile(r"^[A-Za-z0-9+/]{43}=$")
RE_NONCE = re.compile(r"^[0-9a-f]{16,64}$")

MEM_LOCK = threading.Lock()
CONN_SEM = threading.BoundedSemaphore(MAX_CONCURRENT)
FAILS: dict[str, list[float]] = {}
ADMIN_FAILS: dict[str, list[float]] = {}
USED_NONCES: dict[str, float] = {}

SERVER_IP = ""
SERVER_PUB = ""
CLOAK_PSK = ""
ADMIN_SECRET = b""


def load_env_file() -> dict[str, str]:
    out = {}
    if os.path.isfile(ENV_FILE):
        with open(ENV_FILE, "r", encoding="utf-8") as f:
            for line in f:
                s = line.strip()
                if s and not s.startswith("#") and "=" in s:
                    k, v = s.split("=", 1)
                    out[k.strip()] = v.strip().strip('"').strip("'")
    return out


def init_runtime_config() -> None:
    global SERVER_IP, SERVER_PUB, CLOAK_PSK, ADMIN_SECRET
    env_map = load_env_file()
    SERVER_IP = os.environ.get("ROBROUTE_SERVER_IP") or env_map.get("SERVER_IP", "")
    if not SERVER_IP:
        out = subprocess.check_output(["ip", "-4", "-o", "addr", "show", "dev", "ens3"], text=True)
        m = re.search(r"inet\s+(\d+\.\d+\.\d+\.\d+)/", out)
        SERVER_IP = m.group(1) if m else "127.0.0.1"
    SERVER_PUB = subprocess.check_output(["wg", "show", "rrgame", "public-key"], text=True).strip()
    if os.path.isfile(CLOAK_KEY_FILE):
        with open(CLOAK_KEY_FILE, "r", encoding="utf-8") as f:
            CLOAK_PSK = f.read().strip()[:64].lower()
    if os.path.isfile(ADMIN_SECRET_FILE):
        with open(ADMIN_SECRET_FILE, "r", encoding="utf-8") as f:
            raw = f.read().strip()
            ADMIN_SECRET = bytes.fromhex(raw) if len(raw) == 64 else raw.encode("utf-8")


@contextlib.contextmanager
def state_lock():
    os.makedirs(os.path.dirname(LOCK_PATH), exist_ok=True)
    with MEM_LOCK:
        fd = os.open(LOCK_PATH, os.O_CREAT | os.O_RDWR, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            yield
        finally:
            fcntl.flock(fd, fcntl.LOCK_UN)
            os.close(fd)


def db_conn() -> sqlite3.Connection:
    os.makedirs(os.path.dirname(DB_PATH), exist_ok=True)
    conn = sqlite3.connect(DB_PATH, timeout=10)
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA journal_mode=WAL")
    conn.execute("PRAGMA busy_timeout=10000")
    return conn


def init_db() -> None:
    with state_lock():
        conn = db_conn()
        conn.execute(
            """
            CREATE TABLE IF NOT EXISTS keys (
                code TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'new',
                max_days INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                activated_at INTEGER NOT NULL DEFAULT 0,
                expires_at INTEGER NOT NULL DEFAULT 0,
                hwid TEXT NOT NULL DEFAULT '',
                pubkey TEXT NOT NULL DEFAULT '',
                tunnel_ip TEXT NOT NULL DEFAULT ''
            )
            """
        )
        conn.commit()
        conn.close()


def load_servers_catalog() -> list[dict]:
    if os.path.isfile(SERVERS_JSON):
        try:
            with open(SERVERS_JSON, "r", encoding="utf-8") as f:
                data = json.load(f)
            if isinstance(data, list) and data:
                return data
        except Exception:
            pass
    return [
        {
            "id": "nl",
            "name": "Нидерланды",
            "city": "Амстердам",
            "code": "NL",
            "ip": SERVER_IP,
            "wg_port": WG_PORT,
            "cloak_port": CLOAK_PORT,
            "pub_key": SERVER_PUB,
            "cloak_psk": CLOAK_PSK,
        }
    ]


def sync_wg_conf(conn: sqlite3.Connection) -> None:
    """Rewrites [Peer] blocks of /etc/wireguard/rrgame.conf atomically via unique temp file."""
    with open(WG_CONF, "r", encoding="utf-8") as f:
        raw = f.read()
    head = raw.split("\n[Peer]", 1)[0].rstrip() + "\n"
    rows = conn.execute(
        "SELECT label, pubkey, tunnel_ip FROM keys WHERE status IN ('active','owner') AND pubkey != '' AND tunnel_ip != '' ORDER BY tunnel_ip"
    ).fetchall()
    parts = [head]
    for r in rows:
        safe_label = re.sub(r"[\r\n#]+", " ", str(r["label"])).strip()
        parts.append(
            f"\n[Peer]\n# {safe_label}\nPublicKey = {r['pubkey']}\nAllowedIPs = {r['tunnel_ip']}/32\n"
        )
    fd, tmp = tempfile.mkstemp(prefix=".rrgame.", dir=os.path.dirname(WG_CONF))
    try:
        os.chmod(tmp, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write("".join(parts))
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, WG_CONF)
    except Exception:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise


def allocate_ip(conn: sqlite3.Connection) -> str | None:
    used = {
        r["tunnel_ip"]
        for r in conn.execute(
            "SELECT tunnel_ip FROM keys WHERE status IN ('active','owner') AND tunnel_ip != ''"
        ).fetchall()
    }
    for host in range(10, 251):
        cand = f"10.77.246.{host}"
        if cand not in used:
            return cand
    return None


def wg_handshakes() -> dict[str, int]:
    try:
        out = subprocess.check_output(["wg", "show", "rrgame", "latest-handshakes"], text=True)
    except Exception:
        return {}
    res = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 2:
            res[parts[0]] = int(parts[1])
    return res


def days_left_of(expires_at: int, now: int) -> int:
    if expires_at <= 0:
        return -1  # unlimited
    if expires_at <= now:
        return 0
    return int(math.ceil((expires_at - now) / 86400.0))


def gen_code(conn: sqlite3.Connection) -> str:
    for _ in range(32):
        p1 = "".join(secrets.choice(ALPHABET) for _ in range(4))
        p2 = "".join(secrets.choice(ALPHABET) for _ in range(4))
        code = f"ROB-{p1}-{p2}"
        if not conn.execute("SELECT 1 FROM keys WHERE code=?", (code,)).fetchone():
            return code
    raise RuntimeError("code generation failed")


def expire_sweep() -> None:
    while True:
        time.sleep(180)
        now = int(time.time())
        try:
            with state_lock():
                conn = db_conn()
                try:
                    expired = conn.execute(
                        "SELECT code, pubkey FROM keys WHERE status='active' AND expires_at > 0 AND expires_at < ?",
                        (now,),
                    ).fetchall()
                    if expired:
                        for r in expired:
                            if r["pubkey"]:
                                subprocess.run(
                                    ["wg", "set", "rrgame", "peer", r["pubkey"], "remove"],
                                    check=False,
                                )
                            conn.execute(
                                "UPDATE keys SET status='expired', pubkey='', tunnel_ip='' WHERE code=?",
                                (r["code"],),
                            )
                        conn.commit()
                        sync_wg_conf(conn)
                finally:
                    conn.close()
        except Exception:
            pass


def check_bucket(bucket: dict[str, list[float]], ip: str, window: float, limit: int) -> bool:
    now = time.time()
    with MEM_LOCK:
        arr = [t for t in bucket.get(ip, []) if now - t < window]
        if arr:
            bucket[ip] = arr
        else:
            bucket.pop(ip, None)
        return len(arr) < limit


def record_bucket(bucket: dict[str, list[float]], ip: str, window: float) -> None:
    now = time.time()
    with MEM_LOCK:
        if len(bucket) > 4096:
            stale = [k for k, v in bucket.items() if not v or now - v[-1] >= window]
            for k in stale:
                bucket.pop(k, None)
            if len(bucket) > 4096:
                bucket.clear()
        arr = [t for t in bucket.get(ip, []) if now - t < window]
        arr.append(now)
        bucket[ip] = arr[-20:]


def verify_admin_auth(method: str, path: str, headers, body: bytes, client_ip: str) -> bool:
    if not ADMIN_SECRET:
        return False
    if not check_bucket(ADMIN_FAILS, client_ip, 600.0, 5):
        return False
    ts_str = (headers.get("X-RR-Ts") or "").strip()
    nonce = (headers.get("X-RR-Nonce") or "").strip().lower()
    sig = (headers.get("X-RR-Sig") or "").strip().lower()
    if not (ts_str.isdigit() and RE_NONCE.match(nonce) and len(sig) == 64):
        record_bucket(ADMIN_FAILS, client_ip, 600.0)
        return False
    ts = int(ts_str)
    now = time.time()
    if abs(now - ts) > 65:
        record_bucket(ADMIN_FAILS, client_ip, 600.0)
        return False
    body_hash = hashlib.sha256(body).hexdigest()
    msg = f"{method}|{path}|{ts_str}|{nonce}|{body_hash}".encode("utf-8")
    expected = hmac.new(ADMIN_SECRET, msg, hashlib.sha256).hexdigest()
    if not hmac.compare_digest(expected, sig):
        record_bucket(ADMIN_FAILS, client_ip, 600.0)
        return False
    replayed = False
    with MEM_LOCK:
        # Evict old nonces and reject replays atomically.
        if len(USED_NONCES) > 1024:
            for k in [k for k, exp in USED_NONCES.items() if exp < now]:
                USED_NONCES.pop(k, None)
        if nonce in USED_NONCES and USED_NONCES[nonce] >= now:
            replayed = True
        else:
            USED_NONCES[nonce] = now + 130.0
    if replayed:
        record_bucket(ADMIN_FAILS, client_ip, 600.0)
        return False
    return True


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "nginx"
    sys_version = ""

    def log_message(self, fmt: str, *args) -> None:
        return

    def send_json(self, status: int, obj: dict) -> None:
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def read_json_body(self, max_len: int = 8192) -> tuple[bytes, dict] | None:
        try:
            length = int(self.headers.get("Content-Length", "0"))
            if length < 0 or length > max_len:
                return None
            raw = self.rfile.read(length) if length > 0 else b"{}"
            if len(raw) != length and length > 0:
                return None
            data = json.loads(raw.decode("utf-8"))
            if not isinstance(data, dict):
                return None
            return raw, data
        except Exception:
            return None

    def do_GET(self) -> None:
        if self.path == "/api/health":
            self.send_json(200, {"ok": True, "service": "robroute"})
            return
        if self.path == "/api/version":
            if not os.path.isfile(RELEASE_JSON):
                self.send_json(404, {"error": "no release"})
                return
            with open(RELEASE_JSON, "rb") as f:
                body = f.read()
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path == "/downloads/RobRoute.exe":
            if not os.path.isfile(RELEASE_EXE):
                self.send_json(404, {"error": "missing binary"})
                return
            with open(RELEASE_EXE, "rb") as f:
                st = os.fstat(f.fileno())
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(st.st_size))
                self.send_header("Connection", "close")
                self.end_headers()
                while True:
                    chunk = f.read(65536)
                    if not chunk:
                        break
                    self.wfile.write(chunk)
            return
        self.send_json(404, {"error": "not found"})

    def do_POST(self) -> None:
        if self.path == "/api/activate":
            self.handle_activate()
        elif self.path == "/api/sync":
            self.handle_sync()
        elif self.path.startswith("/api/admin/"):
            self.handle_admin()
        else:
            self.send_json(404, {"error": "not found"})

    def handle_activate(self) -> None:
        client_ip = self.client_address[0]
        if not check_bucket(FAILS, client_ip, 300.0, 10):
            self.send_json(429, {"ok": False, "error": "Слишком много попыток — подожди 5 минут"})
            return
        parsed = self.read_json_body(4096)
        if not parsed:
            record_bucket(FAILS, client_ip, 300.0)
            self.send_json(400, {"ok": False, "error": "Неверный формат запроса"})
            return
        _, data = parsed
        code = str(data.get("code", "")).strip().upper()
        hwid = str(data.get("hwid", "")).strip().lower()
        pubkey = str(data.get("pubkey", "")).strip()
        if not (RE_CODE.match(code) and RE_HWID.match(hwid) and RE_PUBKEY.match(pubkey)):
            record_bucket(FAILS, client_ip, 300.0)
            self.send_json(400, {"ok": False, "error": "Неверный формат ключа"})
            return

        now = int(time.time())
        status_code = 500
        resp_obj: dict = {"ok": False, "error": "Внутренняя ошибка сервера"}
        failed = False
        try:
            with state_lock():
                conn = db_conn()
                try:
                    row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
                    if not row or row["status"] == "owner":
                        failed = True
                        status_code, resp_obj = 403, {"ok": False, "error": "Ключ не найден"}
                    elif row["status"] == "revoked":
                        failed = True
                        status_code, resp_obj = 403, {"ok": False, "error": "Этот ключ отключён владельцем"}
                    elif row["status"] == "expired" or (row["expires_at"] > 0 and row["expires_at"] < now):
                        conn.execute(
                            "UPDATE keys SET status='expired', pubkey='', tunnel_ip='' WHERE code=?",
                            (code,),
                        )
                        conn.commit()
                        failed = True
                        status_code, resp_obj = 403, {"ok": False, "error": "Срок действия ключа истёк"}
                    elif row["hwid"] and row["hwid"] != hwid:
                        failed = True
                        status_code, resp_obj = 403, {"ok": False, "error": "Ключ уже активирован на другом ПК"}
                    else:
                        # Expire any stale active rows for this pubkey before duplicate check so re-activation is instant.
                        stale = conn.execute(
                            "SELECT code, pubkey FROM keys WHERE pubkey=? AND status='active' AND expires_at > 0 AND expires_at < ?",
                            (pubkey, now),
                        ).fetchall()
                        if stale:
                            for st_row in stale:
                                if st_row["pubkey"]:
                                    subprocess.run(
                                        ["wg", "set", "rrgame", "peer", st_row["pubkey"], "remove"],
                                        check=False,
                                    )
                                conn.execute(
                                    "UPDATE keys SET status='expired', pubkey='', tunnel_ip='' WHERE code=?",
                                    (st_row["code"],),
                                )
                            conn.commit()
                            sync_wg_conf(conn)
                        # Check duplicate pubkey ONLY against currently active/owner slots BEFORE touching WG!
                        dup = conn.execute(
                            "SELECT code FROM keys WHERE pubkey=? AND code != ? AND status IN ('active','owner')",
                            (pubkey, code),
                        ).fetchone()
                        active_count = conn.execute(
                            "SELECT COUNT(*) FROM keys WHERE status='active'"
                        ).fetchone()[0]
                        if dup:
                            failed = True
                            status_code, resp_obj = 409, {"ok": False, "error": "Этот ПК уже привязан к активному ключу"}
                        elif row["status"] == "new" and active_count >= MAX_ACTIVE:
                            failed = True
                            status_code, resp_obj = 403, {"ok": False, "error": "Достигнут лимит мест на сервере"}
                        else:
                            tunnel_ip = row["tunnel_ip"] or allocate_ip(conn)
                            if not tunnel_ip:
                                status_code, resp_obj = 503, {"ok": False, "error": "Нет свободных адресов на сервере"}
                            else:
                                activated_at = row["activated_at"] or now
                                expires_at = row["expires_at"]
                                if row["status"] == "new" and row["max_days"] > 0:
                                    expires_at = now + int(row["max_days"]) * 86400
                                old_pub = row["pubkey"]
                                subprocess.run(
                                    ["wg", "set", "rrgame", "peer", pubkey, "allowed-ips", f"{tunnel_ip}/32"],
                                    check=True,
                                )
                                if old_pub and old_pub != pubkey:
                                    subprocess.run(
                                        ["wg", "set", "rrgame", "peer", old_pub, "remove"],
                                        check=False,
                                    )
                                conn.execute(
                                    """
                                    UPDATE keys
                                    SET status='active', activated_at=?, expires_at=?, hwid=?, pubkey=?, tunnel_ip=?
                                    WHERE code=?
                                    """,
                                    (activated_at, expires_at, hwid, pubkey, tunnel_ip, code),
                                )
                                conn.commit()
                                sync_wg_conf(conn)
                                status_code = 200
                                resp_obj = {
                                    "ok": True,
                                    "tunnel_ip": tunnel_ip,
                                    "label": row["label"],
                                    "expires_at": expires_at,
                                    "days_left": days_left_of(expires_at, now),
                                    "server_ip": SERVER_IP,
                                    "wg_port": WG_PORT,
                                    "cloak_port": CLOAK_PORT,
                                    "server_pub": SERVER_PUB,
                                    "cloak_psk": CLOAK_PSK,
                                    "allow_discord": False,
                                    "servers": load_servers_catalog(),
                                }
                finally:
                    conn.close()
        except Exception:
            status_code, resp_obj = 500, {"ok": False, "error": "Внутренняя ошибка сервера"}
        if failed:
            record_bucket(FAILS, client_ip, 300.0)
        self.send_json(status_code, resp_obj)

    def handle_sync(self) -> None:
        client_ip = self.client_address[0]
        if not check_bucket(FAILS, client_ip, 300.0, 20):
            self.send_json(429, {"ok": False, "error": "Слишком частые запросы"})
            return
        parsed = self.read_json_body(4096)
        if not parsed:
            record_bucket(FAILS, client_ip, 300.0)
            self.send_json(400, {"ok": False, "error": "Неверный запрос"})
            return
        raw_body, data = parsed
        code = str(data.get("code", "")).strip().upper()
        hwid = str(data.get("hwid", "")).strip().lower()
        pubkey = str(data.get("pubkey", "")).strip()
        if not (RE_CODE.match(code) and RE_HWID.match(hwid) and RE_PUBKEY.match(pubkey)):
            record_bucket(FAILS, client_ip, 300.0)
            self.send_json(400, {"ok": False, "error": "Неверный запрос"})
            return

        now = int(time.time())
        status_code = 200
        failed = False
        has_owner_hmac = bool(self.headers.get("X-RR-Sig")) and verify_admin_auth(
            "POST", "/api/sync", self.headers, raw_body, client_ip
        )
        resp_obj: dict = {"ok": False, "status": "revoked", "error": "Ключ не найден"}
        try:
            with state_lock():
                conn = db_conn()
                try:
                    row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
                    if not row:
                        failed = True
                        resp_obj = {"ok": False, "status": "revoked", "error": "Ключ не найден"}
                    elif row["status"] == "owner":
                        if row["pubkey"] != pubkey or not has_owner_hmac:
                            failed = True
                            status_code = 403
                            resp_obj = {"ok": False, "status": "revoked", "error": "Нет доступа"}
                        else:
                            resp_obj = {
                                "ok": True,
                                "status": "owner",
                                "label": row["label"],
                                "tunnel_ip": row["tunnel_ip"],
                                "expires_at": 0,
                                "days_left": -1,
                                "cloak_psk": CLOAK_PSK,
                                "allow_discord": True,
                                "servers": load_servers_catalog(),
                            }
                    elif row["status"] == "revoked":
                        failed = True
                        resp_obj = {"ok": False, "status": "revoked", "error": "Ключ отключён владельцем"}
                    elif row["status"] == "expired" or (row["expires_at"] > 0 and row["expires_at"] < now):
                        failed = True
                        if row["status"] == "active":
                            if row["pubkey"]:
                                subprocess.run(
                                    ["wg", "set", "rrgame", "peer", row["pubkey"], "remove"],
                                    check=False,
                                )
                            conn.execute(
                                "UPDATE keys SET status='expired', pubkey='', tunnel_ip='' WHERE code=?",
                                (code,),
                            )
                            conn.commit()
                            sync_wg_conf(conn)
                        resp_obj = {"ok": False, "status": "expired", "error": "Срок действия ключа истёк"}
                    elif row["status"] != "active" or not row["hwid"] or row["hwid"] != hwid:
                        failed = True
                        resp_obj = {"ok": False, "status": "revoked", "error": "Ключ перепривязан к другому ПК"}
                    elif not row["pubkey"] or row["pubkey"] != pubkey or not row["tunnel_ip"]:
                        failed = True
                        resp_obj = {"ok": False, "status": "revoked", "error": "Ключ перепривязан к другому ПК"}
                    else:
                        resp_obj = {
                            "ok": True,
                            "status": "active",
                            "label": row["label"],
                            "tunnel_ip": row["tunnel_ip"],
                            "expires_at": row["expires_at"],
                            "days_left": days_left_of(row["expires_at"], now),
                            "cloak_psk": CLOAK_PSK,
                            "allow_discord": False,
                            "servers": load_servers_catalog(),
                        }
                finally:
                    conn.close()
        except Exception:
            status_code, resp_obj = 500, {"ok": False, "error": "Внутренняя ошибка сервера"}
        if failed:
            record_bucket(FAILS, client_ip, 300.0)
        self.send_json(status_code, resp_obj)

    def handle_admin(self) -> None:
        client_ip = self.client_address[0]
        parsed = self.read_json_body(8192)
        if not parsed:
            self.send_json(400, {"ok": False, "error": "bad request"})
            return
        raw, data = parsed
        if not verify_admin_auth("POST", self.path, self.headers, raw, client_ip):
            self.send_json(403, {"ok": False, "error": "Доступ запрещён"})
            return

        now = int(time.time())
        status_code = 200
        resp_obj: dict = {"ok": False, "error": "Неизвестная команда"}
        try:
            with state_lock():
                conn = db_conn()
                try:
                    if self.path == "/api/admin/overview":
                        hs = wg_handshakes()
                        rows = conn.execute(
                            "SELECT * FROM keys WHERE status != 'owner' ORDER BY created_at DESC"
                        ).fetchall()
                        items = []
                        online_cnt = 0
                        active_cnt = 0
                        new_cnt = 0
                        for r in rows:
                            st = r["status"]
                            if st == "active" and r["expires_at"] > 0 and r["expires_at"] < now:
                                st = "expired"
                            if st == "active":
                                active_cnt += 1
                            elif st == "new":
                                new_cnt += 1
                            last_ts = hs.get(r["pubkey"], 0) if r["pubkey"] else 0
                            ago = max(0, now - last_ts) if last_ts > 0 else -1
                            is_online = last_ts > 0 and ago < 180
                            if is_online:
                                online_cnt += 1
                            items.append(
                                {
                                    "code": r["code"],
                                    "label": r["label"],
                                    "status": st,
                                    "ip": r["tunnel_ip"] or "",
                                    "days_left": days_left_of(r["expires_at"], now)
                                    if st == "active"
                                    else ((-1 if int(r["max_days"] or 0) <= 0 else int(r["max_days"])) if st == "new" else 0),
                                    "online": is_online,
                                    "ago": ago,
                                }
                            )
                        resp_obj = {
                            "ok": True,
                            "online": online_cnt,
                            "active": active_cnt,
                            "max_active": MAX_ACTIVE,
                            "new_count": new_cnt,
                            "keys": items,
                        }
                    elif self.path == "/api/admin/create":
                        label = re.sub(r"[\r\n\t]+", " ", str(data.get("label", ""))).strip()[:28]
                        max_days = int(data.get("max_days", 30))
                        if not label or max_days < 0 or max_days > 3650:
                            status_code, resp_obj = 400, {"ok": False, "error": "Укажи имя друга"}
                        else:
                            code = gen_code(conn)
                            conn.execute(
                                "INSERT INTO keys (code, label, status, max_days, created_at) VALUES (?, ?, 'new', ?, ?)",
                                (code, label, max_days, now),
                            )
                            conn.commit()
                            resp_obj = {"ok": True, "code": code, "label": label, "max_days": max_days}
                    elif self.path == "/api/admin/extend":
                        code = str(data.get("code", "")).strip().upper()
                        days = int(data.get("days", 30))
                        row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
                        if not row or row["status"] in ("owner", "revoked") or days <= 0 or days > 3650:
                            status_code, resp_obj = 400, {"ok": False, "error": "Неверный ключ или срок"}
                        elif (row["status"] == "active" and int(row["expires_at"] or 0) <= 0) or (
                            row["status"] == "new" and int(row["max_days"] or 0) <= 0
                        ):
                            status_code, resp_obj = 400, {"ok": False, "error": "Ключ уже бессрочный"}
                        elif row["status"] == "new":
                            new_max = int(row["max_days"] or 0) + days
                            conn.execute(
                                "UPDATE keys SET max_days=? WHERE code=?",
                                (new_max, code),
                            )
                            conn.commit()
                            resp_obj = {"ok": True, "expires_at": 0, "days_left": new_max}
                        else:
                            base = max(now, int(row["expires_at"] or 0))
                            new_exp = base + days * 86400
                            new_st = row["status"]
                            tip = row["tunnel_ip"] or ""
                            pub = row["pubkey"] or ""
                            if new_st == "expired":
                                if pub:
                                    if not tip:
                                        tip = allocate_ip(conn) or ""
                                    if not tip:
                                        status_code, resp_obj = 503, {"ok": False, "error": "Нет свободных слотов"}
                                        new_st = ""
                                    else:
                                        new_st = "active"
                                        subprocess.run(
                                            ["wg", "set", "rrgame", "peer", pub, "allowed-ips", f"{tip}/32"],
                                            check=False,
                                        )
                                else:
                                    # Peer was wiped on expiry: reset to fresh 'new' key with extended term
                                    conn.execute(
                                        "UPDATE keys SET status='new', hwid='', pubkey='', tunnel_ip='', expires_at=0, max_days=? WHERE code=?",
                                        (days, code),
                                    )
                                    conn.commit()
                                    resp_obj = {"ok": True, "expires_at": 0, "days_left": days}
                                    new_st = ""
                            if new_st:
                                conn.execute(
                                    "UPDATE keys SET status=?, tunnel_ip=?, expires_at=? WHERE code=?",
                                    (new_st, tip, new_exp, code),
                                )
                                conn.commit()
                                if row["status"] == "expired" and new_st == "active":
                                    sync_wg_conf(conn)
                                resp_obj = {
                                    "ok": True,
                                    "expires_at": new_exp,
                                    "days_left": days_left_of(new_exp, now),
                                }
                    elif self.path == "/api/admin/revoke":
                        code = str(data.get("code", "")).strip().upper()
                        row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
                        if not row or row["status"] == "owner":
                            status_code, resp_obj = 400, {"ok": False, "error": "Ключ не найден"}
                        else:
                            if row["pubkey"]:
                                subprocess.run(
                                    ["wg", "set", "rrgame", "peer", row["pubkey"], "remove"],
                                    check=False,
                                )
                            conn.execute(
                                "UPDATE keys SET status='revoked', pubkey='', tunnel_ip='' WHERE code=?",
                                (code,),
                            )
                            conn.commit()
                            sync_wg_conf(conn)
                            resp_obj = {"ok": True}
                    elif self.path == "/api/admin/reset-pc":
                        code = str(data.get("code", "")).strip().upper()
                        row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
                        if not row or row["status"] == "owner":
                            status_code, resp_obj = 400, {"ok": False, "error": "Ключ не найден"}
                        else:
                            if row["pubkey"]:
                                subprocess.run(
                                    ["wg", "set", "rrgame", "peer", row["pubkey"], "remove"],
                                    check=False,
                                )
                            conn.execute(
                                "UPDATE keys SET status='new', hwid='', pubkey='', tunnel_ip='', activated_at=0, expires_at=0 WHERE code=?",
                                (code,),
                            )
                            conn.commit()
                            sync_wg_conf(conn)
                            resp_obj = {"ok": True}
                    else:
                        status_code, resp_obj = 404, {"ok": False, "error": "not found"}
                finally:
                    conn.close()
        except Exception:
            status_code, resp_obj = 500, {"ok": False, "error": "Внутренняя ошибка сервера"}
        self.send_json(status_code, resp_obj)


class SecureThreadingServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, addr, handler_cls, ssl_ctx: ssl.SSLContext):
        super().__init__(addr, handler_cls)
        self.ssl_ctx = ssl_ctx

    def process_request(self, request, client_address):
        if not CONN_SEM.acquire(blocking=False):
            with contextlib.suppress(OSError):
                request.close()
            return
        t = threading.Thread(
            target=self.process_request_thread,
            args=(request, client_address),
            daemon=True,
        )
        t.start()

    def process_request_thread(self, request, client_address):
        tls_sock = None
        try:
            request.settimeout(12.0)
            tls_sock = self.ssl_ctx.wrap_socket(request, server_side=True)
            tls_sock.settimeout(12.0)
            self.finish_request(tls_sock, client_address)
        except Exception:
            pass
        finally:
            with contextlib.suppress(OSError):
                if tls_sock is not None:
                    tls_sock.close()
                else:
                    request.close()
            CONN_SEM.release()


def main() -> None:
    init_runtime_config()
    init_db()
    threading.Thread(target=expire_sweep, daemon=True).start()
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(certfile=CERT_FILE, keyfile=KEY_FILE)
    httpd = SecureThreadingServer(("0.0.0.0", LISTEN_PORT), Handler, ctx)
    httpd.serve_forever()


if __name__ == "__main__":
    main()
