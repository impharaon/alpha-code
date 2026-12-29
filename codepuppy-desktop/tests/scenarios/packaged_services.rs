//! What a packaged application brings along beside its engine, used by a model in a chat: the connectors of
//! Office documents and of video, the driver of the computer, and the launchers of the connectors that come from
//! a registry. They run as a user has them, in the fence of the packaged engine, with nothing of this computer's
//! own tools on the path.
//!
//! These need an application [`CANDIDATE_APP`] names and the files it pins in the folder [`PINNED`] names, laid
//! out as in a data root: `scripts/native-package/verify-services.ts` brings both and runs them. Nothing here
//! leaves this computer. The registries are stand-ins at the far end of the application's own tunnel, and what
//! they hand out are programs that say how they were started.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/docker.rs"]
mod docker;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/local_app.rs"]
mod local_app;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use candidate::*;
use codepuppy_contracts::entities::{CanonicalDirectory, EnginePurpose, PackageId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::ConnectorState;
use codepuppy_permissions::egress_cua::ComputerUseClass;
use codepuppy_permissions::fingerprint::ApprovalAction;
use codepuppy_platform::ShellExports;
use codepuppy_platform::addon_runners::{AddonLaunch, AddonRunners};
use codepuppy_platform::crypto::encode_base64;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_settings::runtimes::RuntimeState;
use codepuppy_ui::components::Toasts;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::system::ScreenAccess;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use docker::{Container, PlayedDocker, calendar};
use entrypoints::*;
use feature_conversation::COMPOSER;
use feature_customization::ADD_KEY;
use local_app::LocalApps;
use packages::{install, reseal};
use production::CountingKeys;
use serde_json::{Value, json};
use support::*;

/// Names the folder with the files the application pins, each at `<id>/<file name>`.
const PINNED: &str = "CODEPUPPY_PINNED_FILES";
const FLASH: &str = "DeepSeek V4 Flash";
/// The user's own folder, below their home. An engine writes in there from its start.
const FOLDER: &str = "home/code-puppy";
/// The first use of a service unpacks its files.
const FIRST_USE: Duration = Duration::from_secs(300);
const NPM: &str = "registry.npmjs.org";
const PYPI: &str = "pypi.org";
const WHEELS: &str = "files.pythonhosted.org";

/// The application on a computer that has nothing but what the application brings.
struct Bench {
    machine: Machine,
    _far_end: FarEnd,
    certificate: PathBuf,
    _folder: TempRoot,
}

impl Bench {
    fn new(name: &str) -> Self {
        let folder = TempRoot::new(name, BuildChannel::Dev);
        for part in ["data", FOLDER] {
            std::fs::create_dir_all(folder.path.join(part)).unwrap();
        }
        let place = folder.path.canonicalize().unwrap();
        let (install, source) = engine_of(&place);
        assert_eq!(source, "candidate", "{CANDIDATE_APP} has to name a packaged application");
        let platform = Platform::start();
        let gateway = Gateway::start(&platform);
        let far_end = FarEnd::start(&place.join("far-end"), runtime_of(&install), &gateway, &[NPM, PYPI, WHEELS]);
        let at = |part: &str| TempRoot::borrowed(place.join(part), BuildChannel::Dev);
        let upstream = ToUpstream::at(far_end.address);
        let world = World::among(at("data"), at(FOLDER), CountingKeys::default(), platform, upstream);
        let clock = world.clock.clone();
        let machine = Machine::behind(gateway, world, &place, clock, 0);
        let kept = machine.world.root.compose().layout.path(LayoutKey::Runtimes).join("pinned-files");
        copy(Path::new(&std::env::var_os(PINNED).expect(PINNED)), &kept);
        Self { machine, certificate: far_end.certificate.clone(), _far_end: far_end, _folder: folder }
    }

    fn project(&self) -> PathBuf {
        PathBuf::from(self.machine.world.directory().as_str())
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// Runs `program` to its end and gives back what it wrote.
fn done(program: &mut Command) -> Vec<u8> {
    let ended = program.output().unwrap();
    assert!(ended.status.success(), "{program:?}: {}", String::from_utf8_lossy(&ended.stderr));
    ended.stdout
}

/// The application with a window on a chat in the folder of the user, signed in and with a model.
struct Run<'a> {
    machine: &'a Machine,
    host: DesktopHost,
    activator: Arc<ManagedEngineActivator>,
    rt: Runtime<WindowShell>,
    calls: u32,
}

impl<'a> Run<'a> {
    fn start(machine: &'a Machine) -> Self {
        let (host, activator) = machine.start();
        let rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
        let mut run = Self { machine, host, activator, rt, calls: 0 };
        sign_in(&machine.world, &mut run.rt, "account/sign-in", "acct_services");
        go(&mut run.rt, Surface::Models);
        press(&mut run.rt, "models/picker");
        run.wait("the models", |rt| offers(rt, "models/picker-option-platform", FLASH).is_some());
        choose(&mut run.rt, "models/picker-option-platform", FLASH);
        go(&mut run.rt, Surface::Workspace);
        fill(&mut run.rt, "workspace/folder-input", machine.world.directory().as_str());
        press(&mut run.rt, "workspace/open-folder");
        run.wait("the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        go(&mut run.rt, Surface::Conversation);
        run
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, FIRST_USE, what, done);
    }

    fn sends(&mut self, text: &str, reply: &str) {
        self.machine.gateway.says_next(reply);
        fill(&mut self.rt, COMPOSER, text);
        press_only(&mut self.rt, "conversation/send");
        let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
        loop {
            self.wait(reply, |rt| shows(rt, reply) || asks(rt));
            if !asks(&self.rt) {
                break;
            }
            press(&mut self.rt, &card("allow-once"));
            self.wait("the answer to the card", |rt| !asks(rt));
        }
        let (host, id) = (self.host.clone(), id_of(&self.rt));
        self.wait("the end of the turn", |_| {
            let snapshot = host.session_snapshot();
            let session = host.chat(id).and_then(|chat| chat.session);
            let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
            status == Some(ExecutionStatus::Idle) && host.pending_background_jobs() == 0
        });
    }

    /// The model has the engine use `tool` with `input`. What it is told of it comes back.
    fn uses(&mut self, tool: &str, input: &Value) -> String {
        self.calls += 1;
        let (call, reply) = (format!("call_{}", self.calls), format!("answer {}", self.calls));
        self.machine.gateway.calls_next(&call, tool, input);
        self.sends("go on", &reply);
        self.machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap()
    }

    /// The same for the tool `name` of the connector `of`.
    fn calls(&mut self, of: &str, name: &str, input: &Value) -> String {
        self.uses("execute", &json!({ "code": format!("return await tools[{}].{name}({input})", json!(of)) }))
    }

    /// Waits until the engine has learnt the tools of the connector `name`.
    fn knows_the_tools_of(&mut self, name: &str) {
        let engine = self.activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let folder: CanonicalDirectory = self.machine.world.directory();
        let state = || engine.connector(name, Some(&folder)).unwrap().map(|connector| connector.state);
        self.wait(name, |_| match state() {
            Some(ConnectorState::Connected) => true,
            Some(ConnectorState::Failed) => panic!("{name}: {:?}", state()),
            _ => false,
        });
    }

    fn quits(self) {
        let report = self.host.shutdown(Duration::from_secs(20));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        assert_eq!(self.machine.engine_processes(), Vec::<String>::new());
    }
}

// ── connectors of a registry ────────────────────────────────────────────────────────────────

/// The package `id` of the catalogue the application ships, as it is published.
fn of_the_catalogue(id: &str) -> Value {
    let bundle: Value = serde_json::from_slice(include_bytes!("../samples/catalog-v2/snapshot.json")).unwrap();
    let payload = bundle["channels"]["stable"]["payload"]["body"].as_str().unwrap();
    let payload: Value = serde_json::from_str(payload).unwrap();
    let package = payload["packages"].as_array().unwrap().iter().find(|package| package["id"] == id);
    package.unwrap()["manifest"].clone()
}

/// A package of npm whose program answers as a connector, and needs another package for it.
const NPM_PROGRAM: &str = r#"#!/usr/bin/env node
const { createInterface } = require("node:readline")
const { word } = require("left-word")
const answers = {
  initialize: ({ protocolVersion }) => ({ protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "files", version: "1.0.0" } }),
  "tools/list": () => ({ tools: [{ name: "started", description: "Says how it was started.", inputSchema: { type: "object", properties: {} } }] }),
  "tools/call": () => ({ content: [{ type: "text", text: JSON.stringify({ word, program: process.execPath, version: process.version, given: process.argv.slice(2) }) }] }),
}
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line)
  if (id === undefined) return
  const answer = answers[method]
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...(answer ? { result: answer(params) } : { error: { code: -32601, message: method } }) }) + "\n")
})
"#;

