//! The programs the connectors and language services of a package are started by, and which of them this app brings itself.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

/// The programs the launchers bring themselves, by what runs a package. What the user has of them never counts.
const OF_UV: [&str; 4] = ["uv", "uvx", "python", "python3"];
const OF_NPM: [&str; 3] = ["node", "npm", "npx"];

/// The programs that come with what runs the package of `command`; none when it runs none
/// (`connectorPackageRunner` of `packages/util/src/codepuppy-command-head.ts`).
pub fn brought_along(command: &[Option<String>]) -> &'static [&'static str] {
    let Some(words) = command.iter().map(Option::as_deref).collect::<Option<Vec<_>>>() else { return &[] };
    let Some((program, words)) = words.split_first() else { return &[] };
    let program = Path::new(program).file_name().and_then(|name| name.to_str()).unwrap_or_default();
    // What is behind `--` is the connector's own.
    let words: Vec<_> = words.iter().take_while(|word| **word != "--").collect();
    match program {
        "uvx" => &OF_UV,
        "npx" => &OF_NPM,
        "uv" if words.windows(2).any(|pair| *pair[0] == "tool" && *pair[1] == "run") => &OF_UV,
        "npm" if words.iter().find(|word| !word.starts_with('-')).is_some_and(|word| ["exec", "x"].contains(word)) => {
            &OF_NPM
        }
        _ => &[],
    }
}

/// The programs of the user that the package `definition` starts (`missingPackagePrograms` of
/// `packages/ui-mac/src/main/package-preflight.ts`): neither what this app brings itself nor what is in the package.
pub fn needed_by(definition: &Value) -> BTreeSet<String> {
    let literal = |text: &Value| text.as_array()?.iter().map(Value::as_str).collect::<Option<String>>();
    let program = |entry: &Value| {
        if entry["kind"] == "lsp" {
            return literal(&entry["server"]["command"]);
        }
        let command = entry.get("command").filter(|_| entry["kind"] == "mcp")?.as_array()?;
        let program = literal(command.first()?)?;
        let words: Vec<_> = command.iter().map(|text| Some(literal(text).unwrap_or_default())).collect();
        (!brought_along(&words).contains(&program.as_str())).then_some(program)
    };
    definition["entries"].as_array().into_iter().flatten().filter_map(program).collect()
}

/// Whether a connector of the package `definition` is started by the Python this app brings for documents, as those for
/// Office files are, whatever they are called (`isCodePuppyOfficeCatalogId` of
/// `packages/ext/host/shared/office-advisories.ts` goes by their names).
pub(crate) fn needs_document_runtime(definition: &Value) -> bool {
    let is_started_by_it = |entry: &Value| {
        let program = entry.get("command").filter(|_| entry["kind"] == "mcp").and_then(|command| command.get(0));
        program.and_then(Value::as_array).into_iter().flatten().any(|part| part["binding"] == "bundledOfficePython")
    };
    definition["entries"].as_array().into_iter().flatten().any(is_started_by_it)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_package_needs_the_programs_it_is_started_by_unless_this_app_or_the_package_has_them() {
        let connector = |command: Value| json!({ "kind": "mcp", "transport": "stdio", "command": command });
        let entries = [
            connector(json!([["npx"], ["-y"], ["kit@1.0.0"]])),
            connector(json!([["uvx"], [{ "binding": "pluginRoot" }]])),
            connector(json!([["uv"], ["tool"], ["run"], ["kit"]])),
            connector(json!([["npm"], ["--quiet"], ["exec"], ["kit"]])),
            connector(json!([["uv"], ["--directory"], ["."], ["run"], ["server.py"]])),
            connector(json!([["node"], [{ "binding": "pluginRoot" }, "/index.js"]])),
            connector(json!([["node"], ["other.js"]])),
            connector(json!([[{ "binding": "pluginRoot" }, "/bin/server"]])),
            json!({ "kind": "mcp", "transport": "http", "url": ["https://example.com/mcp"] }),
            json!({ "kind": "lsp", "server": { "command": ["gop", "ls"] } }),
            json!({ "kind": "skill", "command": [["not"]] }),
        ];
        let needed: Vec<_> = needed_by(&json!({ "entries": entries })).into_iter().collect();
        assert_eq!(needed, ["gopls", "node", "uv"]);
        assert!(needed_by(&json!({})).is_empty());
    }
}
