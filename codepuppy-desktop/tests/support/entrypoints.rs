//! The Production desktop behind real headless windows, with everything outside it on this computer.
//! [`Platform`] answers for the website, the cloud and the published catalog, [`Engine`] speaks the
//! engine's own HTTP protocol and event stream, and [`ToUpstream`] is where every egress tunnel ends. A
//! request to anywhere else is refused, which [`World::nothing_left_this_computer`] shows.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::{PlatformPurposeScope, ProcessEndpointOverrides, base64url};
use codepuppy_automation::{RunPhase, RunRecord};
use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, InstallScope, PackageId, ServerConnectionKey, ServerEndpoint,
    ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{ClockPort, ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{ResourceLease, Sha256Digest, UtcTimestamp};
use codepuppy_desktop::application::approval_desk::EgressDesk;
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::application::{AskingEngine, SidecarAnswers};
use codepuppy_desktop::bindings::dialog::{CLEAR_CONFIRM_KEY, CLEAR_CREDENTIALS_KEY, CLEAR_DATA_KEY};
use codepuppy_desktop::composition::egress::{EngineEgress, WayOut};
use codepuppy_desktop::composition::engine::{
    Aspect, ENGINE_START_WAIT_MS, EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher,
    EngineRuntimePorts, EngineStart,
};
use codepuppy_desktop::runtime::{StartFailure, StopReport};
use codepuppy_desktop::{
    ComposedHost, CompositionProfile, DesktopHost, HostConfig, HostSeams, LinkOutcome, PlatformWriteHardening, Surface,
    UserFiles, WindowShell, compose_for_profile,
};
use codepuppy_engine::sidecar_wire::{CloudCallContext, CloudCallReply, CloudCallRequest, CloudCallTool, JsonDocument};
use codepuppy_engine::{
    ConnectionIdentity, ConnectionSpec, EngineApproval, EngineConnectionHandle, EngineConnections, EngineEventStream,
    EngineLiveNotification, EngineReadError, HostReply, LiveEngineRegistrationSource, SidecarInbound,
};
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_platform::crypto::encode_base64;
use codepuppy_platform::network::cloud::attachment::attachment_bytes;
use codepuppy_platform::proxy::{DialFailure, DialScope, EgressDialer};
use codepuppy_platform::{
    EgressTarget, HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, PtyError, PtyOutputChunk, PtySessionHandle,
    PtySessionSpec, PtySize, PtySupervisor, RunningInstance, SystemHttpClient, TransportFailure,
};
use codepuppy_session::{HistorySnapshot, MAX_ATTACHMENT_BYTES, NewsOfChat};
use codepuppy_storage::{PackagesDb, RuntimeSnapshotInputs};
use codepuppy_ui::components::{
    AttachedPicture, AttachmentChip, Component, DirectoryRow, Menu, MenuEntry, OfferList, QuestionBubble, SendState,
    StatusMark, TierLook, Toasts, menu_item_key, open_key,
};
use codepuppy_ui::frame::TITLE_STATUS_KEY;
use codepuppy_ui::host::{A11yRole, ElementInfo, Ime, Key, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, Node, approval_part_key};
use codepuppy_workspace::ClearLevel;
use feature_conversation::{ATTACHED_FILES, COMPOSER, QUEUE, RECONCILING, STOP, TIER_ASK, TIER_BUTTON, TIERS};
use feature_customization::{ADD_KEY, IMPORT_INPUT_KEY, IMPORT_KEY, ItemRef, installed_key};
use feature_workspace::TERMINAL_SCREEN_KEY;
use serde_json::{Map, Value, json};

use crate::fixtures::CountingSecrets;
use crate::packages::repo;
use crate::production::{CountingKeys, RecordingBrowser, account_of, poll_until, poll_within};
use crate::support::*;

/// 2026-12-22T04:00:00Z: inside the validity of the shipped signed catalog.
pub const NOW: i64 = 1_797_912_000_000;

pub const PATIENCE: Duration = Duration::from_secs(30);

pub const ACCOUNT_STATUS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/account-status.json"
);

pub const JOB_CANCELLED: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-cancel-result.json"
);

pub const JOB_STATUS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-status.json"
);

/// `VideoJobResultV1` as the platform's own serializer writes it.
pub const CLIP_RESULT: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/video-understanding/job-inline.json"
);

/// What the released client reads of the account service: the balance, the plan and the usage.
pub const ACCOUNT_SUMMARY: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-account/fixtures/consumers/alpha-code/account-summary.json"
);

/// The bills as the released client reads them.
pub const LEDGER_PAGE: &str =
    include_str!("../../../packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-640/ledger-page.json");

pub const KEYWORDS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json"
);

pub const MODEL_CATALOG: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
);

/// The providers a user can bring a key of, as the platform's own serializer writes them.
pub const PROVIDER_LIST: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json"
);

/// The value of a recorded contract sample.
pub fn sample(fixture: &str) -> Value {
    serde_json::from_str::<Value>(fixture).unwrap()["value"].take()
}

// ── servers on this computer ────────────────────────────────────────────────────────────────

/// One request a server of the test received.
pub struct Asked {
    /// `POST /v1/cloud/jobs`, without the query.
    pub line: String,
    /// What stood behind the `?`, as it came.
    pub query: String,
    /// By their names in lower case.
    pub headers: BTreeMap<String, String>,
    pub bearer: Option<String>,
    /// `Null` when it is no JSON.
    pub body: Value,
    pub bytes: Vec<u8>,
}

pub enum Reply {
    Json(u16, Value),
    Raw(u16, Vec<(&'static str, String)>, Vec<u8>),
    /// The connection ends without an answer.
    Lost,
    /// The answer comes when it is sent, unless the client is gone before, which is said then.
    Later(Receiver<Reply>, Arc<AtomicBool>),
    /// Server-sent events until the sender is gone.
    Events(Receiver<String>),
}

/// Serves `answer` on a loopback port, each connection on a thread of its own. Returns its address.
pub fn serve(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = Arc::clone(&answer);
            // A client that is gone ends its own connection only.
            thread::spawn(move || exchange(&stream, answer.as_ref()).ok());
        }
    });
    url
}

pub fn exchange(stream: &TcpStream, answer: &dyn Fn(&Asked) -> Reply) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    // A client that is closed before its whole request is written asks nothing.
    if line.trim().is_empty() {
        return Ok(());
    }
    let mut headers = BTreeMap::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            return Ok(());
        }
        let Some((name, value)) = header.trim_end().split_once(':') else { break };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    let bearer = headers.get("authorization").and_then(|value| value.strip_prefix("Bearer ")).map(str::to_owned);
    let mut bytes = vec![0; headers.get("content-length").and_then(|length| length.parse().ok()).unwrap_or(0)];
    reader.read_exact(&mut bytes)?;
    let line = line.trim_end().trim_end_matches(" HTTP/1.1");
    let (line, query) = line.split_once('?').unwrap_or((line, ""));
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let asked = Asked { line: line.to_owned(), query: query.to_owned(), headers, bearer, body, bytes };
    let mut stream = stream;
    let mut reply = answer(&asked);
    while let Reply::Later(comes, is_gone) = &reply {
        match comes.recv_timeout(Duration::from_millis(5)) {
            Ok(answer) => reply = answer,
            Err(_) => {
                stream.set_read_timeout(Some(Duration::from_millis(1)))?;
                if matches!(stream.peek(&mut [0]), Ok(0)) {
                    // Whoever asks the engine at once still hears of what it was at.
                    thread::sleep(Duration::from_millis(100));
                    is_gone.store(true, Ordering::SeqCst);
                    return Ok(());
                }
            }
        }
    }
    let (status, headers, body) = match reply {
        Reply::Json(status, Value::Null) => (status, Vec::new(), Vec::new()),
        Reply::Json(status, body) => (status, Vec::new(), body.to_string().into_bytes()),
        Reply::Raw(status, headers, body) => (status, headers, body),
        Reply::Lost | Reply::Later(..) => return Ok(()),
        Reply::Events(events) => {
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
            for event in events {
                write!(stream, "data: {event}\n\n")?;
            }
            return Ok(());
        }
    };
    write!(stream, "HTTP/1.1 {status} Said\r\nContent-Length: {}\r\nConnection: close\r\n", body.len())?;
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.write_all(&body)
}

// ── the platform ────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct PlatformState {
    /// Every request in order: its line, and whose credential it carried.
    pub asked: Vec<(String, Option<String>)>,
    /// The bodies of the billable dispatches, in order.
    pub dispatched: Vec<Value>,
    /// The forms that brought a file along, in order: a clip to look at.
    pub uploaded: Vec<Vec<u8>>,
    /// The finished turns the website keeps, in order.
    pub archived: Vec<Value>,
    /// The forms they came in, with their files.
    pub archive_forms: Vec<Vec<u8>>,
    /// Who the browser signs in next. Empty: whoever the code it brings back names.
    pub signing_in: String,
    /// Tokens issued so far; the last token of a subject is the one in force.
    pub issued: usize,
    /// When the tokens end that are issued now, in seconds; a day after [`NOW`] unless a test says so.
    pub tokens_end: Option<i64>,
    /// Tokens the platform does not take any more, although they have not expired.
    pub expired: BTreeSet<String>,
    /// How many refused requests have to be in flight before the first one is told.
    pub refuse_together: Option<Arc<StepGate>>,
    /// While set, a dispatch waits here before it is answered.
    pub dispatches: Option<Arc<StepGate>>,
    /// While set, an artifact content download waits here before its bytes are returned.
    pub artifact_reads: Option<Arc<StepGate>>,
    pub wallets: BTreeMap<String, i64>,
    /// What the account service says of a plan and the usage; the balance is the wallet's.
    pub summary: Value,
    /// The page of the ledger.
    pub ledger: Value,
    /// What the clock of the platform shows, unless it is [`NOW`].
    pub clock: Option<i64>,
    /// The status the account service refuses a question with, or the platform that for its models, by the line of
    /// it; 0 ends the connection of the account service.
    pub account_errors: BTreeMap<String, u16>,
    /// While set, a question about the account waits here before it is answered.
    pub account_reads: Option<Arc<StepGate>>,
    /// Who has neither a plan nor credit.
    pub without_credit: BTreeSet<String>,
    /// The models the platform offers now, by their ids in the recorded catalog.
    pub models: Vec<String>,
    /// What the platform says of the providers a user can bring a key of. `Null`: it has no such route.
    pub providers: Value,
    /// The model services by their host, each with the keys it takes.
    pub services: BTreeMap<String, Vec<String>>,
    /// What the model services were asked, in order: the host and path, the key, and the question.
    pub service_asked: Vec<(String, String, Value)>,
    /// While set, a model service waits here before it answers.
    pub service_answers: Option<Arc<StepGate>>,
    /// The state of each job by its name, or the result of one that has ended with it.
    pub jobs: BTreeMap<String, Value>,
    /// The permits for files that were given and not used yet, each with the list it is for, and how many there were.
    pub permits: BTreeMap<String, String>,
    pub permitted: usize,
    /// The job each dispatch got by the key it came with, and what it said: it gets the same one again, and what says
    /// something else under that key is refused (alpha-platform `packages/gateway/src/lib/cloud-core.ts`).
    pub taken: BTreeMap<String, (String, Vec<u8>)>,
    /// What the cloud does by itself, and what becomes of the next changes of that.
    pub schedules: Schedules,
    /// What becomes of the next requests with a line; the ones after them are answered.
    pub next: BTreeMap<String, VecDeque<Fate>>,
    /// Files of the published catalog by their path below `/catalog/`.
    pub catalog: BTreeMap<String, Vec<u8>>,
    /// What our host has of the sources outside the catalog, by its path there with the question.
    pub outside: BTreeMap<String, Vec<u8>>,
    /// Whose sessions of the website were made for the page of a wallet, in order.
    pub wallets_opened: Vec<String>,
    /// The page of the wallet, as HTML. Empty: there is none. [`LOST_PAGE`]: its connection ends.
    pub wallet_page: String,
    /// Every connection ends without an answer.
    pub offline: bool,
}

/// What becomes of a request that changes a schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Done,
    /// It is done, and nobody hears of it.
    AnswerLost,
    /// It never arrives.
    Lost,
    /// Refused with this status and code.
    Refused(u16, &'static str),
}

