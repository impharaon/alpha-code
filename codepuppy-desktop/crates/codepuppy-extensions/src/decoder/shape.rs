//! The shapes below a package definition's fixed fields: `validatePluginStructure` of the kernel
//! (`packages/codepuppy-kernel/src/plugin-package.ts`), check for check and in its order, because
//! an unknown field is reported only when the checks before it passed.
//!
//! Lengths count UTF-16 units, as JavaScript does.

// Address forms only; `core` has no sockets.
use core::net::Ipv6Addr;
use std::collections::{BTreeMap, BTreeSet};

use serde::de::{DeserializeOwned, IntoDeserializer, value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::host::is_web_host;
use crate::package_validator::check_kernel_path;

pub(super) type Object = Map<String, Value>;

/// An object that carries a field its shape does not name.
pub(super) struct UnknownField<'a> {
    object: &'a Object,
    key: &'a str,
}

impl UnknownField<'_> {
    /// JSON pointer of the field below `value`.
    pub(super) fn locate(&self, value: &Value) -> Option<String> {
        match value {
            Value::Object(object) if std::ptr::eq(object, self.object) => Some(format!("/{}", pointer(self.key))),
            Value::Object(object) => object
                .iter()
                .find_map(|(key, value)| self.locate(value).map(|found| format!("/{}{found}", pointer(key)))),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .find_map(|(index, value)| self.locate(value).map(|found| format!("/{index}{found}"))),
            _ => None,
        }
    }
}

type Shape<'a> = Result<bool, UnknownField<'a>>;

/// Escapes one JSON pointer segment.
pub(super) fn pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn keys<'a>(object: &'a Object, allowed: &[&str]) -> Shape<'a> {
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(UnknownField { object, key }),
        None => Ok(true),
    }
}

fn every<'a, T>(items: impl IntoIterator<Item = T>, check: impl Fn(T) -> Shape<'a>) -> Shape<'a> {
    for item in items {
        if !check(item)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn optional<'a>(value: Option<&'a Value>, check: impl Fn(&'a Value) -> Shape<'a>) -> Shape<'a> {
    value.map_or(Ok(true), check)
}

fn required<'a>(value: Option<&'a Value>, check: impl Fn(&'a Value) -> Shape<'a>) -> Shape<'a> {
    value.map_or(Ok(false), check)
}

fn object(value: Option<&Value>) -> Option<&Object> {
    value.and_then(Value::as_object)
}

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

pub(super) fn optional_string(value: Option<&Value>) -> bool {
    value.is_none_or(Value::is_string)
}

fn flag(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_boolean)
}

fn optional_flag(value: Option<&Value>) -> bool {
    value.is_none_or(Value::is_boolean)
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

/// `Number.isSafeInteger`, however the number is written.
pub(crate) fn integer(value: Option<&Value>) -> Option<i64> {
    let number = number(value)?;
    // 2^53 - 1; the value is whole and in range, so the conversion is exact.
    #[allow(clippy::cast_possible_truncation)]
    (number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0).then_some(number as i64)
}

fn integer_in(value: Option<&Value>, min: i64, max: i64) -> bool {
    integer(value).is_some_and(|number| (min..=max).contains(&number))
}

fn natural(value: Option<&Value>) -> bool {
    integer(value).is_some_and(|number| number >= 0)
}

fn positive(value: Option<&Value>) -> bool {
    integer(value).is_some_and(|number| number > 0)
}

fn one_of(value: Option<&Value>, allowed: &[&str]) -> bool {
    string(value).is_some_and(|value| allowed.contains(&value))
}

/// A plugin ecosystem whose own syntax a package keeps.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Ecosystem {
    Claude,
    Codex,
    Opencode,
}

/// Whether `value` is the name of one of the unit variants of `T`.
pub(super) fn names<T: DeserializeOwned>(value: Option<&Value>) -> bool {
    string(value).is_some_and(|name| {
        let name: value::StrDeserializer<'_, value::Error> = name.into_deserializer();
        T::deserialize(name).is_ok()
    })
}

fn strings(value: Option<&Value>) -> bool {
    value.and_then(Value::as_array).is_some_and(|items| items.iter().all(Value::is_string))
}

pub(super) fn units(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Between one and `max` characters.
pub(super) fn bounded(value: Option<&Value>, max: usize) -> bool {
    string(value).is_some_and(|value| !value.is_empty() && units(value) <= max)
}

/// `first` then up to `max - 1` of `rest`, over ASCII bytes.
pub(super) fn token(value: &str, max: usize, first: fn(u8) -> bool, rest: fn(u8) -> bool) -> bool {
    let bytes = value.as_bytes();
    bytes.len() <= max && bytes.split_first().is_some_and(|(head, tail)| first(*head) && tail.iter().copied().all(rest))
}

const fn lower(byte: u8) -> bool {
    byte.is_ascii_lowercase()
}

const fn lower_or_digit(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}

const fn kebab(byte: u8) -> bool {
    lower_or_digit(byte) || byte == b'-'
}

/// A path inside the package, as the kernel accepts it.
pub(super) fn relative(value: Option<&Value>) -> bool {
    string(value).is_some_and(|path| check_kernel_path(path).is_ok())
}

pub(super) fn digest(value: Option<&Value>) -> bool {
    string(value).and_then(|value| value.strip_prefix("sha256:")).is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    })
}

pub(super) fn executable_name(value: &str) -> bool {
    token(value, 63, lower, kebab)
}

