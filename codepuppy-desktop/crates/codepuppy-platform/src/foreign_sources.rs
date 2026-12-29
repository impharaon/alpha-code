//! Read-only filesystem and environment adapter for discovering Claude Code and Codex setups
//! (U-37). All place discovery, parsing, secret separation, conflict settlement, and batch rules
//! live in `codepuppy_extensions::{foreign, foreign_import}`; this module only reads OS paths and
//! user environment variables.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_extensions::conversion::local::{LOCAL_SKILL_MAX_BYTES, LOCAL_SKILL_MAX_ENTRIES, LocalFile};
use codepuppy_extensions::foreign::folders::InnerFolder;
use codepuppy_extensions::foreign::{ExistingEntry, FileContent, UnimportableReason, Unread};
use codepuppy_extensions::foreign_import::{ForeignScanSource, ScannedPlaces, scan_places};
use codepuppy_extensions::sources::SourcePorts;
use codepuppy_preview::PreviewReadError;
use codepuppy_workspace::TreeRowKind;

use crate::data_root::user_home;
use crate::filesystem::{FolderFiles, list_tree_with_limits, read_folder, read_named_file};
use crate::fs_identity::directory_identity;
use crate::login_shell::user_variable;

/// Where foreign tool configurations and user environment variables are read from.
#[derive(Clone, Default)]
pub struct ForeignSourceEnv {
    kind: ForeignSourceEnvKind,
}

#[derive(Clone, Default)]
enum ForeignSourceEnvKind {
    #[default]
    System,
    Isolated {
        home: PathBuf,
        vars: BTreeMap<String, String>,
    },
}

impl fmt::Debug for ForeignSourceEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ForeignSourceEnvKind::System => f.write_str("ForeignSourceEnv::System"),
            ForeignSourceEnvKind::Isolated { home, vars } => {
                let keys: Vec<&str> = vars.keys().map(String::as_str).collect();
                f.debug_struct("ForeignSourceEnv::Isolated").field("home", home).field("var_keys", &keys).finish()
            }
        }
    }
}

impl ForeignSourceEnv {
    /// Reads the running user's home (`CFFIXED_USER_HOME` then `user_home()`) and login-shell env.
    pub const fn system() -> Self {
        Self { kind: ForeignSourceEnvKind::System }
    }

    /// Reads exclusively from an isolated temporary home and explicit env map (never real `~`).
    pub const fn isolated(home: PathBuf, vars: BTreeMap<String, String>) -> Self {
        Self { kind: ForeignSourceEnvKind::Isolated { home, vars } }
    }

    fn home(&self) -> Option<PathBuf> {
        match &self.kind {
            ForeignSourceEnvKind::System => resolve_home(std::env::var_os("CFFIXED_USER_HOME"), || user_home().ok()),
            ForeignSourceEnvKind::Isolated { home, .. } => Some(home.clone()),
        }
    }

    /// Scans every place named by `codepuppy_extensions::foreign::places` for this environment and
    /// optional open `project_dir`, canonicalizing `project_dir` so per-project keys match symlinks. Plugins are read by
    /// `ports`.
    pub fn scan(
        &self,
        project_dir: Option<&CanonicalDirectory>,
        existing: Vec<ExistingEntry>,
        ports: &dyn SourcePorts,
    ) -> ScannedPlaces {
        let home = self.home();
        let project_path = project_dir.map(|dir| PathBuf::from(dir.as_str()));
        let open_project = project_dir.map(|dir| {
            directory_identity(Path::new(dir.as_str()))
                .map(|id| id.canonical.to_string_lossy().into_owned())
                .unwrap_or_else(|_| dir.as_str().to_owned())
        });
        scan_places(self, ports, home.as_deref(), project_path.as_deref(), open_project, existing)
    }
}

