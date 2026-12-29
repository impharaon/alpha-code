//! What is told of a package before it is installed: which of the verified catalog fit what somebody looks for, how one
//! from elsewhere fits, and what an install brings along. The card that asks the user before an install of the
//! assistant's says the same of it.
//!
//! They are found, ranked and described as the released application does it (`relevance`, `candidateRuntime` and
//! `packageConnects` of `packages/ui-mac/src/main/plugin-sources.ts`).

use std::cmp::Reverse;
use std::sync::Arc;

use codepuppy_contracts::entities::PackageId;
use serde_json::{Map, Value, json};

use crate::admission::LedgerEntryKind;
use crate::catalog::CatalogPackage;
use crate::definition::{PackageDefinition, PackageText};
use crate::facts::{self, PackageFacts};
use crate::provenance::SourceKind;

/// What a package is to the user, by its parts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PackageKind {
    Connector,
    Skill,
    Agent,
    /// Several parts, or one of another kind.
    #[default]
    Package,
}

impl PackageKind {
    /// What a package is of an only part of `kind`.
    const fn of_part(kind: LedgerEntryKind) -> Self {
        match kind {
            LedgerEntryKind::Mcp => Self::Connector,
            LedgerEntryKind::Skill => Self::Skill,
            LedgerEntryKind::Agent => Self::Agent,
            _ => Self::Package,
        }
    }

    /// What an installed package is: what every part of it is. Before the user agrees to one, one of several parts is a
    /// package.
    pub fn of(installed: &PackageFacts) -> Self {
        let mut kinds = installed.components.iter().map(|part| part.kind);
        let first = kinds.next().filter(|first| kinds.all(|kind| kind == *first));
        first.map_or(Self::Package, Self::of_part)
    }
}

/// Who wrote a package, as its publisher says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publisher {
    CodePuppy,
    /// Whoever makes the product it is for.
    Official,
    Community,
}

/// What of this computer a connector goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reaches {
    /// Whatever listens on these ports, by the name the user knows it by.
    Ports { name: String, ports: Vec<u16> },
    /// The application of this identifier, while it runs.
    App { identifier: String },
    /// Docker, which runs it as this image.
    Container { image: String },
}

impl Reaches {
    /// Whether whoever was `shown` that knows of all of it: of each port by the name it is for, of the very application
    /// and the very image.
    pub(crate) fn is_among(&self, shown: &[Self]) -> bool {
        let Self::Ports { name, ports } = self else { return shown.contains(self) };
        let has = |seen: &Self, port: &u16| matches!(seen, Self::Ports { name: own, ports } if own == name && ports.contains(port));
        ports.iter().all(|port| shown.iter().any(|seen| has(seen, port)))
    }
}

/// The parts of a package that nobody calls: each runs by itself at what it waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunsItself {
    pub hooks: usize,
    pub monitors: usize,
    pub language_servers: usize,
}

impl RunsItself {
    pub(crate) fn of(definition: &PackageDefinition) -> Self {
        let count = |kind| definition.entries.iter().filter(|entry| entry.kind == kind).count();
        Self {
            hooks: count(LedgerEntryKind::Hook),
            monitors: count(LedgerEntryKind::Monitor),
            language_servers: count(LedgerEntryKind::Lsp),
        }
    }

    const fn is_within(&self, shown: &Self) -> bool {
        self.hooks <= shown.hooks && self.monitors <= shown.monitors && self.language_servers <= shown.language_servers
    }
}

/// What an install of a package brings along.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstallPlan {
    pub name: String,
    pub from: SourceKind,
    pub kind: PackageKind,
    /// Who vouches for it at the catalogue.
    pub publisher: Option<Publisher>,
    pub connectors: usize,
    pub skills: usize,
    pub agents: usize,
    pub commands: usize,
    pub runs_itself: RunsItself,
    /// It has code of its own that the engine loads, which nothing holds back.
    pub runs_code: bool,
    /// The tools its publisher lists.
    pub tools: usize,
    /// The user has to sign in with a service before all of it works.
    pub needs_sign_in: bool,
    pub needs_key: bool,
    pub reaches: Vec<Reaches>,
}

