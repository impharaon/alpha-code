//! 诊断与恢复: what is stored on this computer and can be cleared, and the addresses of the services.

use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_ui::components::{Button, SettingGroup, SettingRow};
use codepuppy_ui::{Message, Node, nodes};

use crate::full::{FeatureAction, SettingsTextField, ViewProps, text_field};

const CLEAR_CREDENTIALS: &str = "settings.clear.credentials";
const CLEAR_DATA: &str = "settings.clear.data";
const ENDPOINTS_APPLY: &str = "settings.endpoints.apply";
const ENDPOINTS_RESET: &str = "settings.endpoints.reset";

/// A manually overridable service endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EndpointKind {
    Web,
    Platform,
    Account,
    Cloud,
    Mcp,
}

impl EndpointKind {
    pub const ALL: [EndpointKind; 5] =
        [EndpointKind::Web, EndpointKind::Platform, EndpointKind::Account, EndpointKind::Cloud, EndpointKind::Mcp];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Web => "settings/endpoint-web",
            Self::Platform => "settings/endpoint-platform",
            Self::Account => "settings/endpoint-account",
            Self::Cloud => "settings/endpoint-cloud",
            Self::Mcp => "settings/endpoint-mcp",
        }
    }

    const fn message(self) -> Message {
        match self {
            Self::Web => Message::SettingsEndpointWeb,
            Self::Platform => Message::SettingsEndpointPlatform,
            Self::Account => Message::SettingsEndpointAccount,
            Self::Cloud => Message::SettingsEndpointCloud,
            Self::Mcp => Message::SettingsEndpointMcp,
        }
    }

    /// The override in effect for this endpoint, if any.
    pub const fn get(self, endpoints: &EndpointOverridesV1) -> Option<&String> {
        match self {
            Self::Web => endpoints.web.as_ref(),
            Self::Platform => endpoints.platform.as_ref(),
            Self::Account => endpoints.account.as_ref(),
            Self::Cloud => endpoints.cloud.as_ref(),
            Self::Mcp => endpoints.mcp.as_ref(),
        }
    }

    pub(crate) fn slot(self, endpoints: &mut EndpointOverridesV1) -> &mut Option<String> {
        match self {
            Self::Web => &mut endpoints.web,
            Self::Platform => &mut endpoints.platform,
            Self::Account => &mut endpoints.account,
            Self::Cloud => &mut endpoints.cloud,
            Self::Mcp => &mut endpoints.mcp,
        }
    }
}

pub(super) fn contents() -> Vec<Message> {
    let clears = [Message::SettingsClearCredentials, Message::SettingsClearData];
    clears.into_iter().chain(EndpointKind::ALL.into_iter().map(EndpointKind::message)).collect()
}

/// The two clears of what the desktop stored. They work whatever the settings document holds, so they stay when
/// it cannot be read.
fn clear_controls(props: &ViewProps) -> SettingGroup {
    let row = |key: &str, words: Message, command: &'static str| {
        let button = Button::new(key.to_owned(), words).sm().press(command).enabled(!props.clearing);
        SettingRow::new(format!("{key}:row"), words).control(nodes![button])
    };
    let mut rows = nodes![
        row("settings/clear-credentials", Message::SettingsClearCredentials, CLEAR_CREDENTIALS),
        row("settings/clear-data", Message::SettingsClearData, CLEAR_DATA),
    ];
    if props.keychain {
        rows.push(Node::Notice { key: "settings/clear-keeps-key", message: Message::SettingsClearKeepsKey.key() });
    }
    SettingGroup::new("settings/clear-actions", Message::SettingsGroupLocalData).children(rows)
}

fn is_manual(overrides: &EndpointOverridesV1) -> bool {
    EndpointKind::ALL.into_iter().any(|kind| kind.get(overrides).is_some())
}

fn endpoints(props: &ViewProps, overrides: &EndpointOverridesV1) -> SettingGroup {
    let is_manual = is_manual(overrides);
    let mut parts =
        vec![Node::Notice { key: "settings/endpoints-intro", message: Message::SettingsEndpointsIntro.key() }];
    parts.push(if is_manual {
        Node::Alert { key: "settings/endpoints-status", message: Message::SettingsEndpointsManual.key() }
    } else {
        Node::Notice { key: "settings/endpoints-status", message: Message::SettingsEndpointsDefault.key() }
    });
    parts.extend(EndpointKind::ALL.into_iter().map(|kind| {
        text_field(props, SettingsTextField::Endpoint(kind), kind.message(), Message::SettingsEndpointDefault)
    }));
    let has_typed = !props.pending(EndpointKind::ALL.map(SettingsTextField::Endpoint)).is_empty();
    let actions = nodes![
        Button::ghost("settings/endpoints-reset", Message::SettingsEndpointsReset)
            .sm()
            .press(ENDPOINTS_RESET)
            .enabled(is_manual),
        Button::new("settings/endpoints-apply", Message::SettingsEndpointsApply)
            .sm()
            .press(ENDPOINTS_APPLY)
            .enabled(has_typed),
    ];
    SettingGroup::new("settings/endpoints", Message::SettingsGroupEndpoints).padded().children(parts).actions(actions)
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let endpoints = props.endpoints.as_ref().map(|overrides| endpoints(props, overrides));
    [clear_controls(props)].into_iter().chain(endpoints).map(Node::from).collect()
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    match id {
        CLEAR_CREDENTIALS => (!props.clearing).then_some(FeatureAction::ClearCredentials),
        CLEAR_DATA => (!props.clearing).then_some(FeatureAction::ClearData),
        ENDPOINTS_RESET => props.endpoints.as_ref().is_some_and(is_manual).then_some(FeatureAction::ResetEndpoints),
        ENDPOINTS_APPLY => FeatureAction::applying(props.pending(EndpointKind::ALL.map(SettingsTextField::Endpoint))),
        _ => None,
    }
}
