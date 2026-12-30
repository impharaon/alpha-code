//! Real providers behind the model service of a test. A request of the packaged application goes on to a relay on this
//! computer (`scripts/native-sdk-probe/live/relay.ts`), which puts the key in, counts it in the one ledger and sends it
//! once. `scripts/native-sdk-probe/live/packaged.ts` starts the relays and the scene, and tells this side where they are.
//! No key gets here. What is kept of a request are numbers, times and what became of it, and none of its words.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Instant;

use serde_json::{Value, json};

use crate::entrypoints::{Asked, Reply};

/// Holds what `packaged.ts` tells a scene, as JSON: the `placeholder` for the key, the file for the `facts`, and for each
/// of the `routes` the address of its `relay`, the model to `pick` in the application, what that `asks` for then and, where
/// the provider calls it otherwise, the one that is `asked`.
pub const LIVE: &str = "CODEPUPPY_SCENE_LIVE";

/// What a relay takes from no request, or puts in itself.
const NOT_HANDED_ON: [&str; 6] =
    ["authorization", "host", "connection", "content-length", "transfer-encoding", "accept-encoding"];

/// What the shell tool tells the model of a command that printed nothing and ended well
/// (`packages/core/src/shell/result.ts`). One that was refused or failed is told otherwise.
const ENDED_WELL: &str = "(no output, exit code 0)";

/// The way of a request that belongs to none.
const NO_WAY: &str = "none";

/// One request of the application to a model, the naming of a chat aside.
#[derive(Clone, Debug, Default)]
pub struct Sent {
    pub route: &'static str,
    /// Why it went to nobody.
    pub kept_back: Option<&'static str>,
    /// The most the application lets the model write.
    pub limit: Option<u64>,
    /// It tells the model that the command it wanted [ended well](ENDED_WELL).
    pub goes_on: bool,
    pub status: Option<u16>,
    /// The pieces of the answer with a text in them, and how many letters those have.
    pub pieces: usize,
    pub letters: usize,
    /// What the provider counted: what it was sent, how much of that it had kept, what it wrote and how much of that it
    /// only thought.
    pub counted: Option<[u64; 4]>,
    pub first_piece_ms: Option<u64>,
    /// Set once nothing more comes of it.
    pub took_ms: Option<u64>,
    /// When its connection to the relay ended.
    pub ended: Option<Instant>,
    /// When the provider said that this was all.
    pub finished: Option<Instant>,
    /// The application left before.
    pub was_left: bool,
}

impl Sent {
    /// The application left before the provider had said all. Whoever leaves after that has cut nothing off.
    pub fn is_cut(&self) -> bool {
        self.was_left && self.finished.is_none()
    }

    pub fn told(&self) -> Value {
        let counted = self.counted.map(|[prompt, kept, written, thought]| {
            json!({ "prompt": prompt, "cached": kept, "completion": written, "reasoning": thought })
        });
        json!({
            "keptBack": self.kept_back, "outputLimit": self.limit, "afterTool": self.goes_on, "status": self.status,
            "pieces": self.pieces, "counted": counted, "firstPieceMs": self.first_piece_ms, "tookMs": self.took_ms,
            "whole": self.finished.is_some(), "left": self.was_left,
        })
    }
}

#[derive(Default)]
struct Under {
    /// Whose turn it is, and how many requests the press may still make.
    route: Option<&'static str>,
    left: usize,
    sent: Vec<Sent>,
    /// Over which way the application had a chat named, each time.
    named: Vec<&'static str>,
}

pub struct Live {
    told: Value,
    under: Mutex<Under>,
}

impl Live {
    pub fn told() -> Arc<Self> {
        let told = std::env::var(LIVE).unwrap_or_else(|_| panic!("{LIVE}: live/packaged.ts starts this scene"));
        Arc::new(Self { told: serde_json::from_str(&told).unwrap(), under: Mutex::default() })
    }