/// Who stands behind an extension that is not in the catalog, as far as its source says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Author {
    /// The account at GitHub its place belongs to.
    GitHub(String),
    /// Whoever has this domain.
    Domain(String),
    /// Somebody who is called so there.
    Named(String),
}

impl Author {
    pub fn name(&self) -> &str {
        match self {
            Self::GitHub(name) | Self::Domain(name) | Self::Named(name) => name,
        }
    }
}

/// A package that fits what was looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// By which it is asked for: its id in the catalog, or where else it is, what it is called there and which version.
    pub id: String,
    pub from: SourceKind,
    /// What it is installed as.
    pub package: PackageId,
    pub name: String,
    pub shown: PackageText,
    pub version: Option<String>,
    /// `None` for one of the catalog, whose install says it ([`InstallPlan::publisher`]).
    pub publisher: Option<Author>,
    /// What its package will say of where it came from; `None` for one of the catalog.
    pub source: Option<Value>,
    pub kind: PackageKind,
    /// Whether a part of it is a service somewhere else; `None` for a package without parts, or of which nobody knows yet.
    pub is_hosted: Option<bool>,
    pub needs_sign_in: bool,
    pub needs_key: bool,
    /// What the application it works in needs first, as its publisher says it.
    pub setup: Option<Value>,
    pub ports: Vec<u16>,
    pub app: Option<String>,
    pub image: Option<String>,
}

fn text<'a>(entry: &'a Value, pointer: &str) -> Option<&'a str> {
    entry.pointer(pointer).and_then(Value::as_str)
}

fn is_connector(entry: &Value) -> bool {
    text(entry, "/kind") == Some("mcp")
}

/// Whether the connector `entry` is a program of this computer.
fn is_program(entry: &Value) -> bool {
    is_connector(entry) && text(entry, "/transport") == Some("stdio")
}

/// The ports of this computer the program `entry` goes to, as its publisher says.
fn ports(entry: &Value) -> Vec<u16> {
    let listed = entry.get("loopbackPorts").and_then(Value::as_array).into_iter().flatten();
    listed.filter_map(|port| u16::try_from(port.as_u64()?).ok()).collect()
}

/// The port of the server on this computer the remote connector `entry` goes to; `None` for any other address.
fn own_port(entry: &Value) -> Option<u16> {
    if !is_connector(entry) || is_program(entry) {
        return None;
    }
    let url: String = entry.get("url")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    facts::own_port(&url)
}

/// A definition as its publisher wrote it, which says more of a part than an install needs.
fn written(definition: &PackageDefinition) -> Value {
    serde_json::from_str(&definition.json).unwrap_or_default()
}

