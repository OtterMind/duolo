#!/usr/bin/env python3
"""Checks a server environment file before it goes to a host, where systemd reads it (EnvironmentFile).

systemd processes backslashes and quotes in values: unquoted, and on older versions (239, Alibaba Cloud Linux 3) in
single quotes too. An APNs key written with `\\n`, or Firebase's JSON with its quotes, then reaches the server changed
and can't be used. A value with a backslash or a quote is safe only in double quotes, with `\\` and `"` escaped
(`--fix` writes them so). Missing push credentials are only warned of: the server starts, its phones get no
notifications.

Usage: deploy/check-env.py deploy/.env.production [--fix]
"""

import sys
from pathlib import Path

APNS = ("APNS_KEY_P8", "APNS_KEY_ID", "APNS_TEAM_ID", "APNS_TOPIC")
# What may follow a backslash inside double quotes: read the same by systemd 239 and 249 (tried on the hosts).
ESCAPES = {"\\": "\\", '"': '"'}


def decode_double(inner):
    """The value of a double-quoted one, or None when it has a quote or backslash systemd may read otherwise."""
    out, i = [], 0
    while i < len(inner):
        c = inner[i]
        if c == '"':
            return None
        if c == "\\":
            if i + 1 >= len(inner) or inner[i + 1] not in ESCAPES:
                return None
            out.append(ESCAPES[inner[i + 1]])
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def encode_double(value):
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def check(path, fix):
    lines = Path(path).read_text().splitlines(keepends=True)
    errors, values, out = [], {}, []
    for number, line in enumerate(lines, 1):
        text = line.rstrip("\n")
        if not text.strip() or text.lstrip().startswith("#") or "=" not in text:
            out.append(line)
            continue
        key, raw = text.split("=", 1)
        key = key.strip()
        meant = raw  # what the value was meant to be, as written
        safe = True
        if len(raw) >= 2 and raw[0] == raw[-1] == '"':
            decoded = decode_double(raw[1:-1])
            safe = decoded is not None
            meant = decoded if safe else raw[1:-1]
        elif len(raw) >= 2 and raw[0] == raw[-1] == "'":
            meant = raw[1:-1]
            safe = not any(c in meant for c in "\\\"'")
        else:
            safe = not any(c in raw for c in "\\\"'")
        values[key] = meant
        if safe:
            out.append(line)
            continue
        if fix:
            out.append(f"{key}={encode_double(meant)}\n")
        else:
            errors.append(f"{path}:{number}: {key} has a backslash or quote systemd would change; run with --fix")
    if fix:
        Path(path).write_text("".join(out))
    for error in errors:
        print(error, file=sys.stderr)
    apns = [k for k in APNS if values.get(k)]
    if 0 < len(apns) < len(APNS):
        print(f"warning: {', '.join(k for k in APNS if k not in apns)} missing: iPhones get no notifications", file=sys.stderr)
    elif not apns:
        print("warning: no APNS_* set: iPhones get no notifications", file=sys.stderr)
    if not values.get("FCM_SERVICE_ACCOUNT_JSON"):
        print("warning: no FCM_SERVICE_ACCOUNT_JSON: Android phones get no notifications", file=sys.stderr)
    if not values.get("FEEDBACK_GITHUB_TOKEN"):
        print("warning: no FEEDBACK_GITHUB_TOKEN: users without gh can't send feedback", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if a != "--fix"]
    if len(args) != 1:
        print(__doc__.strip(), file=sys.stderr)
        sys.exit(2)
    sys.exit(check(args[0], "--fix" in sys.argv[1:]))
