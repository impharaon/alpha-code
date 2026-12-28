//! The package managers of the shells of one engine: where an installation goes, which its card names; which command
//! runs outside the fence; and which one runs in the fence with the folder open that the card named. What decides that is
//! in `codepuppy_permissions::installs`.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId, ServerOwner};
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_engine::EngineApproval;
use codepuppy_engine::sidecar_wire::{
    PackageFoldersQuestion, PackageManagerAuthorization, PackageManagerControl, PackageManagerReply,
};
use codepuppy_permissions::free_writes::{OpenPlace, OpenWrites};
use codepuppy_permissions::installs::{
    AllowedInstall, Changeable, DeclaredAddon, ShownPlaces, ToolCall, declared_addons, folders_to_ask_about,
    is_one_closed, opened_for_run,
};
use codepuppy_permissions::rules::{AccountPartition, PolicyPartition, WorkspacePartition};
use codepuppy_platform::EndState;
use codepuppy_platform::package_managers::{
    Called, Destination, EnginePackageManagers, Landed, PackageStop, PlannedCommand, PlannedKind, ShellCommand,
};
use codepuppy_storage::runtime_snapshot::read_published;
use codepuppy_storage::{ExtensionRuntimeSnapshotStore, WriteLocationsStore};
use codepuppy_workspace::{DirectoryRequest, IdentityOptions, resolve_location};

use super::engine::AllowedInstallGrant;
use super::free_places::locations;
use super::local::LexicalWorkspaces;
use super::managed_engine::LiveFence;
use crate::application::approval_desk::WriteFence;

/// What the shells of one engine install, and what that is judged by.
pub(super) struct PackageCommands {
    managers: EnginePackageManagers,
    extensions: ExtensionRuntimeSnapshotStore,
    fence: Arc<LiveFence>,
    locations: WriteLocationsStore,
    /// The revision of the fence of which it is known that all it leaves open is on record.
    on_record: Mutex<Option<u64>>,
    /// Whose rules the engine goes by.
    account: AccountPartition,
    shown: Mutex<ShownPlaces>,
}

/// Both names under which what was allowed for good in the project of `folder` counts, as its rules do
/// (`codepuppy_permissions::partitions`): this desktop's and the engine's, `project` where that said it. The folder
/// is that of the chat, never the one a command runs in. While nobody says the engine's, what was allowed under that is
/// asked about once more.
pub(super) fn workspace_of_chat(project: Option<&ProjectId>, folder: &CanonicalDirectory) -> Vec<WorkspacePartition> {
    let request = DirectoryRequest { owner: ServerOwner::Managed, endpoint: None, raw: folder.as_str().to_owned() };
    let own = resolve_location(&LexicalWorkspaces, &request, IdentityOptions::default());
    let own = own.ok().and_then(|location| location.project_id().ok());
    let engines = project.cloned().or_else(|| codepuppy_engine::project_of(folder).ok().flatten());
    own.into_iter().chain(engines).map(|project_id| WorkspacePartition::Project { project_id }).collect()
}

fn command_names_all_packages(resource: &str, packages: &[String]) -> bool {
    let tokens: Vec<_> = resource
        .split_whitespace()
        .map(|word| word.trim_matches(|ch| matches!(ch, '\'' | '"' | ';' | '&' | '|')))
        .collect();
    packages.iter().all(|pkg| {
        tokens.iter().any(|token| {
            *token == pkg || token.strip_prefix(pkg.as_str()).is_some_and(|rest| rest.starts_with(['@', '=']))
        })
    })
}

impl PackageCommands {
    pub fn new(
        managers: EnginePackageManagers,
        extensions: ExtensionRuntimeSnapshotStore,
        fence: Arc<LiveFence>,
        (layout, account): (ResolvedDataLayout, AccountPartition),
    ) -> Self {
        let (locations, on_record) = (locations(&layout), Mutex::default());
        Self { managers, extensions, fence, locations, on_record, account, shown: Mutex::default() }
    }

    /// Where the installations and changes `asked` is about go when a shell runs them in `cwd`, for its card, and what an
    /// add-on writes that runs in the fence. The manager is asked, so it takes a while.
    pub fn destinations(&self, asked: &EngineApproval, cwd: &CanonicalDirectory) -> Vec<Destination> {
        let Some(source) = asked.source.as_ref().filter(|_| asked.is_of_a_shell()) else { return Vec::new() };
        let cwd = Path::new(cwd.as_str());
        let mut found = self.managers.of_commands(&asked.resources, cwd, || self.fence.profile());
        let commands = self.managers.words_of(&asked.resources);
        let addons = self.addons(&commands, cwd, &declared(&self.extensions), None);
        if !addons.is_empty() {
            let staying = self.staying(addons, &found);
            found.extend(staying);
        }
        let (session, message) = (asked.session.as_str().to_owned(), source.message.as_str().to_owned());
        let places = self.all_places(&found);
        self.shown().show(ToolCall { session, message, call: source.call.as_str().to_owned() }, places);
        found
    }

    /// The add-ons of `declared` that `commands` install, with what each writes in the fence: every folder that may open for
    /// it, and among `agreed` alone once the user agreed. Each counts for itself, as one may have come since.
    fn addons(
        &self,
        commands: &[Option<Vec<String>>],
        cwd: &Path,
        declared: &[DeclaredAddon],
        agreed: Option<&[OpenPlace]>,
    ) -> Vec<(Option<PlannedCommand>, Destination)> {
        let may_open = |place: &OpenPlace| {
            let needs = self.fence.places_for(std::slice::from_ref(place));
            needs.is_some_and(|needs| agreed.is_none_or(|agreed| needs.iter().all(|place| agreed.contains(place))))
        };
        self.managers.of_addons(commands, cwd, declared, || self.fence.profile(), may_open)
    }

    /// Those of `addons` that run in the fence, beside installations that go where `goes` says: what these write counts too.
    fn staying(&self, addons: Vec<(Option<PlannedCommand>, Destination)>, goes: &[Destination]) -> Vec<Destination> {
        // What is open now is on record.
        let were_open = [self.fence.were_open(), self.all_places(goes)].concat();
        let changeable = Changeable { writes: Some(OpenWrites::default()), were_open: &were_open };
        let (planned, addons): (Vec<_>, Vec<_>) = addons.into_iter().unzip();
        let bound = self.managers.bound(planned.into_iter().flatten().collect(), &|real| changeable.is_open(real));
        let leaving = leaving(bound, goes, changeable);
        addons.into_iter().filter(|to| !leaving.iter().any(|command| to.is_of(command))).collect()
    }

    /// The user allowed `grant` for good, as its card showed it, bound directly to the project and command
    /// carried with the decision (never matched by words against another card).
    pub fn allowed_for_good(&self, grant: &AllowedInstallGrant<'_>) {
        let Some(folder) = grant.directory else { return };
        let partitions = self.partitions(workspace_of_chat(grant.project, folder));
        for to in grant.installs {
            let command =
                grant.commands.iter().find(|resource| command_names_all_packages(resource, &to.packages)).cloned();
            let Some((needs, also)) = self.places_of(to) else { continue };
            for partition in &partitions {
                let mut install = self.install(partition, to, [&*needs, &also].concat());
                if let Some(command) = &command {
                    install = install.with_command(command.clone());
                }
                // One that is not kept has its folders asked about again.
                self.locations.change(|known| known.allow_for_good(install)).ok();
            }
        }
    }

