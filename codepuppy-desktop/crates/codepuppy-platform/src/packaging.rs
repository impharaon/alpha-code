//! How an installed application finds what was packaged with it (design E2).
//!
//! On macOS that is the `Resources` folder of the bundle around the program, elsewhere the program's own
//! folder, which the descriptor of the launcher marks as that of an application. A program that lies in
//! neither, as one that was just built does, belongs to no application. Nothing here reads an environment variable or a working directory, so a copy of the
//! application finds its own files wherever it lies.
//!
//! On Windows the application is one library with a small program in front of it. Windows Defender reads a
//! program it has not seen from end to end before it runs, so the large part is not the program.
//! [`WindowsLauncherDescriptor`] is what the two agree on; the installer writes it beside them.

use std::path::{Path, PathBuf};

use codepuppy_contracts::layout::{BuildChannel, DataRootLayout};
use serde::Deserialize;

use crate::HostTarget;
use crate::data_root::default_data_root;

/// Where an installation has the programs it carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedPrograms {
    /// In the folder of `uv` among the launchers of the connectors.
    pub uv: &'static str,
    pub uvx: &'static str,
    /// The folder npm is started from, among the same launchers.
    pub npm: &'static str,
    /// Among the resources: the Python of the documents, and the driver of the computer.
    pub office_python: &'static str,
    pub computer_driver: &'static str,
}

impl PackedPrograms {
    /// Those of an installation for `system`, as it is packed (`launcherEntries` and `cuaDriverResourcePath` of
    /// `packages/ext/host/shared`, `officeRuntimePython` of `packages/util/src/codepuppy-office-layout.ts`).
    pub const fn of(system: HostTarget) -> Self {
        match system {
            HostTarget::Windows => Self {
                uv: "uv.exe",
                uvx: "uvx.exe",
                npm: "node/node_modules/npm/bin",
                office_python: "office-runtime/python.exe",
                computer_driver: "cua-driver/cua-driver.exe",
            },
            HostTarget::MacOs | HostTarget::Linux | HostTarget::Other => Self {
                uv: "uv",
                uvx: "uvx",
                npm: "node/lib/node_modules/npm/bin",
                office_python: "office-runtime/bin/python3",
                computer_driver: "cua-driver/cua-driver",
            },
        }
    }
}

/// Where the application around `executable` carries its resources; `None` for a program that is part of no
/// application. The program is taken where it really is, so a link to it leads to the same place.
pub fn packaged_resources(executable: &Path) -> Option<PathBuf> {
    // Windows names a canonical path in a form that not every program takes, and its own is absolute.
    let program = if cfg!(windows) { executable.to_path_buf() } else { std::fs::canonicalize(executable).ok()? };
    let folder = program.parent()?;
    let contents = folder.parent().filter(|contents| folder.ends_with("MacOS") && contents.ends_with("Contents"));
    match contents {
        Some(contents) => Some(contents.join("Resources")),
        None => folder.join(WINDOWS_LAUNCHER_DESCRIPTOR).is_file().then(|| folder.to_path_buf()),
    }
}

/// `program` as that of the installed application of the user, for their own data of `layout`: only that one
/// has the system do something for it by itself. `None` for one that lies in no application, for other data,
/// and for one the system runs from a place it made up for this once.
pub fn installed_program(program: PathBuf, layout: &DataRootLayout) -> Option<PathBuf> {
    packaged_resources(&program)?;
    let is_the_users = default_data_root(layout.channel).is_ok_and(|own| own.root == layout.root);
    let stays = !program.components().any(|part| part.as_os_str() == "AppTranslocation");
    (is_the_users && stays).then_some(program)
}

/// The identifier of the application of `channel`, under which macOS knows what the user granted it. The
/// released client had the same one.
pub const fn application_identifier(channel: BuildChannel) -> &'static str {
    let [prod, beta, dev] = crate::data_root::ELECTRON_DATA_DIRS;
    match channel {
        BuildChannel::Prod => prod,
        BuildChannel::Beta => beta,
        BuildChannel::Dev => dev,
    }
}

