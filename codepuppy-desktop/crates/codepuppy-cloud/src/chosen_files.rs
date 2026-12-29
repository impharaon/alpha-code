//! The files a user chooses for the cloud to work on, beside what a form asks for (`codepuppy-upload-manifest.ts`).
//!
//! What is chosen goes as it is, with a list of it that names the account. What is in them is looked at before: whatever
//! may have to be protected is shown to the user, and goes when they agree to that list ([`UploadPreview::asks`]). The
//! platform looks for itself (`packages/gateway/src/lib/upload-consent.ts`) and takes no such file without a permit, so
//! what it looks for is asked about here too.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Value, json};

use crate::envelope::{FILES, boundary, holds_secret, run, token, word};

/// What stands in place of a permit that was not to be had, as the older client called it.
pub const NO_PERMIT: &str = "upload-consent-issuance-failed";
/// How many files go at a time.
pub const MAX_FILES: usize = 256;
/// How much they have together at the most.
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;

/// A file the user chose.
#[derive(Clone, PartialEq, Eq)]
pub struct ChosenFile {
    /// Where it is in its project, with `/` between names.
    pub path: String,
    pub bytes: Vec<u8>,
}

/// Why files cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesRefusal {
    TooMany,
    /// They have more than [`MAX_BYTES`].
    TooMuch,
    /// The task with them has more than the cloud takes at a time.
    TooLarge,
    /// One of them is no file of the project, or cannot be read.
    Unread,
    NotText,
}

/// What may have to be protected in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    /// It lies where such things are kept.
    Protected,
    Contact,
    Identity,
    Credential,
}

/// What the user reads of a file before it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePreview {
    pub path: String,
    pub bytes: u64,
    pub is_flagged: bool,
}

/// What the user reads before files go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UploadPreview {
    pub files: Vec<FilePreview>,
    pub bytes: u64,
    /// What was found, and in how many of them.
    pub findings: BTreeMap<Finding, usize>,
}

impl UploadPreview {
    /// Whether the user has to agree before they go.
    pub fn asks(&self) -> bool {
        !self.findings.is_empty()
    }
}

