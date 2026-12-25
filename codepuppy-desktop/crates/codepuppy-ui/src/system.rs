//! What only the window toolkit has of the operating system: starting at login, keeping the computer awake,
//! sleep and lock, a picture on the clipboard, and what a refused dialog or share sheet means.
//!
//! The dialogs for files and folders and the share sheet belong to a handler's [`Tx`]: `open_files`,
//! `open_folder`, `save_file`, `share`. Everything that needs no window is in `codepuppy_platform::system`,
//! with the same kinds of failure. [`LoginItemPort`] and [`KeptAwake`] are used on a lane.

use std::path::PathBuf;

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::system::SystemFailure;
use rune::login_item::{self, LoginItemError, LoginItemStatus};
use rune::privacy::{self, Permission};
use rune::{
    ClipboardContent, ClipboardImage, CopyError, FileDialogError, FileDialogOptions, KeepAwakeError, KeepAwakeGuard,
    LocalTime, PowerEvent, ShareError, Tx,
};

/// The kind of what the window toolkit refused.
pub trait FailureKind {
    fn kind(&self) -> SystemFailure;
}

impl FailureKind for LoginItemError {
    fn kind(&self) -> SystemFailure {
        match self {
            Self::Denied(_) => SystemFailure::NotPermitted,
            Self::Unsupported(_) => SystemFailure::Unsupported,
            Self::Invalid(_) | Self::Failed(_) => SystemFailure::Unknown,
        }
    }
}

impl FailureKind for KeepAwakeError {
    fn kind(&self) -> SystemFailure {
        match self {
            Self::Unsupported(_) => SystemFailure::Unsupported,
            _ => SystemFailure::Unknown,
        }
    }
}

impl FailureKind for ShareError {
    fn kind(&self) -> SystemFailure {
        match self {
            Self::Unsupported(_) => SystemFailure::Unsupported,
            Self::Empty => SystemFailure::Gone,
            Self::Busy | Self::Failed(_) => SystemFailure::Unknown,
        }
    }
}

/// A dialog that is closed without a choice is no failure.
impl FailureKind for FileDialogError {
    fn kind(&self) -> SystemFailure {
        SystemFailure::Unknown
    }
}

/// Shows the dialog of the system that chooses files. `on_answer` gets none when it is closed without a choice.
pub fn choose_files<S: 'static>(
    tx: &mut Tx,
    title: String,
    on_answer: impl FnOnce(&mut S, Result<Vec<PathBuf>, SystemFailure>, &mut Tx) + 'static,
) {
    let options = FileDialogOptions { title, ..FileDialogOptions::default() };
    tx.open_files(options, move |state, chosen, tx| {
        on_answer(state, chosen.map(Option::unwrap_or_default).map_err(|refused| refused.kind()), tx);
    });
}

/// Shows the dialog of the system that asks where a file named `name` goes, beginning in `directory`.
/// `on_answer` gets none when it is closed without a place.
pub fn choose_place<S: 'static>(
    tx: &mut Tx,
    title: String,
    directory: PathBuf,
    name: String,
    on_answer: impl FnOnce(&mut S, Result<Option<PathBuf>, SystemFailure>, &mut Tx) + 'static,
) {
    let (directory, file_name) = (Some(directory), Some(name));
    let options = FileDialogOptions { title, directory, file_name, ..FileDialogOptions::default() };
    tx.save_file(options, move |state, place, tx| on_answer(state, place.map_err(|refused| refused.kind()), tx));
}

/// Opens `address` where the user reads such pages, or writes such letters. Says whether it is one: an address may
/// as well name a file or a program, and the system would run it.
pub fn open_page(tx: &mut Tx, address: &str) -> bool {
    let begins = |scheme: &&str| address.get(..scheme.len()).is_some_and(|begin| begin.eq_ignore_ascii_case(scheme));
    ["https://", "http://", "mailto:"].iter().any(begins) && tx.open_url(address).is_ok()
}

/// What a program does with the screen only once the user switched it on for this application in the settings of the
/// system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScreenAccess {
    /// Reads the windows of others and acts in them.
    Accessibility,
    Recording,
}

/// Opens the page of the settings where the user switches `access` on. For the first of them the application is put on
/// the list of that page as well, by which the system asks the user itself. Does nothing in a window that is not
/// drawn on the screen.
pub fn show_screen_access(access: ScreenAccess) {
    let permission = match access {
        ScreenAccess::Accessibility => Permission::Accessibility,
        ScreenAccess::Recording => Permission::ScreenRecording,
    };
    if access == ScreenAccess::Accessibility {
        privacy::request(permission, drop);
    }
    // Without the page the answer of the driver still says where it is.
    privacy::open_privacy_settings(permission).ok();
}

