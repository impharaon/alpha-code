//! One model step of the managed engine, asked through the official Rust AI SDK (`opencode-ai`).
//!
//! The Agent loop, the tools, the approvals and the history stay with the engine. This module builds the request of one
//! step and decodes its answer. It sends nothing itself: what the SDK wants sent goes back to the engine, whose own
//! executor runs the hooks, adds the credential and sends once.
//!
//! A call never blocks and has no thread or runtime. The engine asks for the [`call::Step`] that comes next, does what
//! the step says, and asks again.

pub mod ask;
pub mod call;
mod failure;
#[cfg(not(test))]
mod node_api;
