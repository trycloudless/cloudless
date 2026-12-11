#!/usr/bin/env python3
"""One-time authorisation of the Google Drive account used by the nightly CI test.

Signs in to the dedicated test Google account in the browser (loopback OAuth with
state and PKCE, the same scope as the desktop app), checks the account and the
granted scope, then stores the three values the nightly workflow needs:

  * as secrets of the GitHub environment ``drive-test`` (created if missing and
    restricted to the ``main`` branch), passed to ``gh secret set`` on stdin;
  * in a local env file (mode 0600) for one local verification run.

If the signed-in email is not ``--expect-email`` or ``drive.file`` was not granted,
nothing is stored and the new token is revoked.

Usage:
  python3 scripts/gdrive-ci-authorize.py --expect-email <test account> \\
      --env-file ~/.config/cloudless-sanity/staging.env

Only ``GOOGLE_CLIENT_ID`` and ``GOOGLE_CLIENT_SECRET`` are read from the env file;
it is parsed as text, never executed. No secret or token is ever printed.

Python standard library only. Unit tests: ``python3 scripts/test_gdrive_ci_authorize.py``.
See docs/engineering/google-drive-nightly-test.md.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import http.server
import json
import os
import secrets
import shlex
import subprocess
import sys
import threading
import urllib.error
import urllib.parse
import urllib.request
import webbrowser
from pathlib import Path

AUTH_ENDPOINT = "https://accounts.google.com/o/oauth2/v2/auth"
TOKEN_ENDPOINT = "https://oauth2.googleapis.com/token"
REVOKE_ENDPOINT = "https://oauth2.googleapis.com/revoke"
USERINFO_ENDPOINT = "https://openidconnect.googleapis.com/v1/userinfo"

DRIVE_FILE_SCOPE = "https://www.googleapis.com/auth/drive.file"
# Same scope as the desktop app (rust/tauri/src/google_auth.rs).
SCOPE = f"{DRIVE_FILE_SCOPE} openid email"

DEFAULT_REPO = "trycloudless/cloudless"
DEFAULT_ENVIRONMENT = "drive-test"
DEFAULT_BRANCH = "main"
DEFAULT_OUT = "~/.config/cloudless-sanity/gdrive-ci.env"
CALLBACK_TIMEOUT_SECS = 300

SECRET_CLIENT_ID = "GDRIVE_TEST_CLIENT_ID"
SECRET_CLIENT_SECRET = "GDRIVE_TEST_CLIENT_SECRET"
SECRET_REFRESH_TOKEN = "GDRIVE_TEST_REFRESH_TOKEN"


class AuthorizeError(Exception):
    """A failure with a message that is safe to print (never holds a secret)."""


# ── Pure helpers (unit-tested) ────────────────────────────────────────────────


def parse_env_text(text: str, wanted: set[str]) -> dict[str, str]:
    """Parses ``KEY=VALUE`` lines and returns only the ``wanted`` keys.

    Accepts an optional ``export`` prefix, ``#`` comment lines, and values in
    single or double quotes. Nothing is expanded or executed: ``$(...)`` or
    ``$VAR`` stay literal text. The last assignment of a key wins, as in a shell.
    """
    found: dict[str, str] = {}
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export ") :].lstrip()
        key, sep, value = line.partition("=")
        key = key.strip()
        if not sep or key not in wanted:
            continue
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
            value = value[1:-1]
        elif " #" in value:
            # Unquoted value followed by an inline comment.
            value = value.split(" #", 1)[0].rstrip()
        found[key] = value
    return found


def read_client_credentials(env_file: Path) -> tuple[str, str]:
    """Reads ``GOOGLE_CLIENT_ID`` and ``GOOGLE_CLIENT_SECRET`` from ``env_file``."""
    try:
        text = env_file.read_text(encoding="utf-8")
    except OSError as e:
        raise AuthorizeError(f"cannot read {env_file}: {e.strerror}") from None
    values = parse_env_text(text, {"GOOGLE_CLIENT_ID", "GOOGLE_CLIENT_SECRET"})
    missing = [k for k in ("GOOGLE_CLIENT_ID", "GOOGLE_CLIENT_SECRET") if not values.get(k)]
    if missing:
        raise AuthorizeError(f"{env_file} does not set {', '.join(missing)}")
    return values["GOOGLE_CLIENT_ID"], values["GOOGLE_CLIENT_SECRET"]


def email_matches(actual: str | None, expected: str, verified: object) -> bool:
    """True when Google reports ``expected`` (case-insensitive) as a verified email."""
    if not actual or verified is not True:
        return False
    return actual.strip().casefold() == expected.strip().casefold()


def drive_scope_granted(granted: str | None) -> bool:
    """True when the space-separated granted scopes include ``drive.file``.

    A missing ``scope`` field counts as not granted: this script must prove it.
    """
    return bool(granted) and DRIVE_FILE_SCOPE in granted.split()


def pkce_challenge(verifier: str) -> str:
    """S256 PKCE code challenge for ``verifier`` (RFC 7636 section 4.2)."""
    digest = hashlib.sha256(verifier.encode("ascii")).digest()
    return base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii")


def build_auth_url(
    client_id: str, redirect_uri: str, state: str, challenge: str, login_hint: str
) -> str:
    """The consent URL: offline access, consent and account chooser, PKCE S256."""
    params = {
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "response_type": "code",
        "scope": SCOPE,
        "access_type": "offline",
        "prompt": "consent select_account",
        "state": state,
        "code_challenge": challenge,
        "code_challenge_method": "S256",
        "login_hint": login_hint,
    }
    return f"{AUTH_ENDPOINT}?{urllib.parse.urlencode(params, quote_via=urllib.parse.quote)}"


def parse_callback(path: str, expected_state: str) -> str:
    """Returns the authorisation code from the loopback callback ``path``.

    Fails when the state does not match (a forged or stale callback), when Google
    reports an error (e.g. the user cancelled), or when there is no code.
    """
    query = urllib.parse.parse_qs(urllib.parse.urlsplit(path).query)
    state = query.get("state", [""])[0]
    if not secrets.compare_digest(state, expected_state):
        raise AuthorizeError("OAuth callback state does not match; aborting")
    if "error" in query:
        raise AuthorizeError(f"Google returned an error: {query['error'][0]}")
    code = query.get("code", [""])[0]
    if not code:
        raise AuthorizeError("OAuth callback has no authorisation code")
    return code


def branch_policy_changes(
    existing: list[dict], branch: str
) -> tuple[bool, list[int]]:
    """Decides how to make ``branch`` the environment's only deployment branch.

    Returns ``(add_branch, ids_to_delete)``: whether a policy for ``branch`` must be
    added, and the ids of every other policy (other branches, or tag policies).
    """
    keep = [p for p in existing if p.get("name") == branch and p.get("type", "branch") == "branch"]
    delete = [int(p["id"]) for p in existing if p not in keep]
    return (not keep, delete)


def env_file_text(values: dict[str, str]) -> str:
    """``KEY=value`` lines with shell quoting, for ``set -a; . file``."""
    lines = ["# Google Drive nightly test credentials. Written by scripts/gdrive-ci-authorize.py."]
    lines += [f"{key}={shlex.quote(value)}" for key, value in values.items()]
    return "\n".join(lines) + "\n"


def write_private_file(path: Path, text: str) -> None:
    """Writes ``text`` to ``path`` with mode 0600 from the first byte.

    The parent folder is created with mode 0700 when missing. An existing file is
    truncated and set to 0600 too.
    """
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.fchmod(fd, 0o600)
        os.write(fd, text.encode("utf-8"))
    finally:
        os.close(fd)


# ── Network and gh (not unit-tested) ─────────────────────────────────────────


def post_form(url: str, form: dict[str, str]) -> dict:
    """POSTs a form and returns the JSON body. Errors name only status and error code."""
    data = urllib.parse.urlencode(form).encode("ascii")
    req = urllib.request.Request(url, data=data, method="POST")
    req.add_header("Content-Type", "application/x-www-form-urlencoded")
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            body = resp.read()
            return json.loads(body) if body else {}
    except urllib.error.HTTPError as e:
        code = ""
        try:
            code = json.loads(e.read()).get("error", "")
        except (ValueError, AttributeError):
            pass
        raise AuthorizeError(f"{url} failed ({e.code}) {code}") from None
    except urllib.error.URLError as e:
        raise AuthorizeError(f"{url} unreachable: {e.reason}") from None


def fetch_userinfo(access_token: str) -> dict:
    """The signed-in account's OpenID userinfo (email, email_verified)."""
    req = urllib.request.Request(USERINFO_ENDPOINT)
    req.add_header("Authorization", f"Bearer {access_token}")
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return json.loads(resp.read())
    except urllib.error.HTTPError as e:
        raise AuthorizeError(f"userinfo failed ({e.code})") from None
    except urllib.error.URLError as e:
        raise AuthorizeError(f"userinfo unreachable: {e.reason}") from None


