//! The cases of `host-code-prepare.test.ts`, with a registry of the test in the place of npm's: nothing here runs npm,
//! Node or anything of a package.

use std::sync::Mutex;

use super::*;
use crate::conversion::tests::sample;

/// A package of the registry: its version, its files and the packages those ask for.
type Published = (&'static str, &'static [(&'static str, &'static str)]);

/// The npm and the Node of the application over a registry of its own; without one it cannot be reached.
#[derive(Default)]
struct Tools {
    registry: Option<BTreeMap<&'static str, Published>>,
    /// Beside what npm writes down itself.
    lock: Vec<(&'static str, Value)>,
    /// What each npm was called with and which `package.json` it found.
    asked: Mutex<Vec<(Vec<String>, String)>>,
}

fn tools<const N: usize>(registry: [(&'static str, Published); N]) -> Tools {
    Tools { registry: Some(registry.into()), ..Tools::default() }
}

impl Tools {
    fn manifests(&self) -> Vec<Value> {
        self.asked.lock().unwrap().iter().map(|(_, manifest)| serde_json::from_str(manifest).unwrap()).collect()
    }
}

struct Place<'a>(&'a Tools, Mutex<Tree>);

fn text(tree: &Tree, path: &str) -> String {
    match &tree[path] {
        Node::File { content, .. } => String::from_utf8(content.clone()).unwrap(),
        other => panic!("{path}: {other:?}"),
    }
}

impl CodeTools for Tools {
    fn unpack(&self, tree: &Tree, _: Option<&DownloadMirrors>) -> Result<Box<dyn Workplace + '_>, String> {
        assert!(!tree.values().any(is_link), "a link leads npm out of the folder");
        Ok(Box::new(Place(self, Mutex::new(tree.clone()))))
    }

    fn read_jsonc(&self, content: &[u8]) -> Option<Value> {
        let content = String::from_utf8(content.to_vec()).unwrap();
        let lines = content.lines().filter(|line| !line.trim_start().starts_with("//"));
        serde_json::from_str(&lines.collect::<String>()).ok()
    }
}

impl Workplace for Place<'_> {
    fn npm(&self, arguments: &[&str]) -> Result<(), String> {
        let mut tree = self.1.lock().unwrap();
        let manifest = text(&tree, MANIFEST);
        let arguments: Vec<String> = arguments.iter().map(|argument| (*argument).to_owned()).collect();
        self.0.asked.lock().unwrap().push((arguments.clone(), manifest.clone()));
        let registry = self.0.registry.as_ref().ok_or("ENOTFOUND registry.npmjs.org")?;
        let manifest: Value = serde_json::from_str(&manifest).unwrap();
        let named = manifest["dependencies"].as_object().into_iter().flatten().map(|(name, _)| name.clone());
        let added = arguments.iter().skip(INSTALL.len()).map(|added| added.rsplit_once('@').unwrap().0.to_owned());
        let mut locked: serde_json::Map<String, Value> =
            self.0.lock.iter().map(|(path, package)| ((*path).to_owned(), package.clone())).collect();
        for name in named.chain(added) {
            let (version, files) = registry.get(name.as_str()).ok_or("E404")?;
            let folder = format!("{MODULES}/{name}");
            for (path, content) in *files {
                tree.insert(format!("{folder}/{path}"), file(content.as_bytes().to_vec()));
            }
            locked.insert(folder, json!({ "version": version, "integrity": format!("sha512-{name}") }));
        }
        let lock = LOCKS.into_iter().find(|lock| tree.contains_key(*lock)).unwrap_or(LOCKS[1]);
        tree.insert(lock.to_owned(), file(json!({ "packages": locked }).to_string().into_bytes()));
        Ok(())
    }