/// A file a job made: the id of the artifact, what the cloud calls it and what is in it.
pub type MadeFile = (&'static str, &'static str, &'static [u8]);

/// The schedules of the cloud as alpha-platform `packages/gateway/src/lib/schedules.ts` and
/// `routes/cloud-schedules.ts` keep them (revision 1bb0924).
#[derive(Default)]
pub struct Schedules {
    /// Each as `ScheduleView` shows it, with whose it is ([`OWNER`]).
    pub kept: Vec<Value>,
    /// What becomes of the next changes; the ones after them are done.
    pub fates: VecDeque<Fate>,
    /// While set, a change waits here before it arrives.
    pub gate: Option<Arc<StepGate>>,
    /// Every change that arrived: its line and what it said.
    pub changes: Vec<(String, Value)>,
    /// What they started: the schedule, the job and when.
    pub fired: Vec<(String, String, i64)>,
    /// The times they started nothing: the schedule, when and what `schedule_runs.outcome` says of it.
    pub passed_over: Vec<(String, i64, &'static str)>,
    /// The files of the jobs.
    pub files: BTreeMap<String, Vec<MadeFile>>,
    /// Tenant owner remembered for jobs whose schedule row was deleted (mirroring `jobs.tenant_id` in production).
    pub job_owners: BTreeMap<String, String>,
    made: usize,
}

/// Whose a schedule is. The platform finds one only for that account, and never shows this.
pub const OWNER: &str = "tenant";

impl Schedules {
    fn is_of(kept: &Value, subject: &str) -> bool {
        kept[OWNER] == json!(subject)
    }

    fn view(kept: &Value) -> Value {
        let mut view = kept.clone();
        view.as_object_mut().unwrap().remove(OWNER);
        view
    }

    /// Those of `subject`.
    fn of(&self, subject: &str) -> Value {
        json!({ "schedules": self.kept.iter().filter(|kept| Self::is_of(kept, subject)).map(Self::view).collect::<Vec<_>>() })
    }

    /// Every time the schedule at `path` came, the last one first.
    fn runs(&self, path: &str, subject: &str) -> Reply {
        let id = path.rsplit('/').nth(1).unwrap();
        if !self.kept.iter().any(|kept| kept["id"] == json!(id) && Self::is_of(kept, subject)) {
            return Reply::Json(404, json!({ "error": "schedule not found" }));
        }
        let fired = self.fired.iter().filter(|(of, ..)| of == id);
        let fired = fired.map(|(_, job, at)| (*at, json!(job), "dispatched"));
        let passed = self.passed_over.iter().filter(|(of, ..)| of == id);
        let mut runs: Vec<_> = fired.chain(passed.map(|(_, at, outcome)| (*at, Value::Null, *outcome))).collect();
        runs.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
        let row = |(at, job, outcome)| json!({ "schedule_id": id, "job_id": job, "fired_at": at, "outcome": outcome });
        Reply::Json(200, json!({ "runs": runs.into_iter().take(50).map(row).collect::<Vec<_>>() }))
    }

    pub fn change(&mut self, asked: &Asked, subject: &str) -> Reply {
        let fate = self.fates.pop_front().unwrap_or(Fate::Done);
        if fate == Fate::Lost {
            return Reply::Lost;
        }
        self.changes.push((asked.line.clone(), asked.body.clone()));
        if let Fate::Refused(status, code) = fate {
            return Reply::Json(status, json!({ "error": "refused", "code": code }));
        }
        let (verb, path) = asked.line.split_once(' ').unwrap();
        let id = path.strip_prefix("/v1/cloud/schedules/");
        let is_it = |kept: &Value| Some(kept["id"].as_str().unwrap()) == id && Self::is_of(kept, subject);
        let at = self.kept.iter().position(is_it);
        let answer = match (verb, at) {
            ("POST", _) => {
                self.made += 1;
                self.kept.push(json!({
                    "id": format!("sch_{}", self.made), "name": asked.body["name"], "cron": asked.body["cron"],
                    "tz": asked.body.get("tz").unwrap_or(&json!("Asia/Shanghai")), "envelope": asked.body["envelope"],
                    "enabled": asked.body.get("enabled").unwrap_or(&json!(true)), "next_fire_at": NOW + 3_600_000,
                    "last_job_id": null, "consecutive_failures": 0, "disabled_reason": null, "created_at": NOW,
                    "updated_at": NOW, OWNER: subject,
                }));
                Reply::Json(201, Self::view(self.kept.last().unwrap()))
            }
            (_, None) => Reply::Json(404, json!({ "error": "schedule not found" })),
            ("DELETE", Some(at)) => {
                let removed = self.kept.remove(at);
                let deleted_id = removed["id"].as_str().unwrap().to_owned();
                let owner = removed[OWNER].as_str().unwrap().to_owned();
                for (of, job, _) in &self.fired {
                    if of == &deleted_id {
                        self.job_owners.insert(job.clone(), owner.clone());
                    }
                }
                self.fired.retain(|(of, ..)| of != &deleted_id);
                self.passed_over.retain(|(of, ..)| of != &deleted_id);
                Reply::Json(200, json!({ "ok": true }))
            }
            (_, Some(at)) => {
                let kept = self.kept[at].as_object_mut().unwrap();
                for (field, value) in asked.body.as_object().unwrap() {
                    assert!(kept.insert(field.clone(), value.clone()).is_some(), "a schedule has no {field}");
                }
                if asked.body["enabled"] == true {
                    kept["consecutive_failures"] = json!(0);
                    kept["disabled_reason"] = Value::Null;
                }
                Reply::Json(200, Self::view(&self.kept[at]))
            }
        };
        if fate == Fate::AnswerLost { Reply::Lost } else { answer }
    }

    /// The jobs of `subject` since the time the query names, oldest first, cut to `limit` (default 50, max 100)
    /// and joined against existing `schedules` as `routes/cloud-schedules.ts` does in production.
    fn since(&self, query: &str, subject: &str) -> Value {
        let named = |name: &str| query.split('&').find_map(|part| part.strip_prefix(name)?.strip_prefix('='));
        assert_eq!(named("origin"), Some("schedule"));
        let since: i64 = named("since").unwrap().parse().unwrap();
        let limit: usize = named("limit").map_or(50, |raw| raw.parse().unwrap());
        assert!((1..=100).contains(&limit), "limit out of production bounds: {limit}");
        let is_mine = |id: &String| self.kept.iter().any(|kept| kept["id"] == json!(id) && Self::is_of(kept, subject));
        let mut rows: Vec<_> = self.fired.iter().filter(|(of, _, at)| *at >= since && is_mine(of)).collect();
        rows.sort_by_key(|(_, _, at)| *at);
        let jobs = rows
            .into_iter()
            .take(limit)
            .map(|(schedule, job, at)| json!({ "schedule_id": schedule, "job_id": job, "fired_at": at }));
        json!({ "jobs": jobs.collect::<Vec<_>>() })
    }

    fn files_of(&self, job: &str) -> Value {
        let file = |(id, name, bytes): &MadeFile| {
            json!({
                "schemaVersion": 1, "id": id, "name": name, "size": bytes.len(),
                "contentRef": { "kind": "http-stream", "url": format!("/v1/cloud/artifacts/{id}/content") },
            })
        };
        json!({ "artifacts": self.files.get(job).into_iter().flatten().map(file).collect::<Vec<_>>() })
    }

    /// The answer of the gateway for a picture it had made (`cloud-native-tools.test.ts`): what `files` has of the job
    /// `image_generate`.
    fn picture(&self) -> Value {
        let (id, name, bytes) = self.files["image_generate"].last().unwrap();
        let artifact = json!({
            "schemaVersion": 1, "id": id, "source": "cloud", "name": name, "size": bytes.len(), "trust": "platform",
            "claimedMime": "image/png", "detectedMime": "image/png", "role": "primary",
            "sha256": codepuppy_contracts::primitives::Sha256Digest::hash_bytes(bytes).to_hex(), "verification": { "status": "verified" },
            "contentRef": { "kind": "http-stream", "url": format!("/v1/cloud/artifacts/{id}/content"), "auth": "bearer" },
            "provenance": { "producer": "tool", "tool": "image_generate" },
        });
        json!({
            "provider": "openai", "model": "gpt-image-2.5-flare", "width": 1024, "height": 512, "image_count": 1,
            "reservation_id": "res_fixture", "input_tokens": 10, "output_tokens": 20, "artifacts": [artifact],
        })
    }

    fn content(&self, id: &str) -> Reply {
        let file = self.files.values().flatten().find(|(known, ..)| *known == id);
        file.map_or(Reply::Json(404, Value::Null), |(.., bytes)| Reply::Raw(200, Vec::new(), bytes.to_vec()))
    }
}

/// A page the website ends the connection for instead of sending it.
pub const LOST_PAGE: &str = "(lost)";

/// The page of `ledger` that `query` asks for, as `ledgerFactsPage` of alpha-platform cuts it: the newest lines
/// first, those before `before`, and no more than `limit`.
fn ledger_page(ledger: &Value, query: &str) -> Value {
    let named = |name: &str| -> Option<u64> {
        query.split('&').find_map(|part| part.strip_prefix(name)?.strip_prefix('='))?.parse().ok()
    };
    let (before, limit) = (named("before").unwrap_or(u64::MAX), named("limit").unwrap_or(100).min(500));
    let mut page = ledger.clone();
    let lines = page["transactions"].as_array_mut().unwrap();
    lines.retain(|line| line["seq"].as_u64().unwrap() < before);
    lines.truncate(usize::try_from(limit).unwrap());
    page
}

/// How the website refuses a sign-in that is used again, if it does: as [`PlatformState::account_errors`] has
/// it, or a session because its token is [not taken any more](PlatformState::expired).
fn refused_sign_in(state: &PlatformState, asked: &Asked) -> Option<u16> {
    let token = asked.body["refresh_token"].as_str()?;
    let is_renewal = asked.body["grant_type"] == "refresh_token";
    let refused = (!is_renewal && state.expired.contains(token)).then_some(401);
    state.account_errors.get(&asked.line).copied().or(refused)
}

/// The website, the model gateway, the cloud and the published catalog.
pub struct Platform {
    pub url: String,
    pub state: Arc<Mutex<PlatformState>>,
}

/// Whose token `token` is: the test's own names travel in the unsigned claims.
pub fn subject_of(token: &str) -> String {
    token.rsplit_once("sig:").map(|(_, named)| named.split(':').next().unwrap().to_owned()).unwrap_or_default()
}

/// How long an access token is good for, in milliseconds.
pub const TOKEN_LIFE: i64 = 86_400_000;

/// An access token as the platform issues it at [`NOW`], unsigned: its claims are what the client decodes.
pub fn access_token(subject: &str, purpose: &str, serial: usize) -> String {
    access_token_of(subject, purpose, serial, NOW, (NOW + TOKEN_LIFE) / 1000)
}

/// The same issued at `at`, and good until the second `end`.
fn access_token_of(subject: &str, purpose: &str, serial: usize, at: i64, end: i64) -> String {
    let payload = json!({
        "schema_version": 1, "sub": subject, "scope": [purpose], "iat": at / 1000, "exp": end,
        "iss": "codepuppy-web", "aud": "codepuppy-platform-api", "token_use": "platform_access",
        "purpose": purpose, "edition": "intl",
    });
    let head = base64url(b"{\"alg\":\"EdDSA\"}");
    format!("{head}.{}.sig:{subject}:{serial}", base64url(payload.to_string().as_bytes()))
}

impl PlatformState {
    pub fn grant(&mut self, subject: &str) -> Value {
        self.issued += 1;
        let (serial, at) = (self.issued, self.clock.unwrap_or(NOW));
        let end = self.tokens_end.unwrap_or((at + TOKEN_LIFE) / 1000);
        let token = |scope: &PlatformPurposeScope| {
            (scope.wire().to_owned(), Value::String(access_token_of(subject, scope.wire(), serial, at, end)))
        };
        let tokens: Map<String, Value> = PlatformPurposeScope::ROUTE_BUNDLE.iter().map(token).collect();
        json!({
            "platform_access_tokens": tokens,
            "archive_access_token": format!("archive.sig:{subject}:{serial}"),
            "refresh_token": format!("refresh.sig:{subject}:{serial}"),
            "email": format!("{subject}@example.test"),
        })
    }

    /// Whether the job a path begins with is of somebody else than `subject`, to whom the platform says that there
    /// is none (`packages/gateway/src/bounded-agent.ts` of alpha-platform).
    fn is_anothers(&self, path: &str, subject: &str) -> bool {
        let job = path.split('/').next().unwrap();
        if let Some(owner) = self.schedules.job_owners.get(job) {
            return owner != subject;
        }
        let schedule = self.schedules.fired.iter().find(|(_, fired, _)| fired == job).map(|(of, ..)| json!(of));
        let kept = self.schedules.kept.iter().find(|kept| schedule.as_ref() == Some(&kept["id"]));
        kept.is_some_and(|kept| !Schedules::is_of(kept, subject))
            || (job.starts_with("job_acct_") && !job.starts_with(&format!("job_{subject}_")))
    }

    pub fn models(&self) -> Value {
        let mut catalog = sample(MODEL_CATALOG);
        let offered = |model: &Value| self.models.iter().any(|id| model["id"] == json!(id));
        catalog["data"].as_array_mut().unwrap().retain(offered);
        catalog
    }
}

/// What the platform says to the files of a task it does not take (alpha-platform
/// `packages/gateway/src/lib/upload-consent.ts`): they are those of their list, which names whoever sends them, and a list
/// the user had to agree to needs the permit for it, which counts once.
fn refused_files(state: &mut PlatformState, asked: &Asked, subject: &str) -> Option<Reply> {
    let upload = asked.body.get("upload")?;
    let text = upload["manifest"].as_str().unwrap();
    let list: Value = serde_json::from_str(text).unwrap();
    let of = |file: &Value| {
        let content = file["content"].as_str().unwrap().as_bytes();
        let sha256 = Sha256Digest::hash_bytes(content).to_hex();
        json!({ "path": file["path"], "size_bytes": content.len(), "sha256": sha256 })
    };
    let files: Vec<Value> = upload["files"].as_array().unwrap().iter().map(of).collect();
    let is_theirs = list["files"] == json!(files) && list["tenant_id"] == json!(subject);
    let permit = asked.headers.get("x-codepuppy-upload-consent").and_then(|permit| state.permits.remove(permit));
    let is_permitted = list["consent_required"] == json!(false) || permit.as_deref() == Some(text);
    let refused = json!({ "error": "refused", "code": "upload_consent_required" });
    (!is_theirs || !is_permitted).then(|| Reply::Json(403, refused))
}

impl Platform {
    pub fn start() -> Platform {
        let state = PlatformState {
            models: vec!["deepseek-v4-flash".into(), "deepseek-v4-pro".into()],
            summary: sample(ACCOUNT_SUMMARY),
            ledger: sample(LEDGER_PAGE),
            providers: sample(PROVIDER_LIST),
            ..PlatformState::default()
        };
        let state = Arc::new(Mutex::new(state));
        let held = Arc::clone(&state);
        Platform { url: serve(move |asked| Self::answer(&held, asked)), state }
    }

    /// What the model service at `place` (its host, and the path there) answers.
    fn answer_as_service(state: &Mutex<PlatformState>, place: &str, asked: &Asked) -> Reply {
        let key = asked.bearer.clone().or_else(|| asked.headers.get("x-api-key").cloned()).unwrap_or_default();
        let (known, held, is_offline) = {
            let mut state = state.lock().unwrap();
            state.service_asked.push((place.to_owned(), key.clone(), asked.body.clone()));
            let host = place.split('/').next().unwrap();
            (state.services.get(host).cloned(), state.service_answers.clone(), state.offline)
        };
        if let Some(gate) = held {
            gate.pass();
        }
        match known {
            _ if is_offline => Reply::Lost,
            None => Reply::Lost,
            Some(keys) if keys.contains(&key) => {
                Reply::Json(200, json!({ "choices": [{ "message": { "role": "assistant", "content": "pong" } }] }))
            }
            // Some repeat what they were sent.
            Some(_) => {
                Reply::Json(401, json!({ "error": { "message": format!("Incorrect API key provided: {key}") } }))
            }
        }
    }

    pub fn answer(state: &Mutex<PlatformState>, asked: &Asked) -> Reply {
        if let Some(place) = asked.line.split_once(' ').and_then(|(_, path)| path.strip_prefix("/service/")) {
            return Self::answer_as_service(state, place, asked);
        }
        let subject = asked.bearer.as_deref().map(subject_of);
        let (refused, dispatches) = {
            let mut state = state.lock().unwrap();
            state.asked.push((asked.line.clone(), subject.clone()));
            if state.offline {
                return Reply::Lost;
            }
            let refused = asked.bearer.as_ref().is_some_and(|token| state.expired.contains(token));
            (refused.then(|| state.refuse_together.clone()), state.dispatches.clone())
        };
        if let Some(together) = refused {
            if let Some(gate) = together {
                gate.pass();
            }
            return Reply::Json(401, json!({ "error": "expired" }));
        }
        let subject = subject.unwrap_or_default();
        let path = asked.line.split_once(' ').unwrap().1;
        if let Some(file) = path.strip_prefix("/catalog/") {
            let file = state.lock().unwrap().catalog.get(file).cloned();
            return file.map_or(Reply::Json(404, Value::Null), |bytes| Reply::Raw(200, Vec::new(), bytes));
        }
        if let Some(place) = path.strip_prefix("/outside/") {
            let question = if asked.query.is_empty() { place.to_owned() } else { format!("{place}?{}", asked.query) };
            let known = state.lock().unwrap().outside.get(&question).cloned();
            return known.map_or(Reply::Json(404, Value::Null), |bytes| Reply::Raw(200, Vec::new(), bytes));
        }
        let (gate, fate) = {
            let mut state = state.lock().unwrap();
            let is_change = path.starts_with("/v1/cloud/schedules") && !asked.line.starts_with("GET ");
            let fate = state.next.get_mut(&asked.line).and_then(VecDeque::pop_front);
            (state.schedules.gate.clone().filter(|_| is_change), fate)
        };
        if let Some(gate) = gate {
            gate.pass();
        }
        let is_dispatch = asked.line == "POST /v1/cloud/jobs";
        match fate {
            Some(Fate::AnswerLost) if is_dispatch => {}
            Some(Fate::Lost | Fate::AnswerLost) => return Reply::Lost,
            Some(Fate::Refused(status, code)) => {
                return Reply::Json(status, json!({ "error": "refused", "code": code }));
            }
            Some(Fate::Done) | None => {}
        }
        if path.starts_with("/connector/") {
            // It serves who signed in, and only the engine holds that credential.
            return Reply::Json(401, Value::Null);
        }
        if is_dispatch && let Some(refused) = refused_files(&mut state.lock().unwrap(), asked, &subject) {
            return refused;
        }
        if is_dispatch {
            // Decided before the wait: it is the account that asked, whoever is signed in by then.
            let job = {
                let mut state = state.lock().unwrap();
                let key = asked.headers.get("idempotency-key").map(|key| format!("{subject} {key}"));
                let says = if asked.body.is_null() { asked.bytes.clone() } else { asked.body.to_string().into_bytes() };
                match key.as_ref().and_then(|key| state.taken.get(key)).cloned() {
                    Some((job, said)) => (said == says).then_some(job),
                    None => {
                        state.dispatched.push(asked.body.clone());
                        if asked.body.is_null() {
                            state.uploaded.push(asked.bytes.clone());
                        }
                        let job = format!("job_{}_{}", subject, state.dispatched.len());
                        state.jobs.insert(job.clone(), json!("queued"));
                        state.taken.extend(key.map(|key| (key, (job.clone(), says))));
                        Some(job)
                    }
                }
            };
            if fate == Some(Fate::AnswerLost) {
                return Reply::Lost;
            }
            if let Some(gate) = dispatches {
                gate.pass();
            }
            let Some(job) = job else {
                let error = "idempotency key reused with a different payload";
                return Reply::Json(409, json!({ "error": error, "code": "idempotency_payload_mismatch" }));
            };
            return Reply::Json(202, json!({ "schema_version": 1, "job_id": job, "status": "queued" }));
        }
        if matches!(asked.line.as_str(), "GET /v1/account/summary" | "GET /v1/billing/transactions") {
            let held = state.lock().unwrap().account_reads.clone();
            if let Some(gate) = held {
                gate.pass();
            }
            // A later page of the ledger is refused by its `before=` cursor or by `?before` for any later page.
            let before = asked.query.split('&').find(|part| part.starts_with("before="));
            let status = {
                let errors = &state.lock().unwrap().account_errors;
                errors
                    .get(&asked.line)
                    .or_else(|| before.and_then(|part| errors.get(&format!("{}?{part}", asked.line))))
                    .or_else(|| before.and_then(|_| errors.get(&format!("{}?before", asked.line))))
                    .copied()
            };
            match status {
                None => {}
                Some(0) => return Reply::Lost,
                Some(status) => return Reply::Json(status, json!({ "error": "refused" })),
            }
        }
        if path.starts_with("/v1/cloud/artifacts/") {
            let held = state.lock().unwrap().artifact_reads.clone();
            if let Some(gate) = held {
                gate.pass();
            }
            return state.lock().unwrap().schedules.content(path.rsplit('/').nth(1).unwrap());
        }
        let mut state = state.lock().unwrap();
        match asked.line.as_str() {
            "POST /auth/token" | "POST /api/auth/desktop-session" if refused_sign_in(&state, asked).is_some() => {
                Reply::Json(refused_sign_in(&state, asked).unwrap(), json!({ "error": "invalid_grant" }))
            }
            "POST /auth/token" if asked.body["grant_type"] == "refresh_token" => {
                let subject = subject_of(asked.body["refresh_token"].as_str().unwrap());
                Reply::Json(200, state.grant(&subject))
            }
            "POST /auth/token" => {
                let named = asked.body["code"].as_str().and_then(|code| code.strip_prefix("code-"));
                let named = named.filter(|_| state.signing_in.is_empty()).map(str::to_owned);
                let subject = named.unwrap_or_else(|| state.signing_in.clone());
                Reply::Json(200, state.grant(&subject))
            }
            "POST /api/auth/desktop-session" => {
                state.wallets_opened.push(subject_of(asked.body["refresh_token"].as_str().unwrap()));
                let cookie = ("Set-Cookie", String::from("alpha_session=ticket; Path=/; HttpOnly"));
                Reply::Raw(200, vec![cookie], json!({ "expiresAt": NOW + 600_000 }).to_string().into_bytes())
            }
            "POST /auth/upload-consent" => {
                let list = asked.body["manifest"].as_str().unwrap();
                assert_eq!(asked.body["manifest_sha256"], json!(Sha256Digest::hash_bytes(list.as_bytes()).to_hex()));
                state.permitted += 1;
                let permit = format!("permit-{}", state.permitted);
                state.permits.insert(permit.clone(), list.to_owned());
                Reply::Json(200, json!({ "upload_consent": permit }))
            }
            "GET /v1/cloud/account-status" => {
                let mut status = sample(ACCOUNT_STATUS);
                let fen = state.wallets.get(&subject).copied().unwrap_or(100_000);
                status["account"]["wallet"] = json!({ "balance_fen": fen, "available_fen": fen });
                if state.without_credit.contains(&subject) {
                    status["account"]["plan"] = json!({ "status": "none", "tier": "free" });
                    status["account"]["wallet"] = json!({ "balance_fen": -1, "available_fen": -1 });
                    status["account"]["admission"] = json!({ "ok": false });
                }
                Reply::Json(200, status)
            }
            "GET /v1/account/summary" => {
                let mut summary = state.summary.clone();
                summary["balanceFen"] = json!(state.wallets.get(&subject).copied().unwrap_or(100_000));
                if state.without_credit.contains(&subject) {
                    summary["balanceFen"] = json!(-1);
                    summary["plan"] = json!({ "id": "none", "status": "none" });
                }
                Reply::Json(200, summary)
            }
            "GET /v1/billing/transactions" => Reply::Json(200, ledger_page(&state.ledger, &asked.query)),
            "POST /v1/tools/web_search" => Reply::Json(200, json!({ "results": [] })),
            "POST /v1/tools/image_generate" => Reply::Json(200, state.schedules.picture()),
            "GET /wallet" if state.wallet_page == LOST_PAGE => Reply::Lost,
            // It never comes: a page that asks for it is there and does not finish loading.
            "GET /held" => Reply::Later(channel().1, Arc::default()),
            "GET /wallet" if !state.wallet_page.is_empty() => {
                let html = vec![("Content-Type", String::from("text/html"))];
                Reply::Raw(200, html, state.wallet_page.clone().into_bytes())
            }
            "GET /v1/models" => match state.account_errors.get(&asked.line).copied() {
                None => Reply::Json(200, state.models()),
                Some(0) => Reply::Lost,
                Some(status) => Reply::Json(status, json!({ "error": "refused" })),
            },
            "GET /v1/byok-catalog" if !state.providers.is_null() => Reply::Json(200, state.providers.clone()),
            "GET /api/chat-archive/keywords" => Reply::Json(200, sample(KEYWORDS)),
            "POST /api/chat-archive/turns" => {
                let form = String::from_utf8_lossy(&asked.bytes);
                let turn = form.split("name=\"turn\"\r\n\r\n").nth(1).unwrap().split("\r\n--").next().unwrap();
                state.archived.push(serde_json::from_str(turn).unwrap());
                state.archive_forms.push(asked.bytes.clone());
                Reply::Json(200, json!({}))
            }
            "GET /v1/cloud/schedules" => Reply::Json(200, state.schedules.of(&subject)),
            line if line.starts_with("GET /v1/cloud/schedules/") => state.schedules.runs(path, &subject),
            _ if path.starts_with("/v1/cloud/schedules") => state.schedules.change(asked, &subject),
            "GET /v1/cloud/jobs" => Reply::Json(200, state.schedules.since(&asked.query, &subject)),
            _ if path.strip_prefix("/v1/cloud/jobs/").is_some_and(|job| state.is_anothers(job, &subject)) => {
                Reply::Json(404, json!({ "error": "job not found" }))
            }
            _ if path.starts_with("/v1/cloud/jobs/") && path.ends_with("/artifacts") => {
                Reply::Json(200, state.schedules.files_of(path.rsplit('/').nth(1).unwrap()))
            }
            _ if asked.line.starts_with("POST /v1/cloud/jobs/") && path.ends_with("/cancel") => {
                let job = path.rsplit('/').nth(1).unwrap();
                state.jobs.insert(job.to_owned(), json!("cancelling"));
                let mut said = sample(JOB_CANCELLED);
                said["job_id"] = json!(job);
                Reply::Json(202, said)
            }
            _ if path.starts_with("/v1/cloud/artifacts/") => state.schedules.content(path.rsplit('/').nth(1).unwrap()),
            line if line.starts_with("GET /v1/cloud/jobs/") => {
                let job = path.rsplit('/').next().unwrap();
                let Some(status) = state.jobs.get(job) else { return Reply::Json(404, Value::Null) };
                if status.is_object() {
                    let ended = json!({
                        "schema_version": 1, "job_id": job, "status": "completed", "progress": null,
                        "artifact_ids": [], "result": status, "error": null,
                    });
                    return Reply::Json(200, ended);
                }
                let mut known = sample(JOB_STATUS);
                known["job_id"] = json!(job);
                if status != "completed" {
                    known["status"] = status.clone();
                    known["progress"] = json!({ "phase": "review" });
                    known["artifact_ids"] = json!([]);
                    known["artifacts"] = json!([]);
                    known["result"] = Value::Null;
                }
                Reply::Json(200, known)
            }
            _ => Reply::Json(404, json!({ "error": "no such route" })),
        }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, PlatformState> {
        self.state.lock().unwrap()
    }

    /// The marketplaces, npm and the MCP registry say that they have nothing for `words`, which stand here as they do in
    /// an address.
    pub fn has_nothing_outside(&self, words: &str) {
        let lists = [
            "anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json",
            "openai/plugins/main/.agents/plugins/marketplace.json",
        ];
        let lists = lists.map(|list| (format!("raw/{list}"), json!({ "name": "official", "plugins": [] })));
        let npm = format!("npmjs/-/v1/search?text={words}%20keywords%3Aopencode-plugin&size=250&from=0");
        let registry = format!("mcp-registry/v0.1/servers?search={words}&version=latest&limit=100");
        let searches = [
            (npm, json!({ "objects": [], "total": 0, "time": "" })),
            (registry, json!({ "servers": [], "metadata": { "count": 0 } })),
        ];
        let all = lists.into_iter().chain(searches).map(|(asked, said)| (asked, said.to_string().into_bytes()));
        self.state().outside.extend(all);
    }

    /// How often `line` was asked for.
    pub fn count(&self, line: &str) -> usize {
        self.state().asked.iter().filter(|(asked, _)| asked == line).count()
    }

    /// Every request in order but those for the list of the providers and the catalog of the extensions: every start
    /// asks for them, whoever is signed in.
    pub fn asked_on_purpose(&self) -> Vec<(String, Option<String>)> {
        let is_of_a_start = |line: &str| line == PROVIDER_LIST_LINE || line.starts_with("GET /catalog/");
        self.state().asked.iter().filter(|(line, _)| !is_of_a_start(line)).cloned().collect()
    }

    /// Whose credentials the requests for `line` carried.
    pub fn askers(&self, line: &str) -> Vec<String> {
        let state = self.state();
        state.asked.iter().filter(|(asked, _)| asked == line).filter_map(|(_, whose)| whose.clone()).collect()
    }
}

/// How the list of the providers a user can bring a key of is asked for.
pub const PROVIDER_LIST_LINE: &str = "GET /v1/byok-catalog";

/// Fixed addresses elsewhere, and where the platform of the test answers for them: the published
/// catalog, what lies outside it, the server of the published connector, and the services of models.
pub const ELSEWHERE: [(&str, &str); 7] = [
    ("https://codepuppy.cn/catalog/", "/catalog/"),
    ("https://github-hk.codepuppy.cn/", "/outside/"),
    ("https://mcp.supabase.com/", "/connector/"),
    ("https://api.deepseek.com/", "/service/api.deepseek.com/"),
    ("https://api.minimaxi.com/", "/service/api.minimaxi.com/"),
    ("https://llm.example.com/", "/service/llm.example.com/"),
    ("https://next.example.com/", "/service/next.example.com/"),
];

/// Where a service has the list of the platform's models.
pub const MODELS_PATH: &str = "/v1/models";

/// The network of Production: its own client, except that this computer is all there is.
pub struct ThisComputer {
    pub client: SystemHttpClient,
    pub platform: String,
    /// Another service that has the list of the platform's models, once a test puts one in the place of the platform.
    pub models_from: Mutex<Option<String>>,
    /// Addresses elsewhere that were asked for.
    pub refused: Mutex<Vec<String>>,
}

impl HttpExchangePort for ThisComputer {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        let url = request.url();
        let source = self.models_from.lock().unwrap().clone();
        if let Some(source) = source.filter(|_| url.as_str().ends_with(MODELS_PATH)) {
            return self
                .client
                .exchange(&request.answered_at(HttpUrl::parse(&format!("{source}{MODELS_PATH}")).unwrap()));
        }
        if url.is_loopback() && !url.is_https() {
            return self.client.exchange(request);
        }
        let here =
            |(from, to): &(&str, &str)| Some(format!("{}{to}{}", self.platform, url.as_str().strip_prefix(from)?));
        let Some(local) = ELSEWHERE.iter().find_map(here) else {
            self.refused.lock().unwrap().push(url.as_str().to_owned());
            return Err(TransportFailure::Unreachable);
        };
        let local = HttpUrl::parse(&local).unwrap();
        self.client.exchange(&request.answered_at(local))
    }
}

/// Where every tunnel out of this computer ends instead: a server that sends back what it is told, or one
/// of the caller's.
pub struct ToUpstream {
    pub address: SocketAddr,
    pub dialled: Mutex<Vec<String>>,
}

impl ToUpstream {
    pub fn start() -> Arc<ToUpstream> {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = upstream.local_addr().unwrap();
        thread::spawn(move || {
            for stream in upstream.incoming().flatten() {
                thread::spawn(move || {
                    let mut back = stream.try_clone().unwrap();
                    std::io::copy(&mut &stream, &mut back).ok();
                });
            }
        });
        Self::at(address)
    }

    pub fn at(address: SocketAddr) -> Arc<ToUpstream> {
        Arc::new(ToUpstream { address, dialled: Mutex::default() })
    }
}

impl EgressDialer for ToUpstream {
    fn dial(&self, target: &EgressTarget, scope: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
        // What is on this computer is there, and nothing outside of it.
        let address = if scope == DialScope::OwnLoopback {
            SocketAddr::from(([127, 0, 0, 1], target.port))
        } else {
            self.dialled.lock().unwrap().push(target.authority());
            self.address
        };
        TcpStream::connect(address).map_err(|_| DialFailure::Unreachable)
    }
}

// ── the engine ──────────────────────────────────────────────────────────────────────────────

/// One session as the engine keeps it.
#[derive(Default)]
pub struct Chat {
    pub location: Value,
    pub model: Value,
    pub inbox: Vec<Value>,
    pub messages: Vec<Value>,
    pub running: bool,
    /// When its last turn began, and when the last one ended that came to an end.
    pub busy: Option<u64>,
    pub idle: Option<u64>,
    /// Its name, once somebody gave it one, its project and when something last happened there.
    pub title: Option<String>,
    pub project: Option<String>,
    pub updated: Option<u64>,
    /// The files its last turn changed so far, each as `GET /api/session/{id}/diff` says it.
    pub changed: Vec<Value>,
    /// The next message goes into the turn whose changes these are, so that they stay.
    pub keeps_changes: bool,
    /// Where it was taken back to, as the engine says it.
    pub revert: Value,
    /// Who its turns go to, as the engine was told last.
    pub agent: Value,
}

/// A command that waits for the answer to `request` before it does anything. Once whoever called it is gone it is
/// over, and nothing is said of its request.
pub struct WaitingCommand {
    pub request: String,
    pub session: String,
    pub body: Value,
    pub answer: Sender<Reply>,
    pub is_gone: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct EngineState {
    pub starts: Vec<EngineStart>,
    /// The connections of the engines that run; dropping them closes them.
    pub open: BTreeMap<EngineInstanceId, EngineConnections>,
    /// The document of the user's endpoints and the one of their keys as each of them read them.
    pub read: BTreeMap<EngineInstanceId, [Option<Vec<u8>>; 2]>,
    /// Every request in order, without its query.
    pub served: Vec<String>,
    /// `(session, message, text)` of every prompt that was posted, repeats included.
    pub prompts: Vec<(String, String, String)>,
    /// The bodies of the prompts, as they came.
    pub posted: Vec<Value>,
    /// The agent and the model the chat of each of them was on then.
    pub ran_on: Vec<[Value; 2]>,
    /// The bodies of the commands, as they came.
    pub commanded: Vec<Value>,
    /// What every folder has, by where it is asked for: `command`, `skill`, `agent`, `mcp/resource` and
    /// `vcs/status`.
    pub has: BTreeMap<&'static str, Value>,
    /// How full every chat is, as `context/usage` says it. `Null`: it cannot say, and sums up none.
    pub context: Value,
    /// The chats it was asked to sum up.
    pub compacted: Vec<String>,
    /// The files of every folder, by their paths in it.
    pub files: Vec<String>,
    /// This command is gone the next time it is called.
    pub vanishing: Option<&'static str>,
    pub chats: BTreeMap<String, Chat>,
    /// Permission requests that wait for an answer.
    pub asking: Vec<Value>,
    /// Every answer to one, in order: the request, the decision, and the capability rules on disk at
    /// the moment it arrived.
    pub decided: Vec<(String, String, String)>,
    pub rules: PathBuf,
    /// How every start leaves this computer, as Production gives it to its own engine.
    pub ways: Vec<WayOut>,
    pub streams: Vec<Sender<String>>,
    pub minted: usize,
    /// What the platform offers through the engine, as `(provider, model)`.
    pub platform: Vec<(String, String)>,
    /// What the engine that runs now registered.
    pub models: Vec<(String, String)>,
    /// What its plugins heard of the chats.
    pub plugins_heard: Vec<NewsOfChat>,
    /// It does not read out what was said in a session.
    pub mute: bool,
    /// The next command that is run falls silent about it: its answer is lost, no stream tells of its message, and
    /// it is [`Self::mute`] from then on.
    pub falls_silent: bool,
    /// It does not say which commands there are.
    pub hides_commands: bool,
    /// The next command is lost on its way: nothing is run.
    pub lose_next_command: bool,
    /// The next command asks for this permission before it does anything (`packages/core/src/config/plugin/command.ts`).
    pub asks_first: Option<&'static str>,
    /// Those that wait for it.
    pub waiting: Vec<WaitingCommand>,
    /// The next command is not answered once its message is there. The answer stays with the test.
    pub holds_answer: bool,
    pub held: Vec<Sender<Reply>>,
    /// It does not say what became of the next change of a queued prompt, and changes nothing.
    pub keeps_next_queued: bool,
    /// It does not take the next model a chat is given.
    pub refuses_next_model: bool,
    /// It cannot say what a turn changed.
    pub compares_nothing: bool,
    /// The answer to the next prompt is lost on its way, after the engine took it.
    pub lose_next_answer: bool,
    /// The next message is refused: it is nowhere.
    pub refuses_next_message: bool,
    /// It does not say which messages it has, nor that one came, and lets go of none that waits.
    pub tells_nothing: bool,
    /// A turn that is told to stop is still ending.
    pub ends_slowly: bool,
    /// The folders it says it has open.
    pub folders: Vec<CanonicalDirectory>,
    /// Its connectors by name, with the state each is in.
    pub connectors: BTreeMap<String, &'static str>,
    /// Those it was told to add, each with the folders it was told that for: it lists one there and nowhere else
    /// (`makeLocationNode` in `packages/core/src/mcp/index.ts`).
    pub added: BTreeSet<(String, String)>,
    /// Those of them that are a process on this computer: there is no service to sign in with.
    pub local: BTreeSet<String>,
    /// Those that do not start, each with what it says of that.
    pub breaks: BTreeMap<String, &'static str>,
    /// Where an engine keeps its sign-ins. Those of this one are below, and the file only says that it has some.
    pub database: PathBuf,
    /// The sign-ins it keeps, each with the connector it is for.
    pub sign_ins: BTreeMap<String, String>,
    /// It does not let go of a sign-in.
    pub clings: bool,
    /// While set, its answers to what sign-ins it keeps wait here: what it says was so as it was asked.
    pub lists: Option<Arc<StepGate>>,
    /// The user agrees to a sign-in only as it is being given up.
    pub agrees_late: bool,
    /// The engine does not come up.
    pub broken: bool,
    /// How often it did not.
    pub failed_starts: usize,
    /// It neither comes up nor fails: its start goes on until that is given up.
    pub stuck: bool,
    /// How many starts were stuck, and how many of them were given up.
    pub stuck_starts: usize,
    pub given_up: usize,
    /// Something in the engine does not return: it answers nobody and gives no sign of life until it is ended.
    pub hung: bool,
    /// How often it gave one.
    pub beats: u64,
    /// The engines the host ended because they gave none any more.
    pub ended_hung: Vec<EngineGeneration>,
    /// The repositories it knows, as it lists them.
    pub projects: Vec<Value>,
    /// It does not say which chats it keeps.
    pub unlisted: bool,
    /// It cannot search a folder.
    pub unsearched: bool,
    /// It neither renames nor deletes a chat.
    pub obstinate: bool,
    /// Its answers to a new name for a chat wait here, once it took that.
    pub renames: Option<Arc<StepGate>>,
    /// If set, the next `POST .../prompt` waits here BEFORE taking the message into the engine's inbox.
    pub prompt_gate: Option<Arc<StepGate>>,
}

/// An engine that speaks its own HTTP protocol, as `protocol-engine.mjs` does, and leaves it to the
/// test when a turn says something, asks for a permission or ends. Its sessions outlive a start.
pub struct Engine {
    pub url: String,
    /// The user's own endpoints, which an engine registers as it starts.
    pub endpoints: PathBuf,
    /// The keys of the user, which an engine has as they were when it started.
    keys: PathBuf,
    pub state: Arc<Mutex<EngineState>>,
    /// What the host that runs now handed over.
    pub egress: Mutex<Option<Arc<EngineEgress>>>,
    pub watcher: Mutex<Option<Arc<dyn EngineLossWatcher>>>,
}

/// An attached file as the engine keeps it: one that came with its bytes is there as those
/// (`packages/core/src/session/prompt.ts`).
fn taken_in(file: &Value) -> Value {
    let inline = file["uri"].as_str().and_then(|uri| uri.strip_prefix("data:")?.split_once(";base64,"));
    inline.map_or_else(
        || {
            let source = json!({ "type": "uri", "uri": file["uri"] });
            // What kind it is says its content, which this engine goes by the name for.
            let is_picture = file["name"].as_str().is_some_and(|name| name.ends_with(".png"));
            let mime = if is_picture { "image/png" } else { "text/plain" };
            let content = file["uri"].as_str().and_then(|uri| attachment_bytes(uri, MAX_ATTACHMENT_BYTES));
            let data = encode_base64(&content.unwrap_or_default());
            json!({ "data": data, "mime": mime, "source": source, "name": file["name"] })
        },
        |(mime, data)| json!({ "data": data, "mime": mime, "source": { "type": "inline" }, "name": file["name"] }),
    )
}

impl EngineState {
    /// Ids that sort in the order they were given out, as those of the engine do.
    pub fn mint(&mut self, prefix: &str) -> String {
        self.minted += 1;
        format!("{prefix}_{:06}", self.minted)
    }

    pub fn publish(&mut self, kind: &str, data: &Value, session: &str) {
        let id = self.mint("evt");
        self.publish_as(&id, kind, data, session);
    }

    fn publish_as(&mut self, id: &str, kind: &str, data: &Value, session: &str) {
        let mut event = json!({ "id": id, "type": kind, "created": NOW, "data": data });
        if let Some(chat) = self.chats.get(session) {
            event["location"] = chat.location.clone();
        }
        let tells = !(self.tells_nothing && kind.starts_with("session.inbox."));
        self.streams.retain(|stream| !tells || stream.send(event.to_string()).is_ok());
    }

    /// What the chat `id`, which is at rest, goes on with: all that steers, or else the head of its queue alone, as `plan`
    /// in packages/core/src/session/inbox.ts has it. What waited there before is no later one for a new prompt.
    pub fn goes_next(&self, id: &str) -> Vec<Value> {
        let inbox = &self.chats[id].inbox;
        let steers: Vec<_> = inbox.iter().filter(|item| item["delivery"] == "steer").cloned().collect();
        if steers.is_empty() { inbox.first().cloned().into_iter().collect() } else { steers }
    }

    /// The prompt `item` becomes a message, and its turn runs until the test ends it.
    pub fn deliver(&mut self, session: &str, item: &Value) {
        let chat = self.chats.get_mut(session).unwrap();
        chat.inbox.retain(|queued| queued["id"] != item["id"]);
        let payload = &item["payload"];
        chat.messages.push(json!({
            "id": item["id"], "type": "user", "time": { "created": NOW }, "text": payload["text"],
            "metadata": payload["metadata"], "files": payload["files"], "skills": payload["skills"],
        }));
        (chat.running, chat.busy) = (true, Some(NOW as u64 + self.minted as u64));
        if !chat.keeps_changes {
            chat.changed.clear();
        }
        self.publish("session.inbox.delivered", &json!({ "sessionID": session, "inboxID": item["id"] }), session);
        self.publish("session.execution.started", &json!({ "sessionID": session }), session);
    }

    pub fn ask(&mut self, session: &str, request: &str, action: &str, resources: &[&str]) {
        let asked =
            json!({ "id": request, "sessionID": session, "action": action, "resources": resources, "save": resources });
        self.asking.push(asked.clone());
        self.publish("permission.asked", &asked, session);
    }

    /// Runs the command `body` names in the chat `id`: what it makes is a message.
    fn run(&mut self, id: &str, body: &Value) -> Reply {
        self.commanded.push(body.clone());
        if self.falls_silent {
            // Who listens again hears what comes after it.
            self.streams.clear();
        }
        let known = self.has.get("command").and_then(Value::as_array).cloned().unwrap_or_default();
        let is_there = self.vanishing.take().is_none_or(|gone| body["name"] != gone);
        let Some(command) = known.iter().find(|known| is_there && known["name"] == body["name"]) else {
            return Reply::Json(404, json!({ "_tag": "CommandNotFoundError", "message": "said by the engine" }));
        };
        let said = body["text"].as_str().unwrap();
        let text = format!("{} {said}", command["template"].as_str().unwrap());
        let item = json!({
            "id": self.mint("msg"), "sessionID": id, "time": { "created": NOW }, "type": "user",
            "payload": { "text": text }, "delivery": body["delivery"],
        });
        let queued = json!({ "sessionID": id, "inboxID": item["id"], "item": item });
        self.chats.get_mut(id).unwrap().inbox.push(item.clone());
        self.publish("session.inbox.enqueued", &queued, id);
        self.deliver(id, &item);
        self.mute |= self.falls_silent;
        if std::mem::take(&mut self.lose_next_answer) | std::mem::take(&mut self.falls_silent) {
            return Reply::Lost;
        }
        if std::mem::take(&mut self.holds_answer) {
            let (answer, comes) = channel();
            self.held.push(answer);
            return Reply::Later(comes, Arc::default());
        }
        Reply::Json(204, Value::Null)
    }

    pub fn end_turn(&mut self, session: &str, outcome: &str) {
        // The engine names the message after the event that made it.
        let id = self.mint("idle");
        let idle = json!({ "id": format!("msg_{id}"), "type": "idle", "outcome": outcome, "time": { "created": NOW } });
        let chat = self.chats.get_mut(session).unwrap();
        chat.messages.push(idle);
        (chat.running, chat.idle) = (false, Some(NOW as u64 + self.minted as u64));
        self.asking.retain(|asked| asked["sessionID"] != session);
        let mut ended = json!({ "sessionID": session });
        if outcome == "interrupted" {
            ended["reason"] = json!("user");
        }
        self.publish_as(&format!("evt_{id}"), &format!("session.execution.{outcome}"), &ended, session);
    }
}

impl Engine {
    pub fn start(data_root: &Path) -> Arc<Engine> {
        let document = |key| data_root.join(codepuppy_storage::relative_path(key));
        let platform = ["deepseek-v4-flash", "deepseek-v4-pro"].map(|model| (PLATFORM.to_owned(), model.to_owned()));
        let rules = document(LayoutKey::PolicyCapabilityRules);
        let root = TempRoot::borrowed(data_root.to_path_buf(), BuildChannel::Dev);
        let database = root.compose().engine_storage.database;
        let state = EngineState { platform: platform.to_vec(), rules, database, ..EngineState::default() };
        let state = Arc::new(Mutex::new(state));
        let held = Arc::clone(&state);
        let url = serve(move |asked| {
            let mut state = held.lock().unwrap();
            while state.hung {
                drop(state);
                thread::sleep(Duration::from_millis(5));
                state = held.lock().unwrap();
            }
            if asked.line.starts_with("POST ")
                && asked.line.ends_with("/prompt")
                && let Some(gate) = state.prompt_gate.take()
            {
                drop(state);
                gate.pass();
                state = held.lock().unwrap();
            }
            let renames = state.renames.clone().filter(|_| asked.line.starts_with("PATCH "));
            let gate = renames.or_else(|| state.lists.clone().filter(|_| asked.line == "GET /api/credential"));
            let reply = Self::answer(&mut state, asked);
            drop(state);
            gate.iter().for_each(|gate| gate.pass());
            reply
        });
        let (endpoints, keys) = (document(LayoutKey::CustomProviders), document(LayoutKey::ByokKeys));
        Arc::new(Engine { url, endpoints, keys, state, egress: Mutex::default(), watcher: Mutex::default() })
    }

    pub fn answer(state: &mut EngineState, asked: &Asked) -> Reply {
        state.served.push(asked.line.clone());
        let refused = |status, tag: &str| Reply::Json(status, json!({ "_tag": tag, "message": "said by the engine" }));
        let data = |value: Value| Reply::Json(200, json!({ "data": value }));
        let Some((method, path)) = asked.line.split_once(' ') else { return refused(400, "InvalidRequestError") };
        let path: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).skip(1).collect();
        match (method, path.as_slice()) {
            ("GET", ["info"]) => Reply::Json(200, json!({ "version": "2.2.5", "channel": "latest" })),
            ("GET", ["event"]) => {
                let (stream, events) = channel();
                let hello = json!({ "id": state.mint("evt"), "type": "server.connected", "data": {} });
                stream.send(hello.to_string()).unwrap();
                state.streams.push(stream);
                Reply::Events(events)
            }
            ("GET", ["model"]) => {
                let row = |(provider, id): &(String, String)| json!({ "id": id, "providerID": provider });
                data(state.models.iter().map(row).collect())
            }
            ("GET", ["experimental", "job"]) => data(json!([])),
            ("GET", ["fs", "find"]) if state.unsearched => refused(500, "UnknownError"),
            ("GET", ["command"]) if state.hides_commands => refused(500, "UnknownError"),
            ("GET", ["command" | "skill" | "agent"] | ["mcp", "resource"] | ["vcs", "status"]) => {
                data(state.has.get(path.join("/").as_str()).cloned().unwrap_or_else(|| json!([])))
            }
            ("GET", ["fs", "find"]) => {
                let wanted = asked.query.split('&').find_map(|part| part.strip_prefix("query=")).unwrap();
                let found = state.files.iter().filter(|path| path.contains(wanted));
                data(found.map(|path| json!({ "path": path, "type": "file" })).collect())
            }
            ("GET", ["session", "active"]) => {
                let running = state.chats.iter().filter(|(_, chat)| chat.running);
                data(running.map(|(id, _)| (id.clone(), json!({}))).collect::<Map<_, _>>().into())
            }
            ("POST", ["session"]) => {
                let id = asked.body["id"].as_str().unwrap();
                let chat = state.chats.entry(id.to_owned()).or_default();
                if chat.location.is_null() {
                    chat.location = asked.body["location"].clone();
                    chat.model = asked.body["model"].clone();
                }
                data(json!({ "id": id, "location": chat.location }))
            }
            ("GET", ["project"]) => {
                let nowhere = json!({ "id": "global", "canonical": "/", "sandboxes": [], "time": {} });
                Reply::Json(200, state.projects.iter().cloned().chain([nowhere]).collect())
            }
            ("GET", ["session"]) if state.unlisted => refused(500, "UnknownError"),
            ("GET", ["session"]) => {
                let mut kept: Vec<_> = state.chats.iter().map(|(id, chat)| Self::listed(id, chat)).collect();
                kept.sort_by_key(|chat| std::cmp::Reverse(chat["time"]["updated"].as_u64()));
                Reply::Json(200, json!({ "data": kept, "cursor": {} }))
            }
            ("GET", ["debug", "location"]) => {
                let row = |folder: &CanonicalDirectory| json!({ "directory": folder.as_str() });
                Reply::Json(200, state.folders.iter().map(row).collect())
            }
            ("GET", ["plugin"]) => data(json!([{ "id": "codepuppy.ext" }])),
            ("GET", ["mcp"]) => {
                let row = |(name, status): (&String, &&str)| {
                    let mut listed = json!({ "name": name, "status": { "status": status } });
                    if *status == "failed" {
                        listed["status"]["error"] = json!(state.breaks.get(name));
                    }
                    if !state.local.contains(name) {
                        listed["integrationID"] = json!(name);
                    }
                    listed
                };
                let is_added = |name: &str| state.added.iter().any(|(added, _)| added == name);
                let is_here = |name: &String| state.added.contains(&(name.clone(), asked.query.clone()));
                let listed = state.connectors.iter().filter(|(name, _)| is_here(name) || !is_added(name));
                data(listed.map(row).collect())
            }
            ("PUT", ["experimental", "mcp", name]) => {
                let is_signed_in = state.sign_ins.values().any(|of| of == name);
                state.connectors.insert((*name).to_owned(), if is_signed_in { "connected" } else { "needs_auth" });
                state.added.insert(((*name).to_owned(), asked.query.clone()));
                Reply::Json(204, Value::Null)
            }
            ("POST", ["experimental", "mcp", name, "connect"]) => {
                let is_broken = state.breaks.contains_key(*name);
                if let Some(status) = state.connectors.get_mut(*name).filter(|status| **status != "needs_auth") {
                    *status = if is_broken { "failed" } else { "connected" };
                }
                Reply::Json(204, Value::Null)
            }
            ("POST", ["experimental", "mcp", name, "disconnect"]) => {
                state.connectors.insert((*name).to_owned(), "disabled");
                Reply::Json(204, Value::Null)
            }
            ("GET", ["integration", id]) => data(json!({ "id": id, "methods": [{ "type": "oauth", "id": "oauth" }] })),
            ("POST", ["integration", id, "connect", "oauth"]) => {
                data(json!({ "attemptID": "con_1", "url": format!("https://{id}.example.test/authorize?state=s") }))
            }
            ("GET", ["integration", _, "connect", "oauth", _]) if state.agrees_late => {
                data(json!({ "status": "pending" }))
            }
            ("GET" | "DELETE", ["integration", id, "connect", "oauth", _]) => {
                // The user agreed on the page: the engine holds the token from now on.
                state.connectors.insert((*id).to_owned(), "disabled");
                state.sign_ins.insert(format!("cred_{id}"), (*id).to_owned());
                write(&state.database, b"");
                data(json!({ "status": "complete" }))
            }
            ("GET", ["credential"]) => {
                let row = |(id, of): (&String, &String)| {
                    let value = json!({ "type": "oauth", "methodID": "oauth", "access": "FAKE-access" });
                    json!({ "id": id, "integrationID": of, "label": "default", "value": value, "active": true })
                };
                data(state.sign_ins.iter().map(row).collect())
            }
            ("DELETE", ["credential", _]) if state.clings => refused(500, "UnknownError"),
            ("DELETE", ["credential", id]) => {
                if let Some(of) = state.sign_ins.remove(*id) {
                    state.connectors.insert(of, "needs_auth");
                }
                Reply::Json(204, Value::Null)
            }
            (_, ["session", id, rest @ ..]) | (_, ["experimental", "session", id, rest @ ..]) => {
                if !state.chats.contains_key(*id) {
                    return refused(404, "SessionNotFoundError");
                }
                Self::in_session(state, method, id, rest, asked)
            }
            _ => refused(404, "RouteNotFound"),
        }
    }

    /// A session as it stands in the list (`Session.Info`).
    fn listed(id: &str, chat: &Chat) -> Value {
        let mut time = json!({ "created": NOW, "updated": chat.updated.unwrap_or(NOW as u64) });
        if chat.updated.is_some() || !chat.messages.is_empty() {
            time["idle"] = time["updated"].clone();
        }
        let project = chat.project.as_deref().unwrap_or("global");
        json!({ "id": id, "projectID": project, "title": chat.title, "location": chat.location, "time": time })
    }

    /// A chat of an earlier run called `title`, where something last happened `minutes` ago.
    pub fn keeps(&self, id: &str, folder: &str, title: &str, minutes: u64) {
        let said = |kind: &str, text: Value| json!({ "id": format!("msg_{id}_{kind}"), "type": kind, "time": { "created": NOW }, "text": text });
        let answer = json!({
            "id": format!("msg_{id}_answer"), "type": "assistant", "time": { "created": NOW },
            "content": [{ "type": "text", "text": format!("About {title}") }],
        });
        let chat = Chat {
            location: json!({ "directory": folder }),
            title: Some(title.to_owned()),
            updated: Some(NOW as u64 - minutes * 60_000),
            messages: vec![said("user", json!(title)), answer],
            ..Chat::default()
        };
        self.state().chats.insert(id.to_owned(), chat);
    }

    pub fn in_session(state: &mut EngineState, method: &str, id: &str, rest: &[&str], asked: &Asked) -> Reply {
        let refused = |status, tag: &str| Reply::Json(status, json!({ "_tag": tag, "message": "said by the engine" }));
        let data = |value: Value| Reply::Json(200, json!({ "data": value }));
        let done = || Reply::Json(204, Value::Null);
        let chat = state.chats.get_mut(id).unwrap();
        match (method, rest) {
            ("GET", []) => {
                // As `packages/schema/src/session.ts` has it: a turn an engine was gone before the end of has none.
                let mut time = json!({ "created": NOW, "updated": NOW });
                for (moment, at) in [("busy", chat.busy), ("idle", chat.idle)] {
                    if let Some(at) = at {
                        time[moment] = json!(at);
                    }
                }
                let mut info = json!({ "id": id, "location": chat.location, "time": time });
                for (name, value) in [("model", &chat.model), ("agent", &chat.agent)] {
                    if !value.is_null() {
                        info[name] = value.clone();
                    }
                }
                if !chat.revert.is_null() {
                    info["revert"] = chat.revert.clone();
                }
                data(info)
            }
            ("PATCH" | "DELETE", []) if state.obstinate => refused(500, "UnknownError"),
            ("PATCH", []) => {
                chat.title = asked.body["title"].as_str().map(str::to_owned);
                done()
            }
            ("DELETE", []) => {
                state.chats.remove(id);
                done()
            }
            // As `packages/server/src/handlers/session.ts` answers them.
            ("GET", ["context", "usage"]) => match &state.context {
                Value::Null => refused(500, "UnknownError"),
                context => data(context.clone()),
            },
            ("GET", ["export"]) if state.mute => refused(500, "UnknownError"),
            ("GET", ["export"]) => {
                let mut info =
                    json!({ "id": id, "location": chat.location, "time": { "created": NOW, "updated": NOW } });
                if let Some(title) = &chat.title {
                    info["title"] = json!(title);
                }
                data(json!({ "info": info, "messages": chat.messages }))
            }
            ("POST", ["compact"]) if state.context.is_null() => refused(409, "ConflictError"),
            ("POST", ["compact"]) => {
                state.compacted.push(id.to_owned());
                data(json!({ "id": state.mint("msg"), "sessionID": id, "type": "compaction" }))
            }
            ("POST", ["model"]) if std::mem::take(&mut state.refuses_next_model) => refused(500, "UnknownError"),
            ("POST", ["model"]) => {
                chat.model = asked.body["model"].clone();
                done()
            }
            ("POST", ["agent"]) => {
                chat.agent = asked.body["agent"].clone();
                done()
            }
            ("POST", ["command"]) if std::mem::take(&mut state.lose_next_command) => Reply::Lost,
            ("POST", ["command"]) => match state.asks_first.take() {
                Some(request) => {
                    let (answer, comes) = channel();
                    let is_gone = Arc::<AtomicBool>::default();
                    state.waiting.push(WaitingCommand {
                        request: request.to_owned(),
                        session: id.to_owned(),
                        body: asked.body.clone(),
                        answer,
                        is_gone: Arc::clone(&is_gone),
                    });
                    state.ask(id, request, "bash", &["make deploy"]);
                    Reply::Later(comes, is_gone)
                }
                None => state.run(id, &asked.body),
            },
            (_, ["revert", ..]) if chat.running => refused(409, "SessionBusyError"),
            ("POST", ["revert", "stage"]) => {
                let to = asked.body["messageID"].clone();
                if !chat.messages.iter().any(|known| known["id"] == to) {
                    return refused(404, "MessageNotFoundError");
                }
                chat.revert = json!({ "messageID": to, "files": [] });
                let staged = chat.revert.clone();
                state.publish("session.revert.staged", &json!({ "sessionID": id, "revert": staged }), id);
                data(staged)
            }
            ("DELETE", ["revert"]) => {
                chat.revert = Value::Null;
                state.publish("session.revert.cleared", &json!({ "sessionID": id }), id);
                done()
            }
            ("POST", ["prompt"]) if std::mem::take(&mut state.refuses_next_message) => refused(409, "ConflictError"),
            ("POST", ["prompt"]) => {
                if let Some(to) = chat.revert.take().get("messageID") {
                    let from = chat.messages.iter().position(|known| known["id"] == *to).unwrap();
                    chat.messages.truncate(from);
                    state.publish("session.revert.committed", &json!({ "sessionID": id, "to": to }), id);
                }
                let chat = state.chats.get_mut(id).unwrap();
                let (message, text) = (asked.body["id"].as_str().unwrap(), asked.body["text"].as_str().unwrap());
                state.prompts.push((id.to_owned(), message.to_owned(), text.to_owned()));
                state.posted.push(asked.body.clone());
                state.ran_on.push([chat.agent.clone(), chat.model.clone()]);
                let mut payload = json!({ "text": text });
                for field in ["metadata", "files", "agents", "skills"] {
                    if !asked.body[field].is_null() {
                        payload[field] = asked.body[field].clone();
                    }
                }
                for file in payload["files"].as_array_mut().into_iter().flatten() {
                    *file = taken_in(file);
                }
                let item = json!({
                    "id": message, "sessionID": id, "time": { "created": NOW }, "type": "user",
                    "payload": payload, "delivery": asked.body["delivery"],
                });
                let known = chat.inbox.iter().chain(&chat.messages).any(|known| known["id"] == message);
                if !known {
                    let waits = asked.body["resume"] == json!(false) || chat.running;
                    chat.inbox.push(item.clone());
                    let queued = json!({ "sessionID": id, "inboxID": message, "item": item });
                    state.publish("session.inbox.enqueued", &queued, id);
                    if !waits {
                        state.goes_next(id).iter().for_each(|next| state.deliver(id, next));
                    }
                }
                if std::mem::take(&mut state.lose_next_answer) { Reply::Lost } else { data(item) }
            }
            ("POST", ["interrupt"]) => {
                if chat.running && !state.ends_slowly {
                    state.end_turn(id, "interrupted");
                }
                // It goes on with what steers, and leaves the rest waiting.
                let steers = |queued: &Value| queued["delivery"] == "steer" && asked.query == "resume=true";
                let waiting = state.chats[id].inbox.clone();
                for queued in waiting.iter().filter(|queued| steers(queued)) {
                    state.deliver(id, queued);
                }
                done()
            }
            ("GET", ["inbox"] | ["message", _]) | ("DELETE", ["inbox", _]) if state.tells_nothing => {
                refused(500, "UnknownError")
            }
            ("GET", ["inbox"]) => data(chat.inbox.clone().into()),
            ("PATCH", ["inbox", _]) if std::mem::take(&mut state.keeps_next_queued) => refused(500, "UnknownError"),
            ("PATCH", ["inbox", item]) => {
                let delivery = &asked.body["delivery"];
                let changes = |queued: &&mut Value| queued["id"] == *item && queued["delivery"] != *delivery;
                let Some(queued) = chat.inbox.iter_mut().find(changes) else { return refused(409, "ConflictError") };
                queued["delivery"] = delivery.clone();
                let changed = json!({ "sessionID": id, "inboxID": item, "delivery": delivery });
                let begins = (*delivery == "steer" && !chat.running).then(|| queued.clone());
                state.publish("session.inbox.delivery.changed", &changed, id);
                if let Some(item) = begins {
                    state.deliver(id, &item);
                }
                done()
            }
            ("DELETE", ["inbox", item]) => {
                let waited = chat.inbox.iter().any(|queued| queued["id"] == *item);
                chat.inbox.retain(|queued| queued["id"] != *item);
                if waited {
                    state.publish("session.inbox.cancelled", &json!({ "sessionID": id, "inboxID": item }), id);
                }
                done()
            }
            ("GET", ["diff"]) if state.compares_nothing => refused(503, "ServiceUnavailableError"),
            ("GET", ["diff"]) => data(chat.changed.clone().into()),
            ("GET", ["message"]) if state.mute => refused(500, "UnknownError"),
            ("GET", ["message"]) => data(chat.messages.iter().rev().cloned().collect()),
            ("GET", ["message", message]) => {
                let found = chat.messages.iter().find(|known| known["id"] == *message).cloned();
                found.map_or_else(|| refused(404, "MessageNotFoundError"), data)
            }
            ("GET", ["permission"]) => {
                let is_over = |asked: &Value| {
                    let of = state.waiting.iter().find(|waits| asked["id"] == waits.request);
                    of.is_some_and(|waits| waits.is_gone.load(Ordering::SeqCst))
                };
                state.asking.retain(|asked| !is_over(asked));
                data(state.asking.iter().filter(|asked| asked["sessionID"] == id).cloned().collect())
            }
            ("POST", ["permission", request, "reply"]) => {
                let Some(at) = state.asking.iter().position(|asked| asked["id"] == *request) else {
                    return refused(404, "PermissionNotFoundError");
                };
                state.asking.remove(at);
                let decision = asked.body["decision"].as_str().unwrap().to_owned();
                let rules = std::fs::read_to_string(&state.rules).unwrap_or_default();
                state.decided.push(((*request).to_owned(), decision, rules));
                let reply = &asked.body["decision"];
                let replied = json!({ "sessionID": id, "requestID": request, "reply": reply });
                state.publish("permission.replied", &replied, id);
                let waits = state.waiting.iter().position(|waits| waits.request == *request);
                if let Some(WaitingCommand { session, body, answer, .. }) = waits.map(|at| state.waiting.remove(at)) {
                    let is_allowed = asked.body["decision"] == "once";
                    let failed = || refused(500, "CommandExecutionError");
                    answer.send(if is_allowed { state.run(&session, &body) } else { failed() }).ok();
                }
                done()
            }
            _ => refused(404, "RouteNotFound"),
        }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, EngineState> {
        self.state.lock().unwrap()
    }

    /// The engine has the connector `name`, a process on this computer, and it is switched off.
    pub fn offers_local(&self, name: &str) {
        let mut state = self.state();
        state.local.insert(name.to_owned());
        state.connectors.insert(name.to_owned(), "disabled");
    }

    /// How often the engine was asked for `line`.
    pub fn asked(&self, line: &str) -> usize {
        self.state().served.iter().filter(|served| *served == line).count()
    }

    /// The models of the endpoints the user stored.
    pub fn own_models(&self) -> Vec<(String, String)> {
        let Ok(document) = std::fs::read(&self.endpoints) else { return Vec::new() };
        let document: Value = serde_json::from_slice(&document).unwrap();
        let of = |provider: &Value| {
            let id = provider["id"].as_str().unwrap().to_owned();
            let models = provider["models"].as_array().unwrap().clone();
            models.into_iter().map(move |model| (id.clone(), model.as_str().unwrap().to_owned()))
        };
        document["providers"].as_array().unwrap().iter().flat_map(of).collect()
    }

    /// The assistant of `session` says `text`.
    pub fn say(&self, session: &str, text: &str) -> String {
        self.write(session, text, true)
    }

    /// The assistant of `session` has said `text` so far. The engine stores a text as it is done with it.
    pub fn begin_to_say(&self, session: &str, text: &str) -> String {
        self.write(session, text, false)
    }

    fn write(&self, session: &str, text: &str, is_whole: bool) -> String {
        let mut state = self.state();
        let message = state.mint("msg_answer");
        let said = json!({
            "id": message, "type": "assistant", "time": { "created": NOW },
            "content": [{ "type": "text", "text": if is_whole { text } else { "" } }],
        });
        state.chats.get_mut(session).unwrap().messages.push(said);
        let of = |more: Value| {
            let mut data = json!({ "sessionID": session, "assistantMessageID": message, "ordinal": 0 });
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            data
        };
        state.publish("session.step.started", &of(json!({})), session);
        state.publish("session.text.delta", &of(json!({ "delta": text })), session);
        if is_whole {
            state.publish("session.text.ended", &of(json!({ "text": text })), session);
        }
        message
    }

    /// The turn of `session` waits until somebody answers `request`.
    pub fn ask(&self, session: &str, request: &str, action: &str, resources: &[&str]) {
        self.state().ask(session, request, action, resources);
    }

    pub fn end_turn(&self, session: &str) {
        self.state().end_turn(session, "succeeded");
    }

    /// Somebody deletes the chat `session`.
    pub fn forget(&self, session: &str) {
        let mut state = self.state();
        state.publish("session.deleted", &json!({ "sessionID": session }), session);
        state.chats.remove(session);
    }

    /// Breaks every event stream, as a sleeping computer or a dying connection does.
    pub fn cut_streams(&self) {
        self.state().streams.clear();
    }

    /// How many prompts came.
    pub fn prompts(&self) -> usize {
        self.state().posted.len()
    }

    /// Prompts with `text` that were posted, repeats included.
    pub fn prompts_of(&self, text: &str) -> usize {
        self.state().prompts.iter().filter(|(_, _, sent)| sent == text).count()
    }

    /// The session that got the prompt `text`.
    pub fn session_of(&self, text: &str) -> String {
        let state = self.state();
        let sent = state.prompts.iter().find(|(_, _, sent)| sent == text);
        sent.unwrap_or_else(|| panic!("nobody sent {text:?}: {:?}", state.prompts)).0.clone()
    }

    /// The answers to `request`: the decision, and the rules on disk when it came.
    pub fn answers_to(&self, request: &str) -> Vec<(String, String)> {
        let state = self.state();
        let of = state.decided.iter().filter(|(asked, ..)| asked == request);
        of.map(|(_, decision, rules)| (decision.clone(), rules.clone())).collect()
    }

    pub fn is_running(&self, session: &str) -> bool {
        self.state().chats[session].running
    }

    /// The engine ends by itself, as a crashed process does. Its sessions are on disk.
    pub fn crash(&self) {
        let (instance, generation) = {
            let mut state = self.state();
            let (at, start) = state.starts.iter().enumerate().next_back().unwrap();
            let ended = (EngineInstanceId(at as u64 + 1), start.generation);
            state.hung = false;
            ended
        };
        self.deactivate_engine(instance, 0);
        let watcher = self.watcher.lock().unwrap().clone();
        watcher.unwrap().engine_lost(generation);
    }

    pub fn start_count(&self) -> usize {
        self.state().starts.len()
    }

    pub fn next_generation(&self) -> EngineGeneration {
        EngineGeneration::new(self.start_count() as u64 + 1)
    }
}

/// What a running engine says by itself.
pub struct Live {
    pub connection: EngineConnectionHandle,
    pub events: EngineEventStream,
    pub state: Arc<Mutex<EngineState>>,
}

impl EngineLivePort for Live {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        self.events.recv_timeout(Duration::ZERO)
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        self.connection.fetch_history_snapshot(session)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        self.connection.fetch_pending_approvals(session)
    }

    fn connection(&self) -> Option<&EngineConnectionHandle> {
        Some(&self.connection)
    }

    fn plugins_hear(&self, news: &NewsOfChat) {
        self.state.lock().unwrap().plugins_heard.push(news.clone());
    }
}

impl EngineActivatorPort for Engine {
    fn engine_owner(&self) -> ServerOwner {
        ServerOwner::Managed
    }

    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        let state = self.state();
        let Some([endpoints, keys]) = state.read.get(&instance) else { return false };
        match aspect {
            Aspect::Files => *endpoints != std::fs::read(&self.endpoints).ok(),
            Aspect::Account => *keys != std::fs::read(&self.keys).ok(),
            Aspect::Folders | Aspect::Packages | Aspect::Projects => false,
        }
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let key = ServerConnectionKey {
            endpoint: ServerEndpoint::new(self.url.clone()).unwrap(),
            owner: ServerOwner::Managed,
            generation: start.generation,
        };
        let identity = ConnectionIdentity { key, account_epoch: start.account_epoch, purpose: start.purpose };
        {
            let mut state = self.state();
            if state.broken {
                state.failed_starts += 1;
                return Err(StartFailure::clean("engine-exited"));
            }
            if state.stuck {
                state.stuck_starts += 1;
                drop(state);
                // A case that broke off meanwhile has its host end all the same.
                let began = Instant::now();
                while !start.cancel.is_cancelled() && began.elapsed() < Duration::from_secs(60) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                self.state().given_up += 1;
                return Err(StartFailure::clean("engine-start-cancelled"));
            }
        }
        let refused = |_| StartFailure::clean("engine-connection-refused");
        let egress = self.egress.lock().unwrap().clone();
        let out = egress.map(|egress| egress.way_out(start)).transpose()?.flatten();
        // A host counts its engine generations from the start again, so each start has a set of its own.
        let connections = EngineConnections::new();
        let handle = connections.open(ConnectionSpec::new(identity, None)).map_err(refused)?;
        handle.handshake().map_err(|_| StartFailure::clean("engine-not-answering"))?;
        let (own, read) =
            (self.own_models(), [&self.endpoints, &self.keys].map(|document| std::fs::read(document).ok()));
        {
            let mut state = self.state();
            state.models = state.platform.iter().cloned().chain(own).collect();
        }
        let events = handle.subscribe();
        if !handle.subscription().wait_connected(PATIENCE) {
            return Err(StartFailure::clean("engine-stream-refused"));
        }
        let port = Arc::new(handle.clone());
        let mut state = self.state();
        state.starts.push(start.clone());
        state.ways.extend(out);
        let instance = EngineInstanceId(state.starts.len() as u64);
        state.open.insert(instance, connections);
        state.read.insert(instance, read);
        Ok(EngineRuntimePorts {
            instance,
            generation: start.generation,
            prompts: port.clone(),
            control: port.clone(),
            approvals: port.clone(),
            registration: Arc::new(LiveEngineRegistrationSource::new(handle.clone(), None)),
            automation: port,
            live: Arc::new(Live { connection: handle, events, state: Arc::clone(&self.state) }),
        })
    }

    /// However it ends, what it ran and asked ends with it.
    fn deactivate_engine(&self, instance: EngineInstanceId, _: u32) -> StopReport {
        {
            let mut state = self.state();
            if state.open.contains_key(&instance) {
                state.asking.clear();
                state.chats.values_mut().for_each(|chat| chat.running = false);
            }
        }
        self.disconnect_engine(instance);
        StopReport::Released
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        // Closed without the lock: the engine may still have to answer.
        let connections = self.state().open.remove(&instance);
        drop(connections);
    }

    fn signs_of_life(&self, _: EngineInstanceId) -> Option<u64> {
        let mut state = self.state();
        state.beats += u64::from(!state.hung);
        Some(state.beats)
    }

    fn end_hung(&self, instance: EngineInstanceId) {
        let hung = {
            let mut state = self.state();
            let generation = state.starts[instance.0 as usize - 1].generation;
            state.ended_hung.push(generation);
            state.starts.len() as u64 == instance.0
        };
        assert!(hung, "only the last one can hang");
        self.crash();
    }

    fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
        *self.watcher.lock().unwrap() = Some(watcher);
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        *self.egress.lock().unwrap() = Some(egress);
    }
}