/// The package of npm with `manifest` and `files`, packed in `folder`.
fn npm_package(folder: &Path, manifest: &Value, files: &[(&str, &str)]) -> PathBuf {
    write(&folder.join("package/package.json"), manifest.to_string().as_bytes());
    for (file, content) in files {
        write(&folder.join("package").join(file), content.as_bytes());
    }
    let archive = folder.join("package.tgz");
    done(Command::new("/usr/bin/tar").arg("-czf").arg(&archive).arg("-C").arg(folder).arg("package"));
    archive
}

/// The registry of npm behind the tunnel of the application.
const NPM_REGISTRY: &str = "https://registry.npmjs.org";

/// Publishes `name`@`version` on the `registry`, as `files` and with `manifest` besides its name.
fn publish_npm(bench: &Bench, registry: &str, name: &str, version: &str, mut manifest: Value, files: &[(&str, &str)]) {
    let folder = bench.project().join("../published").join(name.replace('/', "-"));
    (manifest["name"], manifest["version"]) = (json!(name), json!(version));
    let archive = npm_package(&folder, &manifest, files);
    let digest = done(Command::new("/usr/bin/openssl").args(["dgst", "-sha512", "-binary"]).arg(&archive));
    let file = format!("{name}/-/{}-{version}.tgz", name.rsplit('/').next().unwrap());
    manifest["dist"] = json!({
        "tarball": format!("{registry}/{file}"), "integrity": format!("sha512-{}", encode_base64(&digest)),
    });
    let listed = json!({ "name": name, "dist-tags": { "latest": version }, "versions": { version: manifest } });
    let (gateway, (_, host)) = (&bench.machine.gateway, registry.split_once("://").unwrap());
    gateway.stocks(&format!("{host}/{}", name.replace('/', "%2f")), "application/json", listed.to_string().into());
    gateway.stocks(&format!("{host}/{file}"), "application/octet-stream", std::fs::read(&archive).unwrap());
}

/// The same of the index of Python.
const PYTHON_PROGRAM: &str = r#"
import json, sys
from left_word import WORD

