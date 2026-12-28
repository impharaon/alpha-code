//! What the engine calls the project of a folder: the name its extension looks saved rules up by.
//!
//! The engine that has the folder open is the one to say it. It names a project as it opens the folder
//! and stays with that for as long as it has it open, also when the repository has got a remote or its
//! first commit since. A folder no engine has open is named here as the next one to open it will
//! (`Project.resolve` of `packages/core/src/project.ts`).

use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId};
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_platform::fence::real_path;
use codepuppy_platform::{Unanswered, VersionControl};
use codepuppy_storage::read_raw;
use serde_json::Value;

use crate::client::EngineRequest;
use crate::connection::EngineConnectionHandle;
use crate::connection::directories::same_directory;
use crate::connection::history::{EngineReadError, read};
use crate::session_shapes::text;

/// The project of every repository the engine cannot tell from another (`ID.global`).
const SHARED: &str = "global";

/// The id the next engine to open `directory` gives its project. `None` where it will have no project of its own for
/// it; an error while its version control or the disk does not say, which is no name of a folder. It looks at the
/// folder and asks git there, which may take long, or for ever where its drive has gone: never from a frame, and never
/// while an engine is held for it.
pub fn project_of(directory: &CanonicalDirectory) -> Result<Option<ProjectId>, Unanswered> {
    resolved(directory, VersionControl::says)
}

/// What `running` calls the project of `directory`: `None` when it does not have the folder open or does not
/// say, and no id in it when it has no project of its own for it. It asks the engine alone.
pub fn project_opened_by(
    running: &EngineConnectionHandle,
    directory: &CanonicalDirectory,
) -> Option<Option<ProjectId>> {
    opened_as(running, directory).ok().flatten()
}

/// See [`project_opened_by`]. Asking about any other folder than one it has open would open that with
/// everything it runs.
fn opened_as(
    running: &EngineConnectionHandle,
    directory: &CanonicalDirectory,
) -> Result<Option<Option<ProjectId>>, EngineReadError> {
    let folder = running.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
    let open = read(running, &EngineRequest::get(&["api", "debug", "location"]))?;
    let open = open.as_array().ok_or(EngineReadError::Malformed)?;
    let named = open.iter().filter_map(|location| text(location, "directory"));
    let Some(folder) = named.into_iter().find(|open| same_directory(open, &folder)) else { return Ok(None) };
    let location = read(running, &EngineRequest::get(&["api", "location"]).query("location[directory]", folder))?;
    let id = location.pointer("/project/id").and_then(Value::as_str).ok_or(EngineReadError::Malformed)?;
    if id == SHARED {
        return Ok(Some(None));
    }
    ProjectId::new(id).map(|id| Some(Some(id))).map_err(|_| EngineReadError::Malformed)
}

