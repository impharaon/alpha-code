//! Takes credentials and what identifies the user out of text that is kept, shown or given away.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use codepuppy_extensions::conversion::local::{is_credential, is_issued};

/// Members whose value is a secret wherever they appear (`key=value`, `key: value`, JSON).
const SECRET_KEYS: [&str; 13] = [
    "authorization",
    "proxy-authorization",
    "api_key",
    "apikey",
    "api-key",
    "x-api-key",
    "access_token",
    "refresh_token",
    "id_token",
    "client_secret",
    "password",
    "passwd",
    "secret",
];

/// Replacement for a redacted value.
pub const REDACTED: &str = "[REDACTED]";

/// Shortest tail after `sk-` treated as a key.
const MIN_SK_TAIL: usize = 6;

const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// How far a value without quotes goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Extent {
    Word,
    /// To the next separator: a scheme and what follows it.
    Phrase,
    /// To the next ` key=`, line marker, closing delimiter, or end of line.
    PrivateField,
    /// To the end: cookies are separated by what separates other values.
    Line,
}

impl Extent {
    fn of(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        if name.ends_with("authorization") {
            Self::Phrase
        } else if name.ends_with("cookie") {
            Self::Line
        } else if is_private_field(&name) {
            Self::PrivateField
        } else {
            Self::Word
        }
    }
}

/// The quote at `at`, and how many bytes it takes: one inside a text that is quoted itself has a stroke before it.
fn quote_at(bytes: &[u8], at: usize) -> Option<(u8, usize)> {
    match (bytes.get(at), bytes.get(at + 1)) {
        (Some(&quote @ (b'"' | b'\'')), _) => Some((quote, 1)),
        (Some(b'\\'), Some(&quote @ (b'"' | b'\''))) => Some((quote, 2)),
        _ => None,
    }
}

fn in_url_token(input: &str, start: usize) -> bool {
    let prefix = &input[..start];
    let token_start =
        prefix.rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>')).map_or(0, |idx| idx + 1);
    let token = &prefix[token_start..];
    first_of(token, &BEFORE_HOST).is_some()
}

/// Scans an unquoted path or private-field value to its end: stops at `\r`/`\n`, the next ` key=`,
/// an inline `:line` marker, hard quote/angle delimiters, URL `&`/`#` separators when inside a URL token,
/// or an unmatched closing `)`/`]`/`}` from outside the token. Valid filename characters (`&`, `#`, `,`,
/// `;`, `?`, spaces, CJK, matched `(1)`/`[...]`) stay inside the token.
fn unquoted_token_end(input: &str, start: usize) -> usize {
    let bytes = input.as_bytes();
    let in_url = in_url_token(input, start);
    let (mut parens, mut brackets, mut braces) = (0usize, 0usize, 0usize);
    let mut cursor = start;
    while cursor < input.len() {
        if next_key_value_at(bytes, cursor) {
            break;
        }
        if bytes[cursor] == b':' && line_marker_ahead(bytes, cursor) {
            break;
        }
        let Some(ch) = input[cursor..].chars().next() else { break };
        match ch {
            '\r' | '\n' | '"' | '\'' | '`' | '<' | '>' => break,
            '&' | '#' if in_url => break,
            '(' => parens += 1,
            '[' => brackets += 1,
            '{' => braces += 1,
            ')' => {
                if parens == 0 {
                    break;
                }
                parens -= 1;
            }
            ']' => {
                if brackets == 0 {
                    break;
                }
                brackets -= 1;
            }
            '}' => {
                if braces == 0 {
                    break;
                }
                braces -= 1;
            }
            _ => {}
        }
        cursor += ch.len_utf8();
    }
    cursor
}

/// Index after a value starting at `start`: a quoted value runs to its closing quote, an
/// unquoted one as far as `extent` says.
fn value_end(input: &str, start: usize, extent: Extent) -> usize {
    let bytes = input.as_bytes();
    let Some(&first) = bytes.get(start) else { return start };
    if let Some((quote, 2)) = quote_at(bytes, start) {
        let rest = bytes.get(start + 2..).unwrap_or_default();
        let closes = rest.windows(2).position(|pair| pair == [b'\\', quote]);
        return closes.map_or(bytes.len(), |at| start + 2 + at + 2);
    }
    if first == b'"' || first == b'\'' {
        let mut index = start + 1;
        while let Some(&byte) = bytes.get(index) {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == first {
                return index + 1;
            }
            index += 1;
        }
        return bytes.len();
    }
    if extent == Extent::PrivateField {
        return trim_path_tail(input, start, unquoted_token_end(input, start));
    }
    let stop = |byte: u8| matches!(byte, b'&' | b',' | b';' | b'}' | b')' | b']' | b'"' | b'\'' | b'\n' | b'\r');
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        let ends = match extent {
            Extent::Word => stop(byte) || byte.is_ascii_whitespace(),
            Extent::Phrase => stop(byte),
            Extent::PrivateField => unreachable!(),
            Extent::Line => matches!(byte, b'"' | b'\'' | b'\n' | b'\r'),
        };
        if ends {
            break;
        }
        index += 1;
    }
    index
}