impl ForeignScanSource for ForeignSourceEnv {
    fn read_file(&self, path: &Path, max_bytes: usize) -> Option<(PathBuf, FileContent)> {
        match read_named_file(path, max_bytes as u64) {
            Ok((real, bytes)) => Some((real, FileContent::Bytes(bytes))),
            Err(PreviewReadError::TooLarge) => {
                Some((path.to_path_buf(), FileContent::TooLarge { bytes: max_bytes.saturating_add(1) }))
            }
            Err(PreviewReadError::NoPermission | PreviewReadError::Io) => {
                // What the system said last counts: a try that comes out well was only refused for a moment.
                let why = unread(std::fs::File::open(path).err());
                why.map(|why| (path.to_path_buf(), FileContent::Unread(why)))
            }
            // What is there is not a file this could be about.
            Err(PreviewReadError::NotFound | PreviewReadError::NotAFile | PreviewReadError::NotContained) => None,
        }
    }

    fn read_dir(
        &self,
        root: &Path,
        extension: &str,
        max_depth: usize,
        max_bytes: usize,
    ) -> Vec<(PathBuf, String, FileContent)> {
        // One entry stands for the files of a folder that could not be listed.
        let unlisted = |folder: &Path, relative: &str| {
            let why = unread(std::fs::read_dir(folder).err())?;
            Some((folder.to_path_buf(), relative.to_owned(), FileContent::Unread(why)))
        };
        let Ok(identity) = directory_identity(root) else { return unlisted(root, "").into_iter().collect() };
        let Ok(root_dir) = CanonicalDirectory::new(identity.canonical.to_string_lossy()) else { return Vec::new() };
        let mut expanded = BTreeSet::new();
        let mut limits = BTreeMap::from([(String::new(), usize::MAX)]);
        let rows = loop {
            let Ok(rows) = list_tree_with_limits(&root_dir, &expanded, &limits, usize::MAX) else {
                return unlisted(&identity.canonical, "").into_iter().collect();
            };
            let mut more = false;
            for row in &rows {
                if row.kind == TreeRowKind::Folder
                    && (row.depth as usize) + 1 < max_depth
                    && expanded.insert(row.path.clone())
                {
                    limits.insert(row.path.clone(), usize::MAX);
                    more = true;
                }
            }
            if !more {
                break rows;
            }
        };
        rows.into_iter()
            .filter_map(|row| {
                let full = identity.canonical.join(&row.path);
                match row.kind {
                    TreeRowKind::File => {}
                    TreeRowKind::Unreadable => return unlisted(&full, row.path.trim_end_matches('/')),
                    TreeRowKind::Folder | TreeRowKind::Omitted { .. } => return None,
                }
                full.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(extension))
                    .then_some(())?;
                let (real, content) = self.read_file(&full, max_bytes)?;
                Some((real, row.path, content))
            })
            .collect()
    }

    fn folders(&self, dir: &Path) -> Result<Vec<InnerFolder>, Unread> {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => return unread(Some(error)).map_or(Ok(Vec::new()), Err),
        };
        let mut folders = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| Unread::Device)?;
            // One that cannot be named or followed is none the other tool could use.
            let Ok(name) = entry.file_name().into_string() else { continue };
            let (Ok(kind), Ok(found)) = (entry.file_type(), std::fs::metadata(entry.path())) else { continue };
            let Some(real) = self.real_folder(&entry.path()).filter(|_| !name.starts_with('.')) else { continue };
            let written = found.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
            folders.push(InnerFolder { name, real, is_link: kind.is_symlink(), written });
        }
        folders.sort_by(|one, other| one.name.cmp(&other.name));
        Ok(folders)
    }

    fn real_folder(&self, path: &Path) -> Option<PathBuf> {
        directory_identity(path).ok().map(|identity| identity.canonical)
    }

    fn read_skill(&self, folder: &Path) -> Result<LocalFile, UnimportableReason> {
        let (entries, bytes) = (LOCAL_SKILL_MAX_ENTRIES, LOCAL_SKILL_MAX_BYTES);
        let limit = usize::try_from(bytes).unwrap_or(usize::MAX);
        match read_folder(folder, entries, bytes) {
            Ok(FolderFiles { files, programs }) => Ok(LocalFile::Skill { files, programs }),
            Err(PreviewReadError::TooLarge) => {
                Err(UnimportableReason::FileTooLarge { bytes: limit.saturating_add(1), limit })
            }
            Err(PreviewReadError::NoPermission) => Err(UnimportableReason::Unread(Unread::NoPermission)),
            // A link leads out of the folder, to nothing or to what is no file.
            Err(PreviewReadError::NotContained | PreviewReadError::NotFound | PreviewReadError::NotAFile) => {
                Err(UnimportableReason::InvalidPath)
            }
            Err(PreviewReadError::Io) => Err(UnimportableReason::Unread(Unread::Device)),
        }
    }

    fn has_var(&self, name: &str) -> bool {
        match &self.kind {
            ForeignSourceEnvKind::System => user_variable(name).is_some_and(|val| !val.is_empty()),
            ForeignSourceEnvKind::Isolated { vars, .. } => vars.get(name).is_some_and(|val| !val.is_empty()),
        }
    }
}