    fn install(&self, partition: &PolicyPartition, to: &Destination, places: Vec<OpenPlace>) -> AllowedInstall {
        AllowedInstall::new(partition, &to.manager, &to.packages, places)
    }

    /// Where the rules of the account are that are kept in `workspaces`.
    fn partitions(&self, workspaces: Vec<WorkspacePartition>) -> Vec<PolicyPartition> {
        let of = |workspace| PolicyPartition { account: self.account.clone(), workspace };
        workspaces.into_iter().map(of).collect()
    }

    fn shown(&self) -> MutexGuard<'_, ShownPlaces> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The places `to` needs, and those only some packages do, `None` when one that is needed never opens.
    fn places_of(&self, to: &Destination) -> Option<(Vec<OpenPlace>, Vec<OpenPlace>)> {
        Some((self.fence.places_for(&to.writes)?, self.fence.places_for(&to.also).unwrap_or_default()))
    }

    /// Those of each of `goes`.
    fn all_places<'a>(&self, goes: impl IntoIterator<Item = &'a Destination>) -> Vec<OpenPlace> {
        let places = goes.into_iter().filter_map(|to| self.places_of(to));
        places.flat_map(|(needs, also)| [needs, also].concat()).collect()
    }

    /// Answers what the engine asks of a command of a shell, which has `writes` to write under.
    /// `chat_workspace` says the names of the project of the chat (`session_id`) that owns the tool call
    /// ([`workspace_of_chat`]).
    pub fn answer(
        &self,
        request: &PackageManagerControl,
        writes: Option<&WriteFence>,
        chat_workspace: impl Fn(&str) -> Option<Vec<WorkspacePartition>>,
    ) -> PackageManagerReply {
        match request {
            PackageManagerControl::Folders { input } => {
                PackageManagerReply::need(self.folders(input, writes, chat_workspace))
            }
            PackageManagerControl::Authorize { input } => {
                self.authorize(input, writes).unwrap_or(PackageManagerReply::UNAVAILABLE)
            }
            PackageManagerControl::Bind { execution_id, pid } if self.managers.bind(execution_id, *pid) => {
                PackageManagerReply::NOTED
            }
            PackageManagerControl::Bind { .. } => PackageManagerReply::UNAVAILABLE,
            PackageManagerControl::Finish { execution_id } => {
                let landed = self.managers.finish(execution_id);
                let by_path = |of: &&Landed| of.programs.iter().any(|(_, called)| *called == Called::ByItsPath);
                for folder in landed.iter().filter(by_path).filter_map(|of| of.folder.to_str()) {
                    // The shells of the engines find them there, also those of the engines to come.
                    self.locations.change(|known| known.find_programs_in(folder.to_owned())).ok();
                }
                PackageManagerReply::finished(landed)
            }
            PackageManagerControl::Cancel { execution_id, reason } => {
                self.managers.cancel(execution_id, *reason);
                PackageManagerReply::NOTED
            }
        }
    }

    /// The folders the commands of `asked`, which nobody sees a card for, write in and the user has not agreed to: they
    /// were shown for an earlier try or when the user allowed it for good, or are what their own settings say and the
    /// user switched the running of commands on. Nobody is asked about those of an installation that runs outside of the
    /// fence as a rule, nor of an add-on: they are open for it where it stays in there.
    fn folders(
        &self,
        asked: &PackageFoldersQuestion,
        writes: Option<&WriteFence>,
        chat_workspace: impl Fn(&str) -> Option<Vec<WorkspacePartition>>,
    ) -> Vec<String> {
        let profile = || self.fence.profile();
        let of_this_chat = |message: &String, call: &String| ToolCall {
            session: asked.session_id.clone(),
            message: message.clone(),
            call: call.clone(),
        };
        let before: Vec<_> = asked.again.iter().map(|call| of_this_chat(&call.message_id, &call.call_id)).collect();
        let tried = self.shown().of_the_tries(&before);
        let project = chat_workspace(&asked.session_id);
        let for_good = (asked.allowed_for_good && project.is_some()).then(|| self.locations.read().ok()).flatten();
        let writes = writes.map(WriteFence::open);
        let partitions = self.partitions(project.unwrap_or_else(|| vec![WorkspacePartition::UserGlobal]));
        let (mut agreed, mut closed) = (Vec::new(), Vec::new());
        let (commands, cwd) = (self.managers.words_of(&asked.commands), Path::new(&asked.cwd));
        let addons = self.addons(&commands, cwd, &declared(&self.extensions), None).into_iter().map(|(_, to)| to);
        for to in self.managers.of_commands(&asked.commands, cwd, profile).into_iter().chain(addons) {
            let Some((needs, also)) = self.places_of(&to) else { continue };
            if !is_one_closed(&needs, writes) {
                continue;
            }
            let places = [needs, also].concat();
            let is_their_own = || asked.switched_on && self.managers.is_their_own(&to, profile);
            let is_agreed = |partition: &PolicyPartition| {
                let install = self.install(partition, &to, places.clone());
                install.needs_no_question(&tried, for_good.as_ref(), is_their_own)
            };
            if to.leaves || partitions.iter().any(is_agreed) {
                agreed.extend(places);
            } else {
                // Where each really is, without what has to be made on the way there.
                let all = to.writes.iter().chain(&to.also);
                let real = all.filter_map(|place| self.fence.places_for(std::slice::from_ref(place))?.pop());
                closed.extend(real.filter(|place| is_one_closed(std::slice::from_ref(place), writes)));
            }
        }
        if !agreed.is_empty() {
            self.shown().show(of_this_chat(&asked.message_id, &asked.call_id), agreed);
        }
        folders_to_ask_about(&closed)
    }

    /// Has all that `fence` leaves open on record. It went there as it opened ([`LiveFence`]); what could not be kept
    /// then is tried again.
    fn put_on_record(&self, fence: &WriteFence) {
        let mut on_record = self.on_record.lock().unwrap_or_else(PoisonError::into_inner);
        if *on_record != Some(fence.revision) {
            let places: Vec<_> = fence.open().places().collect();
            let kept = self.locations.change(|known| known.let_write(&places));
            *on_record = kept.is_ok_and(|(_, is_kept)| is_kept).then_some(fence.revision);
        }
    }

    /// Takes on what of `asked` may run outside the fence, and opens for the rest the folders the user agreed to for
    /// this call. `None` when nobody can.
    fn authorize(
        &self,
        asked: &PackageManagerAuthorization,
        writes: Option<&WriteFence>,
    ) -> Option<PackageManagerReply> {
        if let Some(fence) = writes {
            self.put_on_record(fence);
        }
        // Nearly every command of a shell plans nothing, and nobody was asked about it.
        let (declared, mut were_open) = match asked.plan.is_empty() && asked.approved_commands.is_empty() {
            true => Default::default(),
            false => (declared(&self.extensions), self.fence.were_open()),
        };
        let writes = writes.map(WriteFence::open);
        let cwd = Path::new(&asked.cwd);
        // What the manager says now counts: it may have been told something else since the card was drawn.
        let mut goes = self.managers.of_a_shell(&asked.command, &asked.approved_commands, cwd, || self.fence.profile());
        let (session, message) = (asked.session_id.clone(), asked.message_id.clone());
        let agreed = self.shown().open_for(&ToolCall { session, message, call: asked.call_id.clone() });
        let approved: Vec<_> = asked.approved_commands.iter().cloned().map(Some).collect();
        goes.extend(self.addons(&approved, cwd, &declared, Some(&agreed)).into_iter().map(|(_, to)| to));
        let (taken, open) = loop {
            let changeable = Changeable { writes, were_open: &were_open };
            let command = ShellCommand {
                text: &asked.command,
                shell: &asked.shell,
                cwd,
                approved: &asked.approved_commands,
                declared: &declared,
                is_open: &|real| changeable.is_open(real),
            };
            let taken = leaving(self.managers.taken(&command, asked.plan.clone()), &goes, changeable);
            let stays = goes.iter().filter(|to| !taken.iter().any(|command| to.is_of(command)));
            let places = stays.filter_map(|to| self.places_of(to)).map(|(needs, also)| [needs, also].concat());
            let open: Vec<_> = places.flat_map(|places| opened_for_run(places, &agreed, writes)).collect();
            // What the rest of this very command may write counts too, and can keep one more in there.
            let new: Vec<_> = open.iter().filter(|place| !were_open.contains(place)).cloned().collect();
            if taken.is_empty() || new.is_empty() {
                break (taken, open);
            }
            were_open.extend(new);
        };
        // Nothing opens for a line that nobody takes on.
        let lease = self.managers.authorize(taken, goes).ok()?;
        let fence = (!open.is_empty()).then(|| self.fence.opened_for(&open)).flatten();
        PackageManagerReply::leased(lease, fence).ok()
    }

    /// Ends what runs outside the fence. Nothing new is started for it.
    pub fn close(&self) {
        self.managers.close(PackageStop::EngineDisconnected);
    }

    pub fn have_ended(&self, within: Duration) -> EndState {
        self.managers.has_ended(within)
    }
}