// ── the desktop over them ───────────────────────────────────────────────────────────────────

/// Everything outside one data root, and that data root. It outlives a restart of the host.
pub struct World {
    pub root: TempRoot,
    /// The folder the user works in.
    pub folder: TempRoot,
    pub platform: Platform,
    pub engine: Arc<Engine>,
    pub network: Arc<ThisComputer>,
    pub upstream: Arc<ToUpstream>,
    pub browser: Arc<RecordingBrowser>,
    pub keys: Arc<CountingKeys>,
    pub clock: Arc<ManualClock>,
    pub ids: Arc<SequentialIdMint>,
    /// What opens the user's files; nothing does unless a test says so.
    pub user_files: UserFiles,
}

impl World {
    pub fn new(name: &str) -> World {
        let folder = TempRoot::new(&format!("{name}-folder"), BuildChannel::Dev);
        Self::over(TempRoot::new(name, BuildChannel::Dev), folder, CountingKeys::default())
    }

    /// The same on a data root and a folder of the caller's choice.
    pub fn over(root: TempRoot, folder: TempRoot, keys: CountingKeys) -> World {
        Self::among(root, folder, keys, Platform::start(), ToUpstream::start())
    }

    /// The same among servers that run already, in this process or another.
    pub fn among(
        root: TempRoot,
        folder: TempRoot,
        keys: CountingKeys,
        platform: Platform,
        upstream: Arc<ToUpstream>,
    ) -> World {
        std::fs::create_dir_all(&folder.path).unwrap();
        let network = ThisComputer {
            client: SystemHttpClient::default(),
            platform: platform.url.clone(),
            models_from: Mutex::default(),
            refused: Mutex::default(),
        };
        World {
            engine: Engine::start(&root.path),
            root,
            folder,
            platform,
            network: Arc::new(network),
            upstream,
            browser: Arc::default(),
            keys: Arc::new(keys),
            clock: Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW))),
            ids: Arc::default(),
            user_files: UserFiles::default(),
        }
    }

    pub fn directory(&self) -> CanonicalDirectory {
        let folder = std::fs::canonicalize(&self.folder.path).unwrap();
        CanonicalDirectory::new(folder.to_str().unwrap().replace('\\', "/")).unwrap()
    }

    /// What the binary starts with, in English.
    pub fn config(&self, workspace: Option<CanonicalDirectory>) -> HostConfig {
        let account = AccountFacts {
            epoch: AccountEpoch::new(1),
            account: None,
            logged_in: false,
            account_usable: false,
            verified: true,
        };
        HostConfig { workspace, account, catalog: CatalogFacts::shipped(), locale: Locale::EnUs }
    }

    pub fn compose(&self) -> ComposedHost {
        self.compose_with(self.engine.clone())
    }

    /// The same with another engine.
    pub fn compose_with(&self, engine: Arc<dyn EngineActivatorPort>) -> ComposedHost {
        self.compose_on(engine, self.root.claim())
    }

    /// The same for the claim the engine was made for.
    pub fn compose_on(&self, engine: Arc<dyn EngineActivatorPort>, instance: RunningInstance) -> ComposedHost {
        self.compose_by(self.clock.clone(), engine, instance)
    }

    /// The same by another clock.
    pub fn compose_by(
        &self,
        clock: Arc<dyn ClockPort>,
        engine: Arc<dyn EngineActivatorPort>,
        instance: RunningInstance,
    ) -> ComposedHost {
        let service = || Some(self.platform.url.clone());
        let ids = self.ids.clone();
        let desk =
            EgressDesk::new(self.root.compose().policy, clock.clone(), ids.clone(), self.upstream.clone(), [7; 16]);
        let seams = HostSeams {
            system: SystemPorts::default(),
            clock,
            ids,
            secrets: Arc::new(CountingSecrets::default()),
            key_store: self.keys.clone(),
            http: self.network.clone(),
            browser: self.browser.clone(),
            engine: Some(engine),
            egress_listener: Some(desk),
            process_endpoints: ProcessEndpointOverrides {
                web: service(),
                platform: service(),
                account: service(),
                cloud: service(),
                ..ProcessEndpointOverrides::default()
            },
            environment_keys: Vec::new(),
            user_files: self.user_files.clone(),
        };
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        compose_for_profile(CompositionProfile::Production, &self.root.layout(), &roots, seams, instance).unwrap()
    }

    /// The Production host as the application starts it in the user's folder.
    pub fn start(&self) -> DesktopHost {
        self.compose().desktop_host(self.config(Some(self.directory())))
    }

    /// Nothing asked for an address outside this computer.
    pub fn nothing_left_this_computer(&self) {
        assert_eq!(*self.network.refused.lock().unwrap(), Vec::<String>::new());
    }

    /// What the user agreed to, as `packages.db` has it now: the packages with their grants, and the
    /// sign-ins of their connectors.
    pub fn agreed(&self) -> String {
        let composed = self.root.compose();
        let ledger = PackagesDb::open_existing(&composed.layout, Arc::new(PlatformWriteHardening)).unwrap().unwrap();
        let inputs = RuntimeSnapshotInputs {
            plugin_data: &composed.engine_storage.data_home,
            platform: None,
            trust_prompt_version: 1,
            unavailable_entries: &HashSet::new(),
        };
        format!("{:?} {:?}", ledger.runtime_snapshot(&inputs).unwrap().packages, ledger.connections().unwrap())
    }
}

