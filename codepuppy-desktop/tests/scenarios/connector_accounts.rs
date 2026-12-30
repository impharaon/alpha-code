//! Scenario (`customization.sign-in-dialog`, `customization.connector-account`, `customization.own-connector-sign-in`,
//! `chat.connector-sign-in`): a connector whose service wants a sign-in, behind the engine of this repository. What the
//! user is shown and can press in the dialog, on the page of the connector and on a step of a chat, what the service is
//! asked for by whom, and that no key of it stands on a page, in a log or in a file beside the one the engine keeps its
//! keys in.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/asking.rs"]
mod asking;
#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/stand_in.rs"]
mod stand_in;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use asking::*;
use candidate::{ENGINE_PATIENCE, Machine};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_desktop::{Place, Surface, WindowShell};
use codepuppy_ui::Message;
use codepuppy_ui::components::{DirectoryRow, SettingRow, StepDetail, TextField, TurnStep, open_key};
use codepuppy_ui::host::{Key, KeyEvent, Mods, Runtime};
use entrypoints::*;
use feature_customization::sign_in::{SIGN_IN, SIGN_IN_ADDRESS};
use feature_customization::{Written, written_key};
use serde_json::{Value, json};
use stand_in::unfolds;
use support::*;

/// The connector, by the only name it has here.
const NAME: &str = "notes";
/// So begins every key its service gives.
const KEY: &str = "FAKE-notes-key-";

/// What the service did and takes now.
#[derive(Default)]
struct Service {
    /// Who registered, by the name they gave.
    clients: Vec<String>,
    /// How often it gave a key to somebody who signed in.
    given: usize,
    /// The keys it takes: that of a call, and the one for the next.
    takes: Vec<String>,
    /// The keys it was given back.
    taken_back: Vec<String>,
    /// It takes none back now.
    keeps: bool,
    /// The key of every call of its tool.
    calls: Vec<String>,
    /// The team each of them named in a header.
    teams: Vec<String>,
}

/// A service that lets in who signed in with it (the one of
/// `packages/ui-mac/src/main/package-mcp-oauth.engine.cases.ts`, which takes keys back besides).
struct Notes(Arc<Mutex<Service>>);

/// What `form`, written like the part of an address behind its `?`, has as `name`.
fn field(form: &str, name: &str) -> String {
    let value = form.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
    let mut bytes = value.unwrap_or_else(|| panic!("no {name} in {form}")).bytes();
    let mut plain = Vec::new();
    while let Some(byte) = bytes.next() {
        plain.push(match byte {
            b'%' => {
                let digits = [bytes.next().unwrap(), bytes.next().unwrap()];
                u8::from_str_radix(std::str::from_utf8(&digits).unwrap(), 16).unwrap()
            }
            b'+' => b' ',
            byte => byte,
        });
    }
    String::from_utf8(plain).unwrap()
}

impl Service {
    /// What it says to `asked`, if that is something of its own.
    fn answer(&mut self, asked: &Asked) -> Option<Reply> {
        let origin = format!("http://{}", asked.headers["host"]);
        let form = String::from_utf8_lossy(&asked.bytes);
        Some(match asked.line.as_str() {
            line if line.starts_with("GET /.well-known/oauth-protected-resource") => {
                let how = json!(["header"]);
                Reply::Json(
                    200,
                    json!({ "resource": format!("{origin}/{NAME}/mcp"), "authorization_servers": [origin], "bearer_methods_supported": how }),
                )
            }
            line if line.starts_with("GET /.well-known/oauth-authorization-server") => {
                let at = |name: &str| format!("{origin}/{NAME}/{name}");
                Reply::Json(
                    200,
                    json!({
                        "issuer": origin, "authorization_endpoint": at("authorize"), "token_endpoint": at("token"),
                        "registration_endpoint": at("register"), "revocation_endpoint": at("revoke"),
                        "response_types_supported": ["code"], "code_challenge_methods_supported": ["S256"],
                        "grant_types_supported": ["authorization_code", "refresh_token"],
                        "token_endpoint_auth_methods_supported": ["none"],
                        "revocation_endpoint_auth_methods_supported": ["none"],
                    }),
                )
            }
            "POST /notes/register" => {
                self.clients.push(asked.body["client_name"].as_str().unwrap().to_owned());
                let mut client = asked.body.clone();
                client["client_id"] = json!(format!("client-{}", self.clients.len()));
                client["token_endpoint_auth_method"] = json!("none");
                Reply::Json(201, client)
            }
            // The engine looks whether there is a page for the client before the browser opens it.
            "GET /notes/authorize" => Reply::Raw(200, Vec::new(), b"Who are you?".to_vec()),
            "POST /notes/token" if field(&form, "grant_type") == "authorization_code" => {
                self.given += 1;
                let [key, next] = ["call", "next"].map(|kind| format!("{KEY}{kind}-{}", self.given));
                self.takes.extend([key.clone(), next.clone()]);
                Reply::Json(
                    200,
                    json!({ "access_token": key, "refresh_token": next, "token_type": "Bearer", "expires_in": 3600 }),
                )
            }
            "POST /notes/token" => Reply::Json(400, json!({ "error": "invalid_grant" })),
            "POST /notes/revoke" if self.keeps => Reply::Json(503, json!({ "error": "temporarily_unavailable" })),
            "POST /notes/revoke" => {
                let key = field(&form, "token");
                self.takes.retain(|taken| *taken != key);
                self.taken_back.push(key);
                Reply::Json(200, Value::Null)
            }
            line if line.ends_with(" /notes/mcp") => match &asked.bearer {
                Some(key) if self.takes.contains(key) => self.speaks(asked, key),
                _ => {
                    let from = format!("{origin}/.well-known/oauth-protected-resource/{NAME}/mcp");
                    let from = format!("Bearer resource_metadata=\"{from}\"");
                    Reply::Raw(401, vec![("WWW-Authenticate", from)], Vec::new())
                }
            },
            _ => return None,
        })
    }