fn unique<T: Ord>(items: impl IntoIterator<Item = T>) -> bool {
    let mut seen = BTreeSet::new();
    items.into_iter().all(|item| seen.insert(item))
}

// ── tree and link ────────────────────────────────────────────────────────────────────────

fn mode(value: Option<&Value>) -> bool {
    integer_in(value, 0, 0o7777)
}

pub(super) fn tree(value: &Value) -> Shape<'_> {
    let Some(items) = value.as_array() else { return Ok(false) };
    let mut nodes: BTreeMap<&str, bool> = BTreeMap::new();
    for item in items {
        let Some(node) = item.as_object() else { return Ok(false) };
        let Some(path) = string(node.get("path")).filter(|path| check_kernel_path(path).is_ok()) else {
            return Ok(false);
        };
        if nodes.contains_key(path) {
            return Ok(false);
        }
        let kind = string(node.get("kind"));
        let valid = match kind {
            Some("symlink") => {
                keys(node, &["kind", "path", "target"])?
                    && string(node.get("target")).is_some_and(|target| !target.contains('\0'))
            }
            _ if !mode(node.get("mode")) => false,
            Some("directory") => keys(node, &["kind", "path", "mode"])?,
            Some("file") => {
                keys(node, &["kind", "path", "mode", "bytes", "digest"])?
                    && natural(node.get("bytes"))
                    && digest(node.get("digest"))
            }
            _ => false,
        };
        if !valid {
            return Ok(false);
        }
        nodes.insert(path, kind == Some("directory"));
    }
    // A link or file cannot be an ancestor of another node, whatever the order.
    Ok(nodes.keys().all(|path| path.match_indices('/').all(|(at, _)| nodes.get(&path[..at]).is_none_or(|is| *is))))
}

fn linked_node(value: &Value) -> Shape<'_> {
    let Some(node) = value.as_object() else { return Ok(false) };
    if !relative(node.get("path")) || !mode(node.get("mode")) {
        return Ok(false);
    }
    match string(node.get("kind")) {
        Some("symlink") => Ok(keys(node, &["kind", "path", "mode", "target"])?
            && string(node.get("target")).is_some_and(|target| !target.contains('\0'))),
        Some("directory" | "file") => keys(node, &["kind", "path", "mode"]),
        _ => Ok(false),
    }
}

pub(super) fn link(value: &Value) -> Shape<'_> {
    let Some(link) = value.as_object() else { return Ok(false) };
    if !(keys(link, &["bindingId", "topLevel"])? && digest(link.get("bindingId"))) {
        return Ok(false);
    }
    let Some(nodes) = link.get("topLevel").and_then(Value::as_array) else { return Ok(false) };
    let path = |node: &Value| string(node.get("path")).map(str::to_owned);
    Ok(every(nodes, |node| Ok(linked_node(node)? && path(node).is_some_and(|path| !path.contains('/'))))?
        && unique(nodes.iter().map(path)))
}

// ── settings ─────────────────────────────────────────────────────────────────────────────

pub(super) fn option(value: &Value) -> Shape<'_> {
    let Some(option) = value.as_object() else { return Ok(false) };
    if !(keys(option, &["type", "title", "description", "required", "sensitive", "default"])?
        && one_of(option.get("type"), &["string", "number", "boolean"])
        && string(option.get("title")).is_some()
        && string(option.get("description")).is_some()
        && flag(option.get("required"))
        && flag(option.get("sensitive")))
    {
        return Ok(false);
    }
    let Some(default) = option.get("default") else { return Ok(true) };
    let same_type = match string(option.get("type")) {
        Some("string") => default.is_string(),
        Some("number") => default.is_number(),
        _ => default.is_boolean(),
    };
    let sensitive = option.get("sensitive") == Some(&Value::Bool(true));
    Ok(same_type
        || match default.as_object() {
            Some(reference) if sensitive => keys(reference, &["secret"])? && string(reference.get("secret")).is_some(),
            _ => false,
        })
}

// ── texts ────────────────────────────────────────────────────────────────────────────────

const BINDINGS: [&str; 8] = [
    "pluginRoot",
    "skillDir",
    "projectDir",
    "pluginData",
    "bundledNode",
    "bundledOfficePython",
    "appResources",
    "firstPartyCacheRoot",
];

fn text(value: &Value) -> Shape<'_> {
    let Some(parts) = value.as_array() else { return Ok(false) };
    every(parts, |part| {
        if part.is_string() {
            return Ok(true);
        }
        let Some(part) = part.as_object() else { return Ok(false) };
        if part.contains_key("binding") {
            return Ok(keys(part, &["binding"])? && one_of(part.get("binding"), &BINDINGS));
        }
        for name in ["secret", "option", "executable"] {
            if part.contains_key(name) {
                return Ok(keys(part, &[name])? && string(part.get(name)).is_some());
            }
        }
        if !keys(part, &["environment"])? {
            return Ok(false);
        }
        let Some(environment) = object(part.get("environment")) else { return Ok(false) };
        Ok(keys(environment, &["name", "default"])?
            && string(environment.get("name")).is_some()
            && optional(environment.get("default"), text)?)
    })
}

fn text_map(value: &Value) -> Shape<'_> {
    value.as_object().map_or(Ok(false), |texts| every(texts.values(), text))
}

fn texts(value: &Value) -> Shape<'_> {
    value.as_array().map_or(Ok(false), |items| every(items, text))
}

