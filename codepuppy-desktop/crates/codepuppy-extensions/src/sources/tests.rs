//! Sources as they are: the archives, lists and answers recorded in `packages/ext/test-fixtures/plugin-helper` (its
//! `provenance.json` says from where and when), handed out by a stand-in for the network.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use super::archive::unpack;
use super::market::Place;
use super::*;
use crate::encoding::encode_base64;

pub(super) const CLAUDE: &[u8] =
    include_bytes!("../../../../../packages/ext/test-fixtures/plugin-helper/claude-selection.tar.gz");
pub(super) const CODEX: &[u8] =
    include_bytes!("../../../../../packages/ext/test-fixtures/plugin-helper/codex/selection.tar.gz");
pub(super) const HUB: &[u8] =
    include_bytes!("../../../../../packages/ext/test-fixtures/plugin-helper/opencode/npm/package.tgz");
pub(super) const HUB_SAYS: &[u8] =
    include_bytes!("../../../../../packages/ext/test-fixtures/plugin-helper/opencode/npm/metadata.json");
const CLAUDE_COMMIT: &str = "b5b01ac4f889fec0c4c6bb89f27ca7c8574473f6";
pub(super) const CLAUDE_PAGE: &str = "https://github.com/anthropics/claude-plugins-official";
pub(super) const RELAY: &str = "https://relay.example.com";
/// The package of npm that was recorded, and the plugin of the marketplace that a command finds.
pub(crate) const HUB_ID: &str = "npm:opencode-skills-hub@0.0.5";
pub(crate) const XCODE_ID: &str = "marketplace:claude:anthropics/claude-plugins-official#xcode";
/// The plugin of [`Web::lists_week`].
pub(crate) const WEEK_ID: &str = "marketplace:claude:anthropics/claude-plugins-official#week";
/// A server of the registry that Docker runs, and where its image says what it holds.
pub(crate) const SPOTDB_ID: &str = "mcp-registry:ai.aliengiraffe/spotdb@0.1.0";
pub(crate) const SPOTDB_IMAGE: &str = "https://registry-1.docker.io/v2/aliengiraffe/spotdb/manifests/0.1.0";
const SPOTDB: &[u8] =
    include_bytes!("../../../../../packages/ext/test-fixtures/plugin-helper/registry/spotdb-registry-version.json");
/// One that is a program of this computer.
pub(crate) const FIGMA_ID: &str = "mcp-registry:io.github.GLips/Figma-Context-MCP@0.13.2";
const FIGMA: &[u8] = include_bytes!(
    "../../../../../packages/ext/test-fixtures/plugin-helper/registry/figma-context-registry-version.json"
);

/// The network and the disk as a test wants them. What nobody put there is not there.
pub(crate) struct Web {
    pub kept: Kept,
    answers: RefCell<BTreeMap<String, Result<Vec<u8>, FetchFault>>>,
    /// What a server says to whoever shows this pass.
    servers: RefCell<BTreeMap<(String, Option<String>), Answer>>,
    folders: RefCell<BTreeMap<String, Tree>>,
    /// What was asked, in its order, with the seconds that were given for it.
    pub asked: RefCell<Vec<(String, u64)>>,
    now: Cell<Duration>,
    /// How long an address takes that does not answer.
    pub wait: Cell<Duration>,
}

impl Default for Web {
    fn default() -> Self {
        Self {
            kept: Kept::default(),
            answers: RefCell::default(),
            servers: RefCell::default(),
            folders: RefCell::default(),
            asked: RefCell::default(),
            now: Cell::default(),
            wait: Cell::new(Duration::ZERO),
        }
    }
}

impl Web {
    /// Where our own host has `path`.
    pub fn here(path: &str) -> String {
        format!("{RELAY}/{path}")
    }

    /// The marketplace for Claude, a package of npm and two servers of the registry, as they answered.
    pub fn recorded() -> Self {
        let (web, list) = (Self::default(), ".claude-plugin/marketplace.json");
        let Unpacked { mut tree, .. } = unpack(CLAUDE, LARGEST_FOLDER).unwrap();
        let Some(Node::File { content, .. }) = tree.remove(list) else { panic!("no list") };
        let official = "anthropics/claude-plugins-official";
        web.put(&Self::here(&format!("raw/{official}/main/{list}")), &content);
        web.put(&Self::here(&format!("codeload/{official}/tar.gz/refs/heads/main")), CLAUDE);
        web.put(&Self::here("npmjs/opencode-skills-hub/0.0.5"), HUB_SAYS);
        web.put(&Self::here("npmjs/opencode-skills-hub/-/opencode-skills-hub-0.0.5.tgz"), HUB);
        let registry = |server: &str| Self::here(&format!("mcp-registry/v0.1/servers/{server}"));
        web.put(&registry("ai.aliengiraffe%2Fspotdb/versions/0.1.0"), SPOTDB);
        web.put(&registry("io.github.GLips%2FFigma-Context-MCP/versions/0.13.2"), FIGMA);
        web
    }

