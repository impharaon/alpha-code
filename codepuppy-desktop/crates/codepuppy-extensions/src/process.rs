//! The process a connector of a package is started as on this computer: its command, folder, variables and
//! time limits with every option, credential and path of the package filled in.
//!
//! This is what the published host tells the engine (`bindPluginMcp` of
//! `packages/ext/host/shared/plugin-mcp-config.ts` and `projectServerConfig` of
//! `packages/ext/src/engine-transforms.ts`), held to it by `testdata/generate-local-processes.ts`. What
//! only that host can hand out is not there to be filled in, and a connector that needs it is refused by
//! the name of what is missing: nothing is started with a placeholder in its command.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use codepuppy_contracts::primitives::Redacted;
use serde_json::{Map, Value};

use crate::mirrors::DownloadMirrors;
use crate::settings::credential_of;

/// The package a connector belongs to, as it is installed.
#[derive(Clone, Copy, Debug)]
pub struct ProcessPackage<'a> {
    /// It came with the app, whose own packages are told nothing of where they are.
    pub is_bundled: bool,
    pub root: &'a str,
    /// Where it keeps its own data, which outlives its versions.
    pub data: &'a str,
    /// This computer's executable names and their paths below `root`.
    pub executables: Option<&'a BTreeMap<String, String>>,
    pub option_defs: Option<&'a Map<String, Value>>,
    /// What the user set.
    pub options: &'a BTreeMap<String, Value>,
    /// The credentials the definition asks for, as it declares them.
    pub needs: &'a [Value],
}

/// What this app has itself for the connectors it starts. An installation may carry none of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppPlaces {
    pub node: Option<String>,
    pub office_python: Option<String>,
    /// Told to the packages of the app alone, as the next one is.
    pub resources: Option<String>,
    /// Where the connector at hand keeps what it can fetch again.
    pub cache_root: Option<String>,
}

/// What a process is started from besides its package.
pub struct Surroundings<'a> {
    /// The project folder it works in.
    pub project: &'a str,
    /// The version chosen for an entry that names none.
    pub version: Option<&'a str>,
    /// The values of the package's credentials, by the id of each.
    pub credentials: &'a BTreeMap<String, Redacted<String>>,
    /// The variables of this process.
    pub variable: &'a dyn Fn(&str) -> Option<String>,
    pub app: &'a AppPlaces,
    /// Where it downloads from, if not where everybody does.
    pub mirrors: Option<&'a DownloadMirrors>,
}

/// How long the parts of a connection may take. What is not said is left to whoever starts it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessTimeouts {
    pub startup_ms: Option<u64>,
    pub catalog_ms: Option<u64>,
    pub execution_ms: Option<u64>,
}

/// A process that is ready to be started.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalProcess {
    pub command: Vec<String>,
    pub folder: Option<String>,
    pub environment: BTreeMap<String, String>,
    pub timeouts: ProcessTimeouts,
}

impl std::fmt::Debug for LocalProcess {
    /// Not what it is started with: a credential may be in any of it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalProcess").field("arguments", &self.command.len()).finish_non_exhaustive()
    }
}

/// Why a connector cannot be started yet. It names what is missing, never a value.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProcessRefusal {
    /// The user has not entered it, or what they entered does not fit it.
    #[error("missing-config: {0}")]
    NotSet(String),
    /// This computer, or this app, does not have it.
    #[error("dependency-missing: {0}")]
    NotHere(String),
    #[error("the entry is not a process this app starts")]
    NotAProcess,
}

/// `RUNNER_FIRST_FETCH_STARTUP_MS`: how long a runner that fetches its package first may take to start.
const FIRST_FETCH_MS: u64 = 300_000;
/// The runners that fetch as they start. The engine prepares what `npx` and `uvx` run beforehand.
const FETCHING_RUNNERS: [&str; 2] = ["bunx", "pnpx"];

struct Fill<'a> {
    package: ProcessPackage<'a>,
    around: &'a Surroundings<'a>,
}

