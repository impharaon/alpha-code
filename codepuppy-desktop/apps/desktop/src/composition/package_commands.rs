//! The package managers of the shells of one engine: where an installation goes, which its card names; which command
//! runs outside the fence; and which one runs in the fence with the folder open that the card named. What decides that is
//! in `codepuppy_permissions::installs`.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId};
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_engine::EngineApproval;
use codepuppy_engine::sidecar_wire::{
    PackageFoldersQuestion, PackageManagerAuthorization, PackageManagerControl, PackageManagerReply,
};
use codepuppy_permissions::free_writes::{OpenPlace, OpenWrites};
use codepuppy_permissions::installs::{
    AllowedInstall, Changeable, ShownPlaces, ToolCall, declared_commands, folders_to_ask_about, is_one_closed,
    opened_for_run,
};
use codepuppy_permissions::rules::{AccountPartition, PolicyPartition, WorkspacePartition};
use codepuppy_platform::package_managers::{
    Called, Destination, EnginePackageManagers, Landed, PackageStop, ShellCommand,
};
use codepuppy_storage::runtime_snapshot::read_published;
use codepuppy_storage::{ExtensionRuntimeSnapshotStore, WriteLocationsStore};

use super::engine::AllowedInstallGrant;
use super::free_places::locations;
use super::managed_engine::LiveFence;
use crate::application::approval_desk::WriteFence;

/// What the shells of one engine install, and what that is judged by.
pub(super) struct PackageCommands {
    managers: EnginePackageManagers,
    extensions: ExtensionRuntimeSnapshotStore,
    fence: Arc<LiveFence>,
    locations: WriteLocationsStore,
    /// Whose rules the engine goes by.
    account: AccountPartition,
    shown: Mutex<ShownPlaces>,
}

/// The engine's project partition for `cwd` (matching `partitions_of` in `capability-rules.json`).
fn workspace_of(cwd: &Path) -> WorkspacePartition {
    CanonicalDirectory::new(cwd.to_string_lossy().into_owned())
        .ok()
        .and_then(|dir| codepuppy_engine::project_of(&dir))
        .map_or(WorkspacePartition::UserGlobal, |project_id| WorkspacePartition::Project { project_id })
}

