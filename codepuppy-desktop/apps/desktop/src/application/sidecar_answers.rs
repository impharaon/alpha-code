//! Answers what a running engine asks its host: from the ledgers, the fences and the account the
//! host itself works with, on whichever thread asks.
//!
//! Nothing here waits for the host's own thread, which may be waiting for that very engine. What an
//! answer changed that a page shows is noted, and the host shows it at its next poll
//! ([`HostCore::show_answered`]).
//!
//! An engine is started by the host that answers it, so what is held of the parts an engine hangs on
//! is weak: a host that ended answers nothing any more.
//!
//! Some answers write to the data root, and one that waits for the cloud does so late. The host counts
//! what it answers ([`AnswerGate`]): a data clear takes no new question, removes nothing before the
//! last answer is given, and an answer of before it writes nothing after it.

use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Weak, mpsc};
use std::time::{Duration, Instant};

use codepuppy_automation::{CloudJobState, LinkedCloudJob};
use codepuppy_cloud::{
    CallUnderWay, CloudStoragePorts, CutClip, EngineCall, JobNews, SourceRange, VideoFailure, VideoStanding, VideoState,
};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_engine::connector_runtime::ConnectorNews;
use codepuppy_engine::managed::write_tool_policy;
use codepuppy_engine::sidecar_wire::{
    CloudCallRequest, CloudRunAdmission, DiagnosticsReport, EngineHeartbeat, HubDiagnosticsReply,
    HubDiagnosticsRequest, HubInstallReply, HubInstallRequest, JsonDocument, SkillConsentFailure, SkillConsentReply,
    SkillConsentRequest, ToolPolicyWriteReply, ToolPolicyWriteRequest, UnfenceReply, UnfenceRequest, VideoAction,
    VideoUnderstandReply, VideoUnderstandRequest,
};
use codepuppy_engine::{HostReply, ReplyWritten, SidecarInbound};
use codepuppy_extensions::catalog::CatalogFreshness;
use codepuppy_extensions::chat_install::AllowedInstalls;
use codepuppy_extensions::language_service::LanguageReport;
use codepuppy_extensions::supervisor::{CrashReport, TripReason};
use codepuppy_permissions::unfence::{EngineSessions, UnfenceRefusal, WorkOrigin};
use codepuppy_platform::plugin_sources::SystemSources;
use serde_json::{Map, Value};

use super::approval_desk::{SidecarWrites, WriteFence};
use super::cloud::{EngineCloudCall, EngineVideoAnswer};
use super::customization::ExtensionsRestore;
use super::extensions_host::{ConnectorLaunch, PackageCredential, PackageCredentials};
use super::settings_writer::DesktopCapabilities;
use super::workspace::ConnectorAppsPort;
use super::*;
use crate::composition::PlatformWriteHardening;
use crate::composition::local::protected_for_user;

/// What the engine that asks was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskingEngine {
    pub generation: EngineGeneration,
    pub account_epoch: AccountEpoch,
    /// The fence it writes under; `None` where this system gives it none.
    pub fence: Option<WriteFence>,
}

// ── answers and the data clear ───────────────────────────────────────────────────────────────

/// Counts the answers under way and knows which contents of the data root each was admitted to.
#[derive(Default)]
pub(super) struct AnswerGate {
    state: Mutex<GateState>,
    /// The last answer under way was given.
    drained: Condvar,
}

#[derive(Default)]
struct GateState {
    /// How often the data root was emptied.
    data_root_epoch: u64,
    /// The clears that take no question now.
    shut: usize,
    under_way: usize,
}

impl AnswerGate {
    fn state(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn admit(self: &Arc<Self>) -> Option<AdmittedAnswer> {
        let mut state = self.state();
        if state.shut > 0 {
            return None;
        }
        state.under_way += 1;
        Some(AdmittedAnswer { data_root_epoch: state.data_root_epoch, gate: Arc::clone(self) })
    }

    /// Takes no question until what this returns is dropped.
    pub(super) fn shut(self: &Arc<Self>) -> ShutAnswers {
        self.state().shut += 1;
        ShutAnswers(Arc::clone(self))
    }

    fn is_current(&self, data_root_epoch: u64) -> bool {
        self.state().data_root_epoch == data_root_epoch
    }

    /// Whether a clear waits for the answers under way.
    fn is_shut(&self) -> bool {
        self.state().shut > 0
    }
}

/// The leave to answer one question, given as it arrives and counted until it is dropped.
pub struct AdmittedAnswer {
    gate: Arc<AnswerGate>,
    data_root_epoch: u64,
}

impl AdmittedAnswer {
    /// Whether the data root still is the one the question was asked about.
    fn is_current(&self) -> bool {
        self.gate.is_current(self.data_root_epoch)
    }

    /// Does the part of the answer that another domain works on, on this thread: what it writes belongs
    /// to the data root the question was asked about.
    fn answering<T>(&self, work: impl FnOnce() -> T) -> T {
        let before = ANSWERING.replace(Some(self.data_root_epoch));
        let done = work();
        ANSWERING.set(before);
        done
    }
}

impl Drop for AdmittedAnswer {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        state.under_way -= 1;
        if state.under_way == 0 {
            self.gate.drained.notify_all();
        }
    }
}

/// Keeps every question of an engine out while a clear holds it.
pub(super) struct ShutAnswers(Arc<AnswerGate>);

impl ShutAnswers {
    /// Waits until every answer under way was given, at the latest until `until`. Returns whether none
    /// is left. Off the frame only.
    pub(super) fn drained(&self, until: Instant) -> bool {
        let within = until.saturating_duration_since(Instant::now());
        let waited = self.0.drained.wait_timeout_while(self.0.state(), within, |state| state.under_way > 0);
        waited.unwrap_or_else(PoisonError::into_inner).0.under_way == 0
    }

    /// The data root is emptied from here on: what was admitted before may not write there any more.
    pub(super) fn data_root_emptied(&self) {
        self.0.state().data_root_epoch += 1;
    }
}

impl Drop for ShutAnswers {
    fn drop(&mut self) {
        self.0.state().shut -= 1;
    }
}

thread_local! {
    /// The data root epoch of the answer this thread works on.
    static ANSWERING: Cell<Option<u64>> = const { Cell::new(None) };
}

/// The cloud state files as the cloud domain writes them, which knows nothing of answers: a write of
/// an answer admitted to contents that are gone is refused, any other passes.
pub(super) struct FencedCloudState {
    pub(super) files: Arc<dyn CloudStoragePorts>,
    pub(super) gate: Arc<AnswerGate>,
}

impl CloudStoragePorts for FencedCloudState {
    fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        self.files.read(file)
    }

    fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        if ANSWERING.get().is_some_and(|epoch| !self.gate.is_current(epoch)) {
            return Err(MutationFailure::definite(StorageFailure::Interrupted));
        }
        self.files.write(file, bytes)
    }
}

/// What answers changed that the host has not shown yet.
#[derive(Default)]
pub(super) struct AnswerNotes {
    extensions: AtomicBool,
    automations: AtomicBool,
    account: AtomicBool,
    tool_rules: AtomicBool,
}

impl AnswerNotes {
    /// Whether the rules of the tools were written since this was asked last.
    pub(super) fn take_tool_rules(&self) -> bool {
        self.tool_rules.swap(false, Ordering::SeqCst)
    }
}

// ── questions other domains answer ───────────────────────────────────────────────────────────