/// A text that is exactly `literal`.
fn is_literal(value: Option<&Value>, literal: &str) -> bool {
    value.and_then(Value::as_array).is_some_and(|parts| parts.len() == 1 && parts[0].as_str() == Some(literal))
}

// ── entries ──────────────────────────────────────────────────────────────────────────────

fn all_strings(value: &Object) -> bool {
    value.values().all(Value::is_string)
}

fn model_hint(value: &Value) -> Shape<'_> {
    let Some(model) = value.as_object() else { return Ok(false) };
    let fields: &[&str] = if model.contains_key("alias") { &["alias"] } else { &["providerID", "modelID"] };
    Ok(keys(model, fields)? && fields.iter().all(|field| string(model.get(*field)).is_some()))
}

fn tool_rules(value: &Value) -> Shape<'_> {
    let Some(rules) = value.as_array() else { return Ok(false) };
    every(rules, |rule| {
        let Some(rule) = rule.as_object() else { return Ok(false) };
        Ok(keys(rule, &["tool", "pattern"])?
            && string(rule.get("tool")).is_some()
            && optional_string(rule.get("pattern")))
    })
}

fn invocation(value: &Value) -> Shape<'_> {
    let Some(value) = value.as_object() else { return Ok(false) };
    let fields = [
        "argumentHint",
        "model",
        "agent",
        "fork",
        "userInvocable",
        "implicitInvocation",
        "allowedTools",
        "deniedTools",
        "availableTools",
        "arguments",
        "argumentSyntax",
        "effort",
        "paths",
        "preloadSkills",
        "memory",
        "maxTurns",
        "background",
    ];
    let optional_one_of =
        |field: &str, allowed: &[&str]| value.get(field).is_none_or(|_| one_of(value.get(field), allowed));
    Ok(keys(value, &fields)?
        && optional_string(value.get("argumentHint"))
        && optional_string(value.get("agent"))
        && optional(value.get("model"), model_hint)?
        && flag(value.get("fork"))
        && flag(value.get("userInvocable"))
        && flag(value.get("implicitInvocation"))
        && required(value.get("allowedTools"), tool_rules)?
        && required(value.get("deniedTools"), tool_rules)?
        && strings(value.get("arguments"))
        && (names::<Ecosystem>(value.get("argumentSyntax")) || one_of(value.get("argumentSyntax"), &["literal"]))
        && strings(value.get("paths"))
        && strings(value.get("preloadSkills"))
        && optional_one_of("effort", &["low", "medium", "high", "xhigh", "max"])
        && optional_one_of("memory", &["user", "project", "local"])
        && value.get("maxTurns").is_none_or(|_| positive(value.get("maxTurns")))
        && optional_flag(value.get("background"))
        && optional(value.get("availableTools"), tool_rules)?)
}

/// `entry` with the fields every kind has and `own`.
fn entry_keys<'a>(entry: &'a Object, own: &[&str]) -> Shape<'a> {
    let mut allowed = vec!["id", "kind", "sourcePath", "sourceName", "display"];
    allowed.extend(own);
    keys(entry, &allowed)
}

pub(super) fn entry(value: &Value) -> Shape<'_> {
    let Some(entry) = value.as_object() else { return Ok(false) };
    if string(entry.get("id")).is_none()
        || !relative(entry.get("sourcePath"))
        || string(entry.get("sourceName")).is_none()
    {
        return Ok(false);
    }
    let kind = string(entry.get("kind")).unwrap_or_default();
    if kind != "skill"
        && !optional(entry.get("display"), |display| {
            let Some(display) = display.as_object() else { return Ok(false) };
            Ok(keys(display, &["displayName", "shortDescription"])? && all_strings(display))
        })?
    {
        return Ok(false);
    }
    match kind {
        "cloud" => Ok(entry_keys(entry, &["behavior"])? && required(entry.get("behavior"), cloud_behavior)?),
        // Any JSON is a valid `options`.
        "opencode-plugin" => {
            Ok(entry_keys(entry, &["target", "options"])? && required(entry.get("target"), plugin_target)?)
        }
        "skill" => skill(entry),
        "command" | "agent" => Ok(required(entry.get("instruction"), text)?
            && required(entry.get("invocation"), invocation)?
            && entry_keys(entry, &["instruction", "invocation"])?),
        "mcp" => connector(entry),
        "output-style" => Ok(entry_keys(entry, &["instruction", "description", "keepCodingInstructions"])?
            && required(entry.get("instruction"), text)?
            && optional_string(entry.get("description"))
            && flag(entry.get("keepCodingInstructions"))),
        "monitor" => monitor(entry),
        "lsp" => Ok(entry_keys(entry, &["server"])? && required(entry.get("server"), language_server)?),
        "hook" => Ok(entry_keys(entry, &["hook"])? && required(entry.get("hook"), hook)?),
        _ => Ok(false),
    }
}

