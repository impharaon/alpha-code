//! One call of the SDK, driven by hand.
//!
//! The futures of the SDK wait for exactly one thing: the answer to the request they hand out. So nothing has to wake
//! them. The engine polls by asking for the next step, after it has done what the last step said.

use std::collections::{BTreeMap, VecDeque};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use bytes::Bytes;
use futures_util::{Stream, stream};
use opencode_ai::transport::{BodyStream, BoxFuture};
use opencode_ai::{AiError, Client, EventStream, HttpRequest, HttpResponse, StreamEvent, Transport, TransportError};
use serde::Serialize;
use serde_json::Value;

use crate::ask::Ask;
use crate::failure::describe;

/// What the engine does next.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Step {
    /// Send this once through its executor, then [`Call::respond`].
    Send { url: String, headers: BTreeMap<String, String>, body: String },
    /// Hand these on. `seq` counts the batches of the call from 0.
    #[serde(rename_all = "camelCase")]
    Part { call_id: String, seq: u64, events: Vec<Value> },
    /// Read more of the answer, then [`Call::push`] or [`Call::finish`].
    Read,
    /// The answer is complete.
    End,
    /// The call failed. `error` has the fields of the engine's own error.
    Failed { error: Value },
}

/// The most events of one [`Step::Part`]. The rest waits in the SDK until the engine asks again.
const BATCH: usize = 64;

pub struct Call {
    id: String,
    stage: Stage,
    wire: Wire,
    parts: u64,
    /// Whether this is the Chat Completions API, in any dialect.
    chat: bool,
    /// The end of a chat answer's text, held back until the tools have ended (see [`Call::put`]).
    text_end: Option<Value>,
}

enum Stage {
    Asking(Pin<Box<dyn Future<Output = Result<EventStream, AiError>> + Send>>),
    Reading(EventStream),
    /// The end came with the last events, and those go first.
    Ending(Result<(), AiError>),
    Over,
}

impl Call {
    /// Reads the step `engine/ask.ts` wrote. A step that cannot be asked fails at the first [`Call::step`].
    pub fn open(ask: &str) -> Self {
        let wire = Wire::default();
        let mut chat = false;
        let (id, stage) = match serde_json::from_str::<Ask>(ask) {
            Ok(ask) if ask.call_id.is_empty() => {
                (String::new(), Stage::Ending(Err(AiError::invalid_request("A model step needs a call id"))))
            }
            Ok(ask) => {
                chat = ask.model.protocol.ends_with("-chat");
                (ask.call_id.clone(), Stage::Asking(Box::pin(asking(ask, wire.clone()))))
            }
            Err(error) => {
                let message = format!("The Rust AI SDK of this engine does not take this model step: {error}");
                (String::new(), Stage::Ending(Err(AiError::invalid_request(message))))
            }
        };
        Self { id, stage, wire, parts: 0, chat, text_end: None }
    }

    pub fn step(&mut self) -> Step {
        loop {
            match std::mem::replace(&mut self.stage, Stage::Over) {
                Stage::Asking(mut asking) => match poll(|cx| asking.as_mut().poll(cx)) {
                    Poll::Ready(Ok(events)) => self.stage = Stage::Reading(events),
                    Poll::Ready(Err(error)) => self.stage = Stage::Ending(Err(error)),
                    Poll::Pending => {
                        self.stage = Stage::Asking(asking);
                        return match self.wire.asked() {
                            Some(request) => Step::Send {
                                url: request.url,
                                headers: request.headers,
                                body: request
                                    .body
                                    .map(|body| String::from_utf8_lossy(&body).into_owned())
                                    .unwrap_or_default(),
                            },
                            None => self.stuck("before its request was answered"),
                        };
                    }
                },
                Stage::Reading(mut events) => {
                    let mut batch = Vec::new();
                    let ended = loop {
                        if batch.len() >= BATCH {
                            break None;
                        }
                        match poll(|cx| Pin::new(&mut events).poll_next(cx)) {
                            Poll::Ready(Some(Ok(event))) => match plain(&event) {
                                Ok(plain) => self.put(&event, plain, &mut batch),
                                Err(error) => break Some(Err(error)),
                            },
                            Poll::Ready(Some(Err(error))) => break Some(Err(error)),
                            Poll::Ready(None) => break Some(Ok(())),
                            Poll::Pending => break None,
                        }
                    };
                    self.stage = match ended {
                        Some(ended) => Stage::Ending(ended),
                        None => Stage::Reading(events),
                    };
                    if !batch.is_empty() {
                        let seq = self.parts;
                        self.parts += 1;
                        return Step::Part { call_id: self.id.clone(), seq, events: batch };
                    }
                    if matches!(self.stage, Stage::Reading(_)) {
                        return if self.wire.wants_more() {
                            Step::Read
                        } else {
                            self.stuck("after the last byte of its answer")
                        };
                    }
                }
                Stage::Ending(Ok(())) => return Step::End,
                Stage::Ending(Err(error)) => return Step::Failed { error: describe(&error) },
                Stage::Over => return Step::End,
            }
        }
    }

