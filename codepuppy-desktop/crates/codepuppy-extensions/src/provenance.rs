//! What a definition says of where its package came from: the place, what of the original does not run here, and by
//! what it is the same extension as one from elsewhere (`installedPackagePresentation`, `pluginRuntimeIdentity` and
//! `planConvertedInstall` of `packages/ui-mac`).

use std::collections::BTreeSet;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Value, json};

use crate::admission::canonical_json;
use crate::catalog_shelf::CatalogShelf;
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
    pub not_running: Vec<NotRunning>,
    /// What it runs, as far as that tells it from others. A connector the user typed is told from everything.
    runs: Option<String>,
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
    /// of the catalogue as soon as anything in it reads differently: the released client went by the names of its
    /// skills, and installed the catalogue's in place of somebody's own version.
    pub fn of<'a>(
        found: (&PackageId, &PackageFacts),
        shelf: &CatalogShelf,
        installed: impl IntoIterator<Item = (&'a PackageId, &'a PackageFacts)>,
    ) -> Self {
        let (id, found) = found;
        if let Some(listed) = shelf.stands_for(found) {
            return Self::Listed(listed.clone());
        }
        let same: Vec<_> = installed.into_iter().filter(|(_, one)| one.provenance.is_same(&found.provenance)).collect();
        match same.first() {
            Some((other, _)) if !same.iter().any(|(one, _)| *one == id) => Self::Instead((*other).clone()),
            _ => Self::Itself,
        }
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
        // The branch or tag somebody asked for stands behind the address, the commit it was then beside it.
        let reference = of("locator").split_once('#').map_or("", |(_, reference)| reference);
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
            not_running: list(value, "diagnostics").iter().filter_map(NotRunning::of).collect(),
            runs: runs(value).filter(|_| kind != SourceKind::Own),
            carries: carries(value),
        }
    }

    /// The same of a plugin the assistant makes for the user. It may turn out to be one that somebody else has.
    pub(crate) fn of_made(value: &Value) -> Self {
        Self { runs: runs(value), ..Self::of(value) }
    }

    /// Whether what is from here and what is from there is one extension: it is called the same and runs the same.
    pub fn is_same(&self, other: &Self) -> bool {
        self.runs.is_some() && self.runs == other.runs
    }

    /// Whether `other` is the same and has every file that is read of this one.
    pub(crate) fn is_all_in(&self, other: &PackageFacts) -> bool {
        self.is_same(&other.provenance) && self.carries.iter().all(|file| other.files.contains(file))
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

/// What the package of the definition `value` is called and runs: its connectors, each by the address or the program and
/// what that starts in whichever version, and its skills. `None` for one that has neither, or a connector of which that
/// is only known once it is set up.
fn runs(value: &Value) -> Option<String> {
    let entries = || list(value, "entries").iter();
    let is = |entry: &&Value, kind: &str| entry.get("kind").and_then(Value::as_str) == Some(kind);
    let connectors = entries().filter(|entry| is(entry, "mcp")).map(|entry| {
        let transport = entry.get("transport")?.as_str()?;
        if transport == "stdio" {
            return Some(canonical_json(&json!([transport, started(list(entry, "command"))?])));
        }
        let sent = entry.get("headers").and_then(Value::as_object).into_iter().flat_map(|headers| headers.keys());
        let sent: BTreeSet<String> = sent.map(|name| name.to_ascii_lowercase()).collect();
        Some(canonical_json(&json!([transport, literal(entry.get("url")?)?, sent])))
    });
    let connectors: BTreeSet<String> = connectors.collect::<Option<_>>()?;
    let skills = entries().filter(|entry| is(entry, "skill"));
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
    fn skill(id: &str, name: &str, kind: &str, text: &str) -> (PackageId, PackageFacts) {
        let digest = Sha256Digest::hash_bytes(text.as_bytes()).to_prefixed();
        let value = json!({
            "name": name, "source": { "kind": kind },
            "entries": [{ "kind": "skill", "sourceName": "write", "sourcePath": "write/SKILL.md", "directory": "write" }],
            "tree": [
                { "kind": "file", "path": "write/SKILL.md", "digest": digest },
                { "kind": "file", "path": "README.md", "digest": Sha256Digest::hash_bytes(id.as_bytes()).to_prefixed() },
            ],
        });
        (PackageId::new(id).unwrap(), PackageFacts::of(&value))
    }

    #[test]
    fn the_same_extension_from_elsewhere_takes_the_place_of_the_one_that_is_there() {
        let shelf = CatalogShelf::default();
        let as_of = |found: &(PackageId, PackageFacts), there: &[&(PackageId, PackageFacts)]| {
            InstalledAs::of((&found.0, &found.1), &shelf, there.iter().map(|(id, facts)| (id, facts)))
        };
        let (found, newer) = (skill("git:a", "kit", "git", "one"), skill("claude:a", "Kit", "marketplace", "two"));
        let other = skill("git:b", "other", "git", "one");
        assert_eq!(as_of(&found, &[]), InstalledAs::Itself);
        assert_eq!(as_of(&found, &[&other, &newer]), InstalledAs::Instead(newer.0.clone()));
        assert_eq!(as_of(&found, &[&newer, &found]), InstalledAs::Itself, "it is there itself");
    }

    /// Somebody's own version of an extension of the catalogue is called the same and has the same skills.
    #[test]
    fn one_that_reads_differently_is_not_all_in_the_other() {
        let (found, listed) = (skill("git:a", "kit", "git", "one"), skill("package:kit", "kit", "listing", "one"));
        assert!(found.1.provenance.is_all_in(&listed.1), "whatever else is in the folder");
        let changed = skill("git:a", "kit", "git", "one more");
        assert!(changed.1.provenance.is_same(&listed.1.provenance) && !changed.1.provenance.is_all_in(&listed.1));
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
