#!/usr/bin/env python3
"""Manage NPM Proxy Host 6 (kos.laevateinn.duckdns.org) for KnowledgeOS on k3s."""
from __future__ import annotations

import argparse
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import time

KUBECTL = os.environ.get("KUBECTL") or shutil.which("kubectl") or "kubectl"
NPM_DEPLOY = "deployment/nginx-proxy-manager"
NPM_NS = "edge"
NPM_PYTHON = "/opt/certbot/bin/python3"
APP_NS = "apps"

DOMAIN = "kos.laevateinn.duckdns.org"
ORIGIN = f"https://{DOMAIN}"
ORIGIN_KEY = "KNOWLEDGEOS_TRUSTED_ORIGIN"

TIMERS = (
    "k3s-observability-monitor.timer",
    "k3s-incident-monitor.timer",
    "k3s-incident-worker.timer",
)

EXISTING_ROUTES = (
    ("immich.laevateinn.duckdns.org", "/api/server/ping", 200),
    ("vw.laevateinn.duckdns.org", "/alive", 200),
    ("cctv.laevateinn.duckdns.org", "/api/version", 401),
    ("adguard.laevateinn.duckdns.org", "/login.html", 200),
)

POD_PROGRAM = r'''
import json, os, shutil, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path

DB = Path('/data/database.sqlite')
CONF = Path('/data/nginx/proxy_host/6.conf')
BACKUPS = Path('/data/route-backups/knowledgeos')
CERT_DIR = Path('/etc/letsencrypt/live/npm-17')
DOMAIN = 'kos.laevateinn.duckdns.org'
SERVICE_HOST = 'knowledgeos-frontend.apps.svc.cluster.local'
SERVICE_PORT = 8080

CONF_CONTENT = f"""# ------------------------------------------------------------
# {DOMAIN}
# ------------------------------------------------------------



map $scheme $hsts_header {{
    https   "max-age=63072000; preload";
}}

server {{
  set $forward_scheme http;
  set $server         "{SERVICE_HOST}";
  set $port           {SERVICE_PORT};

  listen 80;
listen [::]:80;

listen 443 ssl;
listen [::]:443 ssl;


  server_name {DOMAIN};

  http2 on;


  # Let's Encrypt SSL
  include conf.d/include/letsencrypt-acme-challenge.conf;
  include conf.d/include/ssl-cache.conf;
  include conf.d/include/ssl-ciphers.conf;
  ssl_certificate /etc/letsencrypt/live/npm-17/fullchain.pem;
  ssl_certificate_key /etc/letsencrypt/live/npm-17/privkey.pem;






  # Block Exploits
  include conf.d/include/block-exploits.conf;







    # Force SSL

    set $trust_forwarded_proto "F";

    include conf.d/include/force-ssl.conf;




proxy_set_header Upgrade $http_upgrade;
proxy_set_header Connection $http_connection;
proxy_http_version 1.1;


  access_log /data/logs/proxy-host-6_access.log proxy;
  error_log /data/logs/proxy-host-6_error.log warn;







  location / {{







    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $http_connection;
    proxy_http_version 1.1;


    # Proxy!
    include conf.d/include/proxy.conf;
  }}


  # Custom
  include /data/nginx/custom/server_proxy[.]conf;
}}
"""

def fail(msg):
    raise RuntimeError(msg)

def read_state():
    with sqlite3.connect('file:' + str(DB) + '?mode=ro', uri=True, timeout=10) as db:
        row = db.execute(
            'SELECT id, domain_names, forward_scheme, forward_host, forward_port, '
            'certificate_id, ssl_forced, caching_enabled, block_exploits, '
            'allow_websocket_upgrade, http2_support, hsts_enabled, hsts_subdomains, '
            'enabled, is_deleted FROM proxy_host WHERE id=6'
        ).fetchone()
        cert = db.execute(
            'SELECT id, nice_name, expires_on, is_deleted FROM certificate WHERE id=17'
        ).fetchone()
    if row is None:
        fail('NPM Proxy Host 6 is absent')
    if cert is None or cert[3] != 0:
        fail('NPM Certificate 17 is absent or deleted')
    return {
        'id': row[0],
        'domains': json.loads(row[1]),
        'forward_scheme': row[2],
        'forward_host': row[3],
        'forward_port': row[4],
        'certificate_id': row[5],
        'ssl_forced': row[6],
        'caching_enabled': row[7],
        'block_exploits': row[8],
        'allow_websocket_upgrade': row[9],
        'http2_support': row[10],
        'hsts_enabled': row[11],
        'hsts_subdomains': row[12],
        'enabled': row[13],
        'is_deleted': row[14],
        'conf_exists': CONF.exists(),
        'cert_expires_on': cert[2],
        'cert_files_ready': (CERT_DIR / 'fullchain.pem').exists() and (CERT_DIR / 'privkey.pem').exists(),
    }

def atomic_write(path, content):
    fd, temp_name = tempfile.mkstemp(prefix='.' + path.name + '-', dir=str(path.parent))
    try:
        with os.fdopen(fd, 'w', encoding='utf-8') as f:
            f.write(content)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(temp_name, 0o644)
        os.replace(temp_name, path)
    finally:
        if os.path.exists(temp_name):
            os.unlink(temp_name)

def backup_state(tag):
    BACKUPS.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(BACKUPS, 0o700)
    prefix = f"{tag}-{time.strftime('%Y%m%dT%H%M%S', time.gmtime())}-"
    directory = Path(tempfile.mkdtemp(prefix=prefix, dir=BACKUPS))
    src = sqlite3.connect(str(DB), timeout=15)
    dst = sqlite3.connect(str(directory / 'database.sqlite'), timeout=15)
    try:
        src.backup(dst)
    finally:
        dst.close()
        src.close()
    os.chmod(directory / 'database.sqlite', 0o600)
    if CONF.exists():
        shutil.copy2(CONF, directory / '6.conf')
        os.chmod(directory / '6.conf', 0o600)
    return directory

def restore_backup(directory):
    columns = (
        'forward_scheme', 'forward_host', 'forward_port', 'certificate_id',
        'ssl_forced', 'caching_enabled', 'block_exploits', 'allow_websocket_upgrade',
        'http2_support', 'hsts_enabled', 'hsts_subdomains', 'enabled',
        'is_deleted', 'modified_on',
    )
    with sqlite3.connect('file:' + str(directory / 'database.sqlite') + '?mode=ro', uri=True) as src:
        row = src.execute(f"SELECT {', '.join(columns)} FROM proxy_host WHERE id=6").fetchone()
    if row is None:
        fail('Backup does not contain Proxy Host 6')
    with sqlite3.connect(str(DB), timeout=15) as dst:
        assignments = ', '.join(f'{column}=?' for column in columns)
        if dst.execute(f'UPDATE proxy_host SET {assignments} WHERE id=6', row).rowcount != 1:
            fail('Failed to restore Proxy Host 6')
    conf_bak = directory / '6.conf'
    if conf_bak.exists():
        shutil.copy2(conf_bak, CONF)
        os.chmod(CONF, 0o644)
    elif CONF.exists():
        CONF.unlink()

def test_and_reload_nginx():
    subprocess.run(['nginx', '-t'], check=True, capture_output=True, text=True)
    subprocess.run(['nginx', '-s', 'reload'], check=True, capture_output=True, text=True)

def main():
    action = sys.argv[1]
    state = read_state()
    if state['domains'] != [DOMAIN]:
        fail(f"Unexpected domains on Proxy Host 6: {state['domains']}")
    if action == 'check':
        print(json.dumps(state))
        return

    if action == 'enable':
        if not state['cert_files_ready']:
            fail('Certificate npm-17 files missing')
        backup = backup_state('enable')
        now = time.strftime('%Y-%m-%d %H:%M:%S', time.gmtime())
        try:
            with sqlite3.connect(str(DB), timeout=15, isolation_level=None) as db:
                db.execute('PRAGMA busy_timeout=15000')
                db.execute('BEGIN IMMEDIATE')
                res = db.execute(
                    'UPDATE proxy_host SET forward_scheme=?, forward_host=?, forward_port=?, '
                    'certificate_id=?, ssl_forced=?, caching_enabled=?, block_exploits=?, '
                    'allow_websocket_upgrade=?, http2_support=?, hsts_enabled=?, '
                    'hsts_subdomains=?, enabled=?, is_deleted=?, modified_on=? '
                    'WHERE id=6',
                    ('http', SERVICE_HOST, SERVICE_PORT, 17, 1, 0, 1, 1, 1, 0, 0, 1, 0, now),
                )
                if res.rowcount != 1:
                    db.execute('ROLLBACK')
                    fail('Failed to update Proxy Host 6')
                db.execute('COMMIT')
            atomic_write(CONF, CONF_CONTENT)
            test_and_reload_nginx()
        except Exception as exc:
            restore_backup(backup)
            test_and_reload_nginx()
            fail(f'Enable failed and rolled back: {exc}')
        print(json.dumps({'action': 'enable', 'backup': str(backup), 'state': read_state()}))
        return

    if action == 'disable':
        backup = backup_state('disable')
        now = time.strftime('%Y-%m-%d %H:%M:%S', time.gmtime())
        try:
            with sqlite3.connect(str(DB), timeout=15, isolation_level=None) as db:
                db.execute('PRAGMA busy_timeout=15000')
                db.execute('BEGIN IMMEDIATE')
                res = db.execute(
                    'UPDATE proxy_host SET enabled=0, is_deleted=1, modified_on=? WHERE id=6',
                    (now,),
                )
                if res.rowcount != 1:
                    db.execute('ROLLBACK')
                    fail('Failed to disable Proxy Host 6')
                db.execute('COMMIT')
            if CONF.exists():
                CONF.unlink()
            test_and_reload_nginx()
        except Exception as exc:
            restore_backup(backup)
            test_and_reload_nginx()
            fail(f'Disable failed and rolled back: {exc}')
        print(json.dumps({'action': 'disable', 'backup': str(backup), 'state': read_state()}))
        return

    if action == 'restore':
        backup = BACKUPS / sys.argv[2]
        if backup.parent != BACKUPS or not backup.name.startswith('enable-'):
            fail('Invalid KnowledgeOS enable backup')
        restore_backup(backup)
        test_and_reload_nginx()
        print(json.dumps({'action': 'restore', 'state': read_state()}))
        return

    fail(f'Unknown action: {action}')

main()
'''