    /// The engine ends the text of a chat answer after its tools and right before `finish`, the SDK before the tools. The
    /// other APIs say themselves where a text ends.
    fn put(&mut self, event: &StreamEvent, plain: Value, batch: &mut Vec<Value>) {
        match event {
            StreamEvent::TextEnd(_) if self.chat => self.text_end = Some(plain),
            StreamEvent::Finish(_) => batch.extend(self.text_end.take().into_iter().chain([plain])),
            _ => batch.push(plain),
        }
    }

    /// The head of the answer. Its body follows with [`Call::push`].
    pub fn respond(&self, status: u16, headers: BTreeMap<String, String>) {
        self.wire.lock().head = Some((status, headers));
    }

    pub fn push(&self, bytes: Bytes) {
        self.wire.lock().chunks.push_back(bytes);
    }

    /// The body of the answer is complete.
    pub fn finish(&self) {
        self.wire.lock().complete = true;
    }

    /// A future that waits for anything but the answer would never end here, so it ends the call.
    fn stuck(&mut self, when: &str) -> Step {
        self.stage = Stage::Over;
        Step::Failed {
            error: describe(&AiError::invalid_output("rust-ai-sdk", format!("The Rust AI SDK stopped {when}"), None)),
        }
    }
}

async fn asking(ask: Ask, wire: Wire) -> Result<EventStream, AiError> {
    let request = ask.into_request()?;
    Client::builder().transport(Arc::new(wire)).build()?.stream(request).await
}

/// The event as the engine's schema has it. The SDK adds the whole message to `finish`; the engine folds its own.
fn plain(event: &StreamEvent) -> Result<Value, AiError> {
    let mut plain =
        serde_json::to_value(event).map_err(|error| AiError::invalid_output("rust-ai-sdk", error.to_string(), None))?;
    if let (StreamEvent::Finish(_), Value::Object(fields)) = (event, &mut plain) {
        fields.remove("message");
    }
    Ok(plain)
}