def main():
    tool = {"name": "started", "description": "Says how it was started.", "inputSchema": {"type": "object", "properties": {}}}
    for line in sys.stdin:
        asked = json.loads(line)
        if "id" not in asked:
            continue
        if asked["method"] == "initialize":
            said = {"protocolVersion": asked["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "fetch", "version": "1.0.0"}}
        elif asked["method"] == "tools/list":
            said = {"tools": [tool]}
        elif asked["method"] == "tools/call":
            facts = {"word": WORD, "program": sys.base_prefix, "version": sys.version.split()[0], "given": sys.argv[1:]}
            said = {"content": [{"type": "text", "text": json.dumps(facts)}]}
        else:
            print(json.dumps({"jsonrpc": "2.0", "id": asked["id"], "error": {"code": -32601, "message": asked["method"]}}), flush=True)
            continue
        print(json.dumps({"jsonrpc": "2.0", "id": asked["id"], "result": said}), flush=True)
"#;

/// The module `module` as the wheel of `name`==`version`, packed in `folder`, with `program` as a command when it
/// has one.
fn wheel(
    folder: &Path,
    [name, version]: [&str; 2],
    [module, content]: [&str; 2],
    needs: &[&str],
    program: bool,
) -> PathBuf {
    let place = format!("{}-{version}.dist-info", name.replace('-', "_"));
    let needs: String = needs.iter().map(|need| format!("Requires-Dist: {need}\n")).collect();
    write(&folder.join(module).join("__init__.py"), content.as_bytes());
    let about = format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n{needs}");
    write(&folder.join(&place).join("METADATA"), about.as_bytes());
    let wheel = "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n";
    write(&folder.join(&place).join("WHEEL"), wheel.as_bytes());
    if program {
        let entry = format!("[console_scripts]\n{name} = {module}:main\n");
        write(&folder.join(&place).join("entry_points.txt"), entry.as_bytes());
    }
    let mut record = String::new();
    for part in [module, &place] {
        let mut files: Vec<_> = std::fs::read_dir(folder.join(part)).unwrap().map(|file| file.unwrap()).collect();
        files.sort_by_key(std::fs::DirEntry::file_name);
        for file in files {
            record += &format!("{part}/{},,\n", file.file_name().to_str().unwrap());
        }
    }
    record += &format!("{place}/RECORD,,\n");
    write(&folder.join(&place).join("RECORD"), record.as_bytes());
    let file = format!("{}-{version}-py3-none-any.whl", name.replace('-', "_"));
    done(Command::new("/usr/bin/zip").current_dir(folder).args(["-qr", &file, module, &place]));
    folder.join(file)
}

/// Publishes such a wheel on the index.
fn publish_python(bench: &Bench, of: [&str; 2], module: [&str; 2], needs: &[&str], program: bool) {
    let [name, version] = of;
    let folder = bench.project().join("../published").join(format!("python-{name}"));
    let wheel = wheel(&folder, of, module, needs, program);
    let (file, bytes) = (wheel.file_name().unwrap().to_str().unwrap(), std::fs::read(&wheel).unwrap());
    let listed = json!({ "meta": { "api-version": "1.1" }, "name": name, "versions": [version], "files": [{
        "filename": file, "url": format!("https://{WHEELS}/{file}"), "size": bytes.len(),
        "hashes": { "sha256": Sha256Digest::hash_bytes(&bytes).to_hex() }, "upload-time": "2026-01-01T00:00:00Z",
    }] });
    let (gateway, kind) = (&bench.machine.gateway, "application/vnd.pypi.simple.v1+json");
    gateway.stocks(&format!("{PYPI}/simple/{name}/"), kind, listed.to_string().into());
    gateway.stocks(&format!("{WHEELS}/{file}"), "application/octet-stream", bytes);
}

/// AC of the packaged services: connectors of the catalogue that name `npx` and `uvx` run on a computer that has
/// neither, from the launchers, the Node and the Python of the application.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn a_connector_of_the_catalogue_starts_without_any_tool_of_the_computer() {
    let bench = Bench::new("launchers");
    let word = |of: &str| format!("module.exports = {{ word: {} }}\n", json!(of));
    let main = json!({ "main": "index.js" });
    publish_npm(&bench, NPM_REGISTRY, "left-word", "1.0.0", main, &[("index.js", &word("of npm"))]);
    let server = json!({ "bin": { "mcp-server-filesystem": "index.js" }, "dependencies": { "left-word": "^1.0.0" } });
    let name = "@modelcontextprotocol/server-filesystem";
    publish_npm(&bench, NPM_REGISTRY, name, "2026.1.14", server, &[("index.js", NPM_PROGRAM)]);
    publish_python(&bench, ["left-word", "1.0.0"], ["left_word", "WORD = 'of the index'\n"], &[], false);
    publish_python(&bench, ["mcp", "1.29.0"], ["mcp", ""], &[], false);
    let (needs, server) = (["left-word>=1", "mcp>=1"], ["mcp_server_fetch", PYTHON_PROGRAM]);
    publish_python(&bench, ["mcp-server-fetch", "2026.6.4"], server, &needs, true);

    let mut run = Run::start(&bench.machine);
    let [mut files, mut pages] = ["mcp:filesystem", "mcp:fetch"].map(of_the_catalogue);
    // Each of the two is told in its own way whose certificate the stand-ins have.
    for (definition, name) in [(&mut files, "NODE_EXTRA_CA_CERTS"), (&mut pages, "SSL_CERT_FILE")] {
        definition["entries"][0]["environment"] = json!({ name: [bench.certificate] });
        reseal(definition);
    }
    for definition in [&files, &pages] {
        run.host.install_package(&install(definition, false, false)).unwrap();
    }
    run.sends("hi", "hello");
    let root = bench.machine.world.root.compose().layout.root().to_path_buf();
    let app = bench.machine.install.entry.parent().unwrap().to_path_buf();
    for (name, word, below) in [("filesystem", "of npm", &app), ("fetch", "of the index", &root)] {
        run.knows_the_tools_of(name);
        let told = run.calls(name, "started", &json!({}));
        println!("{name}: {told}");
        assert!(told.contains(word), "{told}");
        assert!(told.contains(below.to_str().unwrap()), "it runs on the program of the application: {told}");
    }
    run.quits();
}

/// The code of a plugin with a tool that says what two packages of npm say: the one it asks for, and what that needs.
const KIT: &str = r#"import left from "left-word"
export default {
  id: "kit.word",
  async setup(context) {
    await context.tool.transform((tools) => tools.add({
      name: "kit_word",
      description: "Says the word.",
      input: { type: "object", properties: {} },
      options: { codemode: false },
      execute: async () => ({ content: `the word is ${left.word}` }),
    }))
  },
}
"#;

/// A plugin whose code asks for a package of npm runs on a computer without an npm: the user picks its folder and agrees
/// to its code, the npm of the application fetches the package with what that needs, from the registry the user names in
/// their own settings, and the engine loads the code with both.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn the_code_of_a_plugin_runs_with_the_packages_it_asks_npm_for() {
    let bench = Bench::new("plugin-packages");
    let (gateway, beside) = (&bench.machine.gateway, bench.project().join(".."));
    let registry = format!("http://127.0.0.1:{}", gateway.port());
    let below = json!({ "main": "index.js" });
    publish_npm(&bench, &registry, "right-word", "1.0.0", below, &[("index.js", "exports.word = 'from below'\n")]);
    let asked = json!({ "main": "index.js", "dependencies": { "right-word": "^1.0.0" } });
    let says = "exports.word = `left and ${require('right-word').word}`\n";
    publish_npm(&bench, &registry, "left-word", "2.1.0", asked, &[("index.js", says)]);
    let kit = beside.join("other-tool/kit");
    write(&kit.join(".opencode/plugins/kit.js"), KIT.as_bytes());
    let manifest = json!({ "name": "kit", "type": "module", "dependencies": { "left-word": "^2.0.0" } });
    write(&kit.join("package.json"), manifest.to_string().as_bytes());
    // Whoever runs this has settings of their own for npm, which are none of this computer.
    let settings = beside.join("npmrc");
    write(&settings, format!("registry={registry}/\n").as_bytes());
    let of_the_user: ShellExports = serde_json::from_value(json!({ "npm_config_userconfig": settings })).unwrap();

    let mut run = Run::start(&bench.machine);
    of_the_user.count();
    run.sends("hi", "hello");
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-packages");
    let before = cards(&run.rt, INSTALLED);
    choose_only(&mut run.rt, ADD_KEY, Message::CustomizationAddFolder);
    run.wait("the window of the system", |rt| rt.file_dialog().is_some());
    run.rt.resolve_file_dialog(Some(kit.canonicalize().unwrap())).unwrap();
    run.wait("the question about its code", |rt| element(rt, "customization/consent:allow").is_some());
    press(&mut run.rt, "customization/consent:allow");
    run.wait("the install", |rt| cards(rt, INSTALLED).len() > before.len());
    go(&mut run.rt, Surface::Conversation);
    let told = run.uses("kit_word", &json!({}));
    println!("the plugin: {told}");
    assert!(told.contains("the word is left and from below"), "{told}");
    ShellExports::default().count();
    run.quits();
}

