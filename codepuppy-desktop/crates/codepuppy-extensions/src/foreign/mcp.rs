//! Translation of Claude Code JSON (`~/.claude.json`, `<project>/.mcp.json`) and Codex TOML
//! (`~/.codex/config.toml`, `<project>/.codex/config.toml`) MCP server definitions into
//! `ConvertedPlugin` packages with immediate secret separation.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde_json::{Map, Value, json};

use crate::admission::{archive_tree, canonical_json};
use crate::conversion::ConvertedPlugin;
use crate::decoder::Provider;
use crate::package_validator::package_content_digest;

use super::secrets::{SecretExtractor, parse_text_parts, spell_text_parts};
use super::toml::TomlValue;
use super::{
    ForeignIdentity, ForeignTool, ImportableItem, UnimportableReason, UnmappedField, UnmappedFieldKind,
    compute_content_fingerprint, package_name,
};

const BASE_KERNEL: u32 = 7;
const TITLED_KERNEL: u32 = 8;
const MCP_FILE: &str = "mcp.json";

const CREDENTIAL_HEADER_WORDS: &[&str] =
    &["authorization", "token", "secret", "apikey", "api_key", "api-key", "cookie"];

const KNOWN_CLAUDE_MCP_FIELDS: &[&str] =
    &["type", "command", "args", "env", "cwd", "url", "headers", "oauth", "timeout", "title", "description", "note"];

const KNOWN_CODEX_MCP_FIELDS: &[&str] = &[
    "type",
    "transport",
    "command",
    "args",
    "env",
    "env_vars",
    "cwd",
    "url",
    "bearer_token_env_var",
    "http_headers",
    "env_http_headers",
    "oauth_resource",
    "scopes",
    "enabled",
    "startup_timeout_sec",
    "startup_timeout_ms",
    "tool_timeout_sec",
    "required",
    "enabled_tools",
    "disabled_tools",
    "title",
    "description",
];

const UNSUPPORTED_CODEX_SETTINGS: &[&str] = &["required", "enabled_tools", "disabled_tools"];

struct OauthSpec {
    disabled: bool,
    explicit: bool,
    client_id: Option<String>,
    client_secret: Option<Redacted<String>>,
    scopes: Option<Vec<String>>,
    resource: Option<String>,
    auth_server_url: Option<String>,
    redirect_uri: Option<String>,
}

struct ServerTimeouts {
    timeout_ms: Option<u64>,
    startup_ms: Option<f64>,
    execution_ms: Option<f64>,
}

enum EndpointSpec {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        env_vars: Vec<String>,
        cwd: Option<String>,
    },
    Remote {
        is_sse: bool,
        url: String,
        headers: BTreeMap<String, String>,
        env_http_headers: BTreeMap<String, String>,
        bearer_env_var: Option<String>,
        oauth: OauthSpec,
    },
}

struct NormalizedServer {
    name: String,
    title: Option<String>,
    description: Option<String>,
    timeout_ms: Option<u64>,
    startup_ms: Option<f64>,
    execution_ms: Option<f64>,
    endpoint: EndpointSpec,
    unmapped: Vec<UnmappedField>,
}

pub(crate) fn convert_claude_server(
    identity: &ForeignIdentity,
    source_file: &str,
    entry_key: &str,
    name: &str,
    value: &Value,
) -> Result<ImportableItem, UnimportableReason> {
    let Some(obj) = value.as_object() else {
        return Err(UnimportableReason::InvalidField { field: "mcpServers" });
    };
    let spec = parse_claude_server(name, obj)?;
    build_mcp_package(ForeignTool::ClaudeCode, identity, source_file, entry_key, spec)
}

pub(crate) fn convert_codex_server(
    identity: &ForeignIdentity,
    source_file: &str,
    entry_key: &str,
    name: &str,
    value: &TomlValue,
) -> Result<ImportableItem, UnimportableReason> {
    let Some(table) = value.as_table() else {
        return Err(UnimportableReason::InvalidField { field: "mcp_servers" });
    };
    let spec = parse_codex_server(name, table)?;
    build_mcp_package(ForeignTool::Codex, identity, source_file, entry_key, spec)
}