/// Answers what belongs to the domains of the packages, the skills and the cloud, on the thread that
/// asks. `None` is said for a question nobody answers here (the host is gone, its data root was cleared);
/// the engine is then told so in the words of that question, and nothing of it was done. The question is `engine`'s, which may be gone by the time
/// its answer comes.
pub trait DelegatedAnswers: Send + Sync {
    /// Takes on the installation the user agreed to. How it goes is told later, by its own name.
    fn install(&self, _engine: &AskingEngine, _request: &HubInstallRequest) -> Option<HubInstallReply> {
        None
    }

    /// What the user decided about a skill of a connector. Never a decision of its own.
    fn skill_consent(&self, _engine: &AskingEngine, _request: &SkillConsentRequest) -> Option<SkillConsentReply> {
        None
    }

    /// What the platform makes of a video.
    fn video(&self, _engine: &AskingEngine, _request: &VideoUnderstandRequest) -> Option<VideoUnderstandReply> {
        None
    }
}

/// The extensions host, whose ledger a staged start may not have opened yet.
#[derive(Clone)]
struct InstalledPackages {
    host: Weak<Mutex<ExtensionsHost>>,
    restore: Arc<ExtensionsRestore>,
}

impl InstalledPackages {
    fn ask<T>(&self, ask: impl FnOnce(&mut ExtensionsHost) -> T) -> Option<T> {
        let host = self.host.upgrade()?;
        self.restore.run(&host);
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        Some(ask(&mut host))
    }

    /// The same without a wait. `None` while somebody else asks.
    fn glance<T>(&self, ask: impl FnOnce(&ExtensionsHost) -> T) -> Option<T> {
        let host = self.host.upgrade()?;
        host.try_lock().ok().map(|host| ask(&host))
    }
}

/// For how long another document of the catalog is still asked for while an engine waits, which gives up after twenty
/// seconds (`DEFAULT_TIMEOUT_MS` of `packages/ext/src/hub-bridge.ts`). What was read last counts then.
const CATALOG_ANSWER: Duration = Duration::from_secs(10);

/// For how long an engine that starts waits for the credentials of its connectors where the key store of the system is
/// asked for them already. That has them in a moment where nobody is asked. Where somebody is the engine starts without:
/// it is given them as soon as they are there.
const OPENS_WITHIN: Duration = Duration::from_secs(2);

/// What an engine that starts may read of the user's own configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MayRead {
    /// All of it: nobody here has packages, one of which could have a name in it.
    All,
    /// What has these connectors on, each with all that is written of it: whose their names are is settled.
    Settled(BTreeMap<String, Sha256Digest>),
    /// What the engines that run have of it. A name in it has yet to change hands: it hears of the rest with them.
    WhatOthersHave,
}

/// The domains of this host. Each answers its own questions, and none knows of another.
struct HostDomains {
    packages: InstalledPackages,
    cloud: Arc<CloudHost>,
    clock: Arc<dyn ClockPort>,
    notes: Arc<AnswerNotes>,
    gate: Arc<AnswerGate>,
    /// The installs the user allowed on their cards.
    allowed: Arc<Mutex<AllowedInstalls>>,
    language: &'static str,
}

impl HostDomains {
    /// Asks the extensions host about the data root the question was asked about, if it is still there.
    fn packages<T>(&self, ask: impl FnOnce(&mut ExtensionsHost) -> T) -> Option<T> {
        let current = ANSWERING.get().is_none_or(|epoch| self.gate.is_current(epoch));
        if current { self.packages.ask(ask) } else { None }
    }
}

impl DelegatedAnswers for HostDomains {
    /// The engine hears at once that it was taken on, and by its name what becomes of it (`codepuppy.hub.request`).
    fn install(&self, engine: &AskingEngine, request: &HubInstallRequest) -> Option<HubInstallReply> {
        let (account, allowed) = (engine.account_epoch, self.allowed.as_ref());
        let asked = self.packages(|host| host.request_from_chat(request, account, allowed, self.language, false))?;
        self.notes.extensions.store(true, Ordering::SeqCst);
        Some(asked.map_or_else(HubInstallReply::refused, |()| HubInstallReply::ACCEPTED))
    }

    fn skill_consent(&self, _engine: &AskingEngine, request: &SkillConsentRequest) -> Option<SkillConsentReply> {
        let Some(command) = &request.command else {
            return Some(SkillConsentReply::failed(SkillConsentFailure::IntegrityError));
        };
        let at = self.clock.now_utc();
        let reply = self.packages(|host| host.skill_consent(command, at))?;
        self.notes.extensions.store(true, Ordering::SeqCst);
        Some(reply)
    }

    fn video(&self, engine: &AskingEngine, request: &VideoUnderstandRequest) -> Option<VideoUnderstandReply> {
        let action = match video_action(&request.action) {
            Ok(action) => action,
            Err(failure) => return Some(VideoUnderstandReply::failed(failure.code())),
        };
        // The packages are not held while the clip is on its way.
        let cuts = self.packages(|host| host.video_cuts())??;
        let (cloud, notes) = (Arc::clone(&self.cloud), Arc::clone(&self.notes));
        let (epoch, call, sends) = (engine.account_epoch, request.call.clone(), action.sends());
        let ask = move |under_way: UnderWay| {
            let answer = cloud.video_understand(epoch, &cuts, &call, action, under_way);
            if answer.credentials_moved {
                notes.account.store(true, Ordering::SeqCst);
            }
            answer
        };
        let answer = if sends { self.sends_video(ask, &request.call)? } else { ask(Box::new(|| ())) };
        Some(match answer.reply.and_then(|standing| video_reply(&standing, answer.sent)) {
            Ok(reply) => reply,
            Err(failure) => VideoUnderstandReply::failed(failure.code()),
        })
    }
}

impl HostDomains {
    /// Has `ask` send a clip on a thread of its own, which counts as an answer of its own for whoever empties the data
    /// root. The engine hears at once that it goes, and asks how far it is from then on; what is over before that it
    /// hears as it is.
    fn sends_video(
        &self,
        ask: impl FnOnce(UnderWay) -> EngineVideoAnswer + Send + 'static,
        call: &codepuppy_engine::sidecar_wire::CloudCallContext,
    ) -> Option<EngineVideoAnswer> {
        let is_same_root = |own: &AdmittedAnswer| ANSWERING.get().is_none_or(|epoch| epoch == own.data_root_epoch);
        let admitted = self.gate.admit().filter(is_same_root)?;
        let (tell, told) = mpsc::channel();
        let goes = tell.clone();
        let send = move || {
            let answer = admitted.answering(|| ask(Box::new(move || drop(goes.send(None)))));
            // Nobody listens any more once it was told that it goes.
            tell.send(Some(answer)).ok();
        };
        std::thread::Builder::new().name(String::from("codepuppy-video-upload")).spawn(send).ok()?;
        let first = told.recv().ok()?;
        first.or_else(|| self.cloud.video_on_its_way(call)).or_else(|| told.recv().ok().flatten())
    }
}