/// What a task has of `files`, for the account `tenant`, as the cloud takes it: `manifest`, whose exact text a permit is for,
/// and `files`. `created_at` is now, as RFC 3339 has it, and more than `most` bytes are too large for one task.
pub(crate) fn upload(
    mut files: Vec<ChosenFile>,
    tenant: &str,
    created_at: &str,
    most: u64,
) -> Result<(Value, UploadPreview), FilesRefusal> {
    if files.is_empty() {
        return Err(FilesRefusal::Unread);
    }
    if files.len() > MAX_FILES {
        return Err(FilesRefusal::TooMany);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let paths: BTreeSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    if paths.len() != files.len() {
        return Err(FilesRefusal::Unread);
    }
    let size_of = |bytes: &[u8]| u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let bytes = files.iter().fold(0_u64, |all, file| all.saturating_add(size_of(&file.bytes)));
    if bytes > MAX_BYTES {
        return Err(FilesRefusal::TooMuch);
    }
    let read = |file: ChosenFile| String::from_utf8(file.bytes).map(|content| (file.path, content));
    let files = files.into_iter().map(read).collect::<Result<Vec<_>, _>>().map_err(|_| FilesRefusal::NotText)?;
    if bytes > most {
        return Err(FilesRefusal::TooLarge);
    }
    let mut preview = UploadPreview { bytes, ..UploadPreview::default() };
    let (mut listed, mut contents) = (Vec::new(), Vec::new());
    for (path, content) in files {
        let (size, sha256) = (size_of(content.as_bytes()), Sha256Digest::hash_bytes(content.as_bytes()).to_hex());
        let found = findings(&path, &content);
        for finding in &found {
            *preview.findings.entry(*finding).or_default() += 1;
        }
        listed.push(json!({ "path": path, "size_bytes": size, "sha256": sha256 }));
        contents.push(json!({ "path": path, "content": content }));
        preview.files.push(FilePreview { path, bytes: size, is_flagged: !found.is_empty() });
    }
    let seed = format!("{tenant}\n{created_at}\n{}", Value::Array(listed.clone()));
    let manifest = json!({
        "schema_version": 1,
        "manifest_id": format!("cp-{}", Sha256Digest::hash_bytes(seed.as_bytes()).to_hex()),
        "tenant_id": tenant,
        "created_at": created_at,
        "retention_class": "standard",
        "consent_required": preview.asks(),
        "egress": [{ "egress_class": "explicit.file-upload", "enforcement": "required" }],
        "file_count": listed.len(),
        "total_bytes": preview.bytes,
        "files": listed,
    });
    Ok((json!({ "manifest": manifest.to_string(), "files": contents }), preview))
}

/// The list in `task` that nothing goes with unless the user agreed to it, which the permit is asked for with.
pub(crate) fn agreed(task: &[u8]) -> Option<String> {
    let task: Value = serde_json::from_slice(task).ok()?;
    let text = task.get(FILES)?.get("manifest")?.as_str()?;
    let manifest: Value = serde_json::from_str(text).ok()?;
    (manifest.get("consent_required") == Some(&Value::Bool(true))).then(|| text.to_owned())
}

/// What may have to be protected in the file `path`, which has `content`.
fn findings(path: &str, content: &str) -> BTreeSet<Finding> {
    let text = content.as_bytes();
    [
        (Finding::Protected, is_protected(path)),
        (Finding::Contact, has_address(text) || has_phone(text)),
        (Finding::Identity, has_identity(text)),
        (Finding::Credential, holds_secret(content) || names_secret(text) || quotes_secret(text)),
    ]
    .into_iter()
    .filter_map(|(finding, is_found)| is_found.then_some(finding))
    .collect()
}

/// `protectedPath` of the older client, and `containsSensitivePath` of the platform.
fn is_protected(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let names_them = |name: &str| ["credential", "secret"].contains(&name);
    let is_kept_there =
        |name: &str| [".ssh", "secret"].contains(&name) || name.strip_suffix('s').is_some_and(names_them);
    let is_of_settings = |name: &str| name == ".env" || name.starts_with(".env.");
    folders.split('/').any(|name| is_kept_there(name) || name.starts_with(".env."))
        || is_kept_there(name)
        || is_of_settings(name)
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", ".npmrc", ".pypirc"].contains(&name)
        || name.rsplit_once('.').is_some_and(|(_, kind)| ["pem", "key", "p12", "pfx", "kdbx", "ppk"].contains(&kind))
        || name.split('.').next().is_some_and(|name| names_them(name.strip_suffix('s').unwrap_or(name)))
}

/// `\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b`, in either case.
fn has_address(text: &[u8]) -> bool {
    let before = |byte: &u8| byte.is_ascii_alphanumeric() || b"._%+-".contains(byte);
    let after = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
    let signs = text.iter().enumerate().filter(|(_, byte)| **byte == b'@').map(|(at, _)| at);
    signs.into_iter().any(|at| {
        let name = text.iter().take(at).rev().take_while(|byte| before(byte));
        let host = text.get(at + 1..at + 1 + run(text, at + 1, after)).unwrap_or_default();
        let ends = |(dot, byte): (usize, &u8)| {
            let from = at + 2 + dot;
            let letters = run(text, from, |byte| byte.is_ascii_alphabetic());
            dot > 0 && *byte == b'.' && letters >= 2 && boundary(text, from + letters)
        };
        name.into_iter().any(|byte| word(*byte)) && host.iter().enumerate().any(ends)
    })
}

/// Every number that stands by itself: where it begins, and its digits.
fn numbers(text: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        at += run(text, at, |byte| !byte.is_ascii_digit());
        let begins = at;
        at += run(text, at, |byte| byte.is_ascii_digit());
        text.get(begins..at).filter(|digits| !digits.is_empty()).map(|digits| (begins, digits))
    })
}

/// `(?:^|[^\d])(?:1[3-9]\d{9}|\+[1-9]\d{7,14})(?!\d)`.
fn has_phone(text: &[u8]) -> bool {
    numbers(text).any(|(at, digits)| {
        let is_abroad = at.checked_sub(1).is_some_and(|sign| {
            let before = sign.checked_sub(1).and_then(|before| text.get(before));
            text.get(sign) == Some(&b'+') && !before.is_some_and(u8::is_ascii_digit)
        });
        matches!(digits, [b'1', b'3'..=b'9', rest @ ..] if rest.len() == 9)
            || (is_abroad && digits.first() != Some(&b'0') && (8..=15).contains(&digits.len()))
    })
}