def revoke(token: str) -> None:
    """Revokes ``token`` (and with it the grant). Reports, never raises."""
    try:
        post_form(REVOKE_ENDPOINT, {"token": token})
        print("The new token was revoked.")
    except AuthorizeError as e:
        print(f"Revoking the new token failed: {e}. Remove the app's access in the "
              "Google account settings (Security > Third-party access).", file=sys.stderr)


def start_callback_server(
    state: str,
) -> tuple[str, http.server.HTTPServer, threading.Thread, dict[str, object]]:
    """Starts the loopback server that receives the OAuth callback.

    Listens on 127.0.0.1 only, on a free port, and answers exactly one request.
    Returns ``(redirect_uri, server, thread, result)``; once ``thread`` ends,
    ``result`` holds either ``code`` or ``error``.
    """
    result: dict[str, object] = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802 (http.server API)
            try:
                result["code"] = parse_callback(self.path, state)
                message = "Authorised. You can close this tab and return to the terminal."
            except AuthorizeError as e:
                result["error"] = e
                message = "Authorisation failed. See the terminal."
            body = message.encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args: object) -> None:
            # The default logs the request line, which holds the code.
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
    server.timeout = CALLBACK_TIMEOUT_SECS
    redirect_uri = f"http://127.0.0.1:{server.server_address[1]}/"
    thread = threading.Thread(target=server.handle_request, daemon=True)
    thread.start()
    return redirect_uri, server, thread, result


