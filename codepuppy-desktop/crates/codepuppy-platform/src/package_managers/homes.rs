//! Where the tools of the user of this process keep what is theirs: what they told them, and otherwise the usual places.

use std::path::{Path, PathBuf};

use codepuppy_permissions::free_writes::{FreeWrite, OpenPlace, ToolHomes, configuration_files};
use codepuppy_permissions::protected::COMMAND_FOLDER_IN_HOME;
use codepuppy_permissions::write_locations::CargoHome;

use super::managers::{USUAL_DATA, cargo_caches, package_manager_variables, usual_places};
use crate::filesystem::PlacesSought;
use crate::{user_folders, user_variable};

/// The prefixes of Homebrew.
pub const HOMEBREW: [&str; 2] = ["/opt/homebrew", "/usr/local"];

/// Where the tools of the user whose home is `home` keep what is theirs.
pub fn tool_homes(home: &Path) -> Option<ToolHomes> {
    let told = user_folders();
    let or = |told: Option<PathBuf>, usual: &str| {
        told.unwrap_or_else(|| home.join(usual)).into_os_string().into_string().ok()
    };
    Some(ToolHomes {
        home: home.to_str()?.to_owned(),
        config: or(told.config, ".config")?,
        data: or(told.data, USUAL_DATA)?,
        bun: or(told.bun.or_else(|| Some(told.cache?.join(".bun"))), ".bun")?,
        cargo: or(told.cargo, ".cargo")?,
        prefixes: HOMEBREW.map(str::to_owned).to_vec(),
    })
}

/// What Cargo keeps in its home, `cargo`. What it signs in with, which had no ending once, and what a shell reads of it
/// stay closed.
pub fn cargo_home(cargo: &str) -> CargoHome {
    let signs_in = "credentials.toml";
    let kept = [signs_in.trim_end_matches(".toml"), signs_in, "env"];
    let kept = kept.map(|name| OpenPlace::File(format!("{cargo}/{name}"))).into();
    CargoHome { home: cargo.to_owned(), caches: cargo_caches(cargo), kept }
}

/// Begins to look for the places the tools of `homes` write, beside the caller.
pub fn seek_places(homes: &ToolHomes) -> PlacesSought {
    let CargoHome { caches, kept, .. } = cargo_home(&homes.cargo);
    let own = configuration_files(homes).into_iter().chain(usual_places(homes));
    let list = own.chain(caches.into_iter().chain(kept).map(FreeWrite::Place)).collect();
    let above = [homes.config.clone(), format!("{}/{COMMAND_FOLDER_IN_HOME}", homes.home)];
    PlacesSought::begin(&homes.home, above, list)
}

/// The variables that keep the caches of the package managers in `caches`, for the tools of the user whose home is
/// `home`.
pub fn tool_variables(caches: &str, home: &Path) -> Vec<(String, String)> {
    let Some(homes) = tool_homes(home) else { return Vec::new() };
    let is_told = |name: &str| user_variable(name).is_some_and(|value| !value.is_empty());
    package_manager_variables(caches, &homes, go_programs(&homes).as_deref(), is_told)
}

/// Where Go puts the programs it installs, as `go env` finds it: `None` when the user told it, which it goes by
/// itself then. The variables of the user, which every tool gets, count before the file Go keeps its own in. That is
/// lines of bytes to it, and it goes on without one it cannot read (`readEnvFile` of Go 1.26.1).
fn go_programs(homes: &ToolHomes) -> Option<String> {
    let set = |name: &str| user_variable(name)?.into_string().ok().filter(|value| !value.is_empty());
    go_programs_of(set, &homes.home)
}

fn go_programs_of(set: impl Fn(&str) -> Option<String>, home: &str) -> Option<String> {
    let file = set("GOENV").unwrap_or_else(|| format!("{home}/Library/Application Support/go/env"));
    let is_file = std::fs::metadata(&file).is_ok_and(|file| file.is_file());
    let written = is_file.then(|| std::fs::read(&file).ok()).flatten().unwrap_or_default();
    let written = String::from_utf8_lossy(&written);
    let in_file = |name: &str| {
        let value = written.lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix('='))?;
        Some(value.to_owned()).filter(|value| !value.is_empty())
    };
    let told = |name: &str| set(name).or_else(|| in_file(name));
    if told("GOBIN").is_some() {
        return None;
    }
    let first = told("GOPATH").and_then(|path| path.split(':').next().map(str::to_owned));
    let path = first.filter(|path| Path::new(path).is_absolute()).unwrap_or_else(|| format!("{home}/go"));
    Some(format!("{path}/bin"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn go_is_told_where_its_programs_go_only_where_the_user_has_not() {
        let home = std::env::temp_dir().join(format!("cp-go-programs-{}", std::process::id()));
        let file = home.join("Library/Application Support/go/env");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let of = |set: &[(&str, &str)], written: &[u8]| {
            fs::write(&file, written).unwrap();
            let set = |name: &str| set.iter().find(|(own, _)| *own == name).map(|(_, value)| (*value).to_owned());
            let goes = go_programs_of(set, home.to_str().unwrap());
            goes.map(|folder| folder.replace(home.to_str().unwrap(), "~"))
        };
        assert_eq!(of(&[], b"").as_deref(), Some("~/go/bin"));
        assert_eq!(of(&[("GOPATH", "/work/go:/other")], b"GOPATH=/file").as_deref(), Some("/work/go/bin"));
        assert_eq!(of(&[], b"GOPROXY=direct\nGOPATH=/file\n").as_deref(), Some("/file/bin"));
        assert_eq!(of(&[], b"GOPATH=relative").as_deref(), Some("~/go/bin"));
        assert_eq!(of(&[("GOBIN", "/own")], b""), None);
        assert_eq!(of(&[], b"GOBIN=/own"), None);
        assert_eq!(of(&[], b"GOBIN=").as_deref(), Some("~/go/bin"));
        assert_eq!(of(&[("GOENV", "/nowhere")], b"GOBIN=/own").as_deref(), Some("~/go/bin"));
        // B-177. Go reads its file line by line, whatever the bytes of another line mean,
        assert_eq!(of(&[], b"# caf\xe9\nGOBIN=/own\n"), None);
        assert_eq!(of(&[], b"GOFLAGS=-tags=caf\xe9\nGOPATH=/file\n").as_deref(), Some("/file/bin"));
        // and goes on without one it cannot read.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(of(&[], b"GOBIN=/own"), None);
            fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
            let goes = go_programs_of(|_| None, home.to_str().unwrap());
            assert_eq!(goes.map(PathBuf::from), Some(home.join("go/bin")));
        }
        fs::remove_dir_all(home).unwrap();
    }
}