    /// The marketplace for Claude lists nothing but `week`, in `version`.
    pub fn lists_week(&self, version: &str) {
        self.put(
            &Self::here("raw/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json"),
            &week(version),
        );
    }

    /// Its repository lists the same, with `files` as the plugin.
    pub fn has_week(&self, version: &str, files: &[(&str, String)]) {
        let mut members = vec![pax(b'g', "comment", CLAUDE_COMMIT)];
        members.push(file("root/.claude-plugin/marketplace.json", &week(version)));
        members.extend(files.iter().map(|(path, says)| file(&format!("root/plugins/week/{path}"), says.as_bytes())));
        self.put(&Self::here("codeload/anthropics/claude-plugins-official/tar.gz/refs/heads/main"), &tar(&members));
    }

    pub fn put(&self, url: &str, content: &[u8]) {
        self.answers.borrow_mut().insert(url.to_owned(), Ok(content.to_vec()));
    }

    pub fn fail(&self, url: &str, fault: FetchFault) {
        self.answers.borrow_mut().insert(url.to_owned(), Err(fault));
    }

    pub fn answers(&self, url: &str, pass: Option<&str>, status: u16, headers: &[(&str, &str)], body: &[u8]) {
        let headers = headers.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        let answer = Answer { status, headers, body: body.to_vec() };
        self.servers.borrow_mut().insert((url.to_owned(), pass.map(str::to_owned)), answer);
    }

    pub fn folder(&self, path: &str, files: &[(&str, &str)]) {
        let file = |content: &str| Node::File { mode: 0o644, content: content.as_bytes().to_vec() };
        let tree = files.iter().map(|(path, content)| ((*path).to_owned(), file(content))).collect();
        self.folders.borrow_mut().insert(path.to_owned(), tree);
    }

    pub fn urls(&self) -> Vec<String> {
        self.asked.borrow_mut().drain(..).map(|(url, _)| url).collect()
    }

    /// How much time went by.
    pub fn went_by(&self) -> Duration {
        self.now.get()
    }
}

/// The list with only the plugin `week` in it. Its form is that of `security-guidance` in the recorded one.
fn week(version: &str) -> Vec<u8> {
    let entry = json!({ "name": "week", "description": "Notes", "version": version, "source": "./plugins/week" });
    json!({ "name": "claude-plugins-official", "plugins": [entry] }).to_string().into_bytes()
}

/// In place of a SHA-512, which nothing here works out: the one npm names of the recorded package, and of anything else
/// one that is another for another content.
fn digest(content: &[u8]) -> Vec<u8> {
    let said: Value = serde_json::from_slice(HUB_SAYS).unwrap();
    let said = said["dist"]["integrity"].as_str().unwrap().trim_start_matches("sha512-").to_owned();
    if content == HUB { decode_base64(&said).unwrap() } else { archive::checksum(content).to_le_bytes().repeat(16) }
}

impl SourcePorts for Web {
    fn fetch(&self, url: &str, time: Duration, waiter: &Waiter) -> Result<Vec<u8>, FetchFault> {
        assert!(!waiter.is_gone(), "nobody waits for {url}");
        self.asked.borrow_mut().push((url.to_owned(), time.as_secs()));
        let answer = self.answers.borrow().get(url).cloned().unwrap_or(Err(FetchFault::Network));
        if answer.is_err() {
            self.now.set(self.now.get() + self.wait.get().min(time));
        }
        answer
    }

    fn ask(&self, question: &Question<'_>) -> Result<Answer, FetchFault> {
        self.asked.borrow_mut().push((question.url.to_owned(), question.time.as_secs()));
        let pass = question.pass.map(|pass| pass.expose_secret().clone());
        self.servers.borrow().get(&(question.url.to_owned(), pass)).cloned().ok_or(FetchFault::Network)
    }

    fn pause(&self, time: Duration) {
        self.now.set(self.now.get() + time);
    }

    fn relay(&self) -> &str {
        RELAY.trim_start_matches("https://")
    }

    fn now(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(u64::try_from(self.now.get().as_nanos()).unwrap())
    }

    fn kept(&self) -> &Kept {
        &self.kept
    }

    fn clone_repository(&self, url: &str) -> Result<(Tree, String), String> {
        self.asked.borrow_mut().push((format!("git {url}"), 0));
        let tree = self.folders.borrow().get(url).cloned();
        tree.map(|tree| (tree, "c".repeat(40))).ok_or_else(|| String::from("fatal: repository not found"))
    }

