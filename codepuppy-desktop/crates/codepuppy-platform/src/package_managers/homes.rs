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
/// itself then. The variables of the user, which every tool gets, count before the file Go keeps its own in.
fn go_programs(homes: &ToolHomes) -> Option<String> {
    let set = |name: &str| user_variable(name)?.into_string().ok().filter(|value| !value.is_empty());
    let file = set("GOENV").unwrap_or_else(|| format!("{}/Library/Application Support/go/env", homes.home));
    let is_file = std::fs::metadata(&file).is_ok_and(|file| file.is_file());
    let written = is_file.then(|| std::fs::read_to_string(&file).ok()).flatten().unwrap_or_default();
    go_programs_of(set, &written, &homes.home)
}

fn go_programs_of(set: impl Fn(&str) -> Option<String>, written: &str, home: &str) -> Option<String> {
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
mod tests {
    use super::*;

    #[test]
    fn go_is_told_where_its_programs_go_only_where_the_user_has_not() {
        let of = |set: &[(&str, &str)], written: &str| {
            let set = |name: &str| set.iter().find(|(own, _)| *own == name).map(|(_, value)| (*value).to_owned());
            go_programs_of(set, written, "/Users/a")
        };
        assert_eq!(of(&[], "").as_deref(), Some("/Users/a/go/bin"));
        assert_eq!(of(&[("GOPATH", "/work/go:/other")], "GOPATH=/file").as_deref(), Some("/work/go/bin"));
        assert_eq!(of(&[], "GOPROXY=direct\nGOPATH=/file\n").as_deref(), Some("/file/bin"));
        assert_eq!(of(&[], "GOPATH=relative").as_deref(), Some("/Users/a/go/bin"));
        assert_eq!(of(&[("GOBIN", "/own")], ""), None);
        assert_eq!(of(&[], "GOBIN=/own"), None);
        assert_eq!(of(&[], "GOBIN=").as_deref(), Some("/Users/a/go/bin"));
    }
}