fn parse_claude_server(name: &str, obj: &Map<String, Value>) -> Result<NormalizedServer, UnimportableReason> {
    let declared_type = match obj.get("type") {
        None => None,
        Some(Value::String(kind)) => Some(kind.as_str()),
        Some(_) => return Err(UnimportableReason::InvalidField { field: "type" }),
    };

    let has_command = obj.contains_key("command");
    let has_url = obj.contains_key("url");

    if let Some(kind) = declared_type
        && !matches!(kind, "stdio" | "http" | "sse" | "streamable-http" | "streamable_http")
    {
        return Err(UnimportableReason::UnsupportedTransport { transport: kind.to_owned() });
    }
    if has_command && has_url {
        return Err(UnimportableReason::AmbiguousEndpoint);
    }
    if !has_command && !has_url {
        return Err(UnimportableReason::MissingEndpoint);
    }

    let endpoint = if has_command {
        if let Some(kind) = declared_type
            && kind != "stdio"
        {
            return Err(UnimportableReason::InvalidField { field: "type" });
        }
        let command = obj
            .get("command")
            .and_then(Value::as_str)
            .filter(|cmd| !cmd.trim().is_empty())
            .ok_or(UnimportableReason::InvalidField { field: "command" })?
            .to_owned();
        let args = parse_json_string_array(obj.get("args"), "args")?;
        let env = parse_json_string_map(obj.get("env"), "env")?;
        let cwd = parse_json_opt_string(obj.get("cwd"), "cwd")?;
        EndpointSpec::Stdio { command, args, env, env_vars: Vec::new(), cwd }
    } else {
        if declared_type == Some("stdio") {
            return Err(UnimportableReason::InvalidField { field: "type" });
        }
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .filter(|url| !url.trim().is_empty())
            .ok_or(UnimportableReason::InvalidField { field: "url" })?
            .to_owned();
        validate_remote_url_scheme(&url)?;
        let headers = parse_json_string_map(obj.get("headers"), "headers")?;
        let oauth = parse_json_oauth(obj.get("oauth"))?;
        EndpointSpec::Remote {
            is_sse: declared_type == Some("sse"),
            url,
            headers,
            env_http_headers: BTreeMap::new(),
            bearer_env_var: None,
            oauth,
        }
    };

    let ServerTimeouts { timeout_ms, startup_ms, execution_ms } = parse_json_timeouts(obj.get("timeout"))?;
    let title = obj.get("title").and_then(Value::as_str).map(str::to_owned);
    let description = obj
        .get("description")
        .filter(|v| !v.is_null())
        .or_else(|| obj.get("note"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    let mut unmapped = Vec::new();
    for key in obj.keys() {
        if !KNOWN_CLAUDE_MCP_FIELDS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnknownField });
        }
    }

    Ok(NormalizedServer {
        name: name.to_owned(),
        title,
        description,
        timeout_ms,
        startup_ms,
        execution_ms,
        endpoint,
        unmapped,
    })
}

