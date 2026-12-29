#!/usr/bin/env python3
"""Set a hosted KnowledgeOS account from a PinkPG operator terminal."""

import base64
import getpass
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from urllib.parse import quote, urlencode
import warnings


def kubectl_json(*arguments):
    result = subprocess.run(
        ["kubectl", "--request-timeout=10s", *arguments, "-o", "json"],
        capture_output=True, check=True, timeout=15,
    )
    return json.loads(result.stdout)


def set_account(account, role, scope, is_admin=False):
    backend = Path(__file__).resolve().parents[2] / "backend/target/debug/knowledgeos-backend"
    if not os.access(backend, os.X_OK):
        raise SystemExit("Build the KnowledgeOS backend binary before setting an account.")
    warnings.simplefilter("error", getpass.GetPassWarning)
    try:
        password = getpass.getpass("KnowledgeOS web password: ")
        confirmation = getpass.getpass("Confirm web password: ")
    except (getpass.GetPassWarning, EOFError, KeyboardInterrupt):
        raise SystemExit("A local terminal with hidden input is required.") from None
    if password != confirmation:
        raise SystemExit("The two passwords do not match.")
    del confirmation
    if len(password) < 15 or len(password.encode()) > 256 or any(c in password for c in "\r\n\0"):
        raise SystemExit("Use at least 15 characters and at most 256 UTF-8 bytes on a single line.")

    service = kubectl_json("-n", "data", "get", "service", "postgres-main")
    admin = kubectl_json("-n", "data", "get", "secret", "postgres-main-runtime")["data"]
    ca = kubectl_json("-n", "apps", "get", "configmap", "knowledgeos-postgres-ca")["data"]["ca.crt"]
    user = quote(base64.b64decode(admin["POSTGRES_USER"]).decode(), safe="")
    secret = quote(base64.b64decode(admin["POSTGRES_PASSWORD"]).decode(), safe="")
    ip = service["spec"]["clusterIP"]
    host = "postgres-main.data.svc.cluster.local"
    query = urlencode({"hostaddr": ip, "sslmode": "verify-full"})
    with tempfile.TemporaryDirectory(prefix="knowledgeos-account-") as directory:
        ca_path = Path(directory) / "ca.crt"
        ca_path.write_text(ca)
        env = os.environ | {
            "KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL": f"postgresql://{user}:{secret}@{host}:5432/knowledgeos?{query}",
            "KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE": str(ca_path),
        }
        command = [backend, "set-web-account"]
        if is_admin:
            command.append("--admin")
        command.extend([account, role, scope])
        result = subprocess.run(
            command,
            input=password.encode(), env=env, capture_output=True, timeout=20,
        )
    if result.returncode:
        raise SystemExit("KnowledgeOS rejected the account update. Check the account, TLS, and DB access.")
    print("KnowledgeOS account saved.")


if __name__ == "__main__":
    args = list(sys.argv[1:])
    is_admin = False
    if "--admin" in args:
        is_admin = True
        args.remove("--admin")
    if len(args) != 3 or args[1] not in {"reader", "editor"}:
        raise SystemExit("Usage: set-web-account.py [--admin] ACCOUNT reader|editor SCOPE_ROOT")
    try:
        set_account(*args, is_admin=is_admin)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError):
        raise SystemExit("Account provisioning could not reach the configured PinkPG resources.") from None
