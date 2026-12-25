//! What the adapters of the operating system answer with when it does not do what it was asked. The
//! platform crate and the window's side share it, and a domain offers the way out that fits the kind.

use std::io;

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
    /// Something else has the name by now.
    #[error("the name is taken")]
    Taken,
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
            Kind::AlreadyExists => Self::Taken,
            Kind::StorageFull | Kind::QuotaExceeded | Kind::FileTooLarge => Self::Device,
            // What a failing disk answers has no kind of its own.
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

/// `EIO`, the same number on every Unix. On Windows it is a refusal and has a kind.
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
            (io::ErrorKind::AlreadyExists, SystemFailure::Taken),
            (io::ErrorKind::StorageFull, SystemFailure::Device),
            (io::ErrorKind::QuotaExceeded, SystemFailure::Device),
            (io::ErrorKind::Other, SystemFailure::Unknown),
        ] {
            assert_eq!(SystemFailure::from(io::Error::from(kind)), failure, "{kind:?}");
        }
        let failing = io::Error::from_raw_os_error(EIO);
        assert!(matches!(SystemFailure::from(failing), SystemFailure::Device | SystemFailure::NotPermitted));
    }
}
