//! The account domain's need to seal login credentials with the operating-system key store
//! (ADR-052). `codepuppy-platform` implements [`CredentialSealer`]; the composition root injects
//! it into the credential store, which only writes and reads the sealed bytes.

/// Failure of the operating-system key store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum SealError {
    #[error("no operating-system key store is available")]
    Unavailable,
    /// What asks it did not even start: nobody was asked to unlock anything, and the next try may do better.
    #[error("the operating-system key store was not asked")]
    NotAsked,
    #[error("the sealed bytes could not be opened")]
    Unreadable,
}

/// Seals and opens login credentials with the operating-system key store.
pub trait CredentialSealer: Send + Sync {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError>;
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError>;

    /// Opens every sealed payload in `sealed` in a single pass so key-store backed sealers read
    /// their master key at most once. Returns an error of its own when the key store itself cannot
    /// be reached.
    fn open_many(&self, sealed: &[Vec<u8>]) -> Result<Vec<Result<Vec<u8>, SealError>>, SealError> {
        let mut opened = Vec::with_capacity(sealed.len());
        for bytes in sealed {
            match self.open(bytes) {
                Ok(plain) => opened.push(Ok(plain)),
                Err(error @ (SealError::Unavailable | SealError::NotAsked)) => return Err(error),
                Err(SealError::Unreadable) => opened.push(Err(SealError::Unreadable)),
            }
        }
        Ok(opened)
    }
}

/// A build without an operating-system key store: nothing can be sealed or opened.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailableSealer;

impl CredentialSealer for UnavailableSealer {
    fn seal(&self, _plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        Err(SealError::Unavailable)
    }

    fn open(&self, _sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        Err(SealError::Unavailable)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn without_a_key_store_nothing_is_sealed_or_opened() {
        assert_eq!(UnavailableSealer.seal(b"token"), Err(SealError::Unavailable));
        assert_eq!(UnavailableSealer.open(b"sealed"), Err(SealError::Unavailable));
    }
}
