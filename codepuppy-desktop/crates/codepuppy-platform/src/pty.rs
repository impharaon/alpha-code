//! Terminal sessions as the host and a PTY backend share them (ADR-059: opening a terminal takes its
//! PTY). Nothing here names an operating system. A session runs under one generation of one terminal
//! lease, its output is read as ordered chunks, and releasing it ends the processes it started.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, ResourceLease};

/// Size of a terminal in character cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtySize {
    pub columns: u16,
    pub rows: u16,
}

/// What a terminal session runs.
#[derive(Clone, PartialEq, Eq)]
pub struct PtySessionSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub working_dir: PathBuf,
    /// The whole environment of the session; nothing of the parent's passes unless named here.
    pub env: Vec<(OsString, OsString)>,
    pub size: PtySize,
}

impl std::fmt::Debug for PtySessionSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Arguments and values may be secrets; only the argument count and variable names are shown.
        let names: Vec<_> = self.env.iter().map(|(name, _)| name).collect();
        f.debug_struct("PtySessionSpec")
            .field("program", &self.program)
            .field("args", &self.args.len())
            .field("working_dir", &self.working_dir)
            .field("env", &names)
            .field("size", &self.size)
            .finish()
    }
}

/// Names the session of one lease generation, so a stale handle never reaches the session of a later
/// holder of the same lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PtySessionHandle {
    pub lease: LeaseId,
    pub generation: LeaseGeneration,
}

impl From<&ResourceLease> for PtySessionHandle {
    fn from(lease: &ResourceLease) -> Self {
        Self { lease: lease.lease_id, generation: lease.generation }
    }
}

/// Bytes a session wrote to its terminal. Chunks of one session count up from 0 without a gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtyOutputChunk {
    pub sequence: u64,
    pub bytes: Vec<u8>,
}

/// Why a terminal operation did not take place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PtyError {
    #[error("the terminal could not be started: {0}")]
    Spawn(io::ErrorKind),
    #[error("no terminal runs under this lease generation")]
    UnknownSession,
    #[error("the terminal could not be read, written or resized: {0}")]
    Io(io::ErrorKind),
}

/// Runs terminal sessions and owns their processes. One session never affects another's.
pub trait PtySupervisor: Send + Sync {
    /// Starts `spec` under `lease`.
    fn open(&self, lease: &ResourceLease, spec: &PtySessionSpec) -> Result<PtySessionHandle, PtyError>;

    /// Hands `input` to the session as typed.
    fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError>;

    fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError>;

    /// The output since the last call, in order; empty when there is none. Never waits for more.
    fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError>;

    /// Takes the session away and returns at once: `session` names nothing afterwards. Every process
    /// it started is told that its terminal closed and is ended forcibly once `grace` has passed, off
    /// the calling thread, which may be the one that draws.
    fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError>;

    /// Ends every session, those still ending after a release included, for the end of the
    /// application. Waits until `deadline` at most and returns how many may still have a process
    /// running then.
    fn shutdown(&self, deadline: Instant) -> usize;
}

#[cfg(test)]
mod tests {
    use codepuppy_contracts::primitives::LeaseOwner;

    use super::*;

    #[test]
    fn a_handle_names_one_generation_of_its_lease() {
        let lease = |generation| ResourceLease {
            lease_id: LeaseId::new(7),
            owner: LeaseOwner::Application,
            generation: LeaseGeneration::new(generation),
        };
        assert_eq!(PtySessionHandle::from(&lease(1)), PtySessionHandle::from(&lease(1)));
        assert_ne!(PtySessionHandle::from(&lease(1)), PtySessionHandle::from(&lease(2)));
    }

    #[test]
    fn a_printed_spec_shows_no_argument_and_no_environment_value() {
        let spec = PtySessionSpec {
            program: PathBuf::from("shell"),
            args: vec![OsString::from("argument-secret")],
            working_dir: PathBuf::from("project"),
            env: vec![(OsString::from("TOKEN"), OsString::from("value-secret"))],
            size: PtySize { columns: 80, rows: 24 },
        };
        let printed = format!("{spec:?}");
        assert!(printed.contains("TOKEN") && !printed.contains("secret"), "{printed}");
    }
}
