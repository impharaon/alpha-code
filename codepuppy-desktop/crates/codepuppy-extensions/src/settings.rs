//! What a package lets the user set: its options, and the credentials its parts cannot do without. What
//! the user typed is judged here as the published store judges it
//! (`packages/ui-mac/src/main/packages-store/{configuration,packages}.ts`).

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::Redacted;
use serde_json::{Map, Value, json};

use crate::foreign_import::FOREIGN_FINGERPRINT_OPTION;

/// What an option takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Text,
    Number,
    Switch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kept {
    /// As the option of this key.
    Option(String),
    /// As the credential with this id, which the option of this key, if any, names.
    Secret { id: String, option: Option<String> },
}

/// One thing the user can set for a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    /// Tells it from the other settings of its package, and from one of the same name in another version whose value is
    /// shown where that of this one is not, or the other way round: what was typed for one is never taken for the other.
    pub key: String,
    pub title: String,
    /// More about it; may be empty.
    pub help: String,
    pub kind: SettingKind,
    pub required: bool,
    kept: Option<Kept>,
}

/// Why what was typed is not saved.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SettingRefusal {
    #[error("the package has no such setting")]
    Unknown,
    /// Names the setting, never what was typed.
    #[error("what was entered for {0} does not fit it")]
    Invalid(String),
}

/// What was typed, as the ledger keeps it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnteredSettings {
    pub options: BTreeMap<String, Value>,
    /// By the id the definition gives each credential.
    pub secrets: BTreeMap<String, Redacted<String>>,
}

impl EnteredSettings {
    /// What is saved of it, each option as JSON, for a package that has the options `kept`. One that was imported from
    /// another tool is by a credential the user entered no longer what it was there, so what it was compared by goes.
    pub fn saved_over(
        self,
        kept: &BTreeMap<String, Value>,
    ) -> (BTreeMap<String, String>, BTreeMap<String, Redacted<String>>) {
        let imported = Some(FOREIGN_FINGERPRINT_OPTION.to_owned()).filter(|own| kept.contains_key(own));
        let imported = imported.filter(|_| !self.secrets.is_empty()).map(|own| (own, json!("")));
        let options = self.options.into_iter().chain(imported);
        (options.map(|(option, value)| (option, value.to_string())).collect(), self.secrets)
    }
}

fn text(value: &Value, field: &str) -> String {
    value.get(field).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// The credential the sensitive option `key` is kept as (`optionSecretNeed` of
/// `packages/codepuppy-kernel/src/package-path-bindings.ts`).
pub(crate) fn credential_of<'a>(key: &str, option: &Value, secrets: &'a [Value]) -> Option<&'a str> {
    let by_default = option.pointer("/default/secret").and_then(Value::as_str);
    let source = format!("/userConfig/{}", pointer(key));
    let targeted = |need: &Value| {
        let targets = need.get("targets").and_then(Value::as_array).into_iter().flatten();
        let mut targets = targets.filter_map(|target| target.get("pointer").and_then(Value::as_str));
        need.get("componentId").and_then(Value::as_str) == Some("$package")
            && targets.any(|target| target.strip_prefix(&source).is_some_and(|rest| matches!(rest, "" | "/default")))
    };
    let id = |need: &'a Value| need.get("id").and_then(Value::as_str);
    secrets.iter().find(|need| id(need).is_some_and(|id| Some(id) == by_default) || targeted(need)).and_then(id)
}

/// What the definition of a package says of the credential `id` among its `secrets`, in the field `field`.
fn said<'a>(secrets: &'a [Value], id: &str, field: &str) -> Option<&'a str> {
    let need = secrets.iter().find(|need| need.get("id").and_then(Value::as_str) == Some(id))?;
    need.get(field).and_then(Value::as_str)
}

/// The part of a package that has its credential `id`; `None` where that is for the package as a whole.
pub(crate) fn part_of<'a>(secrets: &'a [Value], id: &str) -> Option<&'a str> {
    said(secrets, id, "componentId").filter(|part| *part != "$package")
}

/// What a package calls its credential `id`, or else that.
pub(crate) fn name_of<'a>(secrets: &'a [Value], id: &'a str) -> &'a str {
    said(secrets, id, "label").filter(|name| !name.is_empty()).unwrap_or(id)
}

