//! The credentials written out in the command of a server. It takes its key there as readily as from a variable,
//! and only the name before the key, or the look of the key itself, says so.
//!
//! What cannot be told for sure is taken for a credential: the user is asked for it once more, where the other
//! mistake would leave it in a package for good.

use std::ops::Range;

use serde_json::Value;

use super::{placeholders, text_parts};

/// A credential in an argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Written {
    pub at: Range<usize>,
    /// What the user knows it by.
    pub label: String,
}

/// What a service puts before the keys it issues, and nothing else begins with.
const ISSUED: &[&str] = &[
    "AIza",
    "github_pat_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "glpat-",
    "glsa_",
    "gsk_",
    "lin_api_",
    "ntn_",
    "pplx-",
    "sbp_",
    "shpat_",
    "sk-ant-",
    "sk-or-",
    "sk-proj-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "tvly-",
    "whsec_",
    "xapp-",
    "xoxb-",
    "xoxp-",
];
/// The same, where the rest has to look like a key as well.
const PERHAPS_ISSUED: &[&str] = &["AKIA", "ASIA", "SG.", "eyJ", "hf_", "npm_", "pypi-", "sk-", "sk_", "xai-", "ya29."];

/// The credentials written out in each part of `command`, in their order. One that is only referred to, as a
/// variable or by a placeholder, is none.
pub(super) fn written_out(command: &[&str]) -> Vec<Vec<Written>> {
    let parts = command.iter().enumerate();
    let parts = parts.map(|(at, text)| {
        let flag = at.checked_sub(1).and_then(|before| flag(command.get(before)?));
        in_argument(text, flag, &format!("argument {at}"))
    });
    parts.collect()
}

/// Credentials written inside a single non-credential-named value (such as `DATABASE_URL`, a remote
/// `url`, or a custom header holding `Bearer ...` or an issued service key).
pub(super) fn written_in_value(value: &str, place: &str) -> Vec<Written> {
    let whole = 0..value.len();
    if has_scheme(value) {
        return credential(value, whole, place).into_iter().collect();
    }
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(sign) = value.get(from..).and_then(|rest| rest.find('=')).map(|at| from + at) {
        from = sign + 1;
        let Some(named) = Named::before(value, sign, None).filter(|named| named.in_query) else { continue };
        let span = named.value(value, sign);
        if let Some(written) = credential(value, span, named.name).filter(|_| named.is_credential()) {
            from = written.at.end;
            found.push(written);
        }
    }
    found.extend(in_address(value));
    found.extend(by_look(value, None, place));
    found.sort_by_key(|written| written.at.start);
    let mut end = 0;
    found.retain(|written| {
        let is_new = written.at.start >= end;
        end = end.max(written.at.end);
        is_new
    });
    found
}

/// How long the auth scheme prefix is that `value` begins with (with its trailing space), or `0`.
pub(super) fn auth_scheme_len(value: &str) -> usize {
    scheme(value)
}

/// The name of the flag `argument` is, whose value is the argument after it.
fn flag(argument: &str) -> Option<&str> {
    let name = argument.trim_start_matches('-');
    (name.len() < argument.len() && !name.is_empty() && !name.contains(['=', ':', ' '])).then_some(name)
}

/// `text` follows `flag`, if any, and goes by `place` when nothing names it.
fn in_argument(text: &str, flag: Option<&str>, place: &str) -> Vec<Written> {
    let whole = 0..text.len();
    let label = flag.unwrap_or(place);
    let is_value = !text.starts_with('-');
    if is_value && (flag.is_some_and(is_credential) || has_scheme(text)) {
        return credential(text, whole, label).into_iter().collect();
    }
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(sign) = text.get(from..).and_then(|rest| rest.find(['=', ':', ' '])).map(|at| from + at) {
        from = sign + 1;
        let Some(named) = Named::before(text, sign, flag) else { continue };
        let value = named.value(text, sign);
        let is_known = named.is_credential() || text.get(value.clone()).is_some_and(has_scheme);
        if let Some(written) = credential(text, value, named.name).filter(|_| is_known) {
            from = written.at.end;
            found.push(written);
        }
    }
    found.extend(in_address(text));
    found.extend(by_look(text, flag, place));
    found.sort_by_key(|written| written.at.start);
    // What was found in two ways is there once.
    let mut end = 0;
    found.retain(|written| {
        let is_new = written.at.start >= end;
        end = end.max(written.at.end);
        is_new
    });
    found
}

