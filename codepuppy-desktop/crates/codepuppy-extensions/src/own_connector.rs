//! A connector the user types themselves: what it is called, the command that starts it or the address it is at, and
//! the settings and keys it is given (`packages/ui-mac/src/main/packages-store/custom.ts`). It becomes a package of
//! their own the way a server of a configuration file becomes an imported one ([`local`]), so what is known of one
//! holds of the other: a key goes to the server it was typed for and stands in no file.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::Redacted;
use serde_json::json;

use crate::conversion::local::{self, is_issued, is_random};
use crate::definition::PackageDefinition;
use crate::foreign_import::prepare_foreign_secrets;
use crate::package_validator::extension_name;

/// What may start a connector that was typed (`validateServer` of `packages/ui-mac/src/main/ext-config.ts`), beside
/// what lies in one of these folders.
const PROGRAMS: [&str; 10] = ["uv", "uvx", "node", "npx", "bun", "bunx", "python", "python3", "git", "deno"];
const PROGRAM_FOLDERS: [&str; 3] = ["/opt/homebrew/bin/", "/usr/local/bin/", "/usr/bin/"];
/// What has such a program run the text that follows it.
const RUNS_TEXT: [&str; 7] = ["-e", "--eval", "-p", "--print", "-c", "--command", "eval"];
/// The variables that have it load code nobody named.
const LOADS_CODE: [&str; 7] = [
    "NODE_OPTIONS",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "PYTHONSTARTUP",
    "BUN_INSPECT",
];

/// What the user typed of a connector of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnConnector {
    /// It is a service at an address, and no program on this computer.
    pub is_remote: bool,
    pub name: String,
    /// The program and what it is started with, with blanks between them.
    pub command: String,
    pub address: String,
    /// `NAME=value` on a line each: the variables of the program, or what is sent along to the service.
    pub settings: String,
    /// The same for what nobody else is to know.
    pub secrets: Redacted<String>,
}

/// What of it keeps it from becoming a connector; of an address the reason `E`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnConnectorRefusal<E> {
    Name,
    Command,
    Address(E),
    Settings,
    Secrets,
}

/// The form for one, as far as the user has filled it in. It stays so when it is closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnConnectorForm<E> {
    typed: OwnConnector,
    /// What of it kept it from being added, until the form changes.
    refused: Option<OwnConnectorRefusal<E>>,
}

impl<E> Default for OwnConnectorForm<E> {
    fn default() -> Self {
        Self { typed: OwnConnector::default(), refused: None }
    }
}

impl<E: Copy> OwnConnectorForm<E> {
    pub const fn typed(&self) -> &OwnConnector {
        &self.typed
    }

    pub const fn refused(&self) -> Option<OwnConnectorRefusal<E>> {
        self.refused
    }

    /// The user comes to the form.
    pub const fn open(&mut self) {
        self.refused = None;
    }

    /// The user changes what stands in it.
    pub const fn change(&mut self) -> &mut OwnConnector {
        self.refused = None;
        &mut self.typed
    }

    /// What stands in it and the package that becomes of it ([`OwnConnector::package`]), or nothing: the form says what
    /// keeps it from becoming one.
    pub fn ask(&mut self, check: impl FnOnce(&str) -> Result<(), E>) -> Option<(OwnConnector, OwnPackage)> {
        match self.typed.package(check) {
            Ok(package) => Some((self.typed.clone(), package)),
            Err(refused) => {
                self.refused = Some(refused);
                None
            }
        }
    }

    /// What was `typed` is added: the form is ready for the next of its kind. Returns whether it is, which it is not when
    /// something else stands in it by now.
    pub fn added(&mut self, typed: &OwnConnector) -> bool {
        let is_the_same = self.typed == *typed;
        if is_the_same {
            self.typed = OwnConnector { is_remote: typed.is_remote, ..OwnConnector::default() };
        }
        is_the_same
    }

    /// `left` stood in it before. One form as a whole: a key was typed for what stands beside it.
    pub fn take_back(&mut self, left: Self) {
        if self.typed == OwnConnector::default() {
            self.typed = left.typed;
        }
    }
}