/// The settings of a package with these options and credentials: the options first, then the credentials
/// that belong to none of them.
pub fn settings(options: Option<&Map<String, Value>>, secrets: &[Value]) -> Vec<Setting> {
    let mut taken = Vec::new();
    let mut all: Vec<Setting> = options
        .into_iter()
        .flatten()
        .map(|(key, option)| {
            let kept = if option.get("sensitive") == Some(&json!(false)) {
                Some(Kept::Option(key.clone()))
            } else {
                credential_of(key, option, secrets).map(|id| {
                    taken.push(id);
                    Kept::Secret { id: id.to_owned(), option: Some(key.clone()) }
                })
            };
            let title = Some(text(option, "title")).filter(|title| !title.trim().is_empty());
            let shown = if matches!(kept, Some(Kept::Option(_))) { "option" } else { "hidden" };
            Setting {
                key: format!("{shown}:{key}"),
                title: title.unwrap_or_else(|| key.clone()),
                help: text(option, "description"),
                kind: match option.get("type").and_then(Value::as_str) {
                    Some("number") => SettingKind::Number,
                    Some("boolean") => SettingKind::Switch,
                    _ => SettingKind::Text,
                },
                required: option.get("required") == Some(&json!(true)),
                kept,
            }
        })
        .collect();
    let rest = secrets.iter().filter_map(|need| {
        let id = need.get("id").and_then(Value::as_str).filter(|id| !taken.contains(id))?;
        Some(Setting {
            key: format!("secret:{id}"),
            title: text(need, "label"),
            help: [text(need, "description"), text(need, "helpUrl")].join("\n").trim().to_owned(),
            kind: SettingKind::Text,
            required: need.get("optional") != Some(&json!(true)),
            kept: Some(Kept::Secret { id: id.to_owned(), option: None }),
        })
    });
    all.extend(rest);
    all
}

impl Setting {
    /// It, apart from the words the user knows it by, which change nothing about what is typed for it.
    pub(crate) fn unworded(&self) -> Self {
        Self { title: String::new(), help: String::new(), ..self.clone() }
    }

    /// Whether its value is never shown.
    pub const fn is_sensitive(&self) -> bool {
        !matches!(self.kept, Some(Kept::Option(_)))
    }

    /// The option it is, whether or not that is kept as a credential.
    pub fn option(&self) -> Option<&str> {
        match self.kept.as_ref()? {
            Kept::Option(key) => Some(key),
            Kept::Secret { option, .. } => option.as_deref(),
        }
    }

    /// The credential it is kept as.
    pub fn secret(&self) -> Option<&str> {
        match self.kept.as_ref()? {
            Kept::Option(_) => None,
            Kept::Secret { id, .. } => Some(id),
        }
    }

    fn read(&self, typed: &str) -> Option<Value> {
        match self.kind {
            SettingKind::Text => Some(json!(typed)),
            SettingKind::Switch => typed.trim().parse::<bool>().ok().map(Value::from),
            SettingKind::Number => {
                let typed = typed.trim();
                // A whole number stays one; `inf` and `NaN` are no numbers here.
                typed
                    .parse::<i64>()
                    .map(Value::from)
                    .ok()
                    .or_else(|| serde_json::Number::from_f64(typed.parse::<f64>().ok()?).map(Value::Number))
            }
        }
    }
}

