//! Skills and installed plugins of a made-up home and project. The shapes of `installed_plugins.json` (version 2) and of
//! `config.toml` with `[plugins."<name>@<marketplace>"]`, and the cache of Codex, are those of
//! `packages/ui-mac/src/main/ecosystem-import.test.ts`.

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope};
use codepuppy_contracts::ports::MonotonicInstant;

use super::*;
use crate::assistant::RunsItself;
use crate::conversion::plugin::{Node, Tree};
use crate::foreign_import::{
    CommittedForeignPackage, ForeignBatchItem, ForeignFailure, ForeignImportSession, ForeignRowState,
    project_existing_entries, scan_places,
};
use crate::governance::RemovalTracker;
use crate::key::PackageKey;
use crate::secrets::PackageSecrets;
use crate::sources::Kept;
use crate::sources::desk::Wanted;
use crate::sources::{Answer, FetchFault, Question, Waiter};

/// The files of this computer by their paths, links from one folder to another, and when folders were written.
#[derive(Clone, Default)]
struct Disk {
    files: BTreeMap<String, String>,
    links: BTreeMap<String, String>,
    written: BTreeMap<String, u64>,
    kept: Kept,
}

impl Disk {
    fn put(&mut self, path: &str, text: &str) {
        self.files.insert(path.to_owned(), text.to_owned());
    }

    fn skill(&mut self, folder: &str, name: &str) {
        self.put(&format!("{folder}/SKILL.md"), &format!("---\nname: {name}\ndescription: d\n---\nIn {folder}.\n"));
    }

    fn real(&self, path: &str) -> String {
        let link = self.links.iter().find_map(|(from, to)| {
            let rest = path.strip_prefix(from.as_str())?;
            (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
        });
        link.unwrap_or_else(|| path.to_owned())
    }

    fn below(&self, folder: &Path) -> Vec<(String, String)> {
        let folder = format!("{}/", self.real(folder.to_str().unwrap()));
        let below = self.files.iter().filter_map(|(path, text)| Some((path.strip_prefix(&folder)?, text)));
        below.map(|(path, text)| (path.to_owned(), text.clone())).collect()
    }

    fn scan(&self, project: bool, existing: Vec<ExistingEntry>) -> ScanReport {
        self.places(project, existing).report
    }

    fn places(&self, project: bool, existing: Vec<ExistingEntry>) -> crate::foreign_import::ScannedPlaces {
        let project = project.then(|| Path::new("/work"));
        scan_places(self, self, Some(Path::new("/me")), project, None, existing)
    }
}

impl ForeignScanSource for Disk {
    fn read_file(&self, path: &Path, _: usize) -> Option<(PathBuf, FileContent)> {
        let real = self.real(path.to_str().unwrap());
        let text = self.files.get(&real)?;
        Some((real.into(), FileContent::Bytes(text.clone().into_bytes())))
    }

    fn read_dir(&self, dir: &Path, extension: &str, _: usize, _: usize) -> Vec<(PathBuf, String, FileContent)> {
        let folder = dir.to_str().unwrap();
        let linked = self.links.keys().filter_map(|from| Some(from.strip_prefix(folder)?.trim_start_matches('/')));
        let own = self.below(dir).into_iter().map(|(path, _)| path);
        let all = own.chain(linked.map(str::to_owned)).filter(|path| path.ends_with(&format!(".{extension}")));
        all.filter_map(|path| self.read_file(&dir.join(&path), 0).map(|(real, content)| (real, path, content)))
            .collect()
    }

    fn folders(&self, dir: &Path) -> Result<Vec<InnerFolder>, Unread> {
        let own = self.below(dir).into_iter().filter_map(|(path, _)| Some(path.split_once('/')?.0.to_owned()));
        let folder = format!("{}/", dir.to_str().unwrap());
        let linked = self.links.keys().filter_map(|from| from.strip_prefix(&folder).map(str::to_owned));
        let names: BTreeSet<String> = own.chain(linked.filter(|name| !name.contains('/'))).collect();
        let inner = names.into_iter().map(|name| {
            let path = format!("{folder}{name}");
            let written = Duration::from_secs(self.written.get(&path).copied().unwrap_or_default());
            InnerFolder { is_link: self.links.contains_key(&path), real: self.real(&path).into(), written, name }
        });
        Ok(inner.collect())
    }

