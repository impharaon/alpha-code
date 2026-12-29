//! What a plugin runs by itself: its hooks, and the monitors it keeps on.

use super::*;

/// The events a hook can wait for (`PLUGIN_HOOK_EVENTS` of the kernel's `plugin-hook-events.ts`).
const EVENTS: [&str; 26] = [
    "SessionStart",
    "UserPromptSubmit",
    "UserPromptExpansion",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "PermissionRequest",
    "SessionEnd",
    "Notification",
    "PermissionDenied",
    "FileChanged",
    "CwdChanged",
    "ConfigChange",
    "InstructionsLoaded",
    "SubagentStart",
    "SubagentStop",
    "TaskCreated",
    "TaskCompleted",
    "TeammateIdle",
    "PreCompact",
    "PostCompact",
    "Elicitation",
    "ElicitationResult",
    "PostToolBatch",
];
/// Those a prompt can wait for.
const EVENTS_OF_PROMPTS: [&str; 13] = [
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "PostToolBatch",
    "UserPromptSubmit",
    "UserPromptExpansion",
    "Stop",
    "SubagentStop",
    "PermissionDenied",
    "TaskCreated",
    "TaskCompleted",
    "TeammateIdle",
];
/// Those that never come here, and why (`UNAVAILABLE_PLUGIN_HOOKS`).
const NEVER: [(&str, &str); 5] = [
    ("PermissionDenied", "The host has no auto-mode model classifier rejection event"),
    ("CwdChanged", "Shell cwd does not persist between tool calls"),
    ("TaskCreated", "The host has no stable TaskCreate identity"),
    ("TaskCompleted", "The host has no stable TaskUpdate completion identity"),
    ("TeammateIdle", "The host has no named team member lifecycle"),
];
/// Where a plugin has its monitors when its manifest names no other place.
const FILE: &str = "monitors/monitors.json";
/// Seconds a command and a prompt may take when the plugin says nothing.
const COMMAND_SECONDS: u32 = 600;
const PROMPT_SECONDS: u32 = 30;

/// What the hooks of one plugin have in common while they are read.
#[derive(Default)]
struct Hooks {
    /// How many there are, which is the order they run in.
    count: u64,
    /// The files that were read, and for which part.
    files: BTreeSet<(String, String)>,
}

