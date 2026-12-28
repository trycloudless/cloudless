//! The diagnostics report: the exact text the phone app would send to
//! CloudLess after a failed backup (design screens 36 and S1).
//!
//! The report is built here, in one place, and the UI shows the same text
//! it would send, so the preview can never differ from the payload. Nothing
//! is sent yet: the upload (and compressing the report for it) waits for its
//! own approval.
//!
//! A report holds:
//! - the app version, build channel, platform, OS version and model;
//! - the first 8 characters of the device id;
//! - the failed backups among the most recent jobs (id, status, start);
//! - the tail of the app log: INFO and above only, every line passed through
//!   [`redact_message`], capped at
//!   [`api_types::diagnostics::DIAGNOSTICS_LOG_TAIL_MAX_BYTES`].
//!
//! Redaction is a set of small scanners (no regex crate in this app). It
//! errs on the side of removing too much: a report missing a word is a
//! small cost, a report carrying a path or a key is not.

use std::path::{Path, PathBuf};

use api_types::app_info::AppInfoResponse;
use api_types::backup_job::BackupJobSummary;
use api_types::diagnostics::{
    short_device_id, DiagnosticsReportResponse, DIAGNOSTICS_LOG_TAIL_MAX_BYTES,
};
use uuid::Uuid;

use crate::logging::{LogDestination, LOG_FILE_NAME};

/// How many of the most recent backup jobs the report looks through for
/// failures.
pub const DIAGNOSTICS_JOBS_CHECKED: i64 = 20;

/// Job statuses the report lists as failed backups.
const FAILED_JOB_STATUSES: [&str; 2] = ["failed", "completed_with_errors"];

/// Replaces a file system path.
const PATH: &str = "[path]";
/// Replaces a file or folder name.
const NAME: &str = "[name]";
/// Replaces a secret, an identity value or a long token-like string.
const REDACTED: &str = "[redacted]";
/// Replaces a full device id.
const DEVICE_ID: &str = "[device-id]";
/// Replaces an email address (also a masked one such as `a***@example.com`).
const EMAIL: &str = "[email]";
/// Replaces a JSON Web Token.
const TOKEN: &str = "[token]";
/// Replaces anything shaped like a CloudLess recovery key.
const RECOVERY_KEY: &str = "[recovery-key]";
/// Replaces an AWS access key id.
const ACCESS_KEY: &str = "[access-key]";
/// Replaces a URL whose scheme is not plain web (file, content, sftp, s3...).
const URL: &str = "[url]";

/// Log levels a log line can carry, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// The level names as the log writes them, with their level.
    const NAMES: [(&'static str, LogLevel); 5] = [
        ("TRACE", LogLevel::Trace),
        ("DEBUG", LogLevel::Debug),
        ("INFO", LogLevel::Info),
        ("WARN", LogLevel::Warn),
        ("ERROR", LogLevel::Error),
    ];
}

// ── Log line parsing ────────────────────────────────────────────────

/// Splits a log line into its header (`[date][time][target][LEVEL] ` on
/// desktop, `[target][LEVEL] ` on phones), its level and its message.
/// Returns `None` for a line that does not start a record (a continuation
/// of a multi-line message). The header holds no spaces, so a message that
/// itself contains `][INFO] ` cannot fake one.
pub fn split_record_header(line: &str) -> Option<(&str, LogLevel, &str)> {
    if !line.starts_with('[') {
        return None;
    }
    let mut best: Option<(usize, usize, LogLevel)> = None;
    for (name, level) in LogLevel::NAMES {
        let marker = format!("][{name}] ");
        if let Some(pos) = line.find(&marker) {
            let header_end = pos + marker.len();
            if best.is_none_or(|(b, _, _)| header_end < b) {
                best = Some((header_end, pos, level));
            }
        }
    }
    let (header_end, marker_pos, level) = best?;
    if line[..marker_pos].contains(char::is_whitespace) {
        return None;
    }
    Some((&line[..header_end], level, &line[header_end..]))
}

/// Keeps the records at INFO and above, with their continuation lines, and
/// drops TRACE and DEBUG records with theirs. Lines before the first record
/// header are dropped too (their level is unknown).
pub fn info_and_above(log: &str) -> Vec<&str> {
    let mut kept = Vec::new();
    let mut keep_current = false;
    for line in log.lines() {
        if let Some((_, level, _)) = split_record_header(line) {
            keep_current = level >= LogLevel::Info;
        }
        if keep_current {
            kept.push(line);
        }
    }
    kept
}

/// Redacts one log line: the record header is kept as it is (date, time,
/// module and level are not personal), the message goes through
/// [`redact_message`]. A continuation line is redacted whole.
pub fn redact_line(line: &str, known_ids: &[String]) -> String {
    match split_record_header(line) {
        Some((header, _, message)) => format!("{header}{}", redact_message(message, known_ids)),
        None => redact_message(line, known_ids),
    }
}

/// Keeps INFO and above, redacts every kept line and keeps the newest lines
/// that fit in `max_bytes` (counting a newline after each line), cutting
/// only at line boundaries. The cap applies to the redacted text. Returns
/// the text and whether older lines were left out.
pub fn redacted_log_tail(log: &str, known_ids: &[String], max_bytes: usize) -> (String, bool) {
    let kept = info_and_above(log);
    let mut tail: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut truncated = false;
    for line in kept.iter().rev() {
        let redacted = redact_line(line, known_ids);
        let cost = redacted.len() + 1;
        if used + cost > max_bytes {
            truncated = true;
            break;
        }
        used += cost;
        tail.push(redacted);
    }
    tail.reverse();
    let mut text = tail.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    (text, truncated)
}

// ── Redaction ───────────────────────────────────────────────────────

/// Removes everything personal or secret from a log message: full device
/// ids in `known_ids`, recovery keys, bearer tokens, JWTs, URLs (web hosts
/// are kept), secret / identity / path fields, free paths, emails, AWS
/// access key ids, long token-like strings and file names. Each pass leaves
/// a bracketed placeholder that later passes do not touch.
pub fn redact_message(message: &str, known_ids: &[String]) -> String {
    let mut text = redact_known_ids(message, known_ids);
    text = redact_recovery_keys(&text);
    text = redact_bearer(&text);
    text = redact_jwts(&text);
    text = redact_urls(&text);
    text = redact_key_values(&text);
    text = redact_free_paths(&text);
    text = redact_emails(&text);
    text = redact_aws_key_ids(&text);
    text = redact_long_tokens(&text);
    redact_names_and_relative_paths(&text)
}

/// Whether `c` can be part of an identifier (`device_id`, `dest_path`).
fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Whether `c` is a Base32 character of a recovery key (A–Z, 2–7, any case).
fn is_base32(c: char) -> bool {
    c.is_ascii_alphabetic() || ('2'..='7').contains(&c)
}

/// Whether position `i` is not preceded by a letter or digit.
fn alnum_boundary_before(c: &[char], i: usize) -> bool {
    i == 0 || !c[i - 1].is_ascii_alphanumeric()
}

/// Whether position `i` (the end of a match) is not followed by a letter or
/// digit.
fn alnum_boundary_after(c: &[char], i: usize) -> bool {
    i >= c.len() || !c[i].is_ascii_alphanumeric()
}

