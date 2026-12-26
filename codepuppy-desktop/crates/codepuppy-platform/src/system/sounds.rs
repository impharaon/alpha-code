//! The sounds of the application. The settings have the user hear one before they choose it, and what tells
//! them that an answer is there plays the one they chose.

use super::SystemFailure;

/// What plays a sound of the application.
pub trait SoundPort: Send + Sync {
    /// Plays the sound with the id `sound` once, in the place of one that still plays. It returns when that has
    /// begun.
    fn play(&self, sound: &str) -> Result<(), SystemFailure>;
}