    /// The protocol of a connector with one tool.
    fn speaks(&mut self, asked: &Asked, key: &str) -> Reply {
        if !asked.line.starts_with("POST") {
            return Reply::Json(405, Value::Null);
        }
        let Some(id) = asked.body.get("id") else { return Reply::Json(202, Value::Null) };
        let says = |name: &str, value: Value| {
            let kind = vec![("Content-Type", String::from("application/json"))];
            Reply::Raw(200, kind, json!({ "jsonrpc": "2.0", "id": id, name: value }).to_string().into_bytes())
        };
        match asked.body["method"].as_str().unwrap() {
            "initialize" => {
                let version = &asked.body["params"]["protocolVersion"];
                let server = json!({ "name": NAME, "version": "1.0.0" });
                says(
                    "result",
                    json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": server }),
                )
            }
            "tools/list" => {
                let takes = json!({ "type": "object", "properties": {} });
                says(
                    "result",
                    json!({ "tools": [{ "name": "add", "description": "Adds a note.", "inputSchema": takes }] }),
                )
            }
            "tools/call" => {
                self.calls.push(key.to_owned());
                self.teams.push(asked.headers.get("x-team").cloned().unwrap_or_default());
                says("result", json!({ "content": [{ "type": "text", "text": "it is noted" }] }))
            }
            "ping" => says("result", json!({})),
            method => says("error", json!({ "code": -32601, "message": format!("Method not found: {method}") })),
        }
    }
}

impl Notes {
    /// It runs on `machine`, at this address.
    fn serves(machine: &Machine) -> (Self, String) {
        let service = Arc::<Mutex<Service>>::default();
        let answers = Arc::clone(&service);
        machine.gateway.serves_beside(move |asked| answers.lock().unwrap().answer(asked));
        (Self(service), format!("{}/{NAME}/mcp", machine.gateway.origin()))
    }

    /// The user of `run` has it from a file of another program, and is on its page.
    fn joins(run: &mut Run<'_>) -> Self {
        let (notes, address) = Self::serves(run.machine);
        let file = run.machine.world.root.path.join("servers.json");
        let connector = json!({ "type": "http", "url": address });
        write(&file, json!({ "mcpServers": { NAME: connector } }).to_string().as_bytes());
        go(&mut run.chat, Surface::Customization);
        press(&mut run.chat, "app/customize-connectors");
        import_from(&mut run.chat, file.to_str().unwrap());
        press(&mut run.chat, "customization/consent:allow");
        shows_it(run);
        notes
    }

    fn did(&self) -> MutexGuard<'_, Service> {
        self.0.lock().unwrap()
    }
}

/// Shows the page of the connector.
fn shows_it(run: &mut Run<'_>) {
    go(&mut run.chat, Surface::Customization);
    press(&mut run.chat, "app/customize-connectors");
    let card = cards(&run.chat, INSTALLED).into_iter().next().expect("it is installed").0;
    press(&mut run.chat, &open_key(&card));
}

