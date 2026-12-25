//! How far the word of the user for an installation goes (BR-09).
//!
//! Its card names the folders it writes, and the word opens them for the one run of that call. Nothing of it is left
//! for another command, another engine or another account. It counts again only where the user meant it to: for the
//! same command in the same chat while that has not worked, and for an account that allowed it for good, as long as its
//! rule stands. By which of them a call without a card runs, the extension of the engine says; the folders are looked
//! up here, and one nobody was shown stays closed.
//!
//! An installer this process runs itself runs outside of the fence, and with it whatever lies where it installs: there
//! and in the program itself nothing in a fence may have had a hand.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::free_writes::{OpenPlace, OpenWrites};
use crate::protected::ProtectedRoots;
use crate::rules::{PolicyPartition, WorkspacePartition};
use crate::write_locations::{FoundPlace, WriteLocations};

/// One call of a tool, by the session, the message and the call the engine names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub session: String,
    pub message: String,
    pub call: String,
}

/// What the user was shown of the installations of one engine, for as long as it runs.
#[derive(Debug, Default)]
pub struct ShownPlaces(VecDeque<Shown>);

#[derive(Debug)]
struct Shown {
    call: ToolCall,
    places: Vec<OpenPlace>,
    has_run: bool,
}

impl ShownPlaces {
    /// `call` writes `places` when it runs, and nobody else has to be asked for them. Its card may be drawn again until
    /// then.
    pub fn show(&mut self, call: ToolCall, places: Vec<OpenPlace>) {
        /// Nobody goes on with an earlier call than that.
        const CALLS: usize = 256;
        if self.0.iter().any(|shown| shown.call == call && shown.has_run) {
            return;
        }
        self.0.retain(|shown| shown.call != call);
        self.0.push_back(Shown { call, places, has_run: false });
        while self.0.len() > CALLS {
            self.0.pop_front();
        }
    }

    /// The places that open for `call`, which runs now. It does that once: whoever shows it again gets none.
    pub fn open_for(&mut self, call: &ToolCall) -> Vec<OpenPlace> {
        let shown = self.0.iter_mut().find(|shown| shown.call == *call && !shown.has_run);
        shown.map_or_else(Vec::new, |shown| {
            shown.has_run = true;
            shown.places.clone()
        })
    }

    /// The places of the calls `before`, which ran and did not do what the user allowed.
    pub fn of_the_tries(&self, before: &[ToolCall]) -> Vec<OpenPlace> {
        let tried = self.0.iter().filter(|shown| shown.has_run && before.contains(&shown.call));
        tried.flat_map(|shown| shown.places.iter().cloned()).collect()
    }
}

/// Where an installation goes that an account allowed for good in one workspace, as its card named it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedInstall {
    account: String,
    /// Project id or `user-global`. Empty in legacy records before project scoping, which match nothing.
    #[serde(default)]
    workspace: String,
    manager: String,
    packages: BTreeSet<String>,
    places: Vec<OpenPlace>,
    /// The shell command rule this install grant belongs to, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

impl AllowedInstall {
    pub fn new(partition: &PolicyPartition, manager: &str, packages: &[String], places: Vec<OpenPlace>) -> Self {
        let packages = packages.iter().cloned().collect();
        Self {
            account: partition.account.key().to_owned(),
            workspace: partition.workspace.key().to_owned(),
            manager: manager.to_owned(),
            packages,
            places,
            command: None,
        }
    }

    /// Associates this install grant with the shell rule resource it was saved for.
    pub fn with_command(mut self, command: impl Into<String>) -> Self {
        let command = command.into();
        if !command.trim().is_empty() {
            self.command = Some(command);
        }
        self
    }

    /// Whether both are the same installation of the same account and workspace, wherever it goes.
    pub fn is_that_of(&self, other: &Self) -> bool {
        (&self.account, &self.workspace, &self.manager, &self.packages)
            == (&other.account, &other.workspace, &other.manager, &other.packages)
    }

    /// Whether the user saw all of the places of `now` when they allowed this for good in the same
    /// project (or user-global) of the same account. Legacy unscoped entries cover nothing.
    pub fn covers(&self, now: &Self) -> bool {
        let same_scope = !self.workspace.is_empty()
            && self.account == now.account
            && (self.workspace == now.workspace || self.workspace == WorkspacePartition::UserGlobal.key());
        same_scope
            && (&self.manager, &self.packages) == (&now.manager, &now.packages)
            && now.places.iter().all(|place| self.places.contains(place))
    }

