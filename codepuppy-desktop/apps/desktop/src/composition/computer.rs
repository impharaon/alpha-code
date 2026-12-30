//! The driver that works the windows of this computer for the model (`cua-driver`). It runs beside the engine and
//! outside its fence, as a child of this application, so that the system asks the user about nobody else.
//!
//! The engine has only a service in its fence that hands a call on to here, over a socket and with a token of the
//! start it belongs to ([`ComputerDriver::grant`]). Nothing runs before the first call, and nothing once the last of
//! those tokens is taken back: the engine ends the service with its package, with a chat that is over and when nobody
//! used it for a while. Every chat has a session of its own with the one driver, so that none acts on what another
//! has seen.
//!
//! The driver works only once the user let this application into two lists of the system. It says so itself, by a
//! code; what the model is told then, and what the user is shown, is decided here.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::sidecar_wire::{ComputerHostGrant, LaunchIdentity};
use codepuppy_platform::crypto::{OsSecretSource, constant_time_eq, mint_token};
use codepuppy_platform::line_server::{Asker, LineServer};
use codepuppy_platform::process::LetGo;
use codepuppy_platform::rpc_child::{RpcChild, let_it_talk};
use codepuppy_platform::{EndState, ManagedChild, PackedPrograms, ProcessSpec, bundle_identifier, host_target};
use codepuppy_storage::read_raw;
use codepuppy_ui::system::ScreenAccess;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Below the resources of an installation: the driver, and the tools of it the model is offered.
const DRIVER: &str = PackedPrograms::of(host_target()).computer_driver;
const OFFERED: &str = "cua-mcp/tools-schema.json";

const SCHEMA: &str = "codepuppy.cua-host.v1";
/// What the socket's folder begins with.
const NAME: &str = "cp-cua";
/// The driver's own way to say that nobody is meant in particular.
const NO_SESSION: &str = "default";
/// The tool that says what the user has let the driver do.
const PERMISSIONS: &str = "check_permissions";
/// What the driver says when that is not enough (`cua-driver-core/src/server.rs`).
const NOT_PERMITTED: [&str; 6] = [
    "permission_denied",
    "accessibility_permission_denied",
    "screen_recording_permission_denied",
    "tcc_permission_denied",
    "permissions_pending",
    "permission_required",
];

const STARTS_WITHIN: Duration = Duration::from_secs(15);
const ENDS_WITHIN: Duration = Duration::from_secs(3);
const ANSWERS_WITHIN: Duration = Duration::from_secs(300);
/// A session nobody used for that long is ended when the next call comes.
const KEPT_IDLE: Duration = Duration::from_secs(300);
/// A driver learns what the user switched on only by a new start. One that has just been started knows it.
const KNOWS_FOR: Duration = Duration::from_millis(1500);

// What the model is told, as `packages/ext/host/shared/computer-use-service.ts` has it.
const NO_ACCESSIBILITY: &str = "桌面操控还没有 macOS「辅助功能」权限,读不了也操作不了窗口。系统设置的「隐私与安全性 › 辅助功能」已经打开:请用户在列表里打开 Code Puppy 的开关,打开后告诉你「继续」,再在 execute 里调用 tools[\"codepuppy-computer-use\"].check_permissions({}) 确认。不要原样重试这次调用。";
const NO_RECORDING: &str = "桌面操控还没有 macOS「录屏与系统录音」权限,拿不到窗口画面。系统设置的「隐私与安全性 › 录屏与系统录音」已经打开:请用户在列表里打开 Code Puppy 的开关,打开后告诉你「继续」,再在 execute 里调用 tools[\"codepuppy-computer-use\"].check_permissions({}) 确认。不要原样重试这次调用。";
const NOT_ALLOWED: &str = "桌面操控缺少一项系统权限。请先在 execute 里调用 tools[\"codepuppy-computer-use\"].check_permissions({}) 查看缺哪一项,再请用户在系统设置里打开 Code Puppy 的对应开关后继续。不要原样重试这次调用。";
const INTERRUPTED: &str = "桌面操控服务在这次调用执行中途断开了,这次操作可能已经部分生效,所以没有自动重试。请先在 execute 里调用 tools[\"codepuppy-computer-use\"].get_window_state 核对界面现在的状态,再决定下一步。";
const SWITCHED_OFF: &str = "「桌面操控」已在定制中心关闭,这个工具现在不可用。请用户在定制中心重新开启后再试。";

