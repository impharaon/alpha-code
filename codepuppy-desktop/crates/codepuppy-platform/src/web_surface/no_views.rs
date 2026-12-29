//! A system whose web views this build has no implementation for: none is drawn, so none is opened.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use codepuppy_contracts::entities::WebSurfaceProfile;
use raw_window_handle::HasWindowHandle;

use super::WebSurfaceHandle;
use super::page::{Order, StoreId};

pub(super) fn draws(_profile: WebSurfaceProfile) -> bool {
    false
}

pub(super) fn lays_out() -> bool {
    false
}

pub(super) fn draws_formulas() -> bool {
    false
}

pub(super) fn runs() -> bool {
    false
}

pub(super) fn version() -> String {
    String::new()
}

pub(super) fn give(_order: Order) {}

pub(super) fn host(_handle: WebSurfaceHandle, _container: &dyn HasWindowHandle) {}

pub(super) fn application_draws() -> bool {
    false
}

pub(super) fn application_ends() {}

pub(super) fn between_events(_delay: Duration, _work: impl FnOnce() + 'static) {}

pub(super) fn storage() -> Option<PathBuf> {
    None
}

pub(super) fn stores() -> io::Result<Vec<(StoreId, PathBuf)>> {
    Ok(Vec::new())
}

pub(super) fn remove_store(_store: StoreId) -> bool {
    true
}
