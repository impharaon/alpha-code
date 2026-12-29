//! What a definition says of where its package came from: the place, what of the original does not run here, and by
//! what it is the same extension as one from elsewhere (`installedPackagePresentation`, `pluginRuntimeIdentity` and
//! `planConvertedInstall` of `packages/ui-mac`).

use std::collections::BTreeSet;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Value, json};

use crate::admission::canonical_json;
use crate::catalog_shelf::CatalogShelf;
use crate::conversion::ConversionRefusal;
use crate::conversion::local::ConvertedLocal;
use crate::facts::PackageFacts;

/// How the user came by a package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceKind {
    /// From the catalogue, or with the app.
    #[default]
    Catalog,
    /// They typed it.
    Own,
    Folder,
    Git,
    /// From a list of plugins for Claude, or for Codex.
    ClaudeMarket,
    CodexMarket,
    Npm,
    Registry,
}

impl SourceKind {
    /// What the `source` of a definition says it is.
    pub(crate) fn of(source: &Value) -> Self {
        let of = |field: &str| source.get(field).and_then(Value::as_str).unwrap_or_default();
        match (of("kind"), of("ecosystem")) {
            ("created", _) => Self::Own,
            ("folder", _) => Self::Folder,
            ("git", _) => Self::Git,
            ("marketplace", "codex") => Self::CodexMarket,
            ("marketplace", _) => Self::ClaudeMarket,
            ("npm", _) => Self::Npm,
            ("mcp-registry", _) => Self::Registry,
            _ => Self::Catalog,
        }
    }
}

/// Why something of the original does not run here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotRunningReason {
    Definition,
    Missing,
    /// It is known by a number that names no service.
    AppId,
    /// Its code runs in no engine of ours.
    ForeignCode,
    /// It waits for something that never happens here.
    Trigger,
    /// It needs what this app does not speak.
    Protocol,
    Setting,
}

/// Something of the original that does not run here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotRunning {
    pub name: String,
    pub reason: NotRunningReason,
}

impl NotRunning {
    /// What one of the `diagnostics` of a definition says does not run; `None` for one that says something else.
    pub(crate) fn of(note: &Value) -> Option<Self> {
        let of = |field: &str| note.get(field).and_then(Value::as_str);
        let reason = match of("code")? {
            "invalid-definition" => NotRunningReason::Definition,
            "missing-entry" => NotRunningReason::Missing,
            "unresolved-app-id" => NotRunningReason::AppId,
            "native-js-plugin" => NotRunningReason::ForeignCode,
            "unavailable-trigger" => NotRunningReason::Trigger,
            "unsupported-host-capability" => NotRunningReason::Protocol,
            "unsupported-setting" => NotRunningReason::Setting,
            _ => return None,
        };
        let name = of("sourceName").or_else(|| of("path")?.rsplit('/').next())?;
        Some(Self { name: name.to_owned(), reason })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provenance {
    pub kind: SourceKind,
    /// The place itself, for whoever wants to know which.
    pub place: String,
    /// All that the definition says of where it came from. Nothing for one that stays where it is and is read there.
    pub(crate) source: Value,
    pub not_running: Vec<NotRunning>,
    /// What it runs, as far as that tells it from others. A connector the user typed is told from everything.
    runs: Option<String>,
    /// What each of its connectors is called, with all that it is started with or reached by; `None` where what it says
    /// is not all there is to it.
    starts: BTreeSet<(String, Option<String>)>,
    /// The files of what of it is no connector.
    carries: BTreeSet<Sha256Digest>,
}

/// What an extension that somebody got from elsewhere is installed as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstalledAs {
    /// The one of the catalogue: it is the same, and lacks nothing of it.
    Listed(PackageId),
    /// In place of this one, which came from elsewhere too.
    Instead(PackageId),
    Itself,
}

impl InstalledAs {
    /// What `found` is installed as beside what is `installed` from elsewhere. One the user pointed at is not the one
    /// of the catalogue as soon as anything in it reads or is started differently, or it brings a key which that one
    /// would ask for: the released client went by the names of its skills and by which package a connector starts, and
    /// installed the catalogue's in place of somebody's own version. What the assistant calls the connectors of one it
    /// made tells that from none: it thought of the name, and the user never chose it.
    ///
    /// One that is there, for whichever project, follows the place it is from. What the assistant made is from no place:
    /// it is the one of the catalogue as soon as it is the same, and one before it of its name only where this one goes,
    /// as `is_here` says of an id. In another project that name stands for something else.
    pub fn of<'a>(
        found: &ConvertedLocal,
        shelf: &CatalogShelf,
        installed: impl IntoIterator<Item = (&'a PackageId, &'a PackageFacts)>,
        is_here: impl FnOnce(&PackageId) -> bool,
    ) -> Result<Self, ConversionRefusal> {
        let mut facts = PackageFacts::of(&found.plugin.definition);
        // None from elsewhere is taken for the user's own that is there. A new one of theirs may be what somebody has.
        facts.provenance.runs = runs(&found.plugin.definition);
        let (id, is_made) = (found.plugin.package_id()?, facts.provenance.kind == SourceKind::Own);
        let mut installed: Vec<_> = installed.into_iter().collect();
        if !is_made && installed.iter().any(|(there, _)| **there == id) {
            return Ok(Self::Itself);
        }
        if let Some(listed) = shelf.stands_for(&facts).filter(|_| found.secrets.is_empty()) {
            return Ok(Self::Listed(listed.clone()));
        }
        if is_made && is_here(&id) {
            return Ok(Self::Itself);
        }
        installed.retain(|(_, there)| there.provenance.is_same(&facts.provenance));
        Ok(installed.first().map_or(Self::Itself, |(there, _)| Self::Instead((*there).clone())))
    }
}

fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

impl Provenance {
    /// What the definition `value` says of it.
    pub(crate) fn of(value: &Value) -> Self {
        let source = value.get("source").unwrap_or(&Value::Null);
        let of = |field: &str| source.get(field).and_then(Value::as_str).unwrap_or_default();
        let kind = SourceKind::of(source);
        // The branch or tag somebody asked for stands behind the address, the commit it was then beside it. What a list
        // names may be of another repository than the list. A list that lies in a folder has the address of that.
        let named = of("locator").strip_prefix(of("repository")).unwrap_or_default();
        let of_folder = || named.strip_prefix("/tree/")?.split('/').next().filter(|named| *named != "HEAD");
        let reference = named.strip_prefix('#').or_else(of_folder).unwrap_or_default();
        let commit: String = of("commit").chars().take(12).collect();
        let place = match kind {
            SourceKind::Catalog | SourceKind::Own => Vec::new(),
            SourceKind::Folder => vec![of("locator"), of("entryName")],
            SourceKind::Git | SourceKind::ClaudeMarket | SourceKind::CodexMarket => {
                vec![of("repository"), reference, &commit, of("pluginPath")]
            }
            SourceKind::Npm => vec![of("locator"), of("version")],
            SourceKind::Registry => vec![of("serverName"), of("version")],
        };
        let place: Vec<&str> = place.into_iter().filter(|part| !part.is_empty()).collect();
        Self {
            kind,
            place: place.join(" · "),
            source: if value.get("materialization") == Some(&"copy".into()) { source.clone() } else { Value::Null },
            not_running: list(value, "diagnostics").iter().filter_map(NotRunning::of).collect(),
            runs: runs(value).filter(|_| kind != SourceKind::Own),
            starts: entries(value, "mcp")
                .map(|connector| {
                    let called = connector.get("sourceName").and_then(Value::as_str).unwrap_or_default();
                    (called.to_owned(), starts(connector, value))
                })
                .collect(),
            carries: carries(value),
        }
    }

    /// Whether what is from here and what is from there is one extension: it is called the same and runs the same.
    pub fn is_same(&self, other: &Self) -> bool {
        self.runs.is_some() && self.runs == other.runs
    }

    /// Whether `other` is the same, starts and reaches it all in the same way and has every file that is read of this
    /// one.
    pub(crate) fn is_all_in(&self, other: &PackageFacts) -> bool {
        let is_started_the_same = if self.kind == SourceKind::Own {
            self.starts_unnamed() == other.provenance.starts_unnamed()
        } else {
            self.starts == other.provenance.starts
        };
        self.is_same(&other.provenance)
            && is_started_the_same
            && self.starts.iter().all(|(_, how)| how.is_some())
            && self.carries.iter().all(|file| other.files.contains(file))
    }

    /// How its connectors are started and reached, whatever each is called.
    fn starts_unnamed(&self) -> Vec<&Option<String>> {
        let mut starts: Vec<_> = self.starts.iter().map(|(_, how)| how).collect();
        starts.sort_unstable();
        starts
    }
}