    fn read_folder(&self, path: &str) -> Result<(String, Tree), String> {
        // One name of it leads to another, as `/tmp` does on a Mac.
        let path = path.strip_prefix("/link").map_or_else(|| path.to_owned(), |rest| format!("/me{rest}"));
        let tree = self.folders.borrow().get(&path).cloned();
        tree.map(|tree| (path, tree)).ok_or_else(|| String::from("No such file or directory"))
    }

    fn locate(&self, command: &str, time: Duration) -> Result<Vec<u8>, String> {
        self.asked.borrow_mut().push((format!("run {command}"), time.as_secs()));
        Ok(file("plugin/skills/one/SKILL.md", b"---\nname: one\n---\n"))
    }

    fn has_program(&self, name: &str) -> bool {
        name == "git"
    }

    fn sha512(&self, content: &[u8]) -> Vec<u8> {
        digest(content)
    }

    fn read_jsonc(&self, content: &[u8]) -> Option<Value> {
        serde_json::from_slice(content).ok()
    }
}

fn plugin(found: Found) -> ConvertedLocal {
    match found {
        Found::Plugin(plugin) => plugin.made,
        Found::Market(market) => panic!("a list: {:?}", market.offers()),
    }
}

fn market(found: Found) -> Market {
    match found {
        Found::Market(market) => *market,
        Found::Plugin(plugin) => panic!("one plugin: {}", plugin.made.plugin.definition["name"]),
    }
}

fn at(market: &Market, name: &str) -> usize {
    market.offers().iter().position(|offer| offer.name == name).unwrap()
}

fn kinds(made: &ConvertedLocal) -> Vec<&str> {
    made.plugin.definition["entries"].as_array().unwrap().iter().map(|entry| entry["kind"].as_str().unwrap()).collect()
}

/// It is one the ledger takes.
fn accepted(made: &ConvertedLocal) {
    made.plugin.clone().accept().unwrap();
}

// ── Archives ─────────────────────────────────────────────────────────────────────────────────