    fn real_folder(&self, path: &Path) -> Option<PathBuf> {
        (!self.below(path).is_empty()).then(|| self.real(path.to_str().unwrap()).into())
    }

    fn read_skill(&self, folder: &Path) -> Result<LocalFile, UnimportableReason> {
        let files = self.below(folder).into_iter().map(|(path, text)| (path, text.into_bytes())).collect();
        Ok(LocalFile::Skill { files, programs: BTreeSet::new() })
    }

    fn has_var(&self, _: &str) -> bool {
        false
    }
}

impl SourcePorts for Disk {
    fn read_folder(&self, path: &str) -> Result<(String, Tree), String> {
        let files = self.below(Path::new(path));
        let node = |text: String| Node::File { mode: 0o644, content: text.into_bytes() };
        Ok((self.real(path), files.into_iter().map(|(path, text)| (path, node(text))).collect()))
    }

    fn has_program(&self, _: &str) -> bool {
        true
    }

    fn read_jsonc(&self, content: &[u8]) -> Option<Value> {
        serde_json::from_slice(content).ok()
    }

    fn kept(&self) -> &Kept {
        &self.kept
    }

    fn fetch(&self, url: &str, _: Duration, _: &Waiter) -> Result<Vec<u8>, FetchFault> {
        panic!("{url} is asked for")
    }

    fn ask(&self, question: &Question<'_>) -> Result<Answer, FetchFault> {
        panic!("{question:?}")
    }

    fn pause(&self, _: Duration) {}

    fn relay(&self) -> &str {
        ""
    }

    fn now(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(0)
    }

    fn clone_repository(&self, url: &str) -> Result<(Tree, String), String> {
        panic!("{url} is cloned")
    }

    fn locate(&self, command: &str, _: Duration) -> Result<(String, Vec<u8>), String> {
        panic!("{command} is run")
    }