def authorize(client_id: str, client_secret: str, expect_email: str) -> str:
    """Runs the consent flow and returns the refresh token, verified.

    On any check failure the token is revoked and an error raised, so the caller
    stores nothing.
    """
    state = secrets.token_urlsafe(32)
    verifier = secrets.token_urlsafe(64)
    redirect_uri, server, thread, result = start_callback_server(state)
    url = build_auth_url(client_id, redirect_uri, state, pkce_challenge(verifier), expect_email)
    print(f"Opening the browser to sign in as {expect_email}.")
    print(f"If it does not open, visit:\n  {url}")
    webbrowser.open(url)
    thread.join(CALLBACK_TIMEOUT_SECS + 5)
    server.server_close()
    if "error" in result:
        raise result["error"]  # type: ignore[misc]
    if "code" not in result:
        raise AuthorizeError("no OAuth callback within the time limit")

    tokens = post_form(
        TOKEN_ENDPOINT,
        {
            "code": str(result["code"]),
            "client_id": client_id,
            "client_secret": client_secret,
            "redirect_uri": redirect_uri,
            "grant_type": "authorization_code",
            "code_verifier": verifier,
        },
    )
    refresh_token = tokens.get("refresh_token")
    access_token = tokens.get("access_token")
    if not access_token:
        raise AuthorizeError("token response has no access token")
    revocable = refresh_token or access_token

    problems = []
    if not refresh_token:
        problems.append("no refresh token returned")
    if not drive_scope_granted(tokens.get("scope")):
        problems.append("the drive.file permission was not granted (tick it on the consent screen)")
    try:
        info = fetch_userinfo(access_token)
    except AuthorizeError:
        revoke(revocable)
        raise
    if not email_matches(info.get("email"), expect_email, info.get("email_verified")):
        problems.append(f"signed in as {info.get('email') or 'an unknown account'}, "
                        f"expected {expect_email}")
    if problems:
        revoke(revocable)
        raise AuthorizeError("; ".join(problems) + ". Nothing was stored.")
    return str(refresh_token)