/// What a tool call wants of a video question, in the words of the cloud domain.
fn video_action(asked: &VideoAction) -> Result<codepuppy_cloud::VideoAction, VideoFailure> {
    /// `VideoUnderstandingInputV1` of `alpha-platform/contracts/v1`.
    #[derive(serde::Deserialize)]
    struct Input {
        schema_version: u32,
        question: String,
        model: Option<String>,
        source_range: SourceRange,
    }
    let named = |request: &str| RequestId::new(request).map_err(|_| VideoFailure::Unauthorized);
    Ok(match asked {
        VideoAction::Start { request } => {
            let invalid = VideoFailure::InvalidRequest("the question does not match its contract");
            let input = serde_json::from_str::<Input>(&request.input.to_json_text()).ok();
            let input = input.filter(|input| input.schema_version == 1).ok_or(invalid)?;
            let digest = Sha256Digest::parse_hex(&request.clip.sha256);
            let digest = digest.map_err(|_| VideoFailure::InvalidRequest("the clip has no digest"))?;
            let clip = CutClip { path: request.clip.relative_path.clone(), digest, byte_size: request.clip.bytes };
            let Input { question, model, source_range: range, .. } = input;
            codepuppy_cloud::VideoAction::Start { question, model, clip, range }
        }
        VideoAction::Query { request_id } => codepuppy_cloud::VideoAction::Query(named(request_id)?),
        VideoAction::Cancel { request_id } => codepuppy_cloud::VideoAction::Cancel(named(request_id)?),
        // A clip the cloud refuses for its size fails by name; no other cut is ever asked for.
        VideoAction::Prepare { .. } => {
            return Err(VideoFailure::InvalidRequest("this app asked for no other cut of the video"));
        }
    })
}

/// How far a video question is, as `VideoCloudState` of `packages/ext/host/shared/video-understanding.ts`. Of its clip,
/// so much of so much was `sent`.
fn video_reply(
    VideoStanding { request_id, state }: &VideoStanding,
    sent: Option<(usize, usize)>,
) -> Result<VideoUnderstandReply, VideoFailure> {
    use serde_json::json;
    let state = match state {
        VideoState::Sending { .. } => json!({ "progress": match sent {
            Some((sent, of)) => json!({ "phase": "uploading", "completed": sent, "total": of, "unit": "bytes" }),
            None => json!({ "phase": "uploading", "completed": 0, "total": 1, "unit": "items" }),
        } }),
        // It is looked up until somebody knows more.
        VideoState::Unconfirmed => json!({}),
        VideoState::Running { .. } => {
            json!({ "progress": { "phase": "understanding", "completed": 0, "total": 1, "unit": "items" } })
        }
        VideoState::Answered { transcript, range, job, cached } => json!({ "result": {
            "schema_version": 1,
            "model": transcript.model,
            "model_revision": transcript.model_revision,
            "source_range": { "start_ms": range.start_ms(), "end_ms": range.end_ms() },
            "usage": { "input_tokens": transcript.input_tokens, "output_tokens": transcript.output_tokens },
            "text": transcript.text,
            "jobIds": [job.as_str()],
            "cached": cached,
        } }),
        VideoState::NotReceived => json!({ "error": VideoFailure::Unavailable.code() }),
        VideoState::Failed { code } => json!({ "error": VideoFailure::Cloud(code.clone()).code() }),
        VideoState::Cancelled => json!({ "error": VideoFailure::Cancelled.code() }),
    };
    let state = JsonDocument::from_json_text(&state.to_string()).map_err(|_| VideoFailure::ContractIncompatible)?;
    Ok(VideoUnderstandReply::known(request_id.as_str(), state))
}

/// The host's side of every question a running engine asks. Every clone answers alike.
#[derive(Clone)]
pub struct SidecarAnswers {
    packages: InstalledPackages,
    credentials: Arc<PackageCredentials>,
    automations: Weak<Mutex<AutomationHost>>,
    cloud: Arc<CloudHost>,
    writes: SidecarWrites,
    language: &'static str,
    ids: Arc<dyn IdMintPort>,
    clock: Arc<dyn ClockPort>,
    notes: Arc<AnswerNotes>,
    gate: Arc<AnswerGate>,
    /// How the catalog was asked last what it has.
    freshness: Arc<Mutex<CatalogFreshness>>,
    diagnostics: Arc<RuntimeDiagnostics>,
    delegated: Arc<dyn DelegatedAnswers>,
    /// It keeps the engine, which keeps this.
    connector_apps: Option<Weak<dyn ConnectorAppsPort>>,
    /// The user's own configuration, where the host has one.
    configuration: Option<Arc<DesktopCapabilities>>,
}

impl SidecarAnswers {
    /// The engine of `generation` tells what happened at its connectors.
    pub fn connectors_told(&self, generation: EngineGeneration, news: ConnectorNews) {
        if let Some(apps) = self.connector_apps.as_ref().and_then(Weak::upgrade) {
            apps.told(generation, news);
        }
    }

    /// The same answers, with `delegated` for the questions of the other domains.
    #[must_use]
    pub fn delegating_to(self, delegated: Arc<dyn DelegatedAnswers>) -> Self {
        Self { delegated, ..self }
    }

    /// The credentials of the installed packages as they count now. `None` while a staged start has
    /// not read them, the ledger is unreadable, or an enabled package secret still waits on the key store.
    pub fn package_credentials(&self) -> Option<Vec<PackageCredential>> {
        self.credentials_once(|host| {
            ExtensionsHost::open_secrets(host);
            true
        })
    }

    /// The same for an engine that starts, whose chat waits for it. It asks the key store nothing, and waits only a moment
    /// for the answer to what is asked already: the user may take minutes over that. `None` where something is sealed
    /// still, and the engine goes without until it is told.
    pub fn package_credentials_at_a_start(&self) -> Option<Vec<PackageCredential>> {
        self.credentials_once(|host| ExtensionsHost::is_open_within(host, OPENS_WITHIN))
    }

    fn credentials_once(&self, is_open: impl FnOnce(&Mutex<ExtensionsHost>) -> bool) -> Option<Vec<PackageCredential>> {
        if self.packages.restore.due.try_lock().map_or(true, |due| *due) {
            return None;
        }
        if let Some(host) = self.packages.host.upgrade() {
            is_open(&host).then_some(())?;
            let view = host.lock().unwrap_or_else(PoisonError::into_inner).view();
            (!view.is_unreadable && !view.key_store_unavailable).then_some(())?;
        }
        Some(self.credentials.held())
    }

    /// The connectors that are on, with what each is started from. Waits for a staged start to read them.
    /// `None` when there is no data root any more.
    pub(crate) fn connectors_on(&self) -> Option<Vec<ConnectorLaunch>> {
        self.packages.ask(|host| host.launches())
    }

    /// Whether a connector of an installed package runs in a container, whether that package is on or not.
    pub(crate) fn has_a_contained_connector(&self) -> bool {
        self.packages.ask(|host| host.has_a_contained_connector()) == Some(true)
    }

    /// The programs of the user the installed `package` says it needs.
    pub(crate) fn programs_needed_by(&self, package: &codepuppy_storage::RuntimePackage) -> Vec<String> {
        self.packages.ask(|host| host.programs_needed_by(package)).unwrap_or_default()
    }

    /// Calls `moved` whenever a credential of the packages is added, replaced or taken away. It must not
    /// wait for anything.
    pub fn watch_package_credentials(&self, moved: impl Fn() + Send + Sync + 'static) {
        self.credentials.watch(moved);
    }

    /// What the user changed about the abilities the engine brings itself, as its configuration says it. Opens
    /// the ledger of the packages for an engine that starts before the host needed it. Reads the disk, so never
    /// on the UI thread.
    pub fn builtin_config(&self, admitted: &AdmittedAnswer) -> Map<String, Value> {
        self.extensions(admitted, |host| host.builtin().engine_config()).unwrap_or_default()
    }