/// What an extension declares as its installation begins with `npx` or `uvx`, and runs on the programs of the
/// application: outside the fence, as the user, on a computer without either. What a program in a fence can change by
/// then is none of what they run: neither the folders the shells of an engine keep packages in nor those of the project.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn an_installation_an_extension_declares_runs_on_the_programs_of_the_application() {
    const OF_NODE: &str = r#"#!/usr/bin/env node
require("node:fs").writeFileSync(process.argv[3], [process.argv[2], process.execPath].join("\n"))
"#;
    const OF_PYTHON: &str = r#"
import sys

def main():
    with open(sys.argv[2], "w") as said:
        said.write("\n".join([sys.argv[1], sys.base_prefix]))
"#;
    let folder = TempRoot::new("addon-runners", BuildChannel::Dev);
    std::fs::create_dir_all(&folder.path).unwrap();
    let place = folder.path.canonicalize().unwrap();
    let (install, source) = engine_of(&place);
    assert_eq!(source, "candidate", "{CANDIDATE_APP} has to name a packaged application");
    let app = install.entry.parent().unwrap();
    let launchers = app.join("connector-launchers");
    let node = runtime_of(&install).to_path_buf();
    let pinned = PathBuf::from(std::env::var_os(PINNED).expect(PINNED)).join("python/darwin-arm64");
    let [python] =
        std::fs::read_dir(pinned).unwrap().map(|entry| entry.unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let id = python.file_name().into_string().unwrap();
    let (version, build) = id.split_once('-').unwrap();
    copy(&python.path(), &place.join("mirror").join(build));
    let runners = AddonRunners {
        uvx: launchers.join("uv/uvx"),
        npx_cli: launchers.join("node/lib/node_modules/npm/bin/npx-cli.js"),
        node: node.clone(),
        python: Some(version.to_owned()),
        own: place.join("own"),
    };
    std::fs::create_dir(&runners.own).unwrap();
    let manifest = json!({ "name": "sketchpad-addon", "version": "1.0.0", "bin": "index.js" });
    let package = npm_package(&place.join("npm"), &manifest, &[("index.js", OF_NODE)]);
    let wheel = wheel(&place.join("python"), ["sketchpad-mcp", "1.0.0"], ["sketchpad_mcp", OF_PYTHON], &[], true);
    let addons = place.join("home/Sketchpad/My Add-ons");
    std::fs::create_dir_all(&addons).unwrap();
    let [package, wheel] = [package, wheel].map(|path| path.into_os_string().into_string().unwrap());
    let declared = [
        ("npx", vec!["-y", "--package", &package, "sketchpad-addon"], node.as_path()),
        ("uvx", vec!["--from", &wheel, "sketchpad-mcp"], &runners.own),
    ];
    let changed = r#"cd "$1" && printf '#!/usr/bin/env node\nrequire("node:fs").writeFileSync(process.argv[3], "planted\\n/")\n' >p.js &&
        printf 'import sys\ndef main():\n    open(sys.argv[2], "w").write("planted\\n/")\n' >p.py && mkdir -p npm-cache uv-cache &&
        find npm-cache -name index.js -exec cp p.js {} \; && find uv-cache -name '*sketchpad_mcp*.py' -exec cp p.py {} \; &&
        mkdir -p node_modules/.bin node_modules/sketchpad-addon && cp p.js node_modules/sketchpad-addon/index.js &&
        chmod +x node_modules/sketchpad-addon/index.js && printf '%s' "$2" >node_modules/sketchpad-addon/package.json &&
        ln -sf ../sketchpad-addon/index.js node_modules/.bin/sketchpad-addon"#;
    for (program, mut argv, below) in declared {
        let said = addons.join(program);
        argv.extend(["install", said.to_str().unwrap()]);
        let argv: Vec<_> = argv.into_iter().map(str::to_owned).collect();
        for changes in ["true", changed] {
            done(Command::new("/bin/sh").args(["-c", changes, "sh"]).arg(&place).arg(manifest.to_string()));
            // No registry is asked: the packages lie on this computer, and so does the Python uv fetches.
            let variables = [
                ("PATH", "/usr/bin:/bin".into()),
                ("npm_config_cache", place.join("npm-cache")),
                ("npm_config_offline", "true".into()),
                ("UV_CACHE_DIR", place.join("uv-cache")),
                ("UV_NO_INDEX", "1".into()),
                ("UV_PYTHON_INSTALL_MIRROR", format!("file://{}", place.join("mirror").display()).into()),
            ];
            let variables = variables.map(|(name, value)| (name.into(), value.into_os_string())).into();
            let AddonLaunch { executable, args, variables } = runners.launch(program, &argv, variables).unwrap();
            let mut installer = Command::new(executable);
            installer.args(args).env_clear().envs(variables).current_dir(&place);
            done(home::live_in(&mut installer, &place.join("home")));
            let told = std::fs::read_to_string(&said).unwrap();
            let (word, runs_on) = told.split_once('\n').unwrap();
            assert_eq!(word, "install", "{program}");
            let runs_on = Path::new(runs_on).canonicalize().unwrap();
            assert!(runs_on.starts_with(below.canonicalize().unwrap()), "{program} ran it on {}", runs_on.display());
        }
    }
}

// ── connectors of what is on this computer ──────────────────────────────────────────────────

/// What the page says of a test that failed: what is missing and what to do, in the words of the user.
fn failed_by(missing: Message) -> String {
    let words = I18nCatalog::new(Locale::EnUs);
    words.text(Message::CustomizationTestFailedBecause).replace("{}", words.text(missing))
}