/// The identifier the operating system knows the application by that `file` lies in, by which it keeps what the user
/// allowed it. `None` for a file of no application, and where applications have none.
pub fn bundle_identifier(file: &Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let bundle = file.ancestors().find(|folder| folder.extension().is_some_and(|kind| kind == "app"))?;
        rune_update::macos::bundle::bundle_info(bundle).ok().map(|info| info.id).filter(|id| !id.is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        None
    }
}

/// The program that runs now, as the operating system names it.
pub fn own_executable() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// The file name of the descriptor, beside the launcher.
pub const WINDOWS_LAUNCHER_DESCRIPTOR: &str = "launcher.json";
const DESCRIPTOR_VERSION: u32 = 1;

/// Why a launcher descriptor is not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum LauncherDescriptorError {
    #[error("the launcher descriptor is not valid JSON of the known shape")]
    Malformed,
    #[error("the launcher descriptor has an unsupported version")]
    UnsupportedVersion,
    #[error("the launcher descriptor does not name a library beside the launcher")]
    Library,
    #[error("the launcher descriptor does not name an exported function")]
    EntryPoint,
}

/// What the Windows launcher loads and calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowsLauncherDescriptor {
    library: String,
    entry_point: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DescriptorText {
    schema_version: u32,
    library: String,
    entry_point: String,
}

impl WindowsLauncherDescriptor {
    /// Reads a descriptor. The library is one plain `.dll` name, so nothing in it can lead out of the
    /// folder of the launcher.
    pub fn parse(bytes: &[u8]) -> Result<Self, LauncherDescriptorError> {
        let text: DescriptorText = serde_json::from_slice(bytes).map_err(|_| LauncherDescriptorError::Malformed)?;
        if text.schema_version != DESCRIPTOR_VERSION {
            return Err(LauncherDescriptorError::UnsupportedVersion);
        }
        let named = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
        let stem = text.library.strip_suffix(".dll").ok_or(LauncherDescriptorError::Library)?;
        if stem.is_empty() || !stem.bytes().all(named) {
            return Err(LauncherDescriptorError::Library);
        }
        let letters = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        if !text.entry_point.bytes().all(letters)
            || !text.entry_point.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        {
            return Err(LauncherDescriptorError::EntryPoint);
        }
        Ok(Self { library: text.library, entry_point: text.entry_point })
    }

    /// The library, by its whole path in the launcher's own `folder`. It is never looked up by name: the
    /// search order of Windows would take one of the same name from the working directory.
    pub fn library_in(&self, folder: &Path) -> PathBuf {
        folder.join(&self.library)
    }