    /// Whether this grant belongs to any of `partitions`.
    pub fn belongs_to(&self, partitions: &[PolicyPartition]) -> bool {
        !self.workspace.is_empty()
            && partitions.iter().any(|partition| {
                self.account == partition.account.key() && self.workspace == partition.workspace.key()
            })
    }

    /// Whether revoking shell rule `resource` revokes this install grant.
    pub fn matches_revoked_shell(&self, resource: &str) -> bool {
        if self.command.as_deref() == Some(resource) {
            return true;
        }
        let words: Vec<&str> = resource.split_whitespace().collect();
        let manager_matches = words.first().is_some_and(|first| {
            let base = first.rsplit('/').next().unwrap_or(first);
            base.eq_ignore_ascii_case(&self.manager)
        });
        manager_matches && !self.packages.is_empty() && self.packages.iter().all(|pkg| resource.contains(pkg.as_str()))
    }

    /// Whether nobody has to be asked about the folders of this installation, whose call comes without a card: each was
    /// shown for an earlier try (`tried`), or it was allowed for good (`for_good`, when its rule still stands), or
    /// nobody but the user themselves says where it goes (`is_their_own`) and they switched the running of commands on.
    pub fn needs_no_question(
        &self,
        tried: &[OpenPlace],
        for_good: Option<&WriteLocations>,
        is_their_own: impl FnOnce() -> bool,
    ) -> bool {
        self.places.iter().all(|place| tried.contains(place))
            || for_good.is_some_and(|known| known.is_allowed_for_good(self))
            || is_their_own()
    }
}

/// The places an approval opens for an installation, whose folders are where `found` says, around what is `protected`
/// for the user whose real home is `home`: all of them, with what has to be made on the way to one. `None` when one
/// of them is no approval's to open.
pub fn opened_by_approval(
    found: impl IntoIterator<Item = Option<FoundPlace>>,
    protected: &ProtectedRoots,
    home: &str,
) -> Option<Vec<OpenPlace>> {
    let mut open = Vec::new();
    for place in found {
        let FoundPlace { real, missing, .. } = place.filter(|at| protected.may_be_free(&at.real, home))?;
        open.extend(missing.into_iter().map(OpenPlace::File));
        open.push(real);
    }
    Some(open)
}

/// Whether the fence `writes` keeps one of `places` closed. Without one nothing is known to be open.
pub fn is_one_closed(places: &[OpenPlace], writes: Option<OpenWrites<'_>>) -> bool {
    places.iter().any(|place| !writes.is_some_and(|fence| fence.opens(place)))
}

/// Which of `places`, which one command writes, open for this run of it in the fence `writes`: all of them when the
/// user agreed to each (`agreed`) and one is closed, and none otherwise.
pub fn opened_for_run(places: Vec<OpenPlace>, agreed: &[OpenPlace], writes: Option<OpenWrites<'_>>) -> Vec<OpenPlace> {
    let is_agreed = places.iter().all(|place| agreed.contains(place));
    if is_agreed && is_one_closed(&places, writes) { places } else { Vec::new() }
}

/// The folders a question about `places` names: where each is written, without those that lie in another.
pub fn folders_to_ask_about(places: &[OpenPlace]) -> Vec<String> {
    let folder = |place: &OpenPlace| match place {
        OpenPlace::Folder(path) | OpenPlace::Entries(path) => Some(PathBuf::from(path)),
        OpenPlace::File(path) | OpenPlace::NamePrefix(path) => Path::new(path).parent().map(Path::to_path_buf),
    };
    let folders: BTreeSet<_> = places.iter().filter_map(folder).collect();
    let is_within = |folder: &PathBuf| folders.iter().any(|other| other != folder && folder.starts_with(other));
    folders.iter().filter(|folder| !is_within(folder)).filter_map(|folder| folder.to_str().map(str::to_owned)).collect()
}

