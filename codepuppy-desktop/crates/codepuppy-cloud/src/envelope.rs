//! The last check of an explicit cloud dispatch before it leaves this machine (ADR-021#data),
//! mirroring `packages/ui-mac/src/main/cloud-envelope-guard.ts`.
//!
//! A task over 1 MB, or one whose input or objective holds what looks like a secret, is refused
//! with the field that caused it. Nothing is cut or rewritten to make it pass. A declared
//! `denied_paths` travels as it is, so the cloud, which knows whether it can enforce it, refuses
//! the task itself instead of the desktop dropping a protection the user counts on.
//!
//! The secret patterns are narrow on purpose: a known prefix or structure, so ordinary code in a
//! diff passes. They are one more layer, not the only one.

use serde_json::{Map, Value, json};

use crate::DomainError;
use crate::tools::IdempotencyKey;

/// Largest serialised task (ADR-021#data).
pub const DISPATCH_MAX_BYTES: u64 = 1024 * 1024;

/// Members the desktop owns: a task that brings its own could name an upload nobody agreed to.
const UPLOAD_CONTROLS: [&str; 5] = ["upload", "manifest", "upload_consent", "consent_token", "consentToken"];

/// What looks like a secret, and where.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SecretHit {
    /// Path of the field, such as `input.files[0].text`.
    pub field: String,
    /// Name of the pattern. The text itself is never kept.
    pub pattern: &'static str,
}

/// Why a task may not leave this machine.
#[derive(Clone, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum EnvelopeRefusal {
    #[error("the task names an upload; uploads need the user's consent in the app")]
    UploadGateRequired,
    #[error("the task brings its own idempotency key; the app owns it")]
    IdempotencyKeyOwned,
    #[error("a bounded agent must declare the tools it may use")]
    ToolsNotDeclared,
    #[error("the task is {actual} bytes, over the limit of {limit}; send the changes, not the repository")]
    TooLarge { limit: u64, actual: u64 },
    #[error("the task holds what looks like a secret in {} ({}); remove it and try again", first.field, first.pattern)]
    Secrets { first: SecretHit, more: usize },
}

impl EnvelopeRefusal {
    /// The refusal code the older client reports.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UploadGateRequired => "upload-main-gate-required",
            Self::IdempotencyKeyOwned => "idempotency-key-is-main-owned",
            Self::ToolsNotDeclared => "tools-not-declared",
            Self::TooLarge { .. } => "envelope-too-large",
            Self::Secrets { .. } => "secrets-detected",
        }
    }
}

/// The member of a task that has the files the user chose for it ([`crate::chosen_files`]).
pub(crate) const FILES: &str = "upload";

/// Whether the application put files the user chose into the task in `body`. Nobody else's task gets past [`seal`] with any.
pub(crate) fn has_files(body: &[u8]) -> bool {
    serde_json::from_slice::<Map<String, Value>>(body).is_ok_and(|task| task.contains_key(FILES))
}

/// Checks the task in `body` and completes it into the document the jobs API takes, under `key`. What the user chose and
/// agreed to is not looked at again: `with_files` is for a task of the application that has it.
pub(crate) fn seal(body: &[u8], key: &IdempotencyKey, with_files: bool) -> Result<Vec<u8>, DomainError> {
    let mut task: Map<String, Value> = serde_json::from_slice(body).map_err(|_| DomainError::InvalidCall)?;
    let files = with_files.then(|| task.remove(FILES)).flatten();
    if task.iter().any(|(name, value)| names_upload(name, value)) {
        return Err(EnvelopeRefusal::UploadGateRequired.into());
    }
    if task.contains_key("idempotency_key") {
        return Err(EnvelopeRefusal::IdempotencyKeyOwned.into());
    }
    if task.get("autonomy").and_then(Value::as_str) == Some("bounded-agent") && !declares_tools(&task) {
        return Err(EnvelopeRefusal::ToolsNotDeclared.into());
    }
    let mut hits = Vec::new();
    for field in ["input", "objective"] {
        if let Some(value) = task.get(field) {
            scan(value, field.to_owned(), &mut hits);
        }
    }
    let mut hits = hits.into_iter();
    if let Some(first) = hits.next() {
        return Err(EnvelopeRefusal::Secrets { first, more: hits.count() }.into());
    }
    let mut sealed = Map::new();
    sealed.insert(String::from("schema_version"), json!(1));
    sealed.insert(String::from("artifact_policy"), json!({ "delivery": "descriptor_only" }));
    sealed.insert(String::from("idempotency_key"), json!(key.as_str()));
    sealed.extend(task);
    sealed.extend(files.map(|files| (String::from(FILES), files)));
    let sealed = serde_json::to_vec(&sealed).map_err(|_| DomainError::InvalidCall)?;
    let actual = u64::try_from(sealed.len()).unwrap_or(u64::MAX);
    if actual > DISPATCH_MAX_BYTES {
        return Err(EnvelopeRefusal::TooLarge { limit: DISPATCH_MAX_BYTES, actual }.into());
    }
    Ok(sealed)
}

fn names_upload(name: &str, value: &Value) -> bool {
    UPLOAD_CONTROLS.contains(&name)
        || match value {
            Value::Object(members) => members.iter().any(|(name, value)| names_upload(name, value)),
            Value::Array(items) => items.iter().any(|item| names_upload("", item)),
            _ => false,
        }
}