impl Reading<'_> {
    pub(super) fn hooks(&mut self) {
        let mut hooks = Hooks::default();
        let for_all = json!({ "kind": "package" });
        // The marketplace replaces what the manifest has for an event, and adds the rest.
        let added = self.manifests.iter().find(|manifest| manifest.is_added);
        let added = added.and_then(|manifest| manifest.value.get("hooks")).filter(|added| added.is_object());
        let added = added.map(|added| added.get("hooks").filter(|inner| inner.is_object()).unwrap_or(added));
        let replaced: BTreeSet<String> =
            added.and_then(Value::as_object).into_iter().flat_map(Map::keys).cloned().collect();
        if self.has("hooks/hooks.json") {
            self.hooks_in(&mut hooks, "hooks/hooks.json", "hooks/hooks.json".into(), &for_all, &replaced);
        }
        let said: Vec<_> = self
            .manifests
            .iter()
            .filter_map(|one| Some((one.path, one.is_added, one.value.get("hooks")?.clone())))
            .collect();
        for (path, is_added, value) in said {
            let replaced = if is_added { &BTreeSet::new() } else { &replaced };
            self.hooks_in(&mut hooks, path, value, &for_all, replaced);
        }
        for (path, value, scope) in std::mem::take(&mut self.hooks_of_texts) {
            self.hooks_in(&mut hooks, &path, value, &scope, &BTreeSet::new());
        }
    }

    fn hooks_in(&mut self, hooks: &mut Hooks, path: &str, value: Value, scope: &Value, replaced: &BTreeSet<String>) {
        if path == ENTRY && !value.is_object() {
            let message = "Hooks in a marketplace entry must be an inline object";
            return self.note(path, Some("/hooks"), NOT_HERE, message);
        }
        let definition = match value {
            Value::Object(definition) => definition,
            Value::Array(items) => {
                return items.into_iter().for_each(|item| self.hooks_in(hooks, path, item, scope, replaced));
            }
            Value::String(file) => {
                let file = plain(&file);
                if !is_inside(file) {
                    return self.note(path, None, INVALID, "Hook file must be package-relative");
                }
                if hooks.files.insert((file.to_owned(), scope.to_string()))
                    && let Some(document) = self.document(file)
                {
                    self.hooks_in(hooks, file, document, scope, replaced);
                }
                return;
            }
            _ => return self.note(path, None, INVALID, "Hook definition must be an object"),
        };
        if definition.contains_key("modules") {
            let message = "In-process Claude hook modules require the Claude UI host";
            self.note(path, None, NOT_HERE, message);
        }
        let events = match definition.get("hooks") {
            Some(Value::Object(events)) => events,
            _ => &definition,
        };
        for (name, groups) in events {
            if matches!(name.as_str(), "modules" | "description") || replaced.contains(name) {
                continue;
            }
            let Some(groups) = groups.as_array().filter(|_| EVENTS.contains(&name.as_str())) else {
                self.note_of(path, name, INVALID, "Hook event definition is invalid");
                continue;
            };
            for (at, group) in groups.iter().enumerate() {
                let Some(handlers) = group.get("hooks").and_then(Value::as_array) else {
                    self.note_of(path, name, INVALID, "Hook group is invalid");
                    continue;
                };
                for (number, handler) in handlers.iter().enumerate() {
                    let of_part = scope.get("entryId").and_then(Value::as_str).map(|part| format!("{part}/"));
                    let id = format!("hook:{path}#{}{name}/{at}/{number}", of_part.unwrap_or_default());
                    let hook = hook(name, group, handler).and_then(|mut hook| {
                        // One that cannot run keeps its place, as in the kernel.
                        hook["order"] = hooks.count.into();
                        hook["scope"] = scope.clone();
                        hooks.count += 1;
                        does(name, handler, &mut hook).map(|()| hook)
                    });
                    match hook {
                        Ok(hook) => {
                            self.made.entries.push(json!({
                                "kind": "hook", "id": id, "sourcePath": path, "sourceName": name, "hook": hook,
                            }));
                            if let Some((_, why)) = NEVER.iter().find(|(event, _)| event == name) {
                                self.note_of(path, name, "unavailable-trigger", why);
                            }
                        }
                        Err((code, message)) => self.note_of(path, name, code, message),
                    }
                }
            }
        }
    }

    pub(super) fn monitors(&mut self) {
        let said = self.said("experimental");
        let mut said: Vec<(&str, Value)> =
            said.into_iter().filter_map(|(path, said)| Some((path, said.get("monitors")?.clone()))).collect();
        if said.is_empty() && self.has(FILE) {
            said.push((FILE, FILE.into()));
        }
        let mut found: Vec<(String, Value)> = Vec::new();
        for (path, value) in said {
            let file = value.as_str().map(|file| plain(file).to_owned());
            let path = file.as_deref().unwrap_or(path);
            let monitors = match &file {
                None => value,
                Some(file) if !is_inside(file) => {
                    self.note(path, None, INVALID, "Monitor file must be package-relative");
                    continue;
                }
                Some(file) => match self.file(file) {
                    None => {
                        self.note(path, None, MISSING, "Declared monitor file is missing");
                        continue;
                    }
                    Some(content) => serde_json::from_slice(content).unwrap_or_default(),
                },
            };
            let Value::Array(monitors) = monitors else {
                self.note(path, None, INVALID, "Monitor definition must be an array");
                continue;
            };
            for monitor in monitors {
                let Some((name, entry)) = monitor_entry(path, &monitor) else {
                    let message = "Monitor name, command, description or trigger is invalid";
                    self.note(path, None, INVALID, message);
                    continue;
                };
                match found.iter_mut().find(|(known, _)| *known == name) {
                    Some(known) => known.1 = entry,
                    None => found.push((name, entry)),
                }
            }
        }
        self.made.entries.extend(found.into_iter().map(|(_, entry)| entry));
    }
}