/// The project partition of a chat session: the engine's explicit project id when present, otherwise
/// [`workspace_of`] on the chat session's own directory (never the shell command's `workdir`).
pub(super) fn workspace_of_chat(project: Option<&ProjectId>, chat_dir: &CanonicalDirectory) -> WorkspacePartition {
    match project {
        Some(project_id) => WorkspacePartition::Project { project_id: project_id.clone() },
        None => workspace_of(Path::new(chat_dir.as_str())),
    }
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
        Self { managers, extensions, fence, locations: locations(&layout), account, shown: Mutex::default() }
    }

    /// Where the installations and changes `asked` is about go when a shell runs them in `cwd`, for its card. The manager
    /// is asked, so it takes a while.
    pub fn destinations(&self, asked: &EngineApproval, cwd: &CanonicalDirectory) -> Vec<Destination> {
        let Some(source) = asked.source.as_ref().filter(|_| asked.is_of_a_shell()) else { return Vec::new() };
        let found = self.managers.of_commands(&asked.resources, Path::new(cwd.as_str()), || self.fence.profile());
        let places = found.iter().filter_map(|to| self.places_of(to)).flat_map(|(needs, also)| [needs, also].concat());
        let (session, message) = (asked.session.as_str().to_owned(), source.message.as_str().to_owned());
        self.shown().show(ToolCall { session, message, call: source.call.as_str().to_owned() }, places.collect());
        found
    }

    /// The user allowed `grant` for good, as its card showed it, bound directly to the project and command
    /// carried with the decision (never matched by words against another card).
    pub fn allowed_for_good(&self, grant: &AllowedInstallGrant<'_>) {
        let workspace = match (grant.project, grant.directory) {
            (Some(project_id), _) => WorkspacePartition::Project { project_id: project_id.clone() },
            (None, Some(directory)) => workspace_of_chat(None, directory),
            (None, None) => return,
        };
        let partition = PolicyPartition { account: self.account.clone(), workspace };
        for to in grant.installs {
            let command =
                grant.commands.iter().find(|resource| command_names_all_packages(resource, &to.packages)).cloned();
            if let Some((needs, also)) = self.places_of(to) {
                let mut install = self.install(&partition, to, [needs, also].concat());
                if let Some(command) = command {
                    install = install.with_command(command);
                }
                // One that is not kept has its folders asked about again.
                self.locations.change(|known| known.allow_for_good(install)).ok();
            }
        }
    }

    fn install(&self, partition: &PolicyPartition, to: &Destination, places: Vec<OpenPlace>) -> AllowedInstall {
        AllowedInstall::new(partition, to.manager, &to.packages, places)
    }

    fn shown(&self) -> MutexGuard<'_, ShownPlaces> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The places `to` needs, and those only some packages do, `None` when one that is needed never opens.
    fn places_of(&self, to: &Destination) -> Option<(Vec<OpenPlace>, Vec<OpenPlace>)> {
        Some((self.fence.places_for(&to.writes)?, self.fence.places_for(&to.also).unwrap_or_default()))
    }

    /// Answers what the engine asks of a command of a shell, which has `writes` to write under.
    /// `chat_workspace` resolves the project partition of the chat (`session_id`) that owns the tool call.
    pub fn answer(
        &self,
        request: &PackageManagerControl,
        writes: Option<&WriteFence>,
        chat_workspace: impl Fn(&str) -> Option<WorkspacePartition>,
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
    /// user switched the running of commands on.
    fn folders(
        &self,
        asked: &PackageFoldersQuestion,
        writes: Option<&WriteFence>,
        chat_workspace: impl Fn(&str) -> Option<WorkspacePartition>,
    ) -> Vec<String> {
        let profile = || self.fence.profile();
        let of_this_chat = |message: &String, call: &String| ToolCall {
            session: asked.session_id.clone(),
            message: message.clone(),
            call: call.clone(),
        };
        let before: Vec<_> = asked.again.iter().map(|call| of_this_chat(&call.message_id, &call.call_id)).collect();
        let tried = self.shown().of_the_tries(&before);
        let chat_partition = chat_workspace(&asked.session_id)
            .map(|workspace| PolicyPartition { account: self.account.clone(), workspace });
        let for_good =
            (asked.allowed_for_good && chat_partition.is_some()).then(|| self.locations.read().ok()).flatten();
        let writes = writes.map(WriteFence::open);
        let partition = chat_partition.unwrap_or_else(|| PolicyPartition {
            account: self.account.clone(),
            workspace: WorkspacePartition::UserGlobal,
        });
        let (mut agreed, mut closed) = (Vec::new(), Vec::new());
        for to in self.managers.of_commands(&asked.commands, Path::new(&asked.cwd), profile) {
            let Some((needs, also)) = self.places_of(&to) else { continue };
            if !is_one_closed(&needs, writes) || self.leaves(&to, writes) {
                continue;
            }
            let places = [needs, also].concat();
            let is_their_own = || asked.switched_on && self.managers.is_their_own(&to, profile);
            if self.install(&partition, &to, places.clone()).needs_no_question(&tried, for_good.as_ref(), is_their_own)
            {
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

    /// Whether `to` runs outside of the fence, which leaves `writes` open.
    fn leaves(&self, to: &Destination, writes: Option<OpenWrites<'_>>) -> bool {
        let first = to.writes.get(..1).and_then(|first| self.fence.places_for(first)?.pop());
        Changeable { writes, were_open: &self.fence.were_open() }.lets_out(to.leaves, first.as_ref())
    }

    /// Takes on what of `asked` may run outside the fence, and opens for the rest the folders the user agreed to for
    /// this call. `None` when nobody can.
    fn authorize(
        &self,
        asked: &PackageManagerAuthorization,
        writes: Option<&WriteFence>,
    ) -> Option<PackageManagerReply> {
        // Nearly every command of a shell plans nothing.
        let (declared, were_open) = match asked.plan.is_empty() {
            true => Default::default(),
            false => (declared(&self.extensions), self.fence.were_open()),
        };
        let writes = writes.map(WriteFence::open);
        let cwd = Path::new(&asked.cwd);
        let command = ShellCommand {
            text: &asked.command,
            shell: &asked.shell,
            cwd,
            approved: &asked.approved_commands,
            declared: &declared,
            is_open: &|real| Changeable { writes, were_open: &were_open }.is_program(real),
        };
        let mut taken = self.managers.taken(&command, asked.plan.clone());
        // What the manager says now counts: it may have been told something else since the card was drawn.
        let goes = self.managers.of_a_shell(&asked.command, &asked.approved_commands, cwd, || self.fence.profile());
        taken.retain(|command| goes.iter().find(|to| to.is_of(command)).is_none_or(|to| self.leaves(to, writes)));
        let (session, message) = (asked.session_id.clone(), asked.message_id.clone());
        let agreed = self.shown().open_for(&ToolCall { session, message, call: asked.call_id.clone() });
        let stays = goes.iter().filter(|to| !taken.iter().any(|command| to.is_of(command)));
        let places = stays.filter_map(|to| self.places_of(to)).map(|(needs, also)| [needs, also].concat());
        let open: Vec<_> = places.flat_map(|places| opened_for_run(places, &agreed, writes)).collect();
        let fence = (!open.is_empty()).then(|| self.fence.opened_for(&open)).flatten();
        PackageManagerReply::leased(self.managers.authorize(taken, goes).ok()?, fence).ok()
    }

    /// Ends what runs outside the fence. Nothing new is started for it.
    pub fn close(&self) {
        self.managers.close(PackageStop::EngineDisconnected);
    }

    pub fn have_ended(&self, within: Duration) -> bool {
        self.managers.has_ended(within)
    }
}

/// The commands the installed extensions declare that count for the engine. None when it cannot be told: they stay in
/// the fence.
fn declared(extensions: &ExtensionRuntimeSnapshotStore) -> Vec<Vec<String>> {
    let installed = read_published(extensions.path()).unwrap_or_default();
    declared_commands(installed.packages.iter().flat_map(|package| package.live("mcp")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;

    use codepuppy_contracts::entities::ProjectId;
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_platform::package_managers::{PackageManagerSetup, PackageManagers, Work};

    use super::*;
    use crate::composition::PlatformWriteHardening;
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
                user_proxy: || None,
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
            manager: "yarn",
            words: words.clone(),
            packages: vec!["cp-yarn".into()],
            folders: vec![prefix.to_path_buf()],
            programs: vec![prefix.to_path_buf()],
            writes: vec![OpenPlace::Folder(prefix.to_string_lossy().into_owned())],
            also: Vec::new(),
            is_theirs: true,
            leaves: false,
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
            manager: "yarn",
            words: vec!["yarn".into(), "global".into(), "add".into(), pkg.into()],
            packages: vec![pkg.into()],
            folders: vec![prefix_a.to_path_buf()],
            programs: vec![prefix_a.to_path_buf()],
            writes: vec![OpenPlace::Folder(prefix_a.to_string_lossy().into_owned())],
            also: Vec::new(),
            is_theirs: true,
            leaves: false,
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

    #[test]
    fn install_grant_belongs_to_chat_project_never_command_workdir() {
        use std::ffi::OsString;

        let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let make = "cd \"$1\" && cd \"$(mktemp -d ./cp-pkg-chat.XXXXXX)\" && mkdir -p bin home data proj_a/.hg proj_b/.hg no_repo/sub prefix_a/bin prefix_b/bin && printf '#!/bin/sh\\nexit 0\\n' > bin/cargo && chmod +x bin/cargo && printf 'eng_a' > proj_a/.hg/opencode && printf 'eng_b' > proj_b/.hg/opencode && pwd -P";
        let base = PathBuf::from(sh(make, &beside).trim_end());
        assert!(base.is_absolute() && base != beside);
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                sh("rm -rf \"$1\"", &self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let [bin, home, data, proj_a, proj_b, no_repo, prefix_a, prefix_b] =
            ["bin", "home", "data", "proj_a", "proj_b", "no_repo", "prefix_a", "prefix_b"].map(|n| base.join(n));
        let sub = no_repo.join("sub");
        let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout {
            channel: BuildChannel::Dev,
            root: DataRoot::new(data).unwrap(),
        })
        .unwrap();
        let vars = [
            (OsString::from("HOME"), home.as_os_str().to_os_string()),
            (OsString::from("PATH"), bin.as_os_str().to_os_string()),
        ]
        .into_iter()
        .collect();
        let managers = PackageManagers::default()
            .open(PackageManagerSetup {
                helper: PathBuf::from("/usr/bin/true"),
                port: 0,
                installations: Vec::new(),
                variables: vars,
                own_variables: Default::default(),
                user_proxy: || None,
                addons: Arc::new(|| None),
            })
            .unwrap();
        let extensions = ExtensionRuntimeSnapshotStore::new(&layout, Arc::new(PlatformWriteHardening));
        let ws_a = CanonicalDirectory::new(proj_a.to_string_lossy().into_owned()).unwrap();
        let fence = Arc::new(LiveFence::for_test(layout.clone(), home, ws_a));
        let packages = PackageCommands::new(managers, extensions, fence, (layout, AccountPartition::Anonymous));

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
