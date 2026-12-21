//! The single isolated web surface carrier port (E1). Business and page code never use a
//! web view library directly; they open one of four closed profiles here.

use codepuppy_contracts::entities::{AccountEpoch, McpAppViewId, WebSurfaceProfile};

/// Request to open an isolated web surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSurfaceRequest {
    pub profile: WebSurfaceProfile,
    pub account_epoch: AccountEpoch,
    pub view: Option<McpAppViewId>,
}

/// Handle of an open surface; closing releases it exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WebSurfaceHandle(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WebSurfaceError {
    #[error("web surface profile {0:?} is not available in this build")]
    Unavailable(WebSurfaceProfile),
    #[error("the surface was already closed")]
    AlreadyClosed,
}

/// Opens and closes isolated web surfaces.
pub trait WebSurfaceCarrier: Send + Sync {
    fn open(&self, request: &WebSurfaceRequest) -> Result<WebSurfaceHandle, WebSurfaceError>;
    fn close(&self, handle: WebSurfaceHandle) -> Result<(), WebSurfaceError>;
}

/// Carrier of a build without web surfaces: every open is refused by name.
#[derive(Debug, Default)]
pub struct UnavailableWebSurfaces;

impl WebSurfaceCarrier for UnavailableWebSurfaces {
    fn open(&self, request: &WebSurfaceRequest) -> Result<WebSurfaceHandle, WebSurfaceError> {
        Err(WebSurfaceError::Unavailable(request.profile))
    }

    fn close(&self, _handle: WebSurfaceHandle) -> Result<(), WebSurfaceError> {
        Err(WebSurfaceError::AlreadyClosed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_carrier_refuses_every_profile_by_name() {
        let carrier = UnavailableWebSurfaces;
        for profile in WebSurfaceProfile::ALL {
            let request = WebSurfaceRequest { profile, account_epoch: AccountEpoch::new(1), view: None };
            assert_eq!(carrier.open(&request), Err(WebSurfaceError::Unavailable(profile)));
        }
    }
}