/// A name in an argument and what stands around it: `--name=`, `NAME=`, `?name=`, `Name:` or `"name":`, and
/// `--name ` in a whole command line.
struct Named<'a> {
    name: &'a str,
    is_quoted: bool,
    /// It is a flag, or a field of an address or a document.
    is_told: bool,
    in_query: bool,
    /// Something else goes on after its value.
    is_inner: bool,
    /// The quote that began before the name and ends with its value.
    quote: Option<char>,
}

impl<'a> Named<'a> {
    /// The name `text` has before the `=`, `:` or blank at `sign`.
    fn before(text: &'a str, sign: usize, flag: Option<&str>) -> Option<Self> {
        let before = text.get(..sign)?.trim_end();
        let bare = before.trim_end_matches(['"', '\'']);
        let is_quoted = bare.len() < before.len();
        let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        let spelled = bare.rsplit(|c: char| !is_part(c)).next()?;
        let name = spelled.trim_start_matches('-');
        let outside = bare.get(..bare.len() - spelled.len())?.chars().next_back();
        let mut after = text.get(sign..)?.chars();
        let (sign, next) = (after.next()?, after.next());
        let is_flag = spelled.len() > name.len();
        let is_shown = match sign {
            // Before a blank only a flag is one, unless another flag follows.
            ' ' => is_flag && !is_quoted && next != Some('-'),
            // A port and a version come after a colon as well.
            ':' => {
                is_quoted
                    || next == Some(' ')
                    || flag.is_some_and(|flag| matches!(flag, "H" | "header" | "headers"))
                    || words(name).first().is_some_and(|word| matches!(word.as_str(), "x" | "authorization"))
            }
            _ => true,
        };
        // What a path or the name of a package ends with is none either.
        if name.is_empty() || matches!(outside, Some('/' | '@')) || !is_shown {
            return None;
        }
        Some(Self {
            name,
            is_quoted,
            is_told: is_quoted || is_flag || matches!(outside, Some('?' | '&')),
            in_query: matches!(outside, Some('?' | '&')),
            is_inner: outside.is_some_and(|c| c.is_whitespace() || c == ';') || flag == Some("c") || sign == ' ',
            quote: outside.filter(|c| !is_quoted && matches!(c, '"' | '\'')),
        })
    }

    /// A lone `key` may be any: that of a filter or a label.
    fn is_credential(&self) -> bool {
        is_credential(self.name) && (self.is_told || !self.name.eq_ignore_ascii_case("key"))
    }

    /// Where its value is, which begins after `sign`.
    fn value(&self, text: &str, sign: usize) -> Range<usize> {
        let after = text.get(sign + 1..).unwrap_or_default();
        let value = after.trim_start();
        let start = text.len() - value.len();
        if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            let inner = value.get(1..).unwrap_or_default();
            return start + 1..start + 1 + inner.find(quote).unwrap_or(inner.len());
        }
        let is_header = text.get(sign..).is_some_and(|rest| rest.starts_with(':'));
        let assigns = |rest: &str| {
            let name = rest.trim_start().split('=').next().unwrap_or_default();
            rest.contains('=') && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let ends = |(at, c): &(usize, char)| match c {
            c if self.quote == Some(*c) => true,
            ',' | '}' if self.is_quoted => true,
            '&' | '#' => self.in_query,
            ' ' | ';' if !is_header => self.is_inner || value.get(at + 1..).is_some_and(assigns),
            _ => false,
        };
        start..start + value.char_indices().find(ends).map_or(value.len(), |(at, _)| at)
    }
}