/// Those of `commands`, each of which starts with nothing of a fence, that run outside of it: what one loads of where it
/// `goes` is nobody's in there either.
fn leaving(commands: Vec<PlannedCommand>, goes: &[Destination], changeable: Changeable<'_>) -> Vec<PlannedCommand> {
    let leaves = |command: &PlannedCommand| match goes.iter().find(|to| to.is_of(command)) {
        Some(to) => changeable.lets_out(to.leaves, to.loads.as_deref()),
        // Where nobody can say where an installation goes, nobody can say what it loads.
        None => command.kind != PlannedKind::Install || command.puts_on_the_path(),
    };
    commands.into_iter().filter(leaves).collect()
}

/// The add-ons of the installed extensions that count for the engine. None when it cannot be told: their commands stay in
/// the fence.
fn declared(extensions: &ExtensionRuntimeSnapshotStore) -> Vec<DeclaredAddon> {
    let installed = read_published(extensions.path()).unwrap_or_default();
    declared_addons(installed.packages.iter().flat_map(|package| package.live("mcp")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use codepuppy_contracts::entities::{
        AccountEpoch, ApprovalRequestId, EngineGeneration, EpochFence, MessageId, ProjectId, SessionId,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, LayoutKey};
    use codepuppy_engine::ApprovalSource;
    use codepuppy_engine::managed::RevisionDelivery;
    use codepuppy_platform::package_managers::{HomebrewInstallation, PackageManagerSetup, PackageManagers, Work};
    use codepuppy_storage::relative_path;
    use serde_json::{Value, json};

    use super::*;
    use crate::composition::PlatformWriteHardening;
    use crate::composition::engine::DirectoryOpened;
    use crate::composition::terminals::tests::sh;

    #[test]
    fn install_allowed_for_project_a_never_stores_for_project_b_with_same_words() {
        let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let make = "cd \"$1\" && cd \"$(mktemp -d ./cp-pkg-scope.XXXXXX)\" && mkdir -p home data proj_a/.hg proj_b/.hg prefix_a prefix_b && printf 'eng_a' > proj_a/.hg/opencode && printf 'eng_b' > proj_b/.hg/opencode && pwd -P";
        let base = PathBuf::from(sh(make, &beside).trim_end());
        assert!(base.is_absolute() && base != beside);
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                sh("rm -rf \"$1\"", &self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let [home, data, proj_a, proj_b, prefix_a, prefix_b] =
            ["home", "data", "proj_a", "proj_b", "prefix_a", "prefix_b"].map(|n| base.join(n));
        let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(data).unwrap(),
        })
        .unwrap();
        let managers = PackageManagers::default()
            .open(PackageManagerSetup {
                helper: PathBuf::from("/usr/bin/true"),
                port: 0,
                installations: Vec::new(),
                variables: Default::default(),
                own_variables: Default::default(),
                user_proxy: || Ok(None),
                addons: Arc::new(|| None),
            })
            .unwrap();
        let extensions = ExtensionRuntimeSnapshotStore::new(&layout, Arc::new(PlatformWriteHardening));
        let ws_a = CanonicalDirectory::new(proj_a.to_string_lossy().into_owned()).unwrap();
        let fence = Arc::new(LiveFence::for_test(layout.clone(), home, ws_a));
        let packages = PackageCommands::new(managers, extensions, fence, (layout, AccountPartition::Anonymous));

        let words = vec!["yarn".into(), "global".into(), "add".into(), "cp-yarn".into()];
        let dest = |prefix: &Path| Destination {
            work: Work::Installs,
            manager: "yarn".into(),
            words: words.clone(),
            packages: vec!["cp-yarn".into()],
            folders: vec![prefix.to_path_buf()],
            programs: vec![prefix.to_path_buf()],
            writes: vec![OpenPlace::Folder(prefix.to_string_lossy().into_owned())],
            also: Vec::new(),
            is_theirs: true,
            leaves: false,
            loads: Some(Vec::new()),
        };
        let dest_a = dest(&prefix_a);
        let dest_b = dest(&prefix_b);
        let dir_a = CanonicalDirectory::new(proj_a.to_string_lossy().into_owned()).unwrap();
        let dir_b = CanonicalDirectory::new(proj_b.to_string_lossy().into_owned()).unwrap();
        let commands = [String::from("yarn global add cp-yarn")];

        // Even when both Project A and Project B have open cards for the exact same command words,
        // pressing "always allow" on Project A carries Project A's own directory/command (no search by words).
        let grant_a = AllowedInstallGrant {
            project: None,
            directory: Some(&dir_a),
            commands: &commands,
            installs: std::slice::from_ref(&dest_a),
        };
        packages.allowed_for_good(&grant_a);
        let _unused_b = (&dir_b, &dest_b);

        let part_a = PolicyPartition {
            account: AccountPartition::Anonymous,
            workspace: WorkspacePartition::Project { project_id: ProjectId::new("eng_a").unwrap() },
        };
        let part_b = PolicyPartition {
            account: AccountPartition::Anonymous,
            workspace: WorkspacePartition::Project { project_id: ProjectId::new("eng_b").unwrap() },
        };
        let install_a = AllowedInstall::new(
            &part_a,
            "yarn",
            &[String::from("cp-yarn")],
            vec![OpenPlace::Folder(prefix_a.to_string_lossy().into_owned())],
        );
        let install_b_leak = AllowedInstall::new(
            &part_b,
            "yarn",
            &[String::from("cp-yarn")],
            vec![OpenPlace::Folder(prefix_a.to_string_lossy().into_owned())],
        );
        let kept = packages.locations.read().unwrap();
        assert!(kept.is_allowed_for_good(&install_a), "project A's allowed install must be stored for project A");
        assert!(
            !kept.is_allowed_for_good(&install_b_leak),
            "project A's allowed install must NOT be stored for project B"
        );
        // Revoking by Project A's command removes Project A's install (proves command was carried too).
        let mut after_revoke = kept;
        after_revoke.take_back_install(std::slice::from_ref(&part_a), "yarn global add cp-yarn");
        assert!(!after_revoke.is_allowed_for_good(&install_a), "carried command must match on revoke");

        // Item 2: approving both `foo` and `foo-cli` in Project A and revoking only `foo-cli` must leave `foo` intact.
        let dest_pkg = |pkg: &str| Destination {
            work: Work::Installs,
            manager: "yarn".into(),
            words: vec!["yarn".into(), "global".into(), "add".into(), pkg.into()],
            packages: vec![pkg.into()],
            folders: vec![prefix_a.to_path_buf()],
            programs: vec![prefix_a.to_path_buf()],
            writes: vec![OpenPlace::Folder(prefix_a.to_string_lossy().into_owned())],
            also: Vec::new(),
            is_theirs: true,
            leaves: false,
            loads: Some(Vec::new()),
        };
        let (cmd_foo, cmd_foo_cli) = ([String::from("yarn global add foo")], [String::from("yarn global add foo-cli")]);
        let (dest_foo, dest_foo_cli) = (dest_pkg("foo"), dest_pkg("foo-cli"));
        packages.allowed_for_good(&AllowedInstallGrant {
            project: None,
            directory: Some(&dir_a),
            commands: &cmd_foo,
            installs: std::slice::from_ref(&dest_foo),
        });
        packages.allowed_for_good(&AllowedInstallGrant {
            project: None,
            directory: Some(&dir_a),
            commands: &cmd_foo_cli,
            installs: std::slice::from_ref(&dest_foo_cli),
        });
        let install_foo = AllowedInstall::new(
            &part_a,
            "yarn",
            &[String::from("foo")],
            vec![OpenPlace::Folder(prefix_a.to_string_lossy().into_owned())],
        );
        let install_foo_cli = AllowedInstall::new(
            &part_a,
            "yarn",
            &[String::from("foo-cli")],
            vec![OpenPlace::Folder(prefix_a.to_string_lossy().into_owned())],
        );
        let mut both_kept = packages.locations.read().unwrap();
        assert!(both_kept.is_allowed_for_good(&install_foo) && both_kept.is_allowed_for_good(&install_foo_cli));
        both_kept.take_back_install(std::slice::from_ref(&part_a), "yarn global add foo-cli");
        assert!(!both_kept.is_allowed_for_good(&install_foo_cli), "foo-cli must be revoked");
        assert!(both_kept.is_allowed_for_good(&install_foo), "revoking foo-cli must NOT delete foo");

        // A grant carrying neither project nor directory stores nothing.
        let orphan = AllowedInstallGrant {
            project: None,
            directory: None,
            commands: &commands,
            installs: std::slice::from_ref(&dest_b),
        };
        packages.allowed_for_good(&orphan);
        assert!(
            !packages.locations.read().unwrap().is_allowed_for_good(&AllowedInstall::new(
                &part_b,
                "yarn",
                &[String::from("cp-yarn")],
                vec![OpenPlace::Folder(prefix_b.to_string_lossy().into_owned())],
            )),
            "grant without project or directory must not be stored"
        );
    }

    /// The shells of an engine around an empty data root, with a package manager whose `cargo` says nothing and a helper
    /// that is signed as the one of the application is.
    struct Bench {
        base: PathBuf,
        packages: PackageCommands,
    }

    impl Bench {
        /// `make` makes the folders of the case in its base; the engine was started for the one called `workspace`.
        fn with(make: &str, workspace: &str) -> Self {
            let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
            let own = "mkdir -p bin home data prefix_a/bin prefix_b/bin && printf '#!/bin/sh\\nexit 0\\n' > bin/cargo && chmod +x bin/cargo &&
                cp /usr/bin/true helper && codesign --force --sign - --identifier app.codepuppy.package-manager --options runtime helper 2>/dev/null";
            let make = format!("cd \"$1\" && cd \"$(mktemp -d ./cp-pkg-chat.XXXXXX)\" && {own} && {make} && pwd -P");
            let base = PathBuf::from(sh(&make, &beside).trim_end());
            assert!(base.is_absolute() && base != beside);
            Self { packages: Self::engine(&base, workspace), base }
        }

        /// The shells of an engine started for the folder called `workspace`, with the Homebrew in `brew` when there is one.
        fn engine(base: &Path, workspace: &str) -> PackageCommands {
            let [bin, home, data] = ["bin", "home", "data"].map(|name| base.join(name));
            let root = DataRoot::new(data).unwrap();
            let layout =
                codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root }).unwrap();
            let variables = [("HOME", &home), ("PATH", &bin)];
            let managers = PackageManagers::default()
                .open(PackageManagerSetup {
                    helper: base.join("helper"),
                    port: 0,
                    installations: HomebrewInstallation::read(&base.join("brew")).into_iter().collect(),
                    variables: variables.map(|(name, folder)| (name.into(), folder.into())).into_iter().collect(),
                    own_variables: variables.map(|(name, folder)| (name.into(), folder.into())).into_iter().collect(),
                    user_proxy: || Ok(None),
                    addons: Arc::new(|| None),
                })
                .unwrap();
            let extensions = ExtensionRuntimeSnapshotStore::new(&layout, Arc::new(PlatformWriteHardening));
            let fence = Arc::new(LiveFence::for_test(layout.clone(), home, directory(&base.join(workspace))));
            PackageCommands::new(managers, extensions, fence, (layout, AccountPartition::Anonymous))
        }

        fn at(&self, name: &str) -> String {
            self.base.join(name).display().to_string()
        }

        /// Puts `text`, which has no single quote in it, into the file at `path`.
        fn put(path: &Path, text: &str) {
            sh(&format!("mkdir -p \"$(dirname \"$1\")\" && printf '%s' '{text}' >\"$1\""), path);
        }

        /// The fence of an engine that has the folders `open` open and nothing else.
        fn writes(&self, open: &[&str]) -> WriteFence {
            let writable = open.iter().map(|name| directory(&self.base.join(name))).collect();
            WriteFence { writable, ..WriteFence::default() }
        }

        /// Whether it is on record that the place called `name` was open once.
        fn is_on_record(&self, name: &str) -> bool {
            let known = self.packages.locations.read().unwrap();
            known.were_open().iter().any(|place| place.path() == self.at(name))
        }

        /// What `packages` answers when a shell in the folder of the project runs `line`, with the folders `open` open. The
        /// user agreed to its last command, which has the words `last`, and it may leave the fence as one of this kind.
        fn authorizes(
            &self,
            packages: &PackageCommands,
            open: &[&str],
            line: &str,
            last: Option<(&str, &[String], usize)>,
        ) -> Value {
            let plan = last.filter(|(kind, ..)| !kind.is_empty()).map(|(kind, words, at)| {
                json!({ "nodeID": format!("node-{at}"), "kind": kind, "program": words[0], "argv": words[1..],
                    "cwd": self.at("work"), "assignments": [], "unset": [] })
            });
            let asked = json!({
                "shellID": "s", "sessionID": "ses", "messageID": "msg", "callID": "call", "command": line,
                "cwd": self.at("work"), "shell": "/bin/zsh", "fenced": true,
                "approvedCommands": last.map(|(_, words, _)| words).into_iter().collect::<Vec<_>>(),
                "plan": plan.into_iter().collect::<Vec<_>>(),
            });
            let input = Box::new(serde_json::from_value(asked).unwrap());
            let asked = PackageManagerControl::Authorize { input };
            serde_json::to_value(packages.answer(&asked, Some(&self.writes(open)), |_| None)).unwrap()
        }

        /// Publishes an extension with an add-on that `words` install, for the application `app` when it names one.
        fn declares(&self, words: &[&str], app: Option<&str>) {
            let mut setup = json!({ "addon": { "command": words } });
            if let Some(app) = app {
                setup["app"] = json!({ "name": app, "bundle": format!("{app}.app"), "brewCask": app.to_lowercase() });
            }
            let entry = json!({ "kind": "mcp", "id": "mcp:tool", "sourcePath": "opencode.json", "sourceName": "tool",
                "transport": "stdio", "command": [["x"]], "environment": {}, "setup": setup });
            let list = json!({ "v": 1, "revision": 1, "enabledSkillDirs": [], "projectTrust": [], "packages": [{
                "packageId": "own/addon", "name": "Addon", "provider": "p", "scope": "global", "packageRoot": "/r",
                "pluginData": "/d", "manifestDigest": "sha256:0", "hostCode": false, "secrets": [], "options": {},
                "secretRefs": {}, "grants": [], "entries": [{ "enabled": true, "tripped": false, "entry": entry }],
            }] });
            Bench::put(self.packages.extensions.path(), &list.to_string());
        }

        /// What the card of `commands` names, a line for each: who writes, and where in the base.
        fn card(&self, commands: &[&[&str]]) -> Vec<String> {
            let asked = EngineApproval {
                request: ApprovalRequestId::new("per").unwrap(),
                session: SessionId::new("ses").unwrap(),
                fence: EpochFence {
                    account_epoch: AccountEpoch::new(1),
                    engine_generation: EngineGeneration::new(1),
                    workspace_id: None,
                },
                directory: Ok(directory(&self.base.join("work"))),
                action: "shell".to_owned(),
                resources: commands.iter().map(|words| line_of(words)).collect(),
                save: Vec::new(),
                source: Some(ApprovalSource { message: MessageId::new("msg").unwrap(), call: "call".to_owned() }),
                metadata: Value::Null,
                message: None,
            };
            let found = self.packages.destinations(&asked, &directory(&self.base.join("work")));
            let short = |folder: &PathBuf| folder.strip_prefix(&self.base).unwrap().display().to_string();
            let named = |to: &Destination| {
                assert!(to.is_theirs, "{to:?}");
                format!("{}: {}", to.manager, to.folders.iter().map(short).collect::<Vec<_>>().join(", "))
            };
            found.iter().map(named).collect()
        }

        /// Whether a user who switched commands on is asked about a folder of `commands`.
        fn asks(&self, commands: &[&[&str]]) -> bool {
            let singles: Vec<_> = commands.iter().map(|words| line_of(words)).collect();
            let asked = json!({
                "sessionID": "ses", "messageID": "msg", "callID": "call", "commands": singles, "cwd": self.at("work"),
                "switchedOn": true,
            });
            let asked = PackageManagerControl::Folders { input: Box::new(serde_json::from_value(asked).unwrap()) };
            let asked = self.packages.answer(&asked, Some(&self.writes(&["work"])), |_| None);
            asked != PackageManagerReply::need(Vec::new())
        }

        /// Where the last of `commands` runs, which stand in one line, for a user who switched commands on.
        fn runs(&self, kind: &str, commands: &[&[&str]]) -> String {
            if self.asks(commands) { "asks".to_owned() } else { self.starts(kind, commands).0 }
        }

        /// The same once the user allowed it, and the fence it runs in when that is another than the one of its engine. What
        /// this process takes on runs outside (`an_add_on_is_installed_by_whatever_its_extension_names` and
        /// `what_pipx_installs_is_found_where_it_usually_goes` of `real_installs`); without a lease the engine runs all of it
        /// in the fence.
        fn starts(&self, kind: &str, commands: &[&[&str]]) -> (String, String) {
            let singles: Vec<_> = commands.iter().map(|words| line_of(words)).collect();
            let line = singles.join(" && ");
            let words: Vec<_> = commands.last().unwrap().iter().map(|word| (*word).to_owned()).collect();
            let at = line.len() - singles.last().unwrap().len();
            let reply = self.authorizes(&self.packages, &["work"], &line, Some((kind, words.as_slice(), at)));
            let lease = reply["result"].get("lease").unwrap_or_else(|| panic!("nobody takes it on: {reply}"));
            let fence = lease.get("fence").map(|fence| fence.as_str().unwrap().to_owned());
            if lease["nodes"] == json!([{ "nodeID": format!("node-{at}") }]) {
                return ("outside".to_owned(), fence.unwrap_or_default());
            }
            assert_eq!(lease["nodes"], json!([]));
            // The engine takes no other fence for a command nobody waits for.
            assert!(fence.is_none() || lease["awaited"] == json!(true), "{lease}");
            let runs = if fence.is_some() { "in there, its folders open" } else { "in there" };
            (runs.to_owned(), fence.unwrap_or_default())
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            sh("rm -rf \"$1\"", &self.base);
        }
    }

    fn directory(folder: &Path) -> CanonicalDirectory {
        CanonicalDirectory::new(folder.to_string_lossy().into_owned()).unwrap()
    }

    /// `words`, none of which has a single quote in it, as a shell reads them.
    fn line_of(words: &[&str]) -> String {
        let quote = |word: &&str| if word.contains([' ', '(']) { format!("'{word}'") } else { (*word).to_owned() };
        words.iter().map(quote).collect::<Vec<_>>().join(" ")
    }

    /// AC-14 (13 and 15 of the reading of 2026-12-27). What runs outside of the fence starts and loads nothing from where
    /// anything in a fence could ever have put it, whoever opened that and when, and nothing that nobody can tell of. It
    /// runs in there then, with the folders open that it writes, and nobody is asked once more.
    #[test]
    fn nothing_leaves_the_fence_that_starts_or_loads_what_a_fence_ever_let_anything_write() {
        const MAKE: &str = r#"mkdir -p work kept/bin home/.local/bin 'home/Library/Application Support' brew/bin brew/Homebrew/bin brew/Homebrew/Library/Homebrew \
            brew/Cellar/pipx/1.0/bin brew/Cellar/ruby/1.0/bin && touch brew/Homebrew/Library/Homebrew/brew.sh &&
            for program in kept/bin/tool-addon home/.local/bin/tool-addon brew/Homebrew/bin/brew brew/Cellar/pipx/1.0/bin/pipx; do
                printf '#!/bin/sh\n' >$program || exit; done &&
            printf '#!/bin/sh\ntest "$*" = "env gempath" && echo "$HOME/.gem/ruby"\n' >brew/Cellar/ruby/1.0/bin/gem &&
            printf '#!/bin/sh\necho "$HOME/Library/Application Support/pipx"\n' >bin/npm && chmod +x bin/npm kept/bin/* home/.local/bin/* brew/Homebrew/bin/brew brew/Cellar/*/1.0/bin/* &&
            ln -s ../Homebrew/bin/brew ../Cellar/pipx/1.0/bin/pipx ../Cellar/ruby/1.0/bin/gem brew/bin/"#;
        const PIPX: &[&str] = &["pipx", "install", "black"];
        let addon = |bench: &Bench, program: &str| {
            let words = [&*bench.at(program), "install"];
            bench.declares(&words, None);
            bench.runs("addon", &[&words])
        };
        let was_open = |bench: &Bench, name: &str| {
            let place = OpenPlace::Folder(bench.at(name));
            bench.packages.locations.change(|known| known.let_write(&[place])).unwrap();
        };
        let library_is = |bench: &Bench, answer: RevisionDelivery| {
            let earlier = Bench::engine(&bench.base, "work");
            let library = [directory(&bench.base.join("home/Library"))];
            earlier.fence.open(&library, &Mutex::default(), |_| answer)
        };
        let pipx = |bench: &Bench| bench.runs("install", &[PIPX]);
        let in_pipx = "home/Library/Application Support/pipx";
        type Case<'a> = (&'a str, &'a dyn Fn(&Bench) -> String, &'a str);
        let cases: &[Case<'_>] = &[
            ("nothing was ever open", &pipx, "outside"),
            ("an add-on nobody could have changed", &|bench| addon(bench, "kept/bin/tool-addon"), "outside"),
            (
                "an installation wrote in its home",
                &|bench| {
                    was_open(bench, &format!("{in_pipx}/venvs"));
                    pipx(bench)
                },
                "in there, its folders open",
            ),
            (
                "an installation wrote what its home lies in",
                &|bench| {
                    was_open(bench, "home/Library");
                    pipx(bench)
                },
                "in there, its folders open",
            ),
            (
                "an earlier engine had that for its project, and only tools for files wrote there",
                &|bench| {
                    Bench::engine(&bench.base, "home/Library");
                    pipx(bench)
                },
                "in there, its folders open",
            ),
            (
                "an earlier engine was given that on a card, and only tools for files wrote there",
                &|bench| {
                    assert_eq!(library_is(bench, RevisionDelivery::Applied), DirectoryOpened::Opened);
                    pipx(bench)
                },
                "in there, its folders open",
            ),
            (
                "the user gave an earlier engine that on a card, and it did not take it",
                &|bench| {
                    assert_eq!(library_is(bench, RevisionDelivery::Refused), DirectoryOpened::Refused);
                    pipx(bench)
                },
                "outside",
            ),
            (
                "it was open to an earlier engine that could not keep that before its next command",
                &|bench| {
                    bench.authorizes(&Bench::engine(&bench.base, "work"), &["work", "home/Library"], "ls", None);
                    pipx(bench)
                },
                "in there, its folders open",
            ),
            (
                "nobody can read what was open",
                &|bench| {
                    Bench::put(&bench.base.join("data").join(relative_path(LayoutKey::WriteLocations)), "{");
                    pipx(bench)
                },
                "in there, its folders open",
            ),
            (
                "the same line opens it",
                &|bench| bench.runs("install", &[&["npm", "i", "-g", "x"], PIPX]),
                "in there, its folders open",
            ),
            (
                "it is a file of the project",
                &|bench| bench.runs("install", &[&["pipx", "install", "./black.whl"]]),
                "in there, its folders open",
            ),
            (
                "it is told a folder nobody opened",
                &|bench| bench.runs("install", &[&["gem", "install", "-i", &bench.at("home/gems"), "black"]]),
                "outside",
            ),
            (
                "it is told a folder where an installation wrote",
                &|bench| {
                    was_open(bench, "home/gems/specifications");
                    bench.runs("install", &[&["gem", "install", "-i", &bench.at("home/gems"), "black"]])
                },
                "in there, its folders open",
            ),
            (
                "it is told the home of the user, which nobody opens",
                &|bench| bench.runs("install", &[&["gem", "install", "-i", &bench.at("home"), "black"]]),
                "outside",
            ),
            (
                "it is told the home of the user, and an installation wrote there",
                &|bench| {
                    was_open(bench, "home/gems");
                    bench.runs("install", &[&["gem", "install", "-i", &bench.at("home"), "black"]])
                },
                "in there",
            ),
            (
                "nobody can tell where it goes",
                &|bench| bench.runs("install", &[&["gem", "install", "black"]]),
                "in there",
            ),
            (
                "an add-on where an installation wrote",
                &|bench| {
                    was_open(bench, "kept");
                    addon(bench, "kept/bin/tool-addon")
                },
                "in there",
            ),
            (
                "an add-on where every fence but this one lets anybody write",
                &|bench| addon(bench, "home/.local/bin/tool-addon"),
                "in there",
            ),
        ];
        let runs = cases.iter().map(|(what, runs, _)| (*what, runs(&Bench::with(MAKE, "work"))));
        let expected = cases.iter().map(|(what, _, expected)| (*what, (*expected).to_owned()));
        assert_eq!(runs.collect::<Vec<_>>(), expected.collect::<Vec<_>>());
    }

    /// AC-14 and U-53 (the order of 2026-12-27 on add-ons). An add-on that stays in the fence runs there with the folders
    /// open that its own card names, those of its application first of all, and with no others. Nobody is asked once more,
    /// also where there is no card. The card of one that leaves says what it said.
    #[test]
    fn an_add_on_that_stays_in_the_fence_writes_the_folders_its_card_names() {
        const MAKE: &str = r#"mkdir -p work kept/bin home/npm/bin home/.config/opencode home/.ssh \
            'home/Library/Application Support/Sketchpad' 'home/Library/Application Support/Other' && for name in bin/bunx bin/pnpm bin/python3 bin/node bin/pipx \
                bin/cp-addon kept/bin/cp-addon home/npm/bin/cp-addon; do printf '#!/bin/sh\n' >$name || exit; done &&
            printf '#!/bin/sh\necho "$HOME/npm"\n' >bin/npm && chmod +x bin/* kept/bin/* home/npm/bin/*"#;
        const OPENS: &str = "in there, its folders open";
        const SKETCHPAD: &str = "home/Library/Application Support/Sketchpad";
        const PIPX: [&str; 3] = ["home/Library/Application Support/pipx", "home/.local/bin", "home/.local/share/man"];
        const NEWCOMER: &str = "home/Library/Application Support/Newcomer";
        const OTHER: &str = "home/Library/Application Support/Other";
        const LATER: &str = "home/Library/Preferences/Sketchpad";
        const KEYS: &str = "home/.ssh";
        // The other folder of pipx is open in every fence.
        const ALL: [&str; 8] = [SKETCHPAD, NEWCOMER, OTHER, LATER, KEYS, "home/npm", PIPX[0], PIPX[2]];
        /// Those of which `is_open` says so. npm has the folder of its packages open, not all of its own.
        fn open(is_open: impl Fn(&str) -> bool) -> BTreeSet<&'static str> {
            ALL.into_iter().filter(|name| is_open(name) || is_open(&format!("{name}/lib/node_modules"))).collect()
        }
        // What the line says, `@` for the base, the application the extension of its last command names, who writes
        // where, and where that one runs.
        type Case<'a> = (&'a str, &'a [&'a [&'a str]], Option<&'a str>, &'a [(&'a str, &'a [&'a str])], &'a str);
        let app = Some("Sketchpad");
        let cases: &[Case<'_>] = &[
            ("bunx", &[&["bunx", "x", "install"]], app, &[("bunx", &[SKETCHPAD])], OPENS),
            ("bunx by its path", &[&["@/bin/bunx", "x"]], app, &[("bunx", &[SKETCHPAD])], OPENS),
            ("pnpm", &[&["pnpm", "dlx", "x"]], app, &[("pnpm", &[SKETCHPAD])], OPENS),
            ("a module", &[&["python3", "-m", "x"]], app, &[("python3", &[SKETCHPAD])], OPENS),
            ("a line", &[&["node", "-e", "require(\"x\")"]], app, &[("node", &[SKETCHPAD])], OPENS),
            ("pipx", &[&["pipx", "run", "x"]], app, &[("pipx", &[PIPX[0], PIPX[1], PIPX[2], SKETCHPAD])], OPENS),
            ("pipx for nobody knows what", &[&["pipx", "run", "x"]], None, &[("pipx", &PIPX)], OPENS),
            (
                "an installation",
                &[&["npm", "i", "-g", "x"]],
                app,
                &[("npm", &["home/npm"]), ("npm", &[SKETCHPAD])],
                OPENS,
            ),
            (
                "a program the same line may bring",
                &[&["npm", "i", "-g", "x"], &["@/home/npm/bin/cp-addon"]],
                app,
                &[("npm", &["home/npm"]), ("cp-addon", &[SKETCHPAD])],
                OPENS,
            ),
            ("an application that never ran", &[&["bunx", "x"]], Some("Newcomer"), &[("bunx", &[NEWCOMER])], OPENS),
            ("nobody knows for what", &[&["bunx", "x"]], None, &[], "in there"),
            ("one that calls itself like what never opens", &[&["bunx", "x"]], Some("OpenCode"), &[], "in there"),
            // A name is a guess, and no reason to open or to name where keys are.
            ("one that calls itself like a folder of keys", &[&["bunx", "x"]], Some("SSH"), &[], "in there"),
            ("a program of nobody's", &[&["@/kept/bin/cp-addon"]], app, &[], "outside"),
            ("the same by its name", &[&["cp-addon"]], app, &[], "outside"),
            ("one of the application", &[&["uvx", "x==1.0"]], app, &[], "outside"),
        ];
        let (mut seen, mut expected) = (Vec::new(), Vec::new());
        for (what, line, app, card, runs) in cases {
            let named: Vec<_> = card.iter().map(|(who, folders)| format!("{who}: {}", folders.join(", "))).collect();
            let folders = card.iter().flat_map(|(_, folders)| folders.iter().copied());
            let folders: BTreeSet<_> = folders.filter(|folder| ALL.contains(folder)).collect();
            // The engine does not follow every command, and says nothing then of where it could run.
            for (has_card, kind) in [(true, "addon"), (false, "addon"), (true, "")] {
                let bench = Bench::with(MAKE, "work");
                let at = |word: &&str| word.replace('@', bench.base.to_str().unwrap());
                let line: Vec<Vec<_>> = line.iter().map(|words| words.iter().map(at).collect()).collect();
                let line: Vec<Vec<_>> = line.iter().map(|words| words.iter().map(String::as_str).collect()).collect();
                let line: Vec<_> = line.iter().map(Vec::as_slice).collect();
                bench.declares(line.last().unwrap(), *app);
                let said = if has_card { bench.card(&line) } else { Vec::new() };
                let asks = !has_card && bench.asks(&line);
                // One that came since is on no card.
                sh("mkdir -p \"$1\"", &bench.base.join(LATER));
                assert!(open(|name| bench.is_on_record(name)).is_empty(), "{what}: nothing runs yet");
                let (runs_now, fence) = bench.starts(kind, &line);
                let opens = open(|name| fence.contains(&format!("\"{}\"", bench.at(name))));
                // An installation to come knows it by the record alone.
                seen.push((*what, said, asks, runs_now, opens, open(|name| bench.is_on_record(name))));
                let said = if has_card { named.clone() } else { Vec::new() };
                let runs = if kind.is_empty() && *runs == "outside" { "in there" } else { runs };
                expected.push((*what, said, false, runs.to_owned(), folders.clone(), folders.clone()));
            }
        }
        assert_eq!(seen, expected);
    }

    /// AC-14. A folder is on record as open from when it may be: as its engine is asked for it, also when nobody ever hears
    /// what came of that. One that nobody opened is not, and keeps no installation in the fence.
    #[test]
    fn a_folder_is_on_record_as_open_unless_nobody_opened_it() {
        use RevisionDelivery::{Applied, NotDelivered, Refused, Unanswered};
        const MAKE: &str = r#"mkdir -p work kept/bin home/Library home/other && printf '#!/bin/sh\n' >kept/bin/cp-addon &&
            printf '#!/bin/sh\necho "$HOME/npm"\n' >bin/npm && chmod +x bin/npm kept/bin/cp-addon"#;
        const LIBRARY: &str = "home/Library";
        // No fence can name this one.
        const QUOTED: &str = "home/a\"b";
        const ALL: [&str; 4] = [LIBRARY, "home/other", "home/npm/lib/node_modules", QUOTED];
        let ask = |bench: &Bench, engine: &PackageCommands, folder: &str, answer: &dyn Fn() -> RevisionDelivery| {
            engine.fence.open(&[directory(&bench.base.join(folder))], &Mutex::default(), |_| answer());
        };
        // Engines that are asked for the same folder, one after another.
        let answered = |bench: &Bench, answers: &[RevisionDelivery]| {
            for answer in answers {
                ask(bench, &Bench::engine(&bench.base, "work"), LIBRARY, &|| {
                    assert!(bench.is_on_record(LIBRARY), "nobody would know if this were the end of it");
                    *answer
                });
            }
        };
        type Case<'a> = (&'a str, &'a dyn Fn(&Bench), &'a [&'a str]);
        let cases: &[Case<'_>] = &[
            ("its engine has it open", &|bench| answered(bench, &[Applied]), &[LIBRARY]),
            ("its engine did not say in time", &|bench| answered(bench, &[Unanswered]), &[LIBRARY]),
            ("its engine ended before it said so", &|bench| answered(bench, &[NotDelivered]), &[LIBRARY]),
            ("its engine did not take it", &|bench| answered(bench, &[Refused]), &[]),
            ("nor did the next one", &|bench| answered(bench, &[Refused, Refused]), &[]),
            ("the one before had it open", &|bench| answered(bench, &[Applied, Refused]), &[LIBRARY]),
            ("the one before may have had it open", &|bench| answered(bench, &[Unanswered, Refused]), &[LIBRARY]),
            (
                "it opened for an installation while its engine was asked",
                &|bench| {
                    ask(bench, &Bench::engine(&bench.base, "work"), LIBRARY, &|| {
                        bench.packages.fence.opened_for(&[OpenPlace::Folder(bench.at(LIBRARY))]).unwrap();
                        Refused
                    });
                },
                &[LIBRARY],
            ),
            (
                "its engine has it open, which could not be kept then, and did not take another one",
                &|bench| {
                    let engine = Bench::engine(&bench.base, "work");
                    let kept = bench.base.join("data").join(relative_path(LayoutKey::WriteLocations));
                    let kept = kept.parent().unwrap();
                    sh("chmod 500 \"$1\"", kept);
                    ask(bench, &engine, LIBRARY, &|| Applied);
                    sh("chmod 700 \"$1\"", kept);
                    assert!(!bench.is_on_record(LIBRARY));
                    ask(bench, &engine, "home/other", &|| Refused);
                },
                &[LIBRARY],
            ),
            (
                "nobody takes on the line it was to open for",
                &|bench| {
                    let words = [bench.at("kept/bin/cp-addon"), "install".to_owned()];
                    let addon = [&*words[0], &*words[1]];
                    bench.declares(&addon, None);
                    assert!(!bench.asks(&[&["npm", "i", "-g", "x"], &addon]));
                    sh("cp /usr/bin/true \"$1/helper\"", &bench.base);
                    let line = "npm i -g x && ".to_owned() + &words.join(" ");
                    let last = Some(("addon", &words[..], "npm i -g x && ".len()));
                    let reply = bench.authorizes(&bench.packages, &["work"], &line, last);
                    assert_eq!(reply, serde_json::to_value(PackageManagerReply::UNAVAILABLE).unwrap());
                },
                &[],
            ),
            (
                "no fence can be made that has it open",
                &|bench| {
                    let quoted = OpenPlace::Folder(bench.at(QUOTED));
                    assert_eq!(bench.packages.fence.opened_for(&[quoted]), None);
                },
                &[],
            ),
        ];
        let seen = cases.iter().map(|(what, happens, _)| {
            let bench = Bench::with(MAKE, "work");
            happens(&bench);
            assert!(bench.is_on_record("work"), "{what}: its engine has that open all along");
            (*what, ALL.into_iter().filter(|name| bench.is_on_record(name)).collect::<Vec<_>>())
        });
        assert_eq!(
            seen.collect::<Vec<_>>(),
            cases.iter().map(|(what, _, on)| (*what, on.to_vec())).collect::<Vec<_>>()
        );
    }

    /// Ruled 2026-12-27: "always in this project" holds for its folder, never for others, and neither ends nor widens
    /// when the engine calls the project something else. A new repository is one without a commit and a remote.
    #[test]
    fn an_install_allowed_for_good_in_a_new_repository_holds_there_after_its_first_commit_and_in_no_other() {
        let mut seen = Vec::new();
        for says_its_name in [true, false] {
            let bench = Bench::with("git init --quiet new && git init --quiet other", "new");
            let (packages, prefix) = (&bench.packages, bench.base.join("prefix_a"));
            let [new, other] = ["new", "other"].map(|name| directory(&bench.base.join(name)));
            let command = [format!("cargo install --root {} cp-new", prefix.display())];
            let new_folder = Path::new(new.as_str());
            let installs = packages.managers.of_commands(&command, new_folder, || packages.fence.profile());
            assert_eq!(installs.len(), 1);
            // As the engine that asks calls it, where that said so in time.
            let its_folder = ProjectId::new("its-folder").unwrap();
            packages.allowed_for_good(&AllowedInstallGrant {
                project: says_its_name.then_some(&its_folder),
                directory: Some(&new),
                commands: &command,
                installs: &installs,
            });
            let commit = ProjectId::new("first-commit").unwrap();
            for (place, of_chat) in [
                ("there after the first commit", workspace_of_chat(Some(&commit), &new)),
                ("in another new repository", workspace_of_chat(None, &other)),
            ] {
                let asked: PackageFoldersQuestion = serde_json::from_value(serde_json::json!({
                    "sessionID": "ses", "messageID": place, "callID": "call",
                    "commands": command, "cwd": new.as_str(), "allowedForGood": true,
                }))
                .unwrap();
                let asked = PackageManagerControl::Folders { input: Box::new(asked) };
                let reply = packages.answer(&asked, None, |_| Some(of_chat.clone()));
                seen.push((says_its_name, place, reply == PackageManagerReply::need(Vec::new())));
            }
        }
        let holds = [("there after the first commit", true), ("in another new repository", false)];
        let holds = [true, false].map(|says| holds.map(|(place, holds)| (says, place, holds)));
        assert_eq!(seen, holds.concat());
    }

    /// The extension of the engine looks a rule of this folder up by the same name (`folderNames` of
    /// `packages/ext/src/policy/index.ts`, whose own case has this one).
    #[test]
    fn a_folder_has_the_name_the_extension_knows_it_by() {
        let own = workspace_of_chat(ProjectId::new("engines").ok().as_ref(), &directory(Path::new("/repo/a")));
        let keys: Vec<_> = own.iter().map(WorkspacePartition::key).collect();
        let named = "prj_3630f4c1c0511e691471933e5af3b33fd317763b8d8dc7417aa95836228d83ab";
        assert_eq!(keys, [named, "engines"]);
    }

    #[test]
    fn install_grant_belongs_to_chat_project_never_command_workdir() {
        let bench = Bench::with(
            "mkdir -p proj_a/.hg proj_b/.hg no_repo/sub && printf 'eng_a' > proj_a/.hg/opencode && printf 'eng_b' > proj_b/.hg/opencode",
            "proj_a",
        );
        let packages = &bench.packages;
        let [proj_a, proj_b, no_repo, prefix_a, prefix_b] =
            ["proj_a", "proj_b", "no_repo", "prefix_a", "prefix_b"].map(|n| bench.base.join(n));
        let sub = no_repo.join("sub");

        let cmd_b = format!("cargo install --root {} cp-in-b", prefix_b.display());
        let found_b = packages.managers.of_commands(std::slice::from_ref(&cmd_b), &proj_b, || packages.fence.profile());
        assert_eq!(found_b.len(), 1);
        let dir_b = CanonicalDirectory::new(proj_b.to_string_lossy().into_owned()).unwrap();
        packages.allowed_for_good(&AllowedInstallGrant {
            project: None,
            directory: Some(&dir_b),
            commands: std::slice::from_ref(&cmd_b),
            installs: &found_b,
        });

        let dir_a = CanonicalDirectory::new(proj_a.to_string_lossy().into_owned()).unwrap();
        let dir_no_repo = CanonicalDirectory::new(no_repo.to_string_lossy().into_owned()).unwrap();
        let chat_workspace = |session: &str| match session {
            "ses_a" => Some(workspace_of_chat(None, &dir_a)),
            "ses_no_repo" => Some(workspace_of_chat(None, &dir_no_repo)),
            _ => None,
        };

        // 1) Chat of Project A runs command with `workdir = proj_b`: must NOT inherit Project B's grant!
        let ask_from_a_in_b: PackageFoldersQuestion = serde_json::from_value(serde_json::json!({
            "sessionID": "ses_a",
            "messageID": "msg_1",
            "callID": "call_1",
            "commands": [cmd_b],
            "cwd": proj_b.to_string_lossy(),
            "allowedForGood": true,
        }))
        .unwrap();
        assert_eq!(
            packages.answer(&PackageManagerControl::Folders { input: Box::new(ask_from_a_in_b) }, None, chat_workspace),
            PackageManagerReply::need(vec![prefix_b.to_string_lossy().into_owned()]),
            "chat of project A working in folder of project B must never take project B's grant"
        );

        // 2) Chat of non-repository project `no_repo` approves install, then runs in subfolder `no_repo/sub`: must NOT ask again!
        let cmd_sub = format!("cargo install --root {} cp-no-repo", prefix_a.display());
        let found_sub =
            packages.managers.of_commands(std::slice::from_ref(&cmd_sub), &no_repo, || packages.fence.profile());
        packages.allowed_for_good(&AllowedInstallGrant {
            project: None,
            directory: Some(&dir_no_repo),
            commands: std::slice::from_ref(&cmd_sub),
            installs: &found_sub,
        });
        let ask_in_subfolder: PackageFoldersQuestion = serde_json::from_value(serde_json::json!({
            "sessionID": "ses_no_repo",
            "messageID": "msg_2",
            "callID": "call_2",
            "commands": [cmd_sub],
            "cwd": sub.to_string_lossy(),
            "allowedForGood": true,
        }))
        .unwrap();
        assert_eq!(
            packages.answer(
                &PackageManagerControl::Folders { input: Box::new(ask_in_subfolder) },
                None,
                chat_workspace
            ),
            PackageManagerReply::need(Vec::new()),
            "non-repo chat running in a sub-folder must still match its chat's permanent grant"
        );
    }
}