/// The window `rt` just opened, once what the start brings back is there and the engine it warms up. That may be a
/// real one: it has as long to start as the application gives it.
pub fn opened(mut rt: Runtime<WindowShell>) -> Runtime<WindowShell> {
    rt.frame(0.0);
    let host = host_of(&rt);
    poll_until(host, "the restore", DesktopHost::schedule_l2_restore);
    let start = Duration::from_millis(u64::from(ENGINE_START_WAIT_MS));
    poll_within(host, start + PATIENCE, "what the start began", |host| {
        host.schedule_l2_restore() && host.pending_background_jobs() == 0
    });
    refresh(&mut rt);
    rt
}

pub fn id_of(rt: &Runtime<WindowShell>) -> WindowId {
    rt.state.window()
}

/// Draws `rt` as its own polls do until `done`.
#[track_caller]
pub fn until(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
    until_within(rt, PATIENCE, what, done);
}

/// [`until`] for what may take longer, like the start of a real engine.
#[track_caller]
pub fn until_within(
    rt: &mut Runtime<WindowShell>,
    patience: Duration,
    what: &str,
    done: impl Fn(&Runtime<WindowShell>) -> bool,
) {
    let deadline = Instant::now() + patience;
    while !done(rt) {
        let said = host_of(rt).job_error(id_of(rt));
        assert!(
            Instant::now() < deadline,
            "{what} did not happen; the window says {said:?} and shows {:?}\n{}",
            drawn(rt),
            screen(rt)
        );
        host_of(rt).poll_background();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        thread::sleep(Duration::from_millis(2));
    }
    rt.frame(0.0);
}

