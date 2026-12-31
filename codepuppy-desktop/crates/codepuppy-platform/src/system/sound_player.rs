//! Plays the sounds of the application with the player of macOS. That plays files, so a sound is written into
//! a folder of the application the first time it is heard.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::SystemFailure;
use super::sounds::SoundPort;
use crate::process::start;
use crate::{HostTarget, host_target};

macro_rules! sounds {
    ($($id:literal),* $(,)?) => {
        &[$(($id, include_bytes!(concat!("../../assets/sounds/", $id, ".aac")))),*]
    };
}

/// The sounds that ship with the application, by their ids: those of the released client
/// (`packages/ui-mac/src/renderer/assets/audio`), so a stored choice keeps its meaning.
pub const SOUNDS: &[(&str, &[u8])] = sounds![
    "alert-01",
    "alert-02",
    "alert-03",
    "alert-04",
    "alert-05",
    "alert-06",
    "alert-07",
    "alert-08",
    "alert-09",
    "alert-10",
    "bip-bop-01",
    "bip-bop-02",
    "bip-bop-03",
    "bip-bop-04",
    "bip-bop-05",
    "bip-bop-06",
    "bip-bop-07",
    "bip-bop-08",
    "bip-bop-09",
    "bip-bop-10",
    "staplebops-01",
    "staplebops-02",
    "staplebops-03",
    "staplebops-04",
    "staplebops-05",
    "staplebops-06",
    "staplebops-07",
    "nope-01",
    "nope-02",
    "nope-03",
    "nope-04",
    "nope-05",
    "nope-06",
    "nope-07",
    "nope-08",
    "nope-09",
    "nope-10",
    "nope-11",
    "nope-12",
    "yup-01",
    "yup-02",
    "yup-03",
    "yup-04",
    "yup-05",
    "yup-06",
];

const PLAYER: &str = "/usr/bin/afplay";

/// Plays one sound at a time.
#[derive(Debug)]
pub struct SoundPlayer {
    player: PathBuf,
    folder: PathBuf,
    plays: Mutex<Option<Child>>,
}

impl SoundPlayer {
    /// Keeps the files in `folder`, which is made when a sound is first heard. `None` where the system has no
    /// player of its own.
    pub fn of_this_system(folder: PathBuf) -> Option<Self> {
        (host_target() == HostTarget::MacOs).then(|| Self::new(PathBuf::from(PLAYER), folder))
    }

    fn new(player: PathBuf, folder: PathBuf) -> Self {
        Self { player, folder, plays: Mutex::default() }
    }

    fn plays(&self) -> MutexGuard<'_, Option<Child>> {
        self.plays.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The file of `sound`, as it ships.
    fn file(&self, sound: &str, ships: &[u8]) -> io::Result<PathBuf> {
        let file = self.folder.join(format!("{sound}.aac"));
        if fs::read(&file).ok().as_deref() != Some(ships) {
            fs::create_dir_all(&self.folder)?;
            fs::write(&file, ships)?;
        }
        Ok(file)
    }
}

/// Ends `playing`, if it still does.
fn end(playing: &mut Option<Child>) {
    if let Some(mut child) = playing.take() {
        child.kill().ok();
        child.wait().ok();
    }
}

impl SoundPort for SoundPlayer {
    fn play(&self, sound: &str) -> Result<(), SystemFailure> {
        let (_, ships) = SOUNDS.iter().find(|(id, _)| *id == sound).ok_or(SystemFailure::Gone)?;
        let mut plays = self.plays();
        end(&mut plays);
        let file = self.file(sound, ships).map_err(|error| SystemFailure::from(&error))?;
        let mut player = Command::new(&self.player);
        player.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        *plays = Some(start(&mut player).map_err(|error| SystemFailure::from(&error))?);
        Ok(())
    }
}

impl Drop for SoundPlayer {
    fn drop(&mut self) {
        end(&mut self.plays());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::*;

    /// A folder that is gone with the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("codepuppy-{name}-{}", std::process::id()));
            fs::remove_dir_all(&folder).ok();
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    /// A program in the place of the player: it writes down what it was to play, and goes on until it is ended.
    fn stand_in(folder: &Path) -> PathBuf {
        let (program, heard) = (folder.join("player"), folder.join("heard"));
        let script = format!("#!/bin/sh\necho \"$$ $1\" >> '{}'\nexec sleep 60\n", heard.display());
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        program
    }

    fn heard(folder: &Path, count: usize) -> Vec<(String, PathBuf)> {
        // The system looks at a program nobody started before, which takes seconds on a busy computer.
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let lines = fs::read_to_string(folder.join("heard")).unwrap_or_default();
            if lines.lines().count() >= count {
                let line = |line: &str| line.split_once(' ').map(|(id, file)| (id.to_owned(), PathBuf::from(file)));
                return lines.lines().filter_map(line).collect();
            }
            assert!(Instant::now() < deadline, "it never played {count}: {lines}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn runs(process: &str) -> bool {
        Command::new("/bin/kill").args(["-0", process]).stderr(Stdio::null()).status().unwrap().success()
    }

    #[test]
    fn a_sound_is_played_from_its_file_and_a_later_one_ends_it() {
        let folder = Folder::new("sound-player");
        let player = SoundPlayer::new(stand_in(folder.path()), folder.path().join("sounds"));
        assert_eq!(player.play("../heard"), Err(SystemFailure::Gone), "nothing but what ships is played");
        assert!(!folder.path().join("sounds").exists());

        player.play("yup-03").unwrap();
        let [(first, file)] = heard(folder.path(), 1).try_into().unwrap();
        let (_, ships) = SOUNDS.iter().find(|(id, _)| *id == "yup-03").unwrap();
        assert_eq!(fs::read(&file).unwrap(), *ships);
        player.play("nope-12").unwrap();
        let (second, _) = heard(folder.path(), 2).remove(1);
        assert!(!runs(&first) && runs(&second));

        // What somebody left in its place is not what is played.
        fs::write(&file, "cut").unwrap();
        player.play("yup-03").unwrap();
        assert_eq!(fs::read(&file).unwrap(), *ships);
        let (third, _) = heard(folder.path(), 3).remove(2);
        drop(player);
        assert!(!runs(&third), "nothing plays after the end of the application");
    }

    #[test]
    fn the_system_knows_how_to_play_every_sound_that_ships() {
        let folder = Folder::new("sounds");
        let player = SoundPlayer::new(PathBuf::from(PLAYER), folder.path().to_path_buf());
        for (id, ships) in SOUNDS {
            let told = Command::new("/usr/bin/afinfo").arg(player.file(id, ships).unwrap()).output().unwrap();
            let told = String::from_utf8_lossy(&told.stdout).into_owned();
            let length = told.lines().find_map(|line| line.strip_prefix("estimated duration: ")?.split(' ').next());
            assert!(length.is_some_and(|length| length.parse::<f64>().unwrap() > 0.0), "{id}: {told}");
        }
    }
}
