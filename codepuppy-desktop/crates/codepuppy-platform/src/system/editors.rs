//! The editors a text file can be handed to (`EDITOR_APPS`, `packages/ui-mac/src/shared/editor-apps.ts`), and
//! which of them this computer has. An application is what its own `Info.plist` says it is; where the search of
//! the system or its usual place led to is only where to look.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// The identifiers of the editors and their names, in the order they are offered in.
pub const EDITORS: [(&str, &str); 8] = [
    ("com.microsoft.VSCode", "Visual Studio Code"),
    ("com.todesktop.230313mzl4w4u92", "Cursor"),
    ("dev.zed.Zed", "Zed"),
    ("com.sublimetext.4", "Sublime Text"),
    ("com.apple.dt.Xcode", "Xcode"),
    ("com.jetbrains.intellij", "IntelliJ IDEA"),
    ("com.jetbrains.WebStorm", "WebStorm"),
    ("com.jetbrains.pycharm", "PyCharm"),
];

/// How long the system may take to answer one question.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);
const ANSWER_MOST: usize = 64 * 1024;
/// More than the icon file of any application has.
const ICON_MOST: u64 = 16 * 1024 * 1024;

/// An editor this computer has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledEditor {
    pub id: &'static str,
    pub name: &'static str,
    /// Its icon as a PNG, when it has one.
    pub icon: Option<Vec<u8>>,
}

/// The editors that are here, in the order of [`EDITORS`]. Only macOS names an application by an identifier.
pub(super) fn installed() -> Vec<InstalledEditor> {
    if host_target() != HostTarget::MacOs {
        return Vec::new();
    }
    let folders = [Some(PathBuf::from("/Applications")), crate::user_home().ok().map(|home| home.join("Applications"))];
    let wanted: Vec<String> = EDITORS.iter().map(|(id, _)| format!("kMDItemCFBundleIdentifier == \"{id}\"")).collect();
    let found = answer("/usr/bin/mdfind", &[&wanted.join(" || ")]).unwrap_or_default();
    among(&found.lines().map(PathBuf::from).collect::<Vec<_>>(), &folders.into_iter().flatten().collect::<Vec<_>>())
}

/// The editors among the applications at `found` and those that have the name of one in `folders`.
fn among(found: &[PathBuf], folders: &[PathBuf]) -> Vec<InstalledEditor> {
    let found: Vec<(String, &PathBuf)> =
        found.iter().filter_map(|app| Some((said_of(app, "CFBundleIdentifier")?, app))).collect();
    let installed = |(id, name): (&'static str, &'static str)| {
        let named = folders.iter().map(|folder| folder.join(format!("{name}.app")));
        let app = found.iter().find(|(is, _)| is == id).map(|(_, app)| (*app).clone()).or_else(|| {
            named.into_iter().find(|app| app.exists() && said_of(app, "CFBundleIdentifier").as_deref() == Some(id))
        })?;
        Some(InstalledEditor { id, name, icon: icon_of(&app) })
    };
    EDITORS.into_iter().filter_map(installed).collect()
}

/// What `program` prints when it goes well.
fn answer(program: &str, args: &[&str]) -> Option<String> {
    let args = args.iter().map(Into::into).collect();
    let tool = ToolRun {
        program: Path::new(program),
        args,
        stdin: Vec::new(),
        timeout: ANSWERS_WITHIN,
        stdout_cap: ANSWER_MOST,
    };
    let said = run(tool).ok().filter(|said| said.status.success())?;
    String::from_utf8(said.stdout).ok()
}

/// What the application at `app` says of itself under `key`.
fn said_of(app: &Path, key: &str) -> Option<String> {
    let facts = app.join("Contents/Info.plist");
    let said = answer("/usr/bin/plutil", &["-extract", key, "raw", "-o", "-", facts.to_str()?])?;
    Some(said.trim().to_owned()).filter(|said| !said.is_empty())
}

fn icon_of(app: &Path) -> Option<Vec<u8>> {
    let name = said_of(app, "CFBundleIconFile")?;
    let name = if name.ends_with(".icns") { name } else { format!("{name}.icns") };
    let file = app.join("Contents/Resources").join(name);
    if fs::metadata(&file).ok()?.len() > ICON_MOST {
        return None;
    }
    png_in(&fs::read(&file).ok()?).map(<[u8]>::to_vec)
}