/// The date and time the clock of the user showed at `at`. The system is asked for its time zone: never on the
/// thread that draws.
pub fn local_time(at: UtcTimestamp) -> String {
    let LocalTime { year, month, day, hour, minute, second, .. } = LocalTime::at(at.epoch_millis());
    format!("{year}/{month}/{day} {hour:02}:{minute:02}:{second:02}")
}

/// Whether the application starts when the user logs in.
pub trait LoginItemPort: Send + Sync {
    fn state(&self) -> Result<LoginItemState, SystemFailure>;
    /// What it is afterwards: an application the user turned off in the settings of the system waits there
    /// for approval.
    fn turn(&self, on: bool) -> Result<LoginItemState, SystemFailure>;
    /// Opens the page of the system where the user approves it.
    fn open_settings(&self) -> Result<(), SystemFailure>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoginItemState {
    On,
    Off,
    /// Asked for, but the user has to allow it in the settings of the system.
    WaitsForApproval,
}

/// The entry of the running application.
#[derive(Clone, Copy, Debug)]
pub struct SystemLoginItem;

fn login_item_state(status: LoginItemStatus) -> Result<LoginItemState, SystemFailure> {
    match status {
        LoginItemStatus::Enabled => Ok(LoginItemState::On),
        // The system has never heard of an application that was never turned on.
        LoginItemStatus::Disabled | LoginItemStatus::NotFound => Ok(LoginItemState::Off),
        LoginItemStatus::RequiresApproval => Ok(LoginItemState::WaitsForApproval),
        LoginItemStatus::Unsupported => Err(SystemFailure::Unsupported),
    }
}

impl LoginItemPort for SystemLoginItem {
    fn state(&self) -> Result<LoginItemState, SystemFailure> {
        login_item_state(login_item::status())
    }

    fn turn(&self, on: bool) -> Result<LoginItemState, SystemFailure> {
        login_item::set_enabled(on).map_err(|refused| refused.kind()).and_then(login_item_state)
    }

    fn open_settings(&self) -> Result<(), SystemFailure> {
        login_item::open_settings().map_err(|refused| refused.kind())
    }
}

/// While one is held the computer does not go to sleep by itself. The screen may, and it locks as always.
#[derive(Debug)]
#[must_use = "the computer may sleep again as soon as this is dropped"]
pub struct KeptAwake(#[allow(dead_code, reason = "held for its drop")] KeepAwakeGuard);

impl KeptAwake {
    /// `why` is what the system shows a user who asks what keeps the computer awake.
    pub fn hold(why: &str) -> Result<Self, SystemFailure> {
        KeepAwakeGuard::system(why).map(Self).map_err(|refused| refused.kind())
    }
}

/// What happened to the computer or to who sits at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerChange {
    WillSleep,
    /// `for_user` is false when it woke by itself for a moment, with a dark screen.
    Woke {
        for_user: bool,
    },
    /// The screen was locked, or another user took over.
    UserLeft,
    UserIsBack,
}

/// What `App::on_power` hears, in the words of the application.
pub fn power_change(event: PowerEvent) -> Option<PowerChange> {
    match event {
        PowerEvent::WillSleep => Some(PowerChange::WillSleep),
        PowerEvent::DidWake { user } => Some(PowerChange::Woke { for_user: user }),
        PowerEvent::ScreenLocked | PowerEvent::SessionInactive => Some(PowerChange::UserLeft),
        PowerEvent::ScreenUnlocked | PowerEvent::SessionActive => Some(PowerChange::UserIsBack),
        _ => None,
    }
}

/// The PNG with these pixels, four bytes each; `None` when they are not as many as `width` and `height` say, or
/// more than a clipboard takes: 64 megapixels, or 32 MB as a PNG.
/// A large picture takes its time, so this is not for the thread that draws.
pub fn png_of(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    ClipboardImage::from_rgba(width, height, rgba).map(|picture| picture.png().to_vec())
}

/// Puts a picture on the clipboard. `done` hears on a later frame whether the system took it.
/// `Unsupported`: `png` is no picture of that kind, or a larger one than a clipboard takes.
pub fn copy_png<S: 'static>(
    tx: &mut Tx,
    png: Vec<u8>,
    done: impl FnOnce(&mut S, Result<(), SystemFailure>, &mut Tx) + 'static,
) -> Result<(), SystemFailure> {
    let picture = ClipboardImage::from_png(png).ok_or(SystemFailure::Unsupported)?;
    tx.copy_rich_then(ClipboardContent::new("").with_image(picture), |state: &mut S, copied, tx| {
        let copied = match copied {
            // The user has copied something else since.
            Ok(()) | Err(CopyError::Superseded) => Ok(()),
            Err(_) => Err(SystemFailure::Unknown),
        };
        done(state, copied, tx);
    });
    Ok(())
}

#[cfg(test)]
mod tests;
