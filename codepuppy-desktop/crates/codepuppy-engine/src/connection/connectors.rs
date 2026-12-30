//! The connectors (MCP servers) an engine runs, and the sign-ins with their services.
//!
//! The engine is the one that runs them, so whether one answers is asked of it. A sign-in is the
//! engine's as well: it finds the authorization server, registers, listens for the callback and keeps
//! the token, for the server's name and address. This side starts an attempt, shows its page and asks
//! how it ended (`packages/ui-mac/src/renderer/services/engine-mcp-signin.ts` does the same).

use std::collections::BTreeMap;
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::CanonicalDirectory;
use serde::Serialize;
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{EngineReadError, at, find_in_folder, read, read_list};
use crate::client::{EngineRequest, EngineResponse};
use crate::connector_runtime::ConnectorQuestion;
use crate::session_shapes::text;

/// What the engine takes for the wish that a sign-in registers with the service anew (`register` of
/// `packages/core/src/mcp/index.ts`).
const ANEW: &str = "codepuppy.anew";
/// How long the engine may take to store what the user finished as they gave it up.
const STORED_WITHIN: Duration = Duration::from_secs(10);
const STORED_POLL: Duration = Duration::from_millis(50);
/// How long the engine may take to say what it knows already.
const SAID_WITHIN: Duration = Duration::from_secs(5);

/// Where one connector of an engine stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorState {
    Connected,
    Pending,
    Disabled,
    Failed,
    NeedsAuth,
}

/// A connector as an engine lists it for one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConnector {
    pub state: ConnectorState,
    name: String,
    /// The folder as the engine names it; `None` for the engine's own.
    folder: Option<String>,
    /// What a sign-in with its service is started on.
    integration: Option<String>,
    /// What the engine says about it when it is not connected, as it says it.
    why: Option<String>,
}

/// How long the parts of a connection with a connector may take; the engine's own limits where nothing is said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ConnectorTimeouts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<u64>,
}

impl ConnectorTimeouts {
    fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// A connector that is a process on the engine's computer, ready to be started (`Mcp.LocalConfig` of
/// `packages/schema/src/mcp.ts`).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct LocalConnector {
    pub command: Vec<String>,
    #[serde(rename = "cwd", skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub environment: BTreeMap<String, String>,
    #[serde(rename = "timeout", skip_serializing_if = "ConnectorTimeouts::is_unset")]
    pub timeouts: ConnectorTimeouts,
}

impl std::fmt::Debug for LocalConnector {
    /// Not what it is started with: a credential may be in any of it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalConnector").field("arguments", &self.command.len()).finish_non_exhaustive()
    }
}

/// A sign-in the user has not finished yet. It lives in the folder that started it.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectorSignIn {
    /// The page the user signs in on.
    pub page: String,
    /// Whether the address the browser ended at [can be handed in](EngineConnectionHandle::hand_in_page).
    pub takes_page: bool,
    /// The engine kept a sign-in with the service as this one began, whose place it takes.
    replaces: bool,
    integration: String,
    attempt: String,
    folder: Option<String>,
}

impl std::fmt::Debug for ConnectorSignIn {
    /// Not the page: its address carries the state and the challenge of the attempt.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectorSignIn").field("integration", &self.integration).finish_non_exhaustive()
    }
}

/// How far a sign-in is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInState {
    Pending,
    Complete,
    /// The service refused it, with what the engine says about that.
    Failed(String),
    /// Nobody finished it in time.
    Expired,
}

/// Why a sign-in did not begin, or did not take what was handed in.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SignInRefusal {
    #[error(transparent)]
    Read(#[from] EngineReadError),
    /// What the engine says about that.
    #[error("the engine refused it")]
    Said(String),
}

impl EngineConnector {
    /// Whether the engine can sign in with its service.
    pub const fn signs_in(&self) -> bool {
        self.integration.is_some()
    }

    /// What the engine says about it when it is not connected. A code stands before the words where the engine
    /// knows what it was (`packages/schema/src/codepuppy-net-failure.ts`).
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }
}

/// What the engine says to what it was asked about a sign-in and did not do.
fn refused(answer: &EngineResponse) -> SignInRefusal {
    let said = answer.json::<Value>();
    SignInRefusal::Said(said.as_ref().and_then(|said| text(said, "message")).unwrap_or_default().to_owned())
}

