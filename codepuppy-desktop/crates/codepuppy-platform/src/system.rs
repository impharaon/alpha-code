//! What the desktop asks of the operating system beside windows, files and processes, one narrow port for
//! each: `scheduled_wake` starts it when it is due, `app_update` puts a newer release in its place,
//! `notifications` tells the user something, `logs` packs the logs, `files` hands files to other applications,
//! `editors` knows which of them edit text, `sounds` plays the sounds of the application and `command_line` is
//! the command in a terminal. `version` says which system it is.
//!
//! None of them decides anything. What the system refuses keeps its kind, so that a domain can offer the
//! way out that fits it. Every call may take as long as the system likes: it is made on a lane, never by a
//! frame.

pub mod app_update;
pub mod command_line;
pub mod editors;
pub mod files;
pub mod log_files;
pub mod logs;
pub(crate) mod new_file;
pub mod notifications;
pub mod relaunch;
pub mod scheduled_wake;
pub mod sound_player;
pub mod sounds;
pub mod version;
pub mod wipe;

pub use codepuppy_contracts::system::SystemFailure;