fn entries(written: &Value) -> &[Value] {
    written.get("entries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn kind(definition: &PackageDefinition) -> PackageKind {
    match definition.entries.as_slice() {
        [only] => PackageKind::of_part(only.kind),
        _ => PackageKind::Package,
    }
}

/// A sign-in is needed where the package says so. A service that only offers one asks for it by itself.
fn needs_sign_in(written: &Value) -> bool {
    entries(written).iter().any(|entry| entry.pointer("/oauth/required") == Some(&Value::Bool(true)))
}

/// Whether there is a key it does not do without.
fn needs_key(written: &Value) -> bool {
    let needs = written.get("secrets").and_then(Value::as_array).into_iter().flatten();
    needs.into_iter().any(|need| need.get("optional") != Some(&Value::Bool(true)))
}

/// What of this computer the connectors among `entries` of the package `name` go to. The ports of a program go by the
/// application it is for, or else by the package where it is the only one.
fn reaches(entries: &[Value], name: &str) -> Vec<Reaches> {
    let programs: Vec<_> = entries.iter().filter(|entry| is_program(entry)).collect();
    let servers: Vec<_> = entries.iter().filter_map(|entry| Some((entry, own_port(entry)?))).collect();
    let called =
        |entry: &Value, is_only: bool| text(entry, "/sourceName").filter(|_| !is_only).unwrap_or(name).to_owned();
    let is_only = (programs.len() == 1, programs.len() + servers.len() == 1);
    let of_programs = programs.iter().flat_map(|entry| {
        let app = text(entry, "/setup/app/name");
        let by_port = Some(ports(entry))
            .filter(|ports| !ports.is_empty())
            .map(|ports| Reaches::Ports { name: app.map_or_else(|| called(entry, is_only.0), str::to_owned), ports });
        let of_app = text(entry, "/appEndpoints/bundleId").map(|app| Reaches::App { identifier: app.to_owned() });
        let as_image = text(entry, "/container/image").map(|image| Reaches::Container { image: image.to_owned() });
        [by_port, of_app, as_image].into_iter().flatten()
    });
    let of_servers =
        servers.iter().map(|(entry, port)| Reaches::Ports { name: called(entry, is_only.1), ports: vec![*port] });
    of_programs.chain(of_servers).collect()
}

impl InstallPlan {
    /// That of `package`, in `language`.
    pub fn of(package: &CatalogPackage, language: &str) -> Self {
        let publisher = match package.facts.author.as_str() {
            "codepuppy" => Some(Publisher::CodePuppy),
            "official" => Some(Publisher::Official),
            "community" => Some(Publisher::Community),
            _ => None,
        };
        let (definition, name) = (&package.definition, package.definition.text(language).name.clone());
        let own = (name, SourceKind::Catalog, kind(definition));
        Self { publisher, ..Self::of_parts(definition, &written(definition), &package.facts, own) }
    }

    /// That of a package that is not of the catalogue. Nobody vouches for it, whatever it says. One that somebody `found`
    /// is called what it was called there.
    pub fn of_other(definition: &PackageDefinition, found: Option<&Found>, language: &str) -> Self {
        let written = written(definition);
        let facts = PackageFacts::of(&written);
        let own = found.map_or_else(
            || (definition.text(language).name.clone(), facts.provenance.kind, kind(definition)),
            |found| (found.shown.name.clone(), found.from, found.kind),
        );
        Self::of_parts(definition, &written, &facts, own)
    }

    /// What can be said of one that was `found` as long as nobody has read it: what its connector is said to need.
    pub(crate) fn unread(found: &Found, needs: &Map<String, Value>) -> Self {
        let mut connector = json!({ "kind": "mcp", "transport": "stdio" });
        needs.iter().for_each(|(member, value)| connector[member] = value.clone());
        let name = found.shown.name.clone();
        Self { from: found.from, kind: found.kind, reaches: reaches(&[connector], &name), name, ..Self::default() }
    }

    /// Whether whoever agreed to what was `shown` knows of all this does unasked: what of this computer it goes to, what of
    /// it runs by itself, and the commands. Code of its own is asked about on the page in any case.
    pub(crate) fn is_within(&self, shown: &Self) -> bool {
        self.reaches.iter().all(|reaches| reaches.is_among(&shown.reaches))
            && self.runs_itself.is_within(&shown.runs_itself)
            && self.commands <= shown.commands
    }

    fn of_parts(
        definition: &PackageDefinition,
        written: &Value,
        facts: &PackageFacts,
        (name, from, kind): (String, SourceKind, PackageKind),
    ) -> Self {
        let count = |kind| definition.entries.iter().filter(|entry| entry.kind == kind).count();
        Self {
            from,
            kind,
            publisher: None,
            connectors: count(LedgerEntryKind::Mcp),
            skills: count(LedgerEntryKind::Skill),
            agents: count(LedgerEntryKind::Agent),
            commands: count(LedgerEntryKind::Command),
            runs_itself: RunsItself::of(definition),
            runs_code: definition.host_code,
            tools: facts.tools.len(),
            needs_sign_in: needs_sign_in(written),
            needs_key: needs_key(written),
            reaches: reaches(entries(written), &name),
            name,
        }
    }
}

/// How well something called `names` fits the words `wanted`, which are in small letters: 4 when it is called exactly
/// that, 3 when that is a word of its name, 2 when it is a part of it, 1 when only its description has it. `None` when
/// it does not fit at all.
pub(crate) fn fit(wanted: &str, names: [&str; 2], description: &str) -> Option<u8> {
    if wanted.is_empty() {
        return Some(1);
    }
    let names = names.map(str::to_lowercase);
    let any = |fits: &dyn Fn(&str) -> bool| names.iter().any(|name| fits(name));
    // `io.github.owner/sketchpad` is called `sketchpad`.
    if any(&|name| name == wanted || name.rsplit('/').next() == Some(wanted)) {
        Some(4)
    } else if any(&|name| name.split(|sign: char| !sign.is_alphanumeric()).any(|word| word == wanted)) {
        Some(3)
    } else if any(&|name| name.contains(wanted)) {
        Some(2)
    } else {
        description.to_lowercase().contains(wanted).then_some(1)
    }
}

impl Found {
    fn of(package: &CatalogPackage, name: String, shown: &PackageText, written: &Value) -> Self {
        let PackageDefinition { id, version, .. } = &package.definition;
        let (from, kind) = (SourceKind::Catalog, kind(&package.definition));
        let own = Self::unread(id.as_str().to_owned(), from, id.clone(), name, shown.clone(), kind);
        Self { version: Some(version.clone()), ..own.read(written, &package.facts) }
    }

    /// One of which nobody knows more yet than what it is called and what it is about.
    pub(crate) const fn unread(
        id: String,
        from: SourceKind,
        package: PackageId,
        name: String,
        shown: PackageText,
        kind: PackageKind,
    ) -> Self {
        Self {
            id,
            from,
            package,
            name,
            shown,
            version: None,
            publisher: None,
            source: None,
            kind,
            is_hosted: None,
            needs_sign_in: false,
            needs_key: false,
            setup: None,
            ports: Vec::new(),
            app: None,
            image: None,
        }
    }

    /// The same with what its definition `written` says of where it runs and what it wants.
    pub(crate) fn read(self, written: &Value, facts: &PackageFacts) -> Self {
        let entries = entries(written);
        let own = |pointer: &str| {
            entries.iter().filter(|entry| is_program(entry)).find_map(|entry| entry.pointer(pointer)).cloned()
        };
        let named = |pointer: &str| own(pointer).and_then(|value| value.as_str().map(str::to_owned));
        let listed = entries.iter().filter(|entry| is_program(entry)).map(ports).find(|ports| !ports.is_empty());
        let served = || entries.iter().find_map(own_port).map(|port| vec![port]);
        Self {
            is_hosted: facts.is_hosted(),
            needs_sign_in: needs_sign_in(written),
            needs_key: needs_key(written),
            setup: own("/setup"),
            ports: listed.or_else(served).unwrap_or_default(),
            app: named("/appEndpoints/bundleId"),
            image: named("/container/image"),
            ..self
        }
    }
}

/// Those of `packages` that fit `query`, the best first and equal ones as the catalog lists them.
pub fn search<'a>(
    packages: impl IntoIterator<Item = &'a Arc<CatalogPackage>>,
    query: &str,
    language: &str,
) -> Vec<Found> {
    let wanted = query.trim().to_lowercase();
    let fits = packages.into_iter().filter_map(|package| {
        let shown = package.definition.text(language);
        let written = written(&package.definition);
        let name = text(&written, "/name").unwrap_or(&shown.name);
        let fit = fit(&wanted, [name, &shown.name], &shown.description)?;
        Some((fit, Found::of(package, name.to_owned(), shown, &written)))
    });
    let mut found: Vec<_> = fits.collect();
    found.sort_by_key(|(fit, _)| Reverse(*fit));
    found.into_iter().map(|(_, found)| found).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::catalog::PluginCatalog;
    use crate::tests::corpus::definitions;

    /// The packages alpha-web published.
    fn published() -> Vec<Arc<CatalogPackage>> {
        let bundle: Value =
            serde_json::from_str(include_str!("../../../tests/samples/catalog-v2/snapshot.json")).unwrap();
        let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
        let version = serde_json::from_str::<Value>(payload).unwrap()["version"].as_str().unwrap().to_owned();
        PluginCatalog::read(payload.as_bytes(), &version).unwrap().packages.into_iter().map(Arc::new).collect()
    }

    fn plan(id: &str, language: &str) -> InstallPlan {
        let packages = published();
        InstallPlan::of(packages.iter().find(|package| package.definition.id.as_str() == id).unwrap(), language)
    }

    /// A package of the recorded corpus with `entries` in the place of its own.
    fn of(entries: &Value) -> CatalogPackage {
        let mut value = definitions()["bases"]["bundle"].take();
        value["entries"] = entries.clone();
        value["requires"]["kernelRevision"] = json!(7);
        value["secrets"] = json!([]);
        value["options"] = json!({});
        value["defaults"] = json!({});
        let definition = PackageDefinition::read(&value).unwrap();
        CatalogPackage { definition, payload: None, facts: PackageFacts::of(&value) }
    }

    #[test]
    fn what_is_called_as_the_words_say_comes_before_what_only_speaks_of_them() {
        let packages = published();
        let ids = |query: &str| -> Vec<String> {
            search(&packages, query, "zh").iter().map(|found| found.id.as_str().to_owned()).collect()
        };
        // Both are called so, then what has the word in its name, then what only tells of it.
        let github = ids(" GitHub ");
        assert_eq!(github[..2], ["package:github", "package:github-official"]);
        assert!(ids("git").iter().position(|id| id == "mcp:git") == Some(0), "{:?}", ids("git"));
        assert!(ids("git").len() > github.len(), "a part of a name fits as well");
        assert_eq!(ids("").len(), packages.len(), "nothing in particular: all of it");
        assert_eq!(ids("no such thing at all"), [""; 0]);

        assert_eq!(fit("sketchpad", ["io.github.owner/sketchpad", "Drawing"], ""), Some(4));
        assert_eq!(fit("sketchpad", ["sketchpad-mcp", "Drawing"], ""), Some(3));
        assert_eq!(fit("sketchpad", ["mysketchpad", "Drawing"], ""), Some(2));
        assert_eq!(fit("sketchpad", ["drawing", "Drawing"], "A Sketchpad"), Some(1));
        assert_eq!(fit("sketchpad", ["drawing", "Drawing"], "Lines"), None);
    }

    #[test]
    fn a_found_package_says_where_it_runs_and_whether_it_wants_a_sign_in_or_a_key() {
        let packages = published();
        let found = |id: &str| {
            let all = search(&packages, "", "zh");
            all.into_iter().find(|found| found.id.as_str() == id).unwrap()
        };
        let facts = |id: &str| {
            let found = found(id);
            (found.kind, found.is_hosted, found.needs_sign_in, found.needs_key)
        };
        assert_eq!(facts("mcp:git"), (PackageKind::Connector, Some(false), false, false));
        assert_eq!(facts("package:github"), (PackageKind::Connector, Some(true), false, true));
        assert_eq!(facts("package:supabase"), (PackageKind::Package, Some(true), true, false));
        assert_eq!(facts("agent:bug-triage"), (PackageKind::Agent, Some(false), false, false));
        let git = found("mcp:git");
        assert_eq!((git.name.as_str(), git.version.as_deref()), ("git", Some("1.0.1")));
        assert_eq!((git.package.as_str(), git.from, git.publisher), ("mcp:git", SourceKind::Catalog, None));
        assert_eq!((git.setup, git.ports, git.app, git.image), (None, Vec::new(), None, None));
    }

    #[test]
    fn an_install_says_what_it_brings_and_what_it_wants() {
        let git = plan("mcp:git", "zh");
        assert_eq!((git.kind, git.publisher), (PackageKind::Connector, Some(Publisher::Official)));
        assert_eq!((git.connectors, git.skills, git.tools), (1, 0, 5));
        assert_eq!((git.needs_sign_in, git.needs_key, git.reaches.len()), (false, false, 0));

        let supabase = plan("package:supabase", "en");
        assert_eq!((supabase.name.as_str(), supabase.needs_sign_in, supabase.needs_key), ("supabase", true, false));
        assert!(plan("package:github", "zh").needs_key);
        let kit = plan("package:dev-kit", "zh");
        assert_eq!((kit.kind, kit.publisher), (PackageKind::Package, Some(Publisher::CodePuppy)));
        assert_eq!((kit.skills, kit.agents), (2, 1));
        // The same as the user's own brings the same, and is published by nobody.
        let packages = published();
        let package = packages.iter().find(|package| package.definition.id.as_str() == "package:dev-kit").unwrap();
        let mut own = written(&package.definition);
        own["source"] = json!({ "kind": "created", "locator": "dev-kit" });
        let own = InstallPlan::of_other(&PackageDefinition::read(&own).unwrap(), None, "zh");
        assert_eq!((own.from, kit.from), (SourceKind::Own, SourceKind::Catalog));
        assert_eq!(own, InstallPlan { from: SourceKind::Own, publisher: None, ..kit });
        let is_installed = |id: &str| {
            let packages = published();
            PackageKind::of(&packages.iter().find(|package| package.definition.id.as_str() == id).unwrap().facts)
        };
        assert_eq!(["package:dev-kit", "mcp:git"].map(is_installed), [PackageKind::Package, PackageKind::Connector]);
    }

    /// `installPlan` of `packages/ui-mac/src/main/plugin-sources.ts`.
    #[test]
    fn one_from_elsewhere_is_called_what_it_was_called_there() {
        let bridge = json!([{
            "kind": "mcp", "id": "mcp:bridge", "sourcePath": ".mcp.json", "sourceName": "bridge",
            "transport": "stdio", "command": [["uvx"], ["bridge@1.0.0"]], "environment": {}, "loopbackPorts": [9876],
        }]);
        let shown = PackageText { name: String::from("Sketchpad"), description: String::new() };
        let package = PackageId::new("registry:sketchpad").unwrap();
        let (id, name) =
            (String::from("mcp-registry:io.github.a/sketchpad@1.0.0"), String::from("io.github.a/sketchpad"));
        let found = Found::unread(id, SourceKind::Registry, package, name, shown, PackageKind::Connector);
        let plan = InstallPlan::of_other(&of(&bridge).definition, Some(&found), "zh");
        let ports = |name: &str| vec![Reaches::Ports { name: name.to_owned(), ports: vec![9876] }];
        assert_eq!(
            (plan.name.as_str(), plan.from, plan.kind),
            ("Sketchpad", SourceKind::Registry, PackageKind::Connector)
        );
        assert_eq!((plan.connectors, plan.reaches), (1, ports("Sketchpad")));

        // Before anybody has read it nothing is known but that and what is said of its connector.
        let unread = |needs: Value| InstallPlan::unread(&found, needs.as_object().unwrap());
        let bare = unread(json!({}));
        assert_eq!((bare.name.as_str(), bare.connectors, bare.reaches.len()), ("Sketchpad", 0, 0));
        let app = json!({ "bundleId": "org.example.sketchpad" });
        let said = unread(json!({ "loopbackPorts": [9876], "appEndpoints": app }));
        assert_eq!(
            said.reaches,
            [ports("Sketchpad"), vec![Reaches::App { identifier: "org.example.sketchpad".into() }]].concat()
        );
        let setup = json!({ "app": { "name": "Sketch" }, "finalStep": "Press Start" });
        assert_eq!(unread(json!({ "loopbackPorts": [9876], "setup": setup })).reaches, ports("Sketch"));
    }

    /// The catalog has none that says so today; the shapes are those of `plugin-package.ts` (revision 7).
    #[test]
    fn an_install_names_what_of_this_computer_its_connectors_go_to() {
        let program = |name: &str, more: Value| {
            let mut entry = json!({
                "kind": "mcp", "id": format!("mcp:{name}"), "sourcePath": ".mcp.json", "sourceName": name,
                "transport": "stdio", "command": [["uvx"], ["bridge@1.0.0"]], "environment": {},
            });
            more.as_object().unwrap().iter().for_each(|(field, value)| entry[field] = value.clone());
            entry
        };
        let server = |name: &str, url: &str| {
            json!({ "kind": "mcp", "id": format!("mcp:{name}"), "sourcePath": ".mcp.json", "sourceName": name,
                "transport": "http", "url": [url], "headers": {} })
        };
        let image = format!("acme/box@sha256:{}", "a".repeat(64));
        let setup = json!({ "app": { "name": "Sketchpad", "bundle": "Sketchpad.app", "brewCask": "sketchpad" } });
        let ports = |name: &str, ports: &[u16]| Reaches::Ports { name: name.to_owned(), ports: ports.to_vec() };

        let only = of(&json!([program("bridge", json!({ "loopbackPorts": [9876] }))]));
        let shown = only.definition.text("zh").name.clone();
        assert_eq!(InstallPlan::of(&only, "zh").reaches, [ports(&shown, &[9876])]);

        let all = of(&json!([
            program("bridge", json!({ "loopbackPorts": [9876, 9877] })),
            program("sketchpad", json!({ "loopbackPorts": [7000], "setup": setup })),
            program("notes", json!({ "appEndpoints": { "bundleId": "org.example.notes" } })),
            program("box", json!({ "command": [["docker"], [image]], "container": { "image": image } })),
            server("here", "http://LOCALHOST:7100/mcp?a=1"),
            server("v6", "https://[::1]/mcp"),
            server("away", "https://localhost.example.com:7200/mcp"),
        ]));
        let plan = InstallPlan::of(&all, "zh");
        assert_eq!((plan.kind, plan.connectors), (PackageKind::Package, 7));
        assert_eq!(PackageKind::of(&all.facts), PackageKind::Connector, "once it is there");
        assert_eq!(
            plan.reaches,
            [
                ports("bridge", &[9876, 9877]),
                ports("Sketchpad", &[7000]),
                Reaches::App { identifier: String::from("org.example.notes") },
                Reaches::Container { image: image.clone() },
                ports("here", &[7100]),
                ports("v6", &[443]),
            ]
        );
        let [found] = search([&Arc::new(all)], "", "zh").try_into().unwrap();
        assert_eq!((found.ports, found.is_hosted), (vec![9876, 9877], Some(true)), "one is somewhere else");

        // Whoever was shown some of it was not shown the rest.
        let shown = [ports("bridge", &[9876]), ports("bridge", &[9877]), plan.reaches[2].clone()];
        let is_among: Vec<_> = plan.reaches.iter().map(|reaches| reaches.is_among(&shown)).collect();
        assert_eq!(is_among, [true, false, true, false, false, false]);
        assert!(ports("nothing", &[]).is_among(&[]));
        assert_eq!((found.setup, found.app.as_deref()), (Some(setup), Some("org.example.notes")));
        assert_eq!(found.image, Some(image));
        let here = of(&json!([server("here", "http://127.0.0.1:7100/mcp")]));
        let [found] = search([&Arc::new(here)], "", "zh").try_into().unwrap();
        assert_eq!((found.ports, found.is_hosted), (vec![7100], Some(false)), "a server of this computer");
    }
}