    /// Has the packages give up the names the user took in their own configuration since the host read that last. For an
    /// engine that is about to read it as it starts: it would have a connector of theirs and one of a package by the same
    /// name. Returns what it may read of that. Reads the disk, so never on the UI thread.
    pub fn settle_names(&self, admitted: &AdmittedAnswer) -> MayRead {
        let Some(file) = &self.configuration else { return MayRead::All };
        let read = file.read_document().ok().filter(|read| read.is_usable);
        let written = read.map(|read| read.written.connectors_on());
        let (at, mut may_read) = (self.clock.now_utc(), MayRead::All);
        self.take_in(admitted, |host| {
            let are_others = written.is_some_and(|written| host.follow_configuration(written, at));
            may_read = host.settled_names().map_or(MayRead::WhatOthersHave, |names| MayRead::Settled(names.clone()));
            are_others
        });
        may_read
    }

    /// See [`ExtensionsHost::tell_nothing_installed`].
    pub fn tell_nothing_installed(&self, admitted: &AdmittedAnswer) {
        self.extensions(admitted, |host| host.tell_nothing_installed());
    }

    /// Every engine that runs works by the packages as they were with `change`, or none runs.
    pub fn packages_loaded(&self, admitted: &AdmittedAnswer, change: u64) {
        self.take_in(admitted, |host| host.engine_loaded(change));
    }

    /// An engine that runs could not load the packages as they were with `change`.
    pub fn packages_not_loaded(&self, admitted: &AdmittedAnswer, change: u64) {
        self.take_in(admitted, |host| host.engine_failed(change));
    }

    /// The leave to answer a question that arrives now; `None` while the data root is cleared.
    pub fn admit(&self) -> Option<AdmittedAnswer> {
        self.gate.admit()
    }

    /// The answer to a question that arrives now and is answered at once, for whoever hears it from the caller of this.
    pub fn answer(&self, engine: &AskingEngine, asked: &SidecarInbound) -> Option<HostReply> {
        self.answer_request(engine, 0, asked)
    }

    /// [`Self::answer`] of an engine that asks as `request_id`.
    pub fn answer_request(&self, engine: &AskingEngine, request_id: u64, asked: &SidecarInbound) -> Option<HostReply> {
        if let SidecarInbound::CloudCallCancelled { request } = asked {
            self.cancel_cloud_call(engine.generation, *request);
            return None;
        }
        let admitted = self.admit()?;
        let SidecarInbound::CloudCall(request) = asked else { return self.answer_admitted(&admitted, engine, asked) };
        let under_way = self.accept_cloud_call(engine.generation, request_id, engine.account_epoch);
        let (reply, handover) = self.answer_cloud_call(&admitted, &under_way, request);
        if let Some(id) = handover {
            self.cloud.note_handed_over(&id);
        }
        Some(reply)
    }

    /// An engine of the account of `epoch` makes a cloud call as `request_id`. Told as its frame is read, before the one
    /// that takes it back can be: from then on both that and the end of the engine stop it, whoever answers it when.
    pub fn accept_cloud_call(
        &self,
        generation: EngineGeneration,
        request_id: u64,
        epoch: AccountEpoch,
    ) -> CallUnderWay {
        self.cloud.calls().accept(call_of(generation, request_id), epoch)
    }

    /// Answers the cloud call that is `under_way` once the cloud has, and says which paid request leaves the ledger only
    /// when the engine has the reply ([`Self::note_cloud_handed_over`]).
    pub fn answer_cloud_call(
        &self,
        admitted: &AdmittedAnswer,
        under_way: &CallUnderWay,
        request: &CloudCallRequest,
    ) -> (HostReply, Option<RequestId>) {
        let chat = SessionId::new(&*request.call.session_id).ok();
        // Whose it is shows as it is sent: a run can be over by the answer, and the user go on in its chat.
        let run = chat.as_ref().and_then(|session| self.run_in(session));
        let is_of_a_run = run.is_some();
        // The cloud domain sends and records on this thread.
        let EngineCloudCall { reply, news, credentials_moved, handover } =
            admitted.answering(|| self.cloud.answer_call(under_way, request, chat, run));
        if let Some(news) = news.filter(|news| is_of_a_run || !matches!(news, JobNews::Accepted(_)))
            && admitted.is_current()
        {
            // Recorded before the engine hears of it: a run whose turn ends right after still waits
            // for the job it started.
            self.record_job(&request.call.session_id, news);
        }
        if credentials_moved {
            self.notes.account.store(true, Ordering::SeqCst);
        }
        (HostReply::CloudCall(reply), handover)
    }

    /// The engine `by` said what it did with a task that is back.
    pub fn cloud_task_answered(&self, admitted: &AdmittedAnswer, by: EngineGeneration, said: &CloudRunAdmission) {
        admitted.answering(|| self.cloud.back_answered(by, said));
    }

    fn run_in(&self, session: &SessionId) -> Option<AutomationRunId> {
        self.automations.upgrade()?.lock().unwrap_or_else(PoisonError::into_inner).run_in(session)
    }

    /// The engine has the paid cloud answer to `request_id`: the reply with it is `written` into its pipe.
    pub fn note_cloud_handed_over(&self, admitted: &AdmittedAnswer, request_id: &RequestId, _written: ReplyWritten) {
        if admitted.is_current() {
            admitted.answering(|| self.cloud.note_handed_over(request_id));
        }
    }

