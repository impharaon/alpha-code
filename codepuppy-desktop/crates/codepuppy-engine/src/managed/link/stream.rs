//! Streams beside the control messages of one engine's pipe: bytes both ways, such as the input and
//! output of a container.
//!
//! Neither side sends more than the other has granted, and credit goes back only for what was taken,
//! so what lies unread is bounded by one window per stream and direction. A close ends both
//! directions. The host opens odd channels and the engine even ones.

use std::collections::VecDeque;
use std::sync::{Arc, MutexGuard, PoisonError};

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::pipe_frame::StreamCloseReason;

use super::{Arrival, Link, Shared, State};
use crate::sidecar_wire::WireError;

pub(super) const FIRST_CHANNEL: u32 = 1;

/// The stream takes and brings nothing more, for the reason it was closed with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the engine stream ended ({0:?})")]
pub struct StreamEnded(pub StreamCloseReason);

/// What a stream brought and nobody has taken yet.
#[derive(Default)]
pub(super) struct Inbox {
    received: VecDeque<Vec<u8>>,
    ended: Option<StreamCloseReason>,
}

impl State {
    pub(super) fn stream_opened(&mut self, channel_id: u32) {
        // A channel is used once, so its last holder never reads the bytes of another stream.
        if self.streams.contains_key(&channel_id) {
            return self.close_stream(channel_id, StreamCloseReason::ProtocolError);
        }
        // Taken over at once: bytes the multiplexer still holds are lost when the engine closes.
        let _ = self.mux.attach(channel_id);
        self.streams.insert(channel_id, Inbox::default());
        let handed_on = self.calls.as_ref().is_some_and(|calls| calls.send(Arrival::Stream(channel_id)).is_ok());
        if !handed_on {
            self.close_stream(channel_id, StreamCloseReason::Cancelled);
            self.streams.remove(&channel_id);
        }
    }

    pub(super) fn stream_bytes(&mut self, channel_id: u32, bytes: Vec<u8>) {
        if let Some(inbox) = self.streams.get_mut(&channel_id)
            && !bytes.is_empty()
        {
            inbox.received.push_back(bytes);
        }
    }

    pub(super) fn stream_closed(&mut self, channel_id: u32, reason: StreamCloseReason) {
        if let Some(inbox) = self.streams.get_mut(&channel_id) {
            inbox.ended.get_or_insert(reason);
        }
    }

    /// Ends a stream that is still open; one that has ended stays as it is.
    fn close_stream(&mut self, channel_id: u32, reason: StreamCloseReason) {
        let Ok(frame) = self.mux.close_stream(channel_id, reason) else { return };
        self.queue(&frame);
        self.stream_closed(channel_id, reason);
    }

    fn take(&mut self, channel_id: u32) -> Result<Option<Vec<u8>>, StreamEnded> {
        let Some(inbox) = self.streams.get_mut(&channel_id) else {
            return Err(StreamEnded(StreamCloseReason::Released));
        };
        let Some(bytes) = inbox.received.pop_front() else {
            return inbox.ended.map_or(Ok(None), |reason| Err(StreamEnded(reason)));
        };
        // Refused only once the stream has ended, when there is nothing left to grant.
        if let Ok(frame) = self.mux.consumed(channel_id, u32::try_from(bytes.len()).unwrap_or(u32::MAX)) {
            self.queue(&frame);
        }
        Ok(Some(bytes))
    }
}

/// The host's end of one stream. It ends when either side closes it, when it is dropped, and at the
/// latest with the engine's generation, which also ends every wait.
///
/// One thread may send while another receives.
#[derive(Debug)]
pub struct EngineStreamChannel {
    shared: Arc<Shared>,
    channel_id: u32,
}

impl EngineStreamChannel {
    pub(super) fn new(shared: &Arc<Shared>, channel_id: u32) -> Self {
        Self { shared: Arc::clone(shared), channel_id }
    }

    /// Names the stream in a message to the engine.
    pub fn channel_id(&self) -> u32 {
        self.channel_id
    }

    pub fn generation(&self) -> EngineGeneration {
        self.shared.generation
    }

    /// Sends all of `bytes`, waiting whenever the engine has to take earlier ones first. When the
    /// stream ends meanwhile, how much of them arrived is unknown.
    pub fn send(&self, mut bytes: &[u8]) -> Result<(), StreamEnded> {
        let mut state = self.shared.state();
        loop {
            if let Some(reason) = state.streams.get(&self.channel_id).and_then(|inbox| inbox.ended) {
                return Err(StreamEnded(reason));
            }
            if bytes.is_empty() {
                return Ok(());
            }
            let credit = state.mux.send_credit(self.channel_id).unwrap_or(0);
            let (now, later) = bytes.split_at(bytes.len().min(usize::try_from(credit).unwrap_or(usize::MAX)));
            if now.is_empty() {
                state = self.changed(state);
                continue;
            }
            let frames = state.mux.send_data(self.channel_id, now);
            let frames = frames.map_err(|_| StreamEnded(StreamCloseReason::GenerationEnded))?;
            frames.iter().for_each(|frame| state.queue(frame));
            bytes = later;
        }
    }

    /// The next bytes, waiting for them. What arrived before the end is still brought.
    pub fn recv(&self) -> Result<Vec<u8>, StreamEnded> {
        let mut state = self.shared.state();
        loop {
            if let Some(bytes) = state.take(self.channel_id)? {
                return Ok(bytes);
            }
            state = self.changed(state);
        }
    }

    /// Like [`Self::recv`], with `None` when nothing is there yet.
    pub fn try_recv(&self) -> Result<Option<Vec<u8>>, StreamEnded> {
        self.shared.state().take(self.channel_id)
    }

    /// Ends the stream behind everything already sent. Only the first end of a stream counts.
    pub fn close(&self, reason: StreamCloseReason) {
        self.shared.state().close_stream(self.channel_id, reason);
        self.shared.changed.notify_all();
    }

    fn changed<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for EngineStreamChannel {
    fn drop(&mut self) {
        self.close(StreamCloseReason::Cancelled);
        self.shared.state().streams.remove(&self.channel_id);
    }
}

impl Link {
    pub fn open_stream(&self) -> Result<EngineStreamChannel, WireError> {
        let mut state = self.shared.state();
        let channel_id = state.next_stream;
        state.next_stream = channel_id.wrapping_add(2);
        let frame = state.mux.open_stream(channel_id)?;
        state.mux.attach(channel_id)?;
        state.streams.insert(channel_id, Inbox::default());
        state.queue(&frame);
        Ok(EngineStreamChannel::new(&self.shared, channel_id))
    }
}
