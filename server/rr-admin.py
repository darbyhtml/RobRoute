#!/usr/bin/env python3
"""
rr-admin v1.1: owner CLI for managing RobRoute friend invite keys & live status on VPS.
Shares inter-process fcntl.flock with robroute-api.py.
Usage:
  rr-admin new <Имя> [дней, 0=бессрочно]
  rr-admin list
  rr-admin extend <КОД> <дней>
  rr-admin revoke <КОД>
  rr-admin reset-pc <КОД>
  rr-admin status
"""
import contextlib
import fcntl
import math
import os
import re
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import time

DB_PATH = "/var/lib/robroute/keys.db"
LOCK_PATH = "/var/lib/robroute/state.lock"
WG_CONF = "/etc/wireguard/rrgame.conf"
ALPHABET = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ"


@contextlib.contextmanager
def state_lock():
    os.makedirs(os.path.dirname(LOCK_PATH), exist_ok=True)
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
    return conn


def sync_wg_conf(conn: sqlite3.Connection) -> None:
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


def wg_handshakes() -> dict[str, int]:
    out = subprocess.check_output(["wg", "show", "rrgame", "latest-handshakes"], text=True)
    res = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 2:
            res[parts[0]] = int(parts[1])
    return res


def gen_code(conn: sqlite3.Connection) -> str:
    for _ in range(32):
        p1 = "".join(secrets.choice(ALPHABET) for _ in range(4))
        p2 = "".join(secrets.choice(ALPHABET) for _ in range(4))
        code = f"ROB-{p1}-{p2}"
        if not conn.execute("SELECT 1 FROM keys WHERE code=?", (code,)).fetchone():
            return code
    raise RuntimeError("failed to generate code")


def cmd_new(label: str, days: int) -> None:
    with state_lock():
        conn = db_conn()
        code = gen_code(conn)
        conn.execute(
            "INSERT INTO keys (code, label, status, max_days, created_at) VALUES (?, ?, 'new', ?, ?)",
            (code, label, max(0, days), int(time.time())),
        )
        conn.commit()
        conn.close()
    term = f"{days} дн." if days > 0 else "бессрочно"
    print(f"Ключ создан:  {code}")
    print(f"Кому:         {label} ({term}, привязка к 1 ПК)")


def cmd_list() -> None:
    with state_lock():
        conn = db_conn()
        rows = conn.execute("SELECT * FROM keys ORDER BY status='owner' DESC, created_at ASC").fetchall()
        conn.close()
    hs = wg_handshakes()
    now = int(time.time())
    if not rows:
        print("Ключей пока нет.")
        return
    print(f"{'КОД':<15} {'ИМЯ':<15} {'СТАТУС':<9} {'СРОК':<10} {'IP':<14} {'СЕТЬ'}")
    print("-" * 82)
    for r in rows:
        st = {
            "owner": "владелец",
            "new": "новый",
            "active": "активен",
            "revoked": "отключён",
            "expired": "истёк",
        }.get(r["status"], r["status"])
        if r["status"] == "owner" or (r["status"] == "active" and r["expires_at"] == 0):
            term = "бессрочно"
        elif r["status"] == "new":
            term = f"{r['max_days']}д" if r["max_days"] > 0 else "бессрочно"
        elif r["expires_at"] > now:
            term = f"{int(math.ceil((r['expires_at'] - now) / 86400.0))}д"
        else:
            term = "—"
        net = "—"
        if r["pubkey"] and r["pubkey"] in hs and hs[r["pubkey"]] > 0:
            ago = max(0, now - hs[r["pubkey"]])
            if ago < 180:
                net = f"ОНЛАЙН ({ago}с)"
            elif ago < 3600:
                net = f"{ago // 60}м назад"
            else:
                net = f"{ago // 3600}ч назад"
        print(f"{r['code']:<15} {r['label'][:14]:<15} {st:<9} {term:<10} {(r['tunnel_ip'] or '—'):<14} {net}")