/// Whether the characters from `i` equal `word`, ignoring ASCII case.
fn starts_with_ci(c: &[char], i: usize, word: &str) -> bool {
    let mut j = i;
    for w in word.chars() {
        match c.get(j) {
            Some(x) if x.eq_ignore_ascii_case(&w) => j += 1,
            _ => return false,
        }
    }
    true
}

/// Length of the run of characters from `i` that satisfy `pred`.
fn run_len(c: &[char], i: usize, pred: impl Fn(char) -> bool) -> usize {
    c.get(i..)
        .map(|rest| rest.iter().take_while(|x| pred(**x)).count())
        .unwrap_or(0)
}

/// Whether `s` is shaped like a UUID (8-4-4-4-12 hex digits).
fn is_uuid(s: &str) -> bool {
    Uuid::try_parse(s).is_ok() && s.len() == 36
}

/// Whether `s` is a placeholder this module wrote (`[path]`, `[device-id]`).
fn is_placeholder(s: &str) -> bool {
    s.len() > 2
        && s.starts_with('[')
        && s.ends_with(']')
        && s[1..s.len() - 1]
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-')
}

/// Replaces every occurrence of the full device ids in `known_ids` (ASCII
/// case ignored) with `[device-id]`. Ids shorter than 8 characters are
/// skipped: they would match ordinary words.
fn redact_known_ids(message: &str, known_ids: &[String]) -> String {
    let mut text = message.to_string();
    for id in known_ids {
        let id = id.trim();
        if id.len() < 8 || !id.is_ascii() {
            continue;
        }
        let needle = id.to_ascii_lowercase();
        let mut out = String::with_capacity(text.len());
        let lower = text.to_ascii_lowercase();
        let mut last = 0;
        for (pos, _) in lower.match_indices(&needle) {
            out.push_str(&text[last..pos]);
            out.push_str(DEVICE_ID);
            last = pos + needle.len();
        }
        out.push_str(&text[last..]);
        text = out;
    }
    text
}

