//! The notification center through the window toolkit. Its Windows half has not run yet.

use rune_notify::{Click, Identity, Notification, Permission, PermissionOptions};

use super::{Notice, NotificationPermission, NotificationTarget};
use crate::system::SystemFailure;

type Said = Result<NotificationPermission, SystemFailure>;

/// A click on something else than what this application posts today only brings it forward.
pub(super) fn target_of(click: &Click) -> Option<NotificationTarget> {
    NotificationTarget::read(|key| click.get(key))
}

/// Windows learns here who posts; a Mac reads it from the bundle.
pub(super) fn connect(
    identifier: &str,
    name: &str,
    chosen: impl Fn(NotificationTarget) + Send + Sync + 'static,
) -> Result<(), SystemFailure> {
    rune_notify::register(&Identity::new(identifier, name)).map_err(|_| SystemFailure::Unknown)?;
    rune_notify::on_click(move |click| {
        if let Some(target) = target_of(&click) {
            chosen(target);
        }
    });
    Ok(())
}

fn named(permission: Permission) -> Said {
    match permission {
        Permission::Allowed => Ok(NotificationPermission::Allowed),
        Permission::Provisional => Ok(NotificationPermission::Quiet),
        Permission::NotDetermined => Ok(NotificationPermission::NotAsked),
        Permission::Denied => Ok(NotificationPermission::Denied),
        _ => Err(SystemFailure::Unsupported),
    }
}

pub(super) fn permission(said: Box<dyn FnOnce(Said) + Send>) {
    rune_notify::permission(move |permission| said(named(permission)));
}

/// With the sound, which the system would not play for notifications it was not asked to play it for.
pub(super) fn ask(answered: Box<dyn FnOnce(NotificationPermission) + Send>) {
    rune_notify::request_permission_with_options(PermissionOptions::new().sound(true), move |permission| {
        if let Ok(permission) = named(permission) {
            answered(permission);
        }
    });
}

pub(super) fn as_posted(notice: &Notice) -> Notification {
    let named = Notification::new(notice.id.as_str(), notice.title.as_str()).body(notice.body.as_str());
    let grouped = notice.group.iter().fold(named.sound(notice.sound), |posted, group| posted.group(group.as_str()));
    notice.target.written().into_iter().fold(grouped, |posted, (key, value)| posted.info(key, value))
}

pub(super) fn post(notice: &Notice) -> bool {
    rune_notify::post(&as_posted(notice))
}

pub(super) fn remove(ids: &[&str]) {
    rune_notify::remove(ids);
}

pub(super) fn open_settings() -> Result<(), SystemFailure> {
    rune_notify::open_settings()
        .map_err(|error| if error.is_unsupported() { SystemFailure::Unsupported } else { SystemFailure::Unknown })
}