/// The id an engine gives the project of `directory` as it opens it: the origin of its repository, the id
/// the repository keeps, its first commit, or its folder, which is all that tells a new one from another. Outside
/// a repository git can read, that is `directory` itself. `ask` is how its version control is asked.
fn resolved(
    directory: &CanonicalDirectory,
    ask: impl Fn(VersionControl, &Path, &[&str]) -> Result<Option<String>, Unanswered>,
) -> Result<Option<ProjectId>, Unanswered> {
    let real = real_path(directory.as_str()).unwrap_or_else(|| directory.as_str().to_owned());
    let store = |folder: &Path| [".git", ".hg"].map(|name| folder.join(name)).into_iter().find(|store| store.exists());
    let itself = |folder: &str| sha1_hex(&format!("directory:{folder}"));
    let first = |listed: String| listed.lines().map(str::trim).filter(|id| !id.is_empty()).min().map(str::to_owned);
    let id = match Path::new(&real).ancestors().find_map(store) {
        None => itself(&real),
        Some(store) if store.ends_with(".hg") => {
            let folder = store.parent().unwrap_or(Path::new(&real));
            let known = match kept_project(folder, ".hg")? {
                None => {
                    let roots = ["log", "-r", "roots(all())", "-T", "{node}\n"];
                    ask(VersionControl::Mercurial, folder, &roots)?.and_then(first)
                }
                kept => kept,
            };
            known.unwrap_or_else(|| itself(&folder.to_string_lossy()))
        }
        Some(store) => {
            let folder = store.parent().unwrap_or(Path::new(&real));
            let git = |arguments: &[&str]| ask(VersionControl::Git, folder, arguments);
            // One that is linked to a repository is called by the folder of that.
            let main = |common: &str| -> Result<Option<String>, Unanswered> {
                if git(&["rev-parse", "--git-dir"])?.is_none_or(|own| own == common) {
                    return Ok(None);
                }
                let linked = git(&["worktree", "list", "--porcelain"])?;
                Ok(linked.and_then(|linked| real_path(linked.lines().find_map(|line| line.strip_prefix("worktree "))?)))
            };
            match git(&["rev-parse", "--git-common-dir"])? {
                None => itself(&real),
                Some(common) => {
                    let origin = git(&["remote", "get-url", "origin"])?.and_then(|url| remote_name(&url));
                    if let Some(name) = origin {
                        sha1_hex(&format!("git-remote:{name}"))
                    } else if let Some(kept) = kept_project(folder, common.trim())? {
                        kept
                    } else if let Some(commit) = git(&["rev-list", "--max-parents=0", "HEAD"])?.and_then(first) {
                        commit
                    } else {
                        itself(&main(&common)?.unwrap_or_else(|| folder.to_string_lossy().into_owned()))
                    }
                }
            }
        }
    };
    Ok(ProjectId::new(id).ok().filter(|id| id.as_str() != SHARED))
}

/// The id the repository in `folder` keeps in its own `store`, a file of the engine and not of the data
/// root.
fn kept_project(folder: &Path, store: &str) -> Result<Option<String>, Unanswered> {
    let kept = read_raw(&folder.join(format!("{store}/opencode"))).map_err(|_| Unanswered)?;
    let RawReadOutcome::Bytes(bytes) = kept else { return Ok(None) };
    let kept = String::from_utf8(bytes).ok().map(|kept| kept.trim().to_owned());
    Ok(kept.filter(|kept| !kept.is_empty()))
}

/// `host/path` of the remote `url`, the same however it is reached; `None` for one on this computer.
fn remote_name(url: &str) -> Option<String> {
    let (head, rest) = url.trim().split_once(':')?;
    let of_a_scheme = |character: char| character.is_ascii_alphanumeric() || "+-.".contains(character);
    let (host, path) = if head.starts_with(|first: char| first.is_ascii_alphabetic()) && head.chars().all(of_a_scheme) {
        let address = rest.strip_prefix("//").filter(|_| !head.eq_ignore_ascii_case("file"))?;
        let (authority, path) = address.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let port = host.rfind(':').filter(|at| !host[*at..].contains(']'));
        (port.map_or(host, |at| &host[..at]), path.split(['?', '#']).next()?)
    } else {
        // `user@host:path`, as ssh is told it.
        (head.split_once('@').map_or(head, |(_, host)| host), rest)
    };
    let path = path.trim_start_matches('/');
    let path = path.strip_suffix(".git").or_else(|| path.strip_suffix(".git/")).unwrap_or(path).trim_end_matches('/');
    (!host.is_empty() && !host.contains('/') && !path.is_empty()).then(|| format!("{}/{path}", host.to_lowercase()))
}