    /// The answer to a question that was admitted as it arrived; `None` when it waits for none, is not this host's to
    /// answer, the host is gone or its data root is being cleared. A cloud tool is answered once the cloud has
    /// ([`Self::answer_cloud_call`]).
    pub fn answer_admitted(
        &self,
        admitted: &AdmittedAnswer,
        engine: &AskingEngine,
        asked: &SidecarInbound,
    ) -> Option<HostReply> {
        let fence = engine.fence.as_ref();
        Some(match asked {
            SidecarInbound::WriteProbe(probe) => HostReply::WriteProbe(self.writes.write_probe(probe, fence)),
            SidecarInbound::WriteScope(request) => HostReply::WriteScope(self.writes.write_scope(request, fence)),
            SidecarInbound::HostCodeBegin(request) => {
                let at = self.clock.now_utc();
                let reply = self.extensions(admitted, |host| host.host_code_begin(engine.generation, request, at))?;
                self.notes.extensions.store(true, Ordering::SeqCst);
                HostReply::HostCodeBegin(reply)
            }
            SidecarInbound::HostCodeSettle(request) => {
                let clock = self.clock.as_ref();
                let reply =
                    self.extensions(admitted, |host| host.host_code_settle(engine.generation, request, clock))?;
                self.notes.extensions.store(true, Ordering::SeqCst);
                HostReply::HostCodeSettle(reply)
            }
            SidecarInbound::HubView(request) => {
                HostReply::HubView(self.extensions(admitted, |host| host.hub_view(request, self.language))?)
            }
            SidecarInbound::HubStatus(request) => {
                HostReply::HubStatus(self.extensions(admitted, |host| host.hub_status(request, self.language))?)
            }
            SidecarInbound::HubInstallSubject(request) => {
                self.ask_catalog(admitted);
                request.asked().read(false, &self.sources(admitted)?);
                let subject = |host: &mut ExtensionsHost| host.hub_install_subject(request, self.language);
                HostReply::HubInstallSubject(self.extensions(admitted, subject)?)
            }
            SidecarInbound::HubRequest(query) => {
                HostReply::HubRequest(self.extensions(admitted, |host| host.hub_request(query, engine.account_epoch))?)
            }
            SidecarInbound::SourcesSearch(request) => {
                let outside = self.sources(admitted)?.search(&request.query, || self.ask_catalog(admitted));
                let search = self.ids.mint_request_id().ok()?.as_str().to_owned();
                let find = |host: &mut ExtensionsHost| host.search_sources(request, search, &outside, self.language);
                HostReply::SourcesSearch(self.extensions(admitted, find)?)
            }
            SidecarInbound::PackageAuthorization(request) => {
                let wanted = |host: &mut ExtensionsHost| host.package_authorization(request, self.language);
                HostReply::PackageAuthorization(self.extensions(admitted, wanted)?)
            }
            SidecarInbound::HubDiagnostics(request) => HostReply::HubDiagnostics(self.diagnosed(admitted, request)?),
            SidecarInbound::PackageSource(_) => {
                HostReply::PackageSource(self.extensions(admitted, |host| host.package_source())?)
            }
            SidecarInbound::CloudAccess => HostReply::CloudAccess(self.cloud.access(engine.account_epoch)),
            SidecarInbound::HubInstall(request) => {
                self.ask_catalog(admitted);
                HostReply::HubInstall(admitted.answering(|| self.delegated.install(engine, request))?)
            }
            SidecarInbound::SkillConsent(request) => {
                HostReply::SkillConsent(admitted.answering(|| self.delegated.skill_consent(engine, request))?)
            }
            SidecarInbound::VideoUnderstand(request) => {
                HostReply::VideoUnderstand(admitted.answering(|| self.delegated.video(engine, request))?)
            }
            // The one is answered by `answer_cloud_call`, the other stops that also while the data root is cleared.
            SidecarInbound::CloudCall(_) | SidecarInbound::CloudCallCancelled { .. } => return None,
            // Whoever started the engine answers these, with what it alone knows of it.
            SidecarInbound::PinnedFile(_)
            | SidecarInbound::Document(_)
            | SidecarInbound::DocumentCancelled { .. }
            | SidecarInbound::OfficeTried(_)
            | SidecarInbound::CheckAdmitted { .. }
            | SidecarInbound::CloudRunAdmitted(_)
            | SidecarInbound::Credentials
            | SidecarInbound::Unfence(_)
            | SidecarInbound::NetworkActivity(_)
            | SidecarInbound::PackageManager(_)
            | SidecarInbound::ToolPolicyWrite(_)
            | SidecarInbound::Ready(_)
            | SidecarInbound::Heartbeat(_)
            | SidecarInbound::FatalStartup(_)
            | SidecarInbound::UnattendedAck(_)
            | SidecarInbound::CredentialsUnavailable
            | SidecarInbound::CredentialsPublished(_)
            | SidecarInbound::Reloaded(_)
            | SidecarInbound::FenceRevised(_)
            | SidecarInbound::FolderReady(_)
            | SidecarInbound::Connectors(_)
            | SidecarInbound::LanguageService(_)
            // The start of a connector is the composition's: it knows the installation and the way out.
            | SidecarInbound::ConnectorLaunch(_)
            | SidecarInbound::LaunchChanged(_)
            | SidecarInbound::LaunchEnded { .. }
            | SidecarInbound::PinnedFileCancelled { .. } => return None,
        })
    }

    /// Whether the one call `request` asks about leaves the fence of `engine`. `origin` is the step it goes back to as
    /// the engine itself names it, or `None` when it does not; `sessions` is what the host knows of its chat by then.
    pub fn unfence(
        &self,
        admitted: &AdmittedAnswer,
        engine: &AskingEngine,
        request: &UnfenceRequest,
        origin: impl FnOnce() -> Option<WorkOrigin>,
        sessions: impl FnOnce() -> EngineSessions,
    ) -> UnfenceReply {
        let is_its_own = request.session.generation == engine.generation.get();
        let origin = is_its_own.then(origin).flatten().ok_or(UnfenceRefusal::UnknownSession);
        // What the host knows of the chat is looked at last: the user may have taken it back meanwhile.
        let decided = origin.and_then(|origin| sessions().may_step_leave_fence(&request.tool, &origin));
        // The data root may have been emptied, and every choice with it.
        UnfenceReply(decided.and(if admitted.is_current() { Ok(()) } else { Err(UnfenceRefusal::UnknownSession) }))
    }

    /// Writes the user's tool settings into `folder` ([`write_tool_policy`]).
    pub fn write_tool_policy(
        &self,
        admitted: &AdmittedAnswer,
        folder: &Path,
        request: &ToolPolicyWriteRequest,
    ) -> ToolPolicyWriteReply {
        if !admitted.is_current() {
            return ToolPolicyWriteReply::failed("the data of this application was reset meanwhile");
        }
        let written = write_tool_policy(folder, request, self.clock.now_utc(), &PlatformWriteHardening);
        self.notes.tool_rules.store(true, Ordering::SeqCst);
        written
    }

    /// Whether the engine of `generation` has code of a package in it. Waits for nothing: `None` when that cannot be told
    /// at this moment.
    pub fn runs_code(&self, generation: EngineGeneration) -> Option<bool> {
        self.packages.glance(|host| host.runs_code(generation))
    }

    /// Stops waiting on retries and look-ups for one in-flight cloud call identified by `(generation, request_id)`.
    pub fn cancel_cloud_call(&self, generation: EngineGeneration, request_id: u64) {
        self.cloud.calls().stop(call_of(generation, request_id));
    }

    /// Stops waiting on retries and look-ups for every in-flight cloud call of `generation`.
    pub fn cancel_engine_cloud_calls(&self, generation: EngineGeneration) {
        self.cloud.calls().engine_ended(generation);
    }

    /// The host has the engine of `generation` end. Whatever becomes of what it had loaded of the packages, none of
    /// them is to blame.
    pub fn engine_let_go(&self, generation: EngineGeneration) {
        self.cloud.calls().engine_ended(generation);
        // A clear takes what is recorded about it along.
        if let Some(admitted) = self.admit() {
            self.extensions(&admitted, |host| host.host_code_let_go(generation));
        }
    }

    /// The engine of `generation` ended without being asked to, or nothing came from it any more. What it had loaded of
    /// the packages may have done that, and one that keeps doing so is not loaded again.
    pub fn engine_broke(&self, generation: EngineGeneration, reason: TripReason) {
        self.cloud.calls().engine_ended(generation);
        // While the data root is cleared there is nothing of a package left to find.
        let Some(admitted) = self.admit() else { return };
        let report = CrashReport { generation, attempt: None, reason };
        if self.extensions(&admitted, |host| host.host_code_crashed(&report, self.clock.as_ref())).is_some() {
            self.notes.extensions.store(true, Ordering::SeqCst);
        }
    }

    /// `engine` says with a sign of life which published list of the packages it goes by and which plugins it did not
    /// run. Returns whether the host could take it in.
    pub fn engine_says(&self, admitted: &AdmittedAnswer, engine: EngineGeneration, beat: &EngineHeartbeat) -> bool {
        self.take_in(admitted, |host| {
            let is_read = host.list_read(engine, beat.revision);
            host.code_refused_now(engine, &beat.refusals) || is_read
        })
    }

    /// `engine` says how language services do: `said` is what nobody took in yet, the oldest first.
    pub fn language_services(
        &self,
        admitted: &AdmittedAnswer,
        engine: EngineGeneration,
        said: impl Iterator<Item = LanguageReport>,
    ) {
        self.take_in(admitted, |host| {
            let mut is_news = false;
            for one in said {
                is_news |= host.language_service(engine, one);
            }
            is_news
        });
    }

    /// Has the packages `take` in what an engine says of them. The pages hear of it when it is news. Returns whether
    /// they could.
    fn take_in(&self, admitted: &AdmittedAnswer, take: impl FnOnce(&mut ExtensionsHost) -> bool) -> bool {
        let is_news = self.extensions(admitted, take);
        if is_news == Some(true) {
            self.notes.extensions.store(true, Ordering::SeqCst);
        }
        is_news.is_some()
    }

