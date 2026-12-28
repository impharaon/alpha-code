//! What tells the user of something, without a screen and without a loudspeaker.

use std::sync::Mutex;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::notifications::{Notice, NotificationPermission, NotificationPort, Posted};
use codepuppy_platform::system::sounds::SoundPort;

/// Shows and plays nothing, and notes what it was to.
#[derive(Default)]
pub struct Told {
    pub notices: Mutex<Vec<Notice>>,
    pub sounds: Mutex<Vec<String>>,
}

impl NotificationPort for Told {
    fn permission(&self) -> Result<NotificationPermission, SystemFailure> {
        Ok(NotificationPermission::Allowed)
    }

    fn ask(&self, _: Box<dyn FnOnce(NotificationPermission) + Send>) -> Result<(), SystemFailure> {
        panic!("the user has allowed them")
    }

    fn post(&self, notice: &Notice) -> Result<Posted, SystemFailure> {
        self.notices.lock().unwrap().push(notice.clone());
        Ok(Posted::Shown)
    }

    fn remove(&self, _: &[&str]) -> Result<(), SystemFailure> {
        panic!("nothing is taken back")
    }

    fn open_settings(&self) -> Result<(), SystemFailure> {
        panic!("nobody asked for the settings")
    }
}

impl SoundPort for Told {
    fn play(&self, sound: &str) -> Result<(), SystemFailure> {
        self.sounds.lock().unwrap().push(sound.to_owned());
        Ok(())
    }
}