/// The first thing on the page whose key ends like this.
fn ending(rt: &Runtime<WindowShell>, end: &str) -> Option<String> {
    rt.elements().into_iter().filter_map(|info| info.key).map(|key| key.to_string()).find(|key| key.ends_with(end))
}

/// The same as soon as it is there.
#[track_caller]
fn comes(run: &mut Run<'_>, end: &str) -> String {
    until_within(&mut run.chat, ENGINE_PATIENCE, end, |rt| ending(rt, end).is_some());
    ending(&run.chat, end).unwrap()
}

/// Presses `key`, and returns the page the browser of the user opens for it.
#[track_caller]
fn page_after(run: &mut Run<'_>, press: impl FnOnce(&mut Runtime<WindowShell>)) -> String {
    let browser = &run.machine.world.browser;
    let before = browser.opened().len();
    press(&mut run.chat);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the page of the service", |_| browser.opened().len() > before);
    browser.opened().pop().unwrap()
}

/// Where the browser goes once the user agreed on `page`.
fn agreed(page: &str) -> String {
    let query = page.split_once('?').unwrap().1;
    format!("{}?code=agreed&state={}", field(query, "redirect_uri"), field(query, "state"))
}

/// The browser goes to `address`. The number it is answered with; nothing where nobody is.
fn goes_to(address: &str) -> Option<u16> {
    let (host, path) = address.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).ok()?;
    write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").ok()?;
    let mut said = String::new();
    stream.read_to_string(&mut said).ok()?;
    said.split_whitespace().nth(1)?.parse().ok()
}

const CANCEL: &str = "customization/sign-in:cancel";
const NOT_BACK: &str = "customization/sign-in:not-back:fold";
const HAND_IN: &str = "customization/sign-in:hand-in";

/// The user copies `address` out of the browser into the dialog.
fn hands_in(rt: &mut Runtime<WindowShell>, address: &str) {
    if element(rt, SIGN_IN_ADDRESS).is_none() {
        press_only(rt, NOT_BACK);
    }
    press_only(rt, SIGN_IN_ADDRESS);
    for key in [
        KeyEvent { key: Key::Text("a".into()), mods: Mods::CMD },
        KeyEvent { key: Key::Text(address.into()), mods: Mods::NONE },
    ] {
        rt.key(key);
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(0.0);
    press_only(rt, HAND_IN);
}

fn is_open(rt: &Runtime<WindowShell>) -> bool {
    element(rt, SIGN_IN).is_some()
}

/// The files below `place` that hold a key of the service, by their names.
fn files_with_a_key(place: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(place).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            found.extend(files_with_a_key(&path));
        } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(KEY.len()).any(|part| part == KEY.as_bytes())) {
            found.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    found
}

/// No key of the service is on the screen, or in a file beside the one the engine keeps its keys in.
#[track_caller]
fn keeps_the_keys(run: &Run<'_>) {
    let words = run.chat.elements().into_iter().filter_map(|info| info.text).collect::<String>();
    assert!(!words.contains(KEY));
    let mut found = files_with_a_key(&run.machine.world.root.path);
    found.retain(|name| !name.starts_with("opencode") || !name.contains(".db"));
    assert_eq!(found, Vec::<String>::new());
}

/// The model of `run` has the connector add a note as the call `name`. What it is told of that.
fn adds(run: &mut Run<'_>, name: &str) -> String {
    let call = ("execute", json!({ "code": format!("return await tools.{NAME}.add({{}})") }));
    go(&mut run.chat, Surface::Conversation);
    run.uses(name, &call, &["allow-once"]).1
}