/// Shows the user where the access the driver lacks is switched on.
pub type ShowsAccess = Arc<dyn Fn(ScreenAccess) + Send + Sync>;

/// How the driver of an installation is run.
pub(super) struct DriverPlan {
    pub program: PathBuf,
    /// The list of the tools the model is offered. No other one is called, whoever asks.
    pub offered: PathBuf,
    /// What it keeps, out of reach of everything in the fence.
    pub keeps: PathBuf,
    /// The home of the user, when it is not that of this process.
    pub home: Option<PathBuf>,
    /// The application the system asks the user about.
    pub application: Option<String>,
}

impl DriverPlan {
    /// The driver among `resources`.
    pub fn of(resources: PathBuf, keeps: PathBuf, home: Option<PathBuf>) -> Self {
        let program = resources.join(DRIVER);
        Self { application: bundle_identifier(&program), program, offered: resources.join(OFFERED), keeps, home }
    }

    /// The driver under `arguments`: nothing is measured, nothing looked up on the web, and it keeps everything in
    /// its own folder. It ends when its input does.
    fn runs(&self, arguments: &[&str]) -> ProcessSpec {
        let spec = ProcessSpec::new(&self.program, &self.keeps);
        let spec = spec.inherit_env(&["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"]);
        let spec = arguments.iter().fold(spec, |spec, argument| spec.arg(argument));
        let kept = ["CUA_DRIVER_RS_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME"];
        let spec = kept.into_iter().fold(spec, |spec, name| spec.env(name, &self.keeps));
        let set = [
            ("CUA_DRIVER_EMBEDDED", "1"),
            ("CUA_DRIVER_PARENT_LIVENESS_STDIN", "1"),
            ("DO_NOT_TRACK", "1"),
            ("CUA_TELEMETRY", "0"),
            ("CUA_DRIVER_RS_UPDATE_CHECK", "0"),
        ];
        let spec = set.into_iter().fold(spec, |spec, (name, value)| spec.env(name, value));
        let spec = self.home.iter().fold(spec, |spec, home| spec.env("HOME", home));
        self.application.iter().fold(spec, |spec, id| spec.env("CUA_DRIVER_HOST_BUNDLE_ID", id))
    }
}

/// The driver of one application.
pub(super) struct ComputerDriver {
    plan: DriverPlan,
    /// Whether the package of the driver is switched on.
    is_on: Box<dyn Fn() -> bool + Send + Sync>,
    shows: Option<ShowsAccess>,
    now: Mutex<Now>,
    /// The drivers and sessions nobody uses any more. It has the turn while a driver starts: that is once the last was
    /// told to end.
    over: Arc<LetGo>,
}

#[derive(Default)]
struct Now {
    granted: HashMap<LaunchIdentity, Redacted<String>>,
    server: Option<LineServer>,
    driver: Option<Arc<Driver>>,
    /// How many drivers were started, by which each has a socket of its own.
    started: u64,
    /// The user may have switched on by now what the driver missed.
    asks_again: bool,
    /// What the user was shown already. It is shown once.
    shown: BTreeSet<ScreenAccess>,
}

/// A driver that runs, with its sessions.
struct Driver {
    process: Mutex<ManagedChild>,
    socket: String,
    since: Instant,
    sessions: Mutex<BTreeMap<String, Session>>,
}