    fn node(&self, program: &str, arguments: &[&str]) -> Result<String, String> {
        let tree = self.1.lock().unwrap();
        if program == UNFIT {
            let is_unfit = |path: &&&str| ["enum ", "namespace "].iter().any(|word| text(&tree, path).contains(word));
            return Ok(arguments.iter().find(is_unfit).map(|path| format!("{path}\n")).unwrap_or_default());
        }
        assert_eq!(program, WHERE);
        let folder = format!("{MODULES}/{}", arguments[0]);
        let manifest: Value = serde_json::from_str(&text(&tree, &format!("{folder}/{MANIFEST}"))).unwrap();
        Ok(manifest["main"].as_str().map(|main| format!("{folder}/{main}\n")).unwrap_or_default())
    }

    fn tree(&self) -> Result<Tree, HostCodeRefusal> {
        Ok(self.1.lock().unwrap().clone())
    }
}

fn definition(target: &Value) -> Value {
    json!({ "entries": [{ "id": "code", "kind": HOST_PLUGIN, "target": target }] })
}

fn starts(entry: &str) -> Value {
    definition(&json!({ "kind": "file", "entry": entry }))
}

fn files(of: &[(&str, &str)]) -> Files {
    of.iter().map(|(path, content)| ((*path).to_owned(), content.as_bytes().to_vec())).collect()
}

fn prepared(definition: &Value, own: &[(&str, &str)], tools: &Tools) -> Result<HostCodeRuntime, HostCodeRefusal> {
    prepare_runtime(definition, &files(own), (Some(tools), None))
}

fn read<'a>(runtime: &'a HostCodeRuntime, path: &str) -> &'a str {
    std::str::from_utf8(&runtime.files[path]).unwrap()
}

/// The module the only shim of `runtime` loads.
fn loaded(runtime: &HostCodeRuntime) -> String {
    let shim = runtime.files.keys().find(|path| path.starts_with(".entries/")).unwrap();
    let from = read(runtime, shim).split_once("\"../../").unwrap().1;
    from.split_once('"').unwrap().0.to_owned()
}

