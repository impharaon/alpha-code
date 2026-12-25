//! Side-effect-free classification of the stored `UserSettingsV1` bytes and the encoding of
//! the next document. Decoding never repairs anything; only an explicit repair replaces an
//! invalid or corrupt authority.

use std::collections::BTreeMap;
use std::fmt;

use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::settings::{
    CodePuppySettings, DesktopSettingsSection, EndpointOverridesV1, SettingsAuthority, SettingsDocumentVersion,
    UpdaterPersistentStateV1, UserSettingsV1,
};
use codepuppy_contracts::storage::RawReadOutcome;
use serde::de::DeserializeOwned;
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::value::RawValue;

use crate::sha256::revision_of;
use crate::validate::decode_ui;

const KNOWN_SECTIONS: [&str; 5] = ["v", "ui", "desktop", "updater", "endpoints"];

/// Exact text of a stored `ui` section that failed validation. Its `Debug` shows the length
/// only: the text may hold paths or other private values.
#[derive(Clone)]
pub struct RawUiJson(Box<RawValue>);

impl RawUiJson {
    pub fn as_str(&self) -> &str {
        self.0.get()
    }
}

impl PartialEq for RawUiJson {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for RawUiJson {}

impl fmt::Debug for RawUiJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RawUiJson({} bytes)", self.as_str().len())
    }
}

/// Top-level members this version does not know, carried verbatim through every rewrite.
#[derive(Clone, Default)]
pub struct UnknownSections(BTreeMap<String, Box<RawValue>>);

impl UnknownSections {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

impl PartialEq for UnknownSections {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|((a, x), (b, y))| a == b && x.get() == y.get())
    }
}

impl Eq for UnknownSections {}

impl fmt::Debug for UnknownSections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

/// Classification of the stored document.
#[derive(Clone, PartialEq, Eq)]
pub enum SettingsDocument {
    /// No file: the default document, never written by a read.
    Missing { document: UserSettingsV1, revision: RevisionToken },
    /// The document and its normalised `ui` section.
    Valid { document: UserSettingsV1, revision: RevisionToken, unknown: UnknownSections },
    /// `v` and the other sections are usable; `ui` is not. The `ui` text is kept exactly.
    UiInvalid {
        raw_ui_json: RawUiJson,
        desktop: DesktopSettingsSection,
        updater: UpdaterPersistentStateV1,
        endpoints: EndpointOverridesV1,
        unknown: UnknownSections,
        raw_revision: RevisionToken,
    },
    /// Not UTF-8 JSON, not an object, a missing or unsupported `v`, or a malformed section.
    Corrupt { raw_bytes: Vec<u8> },
}

impl fmt::Debug for SettingsDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { revision, .. } => f.debug_struct("Missing").field("revision", revision).finish(),
            Self::Valid { revision, unknown, .. } => {
                f.debug_struct("Valid").field("revision", revision).field("unknown", unknown).finish()
            }
            Self::UiInvalid { raw_ui_json, raw_revision, .. } => f
                .debug_struct("UiInvalid")
                .field("raw_ui_json", raw_ui_json)
                .field("raw_revision", raw_revision)
                .finish_non_exhaustive(),
            Self::Corrupt { raw_bytes } => write!(f, "Corrupt({} bytes)", raw_bytes.len()),
        }
    }
}

impl SettingsDocument {
    /// The committed UI preferences, when the `ui` section is usable.
    pub fn authority(&self) -> Option<SettingsAuthority> {
        match self {
            Self::Missing { document, revision } | Self::Valid { document, revision, .. } => {
                Some(SettingsAuthority { value: document.ui.clone(), revision: revision.clone() })
            }
            Self::UiInvalid { .. } | Self::Corrupt { .. } => None,
        }
    }

    /// Revision of whatever currently stands in place of the `ui` authority.
    pub fn revision(&self) -> RevisionToken {
        match self {
            Self::Missing { revision, .. } | Self::Valid { revision, .. } => revision.clone(),
            Self::UiInvalid { raw_revision, .. } => raw_revision.clone(),
            Self::Corrupt { raw_bytes } => revision_of(raw_bytes),
        }
    }
}

/// Canonical compact JSON of a `ui` section; the revision is its digest.
fn canonical_ui(ui: &CodePuppySettings) -> Vec<u8> {
    // Serialising plain structs and a string map into memory cannot fail; an empty input
    // still yields a stable, distinct token.
    serde_json::to_vec(ui).unwrap_or_default()
}

/// Opaque revision of a `ui` value.
pub fn ui_revision(ui: &CodePuppySettings) -> RevisionToken {
    revision_of(&canonical_ui(ui))
}

fn default_document() -> SettingsDocument {
    let document = UserSettingsV1::default();
    let revision = ui_revision(&document.ui);
    SettingsDocument::Missing { document, revision }
}