def run_cmd(args: list[str], *, capture: bool = True, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(args, check=check, capture_output=capture, text=True)


def run_npm_pod(action: str, *arguments: str) -> dict:
    proc = run_cmd([KUBECTL, "-n", NPM_NS, "exec", NPM_DEPLOY, "--", NPM_PYTHON, "-c", POD_PROGRAM, action, *arguments], check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"NPM pod action '{action}' failed (rc={proc.returncode}): {proc.stderr.strip()}")
    return json.loads(proc.stdout.strip())


def get_configured_origin() -> str:
    result = run_cmd([KUBECTL, "-n", APP_NS, "get", "configmap", "knowledgeos-config", "-o", "json"])
    return json.loads(result.stdout)["data"][ORIGIN_KEY]


def patch_origin(previous: str, desired: str) -> None:
    path = f"/data/{ORIGIN_KEY}"
    patch = [
        {"op": "test", "path": path, "value": previous},
        {"op": "replace", "path": path, "value": desired},
    ]
    run_cmd([
        KUBECTL, "-n", APP_NS, "patch", "configmap", "knowledgeos-config",
        "--type=json", "-p", json.dumps(patch),
    ])


def restart_backend() -> None:
    deployment = "deployment/knowledgeos-backend"
    run_cmd([KUBECTL, "-n", APP_NS, "rollout", "restart", deployment])
    run_cmd([KUBECTL, "-n", APP_NS, "rollout", "status", deployment, "--timeout=120s"])


def verify_running_origin(expected: str) -> None:
    origin = run_cmd([
        KUBECTL, "-n", APP_NS, "exec", "deployment/knowledgeos-backend", "-c", "backend",
        "--", "printenv", ORIGIN_KEY,
    ]).stdout.strip()
    if origin != expected:
        raise RuntimeError("The running rehearsal backend does not use the expected Trusted Origin")


def record_timers() -> dict[str, tuple[str, str]]:
    state: dict[str, tuple[str, str]] = {}
    for timer in TIMERS:
        enabled = run_cmd(["systemctl", "--user", "is-enabled", timer], check=False).stdout.strip()
        active = run_cmd(["systemctl", "--user", "is-active", timer], check=False).stdout.strip()
        state[timer] = (enabled, active)
        print(f"Timer {timer}: enabled={enabled} active={active}")
    return state


def pause_active_timers(orig: dict[str, tuple[str, str]]) -> None:
    for timer, (_, active) in orig.items():
        if active == "active":
            run_cmd(["systemctl", "--user", "stop", timer])
            svc = timer.removesuffix(".timer") + ".service"
            for _ in range(60):
                svc_state = run_cmd(["systemctl", "--user", "is-active", svc], check=False).stdout.strip()
                if svc_state != "activating":
                    break
                time.sleep(1)
            else:
                raise RuntimeError(f"Timeout waiting for {svc} to finish before mutation")


def restore_timers(orig: dict[str, tuple[str, str]]) -> None:
    errors: list[str] = []
    for timer, (orig_enabled, orig_active) in orig.items():
        if orig_active == "active":
            res = run_cmd(["systemctl", "--user", "start", timer], check=False)
            if res.returncode != 0:
                errors.append(f"failed to start {timer}")
        cur_enabled = run_cmd(["systemctl", "--user", "is-enabled", timer], check=False).stdout.strip()
        cur_active = run_cmd(["systemctl", "--user", "is-active", timer], check=False).stdout.strip()
        if (cur_enabled, cur_active) != (orig_enabled, orig_active):
            errors.append(
                f"{timer} mismatch: expected ({orig_enabled}, {orig_active}), got ({cur_enabled}, {cur_active})"
            )
    timers_out = run_cmd(["systemctl", "--user", "list-timers", "--all", "--no-pager"], check=False)
    if timers_out.returncode != 0:
        errors.append("failed to verify systemd timer schedule")
    for line in timers_out.stdout.splitlines():
        if line.startswith("NEXT") or "k3s-" in line:
            print(line)
    if errors:
        raise RuntimeError("; ".join(errors))


def loopback_request(
    scheme: str,
    domain: str,
    path: str,
    *,
    method: str = "GET",
    headers: dict[str, str] | None = None,
    body: str | None = None,
) -> tuple[int, dict[str, list[str]], str]:
    """Send an HTTP/HTTPS request to loopback NPM with full TLS SNI/cert verification in-process."""
    req_headers = {"Host": domain}
    if headers:
        req_headers.update(headers)
    if scheme == "https":
        ctx = ssl.create_default_context()
        raw_sock = socket.create_connection(("127.0.0.1", 443), timeout=10)
        tls_sock = ctx.wrap_socket(raw_sock, server_hostname=domain)
        conn = http.client.HTTPSConnection("127.0.0.1", 443, timeout=10, context=ctx)
        conn.sock = tls_sock
    else:
        conn = http.client.HTTPConnection("127.0.0.1", 80, timeout=10)
    try:
        conn.request(method, path, body=body.encode("utf-8") if body is not None else None, headers=req_headers)
        resp = conn.getresponse()
        resp_body = resp.read().decode("utf-8", errors="replace")
        resp_headers: dict[str, list[str]] = {}
        for k, v in resp.getheaders():
            resp_headers.setdefault(k.lower(), []).append(v)
        return resp.status, resp_headers, resp_body
    finally:
        conn.close()


def verify_existing_routes() -> None:
    for domain, path, expected in EXISTING_ROUTES:
        code, _, _ = loopback_request("https", domain, path)
        if code != expected:
            raise RuntimeError(f"Existing route regression: https://{domain}{path} returned {code}, expected {expected}")
    print("Existing 4 HTTPS routes PASS (immich=200, vw=200, cctv=401, adguard=200)")


def verify_knowledgeos_https(editor_key: str, rounds: int = 3) -> None:
    for r in range(1, rounds + 1):
        # 1. HTTP -> HTTPS redirect
        code, headers, _ = loopback_request("http", DOMAIN, "/")
        locations = headers.get("location", [])
        if code not in (301, 302, 308) or not any(loc.startswith(f"https://{DOMAIN}") for loc in locations):
            raise RuntimeError(f"Round {r}: HTTP redirect failed (code={code})")

        # 2. HTTPS SPA root
        code, _, body = loopback_request("https", DOMAIN, "/")
        if code != 200 or "<html" not in body.lower():
            raise RuntimeError(f"Round {r}: HTTPS SPA root failed (code={code})")

        # 3. /healthz and /api/health
        code, _, body = loopback_request("https", DOMAIN, "/healthz")
        if code != 200 or body.strip() != "ok":
            raise RuntimeError(f"Round {r}: /healthz failed (code={code})")

        code, _, body = loopback_request("https", DOMAIN, "/api/health")
        if code != 200 or json.loads(body).get("status") != "ok":
            raise RuntimeError(f"Round {r}: /api/health failed (code={code})")

        # 4. Unauthenticated boundaries
        code, _, _ = loopback_request("https", DOMAIN, "/api/tree")
        if code != 401:
            raise RuntimeError(f"Round {r}: unauth /api/tree returned {code}, expected 401")

        code, _, _ = loopback_request(
            "https",
            DOMAIN,
            "/mcp",
            method="POST",
            headers={"Content-Type": "application/json"},
            body='{"jsonrpc":"2.0","id":1,"method":"tools/list"}',
        )
        if code != 401:
            raise RuntimeError(f"Round {r}: unauth /mcp returned {code}, expected 401")

        # 5. Authenticated MCP & Web session login (in-memory only, never printed or passed in argv)
        code, _, body = loopback_request(
            "https",
            DOMAIN,
            "/mcp",
            method="POST",
            headers={
                "Content-Type": "application/json",
                "Authorization": f"Bearer editor:{editor_key}",
            },
            body='{"jsonrpc":"2.0","id":1,"method":"tools/list"}',
        )
        if code != 200:
            raise RuntimeError(f"Round {r}: auth /mcp returned {code}, expected 200")
        tools_count = len(json.loads(body)["result"]["tools"])
        if tools_count < 1:
            raise RuntimeError(f"Round {r}: auth /mcp returned 0 tools")

        code, headers, _ = loopback_request(
            "https",
            DOMAIN,
            "/api/web/session",
            method="POST",
            headers={
                "Content-Type": "application/json",
                "Origin": f"https://{DOMAIN}",
            },
            body=json.dumps({"id": "editor", "token": editor_key}),
        )
        cookies = headers.get("set-cookie", [])
        if code != 200 or not any("Secure" in c and "HttpOnly" in c for c in cookies):
            raise RuntimeError(f"Round {r}: HTTPS web login failed (code={code})")

        print(f"Round {r} PASS: http->https=301, spa=200, /healthz=ok, /api/health=ok, unauth=401, auth_mcp+https_login=200")


def main() -> int:
    parser = argparse.ArgumentParser(description="Manage NPM Proxy Host 6 for KnowledgeOS.")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--check", action="store_true", help="Read-only check of NPM Proxy Host 6 and existing routes.")
    group.add_argument("--enable", action="store_true", help="Enable and verify NPM Proxy Host 6 for the existing rehearsal deployment.")
    group.add_argument("--disable", action="store_true", help="Disable NPM Proxy Host 6 and verify existing routes.")
    args = parser.parse_args()

    orig_timers = record_timers()
    if args.check:
        state = run_npm_pod("check")
        print("Proxy Host 6 state:", json.dumps(state, indent=2))
        verify_existing_routes()
        return 0

    if args.enable:
        key_path = Path.home() / ".local/state/knowledgeos-rehearsal/editor.key"
        if not key_path.is_file() or not (editor_key := key_path.read_text(encoding="ascii").strip()):
            raise RuntimeError("A rehearsal editor key is required for authenticated HTTPS verification")
        previous_origin = get_configured_origin()
        verify_running_origin(previous_origin)
        verify_existing_routes()

    try:
        pause_active_timers(orig_timers)
        if args.enable:
            origin_changed = False
            route_backup = None
            try:
                if previous_origin != ORIGIN:
                    patch_origin(previous_origin, ORIGIN)
                    origin_changed = True
                    restart_backend()
                    verify_running_origin(ORIGIN)

                print("Enabling NPM Proxy Host 6 (with SQLite backup and nginx -t validation)...")
                result = run_npm_pod("enable")
                route_backup = Path(result["backup"]).name
                print(f"NPM Proxy Host 6 enabled (backup: {result['backup']})")

                time.sleep(1)
                verify_existing_routes()
                verify_knowledgeos_https(editor_key, rounds=3)
            except (Exception, KeyboardInterrupt):
                try:
                    if route_backup is not None:
                        run_npm_pod("restore", route_backup)
                        time.sleep(1)
                        verify_existing_routes()
                        print("Restored Proxy Host 6 to its previous state.", file=sys.stderr)
                finally:
                    if origin_changed:
                        patch_origin(ORIGIN, previous_origin)
                        restart_backend()
                        verify_running_origin(previous_origin)
                        print("Restored the previous KnowledgeOS Trusted Origin.", file=sys.stderr)
                raise
            print(f"KnowledgeOS HTTPS route https://{DOMAIN} is ACTIVE and VERIFIED.")
            return 0

        if args.disable:
            print("Disabling NPM Proxy Host 6 (with SQLite backup and nginx -t validation)...")
            result = run_npm_pod("disable")
            print(f"NPM Proxy Host 6 disabled (backup: {result['backup']})")
            time.sleep(1)
            verify_existing_routes()
            print(f"KnowledgeOS HTTPS route https://{DOMAIN} is DISABLED.")
            return 0
    finally:
        restore_timers(orig_timers)
    return 0


if __name__ == "__main__":
    sys.exit(main())