/// The digests of the files a package reads for its parts, but for how a connector is reached.
fn carries(value: &Value) -> BTreeSet<Sha256Digest> {
    let of = |own: &Value, field: &str| own.get(field).and_then(Value::as_str).map(str::to_owned);
    let parts = list(value, "entries").iter().filter(|entry| of(entry, "kind").as_deref() != Some("mcp"));
    let read: Vec<_> = parts.map(|entry| (of(entry, "sourcePath"), of(entry, "directory"))).collect();
    let is_read = |path: &str| {
        let is_below =
            |folder: &str| folder.is_empty() || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'));
        read.iter().any(|(file, folder)| file.as_deref() == Some(path) || folder.as_deref().is_some_and(is_below))
    };
    let files = list(value, "tree").iter().filter(|node| of(node, "path").is_some_and(|path| is_read(&path)));
    files.filter_map(|node| Sha256Digest::parse_prefixed(&of(node, "digest")?).ok()).collect()
}

fn entries<'a>(value: &'a Value, kind: &'static str) -> impl Iterator<Item = &'a Value> {
    list(value, "entries").iter().filter(move |entry| entry.get("kind").and_then(Value::as_str) == Some(kind))
}

/// All that the connector `entry` of the definition `package` is started with and reached by. `None` for one that is
/// given a file of its package: only the file says what that is.
fn starts(entry: &Value, package: &Value) -> Option<String> {
    let mut entry = meant(entry, package)?;
    let said = entry.as_object_mut()?;
    // Which it is in its package, what it is called, where that says so, and what is told of it.
    for told in ["id", "sourceName", "sourcePath", "display", "declaredTools"] {
        said.remove(told);
    }
    said.entry("defaultEnabled").or_insert(true.into());
    said.entry("forwardEnvironment").or_insert(json!([]));
    if let Some(headers) = said.get_mut("headers").and_then(Value::as_object_mut) {
        *headers =
            std::mem::take(headers).into_iter().map(|(name, value)| (name.to_ascii_lowercase(), value)).collect();
    }
    // Whoever is reached asks for a sign-in by itself. That there is none, or how it goes, is what a package says.
    let sign_in = said.remove("oauth").unwrap_or_default();
    let sign_in = if sign_in.is_object() { sign_in.get("oauth").cloned().unwrap_or_default() } else { sign_in };
    said.insert(String::from("oauth"), sign_in);
    Some(canonical_json(&entry))
}

/// `said` in the definition `package`, with what a key and a setting are to it in the place of what it calls them.
fn meant(said: &Value, package: &Value) -> Option<Value> {
    let named = |field: &str| said.get(field).and_then(Value::as_str);
    if let Some(id) = named("secret") {
        let mut needs =
            list(package, "secrets").iter().filter(|need| need.get("id").and_then(Value::as_str) == Some(id));
        return Some(json!({ "secret": needs.any(|need| need.get("optional") == Some(&true.into())) }));
    }
    if let Some(key) = named("option") {
        return Some(json!({ "option": package.get("options")?.get(key)? }));
    }
    if named("executable").is_some() || matches!(named("binding"), Some("pluginRoot" | "skillDir")) {
        return None;
    }
    match said {
        Value::Object(fields) => {
            let fields = fields.iter().map(|(name, value)| Some((name.clone(), meant(value, package)?)));
            fields.collect::<Option<_>>().map(Value::Object)
        }
        Value::Array(items) => items.iter().map(|item| meant(item, package)).collect::<Option<_>>().map(Value::Array),
        other => Some(other.clone()),
    }
}

/// What the package of the definition `value` is called and runs: its connectors, each by the address or the program and
/// what that starts in whichever version, and its skills. `None` for one that has neither, or a connector of which that
/// is only known once it is set up.
fn runs(value: &Value) -> Option<String> {
    let connectors = entries(value, "mcp").map(|entry| {
        let transport = entry.get("transport")?.as_str()?;
        if transport == "stdio" {
            return Some(canonical_json(&json!([transport, started(list(entry, "command"))?])));
        }
        let sent = entry.get("headers").and_then(Value::as_object).into_iter().flat_map(|headers| headers.keys());
        let sent: BTreeSet<String> = sent.map(|name| name.to_ascii_lowercase()).collect();
        Some(canonical_json(&json!([transport, literal(entry.get("url")?)?, sent])))
    });
    let connectors: BTreeSet<String> = connectors.collect::<Option<_>>()?;
    let skills = entries(value, "skill");
    let skills: BTreeSet<&str> = skills.filter_map(|entry| entry.get("sourceName")?.as_str()).collect();
    if connectors.is_empty() && skills.is_empty() {
        return None;
    }
    let name = value.get("name")?.as_str()?.to_lowercase();
    Some(canonical_json(&json!([name, connectors, skills])))
}