fn section<T: DeserializeOwned + Default>(members: &mut BTreeMap<String, Box<RawValue>>, key: &str) -> Option<T> {
    match members.remove(key) {
        None => Some(T::default()),
        Some(raw) => serde_json::from_str(raw.get()).ok(),
    }
}

/// Classifies a side-effect-free read. Never writes, renames or repairs.
pub fn decode_settings_document(raw: &RawReadOutcome) -> SettingsDocument {
    let bytes = match raw {
        RawReadOutcome::Missing => return default_document(),
        RawReadOutcome::Bytes(bytes) => bytes,
    };
    let corrupt = || SettingsDocument::Corrupt { raw_bytes: bytes.clone() };
    let Ok(mut members) = serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(bytes) else { return corrupt() };
    let version_ok =
        members.remove("v").is_some_and(|raw| serde_json::from_str::<SettingsDocumentVersion>(raw.get()).is_ok());
    let (Some(desktop), Some(updater), Some(endpoints)) = (
        section::<DesktopSettingsSection>(&mut members, "desktop"),
        section::<UpdaterPersistentStateV1>(&mut members, "updater"),
        section::<EndpointOverridesV1>(&mut members, "endpoints"),
    ) else {
        return corrupt();
    };
    if !version_ok {
        return corrupt();
    }
    let raw_ui = members.remove("ui");
    let unknown = UnknownSections(members);
    let ui = match raw_ui {
        None => CodePuppySettings::default(),
        Some(raw) => match serde_json::from_str(raw.get()).ok().and_then(|value| decode_ui(&value).ok()) {
            Some(ui) => ui,
            None => {
                return SettingsDocument::UiInvalid {
                    raw_revision: revision_of(raw.get().as_bytes()),
                    raw_ui_json: RawUiJson(raw),
                    desktop,
                    updater,
                    endpoints,
                    unknown,
                };
            }
        },
    };
    let revision = ui_revision(&ui);
    let document = UserSettingsV1 { v: SettingsDocumentVersion, ui, desktop, updater, endpoints };
    SettingsDocument::Valid { document, revision, unknown }
}

/// The `ui` member written into the next document.
#[derive(Clone, Copy, Debug)]
pub enum UiPayload<'a> {
    Typed(&'a CodePuppySettings),
    /// An invalid section kept byte-exact until the user repairs it.
    Raw(&'a RawUiJson),
}

/// Everything the next document holds besides `ui`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sections {
    pub desktop: DesktopSettingsSection,
    pub updater: UpdaterPersistentStateV1,
    pub endpoints: EndpointOverridesV1,
    pub unknown: UnknownSections,
}

struct DocumentOut<'a> {
    ui: UiPayload<'a>,
    sections: &'a Sections,
}

impl Serialize for UiPayload<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Typed(ui) => ui.serialize(serializer),
            Self::Raw(raw) => raw.0.serialize(serializer),
        }
    }
}

impl Serialize for DocumentOut<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(KNOWN_SECTIONS.len() + self.sections.unknown.0.len()))?;
        map.serialize_entry("v", &SettingsDocumentVersion)?;
        map.serialize_entry("ui", &self.ui)?;
        map.serialize_entry("desktop", &self.sections.desktop)?;
        map.serialize_entry("updater", &self.sections.updater)?;
        map.serialize_entry("endpoints", &self.sections.endpoints)?;
        for (key, value) in &self.sections.unknown.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

