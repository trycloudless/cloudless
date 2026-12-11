#!/usr/bin/env python3
"""Unit tests for the pure parts of scripts/gdrive-ci-authorize.py.

No network, no browser, no ``gh``: only parsing, checks and URL building.
Run with ``python3 scripts/test_gdrive_ci_authorize.py``.
"""

import base64
import importlib.util
import os
import stat
import tempfile
import unittest
import urllib.parse
from pathlib import Path

# The script name has dashes, so it is loaded by path rather than imported.
_SPEC = importlib.util.spec_from_file_location(
    "gdrive_ci_authorize", Path(__file__).with_name("gdrive-ci-authorize.py")
)
assert _SPEC is not None and _SPEC.loader is not None
auth = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(auth)

WANTED = {"GOOGLE_CLIENT_ID", "GOOGLE_CLIENT_SECRET"}


class ParseEnvText(unittest.TestCase):
    """The env file is read as text: only two keys, nothing executed."""

    def test_reads_only_the_wanted_keys_in_every_supported_form(self):
        text = "\n".join(
            [
                "# staging settings",
                "",
                "export GOOGLE_CLIENT_ID=abc.apps.googleusercontent.com",
                'GOOGLE_CLIENT_SECRET="s3cr et"',
                "DATABASE_URL=postgres://do-not-read",
                "AWS_SECRET_ACCESS_KEY='nope'",
            ]
        )
        self.assertEqual(
            auth.parse_env_text(text, WANTED),
            {
                "GOOGLE_CLIENT_ID": "abc.apps.googleusercontent.com",
                "GOOGLE_CLIENT_SECRET": "s3cr et",
            },
        )

    def test_never_expands_or_executes_shell_syntax(self):
        # A value like $(...) must come back as literal text, not be run.
        text = "GOOGLE_CLIENT_ID=$(touch /tmp/pwned)\nGOOGLE_CLIENT_SECRET='$HOME'"
        self.assertEqual(
            auth.parse_env_text(text, WANTED),
            {"GOOGLE_CLIENT_ID": "$(touch /tmp/pwned)", "GOOGLE_CLIENT_SECRET": "$HOME"},
        )

    def test_strips_inline_comment_on_unquoted_value_and_last_assignment_wins(self):
        text = "GOOGLE_CLIENT_ID=old\nGOOGLE_CLIENT_ID=new # rotated\n"
        self.assertEqual(auth.parse_env_text(text, WANTED), {"GOOGLE_CLIENT_ID": "new"})

    def test_ignores_lines_without_equals_and_commented_assignments(self):
        text = "GOOGLE_CLIENT_ID\n# GOOGLE_CLIENT_SECRET=commented\n"
        self.assertEqual(auth.parse_env_text(text, WANTED), {})