fn parse_codex_server(name: &str, table: &BTreeMap<String, TomlValue>) -> Result<NormalizedServer, UnimportableReason> {
    if let Some(enabled_val) = table.get("enabled") {
        match enabled_val.as_bool() {
            Some(false) => return Err(UnimportableReason::Disabled),
            Some(true) => {}
            None => return Err(UnimportableReason::InvalidField { field: "enabled" }),
        }
    }

    let declared_type = match table.get("type").or_else(|| table.get("transport")) {
        None => None,
        Some(value) => match value.as_str() {
            Some(kind) => Some(kind),
            None => return Err(UnimportableReason::InvalidField { field: "transport" }),
        },
    };
    if let Some(kind) = declared_type
        && !matches!(kind, "stdio" | "http" | "sse" | "streamable-http" | "streamable_http")
    {
        return Err(UnimportableReason::UnsupportedTransport { transport: kind.to_owned() });
    }

    let has_command = table.contains_key("command");
    let has_url = table.contains_key("url");
    if has_command && has_url {
        return Err(UnimportableReason::AmbiguousEndpoint);
    }
    if !has_command && !has_url {
        return Err(UnimportableReason::MissingEndpoint);
    }

    let endpoint = if has_command {
        if let Some(kind) = declared_type
            && kind != "stdio"
        {
            return Err(UnimportableReason::InvalidField { field: "transport" });
        }
        let command = table
            .get("command")
            .and_then(TomlValue::as_str)
            .filter(|cmd| !cmd.trim().is_empty())
            .ok_or(UnimportableReason::InvalidField { field: "command" })?
            .to_owned();
        let args = parse_toml_string_array(table.get("args"), "args")?;
        let env = parse_toml_string_map(table.get("env"), "env")?;
        let env_vars = parse_toml_string_array(table.get("env_vars"), "env_vars")?;
        let cwd = parse_toml_opt_string(table.get("cwd"), "cwd")?;
        EndpointSpec::Stdio { command, args, env, env_vars, cwd }
    } else {
        if declared_type == Some("stdio") {
            return Err(UnimportableReason::InvalidField { field: "transport" });
        }
        let url = table
            .get("url")
            .and_then(TomlValue::as_str)
            .filter(|url| !url.trim().is_empty())
            .ok_or(UnimportableReason::InvalidField { field: "url" })?
            .to_owned();
        validate_remote_url_scheme(&url)?;
        let headers = parse_toml_string_map(table.get("http_headers"), "http_headers")?;
        let env_http_headers = parse_toml_string_map(table.get("env_http_headers"), "env_http_headers")?;
        if env_http_headers.values().any(|var| var.trim().is_empty()) {
            return Err(UnimportableReason::InvalidField { field: "env_http_headers" });
        }
        let bearer_env_var = match table.get("bearer_token_env_var") {
            None => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|name| !name.trim().is_empty())
                    .ok_or(UnimportableReason::InvalidField { field: "bearer_token_env_var" })?
                    .to_owned(),
            ),
        };
        let resource = parse_toml_opt_string(table.get("oauth_resource"), "oauth_resource")?;
        let scopes = match table.get("scopes") {
            None => None,
            Some(_) => Some(parse_toml_string_array(table.get("scopes"), "scopes")?),
        };
        let explicit = resource.is_some() || scopes.is_some();
        let oauth = OauthSpec {
            disabled: false,
            explicit,
            client_id: None,
            client_secret: None,
            scopes,
            resource,
            auth_server_url: None,
            redirect_uri: None,
        };
        EndpointSpec::Remote {
            is_sse: declared_type == Some("sse"),
            url,
            headers,
            env_http_headers,
            bearer_env_var,
            oauth,
        }
    };

    let startup_ms = match (table.get("startup_timeout_sec"), table.get("startup_timeout_ms")) {
        (Some(sec), _) => {
            let val = sec
                .as_f64()
                .filter(|v| *v > 0.0)
                .ok_or(UnimportableReason::InvalidField { field: "startup_timeout_sec" })?;
            Some(val * 1000.0)
        }
        (None, Some(ms)) => Some(
            ms.as_f64().filter(|v| *v > 0.0).ok_or(UnimportableReason::InvalidField { field: "startup_timeout_ms" })?,
        ),
        (None, None) => None,
    };
    let execution_ms = match table.get("tool_timeout_sec") {
        None => None,
        Some(sec) => {
            let val = sec
                .as_f64()
                .filter(|v| *v > 0.0)
                .ok_or(UnimportableReason::InvalidField { field: "tool_timeout_sec" })?;
            Some(val * 1000.0)
        }
    };

    let title = table.get("title").and_then(TomlValue::as_str).map(str::to_owned);
    let description = table.get("description").and_then(TomlValue::as_str).map(str::to_owned);

    let mut unmapped = Vec::new();
    for key in table.keys() {
        if UNSUPPORTED_CODEX_SETTINGS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnsupportedSetting });
        } else if !KNOWN_CODEX_MCP_FIELDS.contains(&key.as_str()) {
            unmapped.push(UnmappedField { field: key.clone(), kind: UnmappedFieldKind::UnknownField });
        }
    }

    Ok(NormalizedServer {
        name: name.to_owned(),
        title,
        description,
        timeout_ms: None,
        startup_ms,
        execution_ms,
        endpoint,
        unmapped,
    })
}