fn declares_tools(task: &Map<String, Value>) -> bool {
    let tools = task.get("constraints").and_then(|constraints| constraints.get("allowed_tools"));
    tools.and_then(Value::as_array).is_some_and(|tools| !tools.is_empty())
}

fn scan(value: &Value, field: String, hits: &mut Vec<SecretHit>) {
    match value {
        Value::String(text) => {
            let found = PATTERNS.iter().filter(|(_, matches)| matches(text.as_bytes()));
            hits.extend(found.map(|(pattern, _)| SecretHit { field: field.clone(), pattern }));
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                scan(item, format!("{field}[{index}]"), hits);
            }
        }
        Value::Object(members) => {
            for (name, member) in members {
                scan(member, format!("{field}.{name}"), hits);
            }
        }
        _ => {}
    }
}

/// Whether `text` has what looks like a secret.
pub(crate) fn holds_secret(text: &str) -> bool {
    PATTERNS.iter().any(|(_, matches)| matches(text.as_bytes()))
}

type Matcher = fn(&[u8]) -> bool;

/// `SECRET_PATTERNS` of the older client, in its order. Each comment is the expression it follows.
const PATTERNS: [(&str, Matcher); 7] = [
    // -----BEGIN [A-Z ]*PRIVATE KEY-----
    ("private-key-block", private_key_block),
    // \bsk-[A-Za-z0-9_-]{20,}
    ("openai-anthropic-key", |text| starts(text, b"sk-").any(|at| run(text, at, token) >= 20)),
    // \b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b | \bgithub_pat_[A-Za-z0-9_]{22,}\b
    ("github-token", |text| {
        let classic = [b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_"];
        classic
            .iter()
            .any(|prefix| starts(text, *prefix).any(|at| ends(text, at, 36, |byte| byte.is_ascii_alphanumeric())))
            || starts(text, b"github_pat_").any(|at| ends(text, at, 22, word))
    }),
    // \bAKIA[0-9A-Z]{16}\b
    ("aws-access-key", |text| {
        let upper = |byte: u8| byte.is_ascii_digit() || byte.is_ascii_uppercase();
        starts(text, b"AKIA").any(|at| run(text, at, upper) >= 16 && boundary(text, at + 16))
    }),
    // \bAIza[0-9A-Za-z_-]{35}\b
    ("google-api-key", |text| starts(text, b"AIza").any(|at| run(text, at, token) >= 35 && boundary(text, at + 35))),
    // \bxox[baprs]-[A-Za-z0-9-]{10,}\b
    ("slack-token", |text| {
        let part = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        [b"xoxb-", b"xoxa-", b"xoxp-", b"xoxr-", b"xoxs-"]
            .iter()
            .any(|prefix| starts(text, *prefix).any(|at| ends(text, at, 10, part)))
    }),
    // \beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b
    ("jwt", |text| {
        starts(text, b"eyJ").any(|at| {
            let segment = |at: usize| {
                let length = run(text, at, token);
                (length >= 10 && text.get(at + length) == Some(&b'.')).then_some(at + length + 1)
            };
            segment(at).and_then(segment).is_some_and(|at| ends(text, at, 10, token))
        })
    }),
];

/// `\w`.
pub(crate) const fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// `[A-Za-z0-9_-]`.
pub(crate) const fn token(byte: u8) -> bool {
    word(byte) || byte == b'-'
}

/// `\b` in front of the byte at `at`.
pub(crate) fn boundary(text: &[u8], at: usize) -> bool {
    let is_word = |index: Option<usize>| index.and_then(|index| text.get(index)).is_some_and(|byte| word(*byte));
    is_word(at.checked_sub(1)) != is_word(Some(at))
}

/// Where the text after each `\b<prefix>` begins.
fn starts<'a>(text: &'a [u8], prefix: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    text.windows(prefix.len())
        .enumerate()
        .filter(move |(at, window)| *window == prefix && boundary(text, *at))
        .map(move |(at, _)| at + prefix.len())
}

/// How many bytes from `at` on are `allowed`.
pub(crate) fn run(text: &[u8], at: usize, allowed: impl Fn(u8) -> bool) -> usize {
    text.get(at..).unwrap_or_default().iter().take_while(|byte| allowed(**byte)).count()
}

/// `<allowed>{least,}\b` at `at`.
fn ends(text: &[u8], at: usize, least: usize, allowed: impl Fn(u8) -> bool) -> bool {
    (least..=run(text, at, allowed)).any(|length| boundary(text, at + length))
}

fn private_key_block(text: &[u8]) -> bool {
    let (open, close) = (b"-----BEGIN ".as_slice(), b"PRIVATE KEY-----".as_slice());
    let opened = text.windows(open.len()).enumerate().filter(|(_, window)| *window == open);
    opened.map(|(at, _)| at + open.len()).any(|at| {
        let label = run(text, at, |byte| byte.is_ascii_uppercase() || byte == b' ');
        // The label runs up to the closing dashes, so the closing words are its end.
        let end = at + label + 5;
        end.checked_sub(close.len()).filter(|from| *from >= at).and_then(|from| text.get(from..end)) == Some(close)
    })
}