/// The sign-ins the engine keeps for the service it says this `integration` of, by their ids. `usable` leaves those out it
/// says something is wrong with.
fn sign_ins_in(integration: &Value, usable: bool) -> Result<Vec<String>, EngineReadError> {
    let held = integration.get("connections").and_then(Value::as_array).ok_or(EngineReadError::Malformed)?;
    let is_sign_in = |held: &&Value| {
        text(held, "type") == Some("credential")
            && text(held, "method") == Some("oauth")
            && !(usable && held.get("status").is_some_and(|status| !status.is_null()))
    };
    Ok(held.iter().filter(is_sign_in).filter_map(|held| text(held, "id").map(str::to_owned)).collect())
}

fn listed(name: &str, folder: Option<&str>, answer: &Value) -> Result<Option<EngineConnector>, EngineReadError> {
    let found = servers(answer)?.iter().find(|server| text(server, "name") == Some(name));
    found.map(|server| connector_of(name, folder, server)).transpose()
}

fn servers(answer: &Value) -> Result<&Vec<Value>, EngineReadError> {
    answer.get("data").and_then(Value::as_array).ok_or(EngineReadError::Malformed)
}

fn connector_of(name: &str, folder: Option<&str>, server: &Value) -> Result<EngineConnector, EngineReadError> {
    let state = match server.get("status").and_then(|status| text(status, "status")) {
        Some("connected") => ConnectorState::Connected,
        Some("pending") => ConnectorState::Pending,
        Some("disabled") => ConnectorState::Disabled,
        Some("failed") => ConnectorState::Failed,
        Some("needs_auth") => ConnectorState::NeedsAuth,
        _ => return Err(EngineReadError::Malformed),
    };
    let integration = text(server, "integrationID").map(str::to_owned);
    let why = server.get("status").and_then(|status| text(status, "error")).map(str::to_owned);
    Ok(EngineConnector { state, name: name.to_owned(), folder: folder.map(str::to_owned), integration, why })
}

impl EngineConnectionHandle {
    /// The folders the engine has open, as it names them, and after them the one it works in when no
    /// folder is named. Asking about any other would open it with everything it runs.
    fn open_folders(&self) -> Result<Vec<Option<String>>, EngineReadError> {
        let listed = read(self, &EngineRequest::get(&["api", "debug", "location"]))?;
        let listed = listed.as_array().ok_or(EngineReadError::Malformed)?;
        let mut folders: Vec<_> =
            listed.iter().filter_map(|location| Some(Some(text(location, "directory")?.to_owned()))).collect();
        let own = self.default_directory().and_then(|own| self.directories().to_engine(own).ok());
        if !folders.contains(&own) {
            folders.push(own);
        }
        Ok(folders)
    }

    /// The connector called `name` in `directory`, or in whichever folder of this engine has it. A
    /// folder a package does not apply in may still list its connector, switched off; that one
    /// answers only when no other does, and none does while a folder that may have it is still opening.
    pub fn connector(
        &self,
        name: &str,
        directory: Option<&CanonicalDirectory>,
    ) -> Result<Option<EngineConnector>, EngineReadError> {
        let folders = match directory {
            Some(directory) => {
                vec![Some(self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?)]
            }
            None => self.open_folders()?,
        };
        let mut placeholder = Ok(None);
        for folder in &folders {
            let folder = folder.as_deref();
            let connectors = EngineRequest::get(&["api", "mcp"]);
            match find_in_folder(self, connectors, folder, |answer| listed(name, folder, &answer)) {
                Ok(Some(found)) if found.integration.is_none() && found.state == ConnectorState::Disabled => {
                    placeholder = placeholder.map(|before| before.or(Some(found)));
                }
                Ok(None) => {}
                Err(EngineReadError::Opening) => placeholder = Err(EngineReadError::Opening),
                found => return found,
            }
        }
        placeholder
    }

    /// `connector` as the engine lists it by now, in the folder it was found in.
    pub fn look_again(&self, connector: &EngineConnector) -> Result<Option<EngineConnector>, EngineReadError> {
        let folder = connector.folder.as_deref();
        let connectors = EngineRequest::get(&["api", "mcp"]);
        find_in_folder(self, connectors, folder, |answer| listed(&connector.name, folder, &answer))
    }