fn validate_remote_url_scheme(url: &str) -> Result<(), UnimportableReason> {
    let trimmed = url.trim();
    if trimmed.starts_with("${") {
        return Ok(());
    }
    let Some((scheme, _)) = trimmed.split_once("://") else {
        return Err(UnimportableReason::InvalidField { field: "url" });
    };
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        return Ok(());
    }
    // Report only the scheme name, never the URL body (which might carry credentials).
    Err(UnimportableReason::UnsupportedTransport { transport: scheme.to_ascii_lowercase() })
}

fn build_mcp_package(
    tool: ForeignTool,
    identity: &ForeignIdentity,
    source_file: &str,
    entry_key: &str,
    spec: NormalizedServer,
) -> Result<ImportableItem, UnimportableReason> {
    let component_id = format!("mcp:{}", spec.name);
    let base_pointer = format!("/mcpServers/{}", escape_pointer(&spec.name));
    let mut extractor = SecretExtractor::new(component_id.clone(), MCP_FILE);

    let mut entry = json!({
        "kind": "mcp",
        "id": component_id,
        "sourcePath": MCP_FILE,
        "sourceName": spec.name,
    });
    let mut has_display = false;
    if let Some(title) = &spec.title {
        entry["display"]["displayName"] = Value::from(title.as_str());
        has_display = true;
    }
    if let Some(description) = &spec.description {
        entry["display"]["shortDescription"] = Value::from(description.as_str());
        has_display = true;
    }
    if let Some(timeout_ms) = spec.timeout_ms {
        entry["timeoutMs"] = json!(timeout_ms);
    }
    if spec.startup_ms.is_some() || spec.execution_ms.is_some() {
        let mut timeouts = Map::new();
        if let Some(ms) = spec.startup_ms {
            timeouts.insert(String::from("startupMs"), json_ms(ms));
        }
        if let Some(ms) = spec.execution_ms {
            timeouts.insert(String::from("executionMs"), json_ms(ms));
        }
        entry["timeouts"] = Value::Object(timeouts);
    }

    let mut sanitized_server = Map::new();

    match spec.endpoint {
        EndpointSpec::Stdio { command, args, env, env_vars, cwd } => {
            entry["transport"] = json!("stdio");
            sanitized_server.insert(String::from("type"), json!("stdio"));

            let mut full_cmd: Vec<&str> = Vec::with_capacity(1 + args.len());
            full_cmd.push(&command);
            full_cmd.extend(args.iter().map(String::as_str));

            let (cmd_parts, sanitized_cmd) = extractor.extract_command(&full_cmd, &base_pointer);
            if let Some(program) = sanitized_cmd.first() {
                sanitized_server.insert(String::from("command"), json!(program));
            }
            if sanitized_cmd.len() > 1 {
                sanitized_server.insert(String::from("args"), json!(&sanitized_cmd[1..]));
            }

            // Floating version hint for unpinned `npx` / `uvx` invocations (never for secret args).
            if matches!(command.as_str(), "npx" | "uvx")
                && let Some((at, token)) = full_cmd.iter().enumerate().skip(1).find(|(idx, part)| {
                    !part.starts_with('-')
                        && !part.is_empty()
                        && cmd_parts.get(*idx).is_some_and(|parts| parts.iter().all(Value::is_string))
                        && !is_pinned_package(part)
                })
            {
                entry["floatingVersion"] = json!({ "commandIndex": at, "token": token });
            }

            entry["command"] = Value::Array(cmd_parts.into_iter().map(Value::Array).collect());

            let mut env_entry = Map::new();
            let mut sanitized_env = Map::new();
            for (key, value) in env {
                let pointer = format!("{base_pointer}/env/{}", escape_pointer(&key));
                let (parts, spelled) = extractor.extract_env_value(&key, &pointer, &value);
                env_entry.insert(key.clone(), Value::Array(parts));
                sanitized_env.insert(key, Value::String(spelled));
            }
            entry["environment"] = Value::Object(env_entry);
            if !sanitized_env.is_empty() {
                sanitized_server.insert(String::from("env"), Value::Object(sanitized_env));
            }

            let mut forwarded = Vec::with_capacity(env_vars.len());
            for var in &env_vars {
                extractor.record_env_ref(var, false);
                forwarded.push(json!({ "name": var, "source": "local" }));
            }
            entry["forwardEnvironment"] = Value::Array(forwarded);
            if !env_vars.is_empty() {
                sanitized_server.insert(String::from("env_vars"), json!(env_vars));
            }

            if let Some(cwd) = cwd {
                let parts = parse_text_parts(&cwd, false);
                record_text_env_refs(&parts, &mut extractor);
                let spelled = spell_text_parts(&parts);
                entry["cwd"] = Value::Array(parts);
                sanitized_server.insert(String::from("cwd"), Value::String(spelled));
            }
        }
        EndpointSpec::Remote { is_sse, url, headers, env_http_headers, bearer_env_var, oauth } => {
            let transport = if is_sse { "sse" } else { "http" };
            entry["transport"] = json!(transport);
            sanitized_server.insert(String::from("type"), json!(transport));

            let (url_parts, sanitized_url) = extractor.extract_url(&format!("{base_pointer}/url"), &url);
            entry["url"] = Value::Array(url_parts);
            sanitized_server.insert(String::from("url"), Value::String(sanitized_url.clone()));

            let mut headers_entry = Map::new();
            let mut sanitized_headers = Map::new();
            for (key, value) in headers {
                let pointer = format!("{base_pointer}/headers/{}", escape_pointer(&key));
                let (parts, spelled) = extractor.extract_header_value(&key, &pointer, &value);
                headers_entry.insert(key.clone(), Value::Array(parts));
                sanitized_headers.insert(key, Value::String(spelled));
            }
            for (header, env_name) in env_http_headers {
                extractor.record_env_ref(&env_name, false);
                let parts = vec![json!({ "environment": { "name": env_name } })];
                sanitized_headers.insert(header.clone(), Value::String(format!("${{{env_name}}}")));
                headers_entry.insert(header, Value::Array(parts));
            }
            if let Some(env_name) = bearer_env_var
                && !headers_entry.keys().any(|key| key.eq_ignore_ascii_case("authorization"))
            {
                extractor.record_env_ref(&env_name, false);
                headers_entry
                    .insert(String::from("Authorization"), json!(["Bearer ", { "environment": { "name": env_name } }]));
                sanitized_headers
                    .insert(String::from("Authorization"), Value::String(format!("Bearer ${{{env_name}}}")));
            }
            entry["headers"] = Value::Object(headers_entry.clone());
            if !sanitized_headers.is_empty() {
                sanitized_server.insert(String::from("headers"), Value::Object(sanitized_headers));
            }

            if oauth.disabled {
                entry["oauth"] = Value::Bool(false);
                sanitized_server.insert(String::from("oauth"), Value::Bool(false));
            } else if oauth.explicit || !headers_entry.keys().any(|key| names_credential_header(key)) {
                let login = build_oauth_login(
                    &component_id,
                    &spec.name,
                    &sanitized_url,
                    &base_pointer,
                    &oauth,
                    &mut extractor,
                    &mut sanitized_server,
                );
                entry["oauth"] = login;
            }
        }
    }

    let (needs, secrets, env_references) = extractor.finish();

    let diagnostics: Vec<Value> = spec
        .unmapped
        .iter()
        .map(|item| {
            let code = match item.kind {
                UnmappedFieldKind::UnsupportedCapability => "unsupported-host-capability",
                UnmappedFieldKind::UnsupportedSetting | UnmappedFieldKind::UnknownField => "unsupported-setting",
            };
            json!({
                "path": MCP_FILE,
                "field": format!("{base_pointer}/{}", escape_pointer(&item.field)),
                "code": code,
                "sourceName": spec.name,
                "message": format!("Field '{}' is not imported by CodePuppy", item.field),
            })
        })
        .collect();

    let sanitized_doc = json!({ "mcpServers": { spec.name.as_str(): Value::Object(sanitized_server) } });
    let mcp_bytes = (serde_json::to_string_pretty(&sanitized_doc).unwrap_or_default() + "\n").into_bytes();
    let mcp_digest = Sha256Digest::hash_bytes(&mcp_bytes).to_hex();
    let tree = vec![json!({
        "kind": "file",
        "path": MCP_FILE,
        "mode": 0o644,
        "bytes": mcp_bytes.len(),
        "digest": format!("sha256:{mcp_digest}"),
    })];
    let archive = archive_tree(&tree).map_err(|_| UnimportableReason::InvalidField { field: "tree" })?;
    let tree_digest = package_content_digest(&archive);

    let (provider, ecosystem) = match tool {
        ForeignTool::ClaudeCode => (Provider::ClaudeCode, "claude"),
        ForeignTool::Codex => (Provider::Codex, "codex"),
    };
    let definition = json!({
        "schema": "codepuppy.plugin-package.v2",
        "id": identity.package_id_str(),
        "ownership": {
            "authored": source_file,
            "curated": false,
            "distributed": "third-party",
            "supportTier": "community",
        },
        "requires": { "kernelRevision": if has_display { TITLED_KERNEL } else { BASE_KERNEL } },
        "risk": { "hostCode": false },
        "provider": provider,
        "name": package_name(&spec.name),
        "source": {
            "kind": "folder",
            "locator": source_file,
            "ecosystem": ecosystem,
            "entryName": entry_key,
        },
        "materialization": "copy",
        "tree": tree,
        "treeDigest": format!("sha256:{}", tree_digest.digest().to_hex()),
        "entries": [entry],
        "secrets": needs,
        "options": {},
        "defaults": {},
        "diagnostics": diagnostics,
    });

    let files = BTreeMap::from([(MCP_FILE.to_owned(), mcp_bytes)]);
    let plugin = ConvertedPlugin { definition, files };
    plugin.clone().accept().map_err(UnimportableReason::RejectedPackage)?;

    let content_fingerprint = compute_content_fingerprint(&canonical_json(&plugin.definition), &secrets);

    Ok(ImportableItem { plugin, secrets, env_references, unmapped_fields: spec.unmapped, content_fingerprint })
}

