//! What the desktop asks of the operating system beside windows, files and processes, one narrow port for
//! each: `scheduled_wake` starts it when it is due and `app_update` puts a newer release in its place.
//!
//! None of them decides anything. What the system refuses keeps its kind, so that a domain can offer the
//! way out that fits it. Every call may take as long as the system likes: it is made on a lane, never by a
//! frame.

pub mod app_update;
pub mod scheduled_wake;

pub use codepuppy_contracts::system::SystemFailure;