/// The package a typed connector became, with the files it lists and the credentials it asks for.
#[derive(Clone, Debug)]
pub struct OwnPackage {
    pub definition: PackageDefinition,
    pub files: BTreeMap<String, Vec<u8>>,
    /// By the id the definition gives each.
    pub secrets: BTreeMap<String, Redacted<String>>,
}

impl OwnConnector {
    /// The package it becomes. `check` says of its address what this app says of every address the user types.
    pub fn package<E>(&self, check: impl FnOnce(&str) -> Result<(), E>) -> Result<OwnPackage, OwnConnectorRefusal<E>> {
        use OwnConnectorRefusal::{Address, Command, Name, Secrets, Settings};
        let name = self.name.trim();
        if !extension_name(name) {
            return Err(Name);
        }
        let (address, command): (_, Vec<&str>) = (self.address.trim(), self.command.split_whitespace().collect());
        if self.is_remote {
            check(address).map_err(Address)?;
        } else if !may_start(&command) {
            return Err(Command);
        }
        let is_kept = |given: &BTreeMap<String, String>| {
            self.is_remote || !given.keys().any(|name| LOADS_CODE.contains(&name.as_str()))
        };
        let mut given = pairs(&self.settings).filter(is_kept).ok_or(Settings)?;
        let secrets = pairs(self.secrets.expose_secret()).filter(is_kept).ok_or(Secrets)?;
        let sealed = secrets.keys().cloned().collect();
        given.extend(secrets);
        let server = match command.split_first() {
            Some((program, arguments)) if !self.is_remote => {
                json!({ "command": program, "args": arguments, "env": given })
            }
            _ => json!({ "type": "http", "url": address, "headers": given }),
        };
        let made = local::convert_own(name, &server, sealed).map_err(|_| Settings)?;
        let definition = PackageDefinition::read(&made.plugin.definition).map_err(|_| Settings)?;
        let secrets = prepare_foreign_secrets(&made.secrets).map_err(|_| Secrets)?;
        Ok(OwnPackage { definition, files: made.plugin.files, secrets })
    }

    /// The keys as the form shows them: what each goes by, and a dot for every character of the key.
    pub fn shown_secrets(&self) -> String {
        let is_key = |text: &str| is_issued(text) || is_random(text);
        let dots = |text: &str| "•".repeat(text.chars().count());
        let shown = |line: &str| match line.split_once('=') {
            _ if line.split('=').next().is_some_and(is_key) => dots(line),
            Some((name, key)) => format!("{name}={}", dots(key)),
            None => line.to_owned(),
        };
        self.secrets.expose_secret().split('\n').map(shown).collect::<Vec<_>>().join("\n")
    }
}

/// Whether what was typed may start a connector: a program that is known for it, and with no text for it to run.
fn may_start(command: &[&str]) -> bool {
    let Some((program, arguments)) = command.split_first() else { return false };
    let file = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let file = [".exe", ".cmd", ".bat"].iter().find_map(|ending| file.strip_suffix(ending)).unwrap_or(file);
    let is_known = PROGRAMS.contains(&file) || PROGRAM_FOLDERS.iter().any(|folder| program.starts_with(folder));
    is_known && !arguments.iter().any(|argument| RUNS_TEXT.contains(argument))
}