fn build_oauth_login(
    component_id: &str,
    service_name: &str,
    sanitized_url: &str,
    base_pointer: &str,
    spec: &OauthSpec,
    extractor: &mut SecretExtractor,
    sanitized_server: &mut Map<String, Value>,
) -> Value {
    let digest = Sha256Digest::hash_bytes(component_id.as_bytes()).to_hex();
    let mut login = json!({
        "id": format!("login_{}", digest.get(..16).unwrap_or(&digest)),
        "componentId": component_id,
        "kind": "mcp-oauth",
        "required": false,
        "serviceId": service_name,
        "serverUrl": sanitized_url,
    });
    if !spec.explicit {
        return login;
    }
    let mut settings = Map::new();
    let mut sanitized_oauth = Map::new();
    if let Some(client_id) = &spec.client_id {
        settings.insert(String::from("clientId"), Value::from(client_id.as_str()));
        sanitized_oauth.insert(String::from("clientId"), Value::from(client_id.as_str()));
    }
    if let Some(client_secret) = &spec.client_secret {
        let pointer = format!("{base_pointer}/oauth/clientSecret");
        let (parts, spelled) = extractor.extract_secret_field("clientSecret", &pointer, client_secret);
        settings.insert(String::from("clientSecret"), Value::Array(parts));
        sanitized_oauth.insert(String::from("clientSecret"), Value::String(spelled));
    }
    if let Some(scopes) = &spec.scopes {
        settings.insert(String::from("scopes"), json!(scopes));
        sanitized_oauth.insert(String::from("scopes"), json!(scopes));
    }
    if let Some(resource) = &spec.resource {
        settings.insert(String::from("resource"), Value::from(resource.as_str()));
        sanitized_oauth.insert(String::from("resource"), Value::from(resource.as_str()));
    }
    if let Some(auth_url) = &spec.auth_server_url {
        settings.insert(String::from("authorizationServerUrl"), Value::from(auth_url.as_str()));
        sanitized_oauth.insert(String::from("authorizationServerUrl"), Value::from(auth_url.as_str()));
    }
    if let Some(redirect_uri) = &spec.redirect_uri {
        settings.insert(String::from("redirectUri"), Value::from(redirect_uri.as_str()));
        sanitized_oauth.insert(String::from("redirectUri"), Value::from(redirect_uri.as_str()));
    }
    login["oauth"] = Value::Object(settings);
    if !sanitized_oauth.is_empty() {
        sanitized_server.insert(String::from("oauth"), Value::Object(sanitized_oauth));
    }
    login
}

