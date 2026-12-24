//! What the desktop asks of the operating system beside windows, files and processes, one narrow port for
//! each: `scheduled_wake` starts it when it is due.
//!
//! None of them decides anything. What the system refuses keeps its kind, so that a domain can offer the
//! way out that fits it. Every call may take as long as the system likes: it is made on a lane, never by a
//! frame.

use std::io;

pub mod scheduled_wake;

/// Why the system did not do what it was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum SystemFailure {
    /// The user, an administrator or the system does not permit it.
    #[error("it is not permitted")]
    NotPermitted,
    /// This system, or this way of running the program, does not have it.
    #[error("it is not supported here")]
    Unsupported,
    /// What it was asked for is not there, or not any more.
    #[error("it is not there")]
    Gone,
    /// The disk is full or fails.
    #[error("the device is full or fails")]
    Device,
    /// The system did not say why.
    #[error("the system did not say why")]
    Unknown,
}

impl From<&io::Error> for SystemFailure {
    fn from(error: &io::Error) -> Self {
        use io::ErrorKind as Kind;
        match error.kind() {
            Kind::PermissionDenied | Kind::ReadOnlyFilesystem => Self::NotPermitted,
            Kind::Unsupported => Self::Unsupported,
            Kind::NotFound | Kind::NotADirectory => Self::Gone,
            Kind::StorageFull | Kind::QuotaExceeded | Kind::FileTooLarge => Self::Device,
            // What a failing disk answers has no kind of its own.
            #[cfg(unix)]
            _ if error.raw_os_error() == Some(EIO) => Self::Device,
            _ => Self::Unknown,
        }
    }
}

impl From<io::Error> for SystemFailure {
    fn from(error: io::Error) -> Self {
        Self::from(&error)
    }
}

/// `EIO`, the same number on every Unix.
#[cfg(unix)]
const EIO: i32 = 5;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_of_the_system_keeps_its_kind() {
        for (kind, failure) in [
            (io::ErrorKind::PermissionDenied, SystemFailure::NotPermitted),
            (io::ErrorKind::ReadOnlyFilesystem, SystemFailure::NotPermitted),
            (io::ErrorKind::Unsupported, SystemFailure::Unsupported),
            (io::ErrorKind::NotFound, SystemFailure::Gone),
            (io::ErrorKind::StorageFull, SystemFailure::Device),
            (io::ErrorKind::QuotaExceeded, SystemFailure::Device),
            (io::ErrorKind::Other, SystemFailure::Unknown),
        ] {
            assert_eq!(SystemFailure::from(io::Error::from(kind)), failure, "{kind:?}");
        }
        #[cfg(unix)]
        assert_eq!(SystemFailure::from(io::Error::from_raw_os_error(EIO)), SystemFailure::Device);
    }
}