    pub fn entry_point(&self) -> &str {
        &self.entry_point
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let base = std::env::temp_dir().join(format!("cp-packaging-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        Scratch(std::fs::canonicalize(&base).unwrap())
    }

    fn program(at: &Path) -> PathBuf {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, "").unwrap();
        at.to_path_buf()
    }

    /// The names are those the installations are packed under, which another system does not find: Windows runs what
    /// ends with `.exe`, and has Python and npm one folder higher.
    #[test]
    fn every_program_an_installation_carries_has_the_name_its_system_runs_it_by() {
        let of = |system| {
            let PackedPrograms { uv, uvx, npm, office_python, computer_driver } = PackedPrograms::of(system);
            ([uv, uvx, office_python, computer_driver], npm)
        };
        assert_eq!(
            of(HostTarget::Windows),
            (
                ["uv.exe", "uvx.exe", "office-runtime/python.exe", "cua-driver/cua-driver.exe"],
                "node/node_modules/npm/bin"
            )
        );
        let elsewhere = ["uv", "uvx", "office-runtime/bin/python3", "cua-driver/cua-driver"];
        assert_eq!(of(HostTarget::MacOs), (elsewhere, "node/lib/node_modules/npm/bin"));
    }

    #[test]
    fn an_application_finds_its_resources_in_its_bundle_or_beside_the_program() {
        let base = scratch("layouts");
        let bundled = program(&base.0.join("Code Puppy.app/Contents/MacOS/codepuppy-desktop"));
        assert_eq!(packaged_resources(&bundled), Some(base.0.join("Code Puppy.app/Contents/Resources")));
        let flat = program(&base.0.join("Code Puppy/codepuppy-desktop"));
        assert_eq!(packaged_resources(&flat), None, "a program that was built and not installed");
        program(&base.0.join("Code Puppy").join(WINDOWS_LAUNCHER_DESCRIPTOR));
        assert_eq!(packaged_resources(&flat), Some(base.0.join("Code Puppy")));
        // Only the whole shape of a bundle is one.
        let lookalike = program(&base.0.join("other/MacOS/codepuppy-desktop"));
        assert_eq!(packaged_resources(&lookalike), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_program_leads_to_the_bundle_it_lies_in() {
        let base = scratch("link");
        let bundled = program(&base.0.join("App.app/Contents/MacOS/codepuppy-desktop"));
        let link = base.0.join("codepuppy");
        std::os::unix::fs::symlink(&bundled, &link).unwrap();
        assert_eq!(packaged_resources(&link), Some(base.0.join("App.app/Contents/Resources")));
        assert_eq!(packaged_resources(&base.0.join("missing")), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_installed_application_with_the_data_of_the_user_has_the_system_do_something_for_it() {
        let base = scratch("installed");
        let own = default_data_root(BuildChannel::Prod).unwrap();
        // This program lies in no application, whatever data it uses.
        assert_eq!(installed_program(own_executable().unwrap(), &own), None);
        let lies = |place: &str| program(&base.0.join(place).join("Check.app/Contents/MacOS/Check"));
        let installed = lies("Applications");
        assert_eq!(installed_program(installed.clone(), &own), Some(installed.clone()));
        assert_eq!(installed_program(lies("AppTranslocation/1234/d"), &own), None, "gone with this start");
        let root = codepuppy_contracts::layout::DataRoot::new(base.0.join("data")).unwrap();
        let other = DataRootLayout { channel: BuildChannel::Prod, root };
        assert_eq!(installed_program(installed, &other), None, "a check on data of its own");
    }

    fn descriptor(library: &str, entry_point: &str) -> Result<WindowsLauncherDescriptor, LauncherDescriptorError> {
        let text = serde_json::json!({ "schemaVersion": 1, "library": library, "entryPoint": entry_point });
        WindowsLauncherDescriptor::parse(text.to_string().as_bytes())
    }

    #[test]
    fn a_launcher_loads_one_named_library_of_its_own_folder() {
        let read = descriptor("codepuppy_desktop.dll", "codepuppy_desktop_main").unwrap();
        assert_eq!(read.library_in(Path::new("/install")), Path::new("/install").join("codepuppy_desktop.dll"));
        assert_eq!(read.entry_point(), "codepuppy_desktop_main");
        let outside = ["..\\evil.dll", "../evil.dll", "C:evil.dll", "\\\\host\\evil.dll", "a.dll:b.dll", ".dll"];
        for library in outside.into_iter().chain(["codepuppy_desktop.exe", "codepuppy_desktop", ""]) {
            assert_eq!(descriptor(library, "main"), Err(LauncherDescriptorError::Library), "{library:?}");
        }
        for entry_point in ["", "1main", "main;", "main main"] {
            assert_eq!(descriptor("a.dll", entry_point), Err(LauncherDescriptorError::EntryPoint), "{entry_point:?}");
        }
        let later = br#"{"schemaVersion":2,"library":"a.dll","entryPoint":"main"}"#;
        assert_eq!(WindowsLauncherDescriptor::parse(later), Err(LauncherDescriptorError::UnsupportedVersion));
        let more = br#"{"schemaVersion":1,"library":"a.dll","entryPoint":"main","searchPath":"C:/"}"#;
        assert_eq!(WindowsLauncherDescriptor::parse(more), Err(LauncherDescriptorError::Malformed));
    }
}
