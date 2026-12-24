//! What only the window toolkit has of the operating system: starting at login, keeping the computer awake,
//! sleep and lock, a picture on the clipboard, and what a refused dialog or share sheet means.
//!
//! The dialogs for files and folders and the share sheet belong to a handler's [`Tx`]: `open_files`,
//! `open_folder`, `save_file`, `share`. Everything that needs no window is in `codepuppy_platform::system`,
//! with the same kinds of failure. [`LoginItemPort`] and [`KeptAwake`] are used on a lane.

use codepuppy_contracts::system::SystemFailure;
use rune::login_item::{self, LoginItemError, LoginItemStatus};
use rune::{
    ClipboardContent, ClipboardImage, CopyError, FileDialogError, KeepAwakeError, KeepAwakeGuard, PowerEvent,
    ShareError, Tx,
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
/// more than the 32 MB a clipboard takes: the pixels are not made smaller, so that is a picture of 8 megapixels.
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