/// The words of a name in lower case: `--apiKey`, `API_KEY` and `api-key` have the same two.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut was_small = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() || (c.is_ascii_uppercase() && was_small) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut().filter(|_| c.is_ascii_alphanumeric()) {
            word.push(c.to_ascii_lowercase());
        }
        was_small = c.is_ascii_lowercase();
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Whether what goes by `name` is a credential. It is the last word that says what a thing is: a `token-file`
/// is a file, and `max-tokens` a number. Trailing numeric suffixes (e.g. `OPENAI_API_KEY_2`) are ignored.
pub fn is_credential(name: &str) -> bool {
    const ENDINGS: &[&str] =
        &["token", "secret", "password", "passwd", "passphrase", "apikey", "accesskey", "secretkey", "privatekey"];
    let mut words = words(name);
    while words.len() > 1 && words.last().is_some_and(|word| word.bytes().all(|b| b.is_ascii_digit())) {
        words.pop();
    }
    let Some((last, before)) = words.split_last() else { return false };
    let before = before.last().map(String::as_str);
    match last.as_str() {
        _ if words.first().is_some_and(|word| word == "no") => false,
        "key" => !matches!(before, Some("public" | "primary" | "foreign" | "sort" | "partition")),
        "keys" => matches!(before, Some("api" | "access" | "secret" | "auth")),
        "pass" | "pwd" | "pat" | "jwt" | "auth" | "authentication" | "authorization" | "cookie" => true,
        last => last.starts_with("credential") || ENDINGS.iter().any(|ending| last.ends_with(ending)),
    }
}