/// What `text` gives, by its name: the last of two with one name counts. `None` when a line says something else, which
/// would be missing from the connector and nobody would know. An empty line and a note after a `#` say nothing.
fn pairs(text: &str) -> Option<BTreeMap<String, String>> {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
    let pair = |line: &str| {
        let (name, value) = line.split_once('=')?;
        let (name, value) = (name.trim(), value.trim());
        (!name.is_empty()).then(|| (name.to_owned(), value.to_owned()))
    };
    lines.map(pair).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::definition::ConnectorEndpoint;

    fn program(command: &str, settings: &str, secrets: &str) -> OwnConnector {
        OwnConnector {
            name: String::from(" my-notes "),
            command: command.to_owned(),
            settings: settings.to_owned(),
            secrets: Redacted::new(secrets.to_owned()),
            ..OwnConnector::default()
        }
    }

    fn service(address: &str, settings: &str, secrets: &str) -> OwnConnector {
        let typed = program("", settings, secrets);
        OwnConnector { is_remote: true, address: address.to_owned(), ..typed }
    }

    fn package(typed: &OwnConnector) -> OwnPackage {
        typed.package(|_| Ok::<(), ()>(())).unwrap()
    }

    /// What `at` of the only entry of `package` says, with the value of each key in the place of its id.
    fn given(package: &OwnPackage, at: &str) -> String {
        let definition: Value = serde_json::from_str(&package.definition.json).unwrap();
        let mut said = definition["entries"][0].pointer(at).unwrap().to_string();
        for (id, secret) in &package.secrets {
            said = said.replace(&format!("{{\"secret\":\"{id}\"}}"), &format!("<{}>", secret.expose_secret()));
        }
        said
    }

    #[test]
    fn a_program_that_was_typed_becomes_a_package_of_the_user_without_its_keys() {
        let typed = program(
            " npx  -y @notes/server@1.2.0 --token=tvly-0123456789 ",
            "REGION = cn\n\n# where it writes\nFILTER=a=b\nREGION=eu",
            "API_KEY=k$ey <one>\r\nPIN=1234\nEMPTY=",
        );
        let package = package(&typed);
        assert!(package.definition.id.as_str().starts_with("user:"), "{}", package.definition.id);
        assert_eq!(package.definition.text("zh").name, "my-notes");
        let [connector] = package.definition.connectors.as_slice() else { panic!("one connector") };
        assert_eq!((connector.name.as_str(), connector.needs.secrets.len()), ("my-notes", 3));
        let command = given(&package, "/command");
        assert_eq!(command, r#"[["npx"],["-y"],["@notes/server@1.2.0"],["--token=",<tvly-0123456789>]]"#);
        let environment = given(&package, "/environment");
        assert_eq!(
            environment,
            r#"{"API_KEY":[<k$ey <one>>],"EMPTY":[""],"FILTER":["a=b"],"PIN":[<1234>],"REGION":["eu"]}"#
        );
        let files: String = package.files.values().map(|file| String::from_utf8_lossy(file)).collect();
        for secret in ["tvly-0123456789", "k$ey", "1234\""] {
            assert!(!package.definition.json.contains(secret) && !files.contains(secret), "{secret} stands in a file");
        }
    }

    #[test]
    fn a_service_that_was_typed_is_sent_its_settings_and_keys() {
        let typed = service(" https://mcp.example.com/mcp ", "X-Region=cn", "Authorization=Bearer abc\nX-Team=blue");
        let package = package(&typed);
        let endpoint = &package.definition.connectors[0].endpoint;
        let address = Some(String::from("https://mcp.example.com/mcp"));
        assert_eq!(*endpoint, ConnectorEndpoint::Http { url: address, event_stream: false });
        let headers = given(&package, "/headers");
        assert_eq!(headers, r#"{"Authorization":[<Bearer abc>],"X-Region":["cn"],"X-Team":[<blue>]}"#);
        // Without a key it may ask the user to sign in.
        let open = self::package(&service("https://mcp.example.com/mcp", "", ""));
        assert_eq!(given(&open, "/oauth/serverUrl"), r#""https://mcp.example.com/mcp""#);
    }

    #[test]
    fn a_key_stays_with_the_server_it_was_typed_for() {
        let key = |typed: &OwnConnector| {
            let package = package(typed);
            (package.definition.id, package.secrets.into_keys().collect::<Vec<_>>())
        };
        let one = key(&service("https://mcp.example.com/mcp", "", "X-Key=1"));
        let same = key(&service("https://mcp.example.com/mcp", "X-Region=cn", "X-Key=2"));
        let other = key(&service("https://mcp.evil.example/mcp", "", "X-Key=1"));
        assert_eq!(one, same);
        assert_eq!(one.0, other.0, "it takes the place of the one with that name");
        assert_ne!(one.1, other.1, "but does not get what was typed for that");
    }

    #[test]
    fn what_makes_no_connector_is_named_by_its_field() {
        use OwnConnectorRefusal::{Address, Command, Name, Secrets, Settings};
        let named = |name: &str| OwnConnector { name: name.to_owned(), ..program("npx notes", "", "") };
        for (typed, refusal) in [
            (named(""), Name),
            (named("my notes"), Name),
            (named("笔记"), Name),
            (named(&"n".repeat(65)), Name),
            (program(" ", "", ""), Command),
            (program("curl https://example.com", "", ""), Command),
            (program("/tmp/evil/notes", "", ""), Command),
            (program("node -e process.exit()", "", ""), Command),
            (program("deno eval 1", "", ""), Command),
            (service("https://refused.example", "no pair", ""), Address("refused")),
            (program("npx notes", "REGION", ""), Settings),
            (program("npx notes", "=cn", ""), Settings),
            (program("npx notes", "NODE_OPTIONS=--require=/tmp/x.js", ""), Settings),
            (program("npx notes", "", "API_KEY"), Secrets),
            (program("npx notes", "", "LD_PRELOAD=/tmp/x.so"), Secrets),
            (program("npx notes", "", &format!("API_KEY={}", "k".repeat(1 << 20))), Secrets),
        ] {
            let check = |address: &str| if address.contains("refused") { Err("refused") } else { Ok(()) };
            assert_eq!(typed.package(check).err(), Some(refusal), "{typed:?}");
        }
        for command in ["/opt/homebrew/bin/notes serve", "/Users/me/.local/bin/uvx notes", "C:\\node\\npx.cmd notes"] {
            assert!(program(command, "", "").package(|_| Err(())).is_ok(), "{command}");
        }
        // The variables of a program say nothing to a service, and nobody asks whether it can be reached before.
        assert!(service("https://mcp.example.com", "NODE_OPTIONS=1", "").package(|_| Ok::<(), ()>(())).is_ok());
    }

    #[test]
    fn the_form_says_what_is_wrong_until_it_changes_and_is_empty_once_it_was_added() {
        let refuse = |_: &str| Err("refused");
        let mut form = OwnConnectorForm::default();
        *form.change() = service("https://mcp.example.com", "", "X-Key=1");
        let refused = Some(OwnConnectorRefusal::Address("refused"));
        assert!(form.ask(refuse).is_none());
        assert_eq!(form.refused(), refused);
        form.open();
        assert_eq!(form.refused(), None, "it was opened again");
        assert!(form.ask(refuse).is_none());
        form.change().name = String::from("other");
        assert_eq!(form.refused(), None);
        let (typed, package) = form.ask(|_| Ok(())).unwrap();
        assert_eq!((&typed, package.definition.text("zh").name.as_str()), (form.typed(), "other"));
        // The user went on typing meanwhile.
        form.change().name = String::from("third");
        assert!(!form.added(&typed));
        assert_eq!(form.typed().name, "third");
        typed.name.clone_into(&mut form.change().name);
        assert!(form.added(&typed));
        assert_eq!(
            *form.typed(),
            OwnConnector { is_remote: true, ..OwnConnector::default() },
            "the next is one as well"
        );
    }

    #[test]
    fn a_form_comes_back_as_a_whole_or_not_at_all() {
        let left = || {
            let mut left = OwnConnectorForm::<()>::default();
            *left.change() = service("https://mcp.example.com", "", "X-Key=1");
            left
        };
        let mut form = OwnConnectorForm::default();
        form.take_back(left());
        assert_eq!(form, left());
        let mut form = OwnConnectorForm::default();
        form.change().address = String::from("https://other.example.com");
        form.take_back(left());
        assert_eq!(form.typed().secrets.expose_secret(), "", "the key was typed for another service");
    }

    #[test]
    fn a_key_is_shown_as_dots_and_what_it_goes_by_as_it_was_typed() {
        for (typed, shown) in [
            ("", ""),
            ("API_K", "API_K"),
            ("API_KEY=", "API_KEY="),
            ("API_KEY=abc\n\nPIN = 1=2", "API_KEY=•••\n\nPIN =••••"),
            ("tvly-0123456789", "•••••••••••••••"),
            ("tvly-0123456789=", "••••••••••••••••"),
        ] {
            assert_eq!(program("", "", typed).shown_secrets(), shown, "{typed}");
        }
    }
}