    fn under(&self) -> MutexGuard<'_, Under> {
        self.under.lock().unwrap()
    }

    /// The model to pick for `route`, where that one is played.
    pub fn picks(&self, route: &str) -> Option<&str> {
        self.told["routes"][route]["pick"].as_str()
    }

    /// The next press asks for something over `route`, which takes `requests` and no more.
    pub fn expects(&self, route: &'static str, requests: usize) {
        let mut under = self.under();
        (under.route, under.left) = (Some(route), requests);
    }

    pub fn sent(&self) -> Vec<Sent> {
        self.under().sent.clone()
    }

    /// How many requests came over each way, and how many more to have a chat named. A way that is not here had none.
    pub fn tally(&self) -> BTreeMap<&'static str, [usize; 2]> {
        let (under, mut tally) = (self.under(), BTreeMap::<_, [usize; 2]>::new());
        for one in &under.sent {
            tally.entry(one.route).or_default()[0] += 1;
        }
        for way in &under.named {
            tally.entry(*way).or_default()[1] += 1;
        }
        tally
    }

    /// Writes down what was seen so far.
    pub fn notes(&self, facts: &Value) {
        std::fs::write(self.told["facts"].as_str().unwrap(), format!("{facts:#}\n")).unwrap();
    }

    /// Answers a request for a model that came over `route`, or over none that belongs to its key. What is no such
    /// request is for the gateway of the test, and so is the one that names a chat: each costs, and nobody asked for that.
    pub fn answers(self: &Arc<Self>, asked: &Asked, route: Option<&'static str>) -> Option<Reply> {
        if !asked.line.ends_with("/chat/completions") {
            return None;
        }
        let last = asked.body["messages"].as_array().and_then(|messages| messages.last()).cloned().unwrap_or_default();
        let mut under = self.under();
        let says = last.to_string();
        if ["Reply with only the title.", "Reply with only a different title."].iter().any(|asks| says.contains(asks)) {
            under.named.push(route.unwrap_or(NO_WAY));
            return None;
        }
        let kept_back = match route {
            None => Some("it carries a key that is not for whom it asks"),
            Some(route) if under.route != Some(route) => Some("nobody asked over this route"),
            Some(_) if under.left == 0 => Some("the press asks more than it may"),
            Some(route) if asked.body["model"] != self.told["routes"][route]["asks"] => {
                Some("it asks for another model than the one that was picked")
            }
            Some(_) => None,
        };
        let limit = ["max_tokens", "max_completion_tokens"].iter().find_map(|name| asked.body[*name].as_u64());
        let (route, goes_on) = (route.unwrap_or(NO_WAY), last["role"] == "tool" && says.contains(ENDED_WELL));
        under.sent.push(Sent { route, kept_back, limit, goes_on, ..Sent::default() });
        let at = under.sent.len() - 1;
        if let Some(why) = kept_back {
            under.sent[at].took_ms = Some(0);
            // The engine does not send that again.
            return Some(Reply::Json(400, json!({ "error": { "type": "invalid_request_error", "message": why } })));
        }
        under.left -= 1;
        drop(under);
        Some(self.hands_on(at, route, asked).unwrap_or_else(|_| {
            self.under().sent[at].took_ms.get_or_insert(0);
            Reply::Lost
        }))
    }

    /// Asks the relay with the request as it came. Only the key is another one, and the name of the model where a
    /// provider stands in for another.
    fn hands_on(self: &Arc<Self>, at: usize, route: &str, asked: &Asked) -> std::io::Result<Reply> {
        let route = &self.told["routes"][route];
        let mut bytes = asked.bytes.clone();
        if let Some(model) = route["asked"].as_str() {
            let mut body = asked.body.clone();
            body["model"] = json!(model);
            bytes = body.to_string().into_bytes();
        }
        let relay = route["relay"].as_str().unwrap().strip_prefix("http://").unwrap();
        let (address, path) = relay.split_once('/').unwrap();
        let mut head = format!("POST /{path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n");
        head += &format!("Authorization: Bearer {}\r\n", self.told["placeholder"].as_str().unwrap());
        head += &format!("Content-Length: {}\r\n", bytes.len());
        for (name, value) in asked.headers.iter().filter(|(name, _)| !NOT_HANDED_ON.contains(&name.as_str())) {
            head += &format!("{name}: {value}\r\n");
        }
        let began = Instant::now();
        let since = move || u64::try_from(began.elapsed().as_millis()).unwrap();
        let mut stream = TcpStream::connect(address)?;
        stream.write_all(format!("{head}\r\n").as_bytes())?;
        stream.write_all(&bytes)?;

        let mut answer = BufReader::new(stream);
        let mut line = String::new();
        answer.read_line(&mut line)?;
        let status = line.split(' ').nth(1).and_then(|status| status.parse().ok()).unwrap_or(502);
        self.under().sent[at].status = Some(status);
        let (mut is_chunked, mut length) = (false, u64::MAX);
        loop {
            line.clear();
            if answer.read_line(&mut line)? == 0 || line.trim().is_empty() {
                break;
            }
            let said = line.to_ascii_lowercase();
            is_chunked |= said.starts_with("transfer-encoding:") && said.contains("chunked");
            let size = said.strip_prefix("content-length:").and_then(|size| size.trim().parse().ok());
            length = size.unwrap_or(length);
        }
        let mut body: Box<dyn BufRead + Send> = match is_chunked {
            true => Box::new(BufReader::new(Chunks { of: answer, left: 0, is_over: false })),
            false => Box::new(answer.take(length)),
        };
        if status != 200 {
            let mut said = Vec::new();
            body.read_to_end(&mut said).ok();
            self.under().sent[at].took_ms = Some(since());
            return Ok(Reply::Raw(status, vec![("Content-Type", String::from("application/json"))], said));
        }
        // None is read on before the one before it is on its way, so that nothing ends here that the application left.
        let (send, events) = sync_channel(0);
        let live = Arc::clone(self);
        thread::spawn(move || {
            for line in body.lines().map_while(Result::ok) {
                let Some(event) = line.strip_prefix("data:").map(str::trim) else { continue };
                live.counts(at, event, since());
                // Whoever reads them is gone, and with this end goes the connection to the relay.
                if send.send(event.to_owned()).is_err() {
                    live.under().sent[at].was_left = true;
                    break;
                }
            }
            drop(send);
            let mut under = live.under();
            under.sent[at].took_ms.get_or_insert(since());
            under.sent[at].ended = Some(Instant::now());
        });
        Ok(Reply::Events(events))
    }

    fn counts(&self, at: usize, event: &str, now: u64) {
        let mut under = self.under();
        let sent = &mut under.sent[at];
        // The answer ends with that, however long the provider leaves the connection open.
        if event == "[DONE]" {
            sent.took_ms = Some(now);
        }
        let Ok(piece) = serde_json::from_str::<Value>(event) else { return };
        let choice = &piece["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str().filter(|text| !text.is_empty()) {
            sent.pieces += 1;
            sent.letters += letters(text);
            sent.first_piece_ms.get_or_insert(now);
        }
        if choice["finish_reason"].is_string() {
            sent.finished.get_or_insert_with(Instant::now);
        }
        let usage = &piece["usage"];
        if let (Some(prompt), Some(written)) = (usage["prompt_tokens"].as_u64(), usage["completion_tokens"].as_u64()) {
            // DeepSeek says how much it had kept in a place of its own as well.
            let kept = [&usage["prompt_tokens_details"]["cached_tokens"], &usage["prompt_cache_hit_tokens"]];
            let kept = kept.into_iter().find_map(Value::as_u64).unwrap_or(0);
            let thought = usage["completion_tokens_details"]["reasoning_tokens"].as_u64().unwrap_or(0);
            sent.counted = Some([prompt, kept, written, thought]);
        }
    }
}

/// How many letters `text` has. What only divides or marks it is another thing on the page than on the way there.
pub fn letters(text: &str) -> usize {
    text.chars().filter(|letter| letter.is_alphabetic()).count()
}

/// A body that comes in chunks, without what stands between them.
struct Chunks<R> {
    of: R,
    left: usize,
    is_over: bool,
}

impl<R: BufRead> Read for Chunks<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        while self.left == 0 && !self.is_over {
            let mut line = String::new();
            if self.of.read_line(&mut line)? == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            // The end of the chunk before.
            let size = line.trim().split(';').next().unwrap_or_default();
            if size.is_empty() {
                continue;
            }
            self.left = usize::from_str_radix(size, 16).map_err(std::io::Error::other)?;
            self.is_over = self.left == 0;
        }
        let most = into.len().min(self.left);
        let read = self.of.read(&mut into[..most])?;
        self.left -= read;
        Ok(read)
    }
}