/// The node behind a drawn control.
pub fn node(rt: &Runtime<WindowShell>, key: &str) -> Option<Node> {
    host_of(rt).page(id_of(rt)).unwrap().find(key).cloned()
}

/// The word `label` names, unless it is a text.
fn word(label: &ChoiceLabel) -> Option<&'static str> {
    if let ChoiceLabel::Message(message) = label { Some(message) } else { None }
}

pub fn badge(rt: &Runtime<WindowShell>, key: &str) -> Option<&'static str> {
    match node(rt, key)? {
        Node::Badge { label: ChoiceLabel::Message(message), .. } => Some(message),
        Node::Component(Component::Badge(badge)) => word(&badge.label),
        _ => None,
    }
}

/// What `message` says in the language of the window.
pub fn said(rt: &Runtime<WindowShell>, message: Message) -> String {
    I18nCatalog::new(host_of(rt).window(id_of(rt)).unwrap().locale).text(message).to_owned()
}

/// What a text field holds.
pub fn value(rt: &Runtime<WindowShell>, key: &str) -> String {
    match node(rt, key) {
        Some(Node::TextInput { value, .. } | Node::Textbox { value, .. }) => value,
        Some(Node::Component(Component::ComposerSurface(field))) => field.value,
        Some(Node::Component(Component::SearchField(field))) => field.value,
        Some(Node::Component(Component::TextArea(area))) => area.value,
        Some(Node::Component(Component::TextField(field))) => field.value,
        Some(Node::Component(Component::NumberStepper(number))) => number.value.to_string(),
        other => panic!("{key}: {other:?}"),
    }
}