fn skill(entry: &Object) -> Shape<'_> {
    if !(required(entry.get("instruction"), text)? && required(entry.get("invocation"), invocation)?) {
        return Ok(false);
    }
    let own = ["directory", "instruction", "invocation", "dependencies", "mcpDependencies"];
    let Some(directory) = string(entry.get("directory")) else { return entry_keys(entry, &own).map(|_| false) };
    let manifest = if directory.is_empty() { String::from("SKILL.md") } else { format!("{directory}/SKILL.md") };
    if !(entry_keys(entry, &own)?
        && (directory.is_empty() || check_kernel_path(directory).is_ok())
        && string(entry.get("sourcePath")) == Some(manifest.as_str()))
    {
        return Ok(false);
    }
    let Some(display) = object(entry.get("display")) else { return Ok(false) };
    let shown = ["displayName", "shortDescription", "iconSmall", "iconLarge", "brandColor", "defaultPrompt"];
    if !(keys(display, &shown)?
        && all_strings(display)
        && ["iconSmall", "iconLarge"].iter().all(|icon| display.get(*icon).is_none_or(|icon| relative(Some(icon)))))
    {
        return Ok(false);
    }
    let Some(dependencies) = entry.get("dependencies").and_then(Value::as_array) else { return Ok(false) };
    Ok(every(dependencies, |dependency| {
        let Some(dependency) = dependency.as_object() else { return Ok(false) };
        let transport = dependency.get("transport");
        Ok(keys(dependency, &["type", "value", "description", "transport", "url"])?
            && one_of(dependency.get("type"), &["mcp"])
            && string(dependency.get("value")).is_some()
            && optional_string(dependency.get("description"))
            && transport.is_none_or(|_| one_of(transport, &["stdio", "http", "sse"]))
            && optional(dependency.get("url"), text)?)
    })? && strings(entry.get("mcpDependencies")))
}

fn monitor(entry: &Object) -> Shape<'_> {
    if !(entry_keys(entry, &["command", "description", "when"])?
        && required(entry.get("command"), text)?
        && string(entry.get("description")).is_some())
    {
        return Ok(false);
    }
    let Some(when) = object(entry.get("when")) else { return Ok(false) };
    match string(when.get("kind")) {
        Some("always") => keys(when, &["kind"]),
        Some("skill") => Ok(keys(when, &["kind", "sourceName"])? && string(when.get("sourceName")).is_some()),
        _ => Ok(false),
    }
}

fn hook(value: &Value) -> Shape<'_> {
    let Some(hook) = value.as_object() else { return Ok(false) };
    let fields = [
        "event",
        "matcher",
        "if",
        "type",
        "command",
        "args",
        "prompt",
        "model",
        "continueOnBlock",
        "timeoutSeconds",
        "async",
        "asyncRewake",
        "onFailure",
        "order",
        "scope",
    ];
    if !(keys(hook, &fields)?
        && string(hook.get("event")).is_some()
        && optional_string(hook.get("matcher"))
        && optional_string(hook.get("if"))
        && number(hook.get("timeoutSeconds")).is_some_and(|seconds| seconds > 0.0)
        && one_of(hook.get("onFailure"), &["continue", "block"])
        && natural(hook.get("order")))
    {
        return Ok(false);
    }
    let Some(scope) = object(hook.get("scope")) else { return Ok(false) };
    let scoped = match string(scope.get("kind")) {
        Some("package") => keys(scope, &["kind"])?,
        Some("skill" | "agent") => keys(scope, &["kind", "entryId"])? && string(scope.get("entryId")).is_some(),
        _ => false,
    };
    let absent = |fields: &[&str]| fields.iter().all(|field| !hook.contains_key(*field));
    Ok(scoped
        && match string(hook.get("type")) {
            Some("command") => {
                required(hook.get("command"), text)?
                    && optional(hook.get("args"), texts)?
                    && flag(hook.get("async"))
                    && flag(hook.get("asyncRewake"))
                    && absent(&["prompt", "model", "continueOnBlock"])
            }
            Some("prompt") => {
                required(hook.get("prompt"), text)?
                    && optional(hook.get("model"), model_hint)?
                    && flag(hook.get("continueOnBlock"))
                    && absent(&["command", "args", "async", "asyncRewake"])
            }
            _ => false,
        })
}

fn language_server(value: &Value) -> Shape<'_> {
    let Some(server) = value.as_object() else { return Ok(false) };
    let fields = [
        "command",
        "args",
        "extensionToLanguage",
        "transport",
        "env",
        "initializationOptions",
        "settings",
        "workspaceFolder",
        "startupTimeout",
        "shutdownTimeout",
        "requestTimeout",
        "restartOnCrash",
        "maxRestarts",
        "diagnostics",
    ];
    let bindings = |field: &str| {
        optional(server.get(field), |settings| {
            let Some(settings) = settings.as_object() else { return Ok(false) };
            if !(keys(settings, &["value", "bindings"])? && settings.contains_key("value")) {
                return Ok(false);
            }
            let Some(bindings) = object(settings.get("bindings")) else { return Ok(false) };
            every(bindings, |(pointer, binding)| Ok(pointer.starts_with('/') && text(binding)?))
        })
    };
    let languages = object(server.get("extensionToLanguage"));
    let timeout = |field: &str| server.get(field).is_none_or(|_| positive(server.get(field)));
    Ok(keys(server, &fields)?
        && required(server.get("command"), text)?
        && server.get("command").and_then(Value::as_array).is_some_and(|command| !command.is_empty())
        && required(server.get("args"), texts)?
        && languages.is_some_and(|languages| {
            !languages.is_empty()
                && languages.iter().all(|(extension, language)| {
                    extension.len() > 1
                        && extension.starts_with('.')
                        && language.as_str().is_some_and(|language| !language.is_empty())
                })
        })
        && one_of(server.get("transport"), &["stdio", "socket"])
        && required(server.get("env"), text_map)?
        && bindings("initializationOptions")?
        && bindings("settings")?
        && optional(server.get("workspaceFolder"), text)?
        && timeout("startupTimeout")
        && timeout("shutdownTimeout")
        && timeout("requestTimeout")
        && flag(server.get("restartOnCrash"))
        && server.get("maxRestarts").is_none_or(|_| natural(server.get("maxRestarts")))
        && flag(server.get("diagnostics")))
}