    fn extensions<T>(&self, admitted: &AdmittedAnswer, ask: impl FnOnce(&mut ExtensionsHost) -> T) -> Option<T> {
        if admitted.is_current() { self.packages.ask(ask) } else { None }
    }

    /// What the extensions from outside the catalog are read by, until the data root is cleared.
    fn sources(&self, admitted: &AdmittedAnswer) -> Option<SystemSources> {
        let gate = Arc::clone(&self.gate);
        Some(self.extensions(admitted, |host| host.sources())?.as_long_as(move || !gate.is_shut()))
    }

    /// Reads what is published now before an engine hears what the catalog has, unless that was read a moment ago: no
    /// page may have been open for days. Where it does not answer, what was read last counts.
    fn ask_catalog(&self, admitted: &AdmittedAnswer) {
        let freshness = || self.freshness.lock().unwrap_or_else(PoisonError::into_inner);
        if !freshness().is_due(true, self.clock.monotonic()) {
            return;
        }
        // One that is connected to no catalog has none to ask.
        let Some(Ok(fetch)) = self.extensions(admitted, |host| host.catalog_fetch()) else { return };
        let until = Instant::now() + CATALOG_ANSWER;
        let candidate = fetch.run(self.clock.as_ref(), || !self.gate.is_shut() && Instant::now() < until);
        let accept = |host: &mut ExtensionsHost| candidate.and_then(|it| host.accept_catalog(&it, self.clock.as_ref()));
        if let Some(accepted) = self.extensions(admitted, accept) {
            freshness().record(self.clock.monotonic(), accepted.is_ok());
            self.notes.extensions.store(true, Ordering::SeqCst);
        }
    }

    fn diagnosed(&self, admitted: &AdmittedAnswer, request: &HubDiagnosticsRequest) -> Option<HubDiagnosticsReply> {
        let at = self.clock.now_utc();
        let extensions = self.extensions(admitted, |host| host.diagnosed(request, self.language, at))?;
        let [version, channel, os] = crate::bindings::build_identity::diagnosed_build();
        let diagnostics = self.diagnostics.unmasked();
        let report = DiagnosticsReport { version, channel, os, extensions, diagnostics };
        Some(HubDiagnosticsReply::Report { report })
    }

    fn record_job(&self, session: &str, news: JobNews) {
        let Some(host) = self.automations.upgrade() else { return };
        let (ids, clock) = (self.ids.as_ref(), self.clock.as_ref());
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        // What could not be written stays part of the state and is written with the next change.
        match news {
            JobNews::Accepted(job) => {
                if let Ok(session) = SessionId::new(session) {
                    let linked = LinkedCloudJob { job, state: CloudJobState::Queued, steps: None };
                    drop(host.record_cloud_job(&session, linked, ids, clock));
                }
            }
            JobNews::Status(status) => drop(host.record_cloud_progress(&linked(&status), ids, clock)),
        }
        self.notes.automations.store(true, Ordering::SeqCst);
    }
}

/// The call an engine names `request_id` on its wire. Whoever asks without a frame says 0.
fn call_of(generation: EngineGeneration, request_id: u64) -> EngineCall {
    EngineCall { generation, frame: (request_id != 0).then_some(request_id) }
}

/// How far a cloud job is, as the automations keep it. The status names no steps.
pub(super) fn linked(status: &codepuppy_cloud::JobStatus) -> LinkedCloudJob {
    use codepuppy_cloud::JobPhase;
    let state = match status.phase {
        JobPhase::Queued => CloudJobState::Queued,
        JobPhase::Running => CloudJobState::Running,
        JobPhase::Blocked => CloudJobState::Blocked,
        JobPhase::Cancelling => CloudJobState::Cancelling,
        JobPhase::Completed => CloudJobState::Completed,
        JobPhase::Failed => CloudJobState::Failed,
        JobPhase::Cancelled => CloudJobState::Cancelled,
    };
    LinkedCloudJob { job: status.job.clone(), state, steps: None }
}

impl HostCore {
    fn sidecar_answers(&self) -> SidecarAnswers {
        let protected = Arc::clone(self.approvals.protected());
        let packages = InstalledPackages {
            host: Arc::downgrade(self.extensions.shared()),
            restore: Arc::clone(self.extensions.restorer()),
        };
        let domains = HostDomains {
            packages: packages.clone(),
            cloud: Arc::clone(self.cloud.host()),
            clock: Arc::clone(&self.kernel.clock),
            notes: Arc::clone(self.cloud.answered()),
            gate: Arc::clone(self.cloud.answering()),
            allowed: Arc::clone(self.extensions.allowed_in_chats()),
            language: customization::language(self.kernel.locale),
        };
        SidecarAnswers {
            packages,
            credentials: self.extensions.lock().package_credentials(),
            automations: Arc::downgrade(self.automation.shared()),
            cloud: Arc::clone(self.cloud.host()),
            writes: SidecarWrites::new(Arc::new(move || protected_for_user(protected()))),
            language: customization::language(self.kernel.locale),
            ids: Arc::clone(&self.kernel.ids),
            clock: Arc::clone(&self.kernel.clock),
            notes: Arc::clone(self.cloud.answered()),
            gate: Arc::clone(self.cloud.answering()),
            freshness: Arc::clone(self.extensions.freshness()),
            diagnostics: Arc::clone(&self.kernel.diagnostics),
            delegated: Arc::new(domains),
            connector_apps: self.workspace.connector_apps().map(Arc::downgrade),
            configuration: self.settings.capabilities(),
        }
    }

    /// Shows what engines were told since the last look. Returns whether anything changed already.
    pub(super) fn show_answered(&mut self) -> bool {
        self.reread_ledgers();
        let moved = self.cloud.answered().account.swap(false, Ordering::SeqCst);
        if moved {
            self.publish_account();
        }
        moved
    }

    /// Reads the ledgers again that are not what the windows show any more, each on its own lane and in
    /// order with every other change of it. Returns whether a lane could not take that now.
    pub(super) fn reread_ledgers(&mut self) -> bool {
        let notes = Arc::clone(self.cloud.answered());
        if notes.extensions.swap(false, Ordering::SeqCst) {
            notes.extensions.fetch_or(self.reread_extensions().is_err(), Ordering::SeqCst);
        }
        if notes.automations.swap(false, Ordering::SeqCst) {
            notes.automations.fetch_or(!self.reread_automations(), Ordering::SeqCst);
        }
        notes.extensions.load(Ordering::SeqCst) || notes.automations.load(Ordering::SeqCst)
    }

    /// What the windows show of the ledgers is of an earlier identity: both are read again.
    pub(super) fn outdate_ledgers(&mut self) {
        self.cloud.answered().extensions.store(true, Ordering::SeqCst);
        self.cloud.answered().automations.store(true, Ordering::SeqCst);
        self.reread_ledgers();
    }

    /// [`Self::reread_ledgers`] on this thread, for lanes that take nothing any more. Off the frame only.
    pub(super) fn read_ledgers_here(&mut self) {
        if self.cloud.answered().extensions.swap(false, Ordering::SeqCst) {
            self.extensions.look_again();
        }
        if self.cloud.answered().automations.swap(false, Ordering::SeqCst) {
            self.read_automations_here();
        }
    }
}