/// `key<sep>value` redaction of every key `is_secret` names; returns the redacted text.
fn scrub_key_values(input: &str, is_secret: impl Fn(&str) -> bool) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let starts_word = is_word_byte(bytes[index]) && (index == 0 || !is_word_byte(bytes[index - 1]));
        if !starts_word {
            index += 1;
            continue;
        }
        let mut end = index;
        while end < bytes.len() && is_word_byte(bytes[end]) {
            end += 1;
        }
        let word = &input[index..end];
        if !is_secret(word) {
            index = end;
            continue;
        }
        let mut cursor = end;
        if let Some((_, length)) = quote_at(bytes, cursor) {
            cursor += length;
        }
        while matches!(bytes.get(cursor), Some(byte) if *byte == b' ' || *byte == b'\t') {
            cursor += 1;
        }
        if !matches!(bytes.get(cursor), Some(b'=' | b':')) {
            index = end;
            continue;
        }
        cursor += 1;
        while matches!(bytes.get(cursor), Some(byte) if *byte == b' ' || *byte == b'\t') {
            cursor += 1;
        }
        let extent = Extent::of(word);
        if extent != Extent::PrivateField && input[cursor..].starts_with(REDACTED) {
            index = cursor + REDACTED.len();
            continue;
        }
        let stop = value_end(input, cursor, extent);
        if stop == cursor {
            index = end;
            continue;
        }
        let quote = quote_at(bytes, cursor).map_or("", |(_, length)| &input[cursor..cursor + length]);
        if input.get(cursor + quote.len()..stop.saturating_sub(quote.len())) == Some(REDACTED) {
            index = stop;
            continue;
        }
        out.push_str(&input[copied..cursor]);
        for part in [quote, REDACTED, quote] {
            out.push_str(part);
        }
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// `Bearer <token>` anywhere: the token is redacted, the scheme kept.
fn scrub_bearer(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index + 6 <= bytes.len() {
        let boundary = index == 0 || !is_word_byte(bytes[index - 1]);
        let is_bearer = boundary && bytes[index..index + 6].eq_ignore_ascii_case(b"bearer");
        if !is_bearer {
            index += 1;
            continue;
        }
        let mut cursor = index + 6;
        let gap_start = cursor;
        while matches!(bytes.get(cursor), Some(byte) if *byte == b' ' || *byte == b'\t') {
            cursor += 1;
        }
        if cursor == gap_start {
            index += 6;
            continue;
        }
        if input[cursor..].starts_with(REDACTED) {
            index = cursor + REDACTED.len();
            continue;
        }
        let mut stop = cursor;
        while let Some(&byte) = bytes.get(stop) {
            if byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b',' | b';' | b'}' | b')' | b']') {
                break;
            }
            stop += 1;
        }
        if stop == cursor {
            index = cursor;
            continue;
        }
        out.push_str(&input[copied..cursor]);
        out.push_str(REDACTED);
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// `sk-…` provider keys anywhere.
fn scrub_sk_keys(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let boundary = index == 0 || !is_word_byte(bytes[index - 1]);
        if !(boundary && &bytes[index..index + 3] == b"sk-") {
            index += 1;
            continue;
        }
        let mut stop = index + 3;
        while stop < bytes.len() && is_word_byte(bytes[stop]) {
            stop += 1;
        }
        if stop - (index + 3) < MIN_SK_TAIL {
            index = stop;
            continue;
        }
        out.push_str(&input[copied..index]);
        out.push_str("sk-");
        out.push_str(REDACTED);
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// Redacts credentials from one engine diagnostic line before it is kept or shown (`#881`):
/// `Authorization` headers, `Bearer` tokens, `sk-…` keys and the values of secret-named members
/// in `key=value`, `key: value` and JSON form. Idempotent; never truncates the rest of the line.
pub fn scrub_diagnostic_line(input: &str) -> String {
    let is_secret = |name: &str| SECRET_KEYS.iter().any(|key| key.eq_ignore_ascii_case(name));
    scrub_sk_keys(&scrub_bearer(&scrub_key_values(input, is_secret)))
}

/// Private paths and account identifiers the application already knows, redacted literally and whole
/// (longest first, across every path/URL/escape spelling) before shape-based path redaction runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownPrivate {
    pub home: Option<PathBuf>,
    pub account_names: Vec<String>,
    pub folders: Vec<PathBuf>,
}

impl KnownPrivate {
    /// What the operating system tells this process about the current user.
    pub fn from_os() -> Self {
        let home = crate::user_home().ok();
        let mut account_names = Vec::new();
        for key in ["USER", "USERNAME"] {
            if let Ok(name) = std::env::var(key)
                && !name.trim().is_empty()
            {
                account_names.push(name);
            }
        }
        Self { home, account_names, folders: Vec::new() }
    }

    /// Merges `other` into `self`.
    pub fn merge(&mut self, other: Self) {
        if self.home.is_none() {
            self.home = other.home;
        }
        self.account_names.extend(other.account_names);
        self.folders.extend(other.folders);
    }

    fn compile(&self) -> Vec<KnownNeedle> {
        let mut seen: HashSet<(String, KnownKind)> = HashSet::new();
        let mut needles = Vec::new();
        let mut push = |text: String, kind: KnownKind| {
            let trimmed = match kind {
                KnownKind::Path => text.trim_end_matches(['/', '\\']).to_owned(),
                KnownKind::Name => text.trim().to_owned(),
            };
            if trimmed.is_empty() || (kind == KnownKind::Path && trimmed.len() < 2) {
                return;
            }
            let key = (trimmed.to_ascii_lowercase(), kind);
            if seen.insert(key) {
                needles.push(KnownNeedle { needle: trimmed, kind });
            }
        };

        let home_fwd = self
            .home
            .as_deref()
            .and_then(Path::to_str)
            .map(|home| home.replace('\\', "/").trim_end_matches('/').to_owned())
            .filter(|home| home.len() >= 2);

        let mut all_paths: Vec<&Path> = Vec::new();
        if let Some(home) = &self.home {
            all_paths.push(home.as_path());
        }
        for folder in &self.folders {
            all_paths.push(folder.as_path());
        }
        for path in all_paths {
            let Some(raw) = path.to_str() else { continue };
            let trimmed = raw.trim_end_matches(['/', '\\']);
            if trimmed.len() < 2 || !trimmed.contains(['/', '\\']) {
                continue;
            }
            let fwd = trimmed.replace('\\', "/");
            let back = trimmed.replace('/', "\\");
            let mut add_path_spellings = |base_fwd: &str, base_back: &str| {
                push(base_fwd.to_owned(), KnownKind::Path);
                push(base_back.to_owned(), KnownKind::Path);
                push(base_back.replace('\\', r"\\"), KnownKind::Path);
                push(base_back.replace('\\', r"\\\\"), KnownKind::Path);
                push(base_fwd.replace('/', r"\/"), KnownKind::Path);
                if base_fwd.contains(' ') {
                    push(base_fwd.replace(' ', "%20"), KnownKind::Path);
                    push(base_back.replace(' ', "%20"), KnownKind::Path);
                    push(base_back.replace('\\', r"\\").replace(' ', "%20"), KnownKind::Path);
                }
                push(percent_encode_all(base_fwd), KnownKind::Path);
                push(percent_encode_all(base_back), KnownKind::Path);
                let url_body = base_fwd.trim_start_matches('/');
                let url_body_enc = percent_encode_url_path(url_body);
                let base_fwd_enc = percent_encode_url_path(base_fwd);
                for (prefix, prefix_body, prefix_enc) in
                    [("file:///", url_body, url_body_enc.as_str()), ("file://", base_fwd, base_fwd_enc.as_str())]
                {
                    push(format!("{prefix}{prefix_body}"), KnownKind::Path);
                    push(format!("{prefix}{prefix_enc}"), KnownKind::Path);
                }
                push(format!("file%3A%2F%2F%2F{}", percent_encode_all(url_body)), KnownKind::Path);
                push(format!("file%3A%2F%2F{}", percent_encode_all(base_fwd)), KnownKind::Path);
            };
            add_path_spellings(&fwd, &back);
            if let Some(home) = &home_fwd
                && fwd.len() > home.len() + 1
                && fwd.as_bytes()[..home.len()].eq_ignore_ascii_case(home.as_bytes())
                && fwd.as_bytes()[home.len()] == b'/'
            {
                let rel = &fwd[home.len() + 1..];
                let rel_back = rel.replace('/', "\\");
                push(format!("~/{rel}"), KnownKind::Path);
                push(format!("~\\{rel_back}"), KnownKind::Path);
                push(format!("~\\\\{}", rel.replace('/', r"\\")), KnownKind::Path);
                push(format!("~\\/{}", rel.replace('/', r"\/")), KnownKind::Path);
                if rel.contains(' ') {
                    push(format!("~/{}", rel.replace(' ', "%20")), KnownKind::Path);
                }
                push(format!("~%2F{}", percent_encode_all(rel)), KnownKind::Path);
            }
        }

        let mut names: Vec<String> = self.account_names.clone();
        if let Some(home_name) = self.home.as_deref().and_then(Path::file_name).and_then(|name| name.to_str()) {
            names.push(home_name.to_owned());
        }
        for name in names {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                continue;
            }
            push(trimmed.to_owned(), KnownKind::Name);
            let encoded = percent_encode_all(trimmed);
            if encoded != trimmed {
                push(encoded, KnownKind::Name);
            }
            if trimmed.contains(' ') {
                push(trimmed.replace(' ', "%20"), KnownKind::Name);
            }
        }

        needles.sort_by(|a, b| {
            a.kind.cmp(&b.kind).then_with(|| b.needle.len().cmp(&a.needle.len())).then_with(|| a.needle.cmp(&b.needle))
        });
        needles
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum KnownKind {
    Path,
    Name,
}

#[derive(Clone, Debug)]
struct KnownNeedle {
    needle: String,
    kind: KnownKind,
}

fn percent_encode_url_path(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/' | b':') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_encode_all(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn is_name_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn continues_as_subpath(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes.first() == Some(&b'/')
        || (bytes.first() == Some(&b'\\') && !matches!(bytes.get(1), Some(b'"' | b'\'')))
        || bytes.get(..3).is_some_and(|p| p.eq_ignore_ascii_case(b"%2F") || p.eq_ignore_ascii_case(b"%5C"))
}

fn scrub_known(input: &str, needles: &[KnownNeedle]) -> String {
    let mut current = input.to_owned();
    for KnownNeedle { needle, kind } in needles {
        let len = needle.len();
        if len == 0 || current.len() < len {
            continue;
        }
        let needle_bytes = needle.as_bytes();
        let bytes = current.as_bytes();
        let mut out: Option<String> = None;
        let mut copied = 0;
        let mut i = 0;
        while i + len <= bytes.len() {
            if bytes[i..].starts_with(REDACTED.as_bytes()) {
                i += REDACTED.len();
                continue;
            }
            if bytes[i..i + len].eq_ignore_ascii_case(needle_bytes) {
                let boundary_ok = match kind {
                    KnownKind::Path => true,
                    KnownKind::Name => {
                        let before_ok = current[..i].chars().next_back().is_none_or(|c| !is_name_word_char(c))
                            && (needle_bytes[0] == b'%' || i == 0 || bytes[i - 1] != b'%');
                        let after_ok = current[i + len..].chars().next().is_none_or(|c| !is_name_word_char(c));
                        before_ok && after_ok
                    }
                };
                if boundary_ok {
                    let match_end = if *kind == KnownKind::Path && continues_as_subpath(&current[i + len..]) {
                        let quoted = enclosing_quote(&current, i);
                        trim_path_tail(&current, i, path_span_end(&current, i + len, quoted)).max(i + len)
                    } else {
                        i + len
                    };
                    let buf = out.get_or_insert_with(|| String::with_capacity(current.len()));
                    buf.push_str(&current[copied..i]);
                    buf.push_str(REDACTED);
                    i = match_end;
                    copied = i;
                    continue;
                }
            }
            i += current[i..].chars().next().map_or(1, char::len_utf8);
        }
        if let Some(mut buf) = out {
            buf.push_str(&current[copied..]);
            current = buf;
        }
    }
    current
}

/// Text that leaves this computer, a line at a time.
#[derive(Debug, Default)]
pub struct SharedText {
    in_private_key: bool,
    known: Vec<KnownNeedle>,
}

impl SharedText {
    /// Like [`Default::default`], with known home folder, account names and project folders redacted literally
    /// and whole before shape-based path scanning runs.
    pub fn with_known(known: &KnownPrivate) -> Self {
        Self { in_private_key: false, known: known.compile() }
    }

    /// `line` without what nobody else may read: what [`scrub_diagnostic_line`] takes out, whatever else
    /// goes by the name of a credential or looks like the key of a service, what an address holds to sign in
    /// with, private keys, phone numbers, email/account identifiers, and file system paths.
    pub fn scrub(&mut self, line: &str) -> String {
        let line = self.without_private_keys(line);
        let line = if self.known.is_empty() { line } else { scrub_known(&line, &self.known) };
        // `key` alone names a part of the window or of a record as often.
        let is_secret =
            |name: &str| (!name.eq_ignore_ascii_case("key") && is_credential(name)) || is_private_field(name);
        let line = scrub_key_values(&scrub_addresses(&scrub_file_urls(&line)), is_secret);
        let line = scrub_paths(&scrub_emails(&line));
        scrub_phone_numbers(&scrub_issued(&scrub_diagnostic_line(&line)))
    }

    fn without_private_keys(&mut self, line: &str) -> String {
        const BEGINS: &str = "-----BEGIN ";
        const ENDS: &str = "-----END ";
        const KEY: &str = "PRIVATE KEY-----";
        let mut out = String::new();
        let mut rest = line;
        loop {
            let (marker, was_in_key) = (if self.in_private_key { ENDS } else { BEGINS }, self.in_private_key);
            let marked = rest.match_indices(marker).find_map(|(at, _)| {
                let name = rest.get(at + marker.len()..)?;
                let end = name.find("-----")? + 5;
                name.get(..end)?.ends_with(KEY).then_some((at, at + marker.len() + end))
            });
            if !was_in_key {
                out.push_str(marked.map_or(rest, |(at, _)| &rest[..at]));
            }
            let Some((_, after)) = marked else { return out };
            if !was_in_key {
                out.push_str(REDACTED);
            }
            self.in_private_key = !was_in_key;
            rest = &rest[after..];
        }
    }
}

/// What the host of an address follows: as it is, and as the value in the query of another address.
const BEFORE_HOST: [&str; 2] = ["://", "%3A%2F%2F"];

/// Where the first of `marks` is in `text`, and how long it is.
fn first_of(text: &str, marks: &[&str]) -> Option<(usize, usize)> {
    text.char_indices().find_map(|(at, _)| {
        let is_there = |mark: &&&str| {
            let there = text.as_bytes().get(at..at + mark.len());
            there.is_some_and(|there| there.eq_ignore_ascii_case(mark.as_bytes()))
        };
        marks.iter().find(is_there).map(|mark| (at, mark.len()))
    })
}

/// How far the text goes an address may be in.
fn address_end(text: &str) -> usize {
    let ends = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '\\');
    text.find(ends).unwrap_or(text.len())
}

/// The user and password before the host of an address, and what its query says to sign in with. An address
/// may follow another one or lie inside it.
fn scrub_addresses(input: &str) -> String {
    scrub_queries(&scrub_users(input))
}

fn scrub_users(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((at, length)) = first_of(rest, &BEFORE_HOST) {
        let (before, address) = rest.split_at(at + length);
        out.push_str(before);
        let address_end = address_end(address);
        let (ends, signs): (&[&str], &[&str]) = if before.ends_with("://") {
            (&["/", "?", "#"], &["@"])
        } else {
            (&["/", "?", "#", "&", "%2F", "%3F", "%23", "%26"], &["@", "%40"])
        };
        let host_end = first_of(&address[..address_end], ends).map_or(address_end, |(at, _)| at);
        let mut host = 0;
        while let Some((at, length)) = first_of(&address[host..host_end], signs) {
            host += at + length;
        }
        rest = address;
        if host > 0 {
            out.push_str(REDACTED);
            // The sign stays.
            let sign = if address[..host].ends_with('@') { 1 } else { 3 };
            rest = &address[host - sign..];
        }
    }
    out.push_str(rest);
    out
}

fn scrub_queries(input: &str) -> String {
    const SEPARATORS: [&str; 6] = ["?", "#", "&", "%3F", "%23", "%26"];
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((at, length)) = first_of(rest, &BEFORE_HOST) {
        let (before, address) = rest.split_at(at + length);
        out.push_str(before);
        let (mut address, after) = address.split_at(address_end(address));
        while let Some((at, length)) = first_of(address, &SEPARATORS) {
            let (before, field) = address.split_at(at + length);
            out.push_str(before);
            address = field;
            let named = first_of(field, &["=", "%3D"]);
            let named = named.filter(|&(at, _)| first_of(&field[..at], &SEPARATORS).is_none());
            let Some((name_end, length)) = named else { continue };
            // A value goes on over what only looks like a separator in the address it belongs to.
            let ends = if length == 1 { &SEPARATORS[..3] } else { &SEPARATORS[..] };
            let value = &field[name_end + length..];
            let value_end = first_of(value, ends).map_or(value.len(), |(at, _)| at);
            if value_end > 0 && signs_in(&field[..name_end]) {
                out.push_str(&field[..name_end + length]);
                out.push_str(REDACTED);
                address = &value[value_end..];
            }
        }
        out.push_str(address);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Whether `name` holds in an address what lets somebody in or identifies a user/path: more than anywhere else.
fn signs_in(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_credential(name)
        || is_private_field(name)
        || matches!(lower.as_str(), "code" | "sig" | "sign" | "signature" | "ticket")
        || lower.starts_with("x-amz-")
        || lower.starts_with("x-goog-")
}

/// Members whose value identifies the user's account, home directory, project path, or file name.
fn is_private_field(name: &str) -> bool {
    const FIELDS: &[&str] = &[
        "user",
        "username",
        "user_name",
        "user-name",
        "account",
        "accountname",
        "account_name",
        "account-name",
        "email",
        "mail",
        "useremail",
        "user_email",
        "user-email",
        "accountemail",
        "account_email",
        "account-email",
        "home",
        "homedir",
        "home_dir",
        "home-dir",
        "workspace",
        "workspacedir",
        "workspace_dir",
        "workspace-dir",
        "workspacepath",
        "workspace_path",
        "workspace-path",
        "project",
        "projectdir",
        "project_dir",
        "project-dir",
        "projectpath",
        "project_path",
        "project-path",
        "worktree",
        "cwd",
        "dir",
        "directory",
        "folder",
        "dataroot",
        "data_root",
        "data-root",
        "path",
        "filepath",
        "file_path",
        "file-path",
        "file",
        "filename",
        "file_name",
        "file-name",
        "attachment",
        "attachments",
        "sourcepath",
        "source_path",
        "source-path",
        "targetpath",
        "target_path",
        "target-path",
    ];
    FIELDS.iter().any(|field| field.eq_ignore_ascii_case(name))
}

/// `file://...` and percent-encoded `file%3A%2F%2F...` URLs carry local paths and user names.
fn scrub_file_urls(input: &str) -> String {
    const SCHEMES: [&str; 2] = ["file://", "file%3A%2F%2F"];
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        let matched = SCHEMES.iter().find(|scheme| {
            rest.len() >= scheme.len() && rest.as_bytes()[..scheme.len()].eq_ignore_ascii_case(scheme.as_bytes())
        });
        let boundary = i == 0 || !input.as_bytes()[i - 1].is_ascii_alphanumeric();
        if let Some(scheme) = matched.filter(|_| boundary) {
            let quoted = enclosing_quote(input, i);
            let raw_end = path_span_end(input, i + scheme.len(), quoted);
            let end = trim_path_tail(input, i, raw_end);
            out.push_str(&input[copied..i]);
            out.push_str(REDACTED);
            copied = end;
            i = end;
            continue;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&input[copied..]);
    out
}

/// Email addresses in plain (`a@b.example`) or percent-encoded (`a%40b.example`) form.
fn scrub_emails(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        let sep_len = if bytes[i] == b'@' {
            1
        } else if bytes.get(i..i + 3).is_some_and(|s| s.eq_ignore_ascii_case(b"%40")) {
            3
        } else {
            i += input[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        // Walk backwards across the local part (never across percent-encoded delimiters like `%2F`/`%3D`).
        let mut local_start = i;
        while local_start > copied {
            let b = bytes[local_start - 1];
            if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')) {
                break;
            }
            local_start -= 1;
        }
        while local_start < i && bytes[local_start] == b'.' {
            local_start += 1;
        }
        let domain_start = i + sep_len;
        let mut domain_end = domain_start;
        while domain_end < bytes.len() {
            let b = bytes[domain_end];
            if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')) {
                break;
            }
            domain_end += 1;
        }
        while domain_end > domain_start && matches!(bytes[domain_end - 1], b'.' | b'-') {
            domain_end -= 1;
        }
        let local = &input[local_start..i];
        let domain = &input[domain_start..domain_end];
        if !local.is_empty() && is_email_domain(domain) {
            out.push_str(&input[copied..local_start]);
            out.push_str(REDACTED);
            copied = domain_end;
            i = domain_end;
        } else {
            i += sep_len;
        }
    }
    out.push_str(&input[copied..]);
    out
}

fn is_email_domain(domain: &str) -> bool {
    let mut labels = domain.split('.');
    let Some(first) = labels.next() else { return false };
    let mut count = 1usize;
    let mut last = first;
    if first.is_empty() || first.starts_with('-') || first.ends_with('-') {
        return false;
    }
    for label in labels {
        if label.is_empty() || label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        count += 1;
        last = label;
    }
    count >= 2 && (2..=24).contains(&last.len()) && last.bytes().all(|b| b.is_ascii_alphabetic())
}

/// Absolute Unix/Windows/UNC paths, tilde home paths, relative `./`/`../` paths, JSON-escaped `\/` paths,
/// and percent-encoded `%2F` paths, preserving non-file URLs (`https://...`), HTTP routes (`GET /v1/...`),
/// key names (`key=models/effort`), and trailing `:line[:col]` markers.
fn scrub_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut i = 0;
    while i < input.len() {
        // Leave non-file URL scheme + host + route path intact; stop at `?` or `#` so query values are scanned.
        if let Some(after_url) = skip_non_file_url(input, i) {
            i = after_url;
            continue;
        }
        if let Some(raw_end) = match_path_at(input, bytes, i) {
            let end = trim_path_tail(input, i, raw_end);
            if end > i {
                out.push_str(&input[copied..i]);
                out.push_str(REDACTED);
                copied = end;
                i = end;
                continue;
            }
        }
        i += input[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&input[copied..]);
    out
}

/// If `i` begins a non-file URL (`http://`, `https://`, `ws://`, `codepuppy://`, or `%3A%2F%2F` form), returns
/// the byte index right before its query/fragment (or end of URL), so the URL's own route is kept while its
/// query parameters are still inspected for paths.
fn skip_non_file_url(input: &str, i: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'+' | b'-' | b'.')) {
        return None;
    }
    if !bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let mut scheme_end = i + 1;
    while scheme_end < bytes.len()
        && (bytes[scheme_end].is_ascii_alphanumeric() || matches!(bytes[scheme_end], b'+' | b'-' | b'.'))
    {
        scheme_end += 1;
    }
    let scheme = &input[i..scheme_end];
    if scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let rest = &input[scheme_end..];
    let (sep_len, encoded) = if rest.starts_with("://") {
        (3, false)
    } else if rest.len() >= 9 && rest.as_bytes()[..9].eq_ignore_ascii_case(b"%3A%2F%2F") {
        (9, true)
    } else {
        return None;
    };
    let after_sep = scheme_end + sep_len;
    let body = &input[after_sep..];
    let limit = address_end(body);
    let stops: &[&str] = if encoded { &["?", "#", "&", "%3F", "%23", "%26"] } else { &["?", "#"] };
    let stop = first_of(&body[..limit], stops).map_or(limit, |(at, _)| at);
    Some(after_sep + stop)
}