    /// The connectors the engine lists in `directory` now, by name. One it is still opening may not list them yet.
    pub fn connectors(
        &self,
        directory: &CanonicalDirectory,
    ) -> Result<BTreeMap<String, EngineConnector>, EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let answer = read(self, &at(EngineRequest::get(&["api", "mcp"]), Some(&folder)))?;
        let named = servers(&answer)?.iter().filter_map(|server| Some((text(server, "name")?, server)));
        named.map(|(name, server)| Ok((name.to_owned(), connector_of(name, Some(&folder), server)?))).collect()
    }

    /// Has the engine take the remote connector `name` at `url` as it runs, and connect it. It lasts
    /// until the engine ends or reads its packages again.
    pub fn add_remote_connector(
        &self,
        name: &str,
        url: &str,
        directory: Option<&CanonicalDirectory>,
    ) -> Result<(), EngineReadError> {
        let folder = directory.or_else(|| self.default_directory());
        let folder = folder.map(|folder| self.directories().to_engine(folder)).transpose();
        let folder = folder.map_err(|_| EngineReadError::Refused)?;
        let config = json!({ "config": { "type": "remote", "url": url } });
        let request = EngineRequest::put(&["api", "experimental", "mcp", name], &config);
        self.done(&at(request, folder.as_deref()))
    }

    /// Has the engine run nothing in `directory` for what it was told of `name`, for which `nowhere` stands from now on.
    /// What its configuration has under that name it runs as before.
    pub fn leave_connector(
        &self,
        name: &str,
        nowhere: &str,
        directory: &CanonicalDirectory,
    ) -> Result<(), EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let config = json!({ "config": { "type": "remote", "url": nowhere, "disabled": true } });
        self.done(&at(EngineRequest::put(&["api", "experimental", "mcp", name], &config), Some(&folder)))
    }

    /// Has the engine reach the remote `connector` at `url` from now on.
    pub fn point_connector(&self, connector: &EngineConnector, url: &str) -> Result<(), EngineReadError> {
        let config = json!({ "config": { "type": "remote", "url": url } });
        let path = ["api", "experimental", "mcp", &connector.name];
        self.done(&at(EngineRequest::put(&path, &config), connector.folder.as_deref()))
    }

    /// The folders the engine has open, as this host names them. One it cannot name is none of its own.
    pub fn folders(&self) -> Result<Vec<CanonicalDirectory>, EngineReadError> {
        let listed = read(self, &EngineRequest::get(&["api", "debug", "location"]))?;
        let listed = listed.as_array().ok_or(EngineReadError::Malformed)?.iter();
        Ok(listed.filter_map(|location| self.directories().to_host(text(location, "directory")?).ok()).collect())
    }

    /// Has the engine run `connector` under `name` in `directory` as it runs: it starts it as it does those
    /// of its own settings. The same one again changes nothing, another one takes its place. It lasts until
    /// the engine closes that folder.
    pub fn add_local_connector(
        &self,
        name: &str,
        connector: &LocalConnector,
        directory: &CanonicalDirectory,
    ) -> Result<(), EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let mut config = serde_json::to_value(connector).map_err(|_| EngineReadError::Malformed)?;
        config["type"] = json!("local");
        config["disabled"] = json!(false);
        let path = ["api", "experimental", "mcp", name];
        self.done(&at(EngineRequest::put(&path, &json!({ "config": config })), Some(&folder)))
    }

    /// Has the engine forget `connector`, with what it was added with.
    pub fn remove_connector(&self, connector: &EngineConnector) -> Result<(), EngineReadError> {
        let path = ["api", "experimental", "mcp", &connector.name];
        self.done(&at(EngineRequest::delete(&path), connector.folder.as_deref()))
    }

    /// Has the engine connect `connector` now. How that ends is in its state afterwards.
    pub fn connect_connector(&self, connector: &EngineConnector) -> Result<(), EngineReadError> {
        self.has("connect", connector)
    }

    /// Has the engine do what it calls `verb` with `connector`.
    fn has(&self, verb: &str, connector: &EngineConnector) -> Result<(), EngineReadError> {
        let path = ["api", "experimental", "mcp", &connector.name, verb];
        self.done(&at(EngineRequest::post(&path, &json!({})), connector.folder.as_deref()))
    }

    /// Has the engine end the transport of `connector`, which stays switched off until it is connected
    /// again. An engine takes this for a [sign-out](Self::sign_out) where there is a service to sign in with, so
    /// `Refused` for one that [signs in](EngineConnector::signs_in).
    pub fn disconnect_connector(&self, connector: &EngineConnector) -> Result<(), EngineReadError> {
        if connector.signs_in() { Err(EngineReadError::Refused) } else { self.has("disconnect", connector) }
    }

    /// What the engine knows about signing in with the service of `connector`. `Refused` when there is none to
    /// sign in to.
    fn integration(&self, connector: &EngineConnector) -> Result<(String, Value), EngineReadError> {
        let id = connector.integration.clone().ok_or(EngineReadError::Refused)?;
        let request = at(EngineRequest::get(&["api", "integration", &id]), connector.folder.as_deref());
        let integration = read(self, &request)?.get_mut("data").map(Value::take);
        Ok((id, integration.ok_or(EngineReadError::Malformed)?))
    }

    /// The sign-ins the engine keeps for the service of `connector`, by their ids. `usable` leaves those out it
    /// says something is wrong with.
    fn sign_ins_of(&self, connector: &EngineConnector, usable: bool) -> Result<Vec<String>, EngineReadError> {
        let (_, integration) = self.integration(connector)?;
        sign_ins_in(&integration, usable)
    }

    /// Whether the engine is signed in with the service of `connector`.
    pub fn is_signed_in(&self, connector: &EngineConnector) -> Result<bool, EngineReadError> {
        self.sign_ins_of(connector, true).map(|held| !held.is_empty())
    }

    /// Has the engine sign out of the service of `connector`: it ends what it runs of it, has the service take back what
    /// it gave, and forgets that. The connector asks for a sign-in afterwards, in every folder. `Refused` when something
    /// of the sign-in is still there. Nothing of another service goes. Returns whether the service confirmed that it took
    /// everything back.
    pub fn sign_out(&self, connector: &EngineConnector) -> Result<bool, EngineReadError> {
        self.has("disconnect", connector)?;
        let is_confirmed = self.is_taken_back(connector);
        // That was the one in use. An older one would take its place, and no service is told of it.
        let older = self.sign_ins_of(connector, false)?;
        for held in &older {
            self.done(&EngineRequest::delete(&["api", "credential", held])).ok();
        }
        let is_left = !self.sign_ins_of(connector, false)?.is_empty();
        // In that folder it is switched off now, which nobody asked for. Whether its service answers changes nothing.
        self.connect_connector(connector).ok();
        if is_left { Err(EngineReadError::Refused) } else { Ok(is_confirmed && older.is_empty()) }
    }

    /// Whether the service of `connector` confirmed that it took back what the engine just signed out of, or put another
    /// sign-in in the place of. An engine that does not say so says that nobody knows.
    fn is_taken_back(&self, connector: &EngineConnector) -> bool {
        let own = || self.directories().to_engine(self.default_directory()?).ok();
        let Some(directory) = connector.folder.clone().or_else(own) else { return false };
        let question = ConnectorQuestion::IsTakenBack { directory, server: connector.name.clone() };
        let said = self.ask_connectors(&question).ok().and_then(|asked| asked.wait(SAID_WITHIN));
        matches!(said, Some(Ok(said)) if said.read_as() == Some(true))
    }

    /// Whether the service of `connector` confirmed that it took back what `sign_in`, which the user finished, took the
    /// place of. So it is where there was nothing before.
    pub fn took_back_before(&self, connector: &EngineConnector, sign_in: &ConnectorSignIn) -> bool {
        !sign_in.replaces || self.is_taken_back(connector)
    }

    /// Starts a sign-in with the service of `connector`. `anew` has the engine register there as a new client, for another
    /// account or where the service refuses the one it knows. What is signed in stays until the new sign-in is complete.
    pub fn start_sign_in(&self, connector: &EngineConnector, anew: bool) -> Result<ConnectorSignIn, SignInRefusal> {
        let folder = connector.folder.as_deref();
        let (id, integration) = self.integration(connector)?;
        let replaces = sign_ins_in(&integration, false).map_or(true, |held| !held.is_empty());
        let methods = integration.get("methods").and_then(Value::as_array);
        let methods = methods.ok_or(EngineReadError::Malformed)?;
        let method = methods.iter().find(|method| text(method, "type") == Some("oauth"));
        let method = method.and_then(|method| text(method, "id")).ok_or(EngineReadError::Refused)?;
        let path = ["api", "integration", &id, "connect", "oauth"];
        let mut wish = json!({ "methodID": method });
        if anew {
            wish["answer"] = json!({ ANEW: true });
        }
        let request = at(EngineRequest::post(&path, &wish), folder);
        let answer = self.send(&request).map_err(EngineReadError::Unavailable)?;
        if !answer.is_success() {
            return Err(refused(&answer));
        }
        let started = answer.json::<Value>().ok_or(EngineReadError::Malformed)?;
        let started = started.get("data").ok_or(EngineReadError::Malformed)?;
        let told = |field: &str| text(started, field).map(str::to_owned);
        let (Some(attempt), Some(page)) = (told("attemptID"), told("url")) else {
            return Err(EngineReadError::Malformed.into());
        };
        let takes_page = started.get("paste").and_then(Value::as_bool).unwrap_or_default();
        Ok(ConnectorSignIn { page, takes_page, replaces, integration: id, attempt, folder: connector.folder.clone() })
    }

    /// Hands in the address the browser ended `sign_in` at, for one that did not find its way back. How the
    /// sign-in ends is in its [state](Self::sign_in_state): one it does not take leaves that as it is.
    pub fn hand_in_page(&self, sign_in: &ConnectorSignIn, address: &str) -> Result<(), SignInRefusal> {
        let path = ["api", "integration", &sign_in.integration, "connect", "oauth", &sign_in.attempt, "complete"];
        let request = at(EngineRequest::post(&path, &json!({ "code": address })), sign_in.folder.as_deref());
        let answer = self.send(&request).map_err(EngineReadError::Unavailable)?;
        if answer.is_success() { Ok(()) } else { Err(refused(&answer)) }
    }

    pub fn sign_in_state(&self, sign_in: &ConnectorSignIn) -> Result<SignInState, EngineReadError> {
        let answer = read(self, &sign_in.request(EngineRequest::get))?;
        let why = || answer.pointer("/data/message").and_then(Value::as_str).unwrap_or_default().to_owned();
        match answer.get("data").and_then(|status| text(status, "status")) {
            Some("pending") => Ok(SignInState::Pending),
            Some("complete") => Ok(SignInState::Complete),
            Some("failed") => Ok(SignInState::Failed(why())),
            Some("expired") => Ok(SignInState::Expired),
            _ => Err(EngineReadError::Malformed),
        }
    }

    /// Gives a sign-in up: the engine stops listening for its callback, and what was signed in before stays. Returns
    /// whether the user had finished it by then, which the engine does not take back: nothing of it is stored after this.
    pub fn give_up_sign_in(&self, sign_in: &ConnectorSignIn) -> Result<bool, EngineReadError> {
        self.done(&sign_in.request(EngineRequest::delete))?;
        let until = Instant::now() + STORED_WITHIN;
        loop {
            match self.sign_in_state(sign_in) {
                Ok(SignInState::Pending) if Instant::now() < until => thread::sleep(STORED_POLL),
                Ok(state) => return Ok(state == SignInState::Complete),
                // The engine knows of none it gave up.
                Err(EngineReadError::Refused) => return Ok(false),
                Err(error) => return Err(error),
            }
        }
    }

    /// Has the engine remove every sign-in it keeps, whichever folder it was made in. Whether none is left, as
    /// the engine says afterwards.
    pub fn forget_sign_ins(&self) -> Result<bool, EngineReadError> {
        for kept in self.sign_ins()? {
            // One that stays is seen below, and the others go all the same.
            self.done(&EngineRequest::delete(&["api", "credential", &kept])).ok();
        }
        Ok(self.sign_ins()?.is_empty())
    }

    /// The sign-ins the engine keeps, by their ids alone: what they hold comes with them and is dropped here.
    fn sign_ins(&self) -> Result<Vec<String>, EngineReadError> {
        let kept = read_list(self, &EngineRequest::get(&["api", "credential"]))?;
        kept.iter().map(|kept| text(kept, "id").map(str::to_owned).ok_or(EngineReadError::Malformed)).collect()
    }

    /// Sends `request` once; its answer has nothing to say but that it was done.
    pub(super) fn done(&self, request: &EngineRequest) -> Result<(), EngineReadError> {
        let answer = self.send(request).map_err(EngineReadError::Unavailable)?;
        if answer.is_success() { Ok(()) } else { Err(EngineReadError::Refused) }
    }
}

impl ConnectorSignIn {
    fn request(&self, verb: impl Fn(&[&str]) -> EngineRequest) -> EngineRequest {
        let path = ["api", "integration", &self.integration, "connect", "oauth", &self.attempt];
        at(verb(&path), self.folder.as_deref())
    }
}