impl DesktopHost {
    /// What answers the engines of this host, for the threads that serve them.
    pub fn sidecar_answers(&self) -> SidecarAnswers {
        self.core.borrow().sidecar_answers()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_engine::sidecar_wire::{HubInstallRefusal, HubRequestQuery, HubRequestReply};

    use super::*;

    /// Cloud state files that count what is written to them.
    #[derive(Default)]
    struct Files(Mutex<usize>);

    impl CloudStoragePorts for Files {
        fn read(&self, _: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
            Ok(RawReadOutcome::Missing)
        }

        fn write(&self, _: CloudStateFile, _: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.0.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[test]
    fn a_clear_waits_for_the_answers_under_way_and_takes_none_until_it_ended() {
        let gate = Arc::<AnswerGate>::default();
        let admitted = gate.admit().unwrap();
        let shut = gate.shut();
        assert!(gate.admit().is_none());
        assert!(!shut.drained(Instant::now()), "one answer is still under way");
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| shut.drained(Instant::now() + Duration::from_secs(30)));
            drop(admitted);
            assert!(waits.join().unwrap());
        });
        drop(shut);
        assert!(gate.admit().is_some());
    }

    #[test]
    fn an_answer_admitted_before_the_data_root_was_emptied_writes_nothing_after_it() {
        let (files, gate) = (Arc::new(Files::default()), Arc::<AnswerGate>::default());
        let state = FencedCloudState { files: files.clone(), gate: Arc::clone(&gate) };
        let write_as = |admitted: Option<&AdmittedAnswer>| {
            ANSWERING.set(admitted.map(|admitted| admitted.data_root_epoch));
            let written = state.write(CloudStateFile::PendingRuns, b"{}").is_ok();
            ANSWERING.set(None);
            (written, *files.0.lock().unwrap())
        };
        let before = gate.admit().unwrap();
        assert_eq!(write_as(Some(&before)), (true, 1));
        let shut = gate.shut();
        assert_eq!(write_as(Some(&before)), (true, 2), "a clear that is not removing anything yet loses nothing");
        shut.data_root_emptied();
        assert_eq!(write_as(Some(&before)), (false, 2));
        drop(shut);
        assert_eq!(write_as(Some(&gate.admit().unwrap())), (true, 3), "the next one belongs to the new contents");
        assert_eq!(write_as(None), (true, 4), "the host's own writes are not an answer");
    }

    /// A host over a data root of its own at `root`.
    fn host(root: &Path) -> DesktopHost {
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let config = crate::HostConfig {
            workspace: None,
            account: AccountFacts {
                epoch: AccountEpoch::new(1),
                account: None,
                logged_in: false,
                account_usable: false,
                verified: false,
            },
            catalog: CatalogFacts::default(),
            locale: Locale::ZhCn,
        };
        composition.desktop_host(config, crate::HostEnvironment::system(|_| None))
    }

    /// A folder no other test and no earlier run uses.
    fn place(test: &str) -> PathBuf {
        let started = codepuppy_platform::SystemClock::new().now_utc().epoch_millis();
        std::env::temp_dir().join(format!("cp-sidecar-answers-{started}-{test}"))
    }

    fn engine() -> AskingEngine {
        AskingEngine { generation: EngineGeneration::new(3), account_epoch: AccountEpoch::new(1), fence: None }
    }

    /// The domain of the packages, which takes what it is asked and leaves the rest. It writes down which
    /// data root it answers about.
    #[derive(Default)]
    struct Packages(Mutex<Vec<String>>, Mutex<Vec<Option<u64>>>);

    impl DelegatedAnswers for Packages {
        fn install(&self, engine: &AskingEngine, request: &HubInstallRequest) -> Option<HubInstallReply> {
            self.0.lock().unwrap().push(format!("{} for {}", request.request_id, engine.generation.get()));
            self.1.lock().unwrap().push(ANSWERING.get());
            Some(HubInstallReply::ACCEPTED)
        }
    }

    fn install() -> SidecarInbound {
        let request = serde_json::json!({
            "requestId": "install_0001", "directory": "/work/repo", "sessionID": "ses_1", "agent": "build",
            "ref": { "kind": "id", "id": "package:video" }, "scope": "all-projects",
        });
        SidecarInbound::HubInstall(serde_json::from_value(request).unwrap())
    }

    fn video(action: serde_json::Value) -> SidecarInbound {
        let mut asked = serde_json::json!({ "call": {
            "directory": "/work/repo", "sessionID": "ses_1", "agent": "build", "callID": "call_1", "messageID": "msg_1",
        } });
        asked.as_object_mut().unwrap().extend(action.as_object().unwrap().clone());
        SidecarInbound::VideoUnderstand(Box::new(serde_json::from_value(asked).unwrap()))
    }

    /// `VideoCloudRequest` as `cloud_video_understand` of `packages/ext/src/video-understanding.ts` sends it.
    fn cut(change: impl FnOnce(&mut serde_json::Value)) -> serde_json::Value {
        let mut request = serde_json::json!({
            "sourceId": "a".repeat(64),
            "input": {
                "schema_version": 1, "question": "what is said?", "model": "qwen3-vl",
                "source_range": { "start_ms": 60_000, "end_ms": 60_040 },
            },
            "clip": { "relativePath": "clips/one.mp4", "sha256": "b".repeat(64), "bytes": 1019, "mime": "video/mp4" },
            "sensitivity": { "originalName": "speech.mp4" },
        });
        change(&mut request);
        serde_json::json!({ "action": "start", "request": request })
    }

    #[test]
    fn what_belongs_to_another_domain_is_answered_by_it_for_the_data_root_it_was_asked_about() {
        let host = host(&place("delegated"));
        let packages = Arc::<Packages>::default();
        let answers = host.sidecar_answers().delegating_to(packages.clone());
        assert_eq!(answers.answer(&engine(), &install()), Some(HostReply::HubInstall(HubInstallReply::ACCEPTED)));
        assert_eq!(*packages.0.lock().unwrap(), ["install_0001 for 3"]);
        answers.gate.shut().data_root_emptied();
        answers.answer(&engine(), &install()).unwrap();
        assert_eq!((*packages.1.lock().unwrap()).clone(), [Some(0), Some(1)]);
        assert_eq!(ANSWERING.get(), None, "the thread goes on as nobody's");
    }