#[derive(Clone, Copy)]
enum QuoteKind {
    Single(u8),
    Escaped(u8),
}

fn enclosing_quote(input: &str, start: usize) -> Option<QuoteKind> {
    let bytes = input.as_bytes();
    let &prev = bytes.get(start.checked_sub(1)?)?;
    if !matches!(prev, b'"' | b'\'') {
        return None;
    }
    if start >= 2 && bytes[start - 2] == b'\\' { Some(QuoteKind::Escaped(prev)) } else { Some(QuoteKind::Single(prev)) }
}

fn is_path_delimiter_before(input: &str, bytes: &[u8], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    let prev = bytes[i - 1];
    prev.is_ascii_whitespace()
        || matches!(
            prev,
            b'=' | b':' | b'(' | b'[' | b'{' | b'"' | b'\'' | b'`' | b',' | b';' | b'<' | b'|' | b'&' | b'?'
        )
        || (prev == b'\\' && i >= 2 && matches!(bytes[i - 2], b'"' | b'\''))
        || input[..i].ends_with("%3D")
        || input[..i].ends_with("%3d")
}

fn is_known_root_segment(segment: &str) -> bool {
    const ROOTS: &[&str] = &[
        "users",
        "home",
        "volumes",
        "library",
        "applications",
        "private",
        "var",
        "tmp",
        "opt",
        "etc",
        "usr",
        "mnt",
        "srv",
        "root",
        "workspace",
        "workspaces",
        "projects",
        "repos",
        "data",
        "code",
    ];
    ROOTS.iter().any(|root| root.eq_ignore_ascii_case(segment))
}