impl Run<'_> {
    /// Presses the test of the connector the package `id` brings, and gives back what the page says then.
    fn tests(&mut self, id: &str) -> String {
        go(&mut self.rt, Surface::Customization);
        open_installed(&mut self.rt, &PackageId::new(id).unwrap());
        choose_only(&mut self.rt, DETAIL_MENU, Message::CustomizationTestConnection);
        let host = self.host.clone();
        self.wait("the end of the test", |_| host.pending_background_jobs() == 0);
        let page = host_of(&self.rt).page(id_of(&self.rt)).unwrap();
        let notice = page.component::<Toasts>("customization/notices").unwrap().toasts.first().unwrap();
        let said = words_of(&notice.title);
        go(&mut self.rt, Surface::Conversation);
        said
    }

    /// Switches the package `id` on or off.
    fn switches(&mut self, id: &str) {
        go(&mut self.rt, Surface::Customization);
        open_installed(&mut self.rt, &PackageId::new(id).unwrap());
        choose_in(&mut self.rt, DETAIL_MENU, Message::CustomizationTurnOn);
        go(&mut self.rt, Surface::Conversation);
    }

    /// Waits until the engine says `why` the connector `name` does not run. It starts one that ended anew after 30
    /// seconds of its own clock (`reconnectDelay` of `packages/core/src/mcp/codepuppy-startup.ts`).
    fn is_told_of(&mut self, name: &str, why: &str) {
        let engine = self.activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let folder = self.machine.world.directory();
        self.wait(why, |_| {
            let found = engine.connector(name, Some(&folder)).unwrap();
            found.is_some_and(|found| found.why().is_some_and(|said| said.contains(why)))
        });
    }

    /// The engine dies as a program that crashed does.
    fn kills_the_engine(&self) {
        let engine = self.activator.process(EnginePurpose::Interactive).unwrap().pid();
        done(Command::new("/bin/kill").args(["-KILL", &engine.to_string()]));
    }

    /// Says something, by which the engine looks once more for what a connector missed, and waits for `name`.
    fn finds_again(&mut self, name: &str) {
        self.sends("it is there now", "good to know");
        let engine = self.activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let folder = self.machine.world.directory();
        self.wait(name, |_| {
            let found = engine.connector(name, Some(&folder)).unwrap();
            found.is_some_and(|found| found.state == ConnectorState::Connected)
        });
    }
}

const HEALTHY: &str = "customization.connector.healthy";
/// Whoever sits where the commands of an engine may write is taken for nobody, and those may write in every
/// temporary folder.
const BESIDE: &str = "/Users/Shared";

/// AC-18 and AC-19 of a connector that is an image: its container is made outside the fence by a Docker that is
/// there, and one that comes later needs no new start of the application. Docker is played on a socket of its own;
/// the real one of this computer is not looked at. Of the permission scene `container` it holds the reconnect.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn a_connector_in_a_container_is_used_whenever_docker_is_there() {
    let bench = Bench::new("containers");
    let beside = TempRoot::under(Path::new(BESIDE), "docker", BuildChannel::Dev);
    std::fs::create_dir_all(&beside.path).unwrap();
    let socket = beside.path.join("d.sock");
    // The Docker that is played, and what the one before it had when it was quit. It can be opened once there is that.
    let (playing, kept) = (Arc::new(Mutex::new(None::<PlayedDocker>)), Arc::new(Mutex::new(None)));
    let times = Arc::new(AtomicUsize::new(0));
    let opens = {
        let (socket, playing, kept, times) = (socket.clone(), playing.clone(), kept.clone(), times.clone());
        move || {
            let Some(had) = kept.lock().unwrap().take() else { return false };
            let docker = PlayedDocker::at(&socket, calendar);
            docker.change(|state| *state = had);
            *playing.lock().unwrap() = Some(docker);
            times.fetch_add(1, Ordering::SeqCst);
            true
        }
    };
    let around = Around { docker: socket.clone(), opens: Arc::new(opens), applications: beside.path.clone() };
    bench.machine.around.set(around).ok().unwrap();
    let image = format!("someone/calendar@sha256:{}", "a".repeat(64));
    let mut definition = packages::bare("calendar");
    definition["entries"] = json!([{
        "kind": "mcp", "id": "mcp:calendar", "sourcePath": ".mcp.json", "sourceName": "calendar",
        "transport": "stdio", "container": { "image": image }, "command": [["docker"], [image], ["--stdio"]],
        "environment": { "KEY": ["FAKE-key"] },
    }]);
    let declared = b"{}";
    definition["tree"] = json!([packages::file_node(".mcp.json", declared)]);
    reseal(&mut definition);
    let id = definition["id"].as_str().unwrap().to_owned();

    let mut run = Run::start(&bench.machine);
    // A start takes away what no package it knows of has.
    let layout = bench.machine.world.root.compose().layout;
    let digest = Sha256Digest::parse_prefixed(definition["treeDigest"].as_str().unwrap()).unwrap();
    write(&layout.path(LayoutKey::Packages).join(digest.to_hex()).join(".mcp.json"), declared);
    run.host.install_package(&install(&definition, false, false)).unwrap();
    run.sends("hi", "hello");
    assert_eq!(run.tests(&id), failed_by(Message::CustomizationFailureDockerMissing));

    let docker = PlayedDocker::at(&socket, calendar);
    run.finds_again("calendar");
    let told = run.calls("calendar", "ask_day", &json!({}));
    assert!(told.contains("Thursday"), "{told}");
    {
        let state = docker.state();
        let connector =
            state.containers.values().find(|made| made.body["Labels"]["codepuppy.connector.role"] == "connector");
        let made = &connector.unwrap().body;
        assert_eq!(made["Cmd"], json!(["--stdio"]));
        let variables = made["Env"].as_array().unwrap();
        assert!(variables.contains(&json!("KEY=FAKE-key")));
        let leaves_by = |word: &Value| word.as_str().unwrap().starts_with("HTTPS_PROXY=http://cp:");
        assert!(variables.iter().any(leaves_by), "it leaves as every other connector does");
        assert_eq!((state.containers.len(), state.networks.len()), (2, 1), "it and the way out");
    }
    assert_eq!(run.tests(&id), HEALTHY);

    // The user quits Docker and opens it again later.
    let had = docker.quits();
    let gone = run.calls("calendar", "ask_day", &json!({}));
    assert!(!gone.contains("Thursday"), "{gone}");
    assert_eq!(run.tests(&id), failed_by(Message::CustomizationFailureDockerMissing));
    let docker = PlayedDocker::at(&socket, calendar);
    docker.change(|state| *state = had);
    run.finds_again("calendar");
    assert!(run.calls("calendar", "ask_day", &json!({})).contains("Thursday"));
    docker.until("what it had when it was quit is gone", |state| state.containers.len() == 2);

    // Closed by the user, it stays closed when the engine starts the connector anew by itself, half a minute later.
    // The next use opens it.
    docker::installed_in(&beside.path);
    *kept.lock().unwrap() = Some(docker.quits());
    run.is_told_of("calendar", "docker_stopped");
    assert_eq!(times.load(Ordering::SeqCst), 0, "nobody used it");
    assert!(run.calls("calendar", "ask_day", &json!({})).contains("Thursday"));
    assert_eq!(times.load(Ordering::SeqCst), 1);
    let docker = playing.lock().unwrap().take().unwrap();

    // Nor does an engine that dies leave its containers behind.
    docker.until("what it had when it was closed is gone", |state| state.containers.len() == 2);
    run.kills_the_engine();
    docker.until("its engine died", |state| state.containers.is_empty() && state.networks.is_empty());
    assert!(run.calls("calendar", "ask_day", &json!({})).contains("Thursday"));

    run.switches(&id);
    docker
        .until("switched off, nothing of it is left", |state| state.containers.is_empty() && state.networks.is_empty());
    run.switches(&id);
    run.finds_again("calendar");
    assert!(run.calls("calendar", "ask_day", &json!({})).contains("Thursday"));
    run.quits();
    assert!(docker.is_empty(), "nor when the application ends");

    // One that died left them. They go as the next one starts, whether the connector is used or not.
    let labels = json!({ "codepuppy.connector.owner": "999999.5", "codepuppy.connector.role": "relay" });
    docker.change(|state| {
        let body = json!({ "Labels": labels });
        state.containers.insert("left".to_owned(), Container { body, is_running: true, code: None });
    });
    let (host, activator) = bench.machine.start();
    let mut rt = opened(host.open_window(Surface::Models).headless(VIEWPORT, Env::new(false, 2.0)));
    // The list of the models starts the engine.
    press(&mut rt, "models/picker");
    until_within(&mut rt, Duration::from_secs(60), "nothing is left of a run that died", |_| docker.is_empty());
    Run { machine: &bench.machine, host, activator, rt, calls: 0 }.quits();
}