/// Encodes the next document: two-space pretty JSON with a trailing newline, the layout of
/// `settings.example.json`.
pub fn encode_settings_document(ui: UiPayload<'_>, sections: &Sections) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec_pretty(&DocumentOut { ui, sections })?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_contracts::settings::WslServerConfigV1;

    use super::*;

    /// Shared golden vector, embedded at compile time (the domain performs no file I/O).
    const EXAMPLE: &str = include_str!("../../../../scripts/native-architecture/baseline/settings.example.json");

    /// The sample, with the scheme a document without one means as long as the sample itself has none.
    pub(crate) fn example() -> String {
        if EXAMPLE.contains("colorScheme") {
            return EXAMPLE.to_owned();
        }
        let terminal = "\"terminal\": \"\"";
        EXAMPLE.replacen(terminal, &format!("{terminal},\n      \"colorScheme\": \"system\""), 1)
    }

    fn bytes(text: &str) -> RawReadOutcome {
        RawReadOutcome::Bytes(text.as_bytes().to_vec())
    }

    #[test]
    fn a_missing_document_is_the_settings_example_byte_for_byte() {
        let SettingsDocument::Missing { document, revision } = decode_settings_document(&RawReadOutcome::Missing)
        else {
            panic!("expected the missing state")
        };
        assert_eq!(document, UserSettingsV1::default());
        let encoded = encode_settings_document(UiPayload::Typed(&document.ui), &Sections::default()).unwrap();
        assert_eq!(String::from_utf8(encoded).unwrap(), example());
        let SettingsDocument::Valid { document: stored, revision: stored_revision, unknown } =
            decode_settings_document(&bytes(EXAMPLE))
        else {
            panic!("the example must decode as valid")
        };
        assert_eq!(stored, document);
        assert_eq!(stored_revision, revision, "the revision depends on the ui value only");
        assert!(unknown.is_empty());
        assert_eq!(revision, ui_revision(&CodePuppySettings::default()));
    }

    #[test]
    fn partial_ui_is_normalised_and_its_revision_is_canonical() {
        let compact = r#"{"v":1,"ui":{"general":{"followup":"steer","shouldDisplayTabsToast":true}}}"#;
        let spaced = "{ \"ui\" : { \"general\" : { \"shouldDisplayTabsToast\" : true , \"followup\" : \"steer\" } } , \"v\" : 1 }";
        let first = decode_settings_document(&bytes(compact));
        let second = decode_settings_document(&bytes(spaced));
        let authority = first.authority().unwrap();
        assert_eq!(authority.value.general.followup, PromptDelivery::Steer);
        assert!(!authority.value.general.should_display_tabs_toast);
        assert_eq!(authority.value.appearance.font_size, 14);
        assert_eq!(second.authority(), Some(authority));
    }

    #[test]
    fn an_invalid_ui_keeps_its_exact_text_and_the_other_sections() {
        let ui = r#"{ "appearance": { "fontSize": 99 }, "general": { "showSearch": "/Users/alice/secret" } }"#;
        let text = format!(
            r#"{{"v":1,"ui":{ui},"desktop":{{"pinchZoomEnabled":true}},"endpoints":{{"web":"https://pinned.test"}},"later":[1,2]}}"#
        );
        let decoded = decode_settings_document(&bytes(&text));
        let SettingsDocument::UiInvalid { raw_ui_json, desktop, endpoints, unknown, raw_revision, .. } = &decoded
        else {
            panic!("expected ui-invalid, got {decoded:?}")
        };
        assert_eq!(raw_ui_json.as_str(), ui);
        assert_eq!(desktop.pinch_zoom_enabled, Some(true));
        assert_eq!(endpoints.web.as_deref(), Some("https://pinned.test"));
        assert_eq!(unknown.names().collect::<Vec<_>>(), ["later"]);
        assert_eq!(*raw_revision, revision_of(ui.as_bytes()));
        assert!(!format!("{decoded:?}").contains("/Users/"), "debug output must not leak the stored text");
        assert_eq!(decoded.authority(), None);
    }

    #[test]
    fn unparseable_or_unversioned_documents_are_corrupt() {
        let cases: [&[u8]; 9] = [
            b"{not json",
            b"",
            b"[1]",
            b"\xff\xfe",
            br#"{"ui":{}}"#,
            br#"{"v":2}"#,
            br#"{"v":"1"}"#,
            br#"{"v":1,"desktop":"x"}"#,
            br#"{"v":1,"updater":{"ready":{"version":7}}}"#,
        ];
        for raw in cases {
            let decoded = decode_settings_document(&RawReadOutcome::Bytes(raw.to_vec()));
            assert_eq!(decoded, SettingsDocument::Corrupt { raw_bytes: raw.to_vec() }, "{raw:?}");
            assert_eq!(decoded.revision(), revision_of(raw));
        }
    }

    #[test]
    fn encoding_keeps_raw_ui_and_unknown_members_verbatim() {
        let ui = "{\"appearance\":{\"fontSize\":  99}}";
        let text = format!(r#"{{"v":1,"ui":{ui},"zeta":{{"keep":true}}}}"#);
        let SettingsDocument::UiInvalid { raw_ui_json, unknown, .. } = decode_settings_document(&bytes(&text)) else {
            panic!("expected ui-invalid")
        };
        let sections = Sections {
            desktop: DesktopSettingsSection {
                wsl_servers: Some(vec![WslServerConfigV1 { id: "w1".into(), distro: "Ubuntu".into() }]),
                ..DesktopSettingsSection::default()
            },
            unknown,
            ..Sections::default()
        };
        let encoded =
            String::from_utf8(encode_settings_document(UiPayload::Raw(&raw_ui_json), &sections).unwrap()).unwrap();
        assert!(encoded.contains(ui), "{encoded}");
        let SettingsDocument::UiInvalid { raw_ui_json: again, desktop, unknown, .. } =
            decode_settings_document(&bytes(&encoded))
        else {
            panic!("expected ui-invalid after the rewrite")
        };
        assert_eq!(again, raw_ui_json);
        assert_eq!(desktop, sections.desktop);
        assert_eq!(unknown, sections.unknown);
    }
}
