//! What a plugin brings along beside its hooks: skills, agents, commands, servers, modules of OpenCode, language
//! servers and output styles.

use super::*;

/// The words of a skill's `agents/openai.yaml`, and what a skill is shown with here.
const INTERFACE: [(&str, &str); 6] = [
    ("display_name", "displayName"),
    ("short_description", "shortDescription"),
    ("icon_small", "iconSmall"),
    ("icon_large", "iconLarge"),
    ("brand_color", "brandColor"),
    ("default_prompt", "defaultPrompt"),
];

/// Whether `path` is one of `roots` or below it.
fn below(roots: &[String], path: &str) -> bool {
    roots.iter().any(|root| path.strip_prefix(root.as_str()).is_some_and(|rest| rest.starts_with('/')))
}

impl Reading<'_> {
    // ── Texts ────────────────────────────────────────────────────────────────────────────────

    pub(super) fn skills(&mut self, has_manifest: bool) {
        let roots: Vec<String> = if self.form == Ecosystem::Opencode {
            ["skills", "skill", ".opencode/skills", ".opencode/skill"].map(String::from).into()
        } else {
            let mut roots = vec![String::from("skills")];
            if self.form == Ecosystem::Codex || !has_manifest {
                roots.push(String::from(".agents/skills"));
            }
            roots.extend(self.declared("skills"));
            roots
        };
        // A folder that says nothing of itself and has one skill in a folder is that skill.
        let mut loose: Vec<String> =
            self.files().filter(|path| path.split('/').count() == 2).map(String::from).collect();
        loose.retain(|path| path.ends_with("/SKILL.md"));
        let is_loose = !has_manifest && self.form != Ecosystem::Opencode && loose.len() == 1;
        let is_skill = |path: &&str| {
            *path == SKILL
                || (is_loose && loose.iter().any(|loose| loose == path))
                || (path.ends_with("/SKILL.md") && below(&roots, path))
        };
        let found: Vec<String> = self.files().filter(is_skill).map(String::from).collect();
        for path in found {
            self.skill(&path);
        }
    }

    fn skill(&mut self, path: &str) {
        let Some((text, mut data)) = self.text(path) else {
            return self.note(path, None, INVALID, "Skill frontmatter is invalid");
        };
        let folder = path.strip_suffix(SKILL).unwrap_or_default();
        let last = folder.trim_end_matches('/').rsplit('/').next().filter(|name| !name.is_empty());
        let entry_name = self.source.get("entryName").and_then(Value::as_str);
        let name = string(&data, "name").or(last).or(entry_name).unwrap_or("skill").to_owned();
        let beside = format!("{folder}agents/openai.yaml");
        let said = if self.form == Ecosystem::Codex && self.has(&beside) { self.sidecar(&beside) } else { Map::new() };
        if said.get("policy").and_then(|policy| policy.get("allow_implicit_invocation")) == Some(&Value::Bool(false)) {
            data.insert(String::from("allow_implicit_invocation"), Value::Bool(false));
        }
        let needs = self.servers_of_skill(&beside, &said);
        let syntax = if self.form == Ecosystem::Codex { json!("literal") } else { json!(self.form) };
        let mut entry = self.made.skill_entry(path, &name, &text, &data, syntax, &needs);
        for (word, field) in INTERFACE {
            let Some(shown) = said.get("interface").and_then(|shown| shown.get(word)?.as_str()) else { continue };
            if word.starts_with("icon_") && !is_inside(plain(shown)) {
                let message = "Skill icon must be relative to its skill directory";
                self.note(&beside, Some(&format!("interface/{word}")), INVALID, message);
                continue;
            }
            entry["display"][field] = if word.starts_with("icon_") { plain(shown) } else { shown }.into();
        }
        if let Some(hooks) = data.remove("hooks") {
            let scope = json!({ "kind": "skill", "entryId": entry["id"] });
            self.hooks_of_texts.push((path.to_owned(), hooks, scope));
        }
        self.made.entries.push(entry);
    }

    /// What Codex is told of a skill beside it.
    fn sidecar(&mut self, path: &str) -> Map<String, Value> {
        let text = self.file(path).and_then(|content| std::str::from_utf8(content).ok());
        let said = text.and_then(|text| frontmatter(&format!("---\n{}\n---", text.trim_start_matches('\u{feff}'))));
        said.unwrap_or_else(|| {
            self.note(path, None, INVALID, "Skill YAML could not be parsed");
            Map::new()
        })
    }

    /// The servers `said` has a skill need. One it gives an address for comes along with the plugin.
    fn servers_of_skill(&mut self, path: &str, said: &Map<String, Value>) -> Vec<Value> {
        let tools = said.get("dependencies").and_then(|needs| needs.get("tools")).and_then(Value::as_array);
        let mut needs = Vec::new();
        for (at, tool) in tools.into_iter().flatten().enumerate().filter(|(_, tool)| tool["type"] == "mcp") {
            let Some(name) = tool["value"].as_str() else { continue };
            let transport = match tool["transport"].as_str() {
                Some(known @ ("sse" | "stdio")) => Some(known),
                Some("http" | "streamable_http" | "streamable-http") => Some("http"),
                _ => None,
            };
            let mut need = json!({ "type": "mcp", "value": name });
            if let Some(description) = tool["description"].as_str() {
                need["description"] = description.into();
            }
            if let Some(transport) = transport {
                need["transport"] = transport.into();
            }
            if let Some(url) = tool["url"].as_str() {
                need["url"] = text_parts(url, false).into();
                if transport != Some("stdio") {
                    let (path, pointer) = (path.to_owned(), format!("/dependencies/tools/{at}"));
                    let value = json!({ "type": transport.unwrap_or("http"), "url": url });
                    self.needed_servers.push(Server { name: name.to_owned(), path, pointer, value });
                }
            }
            needs.push(need);
        }
        needs
    }

    pub(super) fn agents_and_commands(&mut self) {
        let mut roots: Vec<(&str, String)> = Vec::new();
        if self.form != Ecosystem::Opencode {
            for (kind, field) in [("agent", "agents"), ("command", "commands")] {
                roots.push((kind, field.to_owned()));
                roots.extend(self.declared(field).into_iter().map(|root| (kind, root)));
            }
        }
        let of_opencode = |path: &str| {
            let (folder, name) = path.strip_prefix(".opencode/").unwrap_or(path).split_once('/')?;
            let kind = match folder {
                "agent" | "agents" => "agent",
                "command" | "commands" => "command",
                _ => return None,
            };
            Some((kind, name.strip_suffix(".md").filter(|name| !name.is_empty())?.to_owned()))
        };
        let of_others = |path: &str| {
            roots.iter().find_map(|(kind, root)| {
                let name = path.strip_prefix(root.as_str())?;
                let name =
                    if name.is_empty() { stem(root) } else { name.strip_prefix('/')?.strip_suffix(".md")?.to_owned() };
                path.ends_with(".md").then_some((*kind, name))
            })
        };
        let is_opencode = self.form == Ecosystem::Opencode;
        let located = |path: &str| if is_opencode { of_opencode(path) } else { of_others(path) };
        let found: Vec<(String, (&str, String))> =
            self.files().filter_map(|path| Some((path.to_owned(), located(path)?))).collect();
        for (path, (kind, name)) in found {
            let Some((text, mut data)) = self.text(&path) else {
                self.note(&path, None, INVALID, "Markdown definition is invalid");
                continue;
            };
            let id = format!("{kind}:{path}");
            let syntax = if kind == "agent" { json!("literal") } else { json!(self.form) };
            let mut entry = json!({
                "kind": kind, "id": id, "sourcePath": path, "sourceName": name,
                "instruction": text_parts(&text, true), "invocation": self.made.invocation(&data, syntax, &path),
            });
            if let Some(title) = string(&data, "title") {
                entry["display"] = json!({ "displayName": title });
            }
            if let Some(hooks) = data.remove("hooks").filter(|_| kind == "agent") {
                self.hooks_of_texts.push((path, hooks, json!({ "kind": kind, "entryId": id })));
            }
            self.made.entries.push(entry);
        }
    }

    /// The styles directly in `output-styles`, or in what the manifests name instead of it.
    pub(super) fn output_styles(&mut self) {
        let is_named = !self.said("outputStyles").is_empty();
        let roots = if is_named { self.declared("outputStyles") } else { vec![String::from("output-styles")] };
        let is_style = |path: &&str| {
            let in_folder = |root: &String| path.rsplit_once('/').is_some_and(|(folder, _)| folder == root);
            path.ends_with(".md") && roots.iter().any(|root| root == path || in_folder(root))
        };
        let found: Vec<String> = self.files().filter(is_style).map(String::from).collect();
        for path in found {
            let Some((text, data)) = self.text(&path) else {
                self.note(&path, None, INVALID, "Output style frontmatter is invalid");
                continue;
            };
            let mut entry = json!({
                "kind": "output-style", "id": format!("output-style:{path}"), "sourcePath": path,
                "sourceName": string(&data, "name").map_or_else(|| stem(&path), str::to_owned),
                "instruction": text_parts(&text, true),
                "keepCodingInstructions": data.get("keep-coding-instructions") == Some(&Value::Bool(true)),
            });
            if let Some(description) = string(&data, "description") {
                entry["description"] = description.into();
            }
            self.made.entries.push(entry);
        }
    }

    /// The agent a plugin starts with, as the settings beside its manifest name it. Its other settings are none of a plugin.
    pub(super) fn settings(&mut self) {
        let is_settings = |path: &&str| path.strip_suffix(".json") == Some("settings");
        let Some(path) = self.files().find(is_settings).map(str::to_owned) else { return };
        let settings = self.document(&path);
        for (key, value) in settings.as_ref().and_then(Value::as_object).into_iter().flatten() {
            if key != "agent" {
                let field = format!("/{}", escaped(key));
                let message = "Plugin setting is not applied by Claude Code";
                self.note(&path, Some(&field), "unsupported-setting", message);
                continue;
            }
            let is_named = |entry: &&Value| {
                let name = value.as_str().unwrap_or_default();
                entry["kind"] == "agent" && (entry["sourcePath"] == plain(name) || entry["sourceName"] == name)
            };
            match self.made.entries.iter().find(is_named).filter(|_| value.is_string()) {
                Some(agent) => {
                    self.defaults.insert(String::from("agent"), agent["id"].clone());
                }
                None => {
                    let message = "Default agent is not an agent of this package";
                    self.note(&path, Some("/agent"), MISSING, message);
                }
            }
        }
    }

    // ── Servers ──────────────────────────────────────────────────────────────────────────────

    /// The servers of `table` at `pointer` of the document `path`, or of what it says as `mcpServers`.
    fn table(path: &str, pointer: &str, table: &Value, found: &mut Vec<Server>) {
        let inner = table.get("mcpServers").filter(|inner| inner.is_object());
        let pointer = if inner.is_some() { format!("{pointer}/mcpServers") } else { pointer.to_owned() };
        for (name, value) in inner.unwrap_or(table).as_object().into_iter().flatten() {
            let pointer = format!("{pointer}/{}", escaped(name));
            found.push(Server { name: name.clone(), path: path.to_owned(), pointer, value: value.clone() });
        }
    }

    pub(super) fn servers(&mut self) -> Vec<Server> {
        let mut found = Vec::new();
        for path in ["mcp.json", ".mcp.json"] {
            if self.has(path)
                && let Some(document) = self.document(path)
            {
                Self::table(path, "", &document, &mut found);
            }
        }
        let manifests: Vec<_> = self.manifests.iter().map(|one| (one.path, one.value.clone())).collect();
        for (path, manifest) in manifests {
            let servers = manifest.get("mcpServers").cloned();
            if let Some(servers) = servers.as_ref().filter(|servers| servers.is_object()) {
                Self::table(path, "/mcpServers", servers, &mut found);
            }
            let of_codex = manifest.get("extensions").and_then(|all| all.get("com.openai")?.get("mcpServers").cloned());
            for (field, servers) in [("mcpServers", servers), ("extensions/com.openai/mcpServers", of_codex)] {
                let Some(servers) = servers.filter(|servers| !servers.is_object()) else { continue };
                for file in self.paths(servers, path, field) {
                    if let Some(document) = self.document(&file) {
                        Self::table(&file, "", &document, &mut found);
                    }
                }
            }
        }
        found
    }

    /// The servers of OpenCode's configuration, which has them below `mcp.servers` or, as it was before, below `mcp`.
    pub(super) fn servers_of_opencode(&mut self, found: &mut Vec<Server>) {
        let is_server = |value: &Value| matches!(value["type"].as_str(), Some("local" | "remote"));
        for path in ["opencode.json", "opencode.jsonc", ".opencode/opencode.json", ".opencode/opencode.jsonc"] {
            let document = if self.has(path) { self.document(path) } else { None };
            let Some(servers) = document.as_ref().and_then(|document| document.get("mcp")?.as_object()) else {
                continue;
            };
            let mut add = |name: &String, pointer: String, value: &Value| {
                found.push(Server { name: name.clone(), path: path.to_owned(), pointer, value: value.clone() });
            };
            let nested = servers.get("servers").filter(|nested| !is_server(nested)).and_then(Value::as_object);
            for (name, value) in nested.into_iter().flatten() {
                add(name, format!("/mcp/servers/{}", escaped(name)), value);
            }
            for (name, value) in servers {
                if !matches!(name.as_str(), "servers" | "timeout") || is_server(value) {
                    add(name, format!("/mcp/{}", escaped(name)), value);
                }
            }
        }
    }

    /// The modules OpenCode loads: those in its folders, and what `package.json` names.
    pub(super) fn modules(&mut self, manifest: Option<&Map<String, Value>>) {
        let without_ending = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path);
            name.rsplit_once('.').map_or(name, |(name, _)| name).to_owned()
        };
        let is_module = |path: &&str| {
            let rest = path.strip_prefix(".opencode/").unwrap_or(path);
            let name = rest.strip_prefix("plugins/").or_else(|| rest.strip_prefix("plugin/")).unwrap_or_default();
            [".js", ".mjs", ".cjs", ".ts"].iter().any(|end| name.strip_suffix(end).is_some_and(|name| !name.is_empty()))
        };
        let mut modules: Vec<(String, String)> =
            self.files().filter(is_module).map(|path| (path.to_owned(), without_ending(path))).collect();
        let field = |name: &str| manifest.and_then(|manifest| manifest.get(name));
        let main = field("exports").and_then(|exports| exports.get("."));
        let main = match main {
            Some(Value::Object(ways)) => [ways.get("import"), ways.get("default")],
            main => [main, None],
        };
        for named in std::iter::once(field("main")).chain(main).flatten().filter_map(Value::as_str) {
            let path = plain(named);
            if !is_inside(path) {
                self.note("package.json", None, INVALID, "Native module entry is not a relative tree path");
            } else if !self.has(path) {
                self.note(path, None, MISSING, "Native module entry is missing");
            } else {
                let name = field("name").and_then(Value::as_str).map_or_else(|| without_ending(path), str::to_owned);
                match modules.iter_mut().find(|(known, _)| known == path) {
                    Some(known) => known.1 = name,
                    None => modules.push((path.to_owned(), name)),
                }
            }
        }
        let of_npm = self.source["kind"] == "npm";
        for (path, name) in modules {
            let target = if of_npm {
                let [package, version, integrity] =
                    ["locator", "version", "integrity"].map(|field| &self.source[field]);
                json!({ "kind": "npm", "package": package, "version": version, "integrity": integrity })
            } else {
                json!({ "kind": "file", "entry": path })
            };
            let entry = json!({
                "kind": "opencode-plugin", "id": format!("opencode-plugin:{path}"), "sourcePath": path,
                "sourceName": name, "target": target,
            });
            if is_entry(&entry) {
                self.made.entries.push(entry);
            } else {
                let message = "OpenCode npm plugin requires an exact version and sha512 integrity";
                self.note_of(&path, &name, INVALID, message);
            }
        }
    }

    /// Makes the `servers` connectors. Of several with one name the last one counts.
    pub(super) fn connectors(&mut self, mut servers: Vec<Server>) {
        // What a skill needs is there already when the plugin has a server that goes by its name.
        let known: BTreeSet<String> = servers.iter().map(|server| server.name.clone()).collect();
        servers.extend(
            std::mem::take(&mut self.needed_servers).into_iter().filter(|needed| !known.contains(&needed.name)),
        );
        let is_same = |a: &Server, b: &Server| (&a.path, &a.pointer) == (&b.path, &b.pointer);
        let mut found: Vec<Server> = Vec::new();
        for server in servers {
            match found.iter_mut().find(|known| is_same(known, &server)) {
                Some(known) => *known = server,
                None => found.push(server),
            }
        }
        let told = self.told_of_connectors();
        for (at, server) in found.iter().enumerate() {
            let counts = !found.iter().skip(at + 1).any(|later| later.name == server.name);
            let told = told.get(&server.name).filter(|told| is_told_well(told));
            if let Some(entry) = self.connector(server, told).filter(|_| counts) {
                self.made.entries.push(entry);
            }
        }
        self.ask_for_options();
        self.tell_of_connectors(&told);
    }

    fn connector(&mut self, server: &Server, told: Option<&Value>) -> Option<Value> {
        let Server { name, path, pointer, value } = server;
        // One that is said beside a skill stands in no document of the plugin.
        let (mut document, mut value) = (self.documents.get(path).cloned().unwrap_or_default(), value.clone());
        self.made.key_place = told.and_then(|told| declare_sign_in(&mut value, told));
        if let Some(said) = document.pointer_mut(pointer) {
            *said = value.clone();
        }
        let known = self.made.needs.clone();
        let mut aside = document.clone();
        // What it asks for is for what is started or reached of it in the end, which its own conversion says.
        let mut trial = Made::of_plugin();
        trial.key_place = self.made.key_place.clone();
        let trial = trial.server(&mut aside, name, path, pointer, "mcpServers", &value);
        self.made.receiver = trial.as_ref().map(receiver).unwrap_or_default();
        let mut written = document.clone();
        let made = self.made.server(&mut written, name, path, pointer, "mcpServers", &value);
        self.made.receiver = String::new();
        self.made.key_place = None;
        let holds_a_key = match made {
            // The file says it as it did, unless a key was in it.
            Ok(_) => known != self.made.needs,
            Err(_) => {
                self.note(path, Some(pointer), INVALID, "MCP definition has invalid connection fields");
                withhold(&mut written, pointer);
                written != document
            }
        };
        if holds_a_key && self.documents.contains_key(path) {
            self.documents.insert(path.clone(), written);
            self.changed.insert(path.clone());
        }
        made.ok()
    }

    /// Has the user asked for the sensitive options wherever the plugin uses them.
    fn ask_for_options(&mut self) {
        let mut used = Vec::new();
        for (path, document) in &self.documents {
            each_text(document, String::new(), &mut |text, pointer| {
                for part in text_parts(text, false) {
                    if let Some(option) = part.get("option").and_then(Value::as_str)
                        && self.options.get(option).is_some_and(|option| option["sensitive"] == true)
                    {
                        used.push((option.to_owned(), path.clone(), pointer.to_owned()));
                    }
                }
            });
        }
        for (option, file, pointer) in used {
            self.made.need(&option, &Field { component: PACKAGE, file: &file, pointer, sensitive: true }, None);
        }
    }

    // ── What the plugin tells this app of its connectors ─────────────────────────────────────

    fn told_of_connectors(&mut self) -> Map<String, Value> {
        let Some(document) = self.has(CONNECTORS).then(|| self.document(CONNECTORS)).flatten() else {
            return Map::new();
        };
        match document.get("connectors") {
            Some(Value::Object(told)) if document["schemaVersion"] == 1 => told.clone(),
            _ => {
                self.note(CONNECTORS, None, INVALID, "Invalid connector metadata");
                Map::new()
            }
        }
    }

    fn tell_of_connectors(&mut self, told: &Map<String, Value>) {
        let mut entries = std::mem::take(&mut self.made.entries);
        for entry in entries.iter_mut().filter(|entry| entry["kind"] == "mcp") {
            let name = entry["sourceName"].as_str().unwrap_or_default();
            let Some(told) = told.get(name) else { continue };
            let field = format!("/connectors/{}", escaped(name));
            let changed = Some(told).filter(|told| is_told_well(told));
            let changed = changed.and_then(|told| described(entry, told, &self.made.needs, &self.options));
            match changed.filter(|(entry, _)| is_entry(entry)) {
                Some((told, needs)) => (*entry, self.made.needs) = (told, needs),
                None => self.note(CONNECTORS, Some(&field), INVALID, "Invalid connector metadata"),
            }
        }
        self.made.entries = entries;
    }

    // ── Language servers ─────────────────────────────────────────────────────────────────────

    /// Those of `.lsp.json` first, then each manifest's: of two with one name the later one counts.
    pub(super) fn language_servers(&mut self) {
        let mut found: Vec<(String, Value)> = Vec::new();
        if self.has(".lsp.json") {
            self.language_servers_in(".lsp.json", ".lsp.json".into(), "", &mut found);
        }
        for (path, servers) in self.said("lspServers") {
            self.language_servers_in(path, servers, "/lspServers", &mut found);
        }
        self.made.entries.extend(found.into_iter().map(|(_, entry)| entry));
    }

    fn language_servers_in(&mut self, path: &str, value: Value, pointer: &str, found: &mut Vec<(String, Value)>) {
        match value {
            Value::String(file) => {
                let file = plain(&file);
                if !is_inside(file) {
                    let message = "Language server file must be package-relative";
                    self.note(path, Some(pointer), INVALID, message);
                } else if let Some(document) = self.document(file) {
                    self.language_servers_in(file, document, "", found);
                }
            }
            Value::Array(items) => {
                for (at, item) in items.into_iter().enumerate() {
                    self.language_servers_in(path, item, &format!("{pointer}/{at}"), found);
                }
            }
            Value::Object(servers) => {
                for (name, server) in servers {
                    let entry = json!({
                        "kind": "lsp", "id": format!("lsp:{path}#{name}"), "sourcePath": path, "sourceName": name,
                        "server": language_server(&server),
                    });
                    if !is_entry(&entry) {
                        let message = "Language server command, extensions or protocol fields are invalid";
                        self.note_of(path, &name, INVALID, message);
                        if let Some(note) = self.made.diagnostics.last_mut() {
                            note["field"] = format!("{pointer}/{}", escaped(&name)).into();
                        }
                        continue;
                    }
                    match found.iter_mut().find(|(known, _)| *known == name) {
                        Some(known) => known.1 = entry,
                        None => found.push((name, entry)),
                    }
                }
            }
            _ => self.note(path, Some(pointer), INVALID, "Language server definition must be an object"),
        }
    }
}

