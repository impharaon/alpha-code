//! A proxy for one purpose: it leads to the destinations of that and to no other.

use std::io;
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::primitives::Redacted;

use super::{
    EgressDecision, EgressDecisionPort, EgressDenyReason, EgressDialer, EgressProxyHost, EgressRequestContext,
    EgressServerLimits, EgressTarget, LoopbackEgressServer, ProxyFence, proxy_address,
};
use crate::crypto::OsSecretSource;

/// Even these are dialled only at public addresses.
struct Only(Vec<EgressTarget>);

impl EgressDecisionPort for Only {
    fn decide(&self, _: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
        if self.0.contains(target) {
            EgressDecision::AllowPublic
        } else {
            EgressDecision::Deny { reason: EgressDenyReason::Undeclared }
        }
    }
}

/// A policy proxy on a port of its own, for whoever has its credential, which nobody had before. It ends when it is
/// dropped.
#[derive(Debug)]
pub struct NarrowProxy {
    server: LoopbackEgressServer,
    credential: Redacted<String>,
}

impl NarrowProxy {
    /// One that connects through `dialer` to `targets` and to nothing else.
    pub fn to(targets: Vec<EgressTarget>, dialer: Arc<dyn EgressDialer>) -> io::Result<Self> {
        // It lives and dies with what it is for, so what its credential was minted under never changes.
        let fence = ProxyFence { account_epoch: AccountEpoch::new(0), engine_generation: EngineGeneration::new(0) };
        let host = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
        let credential = host.mint_engine_lease(fence).map_err(io::Error::other)?.token;
        let server = LoopbackEgressServer::start(host, Arc::new(Only(targets)), dialer, EgressServerLimits::default())?;
        Ok(Self { server, credential })
    }

    pub const fn port(&self) -> u16 {
        self.server.port()
    }

    pub const fn credential(&self) -> &Redacted<String> {
        &self.credential
    }

    /// Where a program of this computer finds it, with the credential.
    pub fn address(&self) -> Redacted<String> {
        proxy_address("127.0.0.1", self.port(), Some(&self.credential))
    }
}
