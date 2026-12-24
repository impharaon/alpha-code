//! No other system is a product target.

use super::{Notice, NotificationPermission, NotificationTarget};
use crate::system::SystemFailure;

pub(super) fn connect(_: &str, _: &str, _: impl Fn(NotificationTarget)) -> Result<(), SystemFailure> {
    Ok(())
}

pub(super) fn permission(said: Box<dyn FnOnce(Result<NotificationPermission, SystemFailure>) + Send>) {
    said(Err(SystemFailure::Unsupported));
}

pub(super) fn ask(_: Box<dyn FnOnce(NotificationPermission) + Send>) {}

pub(super) fn post(_: &Notice) -> bool {
    false
}

pub(super) fn remove(_: &[&str]) {}

pub(super) fn open_settings() -> Result<(), SystemFailure> {
    Err(SystemFailure::Unsupported)
}