/// `(?:^|[^\d])(?:\d{17}[\dXx]|\d{6}(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\d{3})(?![\dXx])`: the number of an
/// identity card, also without the digit it is checked with.
fn has_identity(text: &[u8]) -> bool {
    numbers(text).any(|(at, digits)| {
        let is_x = |at: usize| matches!(text.get(at), Some(b'X' | b'x'));
        let end = at + digits.len();
        let two = |from: usize| digits.get(from..from + 2).unwrap_or_default();
        let is_between = |from: usize, least: &[u8], most: &[u8]| two(from) >= least && two(from) <= most;
        let is_born = || is_between(6, b"19", b"20") && is_between(10, b"01", b"12") && is_between(12, b"01", b"31");
        match digits.len() {
            18 => !is_x(end),
            17 if is_x(end) => !is_x(end + 1) && !text.get(end + 1).is_some_and(u8::is_ascii_digit),
            17 => is_born(),
            _ => false,
        }
    })
}

/// Where each of the names ends that stand in `text`: two words with or without `_` or `-` between them, or one.
fn names<'a>(text: &'a [u8], names: &'a [(&'a str, &'a str)]) -> impl Iterator<Item = (usize, usize)> + 'a {
    let has = move |at: usize, word: &str| {
        text.get(at..at + word.len()).is_some_and(|found| found.eq_ignore_ascii_case(word.as_bytes()))
    };
    (0..text.len()).flat_map(move |at| {
        names.iter().filter_map(move |(first, second)| {
            let after = has(at, first).then_some(at + first.len())?;
            let joined = after + usize::from(!second.is_empty() && matches!(text.get(after), Some(b'_' | b'-')));
            has(joined, second).then_some((at, joined + second.len()))
        })
    })
}

/// `\s*[:=]\s*` at `at`: where it ends.
fn given(text: &[u8], at: usize) -> Option<usize> {
    let space = |at: usize| at + run(text, at, |byte| byte.is_ascii_whitespace());
    let sign = space(at);
    matches!(text.get(sign), Some(b':' | b'=')).then(|| space(sign + 1))
}

/// `\b(?:api[_-]?key|access[_-]?token|client[_-]?secret|password)\s*[:=]\s*["']?[^\s"']{8,}`, in either case.
fn names_secret(text: &[u8]) -> bool {
    let known = [("api", "key"), ("access", "token"), ("client", "secret"), ("password", "")];
    names(text, &known).any(|(at, end)| {
        let value = given(text, end).filter(|_| boundary(text, at));
        value.is_some_and(|value| {
            let value = value + usize::from(matches!(text.get(value), Some(b'"' | b'\'')));
            run(text, value, |byte| !byte.is_ascii_whitespace() && byte != b'"' && byte != b'\'') >= 8
        })
    })
}