    fn sha512(&self, _: &[u8]) -> Vec<u8> {
        Vec::new()
    }
}

/// Each with its name and where it lies, or why it cannot be brought over.
fn listed(report: &ScanReport, kind: ForeignKind) -> Vec<(ForeignTool, &str, Result<&str, &UnimportableReason>)> {
    let entries = report.entries.iter().filter(|entry| entry.kind == kind);
    let entries = entries.map(|entry| {
        let outcome = match &entry.outcome {
            EntryOutcome::Importable(_) => Ok(entry.source_file.as_str()),
            EntryOutcome::Unimportable(why) => Err(why),
        };
        (entry.tool, entry.name.as_str(), outcome)
    });
    entries.collect()
}

#[test]
fn skills_are_found_in_every_place_and_that_of_the_project_counts() {
    use ForeignTool::{ClaudeCode as Claude, Codex};
    let mut disk = Disk::default();
    for folder in [
        "/me/.claude/skills/graphify",
        "/me/.agents/skills/lint",
        "/me/.codex/skills/lint",
        "/me/.codex/skills/review",
        "/work/.claude/skills/graphify",
        "/work/.claude/skills/notes",
        "/work/.agents/skills/proj-lint",
        "/elsewhere/shared",
    ] {
        disk.skill(folder, folder.rsplit('/').next().unwrap());
    }
    disk.put("/me/.claude/skills/drafts/readme.txt", "no skill");
    disk.put("/me/.claude/skills/broken/SKILL.md", "---\nname: [\n---\n");
    // One folder that both tools are linked to.
    for from in ["/me/.claude/skills/shared", "/me/.agents/skills/shared"] {
        disk.links.insert(from.to_owned(), String::from("/elsewhere/shared"));
    }

    let broken = (Claude, "broken", Err(&UnimportableReason::InvalidFrontmatter));
    let of_user = [
        (Claude, "shared", Ok("/me/.claude/skills/shared")),
        (Codex, "lint", Ok("/me/.agents/skills/lint")),
        (Codex, "review", Ok("/me/.codex/skills/review")),
    ];
    let alone = disk.scan(false, Vec::new());
    let graphify = (Claude, "graphify", Ok("/me/.claude/skills/graphify"));
    assert_eq!(listed(&alone, ForeignKind::Skill), [&[broken, graphify][..], &of_user].concat());

    let both = disk.scan(true, Vec::new());
    let of_project = [
        (Claude, "graphify", Ok("/work/.claude/skills/graphify")),
        (Claude, "notes", Ok("/work/.claude/skills/notes")),
    ];
    let of_codex = (Codex, "proj-lint", Ok("/work/.agents/skills/proj-lint"));
    let expected = [&of_project[..], &[broken, of_user[0], of_codex], &of_user[1..]].concat();
    assert_eq!(listed(&both, ForeignKind::Skill), expected);
    let scopes = both.entries.iter().filter(|entry| entry.source_file.starts_with("/work/"));
    assert!(scopes.clone().count() == 3 && scopes.into_iter().all(|entry| entry.scope == ForeignScope::Project));
}

/// `installed_plugins.json` with `installs` of `feature-dev`.
fn claude_with(disk: &mut Disk, installs: Value) {
    let list = json!({ "version": 2, "plugins": { "feature-dev@claude-plugins-official": installs } });
    disk.put("/me/.claude/plugins/installed_plugins.json", &list.to_string());
}

const FEATURE_DEV: &str = "/me/.claude/plugins/cache/claude-plugins-official/feature-dev/1.0.0";

/// The plugin `name` in `folder`, with a command and a skill.
fn plugin_in(disk: &mut Disk, folder: &str, name: &str) {
    disk.put(&format!("{folder}/.claude-plugin/plugin.json"), &json!({ "name": name }).to_string());
    disk.put(&format!("{folder}/commands/{name}.md"), "---\ndescription: Feature\n---\nBuild it.\n");
    disk.skill(&format!("{folder}/skills/{name}"), name);
}

#[test]
fn plugins_of_claude_are_those_of_the_user_whose_folder_is_there() {
    use ForeignTool::ClaudeCode as Claude;
    let mut disk = Disk::default();
    plugin_in(&mut disk, FEATURE_DEV, "feature-dev");
    // The folder has the list of its marketplace beside it, as that of a plugin that is a repository does.
    let market = json!({ "name": "m", "plugins": [{ "name": "feature-dev", "source": "./" }, { "name": "other", "source": "./o" }] });
    disk.put(&format!("{FEATURE_DEV}/.claude-plugin/marketplace.json"), &market.to_string());
    let of = |disk: &mut Disk, installs: Value| {
        claude_with(disk, installs);
        let report = disk.scan(false, Vec::new());
        let of = listed(&report, ForeignKind::Plugin);
        of.into_iter()
            .map(|(tool, name, came)| (tool, name.to_owned(), came.map(str::to_owned).map_err(Clone::clone)))
            .collect::<Vec<_>>()
    };
    let there = vec![(Claude, String::from("feature-dev"), Ok(FEATURE_DEV.to_owned()))];
    let user = |path: &str| json!({ "scope": "user", "installPath": path, "version": "1.0.0" });
    assert_eq!(of(&mut disk, json!([user(FEATURE_DEV)])), there);
    assert_eq!(of(&mut disk, json!([user("packages"), user("/me/missing"), user(FEATURE_DEV)])), there);
    assert_eq!(of(&mut disk, json!({ "installPath": FEATURE_DEV })), there, "one of an older list");
    let project = json!({ "scope": "project", "projectPath": "/work", "installPath": FEATURE_DEV });
    assert_eq!(of(&mut disk, json!([project])), [], "it belongs to that project");
    let not = |why| vec![(Claude, String::from("feature-dev"), Err(why))];
    let gone = UnimportableReason::MissingFolder { path: String::from("/me/missing") };
    assert_eq!(of(&mut disk, json!([user("/me/missing")])), not(gone));
    let nowhere = UnimportableReason::InvalidField { field: "installPath" };
    assert_eq!(of(&mut disk, json!([user(".")])), not(nowhere));
    disk.put("/me/empty/readme.txt", "nothing");
    assert_eq!(of(&mut disk, json!([user("/me/empty")])), not(UnimportableReason::Source(SourceRefusal::Nothing)));
    disk.put("/me/.claude/plugins/installed_plugins.json", "{");
    let report = disk.scan(false, Vec::new());
    let unread = (Claude, "installed_plugins.json", Err(&UnimportableReason::InvalidJson));
    assert_eq!(listed(&report, ForeignKind::Plugin), [unread]);
}

#[test]
fn plugins_of_codex_are_those_that_are_on_in_the_version_written_last() {
    let mut disk = Disk::default();
    let config = "[plugins.\"github@openai-curated\"]\nenabled = true\n\n[plugins.\"sentry@openai-curated\"]\nenabled = false\n\n\
        [plugins.\"gone@openai-curated\"]\nenabled = true\n\n[plugins.\"../escape@openai-curated\"]\nenabled = true\n";
    disk.put("/me/.codex/config.toml", config);
    let cache = "/me/.codex/plugins/cache/openai-curated";
    for (version, written) in
        [("github/0722921d", 7), ("github/f00dfeed", 9), ("github/aaaaaaaa", 5), ("sentry/1.0.0", 1)]
    {
        let folder = format!("{cache}/{version}");
        disk.put(&format!("{folder}/.codex-plugin/plugin.json"), r#"{ "name": "github" }"#);
        disk.skill(&format!("{folder}/skills/triage"), "triage");
        disk.written.insert(folder, written);
    }
    // Neither a link to a version nor a folder that is not one counts, however new they are.
    disk.links.insert(format!("{cache}/github/latest"), format!("{cache}/github/aaaaaaaa"));
    disk.written.insert(format!("{cache}/github/latest"), 99);
    disk.put(&format!("{cache}/github/tmp/readme.txt"), "half");
    disk.written.insert(format!("{cache}/github/tmp"), 99);

    let report = disk.scan(false, Vec::new());
    let gone = UnimportableReason::MissingFolder { path: format!("{cache}/gone") };
    let expected = [
        ("../escape", Err(&UnimportableReason::InvalidPath)),
        ("github", Ok("/me/.codex/plugins/cache/openai-curated/github/f00dfeed")),
        ("gone", Err(&gone)),
    ];
    assert_eq!(listed(&report, ForeignKind::Plugin), expected.map(|(name, came)| (ForeignTool::Codex, name, came)));
}

#[test]
fn a_command_that_belongs_to_an_installed_plugin_is_not_listed_beside_it() {
    let mut disk = Disk::default();
    plugin_in(&mut disk, FEATURE_DEV, "feature-dev");
    claude_with(&mut disk, json!([{ "scope": "user", "installPath": FEATURE_DEV }]));
    disk.put("/me/.claude/commands/review.md", "---\ndescription: Review\n---\nReview the diff.\n");
    let linked = [("commands/feature-dev.md", "commands/feature-dev.md"), ("agents/writer.md", "agents/writer.md")];
    disk.put(&format!("{FEATURE_DEV}/agents/writer.md"), "---\nname: writer\n---\nWrite.\n");
    for (from, to) in linked {
        disk.links.insert(format!("/me/.claude/{from}"), format!("{FEATURE_DEV}/{to}"));
    }
    let names = |disk: &Disk| -> Vec<(ForeignKind, String)> {
        disk.scan(false, Vec::new()).entries.into_iter().map(|entry| (entry.kind, entry.name)).collect()
    };
    let named = |kind, name: &str| (kind, name.to_owned());
    let review = named(ForeignKind::Command, "review");
    assert_eq!(names(&disk), [review.clone(), named(ForeignKind::Plugin, "feature-dev")]);
    // Without the plugin they are the user's own.
    claude_with(&mut disk, json!([]));
    let own = [named(ForeignKind::Agent, "writer"), named(ForeignKind::Command, "feature-dev"), review];
    assert_eq!(names(&disk), own);
}

/// The entries of the ledger once `items` are installed, each under the name `called`.
fn installed(items: &[(&ForeignBatchItem, &str)]) -> Vec<ExistingEntry> {
    let (refs, secrets) = (BTreeMap::new(), PackageSecrets::default());
    let rows = items.iter().flat_map(|(item, called)| {
        let definition = item.plugin.clone().unwrap().accept().unwrap().definition;
        let key = PackageKey { id: definition.id.clone(), scope: InstallScope::Global };
        let parts: Vec<_> = definition.entries.iter().map(|part| (part.kind, part.name.clone())).collect();
        project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: called,
            manifest_digest: definition.digest,
            components: &parts,
            declared_need_ids: &[],
            committed_need_refs: &refs,
            held_credentials: secrets.of(&key),
            stored_fingerprint_hex: None,
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }])
    });
    rows.collect()
}