/// What the user `typed` for `settings`, by the key of each. One value that does not fit refuses all of it.
pub fn read_entered(
    settings: &[Setting],
    typed: &BTreeMap<String, Redacted<String>>,
) -> Result<EnteredSettings, SettingRefusal> {
    let mut entered = EnteredSettings::default();
    for (key, typed) in typed {
        let setting = settings.iter().find(|setting| &setting.key == key).ok_or(SettingRefusal::Unknown)?;
        let invalid = || SettingRefusal::Invalid(setting.title.clone());
        let value = setting.read(typed.expose_secret()).ok_or_else(invalid)?;
        match setting.kept.as_ref().ok_or_else(invalid)? {
            Kept::Option(option) => {
                entered.options.insert(option.clone(), value);
            }
            Kept::Secret { id, option } => {
                let value = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
                if value.len() > crate::secrets::MAX_SECRET_BYTES {
                    return Err(invalid());
                }
                if let Some(option) = option {
                    entered.options.insert(option.clone(), json!({ "secret": id }));
                }
                entered.secrets.insert(id.clone(), Redacted::new(value));
            }
        }
    }
    Ok(entered)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn package() -> (Map<String, Value>, Vec<Value>) {
        // `PluginOption` and `SecretNeed` in `packages/codepuppy-kernel/src/plugin-package.ts`.
        let option = |of: &str, title: &str, sensitive: bool| json!({ "type": of, "title": title, "description": "", "required": true, "sensitive": sensitive });
        let mut key = option("string", "Key", true);
        key["default"] = json!({ "secret": "need_key" });
        let options = json!({
            "address": option("string", "", false),
            "key": key,
            "limit": option("number", "Limit", false),
            "live": option("boolean", "Live", false),
            "pin/a": option("number", "Pin", true),
        });
        let need = |id: &str, component: &str, pointer: &str| json!({ "id": id, "componentId": component, "label": id, "targets": [{ "file": "f", "pointer": pointer }] });
        let mut own = need("need_own", "mcp:notes", "/mcpServers/notes/env/TOKEN");
        own["optional"] = json!(true);
        own["helpUrl"] = json!("https://notes.example/keys");
        let secrets = vec![own, need("need_pin", "$package", "/userConfig/pin~1a"), need("need_key", "$package", "/x")];
        (options.as_object().unwrap().clone(), secrets)
    }

    #[test]
    fn a_package_asks_for_its_options_and_for_the_credentials_no_option_stands_for() {
        let (options, secrets) = package();
        let all = settings(Some(&options), &secrets);
        let row = |setting: &Setting| (setting.key.clone(), setting.title.clone(), setting.secret().map(str::to_owned));
        let expected = [
            ("option:address", "address", None),
            ("hidden:key", "Key", Some("need_key")),
            ("option:limit", "Limit", None),
            ("option:live", "Live", None),
            ("hidden:pin/a", "Pin", Some("need_pin")),
            ("secret:need_own", "need_own", Some("need_own")),
        ];
        let expected = expected.map(|(key, title, id)| (key.to_owned(), title.to_owned(), id.map(str::to_owned)));
        assert_eq!(all.iter().map(row).collect::<Vec<_>>(), expected);
        let own = all.last().unwrap();
        assert_eq!((own.required, own.help.as_str(), own.is_sensitive()), (false, "https://notes.example/keys", true));
    }

    #[test]
    fn what_was_typed_is_kept_as_the_published_store_keeps_it_or_not_at_all() {
        let (options, secrets) = package();
        let all = settings(Some(&options), &secrets);
        let typed = |rows: &[(&str, &str)]| -> BTreeMap<String, Redacted<String>> {
            rows.iter().map(|(key, value)| ((*key).to_owned(), Redacted::new((*value).to_owned()))).collect()
        };
        let read = |rows: &[(&str, &str)]| read_entered(&all, &typed(rows));
        let entered = read(&[
            ("option:address", ""),
            ("hidden:key", " k "),
            ("option:limit", " 20 "),
            ("option:live", "true"),
            ("hidden:pin/a", "1.5"),
            ("secret:need_own", "own"),
        ]);
        let entered = entered.unwrap();
        let options = json!({ "address": "", "key": { "secret": "need_key" }, "limit": 20, "live": true, "pin/a": { "secret": "need_pin" } });
        assert_eq!(json!(entered.options), options);
        assert_eq!(entered.secrets, typed(&[("need_key", " k "), ("need_own", "own"), ("need_pin", "1.5")]));
        for wrong in ["", "x", "inf", "NaN"] {
            let refused = read(&[("option:live", "true"), ("option:limit", wrong)]);
            assert_eq!(refused, Err(SettingRefusal::Invalid("Limit".to_owned())), "{wrong}");
        }
        assert_eq!(read(&[("option:gone", "x")]), Err(SettingRefusal::Unknown));
        let exact_max = "k".repeat(crate::secrets::MAX_SECRET_BYTES);
        assert!(read(&[("hidden:key", &exact_max)]).is_ok());
        let too_large = "k".repeat(crate::secrets::MAX_SECRET_BYTES + 1);
        assert_eq!(read(&[("hidden:key", &too_large)]), Err(SettingRefusal::Invalid("Key".to_owned())));
    }

    #[test]
    fn a_key_of_the_users_own_ends_what_an_import_was_compared_by() {
        let (options, secrets) = package();
        let all = settings(Some(&options), &secrets);
        let imported = BTreeMap::from([(FOREIGN_FINGERPRINT_OPTION.to_owned(), json!("ab"))]);
        let saved = |key: &str, typed: &str, kept: &BTreeMap<String, Value>| {
            let typed = BTreeMap::from([(key.to_owned(), Redacted::new(typed.to_owned()))]);
            read_entered(&all, &typed).unwrap().saved_over(kept).0
        };
        let row = |option: &str, value: &str| (option.to_owned(), value.to_owned());
        assert_eq!(
            saved("secret:need_own", "mine", &imported),
            BTreeMap::from([row(FOREIGN_FINGERPRINT_OPTION, "\"\"")])
        );
        assert_eq!(saved("secret:need_own", "mine", &BTreeMap::new()), BTreeMap::new(), "this one was not imported");
        assert_eq!(saved("option:limit", "20", &imported), BTreeMap::from([row("limit", "20")]));
    }
}