class ReadClientCredentials(unittest.TestCase):
    """Missing or blank keys fail with a message that names the key, not a value."""

    def test_missing_secret_is_reported_by_name(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "staging.env"
            path.write_text("GOOGLE_CLIENT_ID=abc\nGOOGLE_CLIENT_SECRET=\n")
            with self.assertRaises(auth.AuthorizeError) as ctx:
                auth.read_client_credentials(path)
            self.assertIn("GOOGLE_CLIENT_SECRET", str(ctx.exception))
            self.assertNotIn("abc", str(ctx.exception))

    def test_unreadable_file_is_an_authorize_error(self):
        with self.assertRaises(auth.AuthorizeError):
            auth.read_client_credentials(Path("/nonexistent/staging.env"))


class EmailCheck(unittest.TestCase):
    """Only the expected, verified account is accepted."""

    def test_matches_case_insensitively_when_verified(self):
        self.assertTrue(auth.email_matches("CI.Test@Example.com", "ci.test@example.com", True))

    def test_rejects_other_account_unverified_or_missing_email(self):
        self.assertFalse(auth.email_matches("me@example.com", "ci.test@example.com", True))
        self.assertFalse(auth.email_matches("ci.test@example.com", "ci.test@example.com", False))
        # Google sends a JSON boolean; a string "true" is not accepted as proof.
        self.assertFalse(auth.email_matches("ci.test@example.com", "ci.test@example.com", "true"))
        self.assertFalse(auth.email_matches(None, "ci.test@example.com", True))


class ScopeCheck(unittest.TestCase):
    """drive.file must appear as a whole scope in the token response."""

    def test_granted_scope_list(self):
        self.assertTrue(
            auth.drive_scope_granted(
                "openid https://www.googleapis.com/auth/drive.file "
                "https://www.googleapis.com/auth/userinfo.email"
            )
        )

    def test_not_granted_when_unticked_missing_or_only_a_prefix(self):
        self.assertFalse(auth.drive_scope_granted("openid email"))
        self.assertFalse(auth.drive_scope_granted(None))
        self.assertFalse(auth.drive_scope_granted(""))
        self.assertFalse(
            auth.drive_scope_granted("https://www.googleapis.com/auth/drive.file.extra")
        )


class Pkce(unittest.TestCase):
    """S256 challenge = unpadded base64url of SHA-256(verifier), per RFC 7636."""

    def test_matches_the_fips_180_sha256_abc_vector(self):
        # SHA-256("abc") from FIPS 180-2, written out in hex so the expected value
        # does not reuse the hashing code under test.
        digest = bytes.fromhex(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        )
        expected = "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0"
        self.assertEqual(
            expected, base64.urlsafe_b64encode(digest).rstrip(b"=").decode()
        )
        self.assertEqual(auth.pkce_challenge("abc"), expected)

    def test_challenge_is_unpadded_and_43_chars(self):
        challenge = auth.pkce_challenge("x" * 64)
        self.assertEqual(len(challenge), 43)
        self.assertNotIn("=", challenge)


class AuthUrl(unittest.TestCase):
    """The consent URL carries the app's scope, offline access, PKCE and state."""

    def test_has_every_required_parameter(self):
        url = auth.build_auth_url(
            "cid.apps.googleusercontent.com",
            "http://127.0.0.1:54321/",
            "state-xyz",
            "challenge-abc",
            "ci.test@example.com",
        )
        parts = urllib.parse.urlsplit(url)
        self.assertEqual(f"{parts.scheme}://{parts.netloc}{parts.path}", auth.AUTH_ENDPOINT)
        q = {k: v[0] for k, v in urllib.parse.parse_qs(parts.query).items()}
        self.assertEqual(
            q,
            {
                "client_id": "cid.apps.googleusercontent.com",
                "redirect_uri": "http://127.0.0.1:54321/",
                "response_type": "code",
                "scope": "https://www.googleapis.com/auth/drive.file openid email",
                "access_type": "offline",
                "prompt": "consent select_account",
                "state": "state-xyz",
                "code_challenge": "challenge-abc",
                "code_challenge_method": "S256",
                "login_hint": "ci.test@example.com",
            },
        )

    def test_scope_is_the_desktop_app_scope(self):
        # Keep in step with SCOPE in rust/tauri/src/google_auth.rs.
        repo = Path(__file__).resolve().parent.parent
        source = (repo / "rust/tauri/src/google_auth.rs").read_text(encoding="utf-8")
        self.assertIn(f'"{auth.SCOPE}"', source)


class Callback(unittest.TestCase):
    """The loopback callback is accepted only with the right state."""

    def test_returns_code_when_state_matches(self):
        self.assertEqual(auth.parse_callback("/?state=s1&code=4%2Fabc", "s1"), "4/abc")

    def test_rejects_wrong_or_missing_state_before_anything_else(self):
        for path in ("/?state=other&code=c", "/?code=c", "/?state=other&error=access_denied"):
            with self.assertRaises(auth.AuthorizeError) as ctx:
                auth.parse_callback(path, "s1")
            self.assertIn("state", str(ctx.exception))

    def test_reports_google_error_and_missing_code(self):
        with self.assertRaises(auth.AuthorizeError) as ctx:
            auth.parse_callback("/?state=s1&error=access_denied", "s1")
        self.assertIn("access_denied", str(ctx.exception))
        with self.assertRaises(auth.AuthorizeError):
            auth.parse_callback("/?state=s1", "s1")


class BranchPolicy(unittest.TestCase):
    """The environment ends with exactly one policy: branch ``main``."""

    def test_adds_main_when_absent(self):
        self.assertEqual(auth.branch_policy_changes([], "main"), (True, []))

    def test_keeps_main_and_deletes_everything_else(self):
        existing = [
            {"id": 1, "name": "main", "type": "branch"},
            {"id": 2, "name": "release/*", "type": "branch"},
            {"id": 3, "name": "main", "type": "tag"},
        ]
        self.assertEqual(auth.branch_policy_changes(existing, "main"), (False, [2, 3]))


class LocalEnvFile(unittest.TestCase):
    """The local copy is shell-quoted and private from the first byte."""

    def test_text_round_trips_through_the_parser(self):
        values = {"GDRIVE_TEST_REFRESH_TOKEN": "1//a b'c$d", "GDRIVE_TEST_CLIENT_ID": "x"}
        text = auth.env_file_text(values)
        self.assertEqual(auth.parse_env_text(text, {"GDRIVE_TEST_CLIENT_ID"}), {"GDRIVE_TEST_CLIENT_ID": "x"})
        self.assertIn("GDRIVE_TEST_REFRESH_TOKEN='1//a b'\"'\"'c$d'", text)

    def test_written_with_mode_0600_even_over_an_existing_open_file(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "nested" / "gdrive-ci.env"
            path.parent.mkdir()
            path.write_text("old")
            os.chmod(path, 0o644)
            auth.write_private_file(path, "NEW=1\n")
            self.assertEqual(path.read_text(), "NEW=1\n")
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

    def test_missing_parent_is_created_private(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "cloudless-sanity" / "gdrive-ci.env"
            auth.write_private_file(path, "A=1\n")
            self.assertEqual(stat.S_IMODE(path.parent.stat().st_mode) & 0o077, 0)
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)


if __name__ == "__main__":
    unittest.main()
