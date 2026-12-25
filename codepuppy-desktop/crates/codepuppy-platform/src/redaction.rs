//! Takes credentials and what identifies the user out of text that is kept, shown or given away.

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

/// Index after a value starting at `start`: a quoted value runs to its closing quote, an
/// unquoted one as far as `extent` says.
fn value_end(bytes: &[u8], start: usize, extent: Extent) -> usize {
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
    let stop = |byte: u8| matches!(byte, b'&' | b',' | b';' | b'}' | b')' | b']' | b'"' | b'\'');
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        let ends = match extent {
            Extent::Word => stop(byte) || byte.is_ascii_whitespace(),
            Extent::Phrase => stop(byte),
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
        if input[cursor..].starts_with(REDACTED) {
            index = cursor + REDACTED.len();
            continue;
        }
        let stop = value_end(bytes, cursor, Extent::of(word));
        if stop == cursor {
            index = end;
            continue;
        }
        out.push_str(&input[copied..cursor]);
        let quote = quote_at(bytes, cursor).map_or("", |(_, length)| &input[cursor..cursor + length]);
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

/// Text that leaves this computer, a line at a time.
#[derive(Debug, Default)]
pub struct SharedText {
    in_private_key: bool,
}

impl SharedText {
    /// `line` without what nobody else may read: what [`scrub_diagnostic_line`] takes out, whatever else
    /// goes by the name of a credential or looks like the key of a service, what an address holds to sign in
    /// with, private keys and phone numbers.
    pub fn scrub(&mut self, line: &str) -> String {
        let line = self.without_private_keys(line);
        // `key` alone names a part of the window or of a record as often.
        let is_secret = |name: &str| !name.eq_ignore_ascii_case("key") && is_credential(name);
        let line = scrub_key_values(&scrub_addresses(&line), is_secret);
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

/// Whether `name` holds in an address what lets somebody in: more than anywhere else.
fn signs_in(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_credential(name)
        || matches!(lower.as_str(), "code" | "sig" | "sign" | "signature" | "ticket")
        || lower.starts_with("x-amz-")
        || lower.starts_with("x-goog-")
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
                "https://a.example/?at=https%3A%2F%2Fb.example&by=ann%40c.example",
            ),
            ("(https://ann:pw@a.example/),https://b.example", "(https://[REDACTED]@a.example/),https://b.example"),
            ("https://a.example/https://ann:p,w@b.example", "https://a.example/https://[REDACTED]@b.example"),
            ("call +1 (415) 555-0132 now", "call [REDACTED] now"),
            ("call +44(0)20 7946 0958.", "call [REDACTED]."),
            ("sent to (+86) 138-0013-8000", "sent to ([REDACTED]"),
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
            "/Users/ann/Library/Logs/x.log:120: 已连接 3 个工具服务",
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
}