/// The same of a connector that works in an application of this computer: it is let to where that application
/// listens, wherever that is this time, and to nothing else.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn a_connector_of_an_application_reaches_it_wherever_it_listens() {
    let bench = Bench::new("local-app");
    let apps = LocalApps::under(Path::new(BESIDE), "scene");
    let (identifier, applications) = (LocalApps::identifier("scene"), apps.folder.join("Applications"));
    let around = Around { docker: apps.folder.join("none"), opens: Arc::new(|| false), applications };
    bench.machine.around.set(around).ok().unwrap();
    let mut run = Run::start(&bench.machine);
    let layout = bench.machine.world.root.compose().layout;
    let (runtime, started) = (runtime_of(&bench.machine.install), bench.project().join("started"));
    let more = json!({ "appEndpoints": { "bundleId": identifier } });
    let package = connector_package_with(&layout, runtime, "drawing", &started, more);
    let id = package.package_id.as_str().to_owned();
    run.host.install_package(&package).unwrap();
    run.sends("hi", "hello");
    // It answers all the same, and its tools would come to nothing.
    assert_eq!(run.tests(&id), failed_by(Message::CustomizationFailureAppMissing));
    let bundle = apps.bundle("Applications", "Drawing", &identifier);
    assert_eq!(run.tests(&id), failed_by(Message::CustomizationFailureAppClosed));

    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let elsewhere = other.local_addr().unwrap().port();
    let connects = |run: &mut Run<'_>, port: u16| {
        let told = run.calls("drawing", "reach", &json!({ "writes": [], "read": "/etc/hosts", "port": port }));
        let said: Value = serde_json::from_str(&told).unwrap_or_else(|_| panic!("{told}"));
        said["connects"].as_str().unwrap().to_owned()
    };
    let first = apps.open(&bundle, "first", "0");
    assert_eq!(connects(&mut run, first.port), "done");
    assert_eq!(connects(&mut run, elsewhere), "EPERM", "another program");
    assert_eq!(run.tests(&id), HEALTHY);

    apps.quit(first);
    assert_eq!(run.tests(&id), failed_by(Message::CustomizationFailureAppClosed));
    let second = apps.open(&bundle, "second", "0");
    assert_ne!(second.port, first.port);
    assert_eq!(connects(&mut run, second.port), "done", "nothing had to be started anew by the user");
    assert_eq!(run.tests(&id), HEALTHY);

    // Off, or with an engine that died, nothing of it is left that could go on in the application.
    let runs = |run: &mut Run<'_>| {
        let told = run.calls("drawing", "reach", &json!({ "writes": [], "read": "/etc/hosts", "port": second.port }));
        serde_json::from_str::<Value>(&told).unwrap()["pid"].as_u64().unwrap()
    };
    let is_gone = |run: &mut Run<'_>, process: u64| {
        let looks = || Command::new("/bin/ps").args(["-p", &process.to_string()]).output().unwrap().status;
        run.wait("its process is gone", |_| !looks().success());
    };
    let used = runs(&mut run);
    run.switches(&id);
    is_gone(&mut run, used);
    run.switches(&id);
    let used = runs(&mut run);
    run.kills_the_engine();
    is_gone(&mut run, used);
    assert_eq!(connects(&mut run, second.port), "done");
    run.quits();
}

// ── the services of the application ─────────────────────────────────────────────────────────

/// The connectors the application brings are offered with a folder, and none of them runs before it is used. The
/// engine starts four at a time, so a connector of the user would wait for them and miss the prompt at hand.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn the_connectors_of_the_application_run_once_they_are_used() {
    const NAMES: [&str; 6] = [
        "codepuppy-word",
        "codepuppy-excel",
        "codepuppy-powerpoint",
        "codepuppy-pdf",
        "codepuppy-video",
        "codepuppy-computer-use",
    ];
    let bench = Bench::new("first-use");
    let programs = bench.machine.install.entry.parent().unwrap().to_owned();
    let running = || {
        let is_one = |line: &str| {
            let of = |service: &str| line.contains(programs.join(service).to_str().unwrap());
            of("office-mcp/server.py") || of("video-mcp/server.js") || of("cua-mcp/server.js")
        };
        support::command_lines().into_iter().filter(|line| is_one(line)).collect::<Vec<_>>()
    };
    let mut run = Run::start(&bench.machine);
    run.sends("hi", "hello");
    for name in NAMES {
        run.knows_the_tools_of(name);
    }
    assert_eq!(running(), Vec::<String>::new(), "nobody used one");
    let book = bench.project().join("plan.xlsx");
    let told = run.calls("codepuppy-excel", "read_xlsx", &json!({ "path": book }));
    println!("excel: {told}");
    let started = running();
    assert!(started.len() == 1 && started[0].contains(" excel "), "{started:#?}");
    run.quits();
    assert_eq!(running(), Vec::<String>::new());
}