/// `quotedCredential` of the platform: a name for a secret, maybe a longer one and quoted, that is given at least 20 letters in
/// quotes.
fn quotes_secret(text: &[u8]) -> bool {
    let known = [
        ("password", ""),
        ("passwd", ""),
        ("secret", ""),
        ("api", "key"),
        ("access", "key"),
        ("private", "key"),
        ("client", "secret"),
        ("token", ""),
    ];
    let quote = |at: usize| matches!(text.get(at), Some(b'"' | b'\'' | b'`'));
    names(text, &known).any(|(_, end)| {
        let more = run(text, end, token);
        let after = end + more;
        let value = given(text, after + usize::from(quote(after))).filter(|value| more <= 64 && quote(*value));
        value.is_some_and(|value| {
            let letters = run(text, value + 1, |byte| token(byte) || b"+/=".contains(&byte));
            letters >= 20 && quote(value + 1 + letters)
        })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn found(path: &str, content: &str) -> Vec<Finding> {
        findings(path, content).into_iter().collect()
    }

    /// Whether each of these is found, and what stands beside it is not. The first of a pair is what the expressions of the
    /// older client and of the platform take, the second the nearest they do not.
    #[test]
    fn what_may_have_to_be_protected_is_found_as_the_older_client_and_the_platform_find_it() {
        for (path, is_protected) in [
            ("src/main.rs", false),
            (".env", true),
            ("app/.env.local", true),
            ("app/.environment", false),
            ("config/.ssh/known_hosts", true),
            ("keys/id_ed25519", true),
            ("keys/id_ed25519.pub", false),
            ("certs/Server.PEM", true),
            ("certs/server.pem.md", false),
            ("config/credentials.json", true),
            ("config/secrets", true),
            ("secret/notes.md", true),
            ("src/secretary.rs", false),
            (".npmrc", true),
        ] {
            let expected: &[Finding] = if is_protected { &[Finding::Protected] } else { &[] };
            assert_eq!(found(path, "fn main() {}"), expected, "{path}");
        }
        let key = "k".repeat(20);
        for (finding, text, beside) in [
            (Finding::Contact, String::from("mail a.b+c@example.com now"), String::from("mail @example.com or a@b")),
            (Finding::Contact, String::from("电话13812345678。"), String::from("138123456789 12812345678")),
            (Finding::Contact, String::from("(+8613812345678)"), String::from("1+86138123456 +0123456789")),
            (Finding::Identity, String::from("110101199001011234"), String::from("1101011990010112345")),
            (Finding::Identity, String::from("11010119900101123X"), String::from("11010119900101123XX")),
            (Finding::Identity, String::from("11010119900101123"), String::from("11010119901301123")),
            (Finding::Credential, String::from("password = hunter22"), String::from("password = hunter2")),
            (Finding::Credential, String::from("API-KEY: 'abcdefgh'"), String::from("my_api_key: 'abcdefgh'")),
            (
                Finding::Credential,
                format!("{{\"db_password_main\": \"{key}\"}}"),
                format!("{{\"token\": \"{}\"}}", &key[1..]),
            ),
            (Finding::Credential, format!("sk-{key}"), format!("sk-{}", &key[1..])),
            (
                Finding::Credential,
                String::from("-----BEGIN RSA PRIVATE KEY-----"),
                String::from("-----BEGIN PUBLIC KEY-----"),
            ),
        ] {
            assert_eq!(found("a.txt", &text), [finding], "{text}");
            assert_eq!(found("a.txt", &beside), [], "{beside}");
        }
    }

    fn file(path: &str, bytes: &[u8]) -> ChosenFile {
        ChosenFile { path: path.to_owned(), bytes: bytes.to_vec() }
    }

    #[test]
    fn files_go_with_a_list_of_them_that_says_whether_the_user_has_to_agree() {
        let at = "2026-12-28T10:00:00.000Z";
        let (sent, preview) =
            upload(vec![file("b.md", b"two"), file("a/c.rs", "一".as_bytes())], "usr_1", at, 1_000).unwrap();
        assert!(!preview.asks() && agreed(json!({ FILES: sent }).to_string().as_bytes()).is_none());
        assert_eq!(sent["files"], json!([{ "path": "a/c.rs", "content": "一" }, { "path": "b.md", "content": "two" }]));
        let list: Value = serde_json::from_str(sent["manifest"].as_str().unwrap()).unwrap();
        assert_eq!((&list["tenant_id"], &list["created_at"]), (&json!("usr_1"), &json!(at)));
        assert_eq!((&list["file_count"], &list["total_bytes"]), (&json!(2), &json!(6)));
        let sha256 = Sha256Digest::hash_bytes(b"two").to_hex();
        assert_eq!(list["files"][1], json!({ "path": "b.md", "size_bytes": 3, "sha256": sha256 }));

        let (sent, preview) =
            upload(vec![file("b.md", b"me@example.com"), file(".env", b"X=1")], "usr_1", at, 1_000).unwrap();
        assert_eq!(preview.findings.into_iter().collect::<Vec<_>>(), [(Finding::Protected, 1), (Finding::Contact, 1)]);
        assert!(preview.files.iter().all(|file| file.is_flagged));
        let list = sent["manifest"].as_str().map(str::to_owned);
        assert_eq!(agreed(json!({ FILES: sent }).to_string().as_bytes()), list);
    }

    #[test]
    fn what_cannot_be_sent_is_named() {
        let refused = |files: Vec<ChosenFile>| upload(files, "usr_1", "2026-12-28T10:00:00.000Z", 1_000).unwrap_err();
        let many = (0..=MAX_FILES).map(|at| file(&format!("{at}.md"), b"")).collect();
        assert_eq!(refused(many), FilesRefusal::TooMany);
        assert_eq!(refused(Vec::new()), FilesRefusal::Unread);
        assert_eq!(refused(vec![file("a.md", b"1"), file("a.md", b"2")]), FilesRefusal::Unread);
        assert_eq!(refused(vec![file("a.png", &[0x89, b'P', 0xff])]), FilesRefusal::NotText);
        assert_eq!(refused(vec![file("a.md", &[b'x'; 1_001])]), FilesRefusal::TooLarge);
        let half = vec![b'x'; usize::try_from(MAX_BYTES / 2).unwrap() + 1];
        assert_eq!(refused(vec![file("a.md", &half), file("b.md", &half)]), FilesRefusal::TooMuch);
    }
}