fn plugin_target(value: &Value) -> Shape<'_> {
    let Some(target) = value.as_object() else { return Ok(false) };
    match string(target.get("kind")) {
        Some("file") => Ok(keys(target, &["kind", "entry"])? && relative(target.get("entry"))),
        Some("npm") => Ok(keys(target, &["kind", "package", "version", "integrity"])?
            && string(target.get("package")).is_some_and(|package| !package.is_empty())
            && string(target.get("version")).is_some_and(exact_version)
            && string(target.get("integrity")).is_some_and(sha512_integrity)),
        _ => Ok(false),
    }
}

/// One exact semantic version, never a range.
fn exact_version(version: &str) -> bool {
    let identifier =
        |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    let numeric = |part: &str| {
        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) && (part == "0" || !part.starts_with('0'))
    };
    let (rest, build) = version.split_once('+').map_or((version, None), |(rest, build)| (rest, Some(build)));
    let (core, pre) = rest.split_once('-').map_or((rest, None), |(core, pre)| (core, Some(pre)));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    core.split('.').count() == 3
        && core.split('.').all(numeric)
        && pre.is_none_or(|pre| pre.split('.').all(|part| identifier(part) && (!digits(part) || numeric(part))))
        && build.is_none_or(|build| build.split('.').all(identifier))
}

fn sha512_integrity(value: &str) -> bool {
    value.strip_prefix("sha512-").and_then(|value| value.strip_suffix("==")).is_some_and(|value| {
        value.len() == 86 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
    })
}

// ── connectors ───────────────────────────────────────────────────────────────────────────

const CONNECTOR_FIELDS: [&str; 3] = ["defaultEnabled", "declaredTools", "localApp"];

fn connector(entry: &Object) -> Shape<'_> {
    if !(optional_flag(entry.get("defaultEnabled"))
        && optional(entry.get("localApp"), local_app)?
        && optional(entry.get("declaredTools"), declared_tools)?
        && optional(entry.get("timeouts"), timeouts)?
        && optional(entry.get("forwardEnvironment"), forwarded)?
        && entry.get("timeoutMs").is_none_or(|_| natural(entry.get("timeoutMs"))))
    {
        return Ok(false);
    }
    let transport = string(entry.get("transport"));
    let own: &[&str] = if transport == Some("stdio") {
        &[
            "transport",
            "officialRecipe",
            "command",
            "environment",
            "cwd",
            "timeoutMs",
            "floatingVersion",
            "forwardEnvironment",
            "timeouts",
            "loopbackPorts",
            "setup",
            "appEndpoints",
            "container",
        ]
    } else {
        &["transport", "officialRecipe", "url", "headers", "timeoutMs", "oauth", "timeouts"]
    };
    let own: Vec<&str> = CONNECTOR_FIELDS.iter().chain(own).copied().collect();
    if !entry_keys(entry, &own)? {
        return Ok(false);
    }
    if transport != Some("stdio") {
        return Ok(matches!(transport, Some("http" | "sse"))
            && required(entry.get("url"), text)?
            && required(entry.get("headers"), text_map)?
            && optional(entry.get("oauth"), login)?
            && official_recipe(entry)?);
    }
    let Some(command) = entry.get("command").and_then(Value::as_array) else { return Ok(false) };
    Ok(every(command, text)?
        && required(entry.get("environment"), text_map)?
        && optional(entry.get("cwd"), text)?
        && optional(entry.get("floatingVersion"), |floating| {
            let Some(floating) = floating.as_object() else { return Ok(false) };
            let last = i64::try_from(command.len()).unwrap_or(i64::MAX).saturating_sub(1);
            Ok(keys(floating, &["commandIndex", "token"])?
                && integer_in(floating.get("commandIndex"), 0, last)
                && string(floating.get("token")).is_some())
        })?
        && entry.get("loopbackPorts").is_none_or(|ports| {
            ports.as_array().is_some_and(|ports| {
                !ports.is_empty()
                    && ports.iter().all(|port| integer_in(Some(port), 1, 65_535))
                    && unique(ports.iter().map(|port| integer(Some(port))))
            })
        })
        && optional(entry.get("setup"), connector_setup)?
        && optional(entry.get("appEndpoints"), connector_app)?
        && optional(entry.get("container"), |container| container_entry(entry, container, command))?
        && official_recipe(entry)?)
}

fn local_app(value: &Value) -> Shape<'_> {
    let Some(app) = value.as_object() else { return Ok(false) };
    Ok(keys(app, &["name", "bundleId"])?
        && string(app.get("name")).is_some_and(|name| !name.is_empty())
        && optional_string(app.get("bundleId")))
}

fn declared_tools(value: &Value) -> Shape<'_> {
    let Some(tools) = value.as_array() else { return Ok(false) };
    Ok(every(tools, |tool| {
        let Some(tool) = tool.as_object() else { return Ok(false) };
        Ok(keys(tool, &["name", "title", "description", "readOnlyHint", "destructiveHint"])?
            && string(tool.get("name")).is_some_and(|name| !name.is_empty())
            && optional_string(tool.get("title"))
            && optional_string(tool.get("description"))
            && optional_flag(tool.get("readOnlyHint"))
            && optional_flag(tool.get("destructiveHint")))
    })? && unique(tools.iter().map(|tool| string(tool.get("name")))))
}