fn preceded_by_http_verb(prefix: &str) -> bool {
    const VERBS: &[&str] = &["GET ", "POST ", "PUT ", "PATCH ", "DELETE ", "HEAD ", "OPTIONS "];
    VERBS.iter().any(|verb| {
        prefix
            .strip_suffix(verb)
            .is_some_and(|before| before.is_empty() || !before.as_bytes()[before.len() - 1].is_ascii_alphanumeric())
    })
}

fn match_path_at(input: &str, bytes: &[u8], i: usize) -> Option<usize> {
    if !is_path_delimiter_before(input, bytes, i) {
        return None;
    }
    let rest = &input[i..];
    let quoted = enclosing_quote(input, i);

    // 1. Windows drive path: C:\..., C:/..., C:\\..., C:\/...
    if bytes.get(i).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(i + 1) == Some(&b':')
        && matches!(bytes.get(i + 2), Some(b'\\' | b'/'))
        && (i == 0 || !matches!(bytes[i - 1], b':' | b'/'))
    {
        let sep_end = if bytes.get(i + 2) == Some(&b'\\') && matches!(bytes.get(i + 3), Some(b'\\' | b'/')) {
            i + 4
        } else {
            i + 3
        };
        let end = path_span_end(input, sep_end, quoted);
        return (end > sep_end).then_some(end);
    }

    // 2. Windows UNC path: \\host\share... or \\\\host\\share...
    if rest.starts_with(r"\\") {
        let prefix = if rest.starts_with(r"\\\\") { 4 } else { 2 };
        if bytes.get(i + prefix).is_some_and(u8::is_ascii_alphanumeric) {
            let end = path_span_end(input, i + prefix, quoted);
            let span = &input[i + prefix..end];
            if span.contains('\\') && !span.ends_with('\\') {
                return Some(end);
            }
        }
    }

    // 3. Tilde home path: ~/..., ~\..., ~user/...
    if bytes.get(i) == Some(&b'~') {
        let mut cursor = i + 1;
        while cursor < bytes.len()
            && cursor - (i + 1) < 32
            && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'_' | b'-' | b'.'))
        {
            cursor += 1;
        }
        if matches!(bytes.get(cursor), Some(b'/' | b'\\')) {
            let sep_end = if bytes.get(cursor) == Some(&b'\\') && matches!(bytes.get(cursor + 1), Some(b'\\' | b'/')) {
                cursor + 2
            } else {
                cursor + 1
            };
            let end = path_span_end(input, sep_end, quoted);
            if end > sep_end {
                return Some(end);
            }
        }
    }

    // 4. Relative dot paths: ./..., ../..., .\..., ..\...
    for prefix in ["./", "../", r".\", r"..\", r".\/", r"..\/"] {
        if rest.starts_with(prefix) {
            let end = path_span_end(input, i + prefix.len(), quoted);
            if end > i + prefix.len() {
                return Some(end);
            }
        }
    }

    // 5. Unix absolute path: /... or JSON-escaped \/...
    let unix_sep = if rest.starts_with('/') {
        Some((1, "/"))
    } else if rest.starts_with(r"\/") {
        Some((2, r"\/"))
    } else {
        None
    };
    if let Some((sep_len, sep)) = unix_sep {
        let end = path_span_end(input, i + sep_len, quoted);
        if end > i + sep_len {
            let body = &input[i + sep_len..end];
            if let Some((first, tail)) = body.split_once(sep) {
                let first_ok = !first.is_empty() && first != "." && first != "..";
                let tail_ok = !tail.is_empty();
                let known_root = is_known_root_segment(first);
                if first_ok && tail_ok && (known_root || !preceded_by_http_verb(&input[..i])) {
                    return Some(end);
                }
            }
        }
    }

    // 6. Percent-encoded Unix absolute path: %2F<seg1>%2F<seg2>...
    if rest.len() >= 3
        && rest.as_bytes()[..3].eq_ignore_ascii_case(b"%2F")
        && !(i >= 3 && bytes[i - 3..i].eq_ignore_ascii_case(b"%3A"))
    {
        let end = path_span_end(input, i + 3, None);
        if end > i + 3 {
            let body = &input[i + 3..end];
            if let Some((at, _)) = first_of(body, &["%2F"]) {
                let first = &body[..at];
                let tail = &body[at + 3..];
                if !first.is_empty() && !tail.is_empty() {
                    return Some(end);
                }
            }
        }
    }

    None
}