/// The picture of an icon file (`icns`) that suits a line of text best: 64 pixels a side, or the next one there
/// is. An icon file is a row of pictures, each behind its kind and its length.
fn png_in(icns: &[u8]) -> Option<&[u8]> {
    /// 64, 32, 128 and 256 pixels a side.
    const KINDS: [&[u8; 4]; 7] = [b"ic12", b"icp6", b"ic11", b"icp5", b"ic07", b"ic13", b"ic08"];
    let mut rest = icns.strip_prefix(b"icns")?.get(4..)?;
    let mut best: Option<(usize, &[u8])> = None;
    while let Some((kind, length)) = rest.first_chunk::<4>().zip(rest.get(4..8)?.first_chunk::<4>()) {
        let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        let picture = rest.get(8..length)?;
        let rank = KINDS.iter().position(|known| *known == kind).filter(|_| picture.starts_with(b"\x89PNG"));
        if let Some(rank) = rank.filter(|rank| best.is_none_or(|(best, _)| *rank < best)) {
            best = Some((rank, picture));
        }
        rest = rest.get(length..)?;
        if rest.is_empty() {
            break;
        }
    }
    best.map(|(_, picture)| picture)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn picture(kind: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
        let length = u32::try_from(bytes.len() + 8).unwrap();
        [&kind[..], &length.to_be_bytes(), bytes].concat()
    }

    fn icns(pictures: &[Vec<u8>]) -> Vec<u8> {
        picture(b"icns", &pictures.concat())
    }

    #[test]
    fn the_picture_that_suits_a_line_of_text_is_taken_out_of_an_icon_file() {
        let png = |name: &str| [b"\x89PNG", name.as_bytes()].concat();
        let large = picture(b"ic08", &png("256"));
        let small = picture(b"ic11", &png("32"));
        let old = picture(b"il32", b"raw");
        let file = icns(&[old.clone(), large.clone(), small.clone()]);
        assert_eq!(png_in(&file), Some(&png("32")[..]));
        assert_eq!(png_in(&icns(std::slice::from_ref(&large))), Some(&png("256")[..]));
        assert_eq!(png_in(&icns(&[old, picture(b"ic12", b"jpeg 2000")])), None);
        for broken in [&b""[..], b"icns", b"PNG?", &file[..file.len() - 1]] {
            assert_eq!(png_in(broken), None, "{broken:?}");
        }
    }

    /// An application is the one its own `Info.plist` names, wherever it was found and whatever it is called.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_editor_is_the_application_that_says_so_itself() {
        let folder = std::env::temp_dir().join(format!("codepuppy-editors-{}", std::process::id()));
        let app = |place: &str, id: &str| {
            let app = folder.join(place);
            fs::create_dir_all(app.join("Contents/Resources")).unwrap();
            let facts = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
                 <key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleIconFile</key><string>app</string>\
                 </dict></plist>"
            );
            fs::write(app.join("Contents/Info.plist"), facts).unwrap();
            app
        };
        let applications = folder.join("Applications");
        let zed = app("elsewhere/Zed Preview.app", "dev.zed.Zed");
        fs::write(zed.join("Contents/Resources/app.icns"), icns(&[picture(b"ic12", b"\x89PNG")])).unwrap();
        app("Applications/Cursor.app", "com.todesktop.230313mzl4w4u92");
        app("Applications/Xcode.app", "org.example.not-xcode");
        let found = among(&[folder.join("gone.app"), zed], &[applications]);
        let found: Vec<(&str, &str, Option<&[u8]>)> =
            found.iter().map(|editor| (editor.id, editor.name, editor.icon.as_deref())).collect();
        let cursor = ("com.todesktop.230313mzl4w4u92", "Cursor", None);
        assert_eq!(found, [cursor, ("dev.zed.Zed", "Zed", Some(&b"\x89PNG"[..]))]);
        fs::remove_dir_all(&folder).unwrap();
    }
}