#[derive(Clone)]
struct Session {
    asked: Arc<RpcChild>,
    used: Instant,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One call, as the service in the fence hands it on (`CuaHostCallRequestV1`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Call {
    schema: String,
    token: String,
    op: String,
    #[serde(default, rename = "sessionID")]
    session: Option<String>,
    name: String,
    arguments: Map<String, Value>,
}

/// What it hears back (`CuaHostCallResponseV1`).
enum Heard {
    Done(Value),
    Refused(&'static str, String),
}

impl Heard {
    fn off() -> Self {
        Self::Refused("package_disabled", SWITCHED_OFF.to_owned())
    }

    fn line(self) -> String {
        match self {
            Self::Done(result) => json!({ "ok": true, "result": result }).to_string(),
            Self::Refused(code, message) => json!({ "ok": false, "code": code, "message": message }).to_string(),
        }
    }
}

impl ComputerDriver {
    pub fn new(
        plan: DriverPlan,
        is_on: impl Fn() -> bool + Send + Sync + 'static,
        shows: Option<ShowsAccess>,
    ) -> Arc<Self> {
        Arc::new(Self { plan, is_on: Box::new(is_on), shows, now: Mutex::default(), over: Arc::default() })
    }

    /// Lets the start `identity` of the service call the driver, until it is [taken back](Self::take_back).
    pub fn grant(self: &Arc<Self>, identity: &LaunchIdentity) -> Result<ComputerHostGrant, String> {
        let unavailable = |error: std::io::Error| format!("the host of the computer driver is unavailable: {error}");
        let token = mint_token(&OsSecretSource).map_err(unavailable)?;
        let mut now = lock(&self.now);
        if now.server.is_none() {
            let host = Arc::downgrade(self);
            let answer = move |line: &str, asker: &Asker| {
                host.upgrade().map_or_else(Heard::off, |host: Arc<Self>| host.answer(line, asker)).line()
            };
            now.server = Some(LineServer::start(NAME, answer).map_err(unavailable)?);
        }
        let Some(server) = &now.server else { return Err(String::new()) };
        let grant = ComputerHostGrant::on_socket(server.socket(), &token).map_err(|error| error.to_string())?;
        now.granted.insert(identity.clone(), token);
        Ok(grant)
    }

    /// Takes back what the starts `identities` were granted. Without the last of them the driver is to be told to end,
    /// with what is returned, which takes a moment: it is asked before it is made to.
    #[must_use]
    pub fn take_back<'a>(&self, identities: impl IntoIterator<Item = &'a LaunchIdentity>) -> &Arc<LetGo> {
        let mut now = lock(&self.now);
        for identity in identities {
            now.granted.remove(identity);
        }
        let nobody = now.granted.is_empty();
        if let Some(driver) = now.driver.take_if(|_| nobody) {
            self.over.add(move || driver.end());
        }
        // Its folder goes with it, once nobody holds what a call that is answered needs.
        let server = now.server.take_if(|_| nobody);
        drop(now);
        drop(server);
        &self.over
    }

    fn is_granted(&self, token: &str) -> bool {
        // Each is looked at to its end.
        let is_it = |known: &Redacted<String>| constant_time_eq(known.expose_secret().as_bytes(), token.as_bytes());
        lock(&self.now).granted.values().filter(|known| is_it(known)).count() > 0
    }

    fn offers(&self, tool: &str) -> bool {
        #[derive(Deserialize)]
        struct Offered {
            tools: Vec<Tool>,
        }
        #[derive(Deserialize)]
        struct Tool {
            name: String,
        }
        let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(&self.plan.offered) else { return false };
        serde_json::from_slice::<Offered>(&bytes).is_ok_and(|known| known.tools.iter().any(|known| known.name == tool))
    }

    /// Answers one line of the service.
    fn answer(&self, line: &str, asker: &Asker) -> Heard {
        let refused = |code, message: &str| Heard::Refused(code, message.to_owned());
        let read = serde_json::from_str(line).ok();
        let read = read.filter(|call: &Call| call.schema == SCHEMA && call.op == "call_tool");
        let Some(Call { token, session, name, arguments, .. }) = read else {
            return refused("unauthorized", "invalid request");
        };
        if !self.is_granted(&token) {
            return refused("unauthorized", "invalid computer-use token");
        }
        if !(self.is_on)() {
            return Heard::off();
        }
        if !self.offers(&name) {
            return Heard::Refused("tool_not_allowed", format!("Unknown tool: {name}"));
        }
        let arguments = without_files(Value::Object(arguments));
        let of = session.as_deref().unwrap_or(NO_SESSION);
        let session = match self.session(of) {
            Ok(session) => session,
            Err(_) if !self.is_granted(&token) => return Heard::off(),
            Err(why) => return Heard::Refused("daemon_error", format!("桌面操控服务没能启动:{why}")),
        };
        // Whoever stops the answer ends the call: the service hangs up.
        let goes_on = || !asker.is_gone() && self.is_granted(&token);
        let asked = json!({ "name": name, "arguments": arguments });
        let result = session.asked.call("tools/call", &asked, ANSWERS_WITHIN, &goes_on);
        let Ok(result) = result else {
            self.end_session(of, &session);
            // It may have done part of it, so it is not asked once more.
            return if self.is_granted(&token) { refused("daemon_error", INTERRUPTED) } else { Heard::off() };
        };
        self.judge(&name, result, &session)
    }

    /// Takes what the driver said as it is, unless the user has to let it in first.
    fn judge(&self, tool: &str, result: Value, session: &Session) -> Heard {
        let said = &result["structuredContent"];
        if tool == PERMISSIONS {
            // It asked for just that, and hears it as it is.
            self.show(&missing(said).unwrap_or_default());
        } else {
            let code = said["code"].as_str().or_else(|| said["refusal"]["code"].as_str());
            if let Some(code) = code.filter(|code| NOT_PERMITTED.contains(code)) {
                let lacks = match code {
                    "accessibility_permission_denied" => Some(vec![ScreenAccess::Accessibility]),
                    "screen_recording_permission_denied" => Some(vec![ScreenAccess::Recording]),
                    _ => self.asks_what_is_missing(session),
                };
                // Nothing is missing: it refused for a reason of its own.
                if lacks.as_ref().is_none_or(|lacks| !lacks.is_empty()) {
                    let lacks = lacks.unwrap_or_default();
                    self.show(&lacks);
                    let message = match lacks.first() {
                        Some(ScreenAccess::Accessibility) => NO_ACCESSIBILITY,
                        Some(ScreenAccess::Recording) => NO_RECORDING,
                        None => NOT_ALLOWED,
                    };
                    return Heard::Refused("permission_required", message.to_owned());
                }
            }
        }
        let mut heard = json!({ "content": result["content"].as_array().cloned().unwrap_or_default() });
        if said.is_object() {
            heard["structuredContent"] = said.clone();
        }
        if result["isError"] == true {
            heard["isError"] = json!(true);
        }
        Heard::Done(heard)
    }

    /// Asks the driver what it lacks, without a word to the user. `None` when it does not say.
    fn asks_what_is_missing(&self, session: &Session) -> Option<Vec<ScreenAccess>> {
        let asked = json!({ "name": PERMISSIONS, "arguments": { "prompt": false } });
        let said = session.asked.call("tools/call", &asked, STARTS_WITHIN, &|| true).ok()?;
        missing(&said["structuredContent"])
    }

    /// Shows the user where to switch on what the driver `lacks`, each of them once. The next call finds a driver that
    /// knows what became of it.
    fn show(&self, lacks: &[ScreenAccess]) {
        let new: Vec<_> = {
            let mut now = lock(&self.now);
            now.asks_again |= !lacks.is_empty();
            lacks.iter().filter(|access| now.shown.insert(**access)).copied().collect()
        };
        if let Some(shows) = &self.shows {
            new.into_iter().for_each(|access| shows(access));
        }
    }

    /// The session called `of` with the driver, both started where they do not run.
    fn session(&self, of: &str) -> Result<Session, String> {
        let _turn = self.over.turn();
        let running = {
            let mut now = lock(&self.now);
            let asks_again = now.asks_again;
            let is_over =
                |driver: &mut Arc<Driver>| !driver.runs() || (asks_again && driver.since.elapsed() >= KNOWS_FOR);
            let over = now.driver.take_if(is_over);
            now.asks_again &= over.is_none();
            drop(now);
            if let Some(over) = over {
                self.lets_go(move || over.end());
            }
            lock(&self.now).driver.clone()
        };
        let driver = match running {
            Some(driver) => driver,
            None => self.start()?,
        };
        for session in driver.idle() {
            self.lets_go(move || session.end());
        }
        let known = lock(&driver.sessions).get(of).filter(|session| session.asked.answers()).cloned();
        let asked = match known {
            Some(known) => known.asked,
            None => {
                let spec = self.plan.runs(&["mcp", "--embedded", "--socket", &driver.socket]);
                Arc::new(
                    RpcChild::start(&spec, "codepuppy-computer-use", STARTS_WITHIN).map_err(|why| why.to_string())?,
                )
            }
        };
        let session = Session { asked, used: Instant::now() };
        lock(&driver.sessions).insert(of.to_owned(), session.clone());
        Ok(session)
    }

    /// Starts a driver, whose turn it is.
    fn start(&self) -> Result<Arc<Driver>, String> {
        let gone = || String::from("computer use was turned off while it was starting");
        let socket = {
            let mut now = lock(&self.now);
            now.started += 1;
            let folder = now.server.as_ref().map(|server| server.folder().to_owned()).ok_or_else(gone)?;
            let socket = folder.join(format!("d-{}.sock", now.started));
            socket.into_os_string().into_string().map_err(|_| gone())?
        };
        codepuppy_platform::own_files::make_folder(&self.plan.keeps).map_err(|error| error.to_string())?;
        // The browser of the user is worked as it is, and the driver asks nobody itself.
        let spec = self.plan.runs(&[
            "serve",
            "--socket",
            &socket,
            "--permission-mode",
            "standard",
            "--no-permissions-gate",
            "--grant",
            "existing-profile",
        ]);
        let mut process = ManagedChild::spawn(&spec).map_err(|error| error.to_string())?;
        let_it_talk(&mut process);
        let deadline = Instant::now() + STARTS_WITHIN;
        while !LineServer::is_there(Path::new(&socket)) {
            if !matches!(process.try_status(), Ok(None)) {
                return Err(String::from("cua-driver exited before it was ready"));
            }
            if Instant::now() >= deadline {
                let process = Mutex::new(process);
                self.lets_go(move || lock(&process).stop(ENDS_WITHIN).end_state());
                return Err(String::from("cua-driver did not open its endpoint in time"));
            }
            thread::sleep(Duration::from_millis(50));
        }
        let process = Mutex::new(process);
        let driver = Arc::new(Driver { process, socket, since: Instant::now(), sessions: Mutex::default() });
        let mut now = lock(&self.now);
        if now.granted.is_empty() {
            drop(now);
            self.lets_go(move || driver.end());
            return Err(gone());
        }
        now.driver = Some(Arc::clone(&driver));
        Ok(driver)
    }

    /// Ends `session`, unless another one has its name by now.
    fn end_session(&self, of: &str, session: &Session) {
        if let Some(driver) = lock(&self.now).driver.clone() {
            let mut sessions = lock(&driver.sessions);
            if sessions.get(of).is_some_and(|known| Arc::ptr_eq(&known.asked, &session.asked)) {
                sessions.remove(of);
            }
        }
        let session = session.clone();
        self.lets_go(move || session.end());
    }

    /// Ends what nobody uses any more. What has not ended then is told so again as the last start is taken back.
    fn lets_go(&self, ends: impl Fn() -> EndState + Send + Sync + 'static) {
        let _ = self.over.tell(&self.over.add(ends));
    }
}

impl Session {
    fn end(&self) -> EndState {
        self.asked.stop(ENDS_WITHIN).end_state()
    }
}

impl Driver {
    fn runs(&self) -> bool {
        matches!(lock(&self.process).try_status(), Ok(None))
    }

    /// The sessions nobody used for a while. They are its no more.
    fn idle(&self) -> impl Iterator<Item = Session> {
        let mut sessions = lock(&self.sessions);
        // One that works on an answer is held by whoever waits for it.
        let (idle, kept) = std::mem::take(&mut *sessions)
            .into_iter()
            .partition(|(_, session)| session.used.elapsed() >= KEPT_IDLE && Arc::strong_count(&session.asked) == 1);
        *sessions = kept;
        BTreeMap::into_values(idle)
    }

    fn end(&self) -> EndState {
        // Those that have ended already say so at once.
        let sessions: Vec<_> = lock(&self.sessions).values().cloned().collect();
        let sessions = sessions.iter().map(Session::end).fold(EndState::Ended, EndState::and);
        lock(&self.process).stop(ENDS_WITHIN).end_state().and(sessions)
    }
}

/// What the driver lacks by its own report; `None` when `said` is none.
fn missing(said: &Value) -> Option<Vec<ScreenAccess>> {
    let has = [
        (said["accessibility"].as_bool()?, ScreenAccess::Accessibility),
        (said["screen_recording"].as_bool()?, ScreenAccess::Recording),
    ];
    Some(has.into_iter().filter(|(has, _)| !has).map(|(_, access)| access).collect())
}

/// `value` without any argument that names a file for the driver to write, however deep it lies: the driver is in no
/// fence.
fn without_files(value: Value) -> Value {
    match value {
        Value::Array(values) => values.into_iter().map(without_files).collect(),
        Value::Object(values) => {
            let kept = values.into_iter().filter(|(name, _)| !name.ends_with("_out_file"));
            Value::Object(kept.map(|(name, value)| (name, without_files(value))).collect())
        }
        value => value,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../tests/unit/computer_driver.rs"]
mod tests;
