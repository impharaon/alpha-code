//! The engines' way out (ADR-051#sandbox, design §4.3 and §4.9): which proxy an engine leaves
//! through, under which fence, and on which loopback port.
//!
//! [`EgressProxyHost`] decides about requests and owns no socket. What serves it on a port is an
//! [`EgressListener`]; without one the engines have no way out, and nothing says they have.

use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{AccountEpoch, EnginePurpose};
use codepuppy_platform::{EgressProxyHost, ProxyFence};

use super::engine::EngineStart;
use crate::runtime::StartFailure;

/// The loopback proxy could not be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the egress proxy is not listening")]
pub struct NotListening;

/// Serves proxies on loopback ports of this computer.
pub trait EgressListener: Send + Sync {
    /// The port on which `proxy` accepts connections now, for the engine of `fence`. A proxy that
    /// is served already keeps its port. Called off the UI thread, before the engine exists.
    fn listen(&self, proxy: &Arc<EgressProxyHost>, fence: ProxyFence) -> Result<u16, NotListening>;
}

/// The proxies of the engines of one host, and the only place that moves their fences.
///
/// The interactive and the automation engine have generations of their own, so each has a proxy of
/// its own: a new interactive engine does not cut off a running automation.
pub struct EngineEgress {
    interactive: Arc<EgressProxyHost>,
    automation: Arc<EgressProxyHost>,
    listener: Option<Arc<dyn EgressListener>>,
    /// Held while a fence moves: the UI thread moves them with the account, a start with its engine.
    moving: Mutex<()>,
}

impl EngineEgress {
    pub fn new(
        interactive: Arc<EgressProxyHost>,
        automation: Arc<EgressProxyHost>,
        listener: Option<Arc<dyn EgressListener>>,
    ) -> Self {
        Self { interactive, automation, listener, moving: Mutex::new(()) }
    }

    pub const fn proxy(&self, purpose: EnginePurpose) -> &Arc<EgressProxyHost> {
        match purpose {
            EnginePurpose::Interactive => &self.interactive,
            EnginePurpose::Automation => &self.automation,
        }
    }

    /// Moves the proxy of `purpose` on to `fence` and returns how many tunnels that revoked, or
    /// `None` when it is past `fence` already: an identity that is gone never comes back.
    pub fn advance(&self, purpose: EnginePurpose, fence: ProxyFence) -> Option<usize> {
        let _moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        let (proxy, order) = (self.proxy(purpose), |fence: ProxyFence| (fence.account_epoch, fence.engine_generation));
        (order(fence) >= order(proxy.current_fence())).then(|| proxy.advance_fence(fence).len())
    }

    /// Ends every lease and tunnel of the earlier account. Returns how many tunnels that revoked.
    pub fn account_changed(&self, account_epoch: AccountEpoch) -> usize {
        let _moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        [&self.interactive, &self.automation]
            .into_iter()
            .map(|proxy| proxy.advance_fence(ProxyFence { account_epoch, ..proxy.current_fence() }).len())
            .sum()
    }

    /// The port the engine of `start` leaves through: it accepts connections, under the identity of
    /// that engine, before the engine is started. `None` without a listener.
    pub fn port_for(&self, start: &EngineStart) -> Result<Option<u16>, StartFailure> {
        let fence = ProxyFence { account_epoch: start.account_epoch, engine_generation: start.generation };
        self.advance(start.purpose, fence).ok_or_else(|| StartFailure::clean("engine-start-superseded"))?;
        let Some(listener) = &self.listener else { return Ok(None) };
        let port = listener.listen(self.proxy(start.purpose), fence);
        port.map(Some).map_err(|NotListening| StartFailure::clean("engine-egress-unavailable"))
    }
}
