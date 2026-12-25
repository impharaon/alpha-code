//! Secret separation and environment-variable reference preservation for foreign imports.
//!
//! Any literal value in `env`, `headers` / `http_headers`, OAuth client secrets, or credential-bearing
//! command arguments / URLs is parted out at once into [`SecretValue`]. `SecretValue` implements
//! neither `Display` nor `serde::Serialize`, and its `Debug` prints `"[REDACTED]"`, so a secret can
//! neither be printed nor written into a plain document by accident.
//!
//! Pure variable references (`${NAME}`, `${NAME:-default}`, Codex `bearer_token_env_var`,
//! `env_http_headers`, and `env_vars`) stay references. When a sensitive field uses `${NAME:-literal}`,
//! the reference to `NAME` stays a reference while the literal fallback is parted into [`SecretValue`].

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde_json::{Value, json};

use crate::conversion::local::{is_credential, is_issued};

/// Opaque secret value parted from a foreign configuration at parse time.
///
/// Intentionally implements neither [`fmt::Display`] nor `serde::Serialize` / `serde::Deserialize`;
/// [`fmt::Debug`] always writes `"[REDACTED]"`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(Redacted<String>);

impl SecretValue {
    pub(crate) fn new(value: Redacted<String>) -> Self {
        Self(value)
    }

    /// Hands the secret to the credential store as [`Redacted<String>`].
    pub fn into_redacted(self) -> Redacted<String> {
        self.0
    }

    /// Clones the secret as [`Redacted<String>`] for the credential store.
    pub fn to_redacted(&self) -> Redacted<String> {
        self.0.clone()
    }

    /// Explicit access for the credential-store writer only.
    pub fn expose_secret(&self) -> &str {
        self.0.expose_secret()
    }

    /// One-way SHA-256 digest of the secret bytes, used only to detect changes across scans.
    pub(crate) fn digest(&self) -> Sha256Digest {
        Sha256Digest::hash_bytes(self.0.expose_secret().as_bytes())
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// One credential extracted from a foreign server definition, paired with the `need_*` id
/// that stands in its place inside the converted `PluginPackageV2` definition and files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedSecret {
    pub need_id: String,
    pub label: String,
    pub value: SecretValue,
}

/// An environment variable kept as a live reference in a converted server.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnvReference {
    pub name: String,
    pub has_default: bool,
}

/// Parses `value` into `PluginPackageV2` `Text` parts, keeping `${NAME}`, `${NAME:-default}`,
/// `${user_config.*}`, and Claude plugin path bindings intact.
pub(crate) fn parse_text_parts(value: &str, is_instruction: bool) -> Vec<Value> {
    let (mut parts, mut offset, mut from) = (Vec::new(), 0, 0);
    while let Some(start) = value.get(from..).and_then(|rest| rest.find("${")).map(|at| from + at) {
        from = start + 2;
        let Some(expression) = value.get(from..).and_then(closed_expression) else { continue };
        let (name, default) = expression.split_once(":-").map_or((expression, None), |(name, rest)| (name, Some(rest)));
        let option = expression.strip_prefix("user_config.").filter(|key| !key.is_empty() && !key.contains('}'));
        let part = match (plugin_binding(expression), option) {
            (Some(binding), _) => json!({ "binding": binding }),
            (_, Some(option)) => json!({ "option": option }),
            _ if is_instruction || !is_env_name(name) => continue,
            _ => {
                let mut environment = json!({ "name": name });
                if let Some(default) = default {
                    environment["default"] = parse_text_parts(default, false).into();
                }
                json!({ "environment": environment })
            }
        };
        if let Some(before) = value.get(offset..start).filter(|text| !text.is_empty()) {
            parts.push(Value::from(before));
        }
        parts.push(part);
        from += expression.len() + 1;
        offset = from;
    }
    if let Some(tail) = value.get(offset..).filter(|text| !text.is_empty()) {
        parts.push(Value::from(tail));
    }
    if parts.is_empty() { vec![Value::from(value)] } else { parts }
}