/// Asks for a clear of `level` as the user does: 「清除数据…」 of the menu, and what is to go. The question whether it
/// is to go waits for its answer.
#[track_caller]
pub fn ask_to_clear(rt: &mut Runtime<WindowShell>, level: ClearLevel) {
    host_of(rt).run_command(id_of(rt), codepuppy_ui::Command::ClearData).unwrap();
    let key = match level {
        ClearLevel::Credentials => CLEAR_CREDENTIALS_KEY,
        ClearLevel::Data => CLEAR_DATA_KEY,
    };
    until(rt, "what is to go", |rt| element(rt, key).is_some());
    press_only(rt, key);
    until(rt, "the question", |rt| element(rt, CLEAR_CONFIRM_KEY).is_some());
}

/// Shows `surface` in the window by its tab.
pub fn go(rt: &mut Runtime<WindowShell>, surface: Surface) {
    let shown = |rt: &Runtime<WindowShell>| host_of(rt).shows(id_of(rt), surface);
    match surface {
        // The page with the picker: its command leads there, and no entry.
        Surface::Models => return show_models(rt),
        // A page of the settings: its entry is in the sidebar there.
        Surface::Account if element(rt, surface.tab_key()).is_none() => {
            press(rt, Surface::Settings.tab_key());
        }
        // The toggle of the rail is beside the chat, and closes it when it is open.
        Surface::Workspace => press(rt, Surface::Conversation.tab_key()),
        _ => {}
    }
    if surface != Surface::Workspace || !shown(rt) {
        press(rt, surface.tab_key());
    }
    assert!(shown(rt), "{surface:?}");
}