fn timeouts(value: &Value) -> Shape<'_> {
    let Some(value) = value.as_object() else { return Ok(false) };
    Ok(keys(value, &["startupMs", "catalogMs", "executionMs"])?
        && value.values().all(|time| time.as_f64().is_some_and(|time| time >= 0.0)))
}

fn forwarded(value: &Value) -> Shape<'_> {
    let Some(names) = value.as_array() else { return Ok(false) };
    every(names, |item| {
        let Some(item) = item.as_object() else { return Ok(false) };
        Ok(keys(item, &["name", "source"])?
            && string(item.get("name")).is_some()
            && one_of(item.get("source"), &["local", "remote"]))
    })
}

fn login(value: &Value) -> Shape<'_> {
    if value == &Value::Bool(false) {
        return Ok(true);
    }
    let Some(need) = value.as_object() else { return Ok(false) };
    let named = |fields: &[&str]| fields.iter().all(|field| string(need.get(*field)).is_some());
    Ok(keys(need, &["id", "componentId", "kind", "required", "serviceId", "serverUrl", "oauth"])?
        && one_of(need.get("kind"), &["mcp-oauth"])
        && named(&["id", "componentId", "serviceId", "serverUrl"])
        && flag(need.get("required"))
        && optional(need.get("oauth"), |client| {
            let Some(client) = client.as_object() else { return Ok(false) };
            let fields = ["clientId", "clientSecret", "scopes", "resource", "authorizationServerUrl", "redirectUri"];
            Ok(keys(client, &fields)?
                && optional_string(client.get("clientId"))
                && optional(client.get("clientSecret"), text)?
                && client.get("scopes").is_none_or(|_| strings(client.get("scopes")))
                && optional_string(client.get("resource"))
                && optional_string(client.get("authorizationServerUrl"))
                && client.get("redirectUri").is_none_or(|uri| uri.as_str().is_some_and(is_web_address)))
        })?)
}

/// An `http` or `https` address without a user name or password, as `new URL` reads it.
pub(crate) fn is_web_address(value: &str) -> bool {
    if value.chars().any(char::is_control) {
        return false;
    }
    let value = value.trim_matches(' ');
    let Some((scheme, rest)) = value.split_once(':') else { return false };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let rest = rest.trim_start_matches(['/', '\\']);
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let (user, place) = authority.rsplit_once('@').unwrap_or(("", authority));
    let (host, port) = match place.strip_prefix('[') {
        Some(address) => match address.split_once(']') {
            Some((address, port)) if address.parse::<Ipv6Addr>().is_ok() => ("", port),
            _ => return false,
        },
        None => place.find(':').map_or((place, ""), |at| place.split_at(at)),
    };
    let port = port.strip_prefix(':').map_or(port.is_empty(), |port| {
        port.is_empty() || port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok()
    });
    matches!(user, "" | ":") && port && (place.starts_with('[') || is_web_host(host))
}

/// What JavaScript's `\s` and `trim` call white space.
fn js_space(character: char) -> bool {
    character == '\u{feff}' || character.is_whitespace() && character != '\u{85}'
}

/// One line of text: not blank, at most `limit` characters, no control characters.
fn plain_line(value: Option<&Value>, limit: usize) -> bool {
    string(value).is_some_and(|value| {
        !value.chars().all(js_space) && units(value) <= limit && !value.chars().any(|c| c < ' ' || c == '\u{7f}')
    })
}

fn connector_setup(value: &Value) -> Shape<'_> {
    let Some(setup) = value.as_object() else { return Ok(false) };
    Ok(keys(setup, &["app", "addon", "finalStep"])?
        && !setup.is_empty()
        && optional(setup.get("app"), |app| {
            let Some(app) = app.as_object() else { return Ok(false) };
            Ok(keys(app, &["name", "bundle", "brewCask"])?
                && plain_line(app.get("name"), 80)
                && string(app.get("bundle")).is_some_and(app_bundle)
                && string(app.get("brewCask")).is_some_and(|cask| {
                    token(cask, 100, lower_or_digit, |byte| {
                        lower_or_digit(byte) || matches!(byte, b'@' | b'.' | b'_' | b'+' | b'-')
                    })
                }))
        })?
        && optional(setup.get("addon"), |addon| {
            let Some(addon) = addon.as_object() else { return Ok(false) };
            Ok(keys(addon, &["command"])?
                && addon.get("command").and_then(Value::as_array).is_some_and(|command| {
                    (1..=64).contains(&command.len()) && command.iter().all(|word| plain_line(Some(word), 4096))
                }))
        })?
        && setup.get("finalStep").is_none_or(|step| plain_line(Some(step), 300)))
}

/// `<name>.app`, one path segment that does not start with a dot.
fn app_bundle(value: &str) -> bool {
    value.strip_suffix(".app").is_some_and(|name| {
        (1..=251).contains(&units(name))
            && !name.starts_with('.')
            && !name.chars().any(|character| matches!(character, '/' | '\\') || character < ' ')
    })
}

fn connector_app(value: &Value) -> Shape<'_> {
    let Some(app) = value.as_object() else { return Ok(false) };
    let label =
        |label: &str| !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    Ok(keys(app, &["bundleId"])?
        && string(app.get("bundleId"))
            .is_some_and(|id| id.len() <= 255 && id.contains('.') && id.split('.').all(label)))
}