/// Whether an environment-variable or HTTP-header name holds a credential: either [`is_credential`]
/// or the legacy substring match (`token`, `secret`, `password`, `apikey`, `api_key`, `api-key`,
/// `authorization`, `cookie`).
pub(in crate::conversion) fn is_credential_field(name: &str) -> bool {
    const SUBSTRINGS: &[&str] =
        &["token", "secret", "password", "apikey", "api_key", "api-key", "authorization", "cookie"];
    if is_credential(name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    SUBSTRINGS.iter().any(|word| lower.contains(word))
}

/// Whether `value`, which goes by `name`, is the file a key is in.
fn is_key_file(name: &str, value: &str) -> bool {
    let words = words(name);
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    let is_issued = matches!(words[..], [.., "api" | "access" | "secret" | "auth", "key"]);
    let is_path = ["/", "./", "../", "~/"].iter().any(|start| value.starts_with(start))
        || [".pem", ".key", ".crt", ".p12", ".pfx", ".json"].iter().any(|ending| value.ends_with(ending));
    words.last() == Some(&"key") && !is_issued && is_path
}

/// How long the scheme is that `value` begins with, with the blank after it.
fn scheme(value: &str) -> usize {
    let word = value.split(' ').next().unwrap_or_default();
    let is_scheme = ["bearer", "basic", "token"].iter().any(|scheme| word.eq_ignore_ascii_case(scheme));
    if is_scheme && word.len() < value.len() { word.len() + 1 } else { 0 }
}

/// Whether `value` is what an `Authorization` header holds, wherever it stands.
fn has_scheme(value: &str) -> bool {
    let (scheme, rest) = value.split_once(' ').unwrap_or((value, ""));
    let is_word = rest.is_empty() || rest.contains(' ') || rest.chars().all(|c| c.is_ascii_lowercase());
    (scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty() && !rest.contains(' '))
        || (scheme.eq_ignore_ascii_case("basic") && !is_word)
}

/// Whether `value` only names what is to be put there.
pub(super) fn only_refers(value: &str) -> bool {
    let is_literal = |text: &str| {
        let mut offset = 0;
        let mut kept = String::new();
        for (at, _) in placeholders(text) {
            kept += text.get(offset..at.start).unwrap_or_default();
            offset = at.end;
        }
        kept += text.get(offset..).unwrap_or_default();
        kept.contains(|c: char| c.is_alphanumeric())
    };
    (value.starts_with("{secret:") && value.ends_with('}'))
        || !text_parts(value, false).iter().filter_map(Value::as_str).any(is_literal)
}

/// What of the value at `range` is a credential: not the scheme before it, and of a variable what is taken when
/// that is not set.
fn credential(text: &str, range: Range<usize>, name: &str) -> Option<Written> {
    let value = text.get(range.clone())?;
    let start = range.start + (value.len() - value.trim_start().len());
    let start = start + scheme(value.trim());
    let end = range.start + value.trim_end().len();
    let value = text.get(start..end)?;
    let variable = value.strip_prefix("${").and_then(|rest| rest.strip_suffix('}'));
    if let Some((variable, _)) = variable.and_then(|rest| rest.split_once(":-")) {
        return credential(text, start + variable.len() + 4..end - 1, name);
    }
    let is_none = only_refers(value) || matches!(value, "true" | "false") || is_key_file(name, value);
    (!is_none).then(|| Written { at: start..end, label: name.to_owned() })
}

/// The password an address has before its host.
fn in_address(text: &str) -> Option<Written> {
    let start = text.find("://")? + 3;
    let rest = text.get(start..)?;
    let authority = rest.split(['/', '?', '#', ' ', '"', '\'']).next()?;
    let (user, _) = authority.rsplit_once('@')?;
    let (name, _) = user.split_once(':')?;
    credential(text, start + name.len() + 1..start + user.len(), "password")
}

/// What looks like a key, whatever it goes by.
fn by_look(text: &str, flag: Option<&str>, place: &str) -> Vec<Written> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut found = Vec::new();
    let mut start = 0;
    for run in text.split(|c: char| !is_part(c)) {
        let (at, before) = (start..start + run.len(), text.get(..start).unwrap_or_default());
        start = at.end + text.get(at.end..).and_then(|rest| rest.chars().next()).map_or(0, char::len_utf8);
        let assigned = before.strip_suffix('=').and_then(|named| named.rsplit(|c: char| !is_part(c)).next());
        let assigned = assigned.map(|name| name.trim_start_matches('-')).filter(|name| !name.is_empty());
        let name = assigned.or(flag);
        // Among other text only what a service marked is told apart; that of a document is told by its name.
        let is_all = (before.is_empty() || assigned.is_some()) && at.end == text.len();
        let is_id = name.is_some_and(|name| words(name).last().is_some_and(|word| word == "id"));
        if is_issued(run) || (is_all && !is_id && is_random(run)) {
            found.push(Written { at, label: name.unwrap_or(place).to_owned() });
        }
    }
    found
}

/// Whether `run` is a key a service issued, which its look alone says.
pub fn is_issued(run: &str) -> bool {
    let rest = |prefixes: &[&str]| prefixes.iter().find_map(|prefix| run.strip_prefix(prefix));
    let is_key = |rest: &str| {
        let digits = rest.chars().filter(char::is_ascii_digit).count();
        rest.len() >= 12 && digits > 0 && (digits > 4 || rest.contains(|c: char| c.is_ascii_uppercase()))
    };
    rest(ISSUED).is_some_and(|rest| rest.len() >= 8) || rest(PERHAPS_ISSUED).is_some_and(is_key)
}

/// Whether letters of both cases and digits are mixed in `run` as no name or number has them.
pub(crate) fn is_random(run: &str) -> bool {
    let numbers = run.split(|c: char| !c.is_ascii_digit()).filter(|number| !number.is_empty()).count();
    run.len() >= 32
        && !run.contains('.')
        && numbers >= 3
        && run.contains(|c: char| c.is_ascii_uppercase())
        && run.contains(|c: char| c.is_ascii_lowercase())
}