/// Whether `bytes[cursor..]` is horizontal whitespace followed by `key=` (the next structured field).
fn next_key_value_at(bytes: &[u8], cursor: usize) -> bool {
    if !matches!(bytes.get(cursor), Some(b' ' | b'\t')) {
        return false;
    }
    let mut p = cursor + 1;
    while matches!(bytes.get(p), Some(b' ' | b'\t')) {
        p += 1;
    }
    if !bytes.get(p).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        return false;
    }
    p += 1;
    while bytes.get(p).is_some_and(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-' | b'.')) {
        p += 1;
    }
    bytes.get(p) == Some(&b'=')
}

/// Byte index where a path starting before `cursor` ends. Inside matching quotes, spaces are allowed until the
/// closing quote or an inline `:line` marker. Outside quotes, a path token extends until the next ` key=`,
/// a `:line` marker, an unmatched closing delimiter, or end of line.
fn path_span_end(input: &str, mut cursor: usize, quoted: Option<QuoteKind>) -> usize {
    let bytes = input.as_bytes();
    match quoted {
        Some(QuoteKind::Single(quote)) => {
            while cursor < input.len() {
                let byte = bytes[cursor];
                if byte == quote || matches!(byte, b'\r' | b'\n') {
                    break;
                }
                if byte == b':' && line_marker_ahead(bytes, cursor) {
                    break;
                }
                if byte == b'\\' && cursor + 1 < bytes.len() && bytes[cursor + 1] == quote {
                    break;
                }
                cursor += input[cursor..].chars().next().map_or(1, char::len_utf8);
            }
            cursor
        }
        Some(QuoteKind::Escaped(quote)) => {
            while cursor < input.len() {
                let byte = bytes[cursor];
                if matches!(byte, b'\r' | b'\n') {
                    break;
                }
                if byte == b'\\' && bytes.get(cursor + 1) == Some(&quote) {
                    break;
                }
                if byte == b':' && line_marker_ahead(bytes, cursor) {
                    break;
                }
                cursor += input[cursor..].chars().next().map_or(1, char::len_utf8);
            }
            cursor
        }
        None => unquoted_token_end(input, cursor),
    }
}

