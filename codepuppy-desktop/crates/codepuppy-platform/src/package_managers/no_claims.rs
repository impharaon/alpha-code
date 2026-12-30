//! Only macOS has the fence a package manager is started outside of, and the messages that say who sent them.

use std::io;
use std::path::Path;
use std::sync::Arc;

use super::{Claim, Grant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProcessIdentity(std::convert::Infallible);

impl ProcessIdentity {
    pub fn of(_pid: u32) -> Option<Self> {
        None
    }

    pub fn has_ended(&self) -> bool {
        match self.0 {}
    }

    pub fn is_above(&self, _peer: &Peer) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Peer(std::convert::Infallible);

pub(super) type Answer = dyn Fn(&Claim, &Peer) -> Grant + Send + Sync;

pub(super) struct ClaimService(std::convert::Infallible);

impl ClaimService {
    pub fn start(_name: &str, _helper: &Path, _answer: Arc<Answer>) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