def cmd_extend(code: str, days: int) -> None:
    code = code.strip().upper()
    now = int(time.time())
    with state_lock():
        conn = db_conn()
        row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
        if not row or row["status"] == "owner":
            print(f"Ключ {code} не найден.")
            sys.exit(1)
        base = max(now, int(row["expires_at"] or 0))
        new_exp = base + max(1, days) * 86400
        new_st = (
            "new"
            if row["status"] == "expired" and (not row["pubkey"] or not row["tunnel_ip"])
            else ("active" if row["status"] == "expired" else row["status"])
        )
        conn.execute("UPDATE keys SET status=?, expires_at=? WHERE code=?", (new_st, new_exp, code))
        conn.commit()
        conn.close()
    print(f"Ключ {code} ({row['label']}) продлён на +{days} дн.")


def cmd_revoke(code: str) -> None:
    code = code.strip().upper()
    with state_lock():
        conn = db_conn()
        row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
        if not row:
            print(f"Ключ {code} не найден.")
            sys.exit(1)
        if row["status"] == "owner":
            print("Нельзя отключить ключ владельца.")
            sys.exit(1)
        if row["pubkey"]:
            subprocess.run(["wg", "set", "rrgame", "peer", row["pubkey"], "remove"], check=False)
        conn.execute("UPDATE keys SET status='revoked', pubkey='', tunnel_ip='' WHERE code=?", (code,))
        conn.commit()
        sync_wg_conf(conn)
        conn.close()
    print(f"Ключ {code} ({row['label']}) отключён. Доступ закрыт моментально.")


def cmd_reset_pc(code: str) -> None:
    code = code.strip().upper()
    with state_lock():
        conn = db_conn()
        row = conn.execute("SELECT * FROM keys WHERE code=?", (code,)).fetchone()
        if not row:
            print(f"Ключ {code} не найден.")
            sys.exit(1)
        if row["status"] == "owner":
            print("Нельзя сбросить ключ владельца.")
            sys.exit(1)
        if row["pubkey"]:
            subprocess.run(["wg", "set", "rrgame", "peer", row["pubkey"], "remove"], check=False)
        conn.execute(
            "UPDATE keys SET status='new', hwid='', pubkey='', tunnel_ip='', activated_at=0, expires_at=0 WHERE code=?",
            (code,),
        )
        conn.commit()
        sync_wg_conf(conn)
        conn.close()
    print(f"Привязка ПК для {code} ({row['label']}) сброшена — можно активировать на новом ПК.")


def cmd_status() -> None:
    with state_lock():
        conn = db_conn()
        total_active = conn.execute("SELECT COUNT(*) FROM keys WHERE status='active'").fetchone()[0]
        total_new = conn.execute("SELECT COUNT(*) FROM keys WHERE status='new'").fetchone()[0]
        conn.close()
    hs = wg_handshakes()
    now = int(time.time())
    online = sum(1 for ts in hs.values() if ts > 0 and (now - ts) < 180)
    print(f"Онлайн сейчас:  {online}")
    print(f"Друзей активно: {total_active} / 50 (свободных инвайтов: {total_new})")


def main() -> None:
    if len(sys.argv) < 2:
        print(__doc__.strip())
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "new" and len(sys.argv) >= 3:
        days = int(sys.argv[3]) if len(sys.argv) >= 4 else 0
        cmd_new(sys.argv[2], days)
    elif cmd == "list":
        cmd_list()
    elif cmd == "extend" and len(sys.argv) >= 4:
        cmd_extend(sys.argv[2], int(sys.argv[3]))
    elif cmd == "revoke" and len(sys.argv) >= 3:
        cmd_revoke(sys.argv[2])
    elif cmd == "reset-pc" and len(sys.argv) >= 3:
        cmd_reset_pc(sys.argv[2])
    elif cmd == "status":
        cmd_status()
    else:
        print(__doc__.strip())
        sys.exit(2)


if __name__ == "__main__":
    main()