/// Where something in a fence may have changed what lies there.
#[derive(Clone, Copy, Debug)]
pub struct Changeable<'a> {
    /// What the fence leaves open now; `None` when nobody knows, and then it may be anything.
    pub writes: Option<OpenWrites<'a>>,
    /// The places that were ever open to an installation.
    pub were_open: &'a [OpenPlace],
}

impl Changeable<'_> {
    /// Whether the program at `real` may be somebody else's: this process runs none of those.
    pub fn is_program(&self, real: &Path) -> bool {
        let was_open = |place: &OpenPlace| real.to_str().is_none_or(|real| place.holds(real));
        self.were_open.iter().any(was_open) || self.writes.is_none_or(|fence| fence.may_write(real))
    }

    /// Whether an installer that `may_leave` runs outside of the fence, when `first` is the first place it installs in.
    /// It runs what lies there: where anything in the fence may write that, it stays in there.
    pub fn lets_out(&self, may_leave: bool, first: Option<&OpenPlace>) -> bool {
        let is_open = |place: &OpenPlace| {
            self.were_open.contains(place) || self.writes.is_none_or(|fence| fence.may_write(Path::new(place.path())))
        };
        may_leave && !first.is_some_and(is_open)
    }
}

/// The commands the connectors that are on install an add-on with, word for word, by the `snapshot` of what is
/// installed (`declaredAddonCommands`). They run outside of the fence beside those the engine names.
pub fn declared_commands(snapshot: &Value) -> Vec<Vec<String>> {
    let packages = snapshot.get("packages").and_then(Value::as_array).into_iter().flatten();
    let entries = packages.filter_map(|package| package.get("entries")?.as_array()).flatten();
    entries.filter_map(declared_command).collect()
}