/// The user gives a sign-in up, hands in the address of another one and then the right one. They take another account,
/// which they first think better of, and leave the connector in the end.
#[test]
fn a_user_signs_in_to_a_connector_takes_another_account_there_and_leaves_it() {
    let machine = machine("connector-account");
    let mut run = Run::start(&machine);
    let notes = Notes::joins(&mut run);

    // A page the user left open belongs to nothing any more.
    let sign_in = comes(&mut run, ":authorize");
    let given_up = page_after(&mut run, |rt| press_only(rt, &sign_in));
    assert!(is_open(&run.chat));
    press(&mut run.chat, CANCEL);
    assert!(!is_open(&run.chat));
    let late = goes_to(&agreed(&given_up));
    assert!(late.is_none_or(|status| status >= 400), "{late:?}");
    assert_eq!(notes.did().given, 0, "nobody asked for a key with it");

    let page = page_after(&mut run, |rt| press_only(rt, &sign_in));
    assert_ne!(field(&page, "state"), field(&given_up, "state"));
    hands_in(&mut run.chat, &agreed(&given_up));
    until_within(&mut run.chat, ENGINE_PATIENCE, "a word that it is another one", |rt| {
        let shown = host_of(rt).place(id_of(rt), Place::Dialog);
        let error = shown.and_then(|dialog| dialog.component::<TextField>(SIGN_IN_ADDRESS)?.error.clone());
        error == Some(Message::SignInAddressOfAnother.into())
    });
    assert_eq!(notes.did().given, 0);
    hands_in(&mut run.chat, &agreed(&page));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
    let menu = comes(&mut run, ":account");
    assert!(adds(&mut run, "first").contains("it is noted"));
    assert_eq!(notes.did().calls, [format!("{KEY}call-1")]);

    // Another account. The one there is stays for as long as the next one is not complete.
    shows_it(&mut run);
    let second = page_after(&mut run, |rt| choose_only(rt, &menu, Message::ConnectorAccountChange));
    let client = |page: &str| field(page, "client_id");
    assert_ne!(client(&second), client(&page), "a service lets a client it knows in with the account it knows");
    press(&mut run.chat, CANCEL);
    assert!(adds(&mut run, "still").contains("it is noted"));
    shows_it(&mut run);
    let third = page_after(&mut run, |rt| choose_only(rt, &menu, Message::ConnectorAccountChange));
    assert_eq!(goes_to(&agreed(&third)), Some(200));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
    assert!(adds(&mut run, "other").contains("it is noted"));
    let [one, two] = [1, 2].map(|number| format!("{KEY}call-{number}"));
    assert_eq!(notes.did().calls, [one.clone(), one, two]);
    assert_eq!(notes.did().clients, ["Code Puppy"; 4], "nothing is left of the two that were given up");

    // The user leaves it: the service gets back what it gave, and the connector asks for it from then on.
    shows_it(&mut run);
    choose_in(&mut run.chat, &menu, Message::AccountSignOut);
    comes(&mut run, ":authorize");
    assert!(ending(&run.chat, ":account").is_none());
    assert!(notes.did().taken_back.iter().any(|key| key.ends_with("-2")), "{:?}", notes.did().taken_back);
    let row = menu.strip_suffix(":account").unwrap();
    let says = |run: &Run<'_>| {
        let page = host_of(&run.chat).page(id_of(&run.chat)).unwrap();
        page.component::<SettingRow>(row).unwrap().description.as_ref().map(words_of)
    };
    let purpose = says(&run);
    assert!(!adds(&mut run, "gone").contains("it is noted"));
    assert_eq!(notes.did().calls.len(), 3);

    // The service does not answer as they leave it once more: nothing of the key is left here all the same, and the row
    // says that the service did not confirm it, until they are signed in again.
    let signs_in = |run: &mut Run<'_>| {
        shows_it(run);
        let sign_in = comes(run, ":authorize");
        let page = page_after(run, |rt| press_only(rt, &sign_in));
        assert_eq!(goes_to(&agreed(&page)), Some(200));
        until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
        comes(run, ":account");
    };
    signs_in(&mut run);
    notes.did().keeps = true;
    choose_in(&mut run.chat, &menu, Message::AccountSignOut);
    comes(&mut run, ":authorize");
    assert_eq!(says(&run).as_deref(), Some(Message::ConnectorAccountUnconfirmed.key()));
    assert!(!adds(&mut run, "gone too").contains("it is noted"));
    assert_eq!(notes.did().calls.len(), 3);
    signs_in(&mut run);
    assert_eq!(says(&run), purpose);
    choose_in(&mut run.chat, &menu, Message::AccountSignOut);
    comes(&mut run, ":authorize");
    keeps_the_keys(&run);
    run.quits();
}