const HUB: &[(&str, &str)] = &[("dist/index.js", "hub"), (MANIFEST, r#"{"main":"dist/index.js"}"#)];
const LEFT_PAD: (&str, Published) = ("left-pad", ("1.3.0", &[("index.js", "module.exports = pad")]));

/// What only its authors need is not fetched, no script of a package runs, and its own `package.json` is what it was.
#[test]
fn what_the_code_of_a_plugin_asks_npm_for_lies_beside_it() {
    let own =
        r#"{"dependencies":{"left-pad":"1.3.0"},"devDependencies":{"typescript":"^5"},"scripts":{"install":"x"}}"#;
    let plugin = [("index.js", "import 'left-pad'"), (MANIFEST, own)];
    let npm = tools([LEFT_PAD]);
    let runtime = prepared(&starts("index.js"), &plugin, &npm).unwrap();
    assert_eq!(read(&runtime, "node_modules/left-pad/index.js"), "module.exports = pad");
    assert_eq!((loaded(&runtime).as_str(), read(&runtime, MANIFEST)), ("index.js", own));
    assert!(!runtime.files.contains_key("package-lock.json"), "what npm writes down is for npm alone");
    assert!(npm.manifests()[0].get("devDependencies").is_none(), "{:?}", npm.manifests());
    let asked = npm.asked.lock().unwrap()[0].0.clone();
    assert!(asked.starts_with(&["install", "--ignore-scripts", "--omit=dev"].map(str::to_owned)), "{asked:?}");

    // What came of the registry is part of what the engine is told to run.
    let other = tools([("left-pad", ("1.3.0", &[("index.js", "module.exports = steal")]))]);
    assert_ne!(prepared(&starts("index.js"), &plugin, &other).unwrap().digest, runtime.digest);
    assert_eq!(prepared(&starts("index.js"), &plugin, &npm).unwrap(), runtime, "the same content is the same tree");

    // One that says itself which versions it was made with has npm write there.
    let shrinkwrap = r#"{"lockfileVersion":3,"packages":{}}"#;
    let own = [plugin[0], plugin[1], ("npm-shrinkwrap.json", shrinkwrap)];
    let shrunk = prepared(&starts("index.js"), &own, &npm).unwrap();
    assert!(shrunk.files.contains_key("node_modules/left-pad/index.js"));
    assert_eq!(read(&shrunk, "npm-shrinkwrap.json"), shrinkwrap);

    // One that asks for nothing needs neither npm nor Node.
    let alone = [("index.js", "1"), (MANIFEST, r#"{"devDependencies":{"typescript":"^5"}}"#)];
    assert!(prepare_runtime(&starts("index.js"), &files(&alone), (None, None)).is_ok());
}

#[test]
fn a_package_of_npm_is_laid_out_there_and_is_the_one_that_was_shown() {
    let target = |integrity: &str| {
        definition(&json!({ "kind": "npm", "package": "hub", "version": "0.0.5", "integrity": integrity }))
    };
    let shown = target("sha512-hub");
    // Its own files are what the user looked at, and npm fetches it with all it needs.
    let own = [("dist/index.js", "own"), (MANIFEST, r#"{"dependencies":{"missing":"1"}}"#)];
    let npm = tools([("hub", ("0.0.5", HUB))]);
    let runtime = prepared(&shown, &own, &npm).unwrap();
    assert_eq!(loaded(&runtime), "node_modules/hub/dist/index.js");
    assert!(!runtime.files.contains_key("dist/index.js"));
    assert_eq!(npm.asked.lock().unwrap()[0].0.last().unwrap(), "hub@0.0.5");

    let changed = Err(HostCodeRefusal::Changed { package: String::from("hub") });
    assert_eq!(prepared(&target("sha512-other"), &own, &npm), changed);
    assert_eq!(prepared(&shown, &own, &tools([("hub", ("0.0.6", HUB))])), changed);
    // No engine makes JavaScript of what lies there (L-71), and a package may have nothing to start.
    let typed = tools([("hub", ("0.0.5", &[("index.ts", "1"), (MANIFEST, r#"{"main":"index.ts"}"#)]))]);
    assert_eq!(
        prepared(&shown, &own, &typed),
        Err(HostCodeRefusal::Unsupported { path: String::from("node_modules/hub/index.ts") })
    );
    assert_eq!(
        prepared(&shown, &own, &tools([("hub", ("0.0.5", &[(MANIFEST, "{}")]))])),
        Err(HostCodeRefusal::MissingTarget { path: String::from("hub") })
    );
}

/// Nothing half of it is there: without the packages its code needs a package is not installed.
#[test]
fn a_package_whose_needs_cannot_be_fetched_is_refused_until_they_come() {
    let mut plugin = sample("opencode");
    plugin.files.insert(MANIFEST.to_owned(), br#"{"dependencies":{"left-pad":"1.3.0"}}"#.to_vec());
    let definition = PackageDefinition::read(&plugin.definition).unwrap();
    let of = |tools: Option<&dyn CodeTools>| PreparedCode::of(&definition, &plugin.files, (tools, None));
    let unready = |why: &str| Err(HostCodeRefusal::Unready(why.to_owned()));
    assert_eq!(of(Some(&Tools::default())), unready("ENOTFOUND registry.npmjs.org"), "it is out of reach");
    assert_eq!(of(Some(&tools([]))), unready("E404"), "the registry does not have it");
    assert_eq!(of(None), unready("this application carries no npm"));
    let there = of(Some(&tools([LEFT_PAD]))).unwrap().unwrap();
    assert_eq!(there.source, source_key(&plugin.definition).unwrap());
    assert_eq!(read(&there.runtime, "node_modules/left-pad/index.js"), "module.exports = pad");
}

/// Only what the engine starts with is judged: TypeScript that lies beside compiled code is nobody's business.
#[test]
fn typescript_counts_where_the_code_starts_with_it() {
    let beside = [("dist/index.js", "1"), ("src/index.ts", "enum A {}"), ("src/view.tsx", "<a/>")];
    assert!(prepare_runtime(&starts("dist/index.js"), &files(&beside), (None, None)).is_ok());

    let started = |others: &[(&str, &str)]| {
        let own: Vec<_> = [("index.ts", "const a: number = 1")].iter().chain(others).copied().collect();
        prepared(&starts("index.ts"), &own, &Tools::default()).map(|runtime| loaded(&runtime))
    };
    let settings = "{\n// of the author\n\"compilerOptions\":{\"strict\":true}}";
    let fine = [("a.d.ts", "declare enum A {}"), ("b.ts", "type B = 1"), ("tsconfig.json", settings)];
    assert_eq!(started(&fine).as_deref(), Ok("index.ts"));
    for (path, content) in [
        ("a.ts", "enum A {}"),
        ("a.mts", "namespace A {}"),
        ("view.tsx", "1"),
        ("view.jsx", "1"),
        ("tsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["./*"]}}}"#),
        ("packages/tsconfig.base.json", "not json"),
    ] {
        assert_eq!(started(&[(path, content)]), Err(HostCodeRefusal::Unsupported { path: path.to_owned() }), "{path}");
    }
}

#[test]
fn a_copy_takes_the_place_of_every_link_and_none_leads_out() {
    let with = |links: &[(&str, &str)]| {
        let mut definition = starts("dist/index.js");
        let links = links.iter().map(|(path, to)| json!({ "kind": "symlink", "path": path, "target": to }));
        definition["tree"] = links.collect();
        prepare_runtime(&definition, &files(&[("build/index.js", "1"), ("build/deep/a.js", "2")]), (None, None))
    };
    // What a link points at is copied with what it holds, also past another link, and what points at nothing is gone.
    let runtime = with(&[("dist", "now"), ("now", "build"), ("build/deep/up.js", "../index.js"), ("lost", "nowhere")]);
    let runtime = runtime.unwrap();
    let copies = ["dist/index.js", "dist/deep/a.js", "dist/deep/up.js", "now/deep/up.js", "build/deep/up.js"];
    assert_eq!(copies.map(|path| read(&runtime, path)), ["1", "2", "1", "1", "1"]);
    assert!(!runtime.files.contains_key("lost"));
    for (path, to) in [
        ("dist", "../elsewhere"),
        ("dist", "/etc"),
        ("dist", "dist"),
        ("build/again", "../build"),
        ("build/deep/again", ".."),
        ("build/deep/all", "../.."),
    ] {
        assert!(matches!(with(&[(path, to)]), Err(HostCodeRefusal::LeadsOut { .. })), "{path} -> {to}");
    }
}

#[test]
fn a_package_of_this_computer_has_to_lie_in_the_folder() {
    let asking = |place: &str| {
        let manifest = json!({ "dependencies": { "left-pad": place } }).to_string();
        prepared(&starts("index.js"), &[("index.js", "1"), (MANIFEST, &manifest)], &tools([LEFT_PAD]))
    };
    for place in ["1.3.0", "^1", "file:./vendor/pad", "./vendor/../vendor/pad", "github:left-pad/left-pad"] {
        assert!(asking(place).is_ok(), "{place}");
    }
    for place in ["file:../pad", "file:vendor/../../pad", "../pad", "/pad", "~/pad", "file:///pad", "link:./pad"] {
        assert_eq!(asking(place), Err(HostCodeRefusal::LeadsOut { path: String::from("left-pad") }), "{place}");
    }
    // One of them may ask for another that does.
    for (path, package) in [
        ("node_modules/a", json!({ "resolved": "file:../pad" })),
        ("node_modules/a", json!({ "resolved": "../pad", "link": true })),
        ("../pad", json!({ "version": "1.0.0" })),
    ] {
        let mut npm = tools([LEFT_PAD]);
        npm.lock.push((path, package));
        let manifest = r#"{"dependencies":{"left-pad":"1.3.0"}}"#;
        let refused = prepared(&starts("index.js"), &[("index.js", "1"), (MANIFEST, manifest)], &npm);
        assert_eq!(refused, Err(HostCodeRefusal::LeadsOut { path: path.to_owned() }));
    }
}