/// Whether `bytes[at..]` begins a `:line` marker followed by `:`, space, quote, or end-of-line.
fn line_marker_ahead(bytes: &[u8], at: usize) -> bool {
    if bytes.get(at) != Some(&b':') {
        return false;
    }
    let mut p = at + 1;
    while bytes.get(p).is_some_and(u8::is_ascii_digit) {
        p += 1;
    }
    if p == at + 1 {
        return false;
    }
    matches!(bytes.get(p), None | Some(b':' | b' ' | b'\t' | b'"' | b'\'' | b',' | b')' | b']' | b'\r' | b'\n'))
}

/// Strips trailing sentence punctuation (`.`, `:`) and `:line[:col]` suffixes from a matched path span so
/// diagnostic line numbers stay readable.
fn trim_path_tail(input: &str, start: usize, mut end: usize) -> usize {
    let bytes = input.as_bytes();
    loop {
        if end <= start {
            return start;
        }
        if matches!(bytes[end - 1], b':' | b'.') {
            end -= 1;
            continue;
        }
        // Strip trailing `:<digits>` (e.g. `:120` or `:42:10`).
        let mut digits = end;
        while digits > start && bytes[digits - 1].is_ascii_digit() {
            digits -= 1;
        }
        if digits < end && digits > start && bytes[digits - 1] == b':' {
            end = digits - 1;
            continue;
        }
        return end;
    }
}

/// The keys services issue, whatever they go by.
fn scrub_issued(input: &str) -> String {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        out.push_str(if is_issued(run) { REDACTED } else { run });
        let between = after.find(is_part).unwrap_or(after.len());
        out.push_str(&after[..between]);
        rest = &after[between..];
    }
    out
}