/// Replaces recovery-key-shaped strings with `[recovery-key]`:
/// - `CLRK` (any case) followed by dash-separated groups, a direct run of
///   letters and digits, or space-separated groups of exactly 4 upper-case
///   Base32 characters (the key typed with spaces), at least 4 characters
///   in all.
///   The bare word (`CLRK prefix`) is left alone;
/// - six or more dash-separated groups of 4 Base32 characters without the
///   prefix (a key pasted without `CLRK-`). A UUID does not match: its
///   groups are not all 4 long.
fn redact_recovery_keys(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if let Some(end) = recovery_key_end(&c, i) {
            out.push_str(RECOVERY_KEY);
            i = end;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// The end of a recovery key starting at `i`, if one starts there.
fn recovery_key_end(c: &[char], i: usize) -> Option<usize> {
    if !alnum_boundary_before(c, i) {
        return None;
    }
    if starts_with_ci(c, i, "CLRK") {
        let mut j = i + 4;
        let direct = run_len(c, j, |x| x.is_ascii_alphanumeric());
        let mut consumed = direct;
        let mut dashed = false;
        j += direct;
        loop {
            match c.get(j) {
                Some('-') | Some('_') => {
                    let run = run_len(c, j + 1, |x| x.is_ascii_alphanumeric());
                    if (1..=8).contains(&run) {
                        consumed += run;
                        dashed = true;
                        j += 1 + run;
                        continue;
                    }
                }
                // Space-separated groups only for a key typed with spaces
                // (never after dash groups), and only upper-case Base32, so
                // an ordinary word after a key ("... into") is not eaten.
                Some(' ') if !dashed => {
                    let run = run_len(c, j + 1, |x| x.is_ascii_alphanumeric());
                    let upper32 = run_len(c, j + 1, |x| {
                        x.is_ascii_uppercase() || ('2'..='7').contains(&x)
                    });
                    if run == 4 && upper32 == 4 {
                        consumed += 4;
                        j += 5;
                        continue;
                    }
                }
                _ => {}
            }
            break;
        }
        return (consumed >= 4).then_some(j);
    }
    let mut j = i;
    let mut groups = 0;
    loop {
        let run = run_len(c, j, |x| x.is_ascii_alphanumeric());
        if run != 4 || run_len(c, j, is_base32) != 4 {
            break;
        }
        groups += 1;
        j += 4;
        if c.get(j) == Some(&'-') && run_len(c, j + 1, |x| x.is_ascii_alphanumeric()) == 4 {
            j += 1;
            continue;
        }
        break;
    }
    (groups >= 6 && alnum_boundary_after(c, j)).then_some(j)
}

/// Replaces the token after `Bearer` (any case) with `[redacted]`.
fn redact_bearer(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if alnum_boundary_before(&c, i) && starts_with_ci(&c, i, "bearer") {
            let spaces = run_len(&c, i + 6, |x| x == ' ');
            let token = run_len(&c, i + 6 + spaces, |x| {
                !x.is_whitespace() && x != '"' && x != '\''
            });
            if spaces >= 1 && token >= 1 {
                out.extend(&c[i..i + 6 + spaces]);
                out.push_str(REDACTED);
                i += 6 + spaces + token;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Replaces JWT-shaped strings (`eyJ...` with at least one dot) with
/// `[token]`.
fn redact_jwts(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    let jwt_char = |x: char| x.is_ascii_alphanumeric() || x == '_' || x == '-' || x == '.';
    while i < c.len() {
        if alnum_boundary_before(&c, i) && starts_with_ci(&c, i, "eyj") && c[i] == 'e' {
            let len = run_len(&c, i, jwt_char);
            if len >= 10 && c[i..i + len].contains(&'.') {
                out.push_str(TOKEN);
                i += len;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Rewrites URLs. Web URLs (`http`, `https`, `ws`, `wss`) keep the scheme
/// and host (useful to tell "server unreachable" apart), lose any user info,
/// and their path and query become `/[redacted]`. Any other scheme
/// (`file`, `content`, `sftp`, `s3`, ...) becomes `[url]` entirely.
fn redact_urls(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if c[i] == ':' && c.get(i + 1) == Some(&'/') && c.get(i + 2) == Some(&'/') {
            // The scheme was already copied to `out`; it is ASCII, so its
            // char count is its byte count.
            let scheme_len = c[..i]
                .iter()
                .rev()
                .take_while(|x| x.is_ascii_alphanumeric() || matches!(x, '+' | '.' | '-'))
                .count();
            if scheme_len > 0 && c[i - scheme_len].is_ascii_alphabetic() {
                let scheme: String = c[i - scheme_len..i].iter().collect::<String>();
                let rest_start = i + 3;
                let rest_len = run_len(&c, rest_start, |x| {
                    !x.is_whitespace() && !matches!(x, '"' | '\'' | '<' | '>' | ')' | ']' | '`')
                });
                let rest: String = c[rest_start..rest_start + rest_len].iter().collect();
                out.truncate(out.len() - scheme_len);
                let lower = scheme.to_ascii_lowercase();
                if matches!(lower.as_str(), "http" | "https" | "ws" | "wss") {
                    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
                    let authority = &rest[..authority_end];
                    let host = authority.rsplit('@').next().unwrap_or("");
                    out.push_str(&scheme);
                    out.push_str("://");
                    out.push_str(host);
                    if authority_end < rest.len() {
                        out.push('/');
                        out.push_str(REDACTED);
                    }
                } else {
                    out.push_str(URL);
                }
                i = rest_start + rest_len;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// What a field's value is redacted as, by the field's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldClass {
    /// Passwords, tokens, keys and storage credentials.
    Secret,
    /// A device id.
    DeviceId,
    /// Who or what the user is: user id, email, host and device names.
    Identity,
    /// A path, file or folder name, bucket or prefix.
    Path,
}

/// Name fragments that make a field secret wherever they appear.
const SECRET_FRAGMENTS: [&str; 20] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "authorization",
    "apikey",
    "api_key",
    "access_key",
    "accesskey",
    "private_key",
    "credential",
    "recovery_key",
    "refresh",
    "cookie",
    "signature",
    "session_key",
    "mnemonic",
    "client_secret",
    "auth_header",
];

/// Whole underscore-separated name parts that make a field secret.
const SECRET_PARTS: [&str; 8] = ["key", "dek", "kek", "pwd", "pass", "pin", "otp", "salt"];

/// Field names whose value is an identity value.
const IDENTITY_NAMES: [&str; 11] = [
    "user_id",
    "hostname",
    "host_name",
    "host",
    "username",
    "user_name",
    "login",
    "owner",
    "account",
    "device_name",
    "computer_name",
];

/// Whole name parts that make a field a path or a name.
const PATH_PARTS: [&str; 17] = [
    "path",
    "paths",
    "dest",
    "destination",
    "source",
    "src",
    "dir",
    "directory",
    "folder",
    "file",
    "filename",
    "name",
    "dirname",
    "root",
    "location",
    "bucket",
    "prefix",
];

/// Decides from a field's name whether (and how) its value is redacted.
fn classify_field(name: &str) -> Option<FieldClass> {
    let lower = name.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('_').filter(|p| !p.is_empty()).collect();
    if SECRET_FRAGMENTS.iter().any(|f| lower.contains(f))
        || parts.iter().any(|p| SECRET_PARTS.contains(p))
    {
        return Some(FieldClass::Secret);
    }
    if lower.ends_with("device_id") || lower == "machine_id" {
        return Some(FieldClass::DeviceId);
    }
    if IDENTITY_NAMES.contains(&lower.as_str()) || parts.contains(&"email") {
        return Some(FieldClass::Identity);
    }
    if parts.iter().any(|p| PATH_PARTS.contains(p)) {
        return Some(FieldClass::Path);
    }
    None
}

/// Whether a field value can stay as it is for its class: empty values,
/// `None`/`null`, booleans and placeholders always; numbers and UUIDs too
/// for path fields (`file_size=88584`, `job_file_id=<uuid>`) and identity
/// fields keep nothing else.
fn keep_field_value(class: FieldClass, value: &str) -> bool {
    let v = value.trim().trim_matches(|x| x == '"' || x == '\'');
    if v.is_empty() || matches!(v, "None" | "null" | "true" | "false") || is_placeholder(v) {
        return true;
    }
    match class {
        FieldClass::Path => {
            is_uuid(v)
                || (v.chars().any(|x| x.is_ascii_digit())
                    && v.chars()
                        .all(|x| x.is_ascii_digit() || x == '.' || x == '-'))
        }
        FieldClass::Secret | FieldClass::DeviceId | FieldClass::Identity => false,
    }
}

/// How a field assigns its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Assign {
    /// `key=value` (tracing fields).
    Equals,
    /// `key: value` or `"key": value` (Debug structs, JSON, plain text).
    Colon,
}

/// Whether, from `i`, the text is a field name followed by `=` (not `==`):
/// the start of the next `key=value` field.
fn next_eq_field_at(c: &[char], i: usize) -> bool {
    let len = run_len(c, i, is_ident_char);
    len > 0
        && c[i].is_ascii_alphabetic()
        && c.get(i + len) == Some(&'=')
        && c.get(i + len + 1) != Some(&'=')
}

/// The end of a quoted string starting at `i` (just past the closing quote,
/// backslash escapes skipped), or the end of the text.
fn quoted_end(c: &[char], i: usize) -> usize {
    let quote = c[i];
    let mut j = i + 1;
    while j < c.len() {
        if c[j] == '\\' {
            j += 2;
            continue;
        }
        if c[j] == quote {
            return j + 1;
        }
        j += 1;
    }
    c.len()
}

/// The end of a bracketed value starting at the opener at `i` (just past
/// the matching closer; quoted strings inside are skipped), or the end of
/// the text.
fn bracketed_end(c: &[char], i: usize) -> usize {
    let mut depth = 0usize;
    let mut j = i;
    while j < c.len() {
        match c[j] {
            '"' | '\'' => {
                j = quoted_end(c, j);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    c.len()
}

/// The end of a field value starting at `start`: a quoted string, a
/// bracketed value (also `Some(...)` and `Name { ... }`), or plain text up
/// to the next ` key=` field (paths with spaces stay whole). Colon-style
/// plain values also stop at `,`, `}`, `)` and `]`.
fn field_value_end(c: &[char], start: usize, assign: Assign) -> usize {
    let Some(&first) = c.get(start) else {
        return start;
    };
    if first == '"' || first == '\'' {
        return quoted_end(c, start);
    }
    if matches!(first, '(' | '[' | '{') {
        return bracketed_end(c, start);
    }
    let ident = run_len(c, start, is_ident_char);
    if ident > 0 {
        match c.get(start + ident) {
            Some('(') => return bracketed_end(c, start + ident),
            Some(' ') if c.get(start + ident + 1) == Some(&'{') => {
                return bracketed_end(c, start + ident + 1)
            }
            _ => {}
        }
    }
    let mut j = start;
    while j < c.len() {
        if c[j] == ' ' && next_eq_field_at(c, j + 1) {
            return j;
        }
        if assign == Assign::Colon && matches!(c[j], ',' | '}' | ')' | ']') {
            return j;
        }
        j += 1;
    }
    c.len()
}

/// Redacts the values of fields whose name marks them as secret, a device
/// id, an identity value or a path: `password=...`, `device_id=...`,
/// `"refresh_token": "..."`, `secret_access_key: "..."`,
/// `dest=/a b/c.txt bytes=1`. Other fields are left for the later passes.
fn redact_key_values(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        let starts_name =
            (c[i].is_ascii_alphabetic() || c[i] == '_') && (i == 0 || !is_ident_char(c[i - 1]));
        if !starts_name {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let name_end = i + run_len(&c, i, is_ident_char);
        let quoted_name = i > 0 && c[i - 1] == '"' && c.get(name_end) == Some(&'"');
        let assignment = match c.get(name_end) {
            Some('=') if c.get(name_end + 1) != Some(&'=') && (i == 0 || c[i - 1] != '=') => {
                Some((Assign::Equals, name_end + 1))
            }
            Some('"') if quoted_name && c.get(name_end + 1) == Some(&':') => {
                let spaces = run_len(&c, name_end + 2, |x| x == ' ');
                Some((Assign::Colon, name_end + 2 + spaces))
            }
            Some(':') if c.get(name_end + 1) == Some(&' ') => {
                let spaces = run_len(&c, name_end + 1, |x| x == ' ');
                Some((Assign::Colon, name_end + 1 + spaces))
            }
            _ => None,
        };
        let Some((assign, value_start)) = assignment else {
            out.extend(&c[i..name_end]);
            i = name_end;
            continue;
        };
        out.extend(&c[i..value_start]);
        let name: String = c[i..name_end].iter().collect();
        if let Some(class) = classify_field(&name) {
            let value_end = field_value_end(&c, value_start, assign);
            let value: String = c[value_start..value_end].iter().collect();
            if keep_field_value(class, &value) {
                out.push_str(&value);
            } else {
                out.push_str(match class {
                    FieldClass::Secret | FieldClass::Identity => REDACTED,
                    FieldClass::DeviceId => DEVICE_ID,
                    FieldClass::Path => PATH,
                });
            }
            i = value_end;
        } else {
            i = value_start;
        }
    }
    out
}

/// Whether a free path may start at `i`: at the start of the text or after
/// a space, `=`, a quote, `(`, `<`, `,` or `[`.
fn path_boundary_before(c: &[char], i: usize) -> bool {
    i == 0
        || c[i - 1].is_whitespace()
        || matches!(c[i - 1], '=' | '"' | '\'' | '(' | '<' | ',' | '[')
}

/// Whether a path starts at `i`: `/x`, `~/`, `./`, `../`, `C:\`, `C:/` or
/// `\\server`. API routes (`/api/...`) are not paths of the user's.
fn path_starts_at(c: &[char], i: usize) -> bool {
    let at = |k: usize| c.get(i + k).copied();
    let path_char = |x: Option<char>| {
        x.is_some_and(|x| x.is_alphanumeric() || matches!(x, '.' | '_' | '~' | '-' | '$'))
    };
    match at(0) {
        Some('/') => path_char(at(1)) && !starts_with_ci(c, i, "/api/"),
        Some('~') => at(1) == Some('/'),
        Some('.') => at(1) == Some('/') || (at(1) == Some('.') && at(2) == Some('/')),
        Some('\\') => at(1) == Some('\\') && path_char(at(2)),
        Some(x) if x.is_ascii_alphabetic() => {
            at(1) == Some(':')
                && matches!(at(2), Some('\\') | Some('/'))
                && alnum_boundary_before(c, i)
        }
        _ => false,
    }
}

/// The end of a free path starting at `i`: the closing quote when the path
/// follows a quote; otherwise the next ` key=` field, `: `, `, `, a quote
/// or the end of the text (unquoted paths can hold spaces, so the rest of
/// the text goes with them).
fn free_path_end(c: &[char], i: usize) -> usize {
    if i > 0 && matches!(c[i - 1], '"' | '\'') {
        let quote = c[i - 1];
        return c[i..]
            .iter()
            .position(|x| *x == quote)
            .map_or(c.len(), |p| i + p);
    }
    let mut j = i;
    while j < c.len() {
        let next = c.get(j + 1).copied();
        if c[j] == ' ' && next_eq_field_at(c, j + 1) {
            return j;
        }
        if matches!(c[j], ':' | ',') && next == Some(' ') {
            return j;
        }
        if c[j] == '"' {
            return j;
        }
        j += 1;
    }
    c.len()
}

/// Replaces absolute and home-relative paths found anywhere in the text
/// with `[path]` (Unix, `~/`, `./`, Windows drive and UNC paths).
fn redact_free_paths(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if path_boundary_before(&c, i) && path_starts_at(&c, i) {
            if starts_with_ci(&c, i, "/api/") {
                let len = run_len(&c, i, |x| !x.is_whitespace());
                out.extend(&c[i..i + len]);
                i += len;
                continue;
            }
            out.push_str(PATH);
            i = free_path_end(&c, i);
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Replaces email addresses (also masked ones like `a***@example.com`)
/// with `[email]`.
fn redact_emails(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let local_char = |x: char| {
        x.is_ascii_alphanumeric() || matches!(x, '.' | '_' | '%' | '+' | '*' | '-' | '\'')
    };
    let domain_char = |x: char| x.is_ascii_alphanumeric() || matches!(x, '.' | '-');
    let mut i = 0;
    while i < c.len() {
        if c[i] == '@' {
            let local = c[..i].iter().rev().take_while(|x| local_char(**x)).count();
            let mut domain = run_len(&c, i + 1, domain_char);
            while domain > 0 && c[i + domain] == '.' {
                domain -= 1;
            }
            let domain_text: String = c[i + 1..i + 1 + domain].iter().collect();
            let tld_ok = domain_text.rsplit_once('.').is_some_and(|(host, tld)| {
                !host.is_empty() && tld.len() >= 2 && tld.chars().all(|x| x.is_ascii_alphabetic())
            });
            if local > 0 && tld_ok {
                // The local part was copied to `out` already; it is ASCII.
                out.truncate(out.len() - local);
                out.push_str(EMAIL);
                i += 1 + domain;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// AWS access key id prefixes (long-term and temporary keys and other
/// unique ids).
const AWS_KEY_PREFIXES: [&str; 8] = [
    "AKIA", "ASIA", "AGPA", "AIDA", "AROA", "ANPA", "ANVA", "AIPA",
];

/// Replaces AWS access key ids (a known prefix plus 16 upper-case letters
/// or digits) with `[access-key]`.
fn redact_aws_key_ids(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if alnum_boundary_before(&c, i) {
            let prefix: String = c[i..c.len().min(i + 4)].iter().collect();
            if AWS_KEY_PREFIXES.contains(&prefix.as_str())
                && run_len(&c, i + 4, |x| x.is_ascii_uppercase() || x.is_ascii_digit()) == 16
            {
                out.push_str(ACCESS_KEY);
                i += 20;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Characters a token-like string is made of (Base64, Base64url, hex).
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '_' | '-' | '.' | '~')
}

/// Whether `s` looks like a token or secret: 24+ characters with both
/// letters and digits, or 32+ characters with mixed case. UUIDs (job and
/// config ids, useful for support) are not tokens.
fn looks_like_token(s: &str) -> bool {
    if is_uuid(s) {
        return false;
    }
    let letters = s.chars().any(|x| x.is_ascii_alphabetic());
    let digits = s.chars().any(|x| x.is_ascii_digit());
    let upper = s.chars().any(|x| x.is_ascii_uppercase());
    let lower = s.chars().any(|x| x.is_ascii_lowercase());
    (s.len() >= 24 && letters && digits) || (s.len() >= 32 && upper && lower)
}

/// Replaces long token-like strings (secret access keys, refresh tokens,
/// hashes, Base64 blobs) with `[redacted]`. Trailing `=` padding goes with
/// the token; trailing `.`, `-` and `_` (end of a sentence) stay.
fn redact_long_tokens(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if is_token_char(c[i]) && (i == 0 || !is_token_char(c[i - 1])) {
            let len = run_len(&c, i, is_token_char);
            let mut core = len;
            while core > 0 && matches!(c[i + core - 1], '.' | '-' | '_') {
                core -= 1;
            }
            let token: String = c[i..i + core].iter().collect();
            if looks_like_token(&token) {
                out.push_str(REDACTED);
                let padding = run_len(&c, i + len, |x| x == '=');
                if core == len {
                    i += len + padding;
                } else {
                    out.extend(&c[i + core..i + len]);
                    i += len;
                }
                continue;
            }
            out.extend(&c[i..i + len]);
            i += len;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Characters that end a word for the file-name pass.
fn is_word_break(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '(' | ')' | ',' | ';' | '=' | '<' | '>' | '[' | ']' | '{' | '}' | '`'
        )
}

/// Replaces file names (`photo.jpg`, `Tax return 2025.pdf` keeps only the
/// last word as `[name]`) and relative paths (`Documents/tax`) with
/// placeholders. Module paths (`a::b`), emails, URLs and placeholders are
/// left alone; so are numbers and versions (`1.5`, `v0.2.1`).
fn redact_names_and_relative_paths(message: &str) -> String {
    let c: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < c.len() {
        if is_word_break(c[i]) {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let len = run_len(&c, i, |x| !is_word_break(x));
        let word: String = c[i..i + len].iter().collect();
        let core = word.trim_end_matches(['.', ':', '!', '?']);
        let tail = &word[core.len()..];
        if let Some(placeholder) = word_placeholder(core) {
            out.push_str(placeholder);
            out.push_str(tail);
        } else {
            out.push_str(&word);
        }
        i += len;
    }
    out
}

/// The placeholder for a word that is a relative path or a file name.
fn word_placeholder(word: &str) -> Option<&'static str> {
    if word.contains("::") || word.contains('@') || word.contains("://") || word.is_empty() {
        return None;
    }
    if let Some((before, after)) = word.split_once('/') {
        let letters = |s: &str| s.chars().filter(|x| x.is_alphabetic()).count();
        if letters(before) >= 1 && letters(after) >= 2 {
            return Some(PATH);
        }
    }
    let (stem, ext) = word.rsplit_once('.')?;
    let ext_ok = (1..=5).contains(&ext.len())
        && ext.chars().all(|x| x.is_ascii_alphanumeric())
        && ext.chars().any(|x| x.is_ascii_alphabetic());
    let stem_ok = stem.chars().any(|x| x.is_alphabetic());
    (ext_ok && stem_ok).then_some(NAME)
}

// ── The report ──────────────────────────────────────────────────────

/// A failed backup listed in the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJob {
    /// The job id (a server-assigned UUID, not personal).
    pub id: Uuid,
    /// The job status, which serves as its error code (`failed`,
    /// `completed_with_errors`). The server keeps no other code per job.
    pub status: String,
    /// When the job started, as the server reported it.
    pub started_at: String,
}

/// The failed backups the report could find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailedJobs {
    /// The jobs were listed; these failed.
    Listed(Vec<FailedJob>),
    /// The job list couldn't be read (offline, signed out).
    Unavailable,
}

/// The failed jobs among `jobs`, in the order given (newest first).
pub fn failed_jobs_from(jobs: &[BackupJobSummary]) -> Vec<FailedJob> {
    jobs.iter()
        .filter(|j| FAILED_JOB_STATUSES.contains(&j.status.as_str()))
        .map(|j| FailedJob {
            id: j.id,
            status: j.status.clone(),
            started_at: j.started_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        })
        .collect()
}

/// What could be read of the app log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogSource {
    /// The raw log text (older file first).
    Text(String),
    /// No log file was found.
    NotFound,
    /// A log file exists but couldn't be read.
    Unreadable,
}

/// Everything the report states besides the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportFacts {
    /// Version, channel, platform, OS version and model.
    pub app: AppInfoResponse,
    /// The device id as the session knows it (only its short form is
    /// written).
    pub device_id: Option<String>,
    /// The failed backups found.
    pub failed_jobs: FailedJobs,
}

/// Builds the report text from the facts and the log. This is the only
/// place the report is put together: the preview and the (later) upload
/// both use its output. `known_ids` are full device ids to remove from the
/// log lines.
pub fn build_report(
    facts: &ReportFacts,
    log: &LogSource,
    known_ids: &[String],
) -> DiagnosticsReportResponse {
    let mut text = String::from("CloudLess diagnostics report\n\n");
    let app = &facts.app;
    text.push_str(&format!("App version: {}\n", app.version));
    text.push_str(&format!("Build channel: {}\n", app.channel));
    text.push_str(&format!("Platform: {}\n", app.platform));
    text.push_str(&format!(
        "OS version: {}\n",
        app.os_version.as_deref().unwrap_or("unknown")
    ));
    text.push_str(&format!(
        "Model: {}\n",
        app.model.as_deref().unwrap_or("unknown")
    ));
    let short = facts
        .device_id
        .as_deref()
        .map(short_device_id)
        .filter(|s| !s.is_empty());
    text.push_str(&format!(
        "Device: {}\n",
        short.as_deref().unwrap_or("not set up")
    ));

    text.push_str(&format!(
        "\nFailed backups (last {DIAGNOSTICS_JOBS_CHECKED} jobs checked):\n"
    ));
    match &facts.failed_jobs {
        FailedJobs::Listed(jobs) if jobs.is_empty() => text.push_str("- none\n"),
        FailedJobs::Listed(jobs) => {
            for job in jobs {
                text.push_str(&format!(
                    "- {} {} (started {})\n",
                    job.id, job.status, job.started_at
                ));
            }
        }
        FailedJobs::Unavailable => text.push_str("- couldn't be read\n"),
    }

    text.push_str("\nLog (INFO and above, paths, names, emails, tokens and keys removed):\n");
    let (log_text, log_truncated) = match log {
        LogSource::Text(raw) => redacted_log_tail(raw, known_ids, DIAGNOSTICS_LOG_TAIL_MAX_BYTES),
        LogSource::NotFound => (String::new(), false),
        LogSource::Unreadable => (String::new(), false),
    };
    match log {
        LogSource::NotFound => text.push_str("No log file was found.\n"),
        LogSource::Unreadable => text.push_str("The log couldn't be read.\n"),
        LogSource::Text(_) if log_text.is_empty() => text.push_str("No log lines.\n"),
        LogSource::Text(_) => {
            if log_truncated {
                text.push_str("(older lines left out)\n");
            }
            text.push_str(&log_text);
        }
    }
    DiagnosticsReportResponse {
        text,
        log_bytes: log_text.len(),
        log_truncated,
    }
}

// ── Reading the log files ───────────────────────────────────────────

/// The folder the app log is written to, the same one the log plugin uses
/// (see [`crate::logging::log_targets`]).
pub fn log_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    match crate::logging::log_destination_for(crate::account_state::data_dir_env_value().as_deref())
    {
        LogDestination::DataDirFolder(path) => Some(path),
        LogDestination::PlatformLogDir => match app.path().app_log_dir() {
            Ok(dir) => Some(dir),
            Err(e) => {
                tracing::warn!(error = %e, "Couldn't resolve the log folder for diagnostics");
                None
            }
        },
    }
}

/// From the file names in the log folder, the files the report reads,
/// older first: the newest rotated file (`<name>_<timestamp>.log`, names
/// sort by time) and the active file (`<name>.log`). The active file is
/// `CloudLess.log` when present, otherwise the only other `.log` file
/// without a timestamp.
pub fn pick_log_files(names: &[String]) -> Vec<String> {
    let preferred = format!("{LOG_FILE_NAME}.log");
    let actives: Vec<&String> = names
        .iter()
        .filter(|n| n.ends_with(".log") && !n.contains('_'))
        .collect();
    let active = if names.contains(&preferred) {
        Some(preferred)
    } else if actives.len() == 1 {
        Some(actives[0].clone())
    } else {
        None
    };
    let Some(active) = active else {
        return Vec::new();
    };
    let stem = active.trim_end_matches(".log");
    let rotated_prefix = format!("{stem}_");
    let newest_rotated = names
        .iter()
        .filter(|n| n.starts_with(&rotated_prefix) && n.ends_with(".log"))
        .max()
        .cloned();
    newest_rotated.into_iter().chain(Some(active)).collect()
}

/// Reads the log files the report needs from `dir` (blocking: call it from
/// `spawn_blocking`). Invalid UTF-8 is replaced, not refused.
pub fn read_log_source(dir: &Path) -> LogSource {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LogSource::NotFound,
        Err(e) => {
            tracing::warn!(error = %e, "Couldn't list the log folder for diagnostics");
            return LogSource::Unreadable;
        }
    };
    let names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let files = pick_log_files(&names);
    if files.is_empty() {
        return LogSource::NotFound;
    }
    let mut text = String::new();
    for name in files {
        match std::fs::read(dir.join(&name)) {
            Ok(bytes) => {
                text.push_str(&String::from_utf8_lossy(&bytes));
                if !text.ends_with('\n') {
                    text.push('\n');
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "Couldn't read a log file for diagnostics");
                return LogSource::Unreadable;
            }
        }
    }
    LogSource::Text(text)
}

#[cfg(test)]
mod tests {
    //! Samples are synthetic but follow the real shapes of this app's log
    //! lines (`docs/engineering/desktop-app-logging.md`, tracing fields as
    //! tauri-plugin-log writes them). No value here belongs to a real user.
    use super::*;

    /// A fake device id used in samples.
    const DEVICE: &str = "01a264dc-90e4-7003-8a59-ee0c475c2d81";

    /// Known ids for the samples.
    fn ids() -> Vec<String> {
        vec![DEVICE.to_string()]
    }

    /// Redacts a message with the sample ids.
    fn r(msg: &str) -> String {
        redact_message(msg, &ids())
    }

    /// Asserts none of `secrets` is left in `out`.
    fn assert_gone(out: &str, secrets: &[&str]) {
        for s in secrets {
            assert!(!out.contains(s), "{s:?} still in {out:?}");
        }
    }

    // ── headers and levels ──

    /// Desktop and phone headers both parse; the level is read from them.
    #[test]
    fn record_headers_parse_on_desktop_and_phone() {
        let desktop = "[2026-12-23][10:00:00][tauri_lib::commands][INFO] Backup started";
        let (h, l, m) = split_record_header(desktop).expect("desktop header");
        assert_eq!(h, "[2026-12-23][10:00:00][tauri_lib::commands][INFO] ");
        assert_eq!(l, LogLevel::Info);
        assert_eq!(m, "Backup started");
        let phone = "[cloudless_core::applications::backup][WARN] Upload retry";
        let (_, l, m) = split_record_header(phone).expect("phone header");
        assert_eq!(l, LogLevel::Warn);
        assert_eq!(m, "Upload retry");
    }

    /// A continuation line, or a message that contains `][INFO] ` after a
    /// space, is not a header.
    #[test]
    fn lines_that_are_not_headers_are_rejected() {
        assert!(split_record_header("    at frame 3").is_none());
        assert!(split_record_header("[note with space][INFO] x").is_none());
        assert!(split_record_header("[x][VERBOSE] y").is_none());
    }

    /// DEBUG and TRACE records go, with their continuation lines; INFO,
    /// WARN and ERROR stay with theirs. Lines before the first header go.
    #[test]
    fn only_info_and_above_are_kept() {
        let log = "orphan line\n\
            [2026-12-23][10:00:00][tauri_lib::commands][DEBUG] run_backup; device_id=01a264dc-90e4-7003-8a59-ee0c475c2d81\n\
            debug continuation\n\
            [2026-12-23][10:00:01][tauri_lib::commands][INFO] Backup started\n\
            [2026-12-23][10:00:02][cloudless_core::x][ERROR] Upload failed\n\
            error continuation\n\
            [2026-12-23][10:00:03][cloudless_core::x][TRACE] chunk 4\n";
        let kept = info_and_above(log);
        assert_eq!(
            kept,
            vec![
                "[2026-12-23][10:00:01][tauri_lib::commands][INFO] Backup started",
                "[2026-12-23][10:00:02][cloudless_core::x][ERROR] Upload failed",
                "error continuation",
            ]
        );
    }

    /// The header is kept as it is; only the message is redacted.
    #[test]
    fn redact_line_keeps_the_header() {
        let line = "[2026-12-23][10:00:00][tauri_lib::commands][INFO] Opened /Users/alex/Docs";
        assert_eq!(
            redact_line(line, &ids()),
            "[2026-12-23][10:00:00][tauri_lib::commands][INFO] Opened [path]"
        );
    }

    // ── real line shapes ──

    /// `run_backup` span fields: the device id goes, the config id and the
    /// Debug struct stay.
    #[test]
    fn run_backup_span_loses_the_device_id() {
        let out = r("run_backup; device_id=01a264dc-90e4-7003-8a59-ee0c475c2d81 cancel=CancellationToken { is_cancelled: false } config_id=0198aa00-1111-7222-8333-444455556666");
        assert_gone(&out, &[DEVICE]);
        assert!(out.contains("device_id=[device-id]"), "{out}");
        assert!(
            out.contains("config_id=0198aa00-1111-7222-8333-444455556666"),
            "{out}"
        );
        assert!(out.contains("is_cancelled: false"), "{out}");
    }

    /// A device id outside a `device_id=` field is still removed.
    #[test]
    fn known_device_id_is_removed_anywhere() {
        let out = r("Resolved device 01A264DC-90E4-7003-8A59-EE0C475C2D81 for this phone");
        assert_eq!(out, "Resolved device [device-id] for this phone");
    }

    /// `sync_filesystem_to_index` with a quoted and an unquoted path.
    #[test]
    fn sync_span_loses_both_paths() {
        let out = r("sync_filesystem_to_index; source_directory=\"/Users/alex/Tax Papers\" config_id=0198aa00-1111-7222-8333-444455556666 source=/Users/alex/Tax Papers");
        assert_gone(&out, &["alex", "Tax", "Papers", "/Users"]);
        assert!(out.contains("source_directory=[path]"), "{out}");
        assert!(out.ends_with("source=[path]"), "{out}");
    }

    /// `restore_file` with an unquoted path holding spaces and brackets,
    /// followed by another field.
    #[test]
    fn restore_span_with_spaces_and_brackets_loses_the_name() {
        let out = r("restore_file; dest_path=\"/Users/alex/Bills/Gas-V2 copy (1) copy (1).json\" dest=/Users/alex/Bills/Gas-V2 copy (1).json bytes_restored=116536");
        assert_gone(&out, &["alex", "Bills", "Gas", "copy", ".json"]);
        assert!(out.contains("bytes_restored=116536"), "{out}");
    }

    /// A completion line keeps its counts and timings.
    #[test]
    fn file_backed_up_line_keeps_its_numbers() {
        let line = "File backed up job_file_id=0198aa00-1111-7222-8333-444455556666 version=1 file_size=88584 chunks=1 uploaded_bytes=0 deduplicated_chunks=1 elapsed_ms=3815 adapter_ms=400";
        assert_eq!(r(line), line);
    }

    /// Login lines lose the email, plain or masked.
    #[test]
    fn login_lines_lose_the_email() {
        let out = r("Login attempt for email: alex.smith+cl@example.co.uk");
        assert_eq!(out, "Login attempt for email: [redacted]");
        let out = r(
            "User logged in user_id=0198aa00-1111-7222-8333-444455556666 email=a***@example.com",
        );
        assert_eq!(out, "User logged in user_id=[redacted] email=[redacted]");
        let out = r("Sending code to a***@example.com now");
        assert_eq!(out, "Sending code to [email] now");
    }

    /// Lines that hold nothing personal pass through unchanged.
    #[test]
    fn harmless_lines_are_unchanged() {
        for line in [
            "Slow command command=\"get_dashboard_stats\" elapsed_ms=1783",
            "Scheduler: backup completed for config 0198aa00-1111-7222-8333-444455556666",
            "Creating storage adaptor for integrity check storage_type=\"GoogleDrive\"",
            "Recovery export storage_id=0198aa00-1111-7222-8333-444455556666 reason=\"unlock\" outcome=Written { slot: Slot(0), status: Ready }",
            "is_biometric_enabled;",
            "Upload took 1.5s at v0.2.1",
            "POST /api/backup_job/list returned 500",
        ] {
            assert_eq!(r(line), line);
        }
    }

    /// An enum value in a path-like field is removed too: the field name
    /// alone can't tell a folder name from an enum (over-redaction is the
    /// safe side).
    #[test]
    fn path_named_fields_are_redacted_even_for_enum_values() {
        assert_eq!(
            r("Opened this account's local file index source=Existing"),
            "Opened this account's local file index source=[path]"
        );
    }

    // ── secrets and credentials ──

    /// Storage credentials in tracing fields, Debug structs and JSON.
    #[test]
    fn storage_credentials_are_removed_in_every_shape() {
        let out = r("Testing S3 access_key_id=AKIAABCDEFGHIJKLMNOP secret_access_key=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY region=eu-west-1");
        assert_gone(
            &out,
            &["AKIAABCDEFGHIJKLMNOP", "wJalrXUtnFEMI", "EXAMPLEKEY"],
        );
        assert!(out.contains("region=eu-west-1"), "{out}");

        let out = r("config=S3Config { bucket: \"alex-photos\", access_key: \"AKIAZZZZZZZZZZZZZZZZ\", secret_key: \"abc/DEF+ghi123\", region: \"us-east-1\" }");
        assert_gone(
            &out,
            &["alex-photos", "AKIAZZZZZZZZZZZZZZZZ", "abc/DEF+ghi123"],
        );
        assert!(out.contains("region: \"us-east-1\""), "{out}");

        let out = r(
            r#"token response {"access_token": "ya29.a0AfB_byC1x2", "refresh_token": "1//0gLmN-abc", "expires_in": 3599}"#,
        );
        assert_gone(&out, &["ya29", "1//0gLmN"]);
        assert!(out.contains("\"expires_in\": 3599"), "{out}");

        let out = r("sftp login password=hunter2 passphrase=\"open sesame\" port=22");
        assert_gone(&out, &["hunter2", "open sesame"]);
        assert!(out.contains("port=22"), "{out}");
    }

    /// A bare AWS access key id in free text.
    #[test]
    fn bare_aws_access_key_id_is_removed() {
        assert_eq!(
            r("key ASIAQWERTYUIOPASDFGH rejected"),
            "key [access-key] rejected"
        );
    }

    /// Bearer tokens and JWTs, in headers and alone.
    #[test]
    fn bearer_tokens_and_jwts_are_removed() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.sflKxwRJSMeKKF2QT4fwpM";
        let out = r(&format!("request headers Authorization: Bearer {jwt}"));
        assert_gone(&out, &["eyJ", "sflKx"]);
        let out = r(&format!("header bearer {jwt} sent"));
        assert_eq!(out, "header bearer [redacted] sent");
        let out = r(&format!("decoded {jwt}"));
        assert_eq!(out, "decoded [token]");
    }

    /// Long random-looking strings (a secret access key alone, a hash) go;
    /// UUIDs stay.
    #[test]
    fn long_tokens_go_but_uuids_stay() {
        let out = r(
            "got wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY2 and 0198aa00-1111-7222-8333-444455556666.",
        );
        assert_eq!(
            out,
            "got [redacted] and 0198aa00-1111-7222-8333-444455556666."
        );
        let out =
            r("chunk 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 missing");
        assert_eq!(out, "chunk [redacted] missing");
    }

    // ── recovery keys ──

    /// A recovery key in every shape a user or a bug could produce.
    #[test]
    fn recovery_key_shapes_are_removed() {
        let key = "CLRK-ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567-ABCD-EFGH-IJKL-MN";
        assert_eq!(
            r(&format!("pasted {key} into field")),
            "pasted [recovery-key] into field"
        );
        assert_eq!(
            r("typed clrk-abcd-efgh-ijkl-mnop-qrst-uvwx"),
            "typed [recovery-key]"
        );
        assert_eq!(
            r("typed CLRK ABCD EFGH IJKL MNOP then"),
            "typed [recovery-key] then"
        );
        assert_eq!(r("raw CLRKABCDEFGHIJKL"), "raw [recovery-key]");
        let bare = "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567";
        assert_eq!(r(&format!("bare {bare}")), "bare [recovery-key]");
        // A key in a field is removed whether the field name says so or not.
        assert_eq!(r(&format!("value={key}")), "value=[recovery-key]");
        assert_eq!(r("recovery_key=whatever"), "recovery_key=[redacted]");
    }

    /// The word CLRK alone, and short dash words, are not keys.
    #[test]
    fn recovery_key_lookalikes_stay() {
        assert_eq!(
            r("the CLRK prefix is missing"),
            "the CLRK prefix is missing"
        );
        assert_eq!(
            r("a well-made long-term plan"),
            "a well-made long-term plan"
        );
    }

    // ── paths, names, urls ──

    /// Free paths on every platform, in text and in error messages.
    #[test]
    fn free_paths_are_removed_on_every_platform() {
        assert_eq!(
            r("Failed to open /storage/emulated/0/DCIM/Camera: denied"),
            "Failed to open [path]: denied"
        );
        assert_eq!(r("read ~/Documents/Taxes failed"), "read [path]");
        assert_eq!(
            r("path C:\\Users\\Alex\\My Files bytes=3"),
            "path [path] bytes=3"
        );
        assert_eq!(r("share \\\\nas\\backup gone"), "share [path]");
        assert_eq!(
            r("open(\"/var/mobile/Containers/Data/x y\") failed"),
            "open(\"[path]\") failed"
        );
    }

    /// Relative paths and file names on their own.
    #[test]
    fn relative_paths_and_file_names_are_removed() {
        assert_eq!(
            r("skipped Photos/2025/beach.jpg today"),
            "skipped [path] today"
        );
        assert_eq!(r("hashing holiday.heic."), "hashing [name].");
        assert_eq!(
            r("Couldn't decode report.pdf, retrying"),
            "Couldn't decode [name], retrying"
        );
    }

    /// Module paths are not file names.
    #[test]
    fn module_paths_stay() {
        assert_eq!(
            r("error in cloudless_core::adapters::s3 and std::io::Error"),
            "error in cloudless_core::adapters::s3 and std::io::Error"
        );
    }

    /// Web URLs keep only their host; other schemes go entirely.
    #[test]
    fn urls_keep_only_web_hosts() {
        assert_eq!(
            r("GET https://user:pw@api.example.com/v1/files?name=x failed"),
            "GET https://api.example.com/[redacted] failed"
        );
        assert_eq!(r("open content://media/external/images/1"), "open [url]");
        assert_eq!(
            r("connect sftp://alex@nas.home:22/backups"),
            "connect [url]"
        );
        assert_eq!(
            r("see https://api.example.com"),
            "see https://api.example.com"
        );
    }

    // ── the log tail ──

    /// The cap is applied to redacted text, newest lines first, cutting at
    /// line boundaries.
    #[test]
    fn tail_keeps_the_newest_lines_that_fit() {
        let log = "[a][INFO] one\n[a][INFO] two\n[a][INFO] three\n";
        let (text, truncated) = redacted_log_tail(log, &[], 30);
        assert_eq!(text, "[a][INFO] two\n[a][INFO] three\n");
        assert!(truncated);
        let (text, truncated) = redacted_log_tail(log, &[], 1000);
        assert_eq!(text, "[a][INFO] one\n[a][INFO] two\n[a][INFO] three\n");
        assert!(!truncated);
        assert!(redacted_log_tail(log, &[], 5).0.is_empty());
    }

    /// The full report cap is 500 KB and a huge log stays under it.
    #[test]
    fn report_log_stays_under_the_cap() {
        let line = "[2026-12-23][10:00:00][tauri_lib::commands][INFO] Backup progress 50 percent\n";
        let log = line.repeat(20_000);
        let report = build_report(&facts(), &LogSource::Text(log), &ids());
        assert!(report.log_bytes <= DIAGNOSTICS_LOG_TAIL_MAX_BYTES);
        assert!(report.log_truncated);
        assert!(report.text.contains("(older lines left out)"));
    }

    // ── the report ──

    /// Facts for report tests.
    fn facts() -> ReportFacts {
        ReportFacts {
            app: AppInfoResponse {
                version: "0.4.0".into(),
                channel: "release".into(),
                platform: "android".into(),
                os_version: Some("15".into()),
                model: Some("Pixel 9".into()),
            },
            device_id: Some(DEVICE.into()),
            failed_jobs: FailedJobs::Listed(vec![FailedJob {
                id: Uuid::parse_str("0198aa00-1111-7222-8333-444455556666").expect("uuid"),
                status: "failed".into(),
                started_at: "2026-12-23 10:00:00 UTC".into(),
            }]),
        }
    }

    /// The report text is exactly the facts plus the redacted log: what the
    /// preview shows is what would be sent. A DEBUG line, the full device
    /// id, a path and a recovery key never reach it.
    #[test]
    fn report_holds_the_facts_and_only_the_redacted_log() {
        let log = "[2026-12-23][10:00:00][tauri_lib::commands][DEBUG] run_backup; device_id=01a264dc-90e4-7003-8a59-ee0c475c2d81 source=/Users/alex\n\
            [2026-12-23][10:00:01][cloudless_core::backup][ERROR] Upload failed for /Users/alex/Secret Plans.docx: timeout\n\
            [2026-12-23][10:00:02][tauri_lib::commands][INFO] key CLRK-ABCD-EFGH-IJKL-MNOP-QRST shown\n";
        let report = build_report(&facts(), &LogSource::Text(log.into()), &ids());
        let expected = "CloudLess diagnostics report\n\n\
            App version: 0.4.0\n\
            Build channel: release\n\
            Platform: android\n\
            OS version: 15\n\
            Model: Pixel 9\n\
            Device: 01a264dc\n\n\
            Failed backups (last 20 jobs checked):\n\
            - 0198aa00-1111-7222-8333-444455556666 failed (started 2026-12-23 10:00:00 UTC)\n\n\
            Log (INFO and above, paths, names, emails, tokens and keys removed):\n\
            [2026-12-23][10:00:01][cloudless_core::backup][ERROR] Upload failed for [path]: timeout\n\
            [2026-12-23][10:00:02][tauri_lib::commands][INFO] key [recovery-key] shown\n";
        assert_eq!(report.text, expected);
        assert_gone(
            &report.text,
            &[DEVICE, "alex", "Secret", "run_backup", "ABCD"],
        );
        assert!(!report.log_truncated);
    }

    /// Unknown facts and unreadable parts are stated plainly, never as raw
    /// error text.
    #[test]
    fn report_states_missing_parts_plainly() {
        let mut f = facts();
        f.app.os_version = None;
        f.app.model = None;
        f.device_id = None;
        f.failed_jobs = FailedJobs::Unavailable;
        let report = build_report(&f, &LogSource::NotFound, &[]);
        assert!(report.text.contains("OS version: unknown\n"));
        assert!(report.text.contains("Model: unknown\n"));
        assert!(report.text.contains("Device: not set up\n"));
        assert!(report.text.contains("- couldn't be read\n"));
        assert!(report.text.ends_with("No log file was found.\n"));
        assert_eq!(report.log_bytes, 0);
        let report = build_report(&f, &LogSource::Unreadable, &[]);
        assert!(report.text.ends_with("The log couldn't be read.\n"));
        f.failed_jobs = FailedJobs::Listed(vec![]);
        let report = build_report(&f, &LogSource::Text(String::new()), &[]);
        assert!(report.text.contains("- none\n"));
        assert!(report.text.ends_with("No log lines.\n"));
    }

    /// Only failed and completed-with-errors jobs are listed.
    #[test]
    fn failed_jobs_are_picked_by_status() {
        // Built from JSON: the app crate has no direct chrono dependency.
        let job = |status: &str| -> BackupJobSummary {
            serde_json::from_value(serde_json::json!({
                "id": Uuid::now_v7(),
                "backup_config_id": Uuid::now_v7(),
                "status": status,
                "total_files": 1,
                "original_bytes": 0,
                "uploaded_bytes": 0,
                "deduplicated_bytes": 0,
                "started_at": "2026-12-23T09:05:00Z",
                "completed_at": null,
            }))
            .expect("job summary")
        };
        let jobs = [
            job("completed"),
            job("failed"),
            job("running"),
            job("completed_with_errors"),
        ];
        let failed = failed_jobs_from(&jobs);
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0].status, "failed");
        assert_eq!(failed[0].started_at, "2026-12-23 09:05:00 UTC");
        assert_eq!(failed[1].status, "completed_with_errors");
    }

    // ── log files ──

    /// The newest rotated file and the active file are read, older first.
    #[test]
    fn log_files_are_picked_newest_rotated_then_active() {
        let names: Vec<String> = [
            "CloudLess_2026-12-01_10-00-00.log",
            "CloudLess.log",
            "CloudLess_2026-12-20_08-00-00.log",
            "other.txt",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            pick_log_files(&names),
            vec!["CloudLess_2026-12-20_08-00-00.log", "CloudLess.log"]
        );
        // A phone build may name the file after the app.
        let names: Vec<String> = ["cloudless.log", "cloudless_2026-12-20_08-00-00.log"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            pick_log_files(&names),
            vec!["cloudless_2026-12-20_08-00-00.log", "cloudless.log"]
        );
        assert!(pick_log_files(&[]).is_empty());
    }

    /// Reading a real folder: missing folder, empty folder, two files.
    #[test]
    fn read_log_source_reads_the_picked_files() {
        let dir = std::env::temp_dir().join(format!("cl-diag-{}", Uuid::now_v7()));
        assert_eq!(read_log_source(&dir), LogSource::NotFound);
        std::fs::create_dir_all(&dir).expect("mkdir");
        assert_eq!(read_log_source(&dir), LogSource::NotFound);
        std::fs::write(
            dir.join("CloudLess_2026-12-20_08-00-00.log"),
            "[a][INFO] old",
        )
        .expect("write");
        std::fs::write(dir.join("CloudLess.log"), "[a][INFO] new\n").expect("write");
        assert_eq!(
            read_log_source(&dir),
            LogSource::Text("[a][INFO] old\n[a][INFO] new\n".into())
        );
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