/// The process the connector `entry` of `package` is started as.
pub fn local_process(
    entry: &Value,
    package: ProcessPackage<'_>,
    around: &Surroundings<'_>,
) -> Result<LocalProcess, ProcessRefusal> {
    // An official recipe is run by the published host itself. A container has a command as well: the engine asks
    // this app to run the image it names.
    let of_its_own = ["url", "officialRecipe"].iter().all(|field| entry.get(field).is_none());
    let command = entry.get("command").and_then(Value::as_array).filter(|command| of_its_own && !command.is_empty());
    let command = command.ok_or(ProcessRefusal::NotAProcess)?;
    let fill = Fill { package, around };

    let mut own = BTreeMap::new();
    for forwarded in entry.get("forwardEnvironment").and_then(Value::as_array).into_iter().flatten() {
        let name = forwarded.get("name").and_then(Value::as_str).unwrap_or_default();
        if forwarded.get("source").and_then(Value::as_str) == Some("remote") {
            return Err(ProcessRefusal::NotHere(name.to_owned()));
        }
        own.extend((around.variable)(name).map(|value| (name.to_owned(), value)));
    }
    let mut filled = command.iter().map(|text| fill.text(text)).collect::<Result<Vec<_>, _>>()?;
    if let (Some(floating), Some(version)) = (entry.get("floatingVersion"), around.version) {
        select_version(&mut filled, command, floating, version);
    }
    for (name, text) in entry.get("environment").and_then(Value::as_object).into_iter().flatten() {
        match fill.text(text) {
            Ok(value) => {
                own.insert(name.clone(), value);
            }
            Err(ProcessRefusal::NotSet(field) | ProcessRefusal::NotHere(field)) if fill.is_optional(text, &field) => {}
            Err(refusal) => return Err(refusal),
        }
    }
    let folder = entry.get("cwd").map(|text| fill.text(text)).transpose()?;
    // What the entry says itself counts over what every process of the package is told.
    let mut environment = fill.told()?;
    environment.extend(own);
    if let Some(mirrors) = around.mirrors.filter(|_| DownloadMirrors::serve(entry, package.is_bundled)) {
        mirrors.tell(&mut environment, around.variable);
    }
    let timeouts = timeouts(entry, filled.first());
    Ok(LocalProcess { command: filled, folder, environment, timeouts })
}

fn timeouts(entry: &Value, program: Option<&String>) -> ProcessTimeouts {
    // The engine takes whole milliseconds, and no limit that nothing could keep.
    let limit = |value: &Value| value.as_u64().filter(|limit| *limit > 0);
    let whole = entry.get("timeoutMs").and_then(limit);
    let part = |field: &str| entry.get("timeouts").and_then(|parts| limit(parts.get(field)?)).or(whole);
    let program = program.map(Path::new).and_then(Path::file_name);
    let is_fetched = program.is_some_and(|program| FETCHING_RUNNERS.iter().any(|runner| program == *runner));
    let says_nothing = entry.get("timeoutMs").is_none() && entry.get("timeouts").is_none();
    ProcessTimeouts {
        startup_ms: part("startupMs").or((says_nothing && is_fetched).then_some(FIRST_FETCH_MS)),
        catalog_ms: part("catalogMs"),
        execution_ms: part("executionMs"),
    }
}

/// Puts the chosen version where the entry names a package without one.
fn select_version(filled: &mut [String], command: &[Value], floating: &Value, version: &str) {
    let at = floating.get("commandIndex").and_then(Value::as_u64).and_then(|at| usize::try_from(at).ok());
    let token = floating.get("token").and_then(Value::as_str);
    let (Some(argument), Some(token)) = (at.and_then(|at| filled.get_mut(at)), token) else { return };
    let is_npm = command.first().and_then(|text| text.get(0)).and_then(Value::as_str) == Some("npx");
    *argument = if is_npm {
        // A scoped name begins with the sign that also ends every other one.
        let versioned = token.rfind('@').filter(|at| *at > 0 && !token.get(at + 1..).unwrap_or_default().contains('/'));
        format!("{}@{version}", versioned.and_then(|at| token.get(..at)).unwrap_or(token))
    } else {
        format!("{}=={version}", token.split("==").next().unwrap_or(token))
    };
}