/// Every text in `value`, with where it is.
fn each_text(value: &Value, pointer: String, visit: &mut impl FnMut(&str, &str)) {
    match value {
        Value::String(text) => visit(text, &pointer),
        Value::Array(items) => {
            items.iter().enumerate().for_each(|(at, item)| each_text(item, format!("{pointer}/{at}"), visit));
        }
        Value::Object(fields) => {
            fields.iter().for_each(|(key, item)| each_text(item, format!("{pointer}/{}", escaped(key)), visit));
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// A language server as its entry has it, or null where the plugin says something else than the protocol does.
fn language_server(server: &Value) -> Value {
    let read = || {
        let server = server.as_object()?;
        let text = |field: &str| match server.get(field) {
            None => Some(None),
            Some(Value::String(text)) => Some(Some(text_parts(text, false))),
            Some(_) => None,
        };
        let command = string(server, "command").filter(|command| !command.is_empty())?;
        let args = server.get("args").map_or(Some(Vec::new()), |args| {
            args.as_array()?.iter().map(|part| Some(Value::from(text_parts(part.as_str()?, false)))).collect()
        })?;
        let env = server.get("env").map_or(Some(Map::new()), |env| {
            env.as_object()?
                .iter()
                .map(|(key, part)| Some((key.clone(), text_parts(part.as_str()?, false).into())))
                .collect()
        })?;
        let is = |field: &str| server.get(field).map_or(Some(true), Value::as_bool);
        let mut known = json!({
            "command": text_parts(command, false), "args": args, "extensionToLanguage": server.get("extensionToLanguage"),
            "transport": server.get("transport").cloned().unwrap_or_else(|| "stdio".into()), "env": env,
            "restartOnCrash": is("restartOnCrash")?, "diagnostics": is("diagnostics")?,
        });
        for field in ["startupTimeout", "shutdownTimeout", "requestTimeout", "maxRestarts"] {
            if let Some(value) = server.get(field) {
                known[field] = value.clone();
            }
        }
        for field in ["initializationOptions", "settings"] {
            let Some(value) = server.get(field) else { continue };
            let mut bindings = Map::new();
            each_text(value, String::new(), &mut |text, pointer| {
                let parts = text_parts(text, false);
                if parts.iter().any(|part| !part.is_string()) {
                    bindings.insert(pointer.to_owned(), parts.into());
                }
            });
            known[field] = json!({ "value": value, "bindings": bindings });
        }
        if let Some(folder) = text("workspaceFolder")? {
            known["workspaceFolder"] = folder.into();
        }
        Some(known)
    };
    read().unwrap_or_default()
}

// ── What the plugin tells this app of a connector (`.codepuppy-plugin/connectors.json`) ────────

/// Whether `told` says nothing but what can be told of a connector (`validConnectorMetadata`).
fn is_told_well(told: &Value) -> bool {
    let only = |value: &Value, known: &[&str]| {
        value.as_object().is_some_and(|fields| fields.keys().all(|key| known.contains(&key.as_str())))
    };
    let texts =
        |value: &Value, fields: &[&str]| fields.iter().all(|field| value.get(field).is_none_or(Value::is_string));
    let flag = |value: &Value, field: &str| value.get(field).is_none_or(Value::is_boolean);
    let auth = told.get("auth").is_none_or(|auth| match auth["mode"].as_str() {
        Some("none") => only(auth, &["mode"]),
        Some("oauth") => only(auth, &["mode", "required"]) && flag(auth, "required"),
        Some("secret") => {
            only(auth, &["mode", "env", "header", "label", "description", "helpUrl", "optional"])
                && texts(auth, &["env", "header", "label", "description", "helpUrl"])
                && flag(auth, "optional")
        }
        _ => false,
    });
    only(told, &["displayName", "shortDescription", "defaultEnabled", "auth", "localApp", "declaredTools"])
        && texts(told, &["displayName", "shortDescription"])
        && flag(told, "defaultEnabled")
        && told.get("localApp").is_none_or(|app| only(app, &["name", "bundleId", "loopbackPorts", "setup"]))
        && auth
}

/// The variable or header `told` has the key in.
fn key_place(told: &Value) -> Option<&str> {
    let auth = told.get("auth").filter(|auth| auth["mode"] == "secret")?;
    auth.get("header").or_else(|| auth.get("env"))?.as_str()
}

/// Has `server` say how its sign-in goes, as `told`; the variable or header that has its key.
fn declare_sign_in(server: &mut Value, told: &Value) -> Option<String> {
    let auth = told.get("auth").filter(|_| server.is_object())?;
    match auth["mode"].as_str()? {
        "oauth" if server["oauth"].is_object() => return None,
        "oauth" => {
            server["oauth"] = json!({});
            return None;
        }
        _ => server["oauth"] = Value::Bool(false),
    }
    let key = key_place(told)?;
    let field = match (auth.get("header"), server["type"].as_str()) {
        (Some(_), _) => "headers",
        (None, Some("local")) => "environment",
        (None, _) => "env",
    };
    if !server[field].is_object() {
        server[field] = json!({});
    }
    if server[field].get(key).is_none() {
        server[field][key] = format!("${{{key}}}").into();
    }
    Some(key.to_owned())
}

/// The connector `entry` as `told`, with all that is asked for (`applyConnectorMetadata`). `None` when it cannot be that.
fn described(
    entry: &Value,
    told: &Value,
    needs: &[Value],
    options: &Map<String, Value>,
) -> Option<(Value, Vec<Value>)> {
    let (mut entry, mut needs) = (entry.clone(), needs.to_vec());
    let is_local = entry["transport"] == "stdio";
    for field in ["displayName", "shortDescription"] {
        if let Some(text) = told.get(field) {
            entry["display"][field] = text.clone();
        }
    }
    for field in ["defaultEnabled", "declaredTools"] {
        if let Some(value) = told.get(field) {
            entry[field] = value.clone();
        }
    }
    if let Some(app) = told.get("localApp") {
        entry["localApp"] = json!({ "name": app["name"] });
        if let Some(bundle) = app.get("bundleId") {
            entry["localApp"]["bundleId"] = bundle.clone();
        }
        for field in ["loopbackPorts", "setup"] {
            if let Some(value) = app.get(field).filter(|_| is_local) {
                entry[field] = value.clone();
            }
        }
    }
    let Some(auth) = told.get("auth") else { return Some((entry, needs)) };
    let mode = auth["mode"].as_str()?;
    if !is_local && mode != "oauth" {
        entry["oauth"] = Value::Bool(false);
    }
    if !is_local && mode == "oauth" && entry["oauth"].is_object() {
        entry["oauth"]["required"] = (auth["required"] == true).into();
    }
    if mode != "secret" {
        return Some((entry, needs));
    }
    // It names one of the keys the connector gets anyway.
    let gets = needs_of(&entry, &needs, options);
    let place = key_place(told).map(|key| format!("/{}", escaped(key)));
    let is_there = |id: &&String| {
        let need = needs.iter().find(|need| need["id"] == id.as_str());
        let targets = need.and_then(|need| need["targets"].as_array()).into_iter().flatten();
        let mut targets = targets.filter(|target| target["file"] == entry["sourcePath"]);
        place.as_ref().is_none_or(|place| {
            targets.any(|target| target["pointer"].as_str().is_some_and(|pointer| pointer.ends_with(place.as_str())))
        })
    };
    let there: Vec<&String> = gets.iter().filter(is_there).collect();
    let id = match (there[..].first(), gets.first()) {
        (Some(id), _) if there.len() == 1 => (*id).clone(),
        (_, Some(id)) if gets.len() == 1 => id.clone(),
        _ => return None,
    };
    let need = needs.iter_mut().find(|need| need["id"] == id.as_str())?;
    for field in ["label", "description", "helpUrl", "optional"] {
        if let Some(value) = auth.get(field) {
            need[field] = value.clone();
        }
    }
    Some((entry, needs))
}

/// What of `needs` the connector `entry` gets (`entrySecretNeeds`), by its id.
fn needs_of(entry: &Value, needs: &[Value], options: &Map<String, Value>) -> Vec<String> {
    let mut named = BTreeSet::new();
    for (at, text) in entry_texts(entry) {
        parts_of(text, &at, &mut |part, _| {
            let of = |field: &str| part.get(field).and_then(Value::as_str);
            let of_option = of("option").and_then(|key| credential_of(key, options.get(key)?, needs));
            named.extend(of("secret").or(of_option).map(str::to_owned));
        });
    }
    let is_its =
        |need: &&Value| need["componentId"] == entry["id"] || need["id"].as_str().is_some_and(|id| named.contains(id));
    needs.iter().filter(is_its).filter_map(|need| Some(need["id"].as_str()?.to_owned())).collect()
}