fn record_text_env_refs(parts: &[Value], extractor: &mut SecretExtractor) {
    for part in parts {
        if let Some(env) = part.get("environment").and_then(Value::as_object)
            && let Some(name) = env.get("name").and_then(Value::as_str)
        {
            let default = env.get("default").and_then(Value::as_array);
            extractor.record_env_ref(name, default.is_some());
            if let Some(default) = default {
                record_text_env_refs(default, extractor);
            }
        }
    }
}

fn names_credential_header(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    CREDENTIAL_HEADER_WORDS.iter().any(|word| lower.contains(word))
}

fn is_pinned_package(token: &str) -> bool {
    token.match_indices('@').any(|(at, _)| token.as_bytes().get(at + 1).is_some_and(u8::is_ascii_digit))
}

fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn json_ms(ms: f64) -> Value {
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let whole = ms as i64;
    #[allow(clippy::float_cmp, clippy::cast_precision_loss)]
    if whole as f64 == ms { json!(whole) } else { json!(ms) }
}

fn parse_json_string_array(value: Option<&Value>, field: &'static str) -> Result<Vec<String>, UnimportableReason> {
    let Some(value) = value else { return Ok(Vec::new()) };
    let items = value.as_array().ok_or(UnimportableReason::InvalidField { field })?;
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned).ok_or(UnimportableReason::InvalidField { field }))
        .collect()
}