/// A pinned image, `docker` and that image as the first two words, environment names a container
/// accepts, and none of the fields that describe a host process.
fn container_entry<'a>(entry: &'a Object, container: &'a Value, command: &[Value]) -> Shape<'a> {
    let Some(container) = container.as_object() else { return Ok(false) };
    if !keys(container, &["image"])? {
        return Ok(false);
    }
    let is_pinned = |image: &&str| image_name(image).is_some_and(|image| image.digest.is_some());
    let Some(image) = string(container.get("image")).filter(is_pinned) else { return Ok(false) };
    let host_only =
        ["loopbackPorts", "appEndpoints", "setup", "cwd", "floatingVersion", "forwardEnvironment", "officialRecipe"];
    Ok(is_literal(command.first(), "docker")
        && is_literal(command.get(1), image)
        && object(entry.get("environment")).is_some_and(|environment| {
            environment.keys().all(|name| {
                (1..=256).contains(&units(name)) && !name.chars().any(|c| c == '=' || js_space(c) || c < ' ')
            })
        })
        && host_only.iter().all(|field| !entry.contains_key(*field)))
}

/// What an OCI image reference names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ImageName<'a> {
    pub(crate) registry: &'a str,
    pub(crate) path: &'a str,
    pub(crate) tag: Option<&'a str>,
    /// `sha256:…`.
    pub(crate) digest: Option<&'a str>,
}

/// `parseImageReference`: the distribution reference grammar, with no other digest than a `sha256`.
pub(crate) fn image_name(reference: &str) -> Option<ImageName<'_>> {
    if units(reference) > 512 {
        return None;
    }
    let (name, pinned) = reference.split_once('@').map_or((reference, None), |(name, pinned)| (name, Some(pinned)));
    if pinned.is_some_and(|pinned| !digest(Some(&Value::String(pinned.to_owned())))) {
        return None;
    }
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let is_tag =
        |tag: &str| token(tag, 128, word, |byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'));
    let tagged = name.rsplit_once(':').filter(|(before, tag)| !before.is_empty() && is_tag(tag));
    let (name, tag) = tagged.map_or((name, None), |(before, tag)| (before, Some(tag)));
    let registry = name.split_once('/').filter(|(first, _)| first.contains(['.', ':']) || *first == "localhost");
    let (registry, path) = registry.unwrap_or(("docker.io", name));
    let is_one = registry.len() + path.len() <= 255 && path.split('/').all(image_component) && image_registry(registry);
    is_one.then_some(ImageName { registry, path, tag, digest: pinned })
}

impl ImageName<'_> {
    /// Its path in the registry. An image without an owner is one of Docker's own.
    pub(crate) fn repository(&self) -> String {
        let own = if self.registry == "docker.io" && !self.path.contains('/') { "library/" } else { "" };
        format!("{own}{}", self.path)
    }

    /// The same with the registry: every version of the image goes by it.
    pub(crate) fn whichever_version(&self) -> String {
        format!("{}/{}", self.registry, self.repository())
    }
}