fn declared_command(of: &Value) -> Option<Vec<String>> {
    let entry = of.get("entry")?;
    let is_on = of.get("enabled")?.as_bool()? && !of.get("tripped")?.as_bool()?;
    let is_local = entry.get("kind")? == "mcp" && entry.get("transport")? == "stdio";
    let words = entry.pointer("/setup/addon/command")?.as_array().filter(|_| is_on && is_local)?;
    let words: Option<Vec<_>> = words.iter().map(|word| word.as_str().map(str::to_owned)).collect();
    words.filter(|words| !words.is_empty())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use codepuppy_contracts::entities::{AccountId, CanonicalDirectory};
    use serde_json::json;

    use super::*;
    use crate::partitions::account_partition;

    fn call(call: &str) -> ToolCall {
        ToolCall { session: "ses_1".into(), message: "msg_1".into(), call: call.into() }
    }

    fn folder(path: &str) -> OpenPlace {
        OpenPlace::Folder(path.into())
    }

    /// `install`, `once`: an answer that comes a second time opens nothing.
    #[test]
    fn what_a_card_showed_opens_for_one_run_and_again_only_for_another_try() {
        let mut shown = ShownPlaces::default();
        let own = vec![folder("/u/npm")];
        shown.show(call("one"), vec![folder("/u/drawn-before")]);
        shown.show(call("one"), own.clone());
        assert_eq!(shown.of_the_tries(&[call("one")]), [], "it has not run");
        assert_eq!(shown.open_for(&call("other")), []);
        assert_eq!(shown.open_for(&call("one")), own);
        assert_eq!(shown.open_for(&call("one")), [], "it runs once");
        shown.show(call("one"), own.clone());
        assert_eq!(shown.open_for(&call("one")), [], "a card that is drawn again brings nothing back");
        assert_eq!(shown.of_the_tries(&[call("one")]), own);
        assert_eq!(shown.of_the_tries(&[call("other")]), []);
    }

    /// `install`, `switchAccount`.
    #[test]
    fn what_one_account_allowed_for_good_is_nothing_another_has_a_say_in() {
        use codepuppy_contracts::entities::ProjectId;

        let part = |of: Option<&str>, project: Option<&str>| PolicyPartition {
            account: account_partition(of.map(|id| AccountId::new(id).unwrap()).as_ref()),
            workspace: match project {
                Some(id) => WorkspacePartition::Project { project_id: ProjectId::new(id).unwrap() },
                None => WorkspacePartition::UserGlobal,
            },
        };
        let install = |of: Option<&str>, project: Option<&str>, packages: &[&str], places: &[&str]| {
            let packages: Vec<_> = packages.iter().map(|name| (*name).to_owned()).collect();
            AllowedInstall::new(&part(of, project), "npm", &packages, places.iter().map(|path| folder(path)).collect())
        };
        let allowed = install(Some("one"), Some("prj_a"), &["a", "b"], &["/u/npm", "/u/man"]);
        assert!(allowed.covers(&install(Some("one"), Some("prj_a"), &["b", "a"], &["/u/npm"])));
        for other in [
            install(Some("two"), Some("prj_a"), &["a", "b"], &["/u/npm"]),
            install(None, Some("prj_a"), &["a", "b"], &["/u/npm"]),
            install(Some("one"), Some("prj_b"), &["a", "b"], &["/u/npm"]),
            install(Some("one"), None, &["a", "b"], &["/u/npm"]),
            install(Some("one"), Some("prj_a"), &["a"], &["/u/npm"]),
            install(Some("one"), Some("prj_a"), &["a", "b"], &["/u/elsewhere"]),
        ] {
            assert!(!allowed.covers(&other), "{other:?}");
        }
        // UserGlobal covers any project of the same account, and legacy unscoped records cover nothing.
        let global = install(Some("one"), None, &["a", "b"], &["/u/npm"]);
        assert!(global.covers(&install(Some("one"), Some("prj_b"), &["a", "b"], &["/u/npm"])));
        assert!(!global.covers(&install(Some("two"), Some("prj_b"), &["a", "b"], &["/u/npm"])));
        let legacy: AllowedInstall = serde_json::from_str(
            r#"{"account":"anonymous","manager":"npm","packages":["a"],"places":[{"folder":"/u/npm"}]}"#,
        )
        .unwrap();
        assert!(!legacy.covers(&install(None, Some("prj_a"), &["a"], &["/u/npm"])));
    }

    /// One word opens all its card named or nothing, and nothing the fence has open anyway.
    #[test]
    fn a_run_opens_what_the_user_agreed_to_and_not_a_part_of_it() {
        let writable = [CanonicalDirectory::new("/work").unwrap()];
        let fence = Some(OpenWrites { writable: &writable, free: &[] });
        let (npm, man, own) = (folder("/u/npm"), folder("/u/man"), folder("/work/npm"));
        for (places, agreed, opens) in [
            (vec![npm.clone()], vec![npm.clone(), man.clone()], true),
            (vec![npm.clone(), own.clone()], vec![npm.clone(), own.clone()], true),
            (vec![npm.clone(), man.clone()], vec![npm.clone()], false),
            (vec![npm.clone()], Vec::new(), false),
            (vec![own.clone()], vec![own.clone()], false),
        ] {
            let expected = if opens { places.clone() } else { Vec::new() };
            assert_eq!(opened_for_run(places.clone(), &agreed, fence), expected, "{places:?} {agreed:?}");
        }
        assert_eq!(
            opened_for_run(vec![own.clone()], std::slice::from_ref(&own), None),
            [own],
            "nobody knows the fence"
        );
    }

    #[test]
    fn an_approval_opens_no_protected_folder_and_then_none_beside_it() {
        let protected = ProtectedRoots::new(vec![CanonicalDirectory::new("/u/data").unwrap()]);
        let at = |real: &str, missing: &[&str]| {
            let missing = missing.iter().map(|path| (*path).to_owned()).collect();
            Some(FoundPlace { listed: folder("/listed"), real: folder(real), missing })
        };
        let opened = |found: Vec<Option<FoundPlace>>| opened_by_approval(found, &protected, "/u");
        let made = OpenPlace::File("/u/npm".into());
        assert_eq!(opened(vec![at("/u/npm/lib", &["/u/npm"])]), Some(vec![made, folder("/u/npm/lib")]));
        for closed in [at("/u/data/x", &[]), at("/u", &[]), at("/", &[]), None] {
            assert_eq!(opened(vec![at("/u/npm", &[]), closed.clone()]), None, "{closed:?}");
        }
    }

    /// A call without a card asks about folders unless the user has said so before, each way by itself.
    #[test]
    fn nobody_is_asked_again_about_what_the_user_said_before() {
        use codepuppy_contracts::entities::ProjectId;

        let part = |project: &str| PolicyPartition {
            account: account_partition(None),
            workspace: WorkspacePartition::Project { project_id: ProjectId::new(project).unwrap() },
        };
        let install = |project: &str, places: &[&str]| {
            let places = places.iter().map(|path| folder(path)).collect();
            AllowedInstall::new(&part(project), "npm", &["a".to_owned()], places)
        };
        let (now, elsewhere) = (install("prj_a", &["/u/npm"]), install("prj_a", &["/u/other"]));
        let other_project = install("prj_b", &["/u/npm"]);
        let mut known = WriteLocations::default();
        known.allow_for_good(now.clone());
        let nobody = || false;
        assert!(!now.needs_no_question(&[], None, nobody));
        assert!(now.needs_no_question(&[folder("/u/npm")], None, nobody));
        assert!(now.needs_no_question(&[], Some(&known), nobody));
        assert!(now.needs_no_question(&[], None, || true));
        assert!(!elsewhere.needs_no_question(&[folder("/u/npm")], Some(&known), nobody));
        assert!(!other_project.needs_no_question(&[], Some(&known), nobody));
        // Another approved prefix stays alongside the first instead of overwriting it.
        known.allow_for_good(elsewhere.clone());
        assert!(known.is_allowed_for_good(&elsewhere) && known.is_allowed_for_good(&now));
    }

    #[test]
    fn a_question_names_the_folders_that_hold_the_others() {
        let places = [
            folder("/u/npm/lib"),
            folder("/u/npm"),
            OpenPlace::Entries("/u/bin".into()),
            OpenPlace::File("/v/x".into()),
        ];
        assert_eq!(folders_to_ask_about(&places), ["/u/bin", "/u/npm", "/v"]);
    }

    /// AC-14: what runs outside of the fence and where it installs is nobody's in there to change.
    #[test]
    fn an_installer_leaves_the_fence_only_for_where_nothing_in_there_writes() {
        let writable = [CanonicalDirectory::new("/work").unwrap()];
        let free = [folder("/u/.local/bin")];
        let (writes, were_open) = (Some(OpenWrites { writable: &writable, free: &free }), [folder("/u/npm")]);
        let known = Changeable { writes, were_open: &were_open };
        for (first, leaves) in [
            (Some("/opt/homebrew"), true),
            (None, true),
            (Some("/work/tools"), false),
            (Some("/u/.local/bin"), false),
            (Some("/u/npm"), false),
        ] {
            let first = first.map(folder);
            assert_eq!(known.lets_out(true, first.as_ref()), leaves, "{first:?}");
            assert!(!known.lets_out(false, first.as_ref()), "the manager itself runs in there");
        }
        for (program, is_open) in [("/opt/homebrew/bin/brew", false), ("/work/brew", true), ("/u/npm/bin/brew", true)] {
            assert_eq!(known.is_program(Path::new(program)), is_open, "{program}");
        }
        let unknown = Changeable { writes: None, were_open: &[] };
        assert!(unknown.is_program(Path::new("/opt/homebrew/bin/brew")));
        assert!(!unknown.lets_out(true, Some(&folder("/opt/homebrew"))));
    }

    #[test]
    fn an_extension_declares_a_command_only_while_its_connector_is_on() {
        let entry = |transport: &str, words: Value| json!({ "kind": "mcp", "transport": transport, "setup": { "addon": { "command": words } } });
        let row = |entry: Value, enabled: bool, tripped: bool| {
            let entry = json!({ "entry": entry, "enabled": enabled, "tripped": tripped });
            declared_commands(&json!({ "packages": [{ "entries": [entry] }] })).pop()
        };
        let words = vec![String::from("uvx"), String::from("a b")];
        assert_eq!(row(entry("stdio", json!(["uvx", "a b"])), true, false), Some(words));
        assert_eq!(row(entry("stdio", json!(["uvx"])), false, false), None);
        assert_eq!(row(entry("stdio", json!(["uvx"])), true, true), None);
        assert_eq!(row(entry("http", json!(["uvx"])), true, false), None);
        assert_eq!(row(entry("stdio", json!([])), true, false), None);
        assert_eq!(row(json!({ "kind": "mcp", "transport": "stdio" }), true, false), None);
    }
}
