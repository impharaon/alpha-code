//! What an installed package wants of the user before all of it works, and whether it has that: the sign-ins with the
//! services of its connectors, its keys and its options. The assistant is told of them by their names, and never what
//! the user typed.

use serde_json::Value;

use crate::definition::ConnectorDefinition;
use crate::settings::{Setting, SettingKind, part_of};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    SignIn,
    Key,
    Option { kind: SettingKind, help: String, required: bool, sensitive: bool },
}

/// One thing a package wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    /// The part it is for, by its id in the definition; `None` for the package as a whole.
    pub part: Option<String>,
    /// What the definition knows it by: the service that asks for the sign-in, the key or the option.
    pub id: String,
    /// What the user knows it by.
    pub label: String,
    /// The user is signed in, or entered it.
    pub is_there: bool,
    pub what: Wanted,
}

/// What a package wants with these `connectors`, each with whether it waits for a sign-in, and these `settings`, each
/// with whether it is set. `secrets` are the credentials of its definition. A service that asks for a sign-in is told of
/// although the definition says nothing of it, and a key the package does without only once it is there.
pub fn wants(
    connectors: impl IntoIterator<Item = (ConnectorDefinition, bool)>,
    settings: impl IntoIterator<Item = (Setting, bool)>,
    secrets: &[Value],
) -> Vec<Want> {
    let sign_ins = connectors.into_iter().filter_map(|(connector, is_waiting)| {
        let service = connector.needs.login.map(|login| login.service_id);
        (is_waiting || service.is_some()).then(|| Want {
            id: service.unwrap_or_else(|| connector.entry_id.clone()),
            part: Some(connector.entry_id),
            label: connector.name,
            is_there: !is_waiting,
            what: Wanted::SignIn,
        })
    });
    let values = settings.into_iter().filter_map(|(setting, is_there)| {
        let (sensitive, is_key) = (setting.is_sensitive(), setting.option().is_none() && setting.secret().is_some());
        let Setting { key, title: label, help, kind, required, .. } = setting;
        let id = key.split_once(':')?.1.to_owned();
        if is_key {
            let part = part_of(secrets, &id).map(str::to_owned);
            return (is_there || required).then_some(Want { part, id, label, is_there, what: Wanted::Key });
        }
        let what = Wanted::Option { kind, help, required, sensitive };
        Some(Want { part: None, id, label, is_there, what })
    });
    sign_ins.chain(values).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::definition::{ConnectorEndpoint, ConnectorNeeds, LoginNeed};
    use crate::settings::settings;

    fn connector(id: &str, service: Option<&str>) -> ConnectorDefinition {
        let url = Some(format!("https://{id}.example/mcp"));
        let login = service.map(|service| LoginNeed { service_id: service.to_owned(), server_url: String::new() });
        ConnectorDefinition {
            entry_id: format!("mcp:{id}"),
            name: id.to_owned(),
            endpoint: ConnectorEndpoint::Http { url, event_stream: false },
            needs: ConnectorNeeds { secrets: Vec::new(), login },
        }
    }

    #[test]
    fn a_package_wants_the_sign_ins_its_services_ask_for_and_the_keys_it_cannot_do_without() {
        let connectors = [
            (connector("notes", Some("notes-login")), false),
            (connector("shop", Some("shop-login")), true),
            // Its definition says nothing of a sign-in, and its service asks for one.
            (connector("mail", None), true),
            (connector("clock", None), false),
        ];
        let need = |id: &str, part: &str, optional: bool| json!({ "id": id, "componentId": part, "label": format!("The {id}"), "optional": optional, "targets": [] });
        let secrets = [
            need("token", "mcp:shop", false),
            need("extra", "mcp:shop", true),
            need("spare", "mcp:shop", true),
            need("whole", "$package", false),
        ];
        let options = json!({
            "city": { "type": "string", "title": "City", "description": "Where", "required": true, "sensitive": false },
            "live": { "type": "boolean", "title": "", "description": "", "required": false, "sensitive": false },
            "pin": { "type": "number", "title": "Pin", "description": "", "required": false, "sensitive": true },
        });
        let settings = settings(options.as_object(), &secrets).into_iter().map(|setting| {
            let is_set = ["option:city", "secret:extra", "secret:whole"].contains(&setting.key.as_str());
            (setting, is_set)
        });
        let sign_in = |part: &str, id: &str, is_there| Want {
            part: Some(format!("mcp:{part}")),
            id: id.to_owned(),
            label: part.to_owned(),
            is_there,
            what: Wanted::SignIn,
        };
        let key = |part: Option<&str>, id: &str, is_there| Want {
            part: part.map(str::to_owned),
            id: id.to_owned(),
            label: format!("The {id}"),
            is_there,
            what: Wanted::Key,
        };
        let option = |id: &str, label: &str, is_there, kind, help: &str, required, sensitive| Want {
            part: None,
            id: id.to_owned(),
            label: label.to_owned(),
            is_there,
            what: Wanted::Option { kind, help: help.to_owned(), required, sensitive },
        };
        assert_eq!(
            wants(connectors, settings, &secrets),
            [
                sign_in("notes", "notes-login", true),
                sign_in("shop", "shop-login", false),
                sign_in("mail", "mcp:mail", false),
                option("city", "City", true, SettingKind::Text, "Where", true, false),
                option("live", "live", false, SettingKind::Switch, "", false, false),
                option("pin", "Pin", false, SettingKind::Number, "", false, true),
                key(Some("mcp:shop"), "token", false),
                key(Some("mcp:shop"), "extra", true),
                key(None, "whole", true),
            ],
            "nobody is told of a key it does without and does not have"
        );
    }
}