/// The program of `command` with the first thing it is given that is no switch, without its version.
fn started(command: &[Value]) -> Option<String> {
    let (program, arguments) = command.split_first()?;
    let program = literal(program)?;
    let is_switch = |argument: &&Value| literal(argument).is_some_and(|argument| argument.starts_with('-'));
    let Some(what) = arguments.iter().find(|argument| !is_switch(argument)) else { return Some(program) };
    let what = literal(what)?;
    let (at, pinned) = (what.rfind('@').filter(|at| *at > 0), what.rfind("=="));
    Some(format!("{program} {}", at.or(pinned).map_or(what.as_str(), |end| &what[..end])))
}

/// A text of a definition that is known as it stands.
fn literal(text: &Value) -> Option<String> {
    text.as_array()?.iter().map(Value::as_str).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::conversion::ConvertedPlugin;

    fn at(source: Value) -> Provenance {
        Provenance::of(&json!({ "source": source }))
    }

    #[test]
    fn a_package_says_where_it_came_from() {
        let commit = "b5b01ac4f889fec0c4c6bb89f27ca7c8574473f6";
        let page = "https://github.com/me/kit";
        for (source, kind, place) in [
            (json!({ "kind": "bundled", "locator": "mcp:git" }), SourceKind::Catalog, String::new()),
            (json!({ "kind": "listing", "locator": "mcp:git" }), SourceKind::Catalog, String::new()),
            (json!({ "kind": "created", "locator": "mine" }), SourceKind::Own, String::new()),
            (json!({ "kind": "folder", "locator": "/me/kit" }), SourceKind::Folder, String::from("/me/kit")),
            (
                json!({ "kind": "folder", "locator": "/me/list", "entryName": "one", "ecosystem": "claude" }),
                SourceKind::Folder,
                String::from("/me/list · one"),
            ),
            (
                json!({ "kind": "git", "locator": format!("{page}#v2"), "repository": page, "commit": commit, "pluginPath": "a/b" }),
                SourceKind::Git,
                format!("{page} · v2 · b5b01ac4f889 · a/b"),
            ),
            (
                json!({ "kind": "marketplace", "ecosystem": "claude", "locator": page, "repository": page, "commit": commit }),
                SourceKind::ClaudeMarket,
                format!("{page} · b5b01ac4f889"),
            ),
            (
                json!({ "kind": "marketplace", "ecosystem": "codex", "locator": page, "repository": page }),
                SourceKind::CodexMarket,
                page.to_owned(),
            ),
            (
                json!({ "kind": "marketplace", "locator": format!("{page}/tree/v2/a"), "repository": page, "pluginPath": "a/b" }),
                SourceKind::ClaudeMarket,
                format!("{page} · v2 · a/b"),
            ),
            (
                json!({ "kind": "marketplace", "locator": format!("{page}/tree/HEAD/a"), "repository": page, "pluginPath": "a/b" }),
                SourceKind::ClaudeMarket,
                format!("{page} · a/b"),
            ),
            (
                json!({ "kind": "marketplace", "locator": format!("{page}s/tree/v2/a"), "repository": page }),
                SourceKind::ClaudeMarket,
                page.to_owned(),
            ),
            (
                json!({ "kind": "npm", "locator": "kit", "version": "1.2.3" }),
                SourceKind::Npm,
                String::from("kit · 1.2.3"),
            ),
            (
                json!({ "kind": "mcp-registry", "locator": "x", "serverName": "io.github.me/kit", "version": "1.0.0" }),
                SourceKind::Registry,
                String::from("io.github.me/kit · 1.0.0"),
            ),
        ] {
            let known = at(source);
            assert_eq!((known.kind, known.place), (kind, place));
        }
        assert_eq!(Provenance::of(&Value::Null), Provenance::default());
    }

    #[test]
    fn what_does_not_run_is_called_by_its_name_or_by_its_file() {
        let notes = json!({ "diagnostics": [
            { "path": "hooks/hooks.json", "code": "unavailable-trigger", "sourceName": "TeammateIdle", "message": "x" },
            { "path": "a/b/agent.md", "code": "invalid-definition", "message": "x" },
            { "path": ".app.json", "code": "unresolved-app-id", "message": "x" },
            { "path": "c", "code": "unheard-of", "message": "x" },
        ] });
        let not_running = Provenance::of(&notes).not_running;
        let told: Vec<_> = not_running.iter().map(|it| (it.name.as_str(), it.reason)).collect();
        assert_eq!(
            told,
            [
                ("TeammateIdle", NotRunningReason::Trigger),
                ("agent.md", NotRunningReason::Definition),
                (".app.json", NotRunningReason::AppId),
            ]
        );
    }

    fn running(name: &str, source: &str, entries: Value) -> Provenance {
        Provenance::of(&json!({ "name": name, "source": { "kind": source, "locator": source }, "entries": entries }))
    }

    /// `plugin-sources.test.ts`, "a package that runs the same as a listing": which version it is, in what order it has
    /// its connectors and how a header is written makes no difference.
    #[test]
    fn two_packages_that_are_called_the_same_and_run_the_same_are_one_extension() {
        let program = |command: Value| json!([{ "kind": "mcp", "transport": "stdio", "command": command }]);
        let listed = running("context7", "bundled", program(json!([["npx"], ["-y"], ["@upstash/context7-mcp@2.1.0"]])));
        for command in [
            json!([["npx"], ["-y"], ["@upstash/context7-mcp"]]),
            json!([["npx"], ["-y"], ["@upstash/context7-mcp@latest"], ["--debug"]]),
        ] {
            assert!(running("Context7", "marketplace", program(command)).is_same(&listed));
        }
        for (name, command) in [
            ("context7", json!([["npx"], ["-y"], ["@else/context7-mcp@2.1.0"]])),
            ("context7", json!([["bunx"], ["@upstash/context7-mcp@2.1.0"]])),
            ("another", json!([["npx"], ["-y"], ["@upstash/context7-mcp@2.1.0"]])),
        ] {
            assert!(!running(name, "marketplace", program(command)).is_same(&listed), "{name}");
        }
        let python = |package: &str| running("fetch", "git", program(json!([["uvx"], [package]])));
        assert!(python("mcp-server-fetch==2026.1.1").is_same(&python("mcp-server-fetch")));
        // What only the user's settings name is no part of what it is known by.
        let set = |of: &str| running("x", of, program(json!([["npx"], [{ "option": "package" }]])));
        assert!(!set("git").is_same(&set("marketplace")));

        let remote =
            |url: Value, headers: Value| json!({ "kind": "mcp", "transport": "http", "url": url, "headers": headers });
        let url = json!(["https://mcp.example.com/mcp"]);
        let skill = json!({ "kind": "skill", "sourceName": "write" });
        let one = remote(url.clone(), json!({ "X-Key": [], "Accept": [] }));
        let two = remote(url, json!({ "accept": [], "x-key": [] }));
        let other = remote(json!(["https://b.example.com/mcp"]), json!({}));
        let kit = |entries: Value| running("kit", "git", entries);
        assert!(kit(json!([one, other, skill])).is_same(&kit(json!([skill, other, two]))));
        assert!(!kit(json!([one, other, skill])).is_same(&kit(json!([one, skill]))));
        assert!(!kit(json!([one, skill])).is_same(&kit(json!([one]))));
        // Nothing is known of one that has neither.
        let agent = json!([{ "kind": "agent", "sourceName": "a" }]);
        assert!(!kit(agent.clone()).is_same(&kit(agent)));
    }

    /// The definition of a skill that reads `text`, in the package `id` called `name` from a source of this `kind`.
    fn skill(id: &str, name: &str, kind: &str, text: &str) -> Value {
        let digest = Sha256Digest::hash_bytes(text.as_bytes()).to_prefixed();
        json!({
            "id": id, "name": name, "source": { "kind": kind },
            "entries": [{ "kind": "skill", "sourceName": "write", "sourcePath": "write/SKILL.md", "directory": "write" }],
            "tree": [
                { "kind": "file", "path": "write/SKILL.md", "digest": digest },
                { "kind": "file", "path": "README.md", "digest": Sha256Digest::hash_bytes(id.as_bytes()).to_prefixed() },
            ],
        })
    }

    /// Whether what `found` defines is in all of it what the catalogue lists as `listed`.
    fn is_all_in(found: &Value, listed: &Value) -> bool {
        PackageFacts::of(found).provenance.is_all_in(&PackageFacts::of(listed))
    }

    #[test]
    fn the_same_extension_from_elsewhere_takes_the_place_of_the_one_that_is_there() {
        let shelf = CatalogShelf::default();
        let as_of = |found: &Value, there: &[&Value]| {
            let there: Vec<_> = there.iter().map(|it| (it["id"].as_str().unwrap(), PackageFacts::of(it))).collect();
            let there: Vec<_> = there.into_iter().map(|(id, facts)| (PackageId::new(id).unwrap(), facts)).collect();
            let plugin = ConvertedPlugin { definition: found.clone(), ..ConvertedPlugin::default() };
            let found = ConvertedLocal { plugin, secrets: Vec::new() };
            InstalledAs::of(&found, &shelf, there.iter().map(|(id, facts)| (id, facts)), |_| false)
        };
        let (found, newer) = (skill("git:a", "kit", "git", "one"), skill("claude:a", "Kit", "marketplace", "two"));
        let other = skill("git:b", "other", "git", "one");
        assert_eq!(as_of(&found, &[]), Ok(InstalledAs::Itself));
        let instead = InstalledAs::Instead(PackageId::new("claude:a").unwrap());
        assert_eq!(as_of(&found, &[&other, &newer]), Ok(instead));
        assert_eq!(as_of(&found, &[&newer, &found]), Ok(InstalledAs::Itself), "it is there itself");
        assert_eq!(
            as_of(&skill("git:a", "kit", "git", "three"), &[&newer, &skill("git:a", "Kitten", "git", "one")]),
            Ok(InstalledAs::Itself),
            "it was called something else then"
        );
    }

    /// Somebody's own version of an extension of the catalogue is called the same and has the same skills.
    #[test]
    fn one_that_reads_differently_is_not_all_in_the_other() {
        let (found, listed) = (skill("git:a", "kit", "git", "one"), skill("package:kit", "kit", "listing", "one"));
        assert!(is_all_in(&found, &listed), "whatever else is in the folder");
        let changed = skill("git:a", "kit", "git", "one more");
        assert!(Provenance::of(&changed).is_same(&Provenance::of(&listed)) && !is_all_in(&changed, &listed));
    }

    /// The definition of `id` as alpha-web published it.
    fn published(id: &str) -> Value {
        let bundle = include_str!("../../../tests/samples/catalog-v2/snapshot.json");
        let bundle: Value = serde_json::from_str(bundle).unwrap();
        let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
        let payload: Value = serde_json::from_str(payload).unwrap();
        let mut packages = payload["packages"].as_array().unwrap().iter();
        packages.find(|package| package["id"] == id).unwrap()["manifest"].clone()
    }

    /// The published package `listed` as somebody's own folder has it, with `now` in the place of what its connector says.
    fn of_a_folder(listed: &Value, now: Value) -> Value {
        let mut own = listed.clone();
        own["id"] = "folder:own".into();
        own["source"] = json!({ "kind": "folder", "locator": "/me/own" });
        let connector = own["entries"].as_array_mut().unwrap().iter_mut().find(|entry| entry["kind"] == "mcp");
        let connector = connector.unwrap().as_object_mut().unwrap();
        connector.insert(String::from("id"), "mcp:own".into());
        connector.insert(String::from("sourcePath"), ".mcp.json".into());
        connector.extend(now.as_object().unwrap().clone());
        own
    }

    /// Somebody who pins the Python their server runs on chose something else than what the catalogue starts, though both
    /// start the same package. The released client left out every switch, the version and whatever stands behind it.
    #[test]
    fn one_that_is_started_in_another_way_is_not_all_in_the_other() {
        let fetch = published("mcp:fetch");
        let started_with = |now: Value| {
            let own = of_a_folder(&fetch, now);
            assert!(Provenance::of(&own).is_same(&Provenance::of(&fetch)), "{own}");
            is_all_in(&own, &fetch)
        };
        // What a folder leaves out, and what it says that holds anyway.
        let anyway = json!({ "forwardEnvironment": [], "defaultEnabled": true, "display": { "name": "Fetch" } });
        assert!(started_with(json!({})) && started_with(anyway));
        let with = "--with=mcp==1.29.0";
        for now in [
            json!({ "command": [["uvx"], ["--python=3.12"], [with], ["mcp-server-fetch@2026.6.4"]] }),
            json!({ "command": [["uvx"], [with], ["mcp-server-fetch@2026.6.5"]] }),
            json!({ "command": [["uvx"], [with], ["mcp-server-fetch"]] }),
            json!({ "command": [["uvx"], [with], ["mcp-server-fetch@2026.6.4"], ["--ignore-robots-txt"]] }),
            json!({ "environment": { "HTTPS_PROXY": ["http://127.0.0.1:7890"] } }),
            json!({ "forwardEnvironment": [{ "name": "HTTPS_PROXY", "source": "local" }] }),
            json!({ "cwd": [{ "binding": "projectDir" }] }),
            json!({ "timeoutMs": 5_000 }),
            json!({ "loopbackPorts": [9876] }),
            json!({ "defaultEnabled": false }),
            json!({ "sourceName": "web" }),
        ] {
            assert!(!started_with(now.clone()), "{now}");
        }
        // What stands in a file of the folder is not said by its name.
        let from_file =
            json!({ "command": [["uvx"], ["kit"], ["--config"], [{ "binding": "pluginRoot" }, "/own.toml"]] });
        let kit = of_a_folder(&fetch, from_file);
        assert!(Provenance::of(&kit).is_same(&Provenance::of(&kit)) && !is_all_in(&kit, &kit));
    }

    /// A server is reached with what each header says, and signed in to as the package says.
    #[test]
    fn one_that_is_reached_in_another_way_is_not_all_in_the_other() {
        let github = published("package:github-official");
        let headers = |toolsets: &str, need: &str| {
            let own = json!({ "headers": {
                "authorization": ["Bearer ", { "secret": need }], "X-MCP-Readonly": ["true"], "X-MCP-Toolsets": [toolsets],
            }, "officialRecipe": "github-remote-v1" });
            of_a_folder(&github, own)
        };
        let named = |mut own: Value, need: Value| {
            own["secrets"] = json!([need]);
            own
        };
        // By which id it asks for the key is only known here.
        let own = named(headers("repos", "need_1"), json!({ "id": "need_1", "label": "Token" }));
        assert!(is_all_in(&own, &github));
        let more = named(headers("all", "need_1"), json!({ "id": "need_1", "label": "Token" }));
        assert!(Provenance::of(&more).is_same(&Provenance::of(&github)) && !is_all_in(&more, &github));
        let optional = named(headers("repos", "need_1"), json!({ "id": "need_1", "label": "Token", "optional": true }));
        assert!(!is_all_in(&optional, &github), "it does without");

        let supabase = published("package:supabase");
        let sign_in = |own: Value| {
            let mut offered =
                json!({ "id": "login_1", "componentId": "mcp:own", "kind": "mcp-oauth", "required": false });
            offered.as_object_mut().unwrap().extend(own.as_object().unwrap().clone());
            of_a_folder(&supabase, json!({ "oauth": offered }))
        };
        assert!(is_all_in(&sign_in(json!({})), &supabase), "the server asks for it either way");
        assert!(!is_all_in(&sign_in(json!({ "oauth": { "clientId": "mine" } })), &supabase));
        assert!(!is_all_in(&of_a_folder(&supabase, json!({ "oauth": false })), &supabase));
    }

    /// What a setting stands for is what the package says of it.
    #[test]
    fn one_that_is_set_up_in_another_way_is_not_all_in_the_other() {
        let mut listed = published("mcp:fetch");
        let command = json!([["uvx"], ["mcp-server-fetch"], ["--user-agent"], [{ "option": "agent" }]]);
        listed["entries"][0]["command"] = command;
        let agent = |default: &str| json!({ "agent": { "type": "string", "title": "Agent", "default": default } });
        listed["options"] = agent("one");
        let mut own = of_a_folder(&listed, json!({}));
        assert!(is_all_in(&own, &listed));
        own["options"] = agent("two");
        assert!(!is_all_in(&own, &listed));
    }

    /// What the user typed is theirs: nothing takes its place because it runs the same.
    #[test]
    fn a_connector_somebody_typed_is_the_same_as_no_other() {
        let entries = json!([{ "kind": "mcp", "transport": "stdio", "command": [["npx"], ["kit"]] }]);
        let (own, found) = (running("kit", "created", entries.clone()), running("kit", "git", entries));
        assert!(!own.is_same(&found) && !found.is_same(&own) && !own.is_same(&own));
        assert!(found.is_same(&found));
    }
}