fn parse_json_string_map(
    value: Option<&Value>,
    field: &'static str,
) -> Result<BTreeMap<String, String>, UnimportableReason> {
    let Some(value) = value else { return Ok(BTreeMap::new()) };
    let map = value.as_object().ok_or(UnimportableReason::InvalidField { field })?;
    map.iter()
        .map(|(k, v)| Ok((k.clone(), v.as_str().ok_or(UnimportableReason::InvalidField { field })?.to_owned())))
        .collect()
}

fn parse_json_opt_string(value: Option<&Value>, field: &'static str) -> Result<Option<String>, UnimportableReason> {
    match value {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(UnimportableReason::InvalidField { field }),
    }
}

fn parse_json_timeouts(value: Option<&Value>) -> Result<ServerTimeouts, UnimportableReason> {
    let Some(value) = value else {
        return Ok(ServerTimeouts { timeout_ms: None, startup_ms: None, execution_ms: None });
    };
    if let Some(ms) = value.as_u64().filter(|ms| *ms > 0) {
        return Ok(ServerTimeouts { timeout_ms: Some(ms), startup_ms: None, execution_ms: None });
    }
    if let Some(obj) = value.as_object() {
        let read_ms = |key: &'static str| -> Result<Option<f64>, UnimportableReason> {
            match obj.get(key) {
                None => Ok(None),
                Some(v) => v
                    .as_f64()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .map(Some)
                    .ok_or(UnimportableReason::InvalidField { field: "timeout" }),
            }
        };
        return Ok(ServerTimeouts {
            timeout_ms: None,
            startup_ms: read_ms("startup")?,
            execution_ms: read_ms("execution")?,
        });
    }
    Err(UnimportableReason::InvalidField { field: "timeout" })
}