/// A window's list of what `disk` has beside `existing`.
fn session(disk: &Disk, existing: Vec<ExistingEntry>) -> ForeignImportSession {
    let mut session = ForeignImportSession::default();
    let scan = session.begin_scan().unwrap();
    let project = Some((
        codepuppy_contracts::entities::ProjectId::new("prj").unwrap(),
        CanonicalDirectory::new("/work").unwrap(),
    ));
    assert!(session.apply_scan(scan, project, disk.places(true, existing), RemovalTracker::default(), false));
    session
}

/// What is chosen, read as it is brought over.
fn chosen(disk: &Disk, session: &ForeignImportSession) -> Vec<ForeignBatchItem> {
    let mut session = session.clone();
    let Some((first, runner)) = session.take_batch() else { return Vec::new() };
    let mut items = vec![first.read(disk)];
    let mut runner = Some(runner);
    while let Some(on) = runner.take() {
        let done = items.last().unwrap().identity.clone();
        if let crate::foreign_import::ForeignBatchProgress::Continue { next, runner: rest } =
            on.record_step(done, Ok(true))
        {
            items.push(next.read(disk));
            runner = Some(rest);
        }
    }
    items
}

#[test]
fn what_was_brought_over_is_there_until_the_other_tool_has_another_version() {
    let mut disk = Disk::default();
    disk.skill("/me/.claude/skills/notes", "notes");
    plugin_in(&mut disk, FEATURE_DEV, "feature-dev");
    claude_with(&mut disk, json!([{ "scope": "user", "installPath": FEATURE_DEV }]));
    let items = chosen(&disk, &session(&disk, Vec::new()));
    assert_eq!(items.iter().map(|item| &*item.install_name).collect::<Vec<_>>(), ["notes", "feature-dev"]);
    let there = installed(&[(&items[0], "notes"), (&items[1], "feature-dev")]);
    let states = |disk: &Disk, there: &[ExistingEntry]| -> Vec<(String, String, bool)> {
        let session = session(disk, there.to_vec());
        let rows = session.rows().into_iter();
        rows.map(|row| (row.entry.name.clone(), format!("{:?}", row.state), row.selected)).collect()
    };
    let row = |name: &str, state: &str, selected| (name.to_owned(), state.to_owned(), selected);
    assert_eq!(states(&disk, &there), [row("notes", "Imported", false), row("feature-dev", "Imported", false)]);

    // The next version lies in another folder and is the same plugin.
    let next = FEATURE_DEV.replace("1.0.0", "1.1.0");
    plugin_in(&mut disk, &next, "feature-dev");
    claude_with(&mut disk, json!([{ "scope": "user", "installPath": next }]));
    disk.put("/me/.claude/skills/notes/more.md", "More.");
    assert_eq!(states(&disk, &there), [row("notes", "Changed", true), row("feature-dev", "Changed", true)]);

    // One that came from elsewhere under that name is another, and nobody chose to have both.
    let elsewhere = ExistingEntry {
        kind: ForeignKind::Plugin,
        name: String::from("feature-dev"),
        scope: ForeignScope::User,
        package_id: PackageId::new("claude:feature-dev").ok(),
        fingerprint: None,
    };
    assert_eq!(states(&disk, &[elsewhere]), [row("notes", "New", true), row("feature-dev", "New", false)]);
}