fn member(kind: u8, path: &str, mode: &str, link: &str, content: &[u8]) -> Vec<u8> {
    let mut header = vec![0_u8; 512];
    let mut write = |at: usize, text: &[u8]| header[at..at + text.len()].copy_from_slice(text);
    write(0, path.as_bytes());
    write(100, mode.as_bytes());
    write(124, format!("{:011o}", content.len()).as_bytes());
    write(148, b"        ");
    write(156, &[kind]);
    write(157, link.as_bytes());
    write(257, b"ustar\x0000");
    let sum: u64 = header.iter().map(|byte| u64::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header.extend(content);
    header.resize(header.len().div_ceil(512) * 512, 0);
    header
}

pub(super) fn file(path: &str, content: &[u8]) -> Vec<u8> {
    member(b'0', path, "0000644", "", content)
}

pub(super) fn pax(kind: u8, name: &str, value: &str) -> Vec<u8> {
    let rest = name.len() + value.len() + 3;
    let length = (1..).find(|digits| (rest + digits).to_string().len() == *digits).unwrap() + rest;
    member(kind, "pax_global_header", "0000666", "", format!("{length} {name}={value}\n").as_bytes())
}

fn gzip(content: &[u8]) -> Vec<u8> {
    let mut packed = vec![0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 3];
    packed.extend(b"name.tar\0");
    let parts: Vec<&[u8]> = content.chunks(60_000).collect();
    for (at, part) in parts.iter().enumerate() {
        packed.push(u8::from(at + 1 == parts.len()));
        let length = u16::try_from(part.len()).unwrap();
        packed.extend([length.to_le_bytes(), (!length).to_le_bytes()].concat());
        packed.extend(*part);
    }
    packed.extend(archive::checksum(content).to_le_bytes());
    packed.extend(u32::try_from(content.len()).unwrap().to_le_bytes());
    packed
}

pub(super) fn tar(members: &[Vec<u8>]) -> Vec<u8> {
    gzip(&[members.concat(), vec![0; 1024]].concat())
}

#[test]
fn an_archive_is_the_folder_it_was_made_of() {
    let long = format!("root/{}file.md", "folder/".repeat(20));
    let packed = tar(&[
        pax(b'g', "comment", CLAUDE_COMMIT),
        member(b'5', "root/", "0000755", "", b""),
        file("root/SKILL.md", b"---\nname: x\n---\n"),
        member(b'0', "root/run.sh", "0000755", "", b"#!/bin/sh\n"),
        member(b'2', "root/latest", "0000777", "run.sh", b""),
        member(b'5', "root/references", "0000755", "", b""),
        pax(b'x', "path", "root/references/说明.md"),
        file("root/references/short.md", b"long"),
        member(b'L', "././@LongLink", "0000644", "", format!("{long}\0").as_bytes()),
        file("root/cut", b"longer"),
    ]);
    let unpacked = unpack(&packed, 10_000_000).unwrap();
    assert_eq!(unpacked.commit.as_deref(), Some(CLAUDE_COMMIT));
    let file = |mode, content: &[u8]| Node::File { mode, content: content.to_vec() };
    let expected = [
        ("SKILL.md", file(0o644, b"---\nname: x\n---\n")),
        (long.strip_prefix("root/").unwrap(), file(0o644, b"longer")),
        ("latest", Node::Link { target: String::from("run.sh") }),
        ("references", Node::Folder { mode: 0o755 }),
        ("references/说明.md", file(0o644, b"long")),
        ("run.sh", file(0o755, b"#!/bin/sh\n")),
    ];
    assert_eq!(unpacked.tree, expected.map(|(path, node)| (path.to_owned(), node)).into());
}

#[test]
fn an_archive_that_is_broken_or_leads_out_of_its_folder_is_refused_whole() {
    let good = file("root/a.md", b"a");
    let mut checksum = good.clone();
    checksum[0] = b'x';
    let mut cut = tar(std::slice::from_ref(&good));
    cut.truncate(cut.len() - 20);
    let mut other = tar(std::slice::from_ref(&good));
    let length = other.len();
    other[length - 6] ^= 1;
    let mut half = file("root/a.md", &[b'a'; 2000]);
    half.truncate(1024);
    for (why, packed) in [
        ("no gzip", b"not an archive".to_vec()),
        ("cut off", cut),
        ("another content", other),
        ("a header that was changed", tar(&[checksum])),
        ("a file that is cut off", gzip(&half)),
        ("two folders", tar(&[good.clone(), file("other/b.md", b"b")])),
        ("out of it", tar(&[file("root/../../b.md", b"b")])),
        ("from the root of the disk", tar(&[file("/root/b.md", b"b")])),
        ("two things at one place", tar(&[good.clone(), good.clone()])),
        ("a device", tar(&[member(b'3', "root/tty", "0000644", "", b"")])),
        ("a second name of a file", tar(&[good.clone(), member(b'1', "root/b.md", "0000644", "root/a.md", b"")])),
        ("a mode that is none", tar(&[member(b'0', "root/a.md", "0100644", "", b"a")])),
    ] {
        assert_eq!(unpack(&packed, 10_000_000), Err(ArchiveFault::Unreadable), "{why}");
    }
    assert_eq!(unpack(&tar(&[file("root/a.md", &[0; 5000])]), 5000), Err(ArchiveFault::TooLarge));
    // One that says it is small and is not.
    let mut liar = tar(&[file("root/a.md", &[0; 5000])]);
    let length = liar.len();
    liar[length - 4..].copy_from_slice(&100_u32.to_le_bytes());
    assert_eq!(unpack(&liar, 5000), Err(ArchiveFault::Unreadable));
}

// ── Marketplaces ─────────────────────────────────────────────────────────────────────────────

/// What the kernel read of one entry (`testdata/generate-plugins.ts`), as this has it.
fn place_of(read: &Value) -> Option<Place> {
    let text = |field: &str| read[field].as_str().map(str::to_owned);
    match read["kind"].as_str().unwrap() {
        "path" => Some(Place::Folder(text("path").filter(|path| path != ".").unwrap_or_default())),
        "command" => Some(Place::Command {
            command: text("command").unwrap(),
            seconds: read["timeoutSeconds"].as_u64().unwrap(),
        }),
        "npm" => {
            let named = text("package").unwrap();
            let (package, version) = match named.rsplit_once('@').filter(|(package, _)| !package.is_empty()) {
                Some((package, version)) => (package.to_owned(), Some(version.to_owned())),
                None => (named, text("version")),
            };
            Some(Place::Npm { package, version })
        }
        "git" => {
            let place = GitHubPlace::read(read["url"].as_str().unwrap())?;
            let reference = text("commit").or(text("ref")).unwrap_or(place.reference);
            Some(Place::Git(GitHubPlace { reference, folder: text("path").unwrap_or_default(), ..place }))
        }
        _ => None,
    }
}

#[test]
fn the_lists_of_the_official_marketplaces_are_read_as_the_kernel_reads_them() {
    let golden: Value = serde_json::from_str(include_str!("../../testdata/plugins.json")).unwrap();
    let assert_read = |line: &Value, entry: &Entry| {
        let line: Value = serde_json::from_str(line.as_str().unwrap()).unwrap();
        assert_eq!(line[0], entry.name);
        assert_eq!(place_of(&line[2]), entry.place, "{}", entry.name);
        let fields =
            entry.fields.as_ref().map(|fields| json!([fields.is_strict, fields.fields.keys().collect::<Vec<_>>()]));
        assert_eq!(line[1], fields.unwrap_or_default(), "{}", entry.name);
    };
    for ((ecosystem, list), (word, packed)) in LISTS.into_iter().zip([("claude", CLAUDE), ("codex", CODEX)]) {
        let Unpacked { tree, .. } = unpack(packed, LARGEST_FOLDER).unwrap();
        let Some(Node::File { content, .. }) = tree.get(list) else { panic!("no list") };
        let entries = market::read(content, ecosystem).unwrap();
        let lines = golden["markets"][word].as_array().unwrap();
        assert_eq!(lines.len(), entries.len());
        lines.iter().zip(&entries).for_each(|(line, entry)| assert_read(line, entry));
        // Everything the official lists have can be had.
        assert!(entries.iter().all(|entry| entry.place.is_some()));
    }
    let forms = golden["markets"]["forms"].as_array().unwrap();
    for form in forms {
        let ecosystem = if form["ecosystem"] == "codex" { Ecosystem::Codex } else { Ecosystem::Claude };
        let content = json!({ "plugins": [{ "name": "one", "source": form["source"] }] }).to_string();
        let entries = market::read(content.as_bytes(), ecosystem).unwrap();
        assert_read(&form["read"], &entries[0]);
    }
    assert_eq!(forms.len(), 78);
    for content in ["", "[]", "{}", r#"{"plugins":{}}"#] {
        assert_eq!(market::read(content.as_bytes(), Ecosystem::Claude), None, "{content}");
    }
    let nameless = br#"{"plugins":[{"source":"./a"},{"name":"","source":"./a"},{"name":"b","source":"./b"}]}"#;
    assert_eq!(market::read(nameless, Ecosystem::Claude).unwrap().len(), 1);
    let option = br#"{"plugins":[{"name":"b","source":{"source":"url","url":"https://github.com/a/b","ref":"--upload-pack=x"}}]}"#;
    assert_eq!(market::read(option, Ecosystem::Claude).unwrap()[0].place, None);
}

const OFFICIAL: &str = "anthropics/claude-plugins-official/tar.gz/HEAD";

fn official(web: &Web) -> Market {
    web.put(&format!("{RELAY}/codeload/{OFFICIAL}"), CLAUDE);
    market(Found::at_address("anthropics/claude-plugins-official", web).unwrap())
}

#[test]
fn a_repository_with_a_list_shows_it_and_a_plugin_of_it_comes_from_what_was_shown() {
    let web = Web::default();
    let market = official(&web);
    assert_eq!(web.urls(), [format!("{RELAY}/codeload/{OFFICIAL}")]);
    let offers = market.offers();
    assert_eq!(offers.len(), 317);
    let shown = &offers[at(&market, "context7")];
    assert!(shown.description.starts_with("Upstash Context7 MCP server"), "{}", shown.description);
    // One in the same repository is there already: nothing more is asked of the network.
    let made = plugin(market.take(at(&market, "context7"), &web).unwrap());
    assert_eq!(web.urls(), Vec::<String>::new());
    accepted(&made);
    let definition = &made.plugin.definition;
    assert_eq!(kinds(&made), ["mcp"]);
    assert_eq!((&definition["name"], &definition["id"]), (&"context7".into(), &shown.id.as_str().into()));
    assert_eq!(definition["provider"], "claude-code");
    assert_eq!(definition["ownership"]["authored"], CLAUDE_PAGE);
    assert_eq!(
        definition["source"],
        json!({
            "kind": "marketplace", "locator": CLAUDE_PAGE, "repository": CLAUDE_PAGE, "commit": CLAUDE_COMMIT,
            "pluginPath": "external_plugins/context7", "ecosystem": "claude", "entryName": "context7",
        })
    );
    // Hooks and what they run come along, and the mode a script has.
    let made = plugin(market.take(at(&market, "explanatory-output-style"), &web).unwrap());
    accepted(&made);
    assert_eq!(kinds(&made), ["hook"]);
    let script = made.plugin.definition["tree"].as_array().unwrap().iter();
    let script = script.into_iter().find(|node| node["path"] == "hooks-handlers/session-start.sh").unwrap();
    assert_eq!(script["mode"], 0o775);
    // One whose folder is not in the repository any more.
    assert_eq!(market.take(at(&market, "asana"), &web).unwrap_err(), SourceRefusal::Changed);
    assert_eq!(market.take(1000, &web).unwrap_err(), SourceRefusal::Changed);
}

/// 0.3.10 refused these, which the official list has fourteen of: their definition names a file that is only there.
#[test]
fn a_plugin_that_only_its_list_describes_brings_that_along() {
    let web = Web::default();
    let list = json!({ "plugins": [{
        "name": "typescript-lsp", "source": "./plugins/typescript-lsp", "strict": false, "version": "1.0.0",
        "lspServers": { "typescript": {
            "command": "typescript-language-server", "args": ["--stdio"], "extensionToLanguage": { ".ts": "typescript" },
        } },
    }] });
    web.folder(
        "/me",
        &[(".claude-plugin/marketplace.json", &list.to_string()), ("plugins/typescript-lsp/README.md", "x")],
    );
    let made = plugin(market(Found::in_folder("/me", &web).unwrap()).take(0, &web).unwrap());
    accepted(&made);
    assert_eq!(kinds(&made), ["lsp"]);
    assert_eq!(made.plugin.definition["version"], "1.0.0");
    let said: Value = serde_json::from_slice(&made.plugin.files[".claude-plugin/marketplace.json"]).unwrap();
    assert_eq!(said["lspServers"], list["plugins"][0]["lspServers"]);
    // The entry of the official list is of that form.
    let official = official(&web);
    let (entry, _) = &official.entries[at(&official, "typescript-lsp")];
    assert!(!entry.fields.as_ref().unwrap().is_strict);
    assert_eq!(entry.fields.as_ref().unwrap().fields.keys().collect::<Vec<_>>(), ["lspServers", "version"]);
}

#[test]
fn an_entry_that_is_elsewhere_is_fetched_from_there_in_the_state_the_list_names() {
    let web = Web::default();
    let sha = "0a".repeat(20);
    let list = json!({ "plugins": [
        { "name": "far", "source": { "source": "git-subdir", "url": "me/kit", "path": "plugins/far", "sha": sha } },
        { "name": "hub", "source": { "source": "npm", "package": "kit" } },
        { "name": "here", "source": { "source": "command", "command": "xcrun where", "timeout": 5, "mode": "link" } },
        { "name": "there", "source": { "source": "command", "command": "xcrun elsewhere" } },
        { "name": "no", "source": { "source": "url", "url": "https://git.example.com/a/b" } },
    ] });
    web.folder("/me", &[(".claude-plugin/marketplace.json", &list.to_string())]);
    let market = market(Found::in_folder("/me", &web).unwrap());
    let offers = market.offers();
    assert_eq!(offers.iter().map(|offer| offer.name.as_str()).collect::<Vec<_>>(), ["far", "hub", "here", "there"]);
    // Which package each becomes is known before anything is fetched, so that the list can say what is there already.
    assert_eq!(offers.iter().map(|offer| &offer.id).collect::<std::collections::BTreeSet<_>>().len(), 4);
    let is_offered = |made: &ConvertedLocal, at: usize| made.plugin.definition["id"] == offers[at].id.as_str();
    // In a repository.
    let packed = |commit: &str| {
        tar(&[
            pax(b'g', "comment", commit),
            file("kit-0a/plugins/far/SKILL.md", b"---\nname: far\n---\n"),
            file("kit-0a/b", b""),
        ])
    };
    let archive = format!("https://codeload.github.com/me/kit/tar.gz/{sha}");
    web.put(&archive, &packed(&sha));
    let made = plugin(market.take(0, &web).unwrap());
    accepted(&made);
    assert!(is_offered(&made, 0));
    assert_eq!(web.urls(), [archive.as_str()], "only the official ones are on our own host");
    assert_eq!(made.plugin.files.keys().collect::<Vec<_>>(), ["SKILL.md"]);
    let source = &made.plugin.definition["source"];
    assert_eq!((&source["kind"], &source["commit"]), (&"marketplace".into(), &sha.as_str().into()));
    assert_eq!((&source["pluginPath"], &source["entryName"]), (&"plugins/far".into(), &"far".into()));
    // Where it is listed, and what it is of.
    assert_eq!((&source["locator"], &source["repository"]), (&"/me".into(), &"https://github.com/me/kit".into()));
    // Another commit than the list names is not what was shown.
    web.put(&archive, &packed(&"0b".repeat(20)));
    assert_eq!(market.take(0, &web).unwrap_err(), SourceRefusal::Changed);
    web.fail(&archive, FetchFault::Http(404));
    assert_eq!(market.take(0, &web).unwrap_err().detail().unwrap(), "HTTP 404");
    web.urls();
    // On npm, whose word for what it hands out is held.
    let kit = tar(&[file("package/skills/one/SKILL.md", b"---\nname: one\n---\n")]);
    let home = "https://registry.npmjs.org/kit/-/kit-1.2.3.tgz";
    let integrity = format!("sha1-AAAA sha512-{}", encode_base64(&digest(&kit)));
    let says = json!({ "name": "kit", "version": "1.2.3", "dist": { "tarball": home, "integrity": integrity } });
    let (asks, package) = (format!("{RELAY}/npmjs/kit/latest"), format!("{RELAY}/npmjs/kit/-/kit-1.2.3.tgz"));
    web.put(&asks, says.to_string().as_bytes());
    web.put(&package, b"something else");
    web.put(home, &kit);
    let made = plugin(market.take(1, &web).unwrap());
    accepted(&made);
    assert!(is_offered(&made, 1));
    assert_eq!(web.urls(), [asks.as_str(), package.as_str(), home]);
    assert_eq!(made.plugin.definition["version"], "1.2.3");
    let page = "https://registry.npmjs.org/kit";
    assert_eq!(
        made.plugin.definition["source"],
        json!({
            "kind": "marketplace", "locator": "/me", "repository": page, "commit": "1.2.3", "version": "1.2.3",
            "integrity": integrity, "ecosystem": "claude", "entryName": "hub",
        })
    );
    web.put(home, b"something else");
    assert_eq!(market.take(1, &web).unwrap_err(), SourceRefusal::Unreadable);
    // Another package than was asked for, and one that is handed out elsewhere.
    for (field, value) in [("/name", "kid"), ("/dist/tarball", "https://example.com/kit-1.2.3.tgz")] {
        let mut other = says.clone();
        *other.pointer_mut(field).unwrap() = value.into();
        web.put(&asks, other.to_string().as_bytes());
        assert!(market.take(1, &web).is_err(), "{field}");
    }
    web.urls();
    // On this computer, where a command says.
    let made = plugin(market.take(2, &web).unwrap());
    accepted(&made);
    assert!(is_offered(&made, 2));
    assert_eq!(*web.asked.borrow(), [(String::from("run xcrun where"), 5)]);
    assert_eq!(made.plugin.definition["source"]["locator"], "/me");
}

// ── Addresses and folders ────────────────────────────────────────────────────────────────────

#[test]
fn our_own_host_is_asked_first_and_the_source_itself_once_when_that_has_nothing() {
    let web = Web::default();
    let (here, there) = (format!("{RELAY}/codeload/{OFFICIAL}"), format!("https://codeload.github.com/{OFFICIAL}"));
    let open = || Found::at_address(CLAUDE_PAGE, &web);
    web.put(&there, CLAUDE);
    for fault in [FetchFault::Network, FetchFault::Http(503), FetchFault::TooLarge] {
        web.fail(&here, fault);
        assert_eq!(market(open().unwrap()).offers().len(), 317);
        assert_eq!(web.urls(), [here.as_str(), there.as_str()]);
    }
    // Ours gets ten seconds of the ten minutes, and what it took is gone.
    web.wait.set(Duration::from_secs(60));
    open().unwrap();
    assert_eq!(*web.asked.borrow(), [(here.clone(), 10), (there.clone(), 590)]);
    web.urls();
    // What the source says of it is what counts then.
    web.fail(&there, FetchFault::Http(404));
    assert_eq!(open().unwrap_err(), SourceRefusal::Fetch(FetchFault::Http(404)));
    web.put(&there, b"<html>");
    assert_eq!(open().unwrap_err(), SourceRefusal::Unreadable);
}

#[test]
fn a_folder_of_a_repository_is_a_plugin_and_known_by_its_place_whatever_its_state() {
    let web = Web::default();
    let packed = |commit: &str| {
        let manifest = br#"{"name":"far","version":"2.0.0"}"#;
        tar(&[
            pax(b'g', "comment", commit),
            file("kit-main/plugins/far/.claude-plugin/plugin.json", manifest),
            file("kit-main/plugins/far/commands/go.md", b"Go\n"),
            file("kit-main/README.md", b"x"),
        ])
    };
    let (first, second) = ("0a".repeat(20), "0b".repeat(20));
    web.put("https://codeload.github.com/Me/Kit/tar.gz/main", &packed(&first));
    let page = "https://github.com/Me/Kit";
    let made = plugin(Found::at_address(&format!("{page}/tree/main/plugins/far"), &web).unwrap());
    accepted(&made);
    assert_eq!(kinds(&made), ["command"]);
    assert_eq!(
        made.plugin.definition["source"],
        json!({
            "kind": "git", "locator": format!("{page}#main"), "repository": page, "commit": first, "pluginPath": "plugins/far",
        })
    );
    // The next state of it, a tag of it, and the same place written otherwise are the same extension.
    web.put("https://codeload.github.com/me/kit/tar.gz/v2", &packed(&second));
    let later = plugin(Found::at_address("https://github.com/me/kit.git/tree/v2/plugins/far/", &web).unwrap());
    assert_eq!(made.plugin.definition["id"], later.plugin.definition["id"]);
    assert_ne!(made.plugin.definition["source"], later.plugin.definition["source"]);
    // A folder that has nothing, one that is not there, and an address that is none.
    let open = |typed: &str| Found::at_address(typed, &web).unwrap_err();
    assert_eq!(open(&format!("{page}/tree/main/plugins/none")), SourceRefusal::Nothing);
    assert_eq!(open("https://example.com/me/kit"), SourceRefusal::Address);
    assert_eq!(open("me/none"), SourceRefusal::Fetch(FetchFault::Network));
    // An archive that does not say which commit it is of cannot be told from another.
    web.put("https://codeload.github.com/me/kit/tar.gz/HEAD", &tar(&[file("kit/SKILL.md", b"---\nname: x\n---\n")]));
    assert_eq!(open("me/kit"), SourceRefusal::Unreadable);
}

#[test]
fn a_repository_of_another_service_is_cloned() {
    let web = Web::default();
    let url = "https://gitlab.com/me/kit.git";
    assert_eq!(Found::at_address(url, &web).unwrap_err().detail().unwrap(), "fatal: repository not found");
    web.folder(url, &[("skills/one/SKILL.md", "---\nname: one\n---\n")]);
    let made = plugin(Found::at_address(url, &web).unwrap());
    accepted(&made);
    assert_eq!(
        made.plugin.definition["source"],
        json!({ "kind": "git", "locator": url, "repository": url, "commit": "c".repeat(40), "pluginPath": "" })
    );
}

#[test]
fn a_folder_is_the_plugin_or_the_list_it_holds() {
    let web = Web::default();
    web.folder("/me/one", &[("SKILL.md", "---\nname: one\n---\n"), ("list.txt", "a")]);
    let made = plugin(Found::in_folder("/me/one", &web).unwrap());
    accepted(&made);
    assert_eq!(made.plugin.definition["name"], "one");
    assert_eq!(made.plugin.definition["source"], json!({ "kind": "folder", "locator": "/me/one" }));
    // By whichever name of the folder it was chosen.
    let same = plugin(Found::in_folder("/link/one", &web).unwrap());
    assert_eq!(same.plugin.definition, made.plugin.definition);
    // The same name elsewhere is another one.
    web.folder("/you/one", &[("SKILL.md", "---\nname: one\n---\n")]);
    let other = plugin(Found::in_folder("/you/one", &web).unwrap());
    assert_ne!(made.plugin.definition["id"], other.plugin.definition["id"]);
    for (path, files) in [("/empty", [].as_slice()), ("/me/notes", &[("notes.txt", "a")])] {
        web.folder(path, files);
        assert_eq!(Found::in_folder(path, &web).unwrap_err(), SourceRefusal::Nothing);
    }
    assert_eq!(Found::in_folder("/none", &web).unwrap_err().detail().unwrap(), "No such file or directory");
    // A plugin that lists others and not itself is one of them (`plugin-sources.test.ts`, "a mixed marketplace").
    let list = |source: &str| json!({ "plugins": [{ "name": "inner", "source": source }] }).to_string();
    let manifest = r#"{"name":"outer"}"#;
    let skill = "---\nname: x\n---\n";
    for (source, names) in [("./inner", ["inner", "outer"].as_slice()), ("./", &["inner"])] {
        web.folder(
            "/both",
            &[
                (".claude-plugin/marketplace.json", &list(source)),
                (".claude-plugin/plugin.json", manifest),
                ("skills/x/SKILL.md", skill),
                ("inner/skills/y/SKILL.md", skill),
            ],
        );
        let market = market(Found::in_folder("/both", &web).unwrap());
        assert_eq!(market.offers().iter().map(|offer| offer.name.as_str()).collect::<Vec<_>>(), names, "{source}");
        for at in 0..names.len() {
            accepted(&plugin(market.take(at, &web).unwrap()));
        }
    }
    web.folder("/list", &[(".agents/plugins/marketplace.json", r#"{"plugins":[]}"#)]);
    assert_eq!(Found::in_folder("/list", &web).unwrap_err(), SourceRefusal::Nothing);
    web.folder("/broken", &[(".agents/plugins/marketplace.json", "{")]);
    assert_eq!(Found::in_folder("/broken", &web).unwrap_err(), SourceRefusal::Unreadable);
}

#[test]
fn what_a_source_says_of_its_failure_names_nobodys_key() {
    let said = "fatal: unable to access\n 'https://me:s3cret@gitlab.com/a/b/': Could not resolve host";
    let detail = SourceRefusal::Said(said.to_owned()).detail().unwrap();
    assert_eq!(detail, "fatal: unable to access 'https://gitlab.com/a/b/': Could not resolve host");
    assert_eq!(SourceRefusal::Said("x".repeat(500)).detail().unwrap().len(), 200);
    assert_eq!(SourceRefusal::Fetch(FetchFault::Network).detail(), None, "it has words of its own");
}

#[test]
fn a_plugin_says_which_of_its_programs_this_computer_does_not_have() {
    let web = Web::default();
    let servers = json!({ "mcpServers": {
        "here": { "command": "git" },
        "away": { "command": "notes-server" },
        "ours": { "command": "npx", "args": ["-y", "kit"] },
    } });
    web.folder("/me/kit", &[(".mcp.json", &servers.to_string())]);
    let Found::Plugin(found) = Found::in_folder("/me/kit", &web).unwrap() else { panic!("it is one plugin") };
    accepted(&found.made);
    assert_eq!(found.missing, ["notes-server"]);
}