fn monitor_entry(path: &str, monitor: &Value) -> Option<(String, Value)> {
    let text = |field: &str| monitor.get(field).and_then(Value::as_str);
    let name = text("name").filter(|name| !name.is_empty())?;
    let when = match monitor.get("when") {
        None => json!({ "kind": "always" }),
        Some(when) if when == "always" => json!({ "kind": "always" }),
        Some(when) => {
            let skill = when.as_str()?.strip_prefix("on-skill-invoke:").filter(|skill| !skill.is_empty())?;
            json!({ "kind": "skill", "sourceName": skill })
        }
    };
    let entry = json!({
        "kind": "monitor", "id": format!("monitor:{path}#{name}"), "sourcePath": path, "sourceName": name,
        "command": text_parts(text("command")?, false), "description": text("description")?, "when": when,
    });
    Some((name.to_owned(), entry))
}

/// What keeps something from being a hook: the code and the words of its note.
type NoHook = (&'static str, &'static str);

/// When the hook `handler` waits for `event`, and for how long it may run; or what keeps it from being one.
fn hook(event: &str, group: &Value, handler: &Value) -> Result<Value, NoHook> {
    let text = |field: &str| handler.get(field).and_then(Value::as_str);
    let kind = text("type").filter(|kind| matches!(*kind, "command" | "prompt"));
    let kind = kind.ok_or((NOT_HERE, "Hook handler protocol is unsupported"))?;
    let seconds = match handler.get("timeout") {
        None if kind == "prompt" => PROMPT_SECONDS.into(),
        None => COMMAND_SECONDS.into(),
        Some(seconds) if seconds.as_f64().is_some_and(|seconds| seconds > 0.0) => seconds.clone(),
        Some(_) => return Err((INVALID, "Hook timeout must be positive")),
    };
    let mut hook = json!({
        "event": event, "type": kind, "timeoutSeconds": seconds,
        "onFailure": if text("onFailure") == Some("block") { "block" } else { "continue" },
    });
    for (field, value) in [("matcher", group.get("matcher")), ("if", handler.get("if"))] {
        if let Some(value) = value.filter(|value| value.is_string()) {
            hook[field] = value.clone();
        }
    }
    Ok(hook)
}

/// Has `hook` say what `handler` does at `event`.
fn does(event: &str, handler: &Value, hook: &mut Value) -> Result<(), NoHook> {
    let text = |field: &str| handler.get(field).and_then(Value::as_str);
    let is = |field: &str| handler.get(field) == Some(&Value::Bool(true));
    if hook["type"] == "prompt" {
        if !EVENTS_OF_PROMPTS.contains(&event) {
            return Err((NOT_HERE, "Prompt hooks have no source protocol for this event"));
        }
        hook["prompt"] = text_parts(text("prompt").ok_or((INVALID, "Hook prompt is missing"))?, true).into();
        hook["continueOnBlock"] = is("continueOnBlock").into();
        if let Some(model) = text("model").and_then(model_hint) {
            hook["model"] = model;
        }
        return Ok(());
    }
    let invalid = (INVALID, "Hook command or arguments are invalid");
    hook["command"] = text_parts(text("command").ok_or(invalid)?, false).into();
    if let Some(args) = handler.get("args") {
        let args = args.as_array().and_then(|args| args.iter().map(Value::as_str).collect::<Option<Vec<_>>>());
        hook["args"] = args.ok_or(invalid)?.into_iter().map(|part| Value::from(text_parts(part, false))).collect();
    }
    hook["async"] = is("async").into();
    hook["asyncRewake"] = is("asyncRewake").into();
    Ok(())
}