/// Renders `PluginPackageV2` `Text` parts back into the sanitized file spelling.
pub(crate) fn spell_text_parts(parts: &[Value]) -> String {
    parts.iter().fold(String::new(), |mut out, part| {
        if let Some(text) = part.as_str() {
            out.push_str(text);
        } else if let Some(secret) = part.get("secret").and_then(Value::as_str) {
            out.push_str(&format!("{{secret:{secret}}}"));
        } else if let Some(option) = part.get("option").and_then(Value::as_str) {
            out.push_str(&format!("${{user_config.{option}}}"));
        } else if let Some(binding) = part.get("binding").and_then(Value::as_str) {
            out.push_str(match binding {
                "pluginRoot" => "${CLAUDE_PLUGIN_ROOT}",
                "projectDir" => "${CLAUDE_PROJECT_DIR}",
                "pluginData" => "${CLAUDE_PLUGIN_DATA}",
                _ => "${CLAUDE_SKILL_DIR}",
            });
        } else if let Some(name) = part.pointer("/environment/name").and_then(Value::as_str) {
            out.push_str("${");
            out.push_str(name);
            if let Some(default) = part.pointer("/environment/default").and_then(Value::as_array) {
                out.push_str(":-");
                out.push_str(&spell_text_parts(default));
            }
            out.push('}');
        }
        out
    })
}