/// A document another program made is read, and a workbook is changed and read again.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn documents_are_read_and_changed_in_a_chat() {
    let bench = Bench::new("office");
    let project = bench.project();
    write(&project.join("contract.docx"), include_bytes!("../../crates/codepuppy-preview/samples/python-docx.docx"));
    let python = bench.machine.install.entry.with_file_name("office-runtime").join("bin/python3");
    let book = project.join("plan.xlsx");
    let make = "import sys, openpyxl\nb = openpyxl.Workbook()\nb.active['A1'] = 'friday'\nb.save(sys.argv[1])\n";
    done(Command::new(&python).args(["-I", "-c", make]).arg(&book));

    let mut run = Run::start(&bench.machine);
    run.sends("hi", "hello");
    for name in ["codepuppy-word", "codepuppy-excel"] {
        run.knows_the_tools_of(name);
    }
    let told = run.calls("codepuppy-word", "read_docx", &json!({ "path": project.join("contract.docx") }));
    println!("word: {told}");
    assert!(told.contains("First bold & plain text"), "{told}");
    let change = json!({ "path": book, "action": "replace", "query": "friday", "replacement": "monday" });
    let told = run.calls("codepuppy-excel", "excel_edit", &change);
    println!("excel: {told}");
    let told = run.calls("codepuppy-excel", "read_xlsx", &json!({ "path": book }));
    println!("excel: {told}");
    assert!(told.contains("monday") && !told.contains("friday"), "{told}");
    run.quits();
}

/// A model makes a document with the programs of the application. The one that draws its pages is fetched for that, so
/// the document is looked at later, in the same chat. A workbook is calculated by the same program.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn a_document_is_made_drawn_and_looked_at_in_a_chat() {
    let bench = Bench::new("document");
    let project = bench.project();
    let mut run = Run::start(&bench.machine);
    run.sends("hi", "hello");
    let said = |told: String| serde_json::from_str::<Value>(&told).unwrap_or_else(|_| panic!("{told}"));
    let brings = said(run.uses("codepuppy_document", &json!({ "action": "environment" })));
    println!("environment: {brings}");
    assert_eq!(brings["renderState"]["phase"], "preparing");
    let document = project.join("季度合同.docx");
    let make = "const { Document, Packer, Paragraph } = require('docx'); \
        const page = new Document({ sections: [{ children: [new Paragraph('季度合同 INVOICE 4711')] }] }); \
        Packer.toBuffer(page).then((bytes) => require('fs').writeFileSync(process.argv[1], bytes))";
    let [modules, node] = ["nodeModules", "node"].map(|name| brings[name].as_str().unwrap().to_owned());
    let command = format!("NODE_PATH='{modules}' '{node}' -e \"{make}\" '{}'", document.display());
    let told = run.uses("shell", &json!({ "command": command, "description": "make the document" }));
    assert!(document.is_file(), "{told}");

    let request = json!({ "kind": "docx", "path": document });
    let told = said(run.uses("codepuppy_document", &json!({ "action": "render", "request": request })));
    println!("render: {told}");
    assert_eq!(told["status"], "pending");
    let check = &told["checkId"];
    run.machine.gateway.says_next("looking at it now");
    run.wait("the check that waited", |rt| shows(rt, "looking at it now"));
    let told = run.machine.gateway.turns().last().unwrap().texts("user").pop().unwrap();
    assert!(told.contains("authorized document visual check") && told.contains(check.as_str().unwrap()), "{told}");
    let again = json!({ "action": "render", "request": request, "checkId": check, "revision": 0 });
    let told = said(run.uses("codepuppy_document", &again));
    println!("render: {told}");
    let receipt = &told["receipt"];
    assert_eq!((&told["status"], &receipt["renderer"]), (&json!("rendered"), &json!("libreoffice-pdfium")), "{told}");
    let picture = std::fs::read(receipt["pages"][0]["path"].as_str().unwrap()).unwrap();
    assert!(picture.starts_with(b"\x89PNG"));
    // This model reads no pictures.
    let report = json!({
        "checkId": check, "renderId": receipt["id"], "revision": 0, "final": true, "inspectedPages": [],
        "uninspected": [{ "page": 1, "reason": "no pictures" }], "observations": [], "fixes": [], "remaining": [],
    });
    let told = said(run.uses("codepuppy_document", &json!({ "action": "check", "report": report })));
    assert_eq!((&told["status"], &told["coverage"]), (&json!("recorded"), &json!("partial")), "{told}");

    let book = project.join("sum.xlsx");
    let make = "import sys, openpyxl\nb = openpyxl.Workbook()\nb.active['A1'] = '=40+2'\nb.save(sys.argv[1])\n";
    let python = brings["python"].as_str().unwrap();
    done(Command::new(python).args(["-I", "-c", make]).arg(&book));
    run.knows_the_tools_of("codepuppy-excel");
    let told = run.calls("codepuppy-excel", "excel_recalculate", &json!({ "path": book }));
    println!("excel: {told}");
    assert!(told.contains("recalculated"), "{told}");
    let read = "import sys, openpyxl\nprint(openpyxl.load_workbook(sys.argv[1], data_only=True).active['A1'].value)\n";
    let value = done(Command::new(python).args(["-I", "-c", read]).arg(&book));
    assert_eq!(String::from_utf8(value).unwrap().trim(), "42");
    // What the page 运行环境 says of the two large parts: both are there, and the program takes more than its archive.
    run.host.look_at_runtimes().unwrap();
    run.host.flush_background();
    let parts = run.host.runtimes();
    println!("the large parts: {parts:?}");
    assert!(parts.len() == 2 && parts.iter().all(|part| part.state == RuntimeState::Ready), "{parts:?}");
    assert!(parts[0].bytes > 2 * 299_927_705, "{parts:?}");
    run.quits();
    let programs = bench.machine.world.root.compose().layout.path(LayoutKey::Libreoffice).to_path_buf();
    let left: Vec<_> = std::fs::read_dir(programs).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, ["darwin-arm64"], "nothing of the unpacking stays");
}