/// A service the user wrote into their configuration, with the client they have there and a header it wants. The sign-in
/// goes by both, their file stays as it is, and their account there is theirs to see to as that with an extension is.
#[test]
fn a_user_signs_in_to_a_connector_they_wrote_themselves_and_leaves_it() {
    let machine = machine("own-connector-account");
    let (notes, address) = Notes::serves(&machine);
    let server = json!({
        "type": "remote", "url": address, "headers": { "X-Team": "atelier" }, "oauth": { "client_id": "client-of-mine" },
    });
    let written = json!({ "mcp": { "servers": { NAME: server } } }).to_string();
    let file = machine.world.root.compose().layout.path(LayoutKey::Config).to_path_buf();
    write(&file, written.as_bytes());
    let mut run = Run::start(&machine);
    let row = written_key(&Written::Connector(NAME.to_owned()));
    let [sign_in, menu] = ["authorize", "menu"].map(|part| format!("{row}:{part}"));
    let says = |rt: &Runtime<WindowShell>| {
        let row = node(rt, &row)?;
        <&DirectoryRow>::try_from(&row).ok()?.description.as_ref().map(words_of)
    };
    let lists_it = |run: &mut Run<'_>| {
        go(&mut run.chat, Surface::Customization);
        press(&mut run.chat, "app/customize-connectors");
    };
    let comes_to_say = |run: &mut Run<'_>, word: Message| {
        until_within(&mut run.chat, ENGINE_PATIENCE, word.key(), |rt| says(rt).as_deref() == Some(word.key()));
    };
    let is_in = |run: &mut Run<'_>| {
        until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
        comes_to_say(run, Message::CustomizationWrittenReady);
    };

    // A page the user left open belongs to nothing any more. They hand in where the next one ended.
    lists_it(&mut run);
    comes(&mut run, &sign_in);
    let given_up = page_after(&mut run, |rt| press_only(rt, &sign_in));
    press(&mut run.chat, CANCEL);
    let late = goes_to(&agreed(&given_up));
    assert!(late.is_none_or(|status| status >= 400), "{late:?}");
    let page = page_after(&mut run, |rt| press_only(rt, &sign_in));
    assert_eq!((field(&page, "client_id").as_str(), notes.did().given), ("client-of-mine", 0));
    hands_in(&mut run.chat, &agreed(&page));
    is_in(&mut run);
    assert!(adds(&mut run, "first").contains("it is noted"));

    // Another account. The one there is stays for as long as the next one is not complete.
    lists_it(&mut run);
    page_after(&mut run, |rt| choose_only(rt, &menu, Message::ConnectorAccountChange));
    press(&mut run.chat, CANCEL);
    assert!(adds(&mut run, "still").contains("it is noted"));
    lists_it(&mut run);
    let next = page_after(&mut run, |rt| choose_only(rt, &menu, Message::ConnectorAccountChange));
    assert_eq!(goes_to(&agreed(&next)), Some(200));
    is_in(&mut run);
    assert!(adds(&mut run, "other").contains("it is noted"));
    let [one, two] = [1, 2].map(|number| format!("{KEY}call-{number}"));
    assert_eq!(notes.did().calls, [one.clone(), one, two]);
    assert_eq!(notes.did().teams, ["atelier"; 3]);
    assert_eq!(notes.did().clients, Vec::<String>::new(), "they have a client there");

    // They leave it: the service gets back what it gave, and the connector asks for it from then on.
    lists_it(&mut run);
    choose_in(&mut run.chat, &menu, Message::AccountSignOut);
    comes(&mut run, &sign_in);
    assert!(notes.did().taken_back.iter().any(|key| key.ends_with("-2")), "{:?}", notes.did().taken_back);
    assert!(!adds(&mut run, "gone").contains("it is noted"));

    // It does not answer as they leave it once more: the row says that it did not confirm that, until they are signed in
    // again.
    let signs_in = |run: &mut Run<'_>| {
        let page = page_after(run, |rt| press_only(rt, &sign_in));
        assert_eq!(goes_to(&agreed(&page)), Some(200));
        is_in(run);
    };
    lists_it(&mut run);
    signs_in(&mut run);
    notes.did().keeps = true;
    choose_in(&mut run.chat, &menu, Message::AccountSignOut);
    comes_to_say(&mut run, Message::ConnectorAccountUnconfirmed);
    assert!(!adds(&mut run, "gone too").contains("it is noted"));
    assert_eq!(notes.did().calls.len(), 3);
    lists_it(&mut run);
    signs_in(&mut run);

    // Nor does it as they change the account: the connector works with the new one, and the row says that the key from
    // before may still count there until they see to the account again.
    let changes = |run: &mut Run<'_>| {
        let page = page_after(run, |rt| choose_only(rt, &menu, Message::ConnectorAccountChange));
        assert_eq!(goes_to(&agreed(&page)), Some(200));
        until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
    };
    changes(&mut run);
    comes_to_say(&mut run, Message::ConnectorAccountUnconfirmed);
    assert!(adds(&mut run, "changed").contains("it is noted"));
    lists_it(&mut run);
    assert_eq!(says(&run.chat).as_deref(), Some(Message::ConnectorAccountUnconfirmed.key()));
    notes.did().keeps = false;
    changes(&mut run);
    comes_to_say(&mut run, Message::CustomizationWrittenReady);

    assert_eq!(std::fs::read_to_string(&file).unwrap(), written, "what they wrote is theirs");
    keeps_the_keys(&run);
    run.quits();
}