/// Mobile numbers as they are written in China, and any number with the code of its country.
fn scrub_phone_numbers(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let (mut copied, mut index) = (0, 0);
    while index < bytes.len() {
        let before = index.checked_sub(1).map(|at| bytes[at]);
        let is_start = !before.is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+'));
        match phone_number(&bytes[index..]).filter(|_| is_start) {
            Some(length) => {
                out.push_str(&input[copied..index]);
                out.push_str(REDACTED);
                index += length;
                copied = index;
            }
            None => index += 1,
        }
    }
    out.push_str(&input[copied..]);
    out
}

/// How long the phone number is that `text` begins with.
fn phone_number(text: &[u8]) -> Option<usize> {
    // Reads `groups` of digits with nothing, a blank or a line between them.
    let read = |mut at: usize, groups: &[usize]| {
        for (group, &length) in groups.iter().enumerate() {
            if group > 0 && matches!(text.get(at), Some(b' ' | b'-')) {
                at += 1;
            }
            let digits = text.get(at..at + length)?;
            if !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            at += length;
        }
        let goes_on = text.get(at).is_some_and(u8::is_ascii_alphanumeric)
            || (text.get(at) == Some(&b'.') && text.get(at + 1).is_some_and(u8::is_ascii_digit));
        (!goes_on).then_some(at)
    };
    let country = ["+86", "0086", "86", ""].into_iter().find(|code| text.starts_with(code.as_bytes()))?;
    let mut number = country.len();
    if number > 0 && matches!(text.get(number), Some(b' ' | b'-')) {
        number += 1;
    }
    let is_mobile = text.get(number) == Some(&b'1') && matches!(text.get(number + 1), Some(b'3'..=b'9'));
    if let Some(end) = read(number, &[3, 4, 4]).filter(|_| is_mobile) {
        return Some(end);
    }
    if text.first() != Some(&b'+') {
        return None;
    }
    // With its country it is one of eight to fifteen digits, some of which may stand in brackets.
    let (mut at, mut digits) = (1, 0);
    while digits < 15 {
        let is_between = |byte: &&u8| matches!(byte, b' ' | b'-' | b'(' | b')');
        let between = if digits == 0 { 0 } else { text[at..].iter().take_while(is_between).count() };
        if between > 2 || !text.get(at + between).is_some_and(u8::is_ascii_digit) {
            break;
        }
        at += between + 1;
        digits += 1;
    }
    let goes_on = text.get(at).is_some_and(u8::is_ascii_alphanumeric);
    (digits >= 8 && !goes_on).then_some(at)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scrub(line: &str) -> String {
        SharedText::default().scrub(line)
    }

    #[test]
    fn what_leaves_this_computer_holds_no_credential_and_no_phone_number() {
        let cases = [
            ("apiKey=abc123 next", "apiKey=[REDACTED] next"),
            (r#"{"accessToken":"a b","retries":2}"#, r#"{"accessToken":"[REDACTED]","retries":2}"#),
            (r#"body "{\"refreshToken\":\"r-1\",\"n\":1}""#, r#"body "{\"refreshToken\":\"[REDACTED]\",\"n\":1}""#),
            ("Set-Cookie: sid=1; Path=/; HttpOnly", "Set-Cookie: [REDACTED]"),
            ("push with ghp_0123456789abcdefABCD failed", "push with [REDACTED] failed"),
            ("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOjF9.c2ln", "jwt [REDACTED]"),
            ("sent to 13800138000.", "sent to [REDACTED]."),
            ("sent to +86 138-0013-8000,", "sent to [REDACTED],"),
            ("phone=8613800138000", "phone=[REDACTED]"),
            ("call +1 415 555 0132 now", "call [REDACTED] now"),
            ("proxy http://ann:pw@proxy.example:8080/x", "proxy http://[REDACTED]@proxy.example:8080/x"),
            (
                "GET https://a.example/f?page=2&X-Amz-Signature=ab#t",
                "GET https://a.example/f?page=2&X-Amz-Signature=[REDACTED]#t",
            ),
            ("codepuppy://auth/callback?state=st&code=c-1", "codepuppy://auth/callback?state=st&code=[REDACTED]"),
            (
                "urls=https://a.example/v1,https://ann:secretpw@b.example/v1 next",
                "urls=https://a.example/v1,https://[REDACTED]@b.example/v1 next",
            ),
            (
                "url=https://auth.example/login?next=https://bob:pw2@app.example/cb&code=c-1",
                "url=https://auth.example/login?next=https://[REDACTED]@app.example/cb&code=[REDACTED]",
            ),
            (
                "https://auth.example/login?next=https%3A%2F%2Fbob%3Apw2%40app.example%2Fcb",
                "https://auth.example/login?next=https%3A%2F%2F[REDACTED]%40app.example%2Fcb",
            ),
            (
                "https://auth.example/login?next=https%3a%2f%2fapp.example%2fcb%3fcode%3Dc-1%26n%3D1&n=2",
                "https://auth.example/login?next=https%3a%2f%2fapp.example%2fcb%3fcode%3D[REDACTED]%26n%3D1&n=2",
            ),
            ("https://a.example/cb?code=c%261&n=1", "https://a.example/cb?code=[REDACTED]&n=1"),
            (
                "https://a.example/?at=https%3A%2F%2Fb.example&by=ann%40c.example",
                "https://a.example/?at=https%3A%2F%2Fb.example&by=[REDACTED]",
            ),
            (
                "https://a.example/?at=https%3A%2F%2Fb.example&tag=v1%402",
                "https://a.example/?at=https%3A%2F%2Fb.example&tag=v1%402",
            ),
            ("(https://ann:pw@a.example/),https://b.example", "(https://[REDACTED]@a.example/),https://b.example"),
            ("https://a.example/https://ann:p,w@b.example", "https://a.example/https://[REDACTED]@b.example"),
            ("call +1 (415) 555-0132 now", "call [REDACTED] now"),
            ("call +44(0)20 7946 0958.", "call [REDACTED]."),
            ("sent to (+86) 138-0013-8000", "sent to ([REDACTED]"),
            (
                "/Users/zora_kestrel/nebula-ledger/quarterly-plan.md:120: 已连接 3 个工具服务",
                "[REDACTED]:120: 已连接 3 个工具服务",
            ),
            (
                "failed for zora.kestrel@acme.example at ~/nebula-ledger/quarterly-plan.md:42:10",
                "failed for [REDACTED] at [REDACTED]:42:10",
            ),
            (
                r#"open "/Users/zora_kestrel/My Nebula/quarterly-plan.md" and C:\Users\zora_kestrel\nebula-ledger\quarterly-plan.md"#,
                r#"open "[REDACTED]" and [REDACTED]"#,
            ),
            (
                r#"{"cwd":"/Users/zora_kestrel/nebula-ledger","file":"quarterly-plan.md","user":"zora_kestrel","email":"zora.kestrel@acme.example"}"#,
                r#"{"cwd":"[REDACTED]","file":"[REDACTED]","user":"[REDACTED]","email":"[REDACTED]"}"#,
            ),
            (
                "uri=file:///Users/zora_kestrel/nebula-ledger/quarterly-plan.md rel=./nebula-ledger/quarterly-plan.md",
                "uri=[REDACTED] rel=[REDACTED]",
            ),
            (
                "GET http://127.0.0.1:4096/v1/files?path=%2FUsers%2Fzora_kestrel%2Fnebula-ledger%2Fquarterly-plan.md",
                "GET http://127.0.0.1:4096/v1/files?path=[REDACTED]",
            ),
            (r"escaped=\/Users\/zora_kestrel\/nebula-ledger\/quarterly-plan.md", "escaped=[REDACTED]"),
        ];
        for (line, expected) in cases {
            assert_eq!(scrub(line), expected, "{line}");
            assert_eq!(scrub(expected), expected, "once more: {expected}");
        }
    }

    #[test]
    fn what_a_log_is_read_for_stays() {
        for line in [
            "2026-12-24T05:54:01.123Z exit code: 1, 1766563200000 ms, 15.13800138000",
            "max_tokens=4096 tokens=12 key=models/effort",
            "request 5f1e13800138000a failed, see https://a.example/docs?page=2#top",
            "GET /v1/models 200 OK",
            "",
        ] {
            assert_eq!(scrub(line), line);
        }
    }

    #[test]
    fn a_private_key_is_taken_out_over_all_its_lines() {
        let mut text = SharedText::default();
        let lines = ["a -----BEGIN RSA PRIVATE KEY-----", "MIIEow", "-----END RSA PRIVATE KEY----- b", "c"];
        assert_eq!(lines.map(|line| text.scrub(line)), ["a [REDACTED]", "", " b", "c"]);
        assert_eq!(scrub("-----BEGIN PUBLIC KEY-----"), "-----BEGIN PUBLIC KEY-----");
        assert_eq!(scrub(r"x -----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY----- y"), "x [REDACTED] y");
    }

    #[test]
    fn unquoted_paths_with_spaces_never_leak_tail_of_name() {
        let cases = [
            (
                r#"message="snapshots are off because C:\Users\Zora Kestrel is the home folder""#,
                &["Zora", "Kestrel"][..],
            ),
            (
                r#"message="snapshots are off because C:\\Users\\Zora Kestrel is the home folder""#,
                &["Zora", "Kestrel"][..],
            ),
            (
                "opening /Users/zora kestrel/My Notes/x in the middle of a sentence",
                &["zora", "kestrel", "My Notes", "/x"][..],
            ),
            ("opening /Users/zora kestrel/My Notes/x failed status=500", &["zora", "kestrel", "My Notes", "/x"][..]),
        ];
        for (line, forbidden) in cases {
            let out = scrub(line);
            for leak in forbidden {
                assert!(!out.contains(leak), "line={line:?} -> out={out:?} leaked {leak:?}");
            }
        }
        assert!(scrub("opening /Users/zora kestrel/My Notes/x failed status=500").contains("status=500"));
    }

    #[test]
    fn known_home_account_and_project_folders_go_out_first_longest_first_in_every_spelling() {
        let known = KnownPrivate {
            home: Some(PathBuf::from(r"C:\Users\Zora Kestrel")),
            account_names: vec![String::from("Zora Kestrel")],
            folders: vec![
                PathBuf::from(r"C:\Users\Zora Kestrel\Client Acme"),
                PathBuf::from("/Users/zora kestrel/My Notes"),
            ],
        };
        let mut text = SharedText::with_known(&known);
        let cases = [
            (
                r#"message="snapshots are off because C:\\Users\\Zora Kestrel is the home folder""#,
                r#"message="snapshots are off because [REDACTED] is the home folder""#,
            ),
            (r#"opening C:\Users\Zora Kestrel\Client Acme failed"#, "opening [REDACTED] failed"),
            (
                "opening ~/Client Acme and file:///C:/Users/Zora%20Kestrel/Client%20Acme now",
                "opening [REDACTED] and [REDACTED] now",
            ),
            (
                "signed in as Zora Kestrel on /Users/zora kestrel/My Notes ok",
                "signed in as [REDACTED] on [REDACTED] ok",
            ),
            ("encoded %2FUsers%2Fzora%20kestrel%2FMy%20Notes done", "encoded [REDACTED] done"),
        ];
        for (line, expected) in cases {
            assert_eq!(text.scrub(line), expected, "{line}");
        }
    }

    #[test]
    fn known_folder_subfiles_special_chars_and_short_account_names_are_redacted_whole() {
        let known = KnownPrivate {
            home: Some(PathBuf::from("/Users/li")),
            account_names: vec![String::from("Li")],
            folders: vec![PathBuf::from("/Users/li/nebula")],
        };
        let mut text = SharedText::with_known(&known);
        // #7: file below a known folder (both key=value and bare path).
        let subfile = text.scrub("INFO formatter file=/Users/li/nebula/payroll.ts");
        assert_eq!(subfile, "INFO formatter file=[REDACTED]", "subfile leaked: {subfile}");
        let bare_sub = text.scrub("INFO formatted /Users/li/nebula/src/payroll.ts:42 status=200");
        assert_eq!(bare_sub, "INFO formatted [REDACTED]:42 status=200", "bare subfile leaked: {bare_sub}");

        // #8: unquoted path with `&`, `#`, `,`, `;`, `(1)` and CJK up to next ` key=`.
        let ampersand = text.scrub("WARN file=/Volumes/Work/R&D/客户报价.ts status=500");
        assert_eq!(ampersand, "WARN file=[REDACTED] status=500", "ampersand path leaked: {ampersand}");
        let punctuation = text.scrub("WARN opening /Volumes/Work/R&D/报价#1,v2;final (1).ts status=500");
        assert_eq!(punctuation, "WARN opening [REDACTED] status=500", "special chars leaked: {punctuation}");

        // #9: 2-byte known account name redacted as whole word without corrupting words like Linux/Limit.
        let short_name = text.scrub("INFO auth signed in as Li on Linux Limit=10");
        assert_eq!(short_name, "INFO auth signed in as [REDACTED] on Linux Limit=10", "short name: {short_name}");
    }
}