/// Why something that is there was not read, by what the system said as it was tried once more. `None` when nothing is
/// there.
fn unread(refused: Option<std::io::Error>) -> Option<Unread> {
    match refused.map(|error| error.kind()) {
        Some(ErrorKind::NotFound | ErrorKind::NotADirectory) => None,
        Some(ErrorKind::PermissionDenied) => Some(Unread::NoPermission),
        Some(_) | None => Some(Unread::Device),
    }
}

fn resolve_home(cffixed: Option<OsString>, fallback: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    cffixed.map(PathBuf::from).filter(|path| path.is_absolute()).or_else(fallback)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::fs;

    use super::*;

    /// What reads a plugin, which asks nobody else for anything.
    fn sources() -> crate::plugin_sources::SystemSources {
        let http = std::sync::Arc::new(crate::SystemHttpClient::default());
        let read = |content: &[u8]| serde_json::from_slice(content).ok();
        crate::plugin_sources::SystemSources::new(
            http,
            read,
            None,
            codepuppy_extensions::sources::search::Lists::default(),
        )
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cp-foreign-src-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_home_prefers_absolute_cffixed_user_home_and_falls_back_otherwise() {
        let fallback = || Some(PathBuf::from("/tmp/fallback-home"));
        assert_eq!(
            resolve_home(Some(OsString::from("/tmp/fixed-home")), fallback),
            Some(PathBuf::from("/tmp/fixed-home"))
        );
        assert_eq!(
            resolve_home(Some(OsString::from("relative/path")), fallback),
            Some(PathBuf::from("/tmp/fallback-home"))
        );
        assert_eq!(resolve_home(None, fallback), Some(PathBuf::from("/tmp/fallback-home")));
    }

    #[test]
    fn isolated_env_debug_never_prints_variable_values() {
        let env = ForeignSourceEnv::isolated(
            PathBuf::from("/tmp/isolated-home"),
            BTreeMap::from([(String::from("API_KEY"), String::from("CANARY_ENV_SECRET_999"))]),
        );
        let dbg = format!("{env:?}");
        assert!(dbg.contains("API_KEY"));
        assert!(!dbg.contains("CANARY_ENV_SECRET_999"));
        assert!(env.has_var("API_KEY"));
        assert!(!env.has_var("MISSING"));
    }

    #[test]
    fn read_dir_walks_past_one_thousand_entries_enforces_depth_and_size_cap_and_leaves_sources_untouched() {
        let root = temp_root("walk");
        let commands = root.join(".claude/commands");
        let nested = commands.join("nested");
        fs::create_dir_all(nested.join("too_deep")).unwrap();
        // Both root and nested folder have >1,000 `a_skip_*` entries sorted strictly before `zzz_*`.
        for idx in 0..1005 {
            fs::write(commands.join(format!("a_skip_{idx:04}.txt")), b"ignored").unwrap();
            fs::write(nested.join(format!("a_skip_{idx:04}.txt")), b"ignored").unwrap();
        }
        let root_target = commands.join("zzz_root.MD");
        fs::write(&root_target, b"Root check.\n").unwrap();
        let nested_target = nested.join("zzz_nested.MD");
        fs::write(&nested_target, b"Nested check.\n").unwrap();
        let deep = nested.join("too_deep/hidden.md");
        fs::write(&deep, b"Beyond max depth.\n").unwrap();
        let big = commands.join("zzz_big.md");
        fs::write(&big, vec![b'a'; 64]).unwrap();
        let mtime_before = fs::metadata(&nested_target).unwrap().modified().unwrap();

        let env = ForeignSourceEnv::isolated(root.clone(), BTreeMap::new());
        let found = env.read_dir(&commands, "md", 2, 32);
        let rels: BTreeMap<String, FileContent> = found.into_iter().map(|(_, rel, content)| (rel, content)).collect();

        assert_eq!(rels.get("zzz_root.MD"), Some(&FileContent::Bytes(b"Root check.\n".to_vec())));
        assert_eq!(rels.get("nested/zzz_nested.MD"), Some(&FileContent::Bytes(b"Nested check.\n".to_vec())));
        assert_eq!(rels.get("zzz_big.md"), Some(&FileContent::TooLarge { bytes: 33 }));
        assert!(!rels.contains_key("nested/too_deep/hidden.md"), "files past max_depth must not be read");
        assert_eq!(fs::read(&nested_target).unwrap(), b"Nested check.\n");
        assert_eq!(fs::metadata(&nested_target).unwrap().modified().unwrap(), mtime_before);

        let _ = fs::remove_dir_all(&root);
    }

    /// Somebody else's file or folder is not one that is not there: the list says so where it would have been.
    #[cfg(unix)]
    #[test]
    fn what_could_not_be_read_is_listed_and_what_is_not_there_is_not() {
        use std::os::unix::fs::PermissionsExt;

        use codepuppy_extensions::foreign::{EntryOutcome, UnimportableReason};

        let root = temp_root("unread");
        let locked = |path: &str, mode| fs::set_permissions(root.join(path), fs::Permissions::from_mode(mode)).unwrap();
        fs::create_dir_all(root.join(".claude/agents")).unwrap();
        fs::create_dir_all(root.join(".claude/commands/team")).unwrap();
        for file in [".claude.json", ".claude/agents/a.md", ".claude/commands/b.md", ".claude/commands/team/c.md"] {
            fs::write(root.join(file), b"Look at it.\n").unwrap();
        }
        // Nothing lies below a file.
        fs::write(root.join(".codex"), b"").unwrap();
        let closed = [".claude.json", ".claude/agents", ".claude/commands/team"];
        closed.iter().for_each(|path| locked(path, 0o000));
        let scanned = ForeignSourceEnv::isolated(root.clone(), BTreeMap::new()).scan(None, Vec::new(), &sources());
        closed.iter().for_each(|path| locked(path, 0o700));
        let mut said: Vec<_> = scanned
            .report
            .entries
            .iter()
            .map(|entry| match &entry.outcome {
                EntryOutcome::Unimportable(UnimportableReason::Unread(why)) => (entry.name.as_str(), Some(*why)),
                _ => (entry.name.as_str(), None),
            })
            .collect();
        said.sort_by_key(|(name, _)| *name);
        let closed = Some(Unread::NoPermission);
        assert_eq!(said, [(".claude.json", closed), ("agents", closed), ("b", None), ("team", closed)]);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn scan_canonicalizes_symlinked_project_dir_to_match_claude_projects_table() {
        use std::os::unix::fs::symlink;

        let root = temp_root("symlink");
        let home = root.join("home");
        let real_project = root.join("real-proj");
        let linked_project = root.join("linked-proj");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&real_project).unwrap();
        symlink(&real_project, &linked_project).unwrap();

        let canon_project = directory_identity(&real_project).unwrap().canonical;
        let claude_json = serde_json::json!({
            "projects": {
                canon_project.to_string_lossy().as_ref(): {
                    "mcpServers": {
                        "proj_db": { "command": "npx", "args": ["-y", "@ex/db"] }
                    }
                }
            }
        });
        fs::write(home.join(".claude.json"), claude_json.to_string()).unwrap();

        let env = ForeignSourceEnv::isolated(home, BTreeMap::new());
        let dir = CanonicalDirectory::new(linked_project.to_string_lossy()).unwrap();
        let scanned = env.scan(Some(&dir), Vec::new(), &sources());
        assert!(scanned.report.entries.iter().any(|entry| entry.name == "proj_db"));

        let _ = fs::remove_dir_all(&root);
    }

    /// The folders of a made-up home as they lie on this disk: a skill may be linked there, and what a link in it leads
    /// to outside of it stays outside. `latest` beside the versions of a plugin is a link of Codex itself.
    #[cfg(unix)]
    #[test]
    fn skills_and_plugins_are_read_through_the_links_people_make_and_never_beyond_a_folder() {
        use std::os::unix::fs::symlink;
        use std::time::{Duration, SystemTime};

        use codepuppy_extensions::foreign::{EntryOutcome, ForeignKind};

        let root = directory_identity(&temp_root("folders")).unwrap().canonical;
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let skill = |folder: &str, name: &str| {
            write(&format!("{folder}/SKILL.md"), &format!("---\nname: {name}\ndescription: d\n---\nDo it.\n"));
        };
        let home = root.join("home");
        skill("kept/linked", "linked");
        skill("home/.claude/skills/leaky", "leaky");
        skill("home/.claude/skills/.hidden", "hidden");
        skill("home/.claude/skills/heavy", "heavy");
        fs::write(home.join(".claude/skills/heavy/data"), vec![0; 33 << 20]).unwrap();
        write("secret.txt", "FAKE-outside");
        symlink(root.join("secret.txt"), home.join(".claude/skills/leaky/notes.txt")).unwrap();
        symlink(root.join("kept/linked"), home.join(".claude/skills/linked")).unwrap();
        symlink(root.join("nowhere"), home.join(".claude/skills/dangling")).unwrap();
        write("home/.codex/config.toml", "[plugins.\"github@openai-curated\"]\nenabled = true\n");
        let cache = "home/.codex/plugins/cache/openai-curated/github";
        for (version, age) in [("0722921d", 60), ("f00dfeed", 5), ("aaaaaaaa", 90)] {
            write(&format!("{cache}/{version}/.codex-plugin/plugin.json"), r#"{ "name": "github" }"#);
            skill(&format!("{cache}/{version}/skills/triage"), "triage");
            let folder = fs::File::open(root.join(cache).join(version)).unwrap();
            folder.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }
        symlink(root.join(cache).join("aaaaaaaa"), root.join(cache).join("latest")).unwrap();

        let scanned = ForeignSourceEnv::isolated(home, BTreeMap::new()).scan(None, Vec::new(), &sources());
        let found: Vec<_> = scanned
            .report
            .entries
            .iter()
            .map(|entry| match &entry.outcome {
                EntryOutcome::Importable(item) => (entry.kind, &*entry.name, Ok(item.folder.as_deref())),
                EntryOutcome::Unimportable(why) => (entry.kind, &*entry.name, Err(why)),
            })
            .collect();
        let limit = usize::try_from(LOCAL_SKILL_MAX_BYTES).unwrap();
        let too_large = UnimportableReason::FileTooLarge { bytes: limit + 1, limit };
        let newest = root.join(cache).join("f00dfeed").to_string_lossy().into_owned();
        let expected = [
            (ForeignKind::Skill, "heavy", Err(&too_large)),
            (ForeignKind::Skill, "leaky", Err(&UnimportableReason::InvalidPath)),
            (ForeignKind::Skill, "linked", Ok(None)),
            (ForeignKind::Plugin, "github", Ok(Some(newest.as_str()))),
        ];
        assert_eq!(found, expected);
        let _ = fs::remove_dir_all(&root);
    }
}