/// Goes to the chat and closes the rail beside it, which leaves no room for the sidebar in a small window.
pub fn go_to_chat_alone(rt: &mut Runtime<WindowShell>) {
    let has_rail = |rt: &Runtime<WindowShell>| host_of(rt).shows(id_of(rt), Surface::Workspace);
    go(rt, Surface::Conversation);
    if has_rail(rt) {
        press(rt, Surface::Workspace.tab_key());
    }
    assert!(!has_rail(rt));
}

/// Shows the page 「模型与服务商」, whose entry is in the sidebar of the settings.
pub fn show_providers(rt: &mut Runtime<WindowShell>) {
    let entry = Surface::Models.tab_key();
    if element(rt, entry).is_none() {
        press(rt, Surface::Settings.tab_key());
    }
    press(rt, entry);
}

/// Clicks into `field` and types `text` with the keyboard.
pub fn fill(rt: &mut Runtime<WindowShell>, field: &str, text: &str) {
    press(rt, field);
    type_text(rt, text);
}

/// Clicks into `field` and removes what it holds.
pub fn empty(rt: &mut Runtime<WindowShell>, field: &str) {
    press(rt, field);
    for _ in value(rt, field).chars() {
        key(rt, Key::Backspace, Mods::NONE);
    }
    assert_eq!(value(rt, field), "");
}

/// Clicks into `field` and writes `text` with an input method, which first shows what was typed.
pub fn compose(rt: &mut Runtime<WindowShell>, field: &str, typed: &str, text: &str) {
    press(rt, field);
    ime(rt, Ime::Preedit(typed.to_owned(), None, Vec::new()));
    ime(rt, Ime::Preedit(String::new(), None, Vec::new()));
    ime(rt, Ime::Commit(text.to_owned()));
}

/// A screen reader is told of every text field on the page, `field` among them, that it is one.
pub fn assert_text_fields(rt: &Runtime<WindowShell>, field: &str) {
    let fields = rt.elements().into_iter().filter(|info| info.role == "textbox").filter_map(|info| info.key);
    let fields: Vec<String> = fields.collect();
    assert!(fields.iter().any(|known| known == field), "{field} is no text field: {fields:?}");
    for known in fields {
        let role = a11y_node(rt, &known).unwrap().role();
        assert!(matches!(role, A11yRole::TextInput | A11yRole::MultilineTextInput), "{known}: {role:?}");
    }
}

/// The message of a drawn notice, alert or card, or of a page that has nothing to show.
pub fn says(rt: &Runtime<WindowShell>, key: &str) -> Option<&'static str> {
    match node(rt, key)? {
        Node::Alert { message, .. } | Node::Notice { message, .. } => Some(message),
        Node::Component(Component::ComposerNotice(notice)) => word(&notice.words),
        Node::Component(Component::ChatNotice(notice)) => word(&notice.words),
        Node::Component(Component::DockLine(line)) => word(&line.words),
        Node::Component(Component::PreviewCard(card)) => word(&card.title),
        Node::Component(Component::RailEmpty(empty)) => word(&empty.title),
        Node::Component(Component::InlineNotice(notice)) => word(&notice.words),
        Node::Component(Component::Banner(banner)) => word(&banner.words),
        Node::Component(Component::SettingRow(row)) => word(&row.error?),
        _ => None,
    }
}

/// Every key on screen with its text.
pub fn drawn(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    rt.elements().into_iter().filter_map(|info| Some((info.key?, info.text?))).collect()
}

/// What is written in the part of the window keyed `key`, line by line as it is read.
pub fn reads(rt: &Runtime<WindowShell>, key: &str) -> Option<String> {
    let mut drawn = rt.elements().into_iter().filter(|info| !info.exiting);
    let [left, top, width, height] = drawn.find(|info| info.key.as_deref() == Some(key))?.rect;
    let mut words: Vec<(f32, f32, String)> = Vec::new();
    // What it lies over was drawn before it.
    for info in drawn {
        let ([x, y, w, h], Some(text)) = (info.rect, info.text) else { continue };
        let (middle, line) = (x + w / 2.0, y + h / 2.0);
        if (left..=left + width).contains(&middle) && (top..=top + height).contains(&line) {
            words.push((line, x, text));
        }
    }
    words.sort_by(|one, other| {
        let is_same_line = (one.0 - other.0).abs() < 4.0;
        if is_same_line { one.1.total_cmp(&other.1) } else { one.0.total_cmp(&other.0) }
    });
    let mut read = String::new();
    let mut before = None;
    for (line, _, text) in words {
        read.push_str(match before {
            None => "",
            Some(before) if line - before < 4.0 => "  ",
            Some(_) => "\n",
        });
        read.push_str(&text);
        before = Some(line);
    }
    Some(read)
}

/// The option of the list `key` that shows `text`.
pub fn offers(rt: &Runtime<WindowShell>, key: &str, text: &str) -> Option<String> {
    let option = rt.elements().into_iter().find(|info| {
        let named = info.key.as_deref().is_some_and(|known| known.split('#').next() == Some(key));
        named && [&info.text, &info.label, &info.accessible_name].into_iter().flatten().any(|said| said == text)
    });
    option.and_then(|info| info.key)
}

/// Presses the option of the list `key` that shows `text`.
pub fn choose(rt: &mut Runtime<WindowShell>, key: &str, text: &str) {
    let option = offers(rt, key, text).unwrap_or_else(|| panic!("{key} does not offer {text}: {:?}", drawn(rt)));
    press(rt, &option);
}

/// Key of the row the sidebar has for the automation called `name`.
pub fn automation_row(rt: &Runtime<WindowShell>, name: &str) -> Option<String> {
    let is_it = |info: &ElementInfo| {
        let is_row = info.key.as_deref().is_some_and(|key| key.starts_with("app/automation/"));
        is_row && info.label.as_deref().is_some_and(|label| label.split(' ').next() == Some(name))
    };
    rt.elements().into_iter().find(is_it).and_then(|info| info.key)
}

/// Shows the automation called `name`.
pub fn show_automation(rt: &mut Runtime<WindowShell>, name: &str) {
    let row = automation_row(rt, name).unwrap_or_else(|| panic!("{name} is not listed: {:?}", drawn(rt)));
    press(rt, &row);
}

/// Signs `subject` in through `button`: the press opens the browser, the operating system hands the
/// callback link back, and the page shows the account.
pub fn sign_in(world: &World, rt: &mut Runtime<WindowShell>, button: &str, subject: &str) {
    world.platform.state().signing_in = subject.to_owned();
    let opened = world.browser.opened().len();
    start_sign_in(rt, button);
    settle_writes(rt);
    assert_eq!(world.browser.opened().len(), opened + 1, "{button} opens the authorize page");
    let link = format!("codepuppy://auth/callback?state={}&code=code-{subject}", world.browser.last_state());
    assert_eq!(host_of(rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SigningIn);
    until(rt, "the sign-in", |rt| {
        account_of(host_of(rt)).as_deref() == Some(subject) && host_of(rt).pending_background_jobs() == 0
    });
    refresh(rt);
}

/// A connection of an engine to `authority` through the proxy it was given.
pub fn connect(out: &WayOut, authority: &str) -> TcpStream {
    let mut client = TcpStream::connect(("127.0.0.1", out.port)).unwrap();
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    let bearer = out.credential.expose_secret();
    write!(client, "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Bearer {bearer}\r\n\r\n")
        .unwrap();
    client
}

/// What the proxy says to a connection: the status line up to its code.
pub fn proxy_status(client: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head[..12]).into_owned()
}

/// Whether an open tunnel still carries bytes both ways.
pub fn carries(client: &mut TcpStream) -> bool {
    let mut back = [0; 4];
    client.write_all(b"ping").is_ok() && client.read_exact(&mut back).is_ok() && &back == b"ping"
}

/// A cloud tool the engine of the account `epoch` calls in `session`, answered by the host.
pub fn cloud_tool(
    answers: &SidecarAnswers,
    epoch: AccountEpoch,
    session: &str,
    tool: CloudCallTool,
    input: &str,
) -> CloudCallReply {
    cloud_tool_on(answers, EngineGeneration::new(1), epoch, session, tool, input)
}

/// A cloud tool the engine `generation` of the account `epoch` calls in `session`, answered by the host.
pub fn cloud_tool_on(
    answers: &SidecarAnswers,
    generation: EngineGeneration,
    epoch: AccountEpoch,
    session: &str,
    tool: CloudCallTool,
    input: &str,
) -> CloudCallReply {
    let id = || String::from("id");
    let call = CloudCallContext {
        directory: id(),
        session_id: session.to_owned(),
        agent: id(),
        call_id: id(),
        message_id: id(),
    };
    let input = JsonDocument::from_json_text(input).unwrap();
    let engine = AskingEngine { generation, account_epoch: epoch, fence: None };
    match answers.answer(&engine, &SidecarInbound::CloudCall(CloudCallRequest { call, tool, input })) {
        Some(HostReply::CloudCall(reply)) => reply,
        other => panic!("{other:?}"),
    }
}

// ── 1. account ──────────────────────────────────────────────────────────────────────────────

pub fn yuan(fen: i64) -> String {
    use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};
    codepuppy_ui::format_money(&MoneyMinor::new(fen, CurrencyCode::parse("CNY").unwrap()))
}

// ── 3. conversation and approvals ───────────────────────────────────────────────────────────

/// Signs `subject` in, picks a platform model and shows the chat: what a user does before the first
/// prompt.
pub fn ready_to_chat(world: &World, rt: &mut Runtime<WindowShell>, subject: &str) {
    go(rt, Surface::Account);
    sign_in(world, rt, "account/sign-in", subject);
    go(rt, Surface::Models);
    press(rt, "models/picker");
    until(rt, "the platform's models", |rt| offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash").is_some());
    choose(rt, "models/picker-option-platform", "DeepSeek V4 Flash");
    // The platform's catalog lists it. Whether it runs, the engine says, which the open picker has just started.
    until(rt, "the models of the engine", |rt| host_of(rt).window_models(id_of(rt)).send_block.is_none());
    go(rt, Surface::Conversation);
}

/// Whether `key` is that of the words of a message. An answer is drawn block by block, and those of the tests
/// are of one paragraph.
pub fn is_said(key: &str) -> bool {
    key.starts_with("conversation/item-") && key.trim_end_matches(":block0").ends_with(":body")
}

/// The texts of the chat a window shows, from the first to the last.
pub fn rows(rt: &Runtime<WindowShell>) -> Vec<String> {
    drawn(rt).into_iter().filter(|(key, _)| is_said(key)).map(|row| row.1).collect()
}

/// What the messages of the chat a window shows called by the name after a `/`, from the first to the last, as it was
/// written.
pub fn called(rt: &Runtime<WindowShell>) -> Vec<String> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let keys = rt.elements().into_iter().filter_map(|info| info.key?.strip_suffix(":call").map(str::to_owned));
    let calls = keys.filter_map(|key| page.component::<QuestionBubble>(&key)?.call.clone());
    calls.map(|call| format!("/{} {}", call.name, call.said).trim_end().to_owned()).collect()
}

/// Whether a row of the timeline on screen reads `text`.
pub fn shows(rt: &Runtime<WindowShell>, text: &str) -> bool {
    rt.elements().into_iter().any(|info| {
        info.key.is_some_and(|key| key.starts_with("conversation/item-")) && info.text.as_deref() == Some(text)
    })
}

/// The names of the files that go with the message in the composer.
pub fn attached(rt: &Runtime<WindowShell>) -> Vec<String> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let name = |index: usize| {
        let key = format!("{ATTACHED_FILES}#{index}");
        let picture = || page.component::<AttachedPicture>(&key).map(|picture| picture.name.clone());
        page.component::<AttachmentChip>(&key).map(|chip| chip.name.clone()).or_else(picture)
    };
    (0..).map_while(name).collect()
}

/// Drops the file at `path` on the window and waits until it is one of those that go with the message.
pub fn attach(rt: &mut Runtime<WindowShell>, path: &Path) {
    let before = attached(rt).len();
    rt.drop_files(vec![path.to_path_buf()], None);
    until(rt, "the file", |rt| attached(rt).len() == before + 1);
}

/// What is said of the file at `index` of those that go with the message.
pub fn said_of_file(rt: &Runtime<WindowShell>, index: usize) -> Option<&'static str> {
    match node(rt, &format!("{ATTACHED_FILES}#{index}"))? {
        Node::Component(Component::AttachmentChip(chip)) => match chip.detail? {
            ChoiceLabel::Message(message) => Some(message),
            ChoiceLabel::Text(_) => None,
        },
        _ => None,
    }
}

/// The tier the next message goes out in, as the composer says it.
pub fn tier(rt: &Runtime<WindowShell>) -> Option<PermissionTier> {
    let Some(Node::Component(Component::ComposerPanel(panel))) = node(rt, TIER_BUTTON) else { return None };
    let looks = [TierLook::ReadOnly, TierLook::Ask, TierLook::Auto, TierLook::Unsandboxed];
    looks.iter().position(|look| Some(*look) == panel.trigger.tier).map(|at| PermissionTier::ALL[at])
}

/// Picks `chosen` at the composer. The next message goes out in it.
pub fn choose_tier(rt: &mut Runtime<WindowShell>, chosen: PermissionTier) {
    let was = tier(rt);
    // A narrow composer, or one in larger letters, has the tiers in the menu of what there is no room for: they
    // stand there under a line of their own.
    let more = "conversation/more";
    let is_narrow = element(rt, TIER_BUTTON).is_none();
    let at = PermissionTier::ALL.iter().position(|offered| *offered == chosen).unwrap();
    let row = if is_narrow { menu_item_key(more, at + 1) } else { format!("{TIERS}#{at}") };
    press(rt, if is_narrow { more } else { TIER_BUTTON });
    press(rt, &row);
    if chosen == PermissionTier::FullUnsandboxed && was != Some(PermissionTier::FullUnsandboxed) {
        press(rt, &format!("{TIER_ASK}:confirm"));
    }
    assert_eq!(tier(rt), Some(chosen));
    assert!(element(rt, &row).is_none(), "the list closes with the choice");
}

