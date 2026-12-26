//! Applications that come on a disk image. The image is opened by the system's own tool, for reading only and where
//! the user does not see it; nothing of it runs here.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::assets::AssetFault;
use crate::subprocess::{ToolRun, run, run_while};

const HDIUTIL: &str = "/usr/bin/hdiutil";
const DITTO: &str = "/usr/bin/ditto";
/// Longer than the largest of them takes on a slow disk.
const COPIED_WITHIN: Duration = Duration::from_secs(15 * 60);
const CLOSED_WITHIN: Duration = Duration::from_secs(60);
/// What the tools say of their work is not read.
const SAID_CAP: usize = 64 * 1024;
/// The folder the image is open in, beside the copy.
const OPEN: &str = "image";

fn tool(program: &str, args: Vec<OsString>, within: Duration) -> (ToolRun<'_>, AssetFault) {
    let name = program.rsplit('/').next().unwrap_or_default();
    let fault = AssetFault::Disk(format!("{name} could not do its work on the disk image"));
    (ToolRun { program: Path::new(program), args, stdin: Vec::new(), timeout: within, stdout_cap: SAID_CAP }, fault)
}

/// Copies the folder `item` of the disk image at `image` to `into`, which is not there yet, for as long as `goes_on`.
/// The image is closed again however this ends.
pub fn copy_from_image(
    image: &Path,
    item: &str,
    into: &Path,
    goes_on: &mut dyn FnMut() -> bool,
) -> Result<(), AssetFault> {
    let mut work = |program, args| {
        let (run, fault) = tool(program, args, COPIED_WITHIN);
        run_while(run, goes_on).ok().filter(|done| done.status.success()).map(drop).ok_or(fault)
    };
    let open = into.with_file_name(OPEN);
    fs::create_dir(&open)?;
    let quietly = ["attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint"];
    let attach = quietly.into_iter().map(OsString::from).chain([open.clone().into(), image.into()]).collect();
    let copied = work(HDIUTIL, attach).and_then(|()| work(DITTO, vec![open.join(item).into(), into.into()]));
    let closed = close(&open);
    copied.and(closed)
}

/// Whether a volume is open in `folder`, a folder that is on the disk of its parent otherwise.
#[cfg(unix)]
fn is_open(folder: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let disk = |path: &Path| fs::symlink_metadata(path).map(|found| found.dev()).ok();
    folder.parent().and_then(disk).zip(disk(folder)).is_some_and(|(outside, inside)| outside != inside)
}

#[cfg(not(unix))]
fn is_open(_folder: &Path) -> bool {
    false
}

fn close(open: &Path) -> Result<(), AssetFault> {
    for hard in [false, true] {
        if !is_open(open) {
            break;
        }
        let args = [Some("detach"), hard.then_some("-force")].into_iter().flatten().map(OsString::from);
        run(tool(HDIUTIL, args.chain([open.into()]).collect(), CLOSED_WITHIN).0).ok();
    }
    if is_open(open) {
        return Err(AssetFault::Disk(String::from("the disk image could not be closed")));
    }
    Ok(fs::remove_dir(open)?)
}

/// Removes `folder` with a copy that was given up, and closes the image that is still open in it.
pub fn discard_copy(folder: &Path) -> Result<(), AssetFault> {
    let open: PathBuf = folder.join(OPEN);
    if open.exists() {
        close(&open)?;
    }
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;

    struct Root(PathBuf);

    impl Drop for Root {
        fn drop(&mut self) {
            discard_copy(&self.0.join("copy")).ok();
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn an_application_is_copied_from_its_image_which_is_closed_however_it_ends() {
        let root = std::env::temp_dir().join(format!("cp-image-{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        fs::create_dir_all(root.join("source/Some.app/Contents")).unwrap();
        let root = Root(fs::canonicalize(root).unwrap());
        fs::write(root.0.join("source/Some.app/Contents/program"), "program").unwrap();
        symlink("program", root.0.join("source/Some.app/Contents/link")).unwrap();
        let image = root.0.join("some.dmg");
        let make = ["create", "-quiet", "-fs", "HFS+", "-volname", "cp-image-test", "-srcfolder"];
        let made = Command::new(HDIUTIL).args(make).arg(root.0.join("source")).arg(&image).status().unwrap();
        assert!(made.success());

        let copy = root.0.join("copy");
        fs::create_dir(&copy).unwrap();
        copy_from_image(&image, "Some.app", &copy.join("Some"), &mut || true).unwrap();
        assert_eq!(fs::read_to_string(copy.join("Some/Contents/program")).unwrap(), "program");
        assert_eq!(fs::read_link(copy.join("Some/Contents/link")).unwrap(), Path::new("program"));
        assert!(!copy.join(OPEN).exists(), "the image is closed");
        assert!(copy_from_image(&image, "Other.app", &copy.join("Other"), &mut || true).is_err());
        assert!(!copy.join(OPEN).exists(), "and closed when nothing was copied");
        assert!(copy_from_image(&image, "Some.app", &copy.join("Again"), &mut || false).is_err(), "nobody waits");
        assert!(!is_open(&copy.join(OPEN)));

        // What a process that died left open does not stay.
        fs::create_dir_all(copy.join(OPEN)).unwrap();
        let attach = ["attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint"];
        let open = Command::new(HDIUTIL).args(attach).arg(copy.join(OPEN)).arg(&image).status().unwrap();
        assert!(open.success() && is_open(&copy.join(OPEN)));
        discard_copy(&copy).unwrap();
        assert!(!copy.exists());
    }
}