    #[test]
    fn the_host_answers_every_question_of_its_own_domains() {
        let host = host(&place("domains"));
        let answers = host.sidecar_answers();
        let failed = |code: &str| Some(HostReply::VideoUnderstand(VideoUnderstandReply::failed(code)));
        // This host is connected to no cloud, which the cloud domain says before it looks at the clip.
        assert_eq!(answers.answer(&engine(), &video(cut(|_| ()))), failed("unavailable"));
        let query = serde_json::json!({ "action": "query", "requestId": "vid_1" });
        assert_eq!(answers.answer(&engine(), &video(query)), failed("unavailable"));
        let again = serde_json::json!({ "action": "prepare", "requestId": "vid_1", "request": cut(|_| ())["request"] });
        assert_eq!(answers.answer(&engine(), &video(again)), failed("video_request_invalid"));
        // The catalog was never read, so nobody can tell whether there is such a package: what becomes of it is asked
        // for by its name.
        let name = |request: &str| HubRequestQuery { request_id: request.to_owned() };
        let known = |request: &str| match answers.answer(&engine(), &SidecarInbound::HubRequest(name(request))) {
            Some(HostReply::HubRequest(HubRequestReply::Known { record })) => serde_json::to_value(record).unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(known("install_0001"), serde_json::Value::Null, "nobody asked for it yet");
        assert_eq!(answers.answer(&engine(), &install()), Some(HostReply::HubInstall(HubInstallReply::ACCEPTED)));
        assert_eq!(known("install_0001")["outcome"]["code"], "source-unreachable");
        assert_eq!(known("install_0002"), serde_json::Value::Null);
        // Asked for once more under that name it is the same, and something else may not go by it.
        assert_eq!(answers.answer(&engine(), &install()), Some(HostReply::HubInstall(HubInstallReply::ACCEPTED)));
        let SidecarInbound::HubInstall(mut other) = install() else { panic!() };
        other.agent = String::from("plan");
        let refused = HostReply::HubInstall(HubInstallReply::refused(HubInstallRefusal::Invalid));
        assert_eq!(answers.answer(&engine(), &SidecarInbound::HubInstall(other)), Some(refused));
        let nonsense = SidecarInbound::SkillConsent(Box::new(SkillConsentRequest { command: None }));
        let broken = SkillConsentReply::failed(SkillConsentFailure::IntegrityError);
        assert_eq!(answers.answer(&engine(), &nonsense), Some(HostReply::SkillConsent(broken)));

        // A question of before the clear is nobody's after it.
        let before = answers.admit().unwrap();
        answers.gate.shut().data_root_emptied();
        assert_eq!(answers.answer_admitted(&before, &engine(), &video(cut(|_| ()))), None);
        assert_eq!(answers.answer_admitted(&before, &engine(), &install()), None);
    }

    #[test]
    fn a_video_question_reaches_the_cloud_domain_whole_and_a_broken_one_does_not() {
        let asked = |action: serde_json::Value| match video(action) {
            SidecarInbound::VideoUnderstand(request) => video_action(&request.action),
            other => panic!("{other:?}"),
        };
        let start = codepuppy_cloud::VideoAction::Start {
            question: String::from("what is said?"),
            model: Some(String::from("qwen3-vl")),
            clip: CutClip {
                path: String::from("clips/one.mp4"),
                digest: Sha256Digest::parse_hex(&"b".repeat(64)).unwrap(),
                byte_size: 1019,
            },
            range: SourceRange::new(60_000, 60_040).unwrap(),
        };
        assert_eq!(asked(cut(|_| ())), Ok(start));
        let cancel = serde_json::json!({ "action": "cancel", "requestId": "vid_1" });
        let named = RequestId::new("vid_1").unwrap();
        assert_eq!(asked(cancel), Ok(codepuppy_cloud::VideoAction::Cancel(named)));
        for broken in [
            cut(|request| request["input"]["schema_version"] = serde_json::json!(2)),
            cut(|request| request["input"]["source_range"]["end_ms"] = serde_json::json!(60_000)),
            cut(|request| request["clip"]["sha256"] = serde_json::json!("../../account")),
        ] {
            assert_eq!(asked(broken).unwrap_err().code(), "video_request_invalid");
        }
    }

    #[test]
    fn how_far_a_video_question_is_reads_as_the_engine_expects_it() {
        let told = |state: VideoState, sent: Option<(usize, usize)>| {
            let standing = VideoStanding { request_id: RequestId::new("vid_1").unwrap(), state };
            let VideoUnderstandReply::Known { ok: true, request_id, state } = video_reply(&standing, sent).unwrap()
            else {
                panic!("the engine loses the question")
            };
            assert_eq!(request_id, "vid_1");
            serde_json::from_str::<serde_json::Value>(&state.to_json_text()).unwrap()
        };
        let job = codepuppy_contracts::entities::CloudJobId::new("job_clip").unwrap();
        let running = VideoState::Running { job: job.clone(), phase: None };
        assert_eq!(told(running, None)["progress"]["phase"], "understanding");
        let sending = || VideoState::Sending { clip: Sha256Digest::hash_bytes(b"clip") };
        for (sent, progress) in [
            (None, serde_json::json!({ "phase": "uploading", "completed": 0, "total": 1, "unit": "items" })),
            (Some((3, 9)), serde_json::json!({ "phase": "uploading", "completed": 3, "total": 9, "unit": "bytes" })),
        ] {
            assert_eq!(told(sending(), sent), serde_json::json!({ "progress": progress }));
        }
        assert_eq!(told(VideoState::Unconfirmed, None), serde_json::json!({}));
        assert_eq!(told(VideoState::Cancelled, None), serde_json::json!({ "error": "cancelled" }));
        let transcript = codepuppy_cloud::VideoTranscript {
            model: String::from("qwen3-vl"),
            model_revision: String::from("r1"),
            text: String::from("hello"),
            input_tokens: 11,
            output_tokens: 3,
        };
        let range = SourceRange::new(60_000, 60_040).unwrap();
        assert_eq!(
            told(VideoState::Answered { transcript, range, job, cached: false }, None),
            serde_json::json!({ "result": {
                "schema_version": 1, "model": "qwen3-vl", "model_revision": "r1", "text": "hello",
                "source_range": { "start_ms": 60_000, "end_ms": 60_040 },
                "usage": { "input_tokens": 11, "output_tokens": 3 }, "jobIds": ["job_clip"], "cached": false,
            } })
        );
    }

    #[test]
    fn nothing_admitted_before_the_data_root_was_emptied_writes_settings_or_leaves_the_fence_after_it() {
        let folder = place("emptied");
        let host = host(&folder);
        let (answers, chat) = (host.sidecar_answers(), SessionId::new("ses_1").unwrap());
        let partition = codepuppy_permissions::tool_policy::ToolPolicyPartition::new("a", "w").unwrap();
        let written = folder.join(partition.file_name());
        let request = ToolPolicyWriteRequest::Save { partition, records: Vec::new() };
        let save = |admitted: &AdmittedAnswer| {
            let reply = answers.write_tool_policy(admitted, &folder, &request);
            (reply == ToolPolicyWriteReply::written(None), written.exists())
        };
        let unfence = |admitted: &AdmittedAnswer, generation: u64| {
            let mut sessions = EngineSessions::default();
            sessions.prompted(
                &chat,
                Some(codepuppy_contracts::permissions::PermissionTier::FullUnsandboxed),
                Some(codepuppy_permissions::unfence::UNSANDBOXED_AGENT),
                None,
            );
            let request: UnfenceRequest = serde_json::from_value(serde_json::json!({
                "id": "u-1", "messageID": "msg_1", "callID": "call_1", "tool": "shell",
                "session": { "generation": generation, "sessionID": "ses_1", "directory": "/work" },
            }))
            .unwrap();
            let origin = |agent: &str| {
                Some(WorkOrigin { lineage: vec![chat.clone()], agent: agent.to_owned(), is_driven: true, prompt: None })
            };
            let by_step = |origin: Option<WorkOrigin>| {
                answers.unfence(admitted, &engine(), &request, || origin, || sessions.clone()).0
            };
            // `steps`: a step from before the user took the chat out, and one the engine does not name.
            assert!(by_step(origin("codepuppy-ask")).is_err());
            assert_eq!(by_step(None), Err(UnfenceRefusal::UnknownSession));
            by_step(origin(codepuppy_permissions::unfence::UNSANDBOXED_AGENT))
        };
        let before = answers.admit().unwrap();
        assert_eq!((unfence(&before, 3), unfence(&before, 2)), (Ok(()), Err(UnfenceRefusal::UnknownSession)));
        let shut = answers.gate.shut();
        shut.data_root_emptied();
        assert_eq!(save(&before), (false, false));
        assert_eq!(unfence(&before, 3), Err(UnfenceRefusal::UnknownSession));
        drop(shut);
        assert_eq!(save(&answers.admit().unwrap()), (true, true));
    }
}