def gh(args: list[str], stdin: str | None = None) -> str:
    """Runs ``gh`` and returns stdout. Secret values only ever go through ``stdin``."""
    proc = subprocess.run(
        ["gh", *args], input=stdin, capture_output=True, text=True, check=False
    )
    if proc.returncode != 0:
        # gh errors name the API path and status, never the stdin value.
        raise AuthorizeError(f"gh {' '.join(args[:3])} failed: {proc.stderr.strip()}")
    return proc.stdout


def ensure_environment(repo: str, environment: str, branch: str) -> None:
    """Creates or updates ``environment`` so only ``branch`` may deploy to it."""
    gh(
        ["api", "-X", "PUT", f"repos/{repo}/environments/{environment}", "--input", "-"],
        stdin=json.dumps(
            {"deployment_branch_policy": {"protected_branches": False, "custom_branch_policies": True}}
        ),
    )
    listed = json.loads(
        gh(["api", f"repos/{repo}/environments/{environment}/deployment-branch-policies"])
    )
    add, delete = branch_policy_changes(listed.get("branch_policies", []), branch)
    for policy_id in delete:
        gh(["api", "-X", "DELETE",
            f"repos/{repo}/environments/{environment}/deployment-branch-policies/{policy_id}"])
    if add:
        gh(["api", "-X", "POST",
            f"repos/{repo}/environments/{environment}/deployment-branch-policies",
            "-f", f"name={branch}", "-f", "type=branch"])
    print(f"Environment {environment} allows only branch {branch}.")


def set_secrets(repo: str, environment: str, values: dict[str, str]) -> None:
    """Sets each value as an environment secret, the value on stdin."""
    for name, value in values.items():
        gh(["secret", "set", name, "--env", environment, "--repo", repo], stdin=value)
        print(f"Set secret {name} in environment {environment}.")


def main(argv: list[str] | None = None) -> int:
    """Entry point; returns the process exit code."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--expect-email", required=True, help="the test Google account")
    parser.add_argument("--env-file", required=True, type=Path,
                        help="file with GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET")
    parser.add_argument("--repo", default=DEFAULT_REPO)
    parser.add_argument("--environment", default=DEFAULT_ENVIRONMENT)
    parser.add_argument("--branch", default=DEFAULT_BRANCH)
    parser.add_argument("--out", default=DEFAULT_OUT, type=Path,
                        help="local env file for one verification run (mode 0600)")
    args = parser.parse_args(argv)

    try:
        client_id, client_secret = read_client_credentials(args.env_file.expanduser())
        refresh_token = authorize(client_id, client_secret, args.expect_email)
        values = {
            SECRET_CLIENT_ID: client_id,
            SECRET_CLIENT_SECRET: client_secret,
            SECRET_REFRESH_TOKEN: refresh_token,
        }
        ensure_environment(args.repo, args.environment, args.branch)
        set_secrets(args.repo, args.environment, values)
        out = args.out.expanduser()
        write_private_file(out, env_file_text(values))
        print(f"Wrote {out} (mode 0600).")
    except AuthorizeError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("Cancelled. Nothing more was stored.", file=sys.stderr)
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