fn closed_expression(rest: &str) -> Option<&str> {
    let (mut depth, mut at) = (1_usize, 0_usize);
    while let Some(next) = rest.get(at..).filter(|next| !next.is_empty()) {
        if next.starts_with("${") {
            depth += 1;
            at += 2;
            continue;
        }
        if next.starts_with('}') {
            depth -= 1;
        }
        if depth == 0 {
            return rest.get(..at);
        }
        at += next.chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn plugin_binding(expression: &str) -> Option<&'static str> {
    match expression {
        "CLAUDE_PLUGIN_ROOT" | "PLUGIN_ROOT" => Some("pluginRoot"),
        "CLAUDE_SKILL_DIR" => Some("skillDir"),
        "CLAUDE_PROJECT_DIR" => Some("projectDir"),
        "CLAUDE_PLUGIN_DATA" | "PLUGIN_DATA" => Some("pluginData"),
        _ => None,
    }
}

pub(crate) fn is_env_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn auth_scheme_prefix(value: &str) -> Option<&str> {
    let space = value.find(' ')?;
    let prefix = value.get(..space + 1)?;
    let word = value.get(..space)?;
    ["bearer", "basic", "token"].iter().any(|scheme| word.eq_ignore_ascii_case(scheme)).then_some(prefix)
}

fn is_kept_secret_placeholder(value: &str) -> bool {
    value
        .strip_prefix("{secret:")
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(|id| !id.is_empty() && !id.contains('}'))
}

/// Collects secret needs, extracted opaque secret values, and environment variable references
/// for a single MCP server conversion.
pub(crate) struct SecretExtractor {
    component_id: String,
    file: &'static str,
    needs: Vec<Value>,
    extracted: BTreeMap<String, ExtractedSecret>,
    label_values: BTreeMap<String, Redacted<String>>,
    env_refs: BTreeMap<String, bool>,
}

impl SecretExtractor {
    pub(crate) fn new(component_id: String, file: &'static str) -> Self {
        Self {
            component_id,
            file,
            needs: Vec::new(),
            extracted: BTreeMap::new(),
            label_values: BTreeMap::new(),
            env_refs: BTreeMap::new(),
        }
    }

    pub(crate) fn record_env_ref(&mut self, name: &str, has_default: bool) {
        let entry = self.env_refs.entry(name.to_owned()).or_insert(has_default);
        *entry = *entry || has_default;
    }

    fn record_parts_env_refs(&mut self, parts: &[Value]) {
        for part in parts {
            if let Some(env) = part.get("environment").and_then(Value::as_object)
                && let Some(name) = env.get("name").and_then(Value::as_str)
            {
                let default = env.get("default").and_then(Value::as_array);
                self.record_env_ref(name, default.is_some());
                if let Some(default) = default {
                    self.record_parts_env_refs(default);
                }
            }
        }
    }

    /// Registers a secret literal under `base_label` (disambiguated if another distinct secret
    /// already claimed `base_label`) and returns its `{ "secret": id }` `Text` part.
    fn register_secret(&mut self, base_label: &str, pointer: &str, value: Redacted<String>) -> Value {
        let label = self.allocate_label(base_label, &value);
        let digest = Sha256Digest::hash_bytes(format!("{}\0{label}", self.component_id).as_bytes()).to_hex();
        let id = format!("need_{}", digest.get(..16).unwrap_or(&digest));
        let target = json!({ "file": self.file, "pointer": pointer });
        if let Some(existing) = self.needs.iter_mut().find(|need| need["id"] == id.as_str()) {
            if let Some(targets) = existing.get_mut("targets").and_then(Value::as_array_mut)
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        } else {
            self.needs.push(json!({
                "id": id,
                "componentId": self.component_id,
                "label": label,
                "targets": [target],
            }));
        }
        self.extracted.entry(id.clone()).or_insert_with(|| ExtractedSecret {
            need_id: id.clone(),
            label,
            value: SecretValue::new(value),
        });
        json!({ "secret": id })
    }

    fn allocate_label(&mut self, base_label: &str, value: &Redacted<String>) -> String {
        let base = if base_label.trim().is_empty() { "secret" } else { base_label };
        let candidate = std::iter::once(base.to_owned())
            .chain((2_usize..).map(|n| format!("{base} {n}")))
            .find(|name| self.label_values.get(name).is_none_or(|existing| existing == value))
            .unwrap_or_else(|| base.to_owned());
        self.label_values.entry(candidate.clone()).or_insert_with(|| value.clone());
        candidate
    }

    /// Extracts literal secrets from an `env` value while keeping `${NAME}` / `${NAME:-default}`
    /// references intact (with any literal fallback inside `${NAME:-literal}` parted out).
    pub(crate) fn extract_env_value(&mut self, key: &str, pointer: &str, raw: &str) -> (Vec<Value>, String) {
        self.extract_sensitive_value(key, pointer, raw, false)
    }

    /// Extracts literal secrets from an HTTP header value, preserving leading `Bearer ` / `Basic ` /
    /// `Token ` scheme prefixes and keeping `${NAME}` / `${NAME:-default}` references intact.
    pub(crate) fn extract_header_value(&mut self, header: &str, pointer: &str, raw: &str) -> (Vec<Value>, String) {
        self.extract_sensitive_value(header, pointer, raw, true)
    }

    /// Extracts a sensitive literal value (e.g. `oauth.clientSecret`).
    pub(crate) fn extract_secret_field(
        &mut self,
        label: &str,
        pointer: &str,
        raw: &Redacted<String>,
    ) -> (Vec<Value>, String) {
        self.extract_sensitive_value(label, pointer, raw.expose_secret(), false)
    }

    fn extract_sensitive_value(
        &mut self,
        label: &str,
        pointer: &str,
        raw: &str,
        preserve_auth_scheme: bool,
    ) -> (Vec<Value>, String) {
        if raw.is_empty() || is_kept_secret_placeholder(raw) {
            return (vec![Value::from(raw)], raw.to_owned());
        }
        let (scheme, rest) = if preserve_auth_scheme {
            auth_scheme_prefix(raw).map_or(("", raw), |prefix| (prefix, raw.get(prefix.len()..).unwrap_or_default()))
        } else {
            ("", raw)
        };
        if rest.is_empty() {
            return (vec![Value::from(raw)], raw.to_owned());
        }
        let parsed = parse_text_parts(rest, false);
        let has_structured = parsed.iter().any(|part| !part.is_string());
        let mut out = Vec::new();
        if !scheme.is_empty() {
            out.push(Value::from(scheme));
        }
        if has_structured {
            for (idx, part) in parsed.into_iter().enumerate() {
                out.push(self.protect_part(part, label, idx, pointer));
            }
        } else {
            // Pure literal value in env / header / secret field: part out immediately.
            out.push(self.register_secret(label, pointer, Redacted::new(rest.to_owned())));
        }
        let spelled = spell_text_parts(&out);
        (out, spelled)
    }

    fn protect_part(&mut self, part: Value, outer_label: &str, idx: usize, pointer: &str) -> Value {
        if let Some(text) = part.as_str() {
            if !text.chars().any(char::is_alphanumeric) {
                return Value::from(text);
            }
            let label = if idx == 0 { outer_label.to_owned() } else { format!("{outer_label}:{idx}") };
            return self.register_secret(&label, pointer, Redacted::new(text.to_owned()));
        }
        if let Some(env) = part.get("environment").and_then(Value::as_object)
            && let Some(name) = env.get("name").and_then(Value::as_str)
        {
            let default = env.get("default").and_then(Value::as_array);
            self.record_env_ref(name, default.is_some());
            return match default {
                None => json!({ "environment": { "name": name } }),
                Some(def_parts) => {
                    let protected: Vec<Value> = def_parts
                        .iter()
                        .enumerate()
                        .map(|(at, child)| self.protect_part(child.clone(), name, at, pointer))
                        .collect();
                    json!({ "environment": { "name": name, "default": protected } })
                }
            };
        }
        part
    }

    /// Processes a non-sensitive URL (keeps `${VAR:-https://...}` references intact, while parting
    /// out any embedded userinfo password or secret query parameter).
    pub(crate) fn extract_url(&mut self, pointer: &str, raw: &str) -> (Vec<Value>, String) {
        let mut ranges = Vec::new();
        if let Some(span) = url_password_span(raw) {
            ranges.push(span);
        }
        ranges.extend(query_credential_spans(raw));
        if ranges.is_empty() {
            let parts = parse_text_parts(raw, false);
            self.record_parts_env_refs(&parts);
            return (parts, raw.to_owned());
        }
        let parts = self.replace_spans(raw, &ranges, pointer);
        let spelled = spell_text_parts(&parts);
        (parts, spelled)
    }

    /// Processes command words (`[command, args...]`), keeping `${VAR}` references intact and
    /// parting out any inline credentials (flags like `--token`, `--api-key`, `-H Authorization:`,
    /// `KEY=value`, URL passwords, or issued key prefixes).
    pub(crate) fn extract_command(&mut self, command: &[&str], base_pointer: &str) -> (Vec<Vec<Value>>, Vec<String>) {
        let mut entries = Vec::with_capacity(command.len());
        let mut sanitized = Vec::with_capacity(command.len());
        for (idx, word) in command.iter().enumerate() {
            let pointer =
                if idx == 0 { format!("{base_pointer}/command") } else { format!("{base_pointer}/args/{}", idx - 1) };
            let prev_flag = idx.checked_sub(1).and_then(|prev| command.get(prev)).and_then(|arg| bare_flag(arg));
            let spans = argument_credential_spans(word, prev_flag, idx);
            let parts = if spans.is_empty() {
                let parts = parse_text_parts(word, false);
                self.record_parts_env_refs(&parts);
                parts
            } else {
                self.replace_spans(word, &spans, &pointer)
            };
            sanitized.push(spell_text_parts(&parts));
            entries.push(parts);
        }
        (entries, sanitized)
    }

    fn replace_spans(&mut self, text: &str, raw_spans: &[CredentialSpan], pointer: &str) -> Vec<Value> {
        let mut spans = raw_spans.to_vec();
        spans.sort_by_key(|span| span.range.start);
        let mut merged: Vec<CredentialSpan> = Vec::new();
        let mut cursor = 0_usize;
        for span in spans {
            if span.range.start >= cursor && span.range.start < span.range.end && span.range.end <= text.len() {
                cursor = span.range.end;
                merged.push(span);
            }
        }
        let mut out = Vec::new();
        let mut offset = 0_usize;
        for span in merged {
            if let Some(before) = text.get(offset..span.range.start).filter(|s| !s.is_empty()) {
                let parts = parse_text_parts(before, false);
                self.record_parts_env_refs(&parts);
                out.extend(parts);
            }
            let slice = text.get(span.range.clone()).unwrap_or_default();
            let (secret_parts, _) = self.extract_sensitive_value(&span.label, pointer, slice, false);
            out.extend(secret_parts);
            offset = span.range.end;
        }
        if let Some(tail) = text.get(offset..).filter(|s| !s.is_empty()) {
            let parts = parse_text_parts(tail, false);
            self.record_parts_env_refs(&parts);
            out.extend(parts);
        }
        if out.is_empty() { vec![Value::from(text)] } else { out }
    }

    pub(crate) fn finish(self) -> (Vec<Value>, Vec<ExtractedSecret>, Vec<EnvReference>) {
        let secrets = self.extracted.into_values().collect();
        let env_references =
            self.env_refs.into_iter().map(|(name, has_default)| EnvReference { name, has_default }).collect();
        (self.needs, secrets, env_references)
    }
}

#[derive(Clone, Debug)]
struct CredentialSpan {
    range: Range<usize>,
    label: String,
}

fn bare_flag(arg: &str) -> Option<&str> {
    let name = arg.trim_start_matches('-');
    (name.len() < arg.len() && !name.is_empty() && !name.contains(['=', ':', ' '])).then_some(name)
}

fn is_pure_env_ref(value: &str) -> bool {
    let parts = parse_text_parts(value, false);
    if parts.iter().all(Value::is_string) {
        return false;
    }
    // Pure reference if every part is an env ref without a literal default, or punctuation.
    parts.iter().all(|part| match part.as_str() {
        Some(text) => !text.chars().any(char::is_alphanumeric),
        None => part.pointer("/environment").and_then(Value::as_object).is_some_and(|env| !env.contains_key("default")),
    })
}

fn trim_scheme_span(text: &str, range: Range<usize>, label: &str) -> Option<CredentialSpan> {
    let raw = text.get(range.clone())?;
    let trimmed_start = range.start + (raw.len() - raw.trim_start().len());
    let trimmed_end = range.start + raw.trim_end().len();
    let trimmed = text.get(trimmed_start..trimmed_end)?;
    let start = auth_scheme_prefix(trimmed).map_or(trimmed_start, |prefix| trimmed_start + prefix.len());
    let value = text.get(start..trimmed_end)?;
    if value.is_empty()
        || is_kept_secret_placeholder(value)
        || is_pure_env_ref(value)
        || matches!(value, "true" | "false")
    {
        return None;
    }
    Some(CredentialSpan { range: start..trimmed_end, label: label.to_owned() })
}

fn url_password_span(text: &str) -> Option<CredentialSpan> {
    let scheme_end = text.find("://")? + 3;
    let rest = text.get(scheme_end..)?;
    let authority = rest.split(['/', '?', '#', ' ', '"', '\'']).next()?;
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (user, _) = userinfo.split_once(':')?;
    let start = scheme_end + user.len() + 1;
    let end = scheme_end + userinfo.len();
    trim_scheme_span(text, start..end, "password")
}

fn query_credential_spans(text: &str) -> Vec<CredentialSpan> {
    let Some(q_pos) = text.find('?') else { return Vec::new() };
    let query_start = q_pos + 1;
    let query_end = text.get(query_start..).and_then(|rest| rest.find('#')).map_or(text.len(), |at| query_start + at);
    let mut out = Vec::new();
    let mut cursor = query_start;
    while cursor < query_end {
        let rest = text.get(cursor..query_end).unwrap_or_default();
        let seg_len = rest.find('&').unwrap_or(rest.len());
        let seg = rest.get(..seg_len).unwrap_or_default();
        if let Some(eq) = seg.find('=') {
            let name = seg.get(..eq).unwrap_or_default();
            if is_credential(name)
                && let Some(span) = trim_scheme_span(text, cursor + eq + 1..cursor + seg_len, name)
            {
                out.push(span);
            }
        }
        cursor += seg_len + 1;
    }
    out
}

fn argument_credential_spans(word: &str, prev_flag: Option<&str>, index: usize) -> Vec<CredentialSpan> {
    let whole = 0..word.len();
    // 1. Value following a credential flag (e.g. `--token VALUE`, `--api-key VALUE`).
    if !word.starts_with('-')
        && let Some(flag) = prev_flag
        && (is_credential(flag) || flag.eq_ignore_ascii_case("auth"))
        && let Some(span) = trim_scheme_span(word, whole.clone(), flag)
    {
        return vec![span];
    }
    // 2. Standalone `Bearer <token>` / `Basic <token>` argument (single token after scheme).
    if let Some(prefix) = auth_scheme_prefix(word) {
        let rest = word.get(prefix.len()..).unwrap_or_default();
        if !rest.is_empty()
            && !rest.contains(' ')
            && let Some(span) = trim_scheme_span(word, prefix.len()..word.len(), prev_flag.unwrap_or("auth"))
        {
            return vec![span];
        }
    }
    // 3. Header flag value (`-H "Authorization: Bearer TOKEN"` or `--header "X-Api-Key: TOKEN"`).
    if let Some(flag) = prev_flag
        && matches!(flag, "H" | "header" | "headers")
        && let Some(colon) = word.find(':')
    {
        let header_name = word.get(..colon).unwrap_or_default().trim();
        if (is_credential(header_name) || word.get(colon + 1..).and_then(|v| auth_scheme_prefix(v.trim())).is_some())
            && let Some(span) = trim_scheme_span(word, colon + 1..word.len(), header_name)
        {
            return vec![span];
        }
    }
    let mut found = Vec::new();
    // 4. Shell command line (`-c "API_KEY=val cmd --token secret"`): scan space-separated tokens.
    if prev_flag == Some("c") && word.contains(' ') {
        found.extend(shell_line_credential_spans(word));
    } else if let Some(eq) = word.find('=') {
        // 5. Inline `--flag=VALUE` or `ENV_NAME=VALUE` or `--header=Name: VALUE`.
        let lhs = word.get(..eq).unwrap_or_default();
        let name = lhs.trim_start_matches('-');
        if matches!(name, "H" | "header" | "headers") {
            let rhs = word.get(eq + 1..).unwrap_or_default();
            if let Some(colon) = rhs.find(':') {
                let header_name = rhs.get(..colon).unwrap_or_default().trim();
                if is_credential(header_name)
                    && let Some(span) = trim_scheme_span(word, eq + 1 + colon + 1..word.len(), header_name)
                {
                    return vec![span];
                }
            }
        } else if (is_credential(name) || name.eq_ignore_ascii_case("auth"))
            && let Some(span) = trim_scheme_span(word, eq + 1..word.len(), name)
        {
            return vec![span];
        }
    }
    // 6. Embedded URL credentials (`https://user:pass@host?api_key=val`).
    if let Some(span) = url_password_span(word) {
        found.push(span);
    }
    found.extend(query_credential_spans(word));
    // 7. Bare issued API key prefixes (`sk-proj-...`, `ghp_...`, `xoxb-...`, etc.) anywhere in an arg.
    let mut start = 0_usize;
    let is_token_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    for run in word.split(|c: char| !is_token_char(c)) {
        let end = start + run.len();
        if is_issued(run) {
            found.push(CredentialSpan { range: start..end, label: format!("argument {index}") });
        }
        start = end + word.get(end..).and_then(|rest| rest.chars().next()).map_or(0, char::len_utf8);
    }
    found
}

fn shell_line_credential_spans(line: &str) -> Vec<CredentialSpan> {
    let mut tokens: Vec<(Range<usize>, &str)> = Vec::new();
    let mut at = 0_usize;
    while at < line.len() {
        let rest = line.get(at..).unwrap_or_default();
        let ws = rest.len() - rest.trim_start().len();
        at += ws;
        if at >= line.len() {
            break;
        }
        let start = at;
        let first = line.get(at..).and_then(|s| s.chars().next());
        if let Some(quote @ ('\'' | '"')) = first {
            at += 1;
            let inner_start = at;
            let end = line.get(at..).and_then(|s| s.find(quote)).map_or(line.len(), |off| at + off);
            tokens.push((inner_start..end, line.get(inner_start..end).unwrap_or_default()));
            at = (end + 1).min(line.len());
        } else {
            let end = line
                .get(at..)
                .and_then(|s| s.find(|c: char| c.is_whitespace() || c == ';'))
                .map_or(line.len(), |off| at + off);
            tokens.push((start..end, line.get(start..end).unwrap_or_default()));
            at = end;
            if line.get(at..).is_some_and(|s| s.starts_with(';')) {
                at += 1;
            }
        }
    }
    let mut found = Vec::new();
    for (idx, (range, tok)) in tokens.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|p| tokens.get(p)).and_then(|(_, s)| bare_flag(s));
        for mut span in argument_credential_spans(tok, prev, idx) {
            span.range.start += range.start;
            span.range.end += range.start;
            found.push(span);
        }
    }
    found
}