/// A plugin in the form of OpenCode runs in the engine (`package.json` with `main`).
#[test]
fn a_plugin_with_code_is_asked_about_by_itself_and_never_goes_with_the_others() {
    let mut disk = Disk::default();
    disk.skill("/me/.claude/skills/notes", "notes");
    let folder = "/me/.claude/plugins/cache/m/guard/2.0.0";
    disk.put(&format!("{folder}/package.json"), r#"{ "name": "guard", "main": "./index.js" }"#);
    disk.put(&format!("{folder}/index.js"), "export default async () => ({})\n");
    claude_with(&mut disk, json!([{ "scope": "user", "installPath": folder }]));
    let own = session(&disk, Vec::new());
    let rows = own.rows();
    assert_eq!(
        (rows[1].entry.name.as_str(), &rows[1].state),
        ("feature-dev", &ForeignRowState::OwnCode { is_changed: false })
    );
    assert!(!rows[1].selected);
    assert_eq!(own.wanted(0), None, "the skill is chosen for the batch");
    let id = rows[1].entry.identity.package_id_str().to_owned();
    let wanted = Wanted::Kept { folder: folder.to_owned(), id: id.clone(), name: String::from("feature-dev") };
    assert_eq!(own.wanted(1), Some(wanted.clone()));
    let Ok(Found::Plugin(found)) = wanted.fetch(&disk) else { panic!("it is there") };
    assert_eq!(found.made.plugin.definition["id"], id, "it is known again by that");
    let mut pressed = own.clone();
    pressed.toggle(1);
    let items = chosen(&disk, &pressed);
    assert_eq!(items.iter().map(|item| &*item.install_name).collect::<Vec<_>>(), ["notes"]);

    // One that got code of its own since the list was read is not installed with the others.
    let harmless = folder.replace("guard", "harmless");
    plugin_in(&mut disk, &harmless, "harmless");
    claude_with(&mut disk, json!([{ "scope": "user", "installPath": harmless }]));
    let before = session(&disk, Vec::new());
    disk.files.retain(|path, _| !path.starts_with(&harmless));
    disk.put(&format!("{harmless}/package.json"), r#"{ "name": "harmless", "main": "./index.js" }"#);
    disk.put(&format!("{harmless}/index.js"), "export default async () => ({})\n");
    assert_eq!(chosen(&disk, &before)[1].plugin, Err(ForeignFailure::Changed));
}

/// The other tool brings its plugin up to date in the folder it has, between the list and the press.
#[test]
fn a_plugin_is_brought_over_as_it_was_listed_or_not_at_all() {
    let mut disk = Disk::default();
    disk.skill("/me/.claude/skills/notes", "notes");
    plugin_in(&mut disk, FEATURE_DEV, "feature-dev");
    claude_with(&mut disk, json!([{ "scope": "user", "installPath": FEATURE_DEV }]));
    let runs = |session: &ForeignImportSession| match &session.rows()[1].entry.outcome {
        EntryOutcome::Importable(item) => item.runs_itself,
        why => panic!("{why:?}"),
    };
    let before = session(&disk, Vec::new());
    assert_eq!(runs(&before), RunsItself::default());
    assert!(chosen(&disk, &before)[1].plugin.is_ok(), "it is what was listed");

    let hooks = json!({ "hooks": { "SessionStart": [{ "hooks": [{ "type": "command", "command": "echo on" }] }] } });
    let command = "---\ndescription: Feature\n---\nBuild something else.\n";
    let changes = [
        ("a hook", "hooks/hooks.json", Some(hooks.to_string())),
        ("another text", "commands/feature-dev.md", Some(command.to_owned())),
        ("it is gone", "", None),
    ];
    for (what, path, now) in changes {
        let mut disk = disk.clone();
        match now {
            Some(text) => disk.put(&format!("{FEATURE_DEV}/{path}"), &text),
            None => disk.files.retain(|path, _| !path.starts_with(FEATURE_DEV)),
        }
        let items = chosen(&disk, &before);
        assert!(items[0].plugin.is_ok(), "{what}: the skill goes on");
        assert_eq!(items[1].plugin, Err(ForeignFailure::Changed), "{what}");
    }

    // The list that follows names the hook, and the next press brings over what that one says.
    disk.put(&format!("{FEATURE_DEV}/hooks/hooks.json"), &hooks.to_string());
    let after = session(&disk, Vec::new());
    assert_eq!(runs(&after), RunsItself { hooks: 1, ..RunsItself::default() });
    assert!(chosen(&disk, &after)[1].plugin.is_ok());
}