/// `[a-z0-9]+` runs joined by `.`, `_`, `__` or dashes.
fn image_component(component: &str) -> bool {
    let bytes = component.as_bytes();
    let separators = component.split(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
    bytes.first().copied().is_some_and(lower_or_digit)
        && bytes.last().copied().is_some_and(lower_or_digit)
        && separators
            .filter(|separator| !separator.is_empty())
            .all(|separator| matches!(separator, "." | "_" | "__") || separator.bytes().all(|byte| byte == b'-'))
}

fn image_registry(registry: &str) -> bool {
    let (host, port) = registry.split_once(':').map_or((registry, None), |(host, port)| (host, Some(port)));
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    host.split('.').all(label) && port.is_none_or(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

/// The connectors this app vouches for by name are exactly the published ones.
fn official_recipe(entry: &Object) -> Shape<'_> {
    let Some(recipe) = entry.get("officialRecipe") else { return Ok(true) };
    let recipe = recipe.as_str().unwrap_or_default();
    if entry.contains_key("timeoutMs") || entry.contains_key("timeouts") {
        return Ok(false);
    }
    if string(entry.get("transport")) == Some("stdio") {
        let host_only =
            ["forwardEnvironment", "floatingVersion", "cwd", "loopbackPorts", "setup", "appEndpoints", "container"];
        let command = entry.get("command").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let plain = host_only.iter().all(|field| !entry.contains_key(*field))
            && object(entry.get("environment")).is_some_and(Map::is_empty);
        let place = |word: usize, binding: &str| {
            command.get(word).and_then(|word| word.pointer("/0/binding")).and_then(Value::as_str) == Some(binding)
        };
        let parts = |word: usize| command.get(word).and_then(Value::as_array).map_or(0, Vec::len);
        return Ok(plain
            && match recipe {
                "dbhub-readonly-v1" => {
                    let words = ["npx", "-y", "@bytebase/dbhub@1.5.0", "--transport", "stdio"];
                    command.len() == words.len()
                        && command.iter().zip(words).all(|(part, word)| is_literal(Some(part), word))
                }
                "dbhub-readonly-v2" => {
                    command.len() == 4
                        && parts(0) == 1
                        && place(0, "bundledNode")
                        && parts(1) == 2
                        && place(1, "pluginRoot")
                        && command[1][1].as_str() == Some("/dist/dbhub-stdio.mjs")
                        && is_literal(command.get(2), "--transport")
                        && is_literal(command.get(3), "stdio")
                }
                _ => false,
            });
    }
    let Some(headers) = object(entry.get("headers")) else { return Ok(false) };
    let authorization = headers.get("Authorization").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    Ok(recipe == "github-remote-v1"
        && is_literal(entry.get("url"), "https://api.githubcopilot.com/mcp/")
        && entry.get("oauth").is_none_or(|oauth| oauth == &Value::Bool(false))
        && headers.len() == 3
        && match authorization {
            [scheme, secret] => {
                scheme.as_str() == Some("Bearer ")
                    && secret.get("secret").and_then(Value::as_str) == Some("GITHUB_PERSONAL_ACCESS_TOKEN")
            }
            _ => false,
        }
        && is_literal(headers.get("X-MCP-Toolsets"), "repos")
        && is_literal(headers.get("X-MCP-Readonly"), "true"))
}

// ── cloud ────────────────────────────────────────────────────────────────────────────────

fn cloud_behavior(value: &Value) -> Shape<'_> {
    let Some(behavior) = value.as_object() else { return Ok(false) };
    let Some(pipeline) = string(behavior.get("pipelineKind")).filter(|kind| token(kind, 64, lower, kebab)) else {
        return Ok(false);
    };
    let upstream = behavior.get("upstreamData").and_then(Value::as_array);
    let described = upstream.is_some_and(|data| data.iter().all(|item| bounded(Some(item), 500)));
    if let Some(contract) = behavior.get("inputContract") {
        let fields = ["pipelineKind", "inputContract", "budgetDefaults", "budgetLimits", "tier", "upstreamData"];
        if !(keys(behavior, &fields)? && ["research", "code-review", "docs", "office-report"].contains(&pipeline)) {
            return Ok(false);
        }
        let Some(contract) = contract.as_array() else { return Ok(false) };
        let inputs = every(contract, |item| {
            let Some(item) = item.as_object() else { return Ok(false) };
            Ok(keys(item, &["field", "description", "required"])?
                && string(item.get("field")).is_some()
                && string(item.get("description")).is_some()
                && optional_flag(item.get("required")))
        })? && unique(contract.iter().map(|item| string(item.get("field"))));
        let (Some(defaults), Some(limits)) =
            (object(behavior.get("budgetDefaults")), object(behavior.get("budgetLimits")))
        else {
            return Ok(false);
        };
        let amounts = ["max_iter", "max_tokens", "max_wall_clock_sec"];
        return Ok(inputs
            && every([defaults, limits], |budget| {
                Ok(keys(budget, &amounts)? && amounts.iter().all(|amount| positive(budget.get(*amount))))
            })?
            && amounts.iter().all(|amount| integer(defaults.get(*amount)) <= integer(limits.get(*amount)))
            && string(behavior.get("tier")).is_some()
            && described);
    }
    if !keys(behavior, &["pipelineKind", "fields", "fixed", "holdUsd", "upstreamData"])? {
        return Ok(false);
    }
    let list = |field: &str| behavior.get(field).and_then(Value::as_array).filter(|items| items.len() <= 16);
    let (Some(fields), Some(fixed)) = (list("fields"), list("fixed")) else { return Ok(false) };
    Ok(every(fields, cloud_field)?
        && every(fixed, |item| {
            let Some(item) = item.as_object() else { return Ok(false) };
            Ok(keys(item, &["name", "value"])? && input_name(item.get("name")) && bounded(item.get("value"), 4096))
        })?
        && number(behavior.get("holdUsd")).is_some_and(|hold| hold >= 0.0)
        && upstream.is_some_and(|data| (1..=16).contains(&data.len()))
        && described
        && unique(fields.iter().chain(fixed).map(|item| string(item.get("name")))))
}

fn input_name(value: Option<&Value>) -> bool {
    string(value).is_some_and(|name| token(name, 64, lower, |byte| lower_or_digit(byte) || byte == b'_'))
}

fn cloud_field(value: &Value) -> Shape<'_> {
    let Some(field) = value.as_object() else { return Ok(false) };
    if !(input_name(field.get("name"))
        && flag(field.get("required"))
        && bounded(field.get("label"), 80)
        && field.get("help").is_none_or(|help| bounded(Some(help), 500)))
    {
        return Ok(false);
    }
    if string(field.get("control")) == Some("select") {
        if !keys(field, &["name", "control", "required", "label", "help", "options", "default"])? {
            return Ok(false);
        }
        let Some(choices) = field.get("options").and_then(Value::as_array) else { return Ok(false) };
        let values = || choices.iter().map(|choice| string(choice.get("value")));
        return Ok((1..=32).contains(&choices.len())
            && every(choices, |choice| {
                let Some(choice) = choice.as_object() else { return Ok(false) };
                Ok(keys(choice, &["value", "label"])?
                    && bounded(choice.get("value"), 256)
                    && bounded(choice.get("label"), 80))
            })?
            && unique(values())
            && field
                .get("default")
                .is_none_or(|default| bounded(Some(default), 256) && values().any(|value| value == default.as_str())));
    }
    let max = integer(field.get("maxChars"));
    Ok(keys(field, &["name", "control", "required", "label", "help", "minChars", "maxChars"])?
        && one_of(field.get("control"), &["text", "textarea"])
        && max.is_some_and(|max| (1..=65_536).contains(&max))
        && field.get("minChars").is_none_or(|min| integer_in(Some(min), 0, max.unwrap_or_default())))
}
