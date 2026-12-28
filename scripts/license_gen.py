#!/usr/bin/env python3
"""Generate offline taodb license keys (TAODB1 format).

TAODB1.<hex(payload_json)>.<hex(hmac_sha256(secret, "TAODB1.<hex(payload_json)>"))>

The payload is compact JSON with this exact field order:
  {"v":1,"plan":"team"|"enterprise","sub":"<customer>","seats":<u32>,"teams":<u32>,"issued_at":<unix>,"expires_at":<unix|null>}

- team: seats/teams default to 25/10 and are always emitted.
- enterprise: omitted seats/teams mean unlimited (omitted from the payload).
- expires: YYYY-MM-DD expires at 23:59:59 UTC on that date; "never" -> null.
- --secret / $TAODB_LICENSE_SECRET default to the public development secret;
  production issuers MUST pass a private secret matching the build-time
  TAODB_LICENSE_SECRET used for the taodb binary.

Only the key goes to stdout; diagnostics/warnings go to stderr.
This script uses only the Python standard library and is byte-for-byte
compatible with src/license.rs canonical serialization and HMAC-SHA256.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import hmac
import json
import os
import re
import sys
import time

PREFIX = "TAODB1"
DEV_SECRET = "taodb-dev-license-secret-change-me-in-production"
SECRET_ENV = "TAODB_LICENSE_SECRET"
TEAM_DEFAULT_SEATS = 25
TEAM_DEFAULT_TEAMS = 10
U32_MAX = 2**32 - 1
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def parse_expires(raw: str) -> int | None:
    value = raw.strip()
    if value.lower() == "never":
        return None
    if not DATE_RE.fullmatch(value):
        raise SystemExit(f"invalid --expires {raw!r}: expected YYYY-MM-DD or 'never'")
    try:
        day = dt.date.fromisoformat(value)
    except ValueError as exc:
        raise SystemExit(f"invalid --expires {raw!r}: {exc}") from exc
    # The license stays valid through the whole UTC day, then expires at 23:59:59 UTC.
    end_of_day = dt.datetime(day.year, day.month, day.day, 23, 59, 59, tzinfo=dt.timezone.utc)
    return int(end_of_day.timestamp())


def build_payload(args: argparse.Namespace, issued_at: int) -> dict:
    sub = args.sub
    if not sub.strip():
        raise SystemExit("--sub must not be empty")
    payload: dict = {"v": 1, "plan": args.plan, "sub": sub}
    if args.plan == "team":
        payload["seats"] = TEAM_DEFAULT_SEATS if args.seats is None else args.seats
        payload["teams"] = TEAM_DEFAULT_TEAMS if args.teams is None else args.teams
    else:
        if args.seats is not None:
            payload["seats"] = args.seats
        if args.teams is not None:
            payload["teams"] = args.teams
    payload["issued_at"] = issued_at
    payload["expires_at"] = parse_expires(args.expires)
    return payload


def canonical_payload_json(payload: dict) -> str:
    """Compact JSON, insertion-order fields, UTF-8 (no ASCII escaping) — matches Rust."""
    return json.dumps(payload, separators=(",", ":"), ensure_ascii=False)


def sign_payload(payload: dict, secret: str) -> str:
    payload_bytes = canonical_payload_json(payload).encode("utf-8")
    payload_hex = payload_bytes.hex()
    signed_part = f"{PREFIX}.{payload_hex}"
    signature = hmac.new(secret.encode("utf-8"), signed_part.encode("ascii"), hashlib.sha256).hexdigest()
    return f"{signed_part}.{signature}"


def resolve_secret(cli_secret: str | None) -> tuple[str, bool]:
    if cli_secret is not None and cli_secret.strip():
        return cli_secret, False
    env_secret = os.environ.get(SECRET_ENV)
    if env_secret is not None and env_secret.strip():
        return env_secret, False
    return DEV_SECRET, True


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Generate an offline taodb license key (TAODB1.<hex-payload>.<hex-hmac>).",
        epilog=(
            "Production note: the default secret is public/development-only. Build taodb with a "
            "private TAODB_LICENSE_SECRET and pass the same secret here via --secret or "
            "TAODB_LICENSE_SECRET. Offline HMAC licensing is not DRM."
        ),
    )
    parser.add_argument("--plan", required=True, choices=["team", "enterprise"], help="license plan")
    parser.add_argument("--sub", required=True, help="customer / subject (non-empty)")
    parser.add_argument(
        "--seats",
        type=int,
        default=None,
        help="max members per team, owner included (team default 25; enterprise omitted = unlimited)",
    )
    parser.add_argument(
        "--teams",
        type=int,
        default=None,
        help="max teams under one data root (team default 10; enterprise omitted = unlimited)",
    )
    parser.add_argument(
        "--expires",
        default="never",
        help="expiry date YYYY-MM-DD (23:59:59 UTC that day) or \"never\" (default)",
    )
    parser.add_argument(
        "--secret",
        default=None,
        help="HMAC secret (default: $TAODB_LICENSE_SECRET, else the public dev secret)",
    )
    parser.add_argument(
        "--issued-at",
        type=int,
        default=None,
        help="override issued_at (unix seconds; default: now) — useful for reproducible test vectors",
    )
    args = parser.parse_args(argv)
    for name in ("seats", "teams"):
        value = getattr(args, name)
        if value is not None and not (0 <= value <= U32_MAX):
            parser.error(f"--{name} must be an unsigned 32-bit integer (0..{U32_MAX}), got {value}")
    return args


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    now = int(time.time()) if args.issued_at is None else args.issued_at
    if now < 0:
        raise SystemExit("--issued-at must be a unix timestamp >= 0")
    payload = build_payload(args, now)
    secret, using_dev = resolve_secret(args.secret)
    key = sign_payload(payload, secret)
    print(key)
    seats = payload.get("seats", "unlimited")
    teams = payload.get("teams", "unlimited")
    print(
        f"[license_gen] plan={payload['plan']} sub={payload['sub']!r} seats={seats} teams={teams} "
        f"issued_at={payload['issued_at']} expires_at={payload['expires_at'] if payload['expires_at'] is not None else 'never'}",
        file=sys.stderr,
    )
    if using_dev:
        print(
            "[license_gen] WARNING: using the public development default secret. "
            "Production issuers must pass --secret / TAODB_LICENSE_SECRET and build taodb with the same secret.",
            file=sys.stderr,
        )
    expires = payload["expires_at"]
    if expires is not None and expires <= now:
        print(
            "[license_gen] NOTE: expires_at is not in the future; taodb will reject this key as expired.",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