/// A program on this computer that the user wrote into their configuration, as a design tool has one. The fence keeps the
/// engine from its port, and yet the assistant uses it: as the application starts, and after they turned it off and on.
#[test]
fn a_connector_the_user_wrote_on_this_computer_is_reached_from_behind_the_fence() {
    let machine = machine("own-connector-here");
    let program = Arc::<Mutex<Service>>::default();
    let answers = Arc::clone(&program);
    let origin = serve(move |asked| answers.lock().unwrap().speaks(asked, ""));
    let server = json!({ "type": "remote", "url": format!("{origin}/{NAME}/mcp"), "headers": { "X-Team": "atelier" } });
    let written = json!({ "mcp": { "servers": { NAME: server } } }).to_string();
    let file = machine.world.root.compose().layout.path(LayoutKey::Config).to_path_buf();
    write(&file, written.as_bytes());
    let mut run = Run::start(&machine);
    let row = written_key(&Written::Connector(NAME.to_owned()));
    let is_ready = |rt: &Runtime<WindowShell>| {
        let row = node(rt, &row).and_then(|row| <&DirectoryRow>::try_from(&row).ok()?.description.clone());
        row.is_some_and(|says| words_of(&says) == Message::CustomizationWrittenReady.key())
    };
    let works = |run: &mut Run<'_>| {
        go(&mut run.chat, Surface::Customization);
        press(&mut run.chat, "app/customize-connectors");
        until_within(&mut run.chat, ENGINE_PATIENCE, "that it works", is_ready);
    };
    works(&mut run);
    assert!(adds(&mut run, "first").contains("it is noted"));
    works(&mut run);
    let menu = format!("{row}:menu");
    choose_in(&mut run.chat, &menu, Message::CustomizationTurnOn);
    until_within(&mut run.chat, ENGINE_PATIENCE, "that it is off", |rt| !is_ready(rt));
    choose_in(&mut run.chat, &menu, Message::CustomizationTurnOn);
    works(&mut run);
    assert!(adds(&mut run, "again").contains("it is noted"));
    let program = program.lock().unwrap();
    assert_eq!((program.calls.len(), program.teams.as_slice()), (2, &["atelier".to_owned(), "atelier".to_owned()][..]));
    drop(program);
    run.quits();
}

/// The service does not take the key any more in the middle of a chat. The step that failed has the way back in, and
/// once the user went it the assistant goes on.
#[test]
fn a_step_whose_connector_wants_a_new_sign_in_leads_there_from_the_chat() {
    let machine = machine("step-signs-in");
    let mut run = Run::start(&machine);
    let notes = Notes::joins(&mut run);
    let sign_in = comes(&mut run, ":authorize");
    let page = page_after(&mut run, |rt| press_only(rt, &sign_in));
    assert_eq!(goes_to(&agreed(&page)), Some(200));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
    assert!(adds(&mut run, "before").contains("it is noted"));

    notes.did().takes.clear();
    assert!(!adds(&mut run, "refused").contains("it is noted"));
    let step = "conversation/item-tool:call_refused";
    until_within(&mut run.chat, ENGINE_PATIENCE, "the word of the engine", |rt| offers_sign_in(rt, step));
    unfolds(&mut run.chat, step);
    press(&mut run.chat, step);
    let again = ending(&run.chat, ":act").expect("the button of the step");
    let page = page_after(&mut run, |rt| press_only(rt, &again));
    assert!(is_open(&run.chat), "the dialog is over the chat");
    assert_eq!(goes_to(&agreed(&page)), Some(200));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the sign-in", |rt| !is_open(rt));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the button", |rt| !offers_sign_in(rt, step));
    assert!(adds(&mut run, "after").contains("it is noted"));
    run.quits();
}

/// Whether the step `key` of the chat has a button, behind whatever fold.
fn offers_sign_in(rt: &Runtime<WindowShell>, key: &str) -> bool {
    let step = node(rt, key);
    let step = step.as_ref().and_then(|step| <&TurnStep>::try_from(step).ok());
    step.is_some_and(|step| step.detail.iter().any(|detail| matches!(detail, StepDetail::Act { .. })))
}