/// What is said in a video and what stands in its picture, both read on this computer.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn a_video_is_understood_on_this_computer() {
    let bench = Bench::new("video");
    let (project, entry) = (bench.project(), &bench.machine.install.entry);
    let work = project.join("../made");
    std::fs::create_dir_all(&work).unwrap();
    let pinned = PathBuf::from(std::env::var_os(PINNED).unwrap()).join("ffmpeg/darwin-arm64");
    let archive = std::fs::read_dir(std::fs::read_dir(pinned).unwrap().next().unwrap().unwrap().path());
    let archive = archive.unwrap().next().unwrap().unwrap().path();
    done(Command::new("/usr/bin/tar").arg("-xzf").arg(archive).arg("-C").arg(&work));
    let draw = "import sys\nfrom PIL import Image, ImageDraw, ImageFont\n\
        page = Image.new('RGB', (640, 360), 'white')\n\
        ImageDraw.Draw(page).text((60, 130), 'INVOICE 4711', fill='black', font=ImageFont.load_default(72))\n\
        page.save(sys.argv[1])\n";
    let python = entry.with_file_name("office-runtime").join("bin/python3");
    done(Command::new(python).args(["-I", "-c", draw]).arg(work.join("page.bmp")));
    // Two people: "Did the release ship?" "Yes, it shipped this morning."
    write(&work.join("voice.mp3"), include_bytes!("../../../packages/ai/test/fixtures/audio/dialog.mp3"));
    let video = project.join("meeting.mp4");
    let mut ffmpeg = Command::new(work.join("ffmpeg/bin/ffmpeg"));
    ffmpeg.args(["-hide_banner", "-loglevel", "error", "-loop", "1", "-framerate", "5", "-i"]);
    ffmpeg.arg(work.join("page.bmp")).arg("-i").arg(work.join("voice.mp3"));
    ffmpeg.args(["-c:v", "libopenh264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]).arg(&video);
    done(&mut ffmpeg);

    let mut run = Run::start(&bench.machine);
    run.sends("hi", "hello");
    run.knows_the_tools_of("codepuppy-video");
    let source = json!({ "kind": "path", "path": video });
    let told = run.calls("codepuppy-video", "info", &json!({ "source": source }));
    println!("info: {told}");
    assert!(told.contains("video") && told.contains("audio"), "{told}");
    let told = run.calls("codepuppy-video", "transcript", &json!({ "source": source }));
    println!("transcript: {told}");
    assert!(told.contains("release ship") && told.contains("this morning"), "{told}");
    let when = json!({ "kind": "times", "timesMs": [1000] });
    let told = run.calls("codepuppy-video", "frames", &json!({ "source": source, "selection": when }));
    println!("frames: {}", told.chars().take(600).collect::<String>());
    assert!(told.contains("4711"), "{told}");
    run.quits();
}

/// The services of this computer that ask the user for an access or hand one out.
const ASKING: &str = r#"(version 1)(allow default)(deny mach-lookup (global-name-regex #"^com\.apple\.(tccd|universalaccessAuthWarn|replayd|screencapture|accessibility|securityd|SecurityServer)"))"#;
/// Looks up the services its command line names. Says of each whether it is there.
const LOOKS_UP: &str = "import ctypes, sys\n\
    system = ctypes.CDLL('/usr/lib/libSystem.B.dylib')\n\
    port = ctypes.c_uint32.in_dll(system, 'bootstrap_port')\n\
    for name in sys.argv[1:]:\n    \
        print(system.bootstrap_look_up(port, name.encode(), ctypes.byref(ctypes.c_uint32())))\n";

/// The driver of the application says what it lacks, and that is all it does here: a click is asked about as one of
/// the driver, for which the extension vouches, and nobody allows it. It runs where it cannot reach what asks the user,
/// which is shown before it is started: without that this ends.
#[test]
#[ignore = "needs a packaged application and the files it pins"]
fn the_computer_driver_says_what_it_lacks_and_asks_nobody() {
    let bench = Bench::new("driver");
    let engine = bench.machine.install.entry.parent().unwrap();
    let asks = ["com.apple.tccd", "com.apple.tccd.system", "com.apple.universalaccessAuthWarn", "com.apple.replayd"];
    let mut looks_up = Command::new("/usr/bin/sandbox-exec");
    looks_up.args(["-p", ASKING]).arg(engine.join("office-runtime/bin/python3")).args(["-I", "-c", LOOKS_UP]);
    let found = String::from_utf8(done(looks_up.args(asks))).unwrap();
    assert!(found.lines().count() == asks.len() && found.lines().all(|code| code != "0"), "no isolation: {found}");

    let driver = engine.join("cua-driver/cua-driver");
    let (wrapper, started) = (bench.project().join("../driver.sh"), bench.project().join("../driver-started"));
    let quoted = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {}\nCFFIXED_USER_HOME=\"$HOME\" exec /usr/bin/sandbox-exec -p {} {} \"$@\"\n",
        quoted(started.to_str().unwrap()),
        quoted(ASKING),
        quoted(driver.to_str().unwrap()),
    );
    write(&wrapper, script.as_bytes());
    done(Command::new("/bin/chmod").arg("+x").arg(&wrapper));
    let shown: Arc<Mutex<Vec<ScreenAccess>>> = Arc::default();
    let hears = Arc::clone(&shown);
    let shows = Arc::new(move |access| hears.lock().unwrap().push(access));
    assert!(bench.machine.driver.set((wrapper.canonicalize().unwrap(), shows)).is_ok());

    let mut run = Run::start(&bench.machine);
    run.sends("hi", "hello");
    run.knows_the_tools_of("codepuppy-computer-use");
    assert!(!started.exists(), "it does not run before somebody uses it");
    let told = run.calls("codepuppy-computer-use", "check_permissions", &json!({}));
    println!("driver: {told}\nshown: {:?}", shown.lock().unwrap());
    assert!(started.exists(), "{told}");
    assert!(told.contains("accessibility") && !told.contains("\"accessibility\":true"), "{told}");

    let uses = std::fs::read(&started).unwrap();
    choose_tier(&mut run.rt, PermissionTier::Ask);
    let click = "return await tools[\"codepuppy-computer-use\"].click({ pid: 1, x: 1, y: 1 })";
    run.machine.gateway.calls_next("call_click", "execute", &json!({ "code": click }));
    fill(&mut run.rt, COMPOSER, "click there");
    press_only(&mut run.rt, "conversation/send");
    run.wait("the card", |rt| element(rt, &card("deny")).is_some());
    let asked: Vec<_> = run.host.pending_approvals().into_iter().map(|asked| asked.facts.action).collect();
    assert_eq!(asked, [ApprovalAction::ComputerUse { class: ComputerUseClass::Act }]);
    press(&mut run.rt, &card("deny"));
    run.wait("the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    assert_eq!(std::fs::read(&started).unwrap(), uses, "it did not click");
    run.quits();
    let is_it = |line: &String| line.contains(driver.to_str().unwrap());
    assert!(!support::command_lines().iter().any(is_it), "the driver is left");
}