impl Fill<'_> {
    fn credential(&self, id: &str) -> Option<String> {
        self.around.credentials.get(id).map(|value| value.expose_secret().clone())
    }

    /// What the option `key` is set to, as text. `None` when it is not set and the package can do without.
    fn option(&self, key: &str) -> Result<Option<String>, ProcessRefusal> {
        let Some(definition) = self.package.option_defs.and_then(|options| options.get(key)) else { return Ok(None) };
        let of = definition.get("type").and_then(Value::as_str).unwrap_or_default();
        let unfit = || ProcessRefusal::NotSet(key.to_owned());
        let set = self.package.options.get(key).or_else(|| definition.get("default"));
        let value = match set.map(|value| (value, value.get("secret").and_then(Value::as_str))) {
            Some((_, Some(id))) => match self.credential(id) {
                Some(value) if of == "string" => Some(Value::String(value)),
                Some(value) => Some(serde_json::from_str(&value).map_err(|_| unfit())?),
                None => None,
            },
            Some((value, None)) => Some(value.clone()),
            None => None,
        };
        match (value, of) {
            (None, _) if definition.get("required").and_then(Value::as_bool) == Some(true) => Err(unfit()),
            (None, _) => Ok(None),
            (Some(Value::String(value)), "string") => Ok(Some(value)),
            (Some(Value::Bool(value)), "boolean") => Ok(Some(value.to_string())),
            (Some(Value::Number(value)), "number") => Ok(Some(number(&value))),
            _ => Err(unfit()),
        }
    }

    /// The variables every process of the package is told: where it is, where its data goes and what it is set to.
    fn told(&self) -> Result<BTreeMap<String, String>, ProcessRefusal> {
        let mut told = BTreeMap::new();
        if !self.package.is_bundled {
            told.insert("CLAUDE_PLUGIN_ROOT".to_owned(), self.package.root.to_owned());
            told.insert("CLAUDE_PLUGIN_DATA".to_owned(), self.package.data.to_owned());
        }
        let name = |key: &str| format!("CLAUDE_PLUGIN_OPTION_{}", key.to_uppercase());
        let options: Vec<&String> = self.package.option_defs.into_iter().flatten().map(|(key, _)| key).collect();
        for key in &options {
            // Two options that would share a variable are in none.
            if options.iter().filter(|other| name(other) == name(key)).count() == 1 {
                told.extend(self.option(key)?.map(|value| (name(key), value)));
            }
        }
        Ok(told)
    }

    /// One text of the definition with everything in it filled in.
    fn text(&self, text: &Value) -> Result<String, ProcessRefusal> {
        let parts = text.as_array().ok_or(ProcessRefusal::NotAProcess)?;
        parts.iter().map(|part| self.part(part)).collect()
    }

    fn part(&self, part: &Value) -> Result<String, ProcessRefusal> {
        let named = |field: &str| part.get(field).and_then(Value::as_str);
        let not_set = |name: &str| ProcessRefusal::NotSet(name.to_owned());
        let not_here = |name: &str| ProcessRefusal::NotHere(name.to_owned());
        if let Some(text) = part.as_str() {
            return Ok(text.to_owned());
        }
        if let Some(id) = named("secret") {
            return self.credential(id).ok_or_else(|| not_set(id));
        }
        if let Some(key) = named("option") {
            return self.option(key)?.ok_or_else(|| not_set(key));
        }
        if let Some(name) = named("executable") {
            let path = self.package.executables.and_then(|here| here.get(name));
            let path = path.and_then(|path| below(self.package.root, path));
            return path.ok_or_else(|| not_here(&format!("executable:{name}")));
        }
        if let Some(name) = part.pointer("/environment/name").and_then(Value::as_str) {
            if let Some(value) = (self.around.variable)(name) {
                return Ok(value);
            }
            let default = part.pointer("/environment/default").ok_or_else(|| not_here(name))?;
            // A variable that was replaced by a credential nobody entered: it is the variable that is missing.
            let replaced = default.as_array().and_then(|parts| if parts.len() == 1 { parts.first() } else { None });
            let replaced = replaced.and_then(|part| part.get("secret").and_then(Value::as_str));
            if replaced.is_some_and(|id| self.credential(id).is_none()) {
                return Err(not_here(name));
            }
            return self.text(default);
        }
        let (app, is_bundled) = (self.around.app, self.package.is_bundled);
        let of_the_app = |name: &str, place: &Option<String>| place.clone().ok_or_else(|| not_here(name));
        match named("binding") {
            Some(name @ "bundledNode") => of_the_app(name, &app.node),
            Some(name @ "bundledOfficePython") => of_the_app(name, &app.office_python),
            Some(name @ "appResources") if is_bundled => of_the_app(name, &app.resources),
            Some(name @ "firstPartyCacheRoot") if is_bundled => of_the_app(name, &app.cache_root),
            Some("pluginRoot") => Ok(self.package.root.to_owned()),
            Some("projectDir") => Ok(self.around.project.to_owned()),
            Some("pluginData") => Ok(self.package.data.to_owned()),
            other => Err(not_here(other.unwrap_or("binding"))),
        }
    }

    /// Whether the package said that it can do without `field`, which `text` needs. No `field` stands for
    /// whatever is in it.
    fn is_optional(&self, text: &Value, field: &str) -> bool {
        let named = |of: &str| field.is_empty() || of == field;
        let optional = |id: Option<&str>| {
            let mut needs = self.package.needs.iter().filter(|need| need.get("id").and_then(Value::as_str) == id);
            id.is_some() && needs.any(|need| need.get("optional").and_then(Value::as_bool) == Some(true))
        };
        text.as_array().into_iter().flatten().any(|part| {
            if let Some(id) = part.get("secret").and_then(Value::as_str) {
                return named(id) && optional(Some(id));
            }
            if let Some(key) = part.get("option").and_then(Value::as_str) {
                let definition = self.package.option_defs.and_then(|options| options.get(key));
                return named(key)
                    && definition.is_some_and(|option| optional(credential_of(key, option, self.package.needs)));
            }
            let name = part.pointer("/environment/name").and_then(Value::as_str);
            let within = if name == Some(field) { "" } else { field };
            part.pointer("/environment/default").is_some_and(|default| self.is_optional(default, within))
        })
    }
}