fn parse_json_oauth(value: Option<&Value>) -> Result<OauthSpec, UnimportableReason> {
    let empty = OauthSpec {
        disabled: false,
        explicit: false,
        client_id: None,
        client_secret: None,
        scopes: None,
        resource: None,
        auth_server_url: None,
        redirect_uri: None,
    };
    let Some(value) = value else { return Ok(empty) };
    if value == &Value::Bool(false) {
        return Ok(OauthSpec { disabled: true, ..empty });
    }
    let Some(obj) = value.as_object() else {
        return Err(UnimportableReason::InvalidField { field: "oauth" });
    };
    let either = |a: &str, b: &str| obj.get(a).or_else(|| obj.get(b)).and_then(Value::as_str).map(str::to_owned);
    let scopes = match obj.get("scope").or_else(|| obj.get("scopes")) {
        None => None,
        Some(Value::String(text)) => {
            Some(text.split([',', ' ', '\t', '\n', '\r']).filter(|part| !part.is_empty()).map(str::to_owned).collect())
        }
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned).ok_or(UnimportableReason::InvalidField { field: "oauth" }))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => return Err(UnimportableReason::InvalidField { field: "oauth" }),
    };
    let redirect_uri = either("redirectUri", "redirect_uri");
    if let Some(uri) = &redirect_uri
        && !is_valid_http_callback(uri)
    {
        return Err(UnimportableReason::InvalidField { field: "oauth.redirectUri" });
    }
    Ok(OauthSpec {
        disabled: false,
        explicit: true,
        client_id: either("clientId", "client_id"),
        client_secret: either("clientSecret", "client_secret").map(Redacted::new),
        scopes,
        resource: obj.get("resource").and_then(Value::as_str).map(str::to_owned),
        auth_server_url: obj.get("authorizationServerUrl").and_then(Value::as_str).map(str::to_owned),
        redirect_uri,
    })
}

fn is_valid_http_callback(uri: &str) -> bool {
    let trimmed = uri.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else { return false };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !rest.is_empty()
        && !trimmed.chars().any(char::is_control)
        && !rest.split(['/', '?', '#']).next().unwrap_or_default().contains('@')
}

fn parse_toml_string_array(value: Option<&TomlValue>, field: &'static str) -> Result<Vec<String>, UnimportableReason> {
    let Some(value) = value else { return Ok(Vec::new()) };
    let items = value.as_array().ok_or(UnimportableReason::InvalidField { field })?;
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned).ok_or(UnimportableReason::InvalidField { field }))
        .collect()
}

fn parse_toml_string_map(
    value: Option<&TomlValue>,
    field: &'static str,
) -> Result<BTreeMap<String, String>, UnimportableReason> {
    let Some(value) = value else { return Ok(BTreeMap::new()) };
    let map = value.as_table().ok_or(UnimportableReason::InvalidField { field })?;
    map.iter()
        .map(|(k, v)| Ok((k.clone(), v.as_str().ok_or(UnimportableReason::InvalidField { field })?.to_owned())))
        .collect()
}

fn parse_toml_opt_string(value: Option<&TomlValue>, field: &'static str) -> Result<Option<String>, UnimportableReason> {
    match value {
        None => Ok(None),
        Some(value) => value.as_str().map(|s| Some(s.to_owned())).ok_or(UnimportableReason::InvalidField { field }),
    }
}