/// The past chats the sidebar lists, the one used last first: the name of each and the key of its row.
pub fn chats(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    let is_row = |key: &str| key.strip_prefix("app/chat/").is_some_and(|chat| !chat.contains(':'));
    let rows = rt.elements().into_iter().filter(|info| !info.exiting);
    rows.filter_map(|info| {
        let key = info.key.filter(|key| is_row(key))?;
        Some((info.label.or(info.accessible_name)?, key))
    })
    .collect()
}

/// The texts of the messages that wait in the engine's queue for the running answer.
pub fn waiting(rt: &Runtime<WindowShell>) -> Vec<String> {
    match node(rt, QUEUE) {
        Some(Node::Component(Component::QueuedInputsBar(queue))) => queue
            .rows
            .into_iter()
            .filter(|row| !row.items.is_empty() || row.last.is_some())
            .map(|row| row.text)
            .collect(),
        _ => Vec::new(),
    }
}

/// The window of `rt` shows a chat that is at work and can be stopped, and says nothing of a message nobody
/// confirmed.
pub fn is_at_work(rt: &Runtime<WindowShell>) -> bool {
    let stops = match node(rt, STOP) {
        Some(Node::Component(Component::SendButton(button))) => button.state == SendState::Running,
        _ => false,
    };
    stops && element(rt, TITLE_STATUS_KEY).is_some() && element(rt, RECONCILING).is_none()
}

/// Types `text` in the chat, sends it and waits until its turn runs. Returns its session.
pub fn send(world: &World, rt: &mut Runtime<WindowShell>, text: &str) -> String {
    fill(rt, COMPOSER, text);
    press(rt, "conversation/send");
    until(rt, "the turn", |rt| world.engine.prompts_of(text) > 0 && node(rt, "conversation/stop").is_some());
    world.engine.session_of(text)
}

/// The platform's list of models does not come: the host tries three times more by itself before it tells anybody.
pub fn gives_up_on_the_models(world: &World, rt: &mut Runtime<WindowShell>) {
    for (asked, wait) in [(1, 3_000), (2, 10_000), (3, 30_000)] {
        until(rt, "the question", |rt| {
            world.platform.count("GET /v1/models") >= asked && host_of(rt).pending_background_jobs() == 0
        });
        world.clock.advance_millis(wait);
    }
}

/// Waits until the host has taken in that the stream [`Engine::cut_streams`] broke is back. From then on
/// its chats catch up once more and can be stopped only when they have. The engine says that its models
/// changed, which no history repeats: whoever reads them again has heard of the new stream before.
pub fn follows_the_new_stream(world: &World, rt: &mut Runtime<WindowShell>) {
    until(rt, "the new stream", |_| !world.engine.state().streams.is_empty());
    let read = || world.engine.asked("GET /api/model");
    let before = read();
    world.engine.state().publish("model.updated", &json!({}), "");
    until(rt, "the models of the new stream", |_| read() > before);
}

/// The key of `part` of the approval card.
pub fn card(part: &str) -> String {
    approval_part_key("conversation/approval", part)
}

/// The list of commands, or of what can be mentioned, that the composer has open.
pub fn composer_list(rt: &Runtime<WindowShell>) -> Option<OfferList> {
    match node(rt, feature_conversation::OFFERS)? {
        Node::Component(Component::OfferList(list)) => Some(*list),
        other => panic!("not a list: {other:?}"),
    }
}

/// The lines it shows, from the first to the last.
pub fn composer_offers(rt: &Runtime<WindowShell>) -> Vec<String> {
    let groups = composer_list(rt).into_iter().flat_map(|list| list.groups);
    groups.flat_map(|group| group.rows).map(|line| line.name).collect()
}

/// The line of it Return picks.
pub fn marked_offer(rt: &Runtime<WindowShell>) -> Option<String> {
    composer_offers(rt).into_iter().nth(composer_list(rt)?.marked)
}

// ── 4. workspace and preview ────────────────────────────────────────────────────────────────

/// The terminals of Production with a plain shell: the user's own would read and write their files.
pub struct PlainShells(pub Arc<dyn PtySupervisor>);

impl PtySupervisor for PlainShells {
    fn open(&self, lease: &ResourceLease, spec: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
        // What it is told of the terminal itself stays as it is.
        let of_terminal = ["TERM", "LANG", "LC_ALL", "LC_CTYPE"];
        let mut env = spec.env.clone();
        env.retain(|(name, _)| of_terminal.iter().any(|known| name == known));
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
        self.0.open(lease, &PtySessionSpec { program: "/bin/sh".into(), args: Vec::new(), env, ..spec.clone() })
    }

    fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
        self.0.write(session, input)
    }

    fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError> {
        self.0.resize(session, size)
    }

    fn takes_size(&self, session: PtySessionHandle) -> bool {
        self.0.takes_size(session)
    }

    fn wake_on_output(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.0.wake_on_output(wake);
    }

    fn is_fenced(&self, session: PtySessionHandle) -> bool {
        self.0.is_fenced(session)
    }

    fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
        self.0.take_output(session)
    }

    fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError> {
        self.0.release(session, grace)
    }

    fn shutdown(&self, deadline: Instant) -> usize {
        self.0.shutdown(deadline)
    }
}

/// The rows of the terminal the window shows, as assistive technology reads them from the drawn page.
pub fn screen(rt: &Runtime<WindowShell>) -> String {
    let nodes: BTreeMap<_, _> = rt.accessibility_tree().nodes.into_iter().collect();
    let Some(terminal) = nodes.values().find(|node| node.author_id() == Some(TERMINAL_SCREEN_KEY)) else {
        return String::new();
    };
    let rows = terminal.children().iter().filter_map(|row| nodes.get(row)?.value().map(str::to_owned));
    rows.collect::<String>().trim_end().to_owned()
}

/// Opens a terminal in the window, which has the keyboard then, and returns the process of its shell.
pub fn terminal(rt: &mut Runtime<WindowShell>) -> u32 {
    press(rt, "workspace/tab-terminal");
    // The page without one has a button of its own.
    let new = ["workspace/terminal-new", "workspace/terminal-add"].into_iter().find(|key| element(rt, key).is_some());
    press(rt, new.unwrap());
    until(rt, "the terminal", |rt| focused(rt).as_deref() == Some(TERMINAL_SCREEN_KEY) && screen(rt).ends_with('$'));
    let said = told(rt, "echo pid=$$.", |line| line.starts_with("pid=") && !line.contains('$'));
    said.trim_start_matches("pid=").trim_end_matches('.').parse().unwrap()
}

/// Types `line` and the return key in the terminal of the window and returns the first line that `answers`.
pub fn told(rt: &mut Runtime<WindowShell>, line: &str, answers: impl Fn(&str) -> bool) -> String {
    type_text(rt, line);
    key(rt, Key::Enter, Mods::NONE);
    let answer =
        |rt: &Runtime<WindowShell>| screen(rt).lines().map(str::trim).find(|line| answers(line)).map(str::to_owned);
    until(rt, line, |rt| answer(rt).is_some());
    answer(rt).unwrap()
}

/// Whether a process runs; one that ended and was not looked at yet does not.
pub fn runs(process: u32) -> bool {
    let listed = Command::new("/bin/ps").args(["-p", &process.to_string(), "-o", "stat="]).output().unwrap();
    let state = String::from_utf8_lossy(&listed.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

/// Files with everything staged, which is what later changes are compared with.
pub fn repository(folder: &Path, files: &[(&str, &str)]) {
    for (name, content) in files {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }
    for step in [["init", "-q"], ["add", "-A"]] {
        assert!(Command::new("git").args(step).current_dir(folder).status().unwrap().success());
    }
}

// ── 5. customization ────────────────────────────────────────────────────────────────────────

pub const SEED: &str = "codepuppy-desktop/tests/samples/catalog-v2";

/// The catalog this build ships, as it is published: the documents with their real signatures and the
/// packages it has the ZIP of. Its payload.
pub fn publish_catalog(platform: &Platform) -> Value {
    let read = |file: &str| std::fs::read(repo().join(SEED).join(file)).ok();
    publish_catalog_from(platform, &read("snapshot.json").unwrap(), read)
}

/// The same from the document `snapshot`, with the ZIPs `read` has by their path below [`SEED`].
pub fn publish_catalog_from(platform: &Platform, snapshot: &[u8], read: impl Fn(&str) -> Option<Vec<u8>>) -> Value {
    let bundle: Value = serde_json::from_slice(snapshot).unwrap();
    let stable = &bundle["channels"]["stable"];
    let channel: Value = serde_json::from_str(stable["doc"]["body"].as_str().unwrap()).unwrap();
    let payload: Value = serde_json::from_str(stable["payload"]["body"].as_str().unwrap()).unwrap();
    let below = |url: &Value| url.as_str().unwrap().strip_prefix("https://codepuppy.cn/catalog/").unwrap().to_owned();
    let mut state = platform.state();
    let documents = [
        ("v2/channels/trust.json".to_owned(), &bundle["trust"]),
        ("v2/channels/advisories.json".to_owned(), &bundle["advisories"]),
        ("v2/channels/stable.json".to_owned(), &stable["doc"]),
        ("v2/channels/snapshot.json".to_owned(), &stable["snapshot"]),
        (below(&channel["target"]["url"]), &stable["payload"]),
    ];
    for (path, signed) in documents {
        state.catalog.insert(format!("{path}.sig"), signed["sig"].as_str().unwrap().into());
        state.catalog.insert(path, signed["body"].as_str().unwrap().into());
    }
    for package in payload["packages"].as_array().unwrap() {
        let address = below(&package["payloadUrl"]);
        let (folder, digest) = address.trim_start_matches("v2/packages/").split_once('/').unwrap();
        if let Some(zip) = read(&format!("packages/{folder}-{digest}")) {
            state.catalog.insert(address, zip);
        }
    }
    payload
}

/// What stands before the id of a package in the key of its card: in that of an installed one, and of one the
/// catalog offers.
pub const INSTALLED: &str = "customization/installed/";
pub const OFFERS: &str = "customization/offer/";
/// 「⋯」 on the page of a package.
pub const DETAIL_MENU: &str = "customization/detail:menu";

/// `words` as they are kept: the key of a message, or the text itself.
pub fn words_of(words: &ChoiceLabel) -> String {
    match words {
        ChoiceLabel::Message(message) => (*message).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

/// The cards on screen whose key begins with `kind`, each with its name.
pub fn cards(rt: &Runtime<WindowShell>, kind: &str) -> Vec<(String, String)> {
    fn all(node: &Node) -> Vec<&Node> {
        std::iter::once(node).chain(node.children().iter().flat_map(all)).collect()
    }
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let rows = all(&page).into_iter().filter_map(|node| <&DirectoryRow>::try_from(node).ok());
    rows.filter(|row| row.key.starts_with(kind)).map(|row| (row.key.to_string(), words_of(&row.name))).collect()
}

/// What the catalog on screen offers.
pub fn offered(rt: &Runtime<WindowShell>) -> Vec<String> {
    cards(rt, OFFERS).into_iter().map(|(_, name)| name).collect()
}

#[track_caller]
pub fn show_packages(rt: &mut Runtime<WindowShell>) {
    press(rt, "app/customize-packages");
}

/// Shows the packages with what the catalog has. The page asks for it by itself as it opens.
#[track_caller]
pub fn show_catalog(rt: &mut Runtime<WindowShell>) {
    show_packages(rt);
    until(rt, "the catalog", |rt| !offered(rt).is_empty());
}

/// The button that installs what the catalog on screen offers as `name`.
#[track_caller]
pub fn install_key(rt: &Runtime<WindowShell>, name: &str) -> String {
    let card = cards(rt, OFFERS).into_iter().find(|(_, offer)| offer == name);
    format!("{}:install", card.unwrap_or_else(|| panic!("{name}: {:?}", offered(rt))).0)
}

/// Shows the page of the package `id`, which is installed for every project.
#[track_caller]
pub fn open_installed(rt: &mut Runtime<WindowShell>, id: &PackageId) {
    show_packages(rt);
    let item = ItemRef { id: id.clone(), scope: InstallScope::Global };
    press(rt, &open_key(&installed_key(&item)));
}

/// Installs the package the catalog on screen offers as `name`, and shows its page.
#[track_caller]
pub fn install_offered(rt: &mut Runtime<WindowShell>, name: &str, id: &PackageId) {
    let install = install_key(rt, name);
    press(rt, &install);
    open_installed(rt, id);
}

/// Opens the menu of `key` and presses the entry that says `message`.
#[track_caller]
pub fn choose_in(rt: &mut Runtime<WindowShell>, key: &str, message: Message) {
    choose_only(rt, key, message);
    settle_writes(rt);
}

/// [`choose_in`] without waiting for what the press asks for.
#[track_caller]
pub fn choose_only(rt: &mut Runtime<WindowShell>, key: &str, message: Message) {
    let node = node(rt, key).unwrap_or_else(|| panic!("{key} is not there: {:?}", drawn(rt)));
    let entries = &<&Menu>::try_from(&node).unwrap().entries;
    let is_it = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.label == ChoiceLabel::from(message));
    let at = entries.iter().position(is_it).unwrap_or_else(|| panic!("{key} has no {message:?}"));
    press_only(rt, key);
    press_only(rt, &menu_item_key(key, at));
}

/// The word beside the name of the package whose page is shown.
pub fn package_status(rt: &Runtime<WindowShell>) -> Option<String> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    page.component::<StatusMark>("customization/detail-status")?.label.as_ref().map(words_of)
}

/// What the list says under the name of the package `id`, which is installed for every project.
pub fn row_says(host: &DesktopHost, window: WindowId, id: &PackageId) -> Option<String> {
    let item = ItemRef { id: id.clone(), scope: InstallScope::Global };
    let page = host.page(window).unwrap();
    page.component::<DirectoryRow>(&installed_key(&item))?.description.as_ref().map(words_of)
}

/// What the page of the extensions answers a press with.
pub fn page_says(rt: &Runtime<WindowShell>) -> Option<String> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    page.component::<Toasts>("customization/notices")?.toasts.first().map(|toast| words_of(&toast.title))
}

/// Names the file at `path` to import from, and starts it.
#[track_caller]
pub fn import_from(rt: &mut Runtime<WindowShell>, path: &str) {
    choose_in(rt, ADD_KEY, Message::CustomizationImport);
    fill(rt, IMPORT_INPUT_KEY, path);
    press(rt, IMPORT_KEY);
}

/// The entries of the action list `key` on screen.
pub fn entries(rt: &Runtime<WindowShell>, key: &str) -> Vec<String> {
    match node(rt, key) {
        Some(Node::ActionList { entries, .. }) => entries,
        _ => Vec::new(),
    }
}

// ── 6. automation ───────────────────────────────────────────────────────────────────────────

/// The runs the ledger knows, oldest first.
pub fn runs_of(host: &DesktopHost) -> Vec<RunRecord> {
    host.automation_snapshot().expect("the ledger can be read").runs
}

/// Keeps the schedule going without a window until `done`, as the application's own loop does.
#[track_caller]
pub fn keep_going(world: &World, host: &DesktopHost, what: &str, done: impl Fn(&DesktopHost) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(host) {
        assert!(Instant::now() < deadline, "{what} did not happen: {:?}", runs_of(host));
        host.poll_background();
        host.on_system_wake();
        world.clock.advance_millis(100);
        thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the run `at` in the ledger is over and has a report.
pub fn has_ended(host: &DesktopHost, at: usize) -> bool {
    matches!(runs_of(host).get(at), Some(RunRecord { phase: RunPhase::Succeeded { .. }, .. }))
}