/// A number as the engine's language writes it: a whole one has no decimals.
fn number(value: &serde_json::Number) -> String {
    let whole = value.as_f64().filter(|value| value.fract() == 0.0 && value.abs() < 1e21);
    whole.map_or_else(|| value.to_string(), |value| format!("{value:.0}"))
}

/// The file at `path`, which has forward slashes, below `root`; `None` for one that leaves it.
fn below(root: &str, path: &str) -> Option<String> {
    let inside = Path::new(path).components().all(|part| matches!(part, Component::Normal(_)));
    let full = path.split('/').fold(Path::new(root).to_path_buf(), |full, part| full.join(part));
    inside.then(|| full.to_string_lossy().into_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::Sha256Digest;
    use serde_json::json;

    use super::*;

    /// What the published host starts, as `testdata/generate-local-processes.ts` recorded it.
    #[test]
    fn a_connector_is_started_as_the_published_host_starts_it_or_refused_by_the_same_name() {
        let recorded: Value = serde_json::from_str(include_str!("../testdata/local-processes.json")).unwrap();
        let place = |field: &str| recorded["package"][field].as_str().unwrap();
        let of_package = Sha256Digest::hash_bytes(place("id").as_bytes()).to_hex();
        let data = format!("{}/opencode/plugin-data/{of_package}", place("dataHome"));
        let cases = recorded["cases"].as_object().unwrap();
        assert!(cases.len() > 30);
        for (name, case) in cases {
            let texts = |field: &str| -> BTreeMap<String, String> {
                case.get(field).map(|table| serde_json::from_value(table.clone()).unwrap()).unwrap_or_default()
            };
            let options: BTreeMap<String, Value> =
                case.get("options").map(|table| serde_json::from_value(table.clone()).unwrap()).unwrap_or_default();
            let executables = case.get("executables").map(|_| texts("executables"));
            let credentials = texts("credentials").into_iter().map(|(id, value)| (id, Redacted::new(value))).collect();
            let variables = texts("variables");
            let package = ProcessPackage {
                is_bundled: case["provider"] == "bundled",
                root: place("root"),
                data: &data,
                executables: executables.as_ref(),
                option_defs: case.get("optionDefs").and_then(Value::as_object),
                options: &options,
                needs: case.get("secrets").and_then(Value::as_array).map_or(&[], Vec::as_slice),
            };
            let of_app = |field: &str| case.get("app")?.get(field)?.as_str().map(str::to_owned);
            let app = AppPlaces {
                node: of_app("node"),
                office_python: of_app("resources").map(|resources| resources + "/office-runtime/bin/python3"),
                resources: of_app("resources"),
                cache_root: of_app("cacheRoot"),
            };
            let around = Surroundings {
                project: place("project"),
                version: case.get("version").and_then(Value::as_str),
                credentials: &credentials,
                variable: &|name| variables.get(name).cloned(),
                app: &app,
                mirrors: None,
            };
            let told = match local_process(&case["entry"], package, &around) {
                Err(refusal) => json!({ "refused": refusal.to_string() }),
                Ok(process) => {
                    let LocalProcess { command, folder, environment, timeouts } = process;
                    let mut config = json!({ "type": "local", "command": command, "environment": environment });
                    if let Some(folder) = folder {
                        config["cwd"] = json!(folder);
                    }
                    let ProcessTimeouts { startup_ms, catalog_ms, execution_ms } = timeouts;
                    for (field, limit) in
                        [("startup", startup_ms), ("catalog", catalog_ms), ("execution", execution_ms)]
                    {
                        if let Some(limit) = limit {
                            config["timeout"][field] = json!(limit);
                        }
                    }
                    json!({ "config": config })
                }
            };
            let expected = match case.get("config") {
                Some(config) => json!({ "config": config }),
                None => json!({ "refused": case["refused"] }),
            };
            assert_eq!(told, expected, "{name}");
        }
    }

    #[test]
    fn what_is_no_process_of_the_users_computer_is_not_made_one_and_a_path_stays_in_its_package() {
        let (options, credentials) = (BTreeMap::new(), BTreeMap::new());
        let executables = BTreeMap::from([("up".to_owned(), "../../bin/sh".to_owned())]);
        let package = ProcessPackage {
            is_bundled: false,
            root: "/packages/one",
            data: "/data",
            executables: Some(&executables),
            option_defs: None,
            options: &options,
            needs: &[],
        };
        let around = Surroundings {
            project: "/work",
            version: None,
            credentials: &credentials,
            variable: &|_| None,
            app: &AppPlaces::default(),
            mirrors: None,
        };
        let start = |entry: Value| local_process(&entry, package, &around);
        for entry in [
            json!({ "url": ["https://a.example/mcp"] }),
            json!({ "command": [["one"]], "officialRecipe": "one" }),
            json!({ "command": [] }),
        ] {
            assert_eq!(start(entry.clone()), Err(ProcessRefusal::NotAProcess), "{entry}");
        }
        let leaves = start(json!({ "command": [[{ "executable": "up" }]] }));
        assert_eq!(leaves, Err(ProcessRefusal::NotHere("executable:up".to_owned())));
        let process = start(json!({ "command": [["one"], ["FAKE-key"]] })).unwrap();
        assert!(!format!("{process:?}").contains("FAKE-"), "{process:?}");
    }

    /// The variables of a connector that names a registry itself, and of one that does not.
    #[test]
    fn a_connector_is_told_where_it_downloads_from_unless_it_says_that_itself() {
        let (options, credentials) = (BTreeMap::new(), BTreeMap::new());
        let of = |is_bundled| ProcessPackage {
            is_bundled,
            root: "/packages/one",
            data: "/data",
            executables: None,
            option_defs: None,
            options: &options,
            needs: &[],
        };
        let told = |entry: &Value, is_bundled, mirrors| {
            let around = Surroundings {
                project: "/work",
                version: None,
                credentials: &credentials,
                variable: &|_| None,
                app: &AppPlaces::default(),
                mirrors,
            };
            local_process(entry, of(is_bundled), &around).unwrap().environment.remove("npm_config_registry")
        };
        let silent = json!({ "command": [["npx"], ["notes-mcp"]] });
        let own =
            json!({ "command": [["npx"], ["notes-mcp"]], "environment": { "npm_config_registry": ["https://own"] } });
        let in_china = DownloadMirrors::of("zh");
        assert_eq!(told(&silent, false, in_china).as_deref(), Some("https://registry.npmmirror.com"));
        assert_eq!(told(&own, false, in_china).as_deref(), Some("https://own"));
        assert_eq!([told(&silent, false, None), told(&silent, true, in_china)], [None, None]);
    }
}