/// SHA-1 of `text` in hex, which is what the engine names projects by. It protects nothing here.
fn sha1_hex(text: &str) -> String {
    let mut message = text.as_bytes().to_vec();
    let bits = (message.len() as u64) * 8;
    message.push(0x80);
    // The length ends the last block.
    message.resize((message.len() + 8).next_multiple_of(64) - 8, 0);
    message.extend(bits.to_be_bytes());
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    for block in message.as_chunks::<64>().0 {
        let mut words: Vec<u32> = block.as_chunks::<4>().0.iter().map(|word| u32::from_be_bytes(*word)).collect();
        for at in 16..80 {
            words.push((words[at - 3] ^ words[at - 8] ^ words[at - 14] ^ words[at - 16]).rotate_left(1));
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (at, word) in words.iter().enumerate() {
            let (mixed, constant) = match at / 20 {
                0 => ((b & c) | (!b & d), 0x5a82_7999),
                1 => (b ^ c ^ d, 0x6ed9_eba1),
                2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6_u32),
            };
            let next = a.rotate_left(5).wrapping_add(mixed).wrapping_add(e).wrapping_add(constant).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (kept, added) in state.iter_mut().zip([a, b, c, d, e]) {
            *kept = kept.wrapping_add(added);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use codepuppy_contracts::entities::{
        AccountEpoch, EngineGeneration, EnginePurpose, ServerConnectionKey, ServerEndpoint, ServerOwner,
    };
    use serde_json::json;

    use super::*;
    use crate::connection::{ConnectionIdentity, ConnectionSpec, EngineConnections};
    use crate::test_support::{LoopbackServer, Reply, Request, error};

    #[test]
    fn a_remote_is_one_name_however_it_is_reached() {
        assert_eq!(sha1_hex(""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        for length in [55, 56, 63, 64, 119, 120] {
            assert_eq!(sha1_hex(&"a".repeat(length)).len(), 40, "{length}");
        }
        assert_eq!(sha1_hex(&"a".repeat(64)), "0098ba824b5c16427bd7a1122a5a442a25ec644d");
        assert_eq!(sha1_hex(&"a".repeat(56)), "c2db330f6083854c99d4b5bfb6e8f29f201be699");
        // The forms `Project.resolve` takes for one remote.
        for url in [
            "https://github.com/Owner/repo.git",
            "https://user:token@GitHub.com:443/Owner/repo.git/",
            "ssh://git@github.com:22/Owner/repo",
            "git@github.com:Owner/repo.git",
            " https://github.com/Owner/repo/?x=1 ",
        ] {
            assert_eq!(remote_name(url).as_deref(), Some("github.com/Owner/repo"), "{url}");
        }
        for own in ["file:///srv/repo.git", "/srv/repo.git", "../repo", "https://github.com/", "host:repo", ""] {
            assert_eq!(remote_name(own), None, "{own}");
        }
    }

    /// A folder of its own with `entries` in it, gone with it.
    struct Folder(PathBuf);

    impl Folder {
        fn with(name: &str, entries: &[&str]) -> Self {
            let folder = std::env::temp_dir().join(format!("cp-project-{}-{name}", std::process::id()));
            fs::remove_dir_all(&folder).ok();
            fs::create_dir_all(&folder).unwrap();
            entries.iter().for_each(|entry| fs::create_dir_all(folder.join(entry)).unwrap());
            Self(fs::canonicalize(folder).unwrap())
        }

        fn directory(&self) -> CanonicalDirectory {
            CanonicalDirectory::new(self.0.to_str().unwrap()).unwrap()
        }

        /// The id of the folder itself, outside a repository.
        fn own(&self) -> String {
            sha1_hex(&format!("directory:{}", self.0.display()))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    /// What it is called with a version control that answers.
    fn named(folder: &Folder, ask: impl Fn(VersionControl, &Path, &[&str]) -> Option<String>) -> Option<String> {
        in_folder(&folder.directory(), ask)
    }

    fn in_folder(
        directory: &CanonicalDirectory,
        ask: impl Fn(VersionControl, &Path, &[&str]) -> Option<String>,
    ) -> Option<String> {
        let project = resolved(directory, |control, folder, arguments| Ok(ask(control, folder, arguments)));
        project.unwrap().map(|project| project.as_str().to_owned())
    }

    #[test]
    fn a_repository_nothing_can_read_is_named_by_its_folder_and_one_of_mercurial_by_its_first_change() {
        let broken = Folder::with("broken", &[".git"]);
        assert_eq!(named(&broken, |_, _, _| None), Some(broken.own()), "as `git.repo.discover` finds nothing");

        let mercurial = Folder::with("mercurial", &[".hg"]);
        let asked = Mutex::new(Vec::new());
        let roots = |control: VersionControl, _: &Path, arguments: &[&str]| {
            asked.lock().unwrap().push((control, arguments.join(" ")));
            Some("b2\na1\n".to_owned())
        };
        assert_eq!(named(&mercurial, roots).as_deref(), Some("a1"));
        assert_eq!(
            asked.into_inner().unwrap(),
            [(VersionControl::Mercurial, "log -r roots(all()) -T {node}\n".into())]
        );
        assert_eq!(named(&mercurial, |_, _, _| None), Some(mercurial.own()), "a new one has only its folder");
        fs::write(mercurial.0.join(".hg/opencode"), "kept\n").unwrap();
        assert_eq!(named(&mercurial, |_, _, _| None).as_deref(), Some("kept"));
    }

    /// Every `git init` without a commit and a remote, as the engine of 2.6.7 calls it.
    #[test]
    fn a_new_repository_is_named_by_its_folder_and_one_that_is_linked_to_it_too() {
        let (new, linked) = (Folder::with("new", &[".git", "deep"]), Folder::with("linked", &[".git"]));
        let main = new.0.display().to_string();
        let git = |_: VersionControl, folder: &Path, arguments: &[&str]| match arguments {
            ["rev-parse", "--git-dir"] if folder == linked.0 => Some(format!("{main}/.git/worktrees/linked\n")),
            ["rev-parse", ..] => Some(format!("{main}/.git\n")),
            ["worktree", ..] => Some(format!("worktree {main}\nbare\n\nworktree {}\n", linked.0.display())),
            _ => None,
        };
        let inside = CanonicalDirectory::new(new.0.join("deep").to_str().unwrap()).unwrap();
        let inside = in_folder(&inside, git);
        assert_eq!([named(&new, git), inside, named(&linked, git)], std::array::from_fn(|_| Some(new.own())));
        let other = Folder::with("new-other", &[".git"]);
        assert_eq!(named(&other, git), Some(other.own()), "and no other one is");
    }

    #[test]
    fn one_project_has_one_name_under_every_alias_and_two_projects_have_two() {
        let git = |origin: &'static str| {
            move |_: VersionControl, _: &Path, arguments: &[&str]| match arguments[0] {
                "rev-parse" => Some(".git\n".to_owned()),
                "remote" => (!origin.is_empty()).then(|| format!("{origin}\n")),
                _ => Some("c2\nc1\n".to_owned()),
            }
        };
        let (one, two) = (Folder::with("alias-one", &[".git", "deep"]), Folder::with("alias-two", &[".git"]));
        let shared = named(&one, git("git@github.com:owner/repo.git"));
        assert_eq!(named(&two, git("https://github.com/owner/repo")), shared, "two copies of one repository");
        assert_ne!(named(&two, git("https://github.com/owner/other")), shared);
        assert_eq!(named(&one, git("")).as_deref(), Some("c1"), "its first commit, without an origin");
        let inside = CanonicalDirectory::new(one.0.join("deep").to_str().unwrap()).unwrap();
        assert_eq!(in_folder(&inside, git("")).as_deref(), Some("c1"), "a folder of it is of the same project");

        let (plain, other) = (Folder::with("alias-plain", &[]), Folder::with("alias-other", &[]));
        assert_ne!(named(&plain, |_, _, _| None), named(&other, |_, _, _| None));
        // The system's temporary folder is itself behind a link on macOS.
        let link = std::env::temp_dir().join(plain.0.file_name().unwrap());
        let link = CanonicalDirectory::new(link.to_str().unwrap()).unwrap();
        assert_eq!(in_folder(&link, |_, _, _| None), Some(plain.own()), "a link to it is it");
    }

    /// What git does not say in time is not that there is no repository: that name is of the folder alone, and what is
    /// kept under it counts in no other copy.
    #[test]
    fn a_repository_that_does_not_answer_is_not_named_by_its_folder() {
        let main = Folder::with("silent", &[".git"]);
        // One that is linked to it, without a remote, a kept name or a commit: git is asked all there is to ask.
        let named = |answers: usize| {
            let asked = Mutex::new(0);
            let git = |_: VersionControl, _: &Path, arguments: &[&str]| {
                let mut asked = asked.lock().unwrap();
                *asked += 1;
                if *asked > answers {
                    return Err(Unanswered);
                }
                Ok(match arguments {
                    ["rev-parse", "--git-common-dir"] => Some(String::from(".git")),
                    ["rev-parse", "--git-dir"] => Some(String::from(".git/worktrees/linked")),
                    ["worktree", ..] => Some(format!("worktree {}\n", main.0.display())),
                    _ => None,
                })
            };
            resolved(&main.directory(), git).map(|project| project.map(|project| project.as_str().to_owned()))
        };
        assert_eq!((0..5).map(named).collect::<Vec<_>>(), vec![Err(Unanswered); 5], "whatever it keeps to itself");
        assert_eq!(named(5), Ok(Some(main.own())));
    }

    /// A server, what holds the connection to it, and that connection.
    type Served = (LoopbackServer, EngineConnections, EngineConnectionHandle);

    fn connected(answer: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Served {
        let server = LoopbackServer::start(answer);
        let key = ServerConnectionKey {
            endpoint: ServerEndpoint::new(server.url()).unwrap(),
            owner: ServerOwner::External,
            generation: EngineGeneration::new(1),
        };
        let identity =
            ConnectionIdentity { key, account_epoch: AccountEpoch::new(1), purpose: EnginePurpose::Interactive };
        let connections = EngineConnections::new();
        let handle = connections.open(ConnectionSpec::new(identity, None)).unwrap();
        (server, connections, handle)
    }

    /// An engine that has `open` open and calls every project `project`.
    fn running(open: &[&Folder], project: &'static str) -> Served {
        let open: Vec<_> = open.iter().map(|folder| folder.0.display().to_string()).collect();
        connected(move |request| match request.target.split('?').next() {
            Some("/api/debug/location") => {
                Reply::Json(200, open.iter().map(|folder| json!({ "directory": folder })).collect())
            }
            Some("/api/location") => {
                Reply::Json(200, json!({ "directory": "/", "project": { "id": project, "directory": "/" } }))
            }
            _ => error(404, "NotFoundError"),
        })
    }

    #[test]
    fn the_engine_that_has_a_folder_open_says_what_its_project_is_called() {
        let (mine, other) = (Folder::with("mine", &[]), Folder::with("other", &[]));
        let known = |folder: &Folder, running: &EngineConnectionHandle| {
            let told = project_opened_by(running, &folder.directory());
            let project = told.unwrap_or_else(|| project_of(&folder.directory()).unwrap());
            project.map(|project| project.as_str().to_owned())
        };
        let (server, _held, engine) = running(&[&mine], "as-it-opened-it");
        assert_eq!(known(&mine, &engine).as_deref(), Some("as-it-opened-it"));
        let asked =
            |server: &LoopbackServer| server.lines().iter().filter(|line| line.contains("/api/location")).count();
        assert_eq!(asked(&server), 1);
        assert_eq!(known(&other, &engine), Some(other.own()), "as the next engine will");
        assert_eq!(asked(&server), 1, "asking about a folder that is not open would open it");

        let (_server, _held, engine) = running(&[&mine], SHARED);
        assert_eq!(known(&mine, &engine), None, "it has no project of its own for it");
        let (_server, _held, engine) = connected(|_| error(500, "UnknownError"));
        assert_eq!(known(&mine, &engine), Some(mine.own()), "one that does not say is not waited for");
    }
}