/// Polls until the future is done or waits for the engine. One that only gave up its turn is polled again at once.
fn poll<T>(mut step: impl FnMut(&mut Context<'_>) -> Poll<T>) -> Poll<T> {
    let turn = Arc::new(Turn::default());
    let waker = Waker::from(Arc::clone(&turn));
    let mut cx = Context::from_waker(&waker);
    loop {
        match step(&mut cx) {
            Poll::Pending if turn.0.swap(false, Ordering::Relaxed) => {}
            done => return done,
        }
    }
}

#[derive(Default)]
struct Turn(AtomicBool);

impl Wake for Turn {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Where the SDK leaves its request and finds the answer. It has no way to send.
#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Exchange>>);

#[derive(Default)]
struct Exchange {
    /// The request was handed out. A step sends once: sending again is the engine's decision.
    sent: bool,
    asked: Option<HttpRequest>,
    head: Option<(u16, BTreeMap<String, String>)>,
    chunks: VecDeque<Bytes>,
    complete: bool,
}

impl Wire {
    fn lock(&self) -> MutexGuard<'_, Exchange> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> Option<HttpRequest> {
        self.lock().asked.take()
    }

    fn wants_more(&self) -> bool {
        let exchange = self.lock();
        exchange.chunks.is_empty() && !exchange.complete
    }
}

impl Transport for Wire {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        let wire = self.clone();
        Box::pin(async move {
            {
                let mut exchange = wire.lock();
                if exchange.sent {
                    return Err(TransportError::new("A model step sends one request, and this one was sent"));
                }
                exchange.sent = true;
                exchange.asked = Some(request);
            }
            let (status, headers) = poll_fn(|_| wire.lock().head.take().map_or(Poll::Pending, Poll::Ready)).await;
            let body: BodyStream = Box::pin(stream::poll_fn(move |_| {
                let mut exchange = wire.lock();
                match exchange.chunks.pop_front() {
                    Some(chunk) => Poll::Ready(Some(Ok(chunk))),
                    None if exchange.complete => Poll::Ready(None),
                    None => Poll::Pending,
                }
            }));
            Ok(HttpResponse { status, headers, body })
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;

    /// Answers of real providers, recorded by the SDK's own tests.
    fn recorded(name: &str) -> (Value, String) {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ai/test/fixtures/recordings").join(name);
        let recording: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let exchange = &recording["interactions"][0];
        let request = serde_json::from_str(exchange["request"]["body"].as_str().unwrap()).unwrap();
        (request, exchange["response"]["body"].as_str().unwrap().to_owned())
    }

    const TEXT: &str = "deepinfra-chat/deepinfra-llama-3-3-70b-text.json";

    fn ask(protocol: &str) -> Value {
        json!({
            "callId": "step-1",
            "model": { "id": "m", "provider": "p", "protocol": protocol, "api": "chat-completions", "baseUrl": "http://provider.invalid/v1", "metadataKey": "p" },
            "request": { "system": [], "messages": [{ "role": "user", "content": [{ "type": "text", "text": "hi" }] }], "tools": [] },
        })
    }

    fn sent(call: &mut Call) -> (String, BTreeMap<String, String>, Value) {
        match call.step() {
            Step::Send { url, headers, body } => (url, headers, serde_json::from_str(&body).unwrap()),
            other => panic!("expected a request, got {other:?}"),
        }
    }

    /// Everything the call says to an answer that arrives in pieces of `size` bytes.
    fn answered(call: &mut Call, body: &str, size: usize) -> Vec<Step> {
        call.respond(200, BTreeMap::from([("content-type".into(), "text/event-stream".into())]));
        let mut pieces = body.as_bytes().chunks(size);
        let mut steps = Vec::new();
        loop {
            match call.step() {
                Step::Read => match pieces.next() {
                    Some(piece) => call.push(Bytes::copy_from_slice(piece)),
                    None => call.finish(),
                },
                Step::Part { call_id, seq, events } => steps.push(Step::Part { call_id, seq, events }),
                last => {
                    steps.push(last);
                    return steps;
                }
            }
        }
    }

    fn text(steps: &[Step]) -> String {
        events(steps)
            .iter()
            .filter(|event| event["type"] == "text-delta")
            .map(|event| event["text"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn hands_out_one_request_and_decodes_its_answer_in_parts_without_a_gap() {
        let (_, answer) = recorded(TEXT);
        let mut call = Call::open(&ask("openai-chat").to_string());
        let (url, headers, body) = sent(&mut call);
        assert_eq!(url, "http://provider.invalid/v1/chat/completions");
        assert_eq!(body["messages"], json!([{ "role": "user", "content": "hi" }]));
        assert!(!headers.contains_key("authorization"), "the credential is the engine's: {headers:?}");
        let steps = answered(&mut call, &answer, 7);
        assert_eq!(text(&steps), "Hello!");
        let seqs: Vec<u64> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Part { call_id, seq, events } => {
                    assert_eq!(call_id, "step-1");
                    assert!(!events.is_empty());
                    Some(*seq)
                }
                _ => None,
            })
            .collect();
        assert_eq!(seqs, (0..seqs.len() as u64).collect::<Vec<_>>());
        assert!(seqs.len() > 1, "a part leaves as soon as it is decoded");
        assert!(matches!(steps.last(), Some(Step::End)));
    }

    fn events(steps: &[Step]) -> Vec<&Value> {
        steps
            .iter()
            .flat_map(|step| match step {
                Step::Part { events, .. } => events.as_slice(),
                _ => &[],
            })
            .collect()
    }

    fn chat(delta: Value, end: Value) -> String {
        format!("data: {}\n\n", json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] }))
    }

    #[test]
    fn a_long_answer_that_is_there_at_once_leaves_in_batches() {
        const PIECES: usize = 20_000;
        let mut answer = chat(json!({ "content": "a" }), Value::Null).repeat(PIECES);
        answer += &chat(json!({}), json!("stop"));
        answer += "data: [DONE]\n\n";
        let mut call = Call::open(&ask("openai-chat").to_string());
        sent(&mut call);
        call.respond(200, BTreeMap::from([("content-type".into(), "text/event-stream".into())]));
        call.push(Bytes::from(answer));
        call.finish();
        let mut steps = vec![call.step()];
        assert!(!matches!(call.stage, Stage::Ending(_)), "the rest waits until somebody asks for it");
        while !matches!(steps.last(), Some(Step::End)) {
            steps.push(call.step());
            assert!(steps.len() < PIECES, "{:?}", steps.last());
        }
        for (at, step) in steps[..steps.len() - 1].iter().enumerate() {
            let Step::Part { seq, events, .. } = step else { panic!("{step:?}") };
            assert_eq!(*seq, at as u64);
            assert!((1..=BATCH + 1).contains(&events.len()), "{} events at once", events.len());
        }
        assert_eq!(text(&steps).len(), PIECES);
    }

    #[test]
    fn the_text_of_a_chat_ends_after_its_tools_and_before_the_answer() {
        let tool =
            json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "bash", "arguments": "{}" } }] });
        let answer =
            chat(json!({ "content": "Hal" }), Value::Null) + &chat(tool, json!("tool_calls")) + "data: [DONE]\n\n";
        let mut call = Call::open(&ask("openai-chat").to_string());
        sent(&mut call);
        let steps = answered(&mut call, &answer, answer.len());
        let kinds: Vec<_> = events(&steps).iter().map(|event| event["type"].as_str().unwrap()).collect();
        assert_eq!(kinds[kinds.len() - 4..], ["tool-input-end", "tool-call", "text-end", "finish"]);
    }

    #[test]
    fn an_answer_that_stops_early_gives_its_events_and_then_fails() {
        let (_, answer) = recorded(TEXT);
        let half = &answer[..answer.find("finish_reason\":\"stop").unwrap()];
        let half = &half[..half.rfind("data: ").unwrap()];
        let mut call = Call::open(&ask("openai-chat").to_string());
        sent(&mut call);
        let steps = answered(&mut call, half, half.len());
        assert_eq!(text(&steps), "Hello!");
        let Some(Step::Failed { error }) = steps.last() else { panic!("{steps:?}") };
        assert_eq!((error["_tag"].as_str(), error["problem"].as_str()), (Some("Provider"), Some("incomplete-stream")));
        assert!(matches!(call.step(), Step::End), "nothing follows a failure");
    }

    #[test]
    fn a_step_the_sdk_cannot_ask_fails_before_anything_is_sent() {
        for (asked, tag) in [
            (ask("gemini").to_string(), "Unsupported"),
            ("{}".to_owned(), "InvalidRequest"),
            (ask("openai-chat").to_string().replace("step-1", ""), "InvalidRequest"),
        ] {
            let Step::Failed { error } = Call::open(&asked).step() else { panic!("{asked} was asked") };
            assert_eq!(error["_tag"], tag, "{error}");
        }
    }

    #[test]
    fn a_second_request_of_the_same_step_is_refused() {
        let wire = Wire::default();
        assert!(
            poll(|cx| wire.send(HttpRequest::new("POST", "http://provider.invalid")).as_mut().poll(cx)).is_pending()
        );
        assert!(wire.asked().is_some());
        let again = poll(|cx| wire.send(HttpRequest::new("POST", "http://provider.invalid")).as_mut().poll(cx));
        assert!(matches!(again, Poll::Ready(Err(_))));
        assert!(wire.asked().is_none());
    }
}
