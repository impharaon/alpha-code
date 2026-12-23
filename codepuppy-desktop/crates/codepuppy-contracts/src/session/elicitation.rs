//! Questions a model or a connector asks the user while it works (the engine's `form.*` events and
//! requests, `packages/schema/src/form.ts`). A prompt reads from and writes to the engine's own JSON,
//! typed throughout. What the asker attached for its own use (`metadata`) is not part of it.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::entities::{ElicitationRequestId, IdError, SessionId};

/// Who a prompt belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ElicitationOwner {
    Session(SessionId),
    /// A connector asked outside any chat; the engine writes `global` for it.
    Global,
}

/// What the engine writes in place of a session for [`ElicitationOwner::Global`].
const GLOBAL_OWNER: &str = "global";

impl TryFrom<String> for ElicitationOwner {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == GLOBAL_OWNER { Ok(Self::Global) } else { SessionId::new(value).map(Self::Session) }
    }
}

impl From<ElicitationOwner> for String {
    fn from(value: ElicitationOwner) -> Self {
        match value {
            ElicitationOwner::Session(session) => session.into(),
            ElicitationOwner::Global => Self::from(GLOBAL_OWNER),
        }
    }
}

/// The number was infinite or not a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a form number must be finite")]
pub struct NonFiniteNumber;

/// A finite number of a form, so prompts and answers compare and order like any other record.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct ElicitationNumber(f64);

impl ElicitationNumber {
    pub fn new(value: f64) -> Result<Self, NonFiniteNumber> {
        // Zero has one spelling, so equal numbers are equal in every sense.
        if value.is_finite() { Ok(Self(if value == 0.0 { 0.0 } else { value })) } else { Err(NonFiniteNumber) }
    }

    pub const fn get(self) -> f64 {
        self.0
    }
}

impl PartialEq for ElicitationNumber {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ElicitationNumber {}

impl PartialOrd for ElicitationNumber {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ElicitationNumber {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl TryFrom<f64> for ElicitationNumber {
    type Error = NonFiniteNumber;
    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ElicitationNumber> for f64 {
    fn from(value: ElicitationNumber) -> Self {
        value.0
    }
}

/// One answer, or the value a condition compares an answer with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ElicitationValue {
    Boolean(bool),
    Number(ElicitationNumber),
    Text(String),
    Selection(Vec<String>),
}

/// The answers of a form, by [`ElicitationField::key`]. The engine refuses an answer to a field that
/// is not active; [`ElicitationFieldKind::External`] is answered with `true`.
pub type ElicitationAnswer = BTreeMap<String, ElicitationValue>;

/// One option of a selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// How a condition compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ElicitationOperator {
    #[serde(rename = "eq")]
    Equals,
    #[serde(rename = "neq")]
    Differs,
}

/// A condition on the answer of an earlier field. A field is active while all of its conditions
/// hold; an unanswered field makes every condition on it false.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationCondition {
    pub key: String,
    #[serde(rename = "op")]
    pub operator: ElicitationOperator,
    /// Against a selection, `Equals` means the selection includes it.
    pub value: ElicitationValue,
}

/// What a text answer must look like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ElicitationTextFormat {
    Email,
    Uri,
    Date,
    DateTime,
}

/// What a typed answer may be. The engine checks it again when the answer arrives.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationTextRules {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<ElicitationTextFormat>,
    /// In UTF-16 code units, as the engine counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    /// A JavaScript regular expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

/// What a field asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "WireFieldKind", into = "WireFieldKind")]
pub enum ElicitationFieldKind {
    Text {
        rules: ElicitationTextRules,
        default: Option<String>,
    },
    Boolean {
        default: Option<bool>,
    },
    /// One of `options`, or typed text under `rules` when `allow_custom`.
    SingleSelect {
        options: Vec<ElicitationOption>,
        allow_custom: bool,
        rules: ElicitationTextRules,
        default: Option<String>,
    },
    MultiSelect {
        options: Vec<ElicitationOption>,
        allow_custom: bool,
        min_items: Option<u64>,
        max_items: Option<u64>,
        default: Option<Vec<String>>,
    },
    Number {
        /// Only whole numbers.
        integer: bool,
        minimum: Option<ElicitationNumber>,
        maximum: Option<ElicitationNumber>,
        default: Option<ElicitationNumber>,
    },
    /// Something the user does on the page at `url`, then confirms.
    External {
        url: String,
    },
    /// A kind this build does not know. The prompt can still be cancelled by its id.
    Unsupported,
}

/// The engine's spelling of [`ElicitationFieldKind`]: a selection of one is a `string` with options.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum WireFieldKind {
    String {
        #[serde(flatten)]
        rules: ElicitationTextRules,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<Vec<ElicitationOption>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom: Option<bool>,
    },
    Number(WireNumber),
    Integer(WireNumber),
    Boolean {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    #[serde(rename_all = "camelCase")]
    Multiselect {
        options: Vec<ElicitationOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        custom: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<Vec<String>>,
    },
    External {
        url: String,
    },
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WireNumber {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    minimum: Option<ElicitationNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maximum: Option<ElicitationNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<ElicitationNumber>,
}

impl WireNumber {
    fn kind(self, integer: bool) -> ElicitationFieldKind {
        ElicitationFieldKind::Number { integer, minimum: self.minimum, maximum: self.maximum, default: self.default }
    }
}

impl From<WireFieldKind> for ElicitationFieldKind {
    fn from(wire: WireFieldKind) -> Self {
        match wire {
            WireFieldKind::String { rules, default, options: None, .. } => Self::Text { rules, default },
            WireFieldKind::String { rules, default, options: Some(options), custom } => {
                Self::SingleSelect { options, allow_custom: custom.unwrap_or(false), rules, default }
            }
            WireFieldKind::Number(number) => number.kind(false),
            WireFieldKind::Integer(number) => number.kind(true),
            WireFieldKind::Boolean { default } => Self::Boolean { default },
            WireFieldKind::Multiselect { options, custom, min_items, max_items, default } => {
                Self::MultiSelect { options, allow_custom: custom.unwrap_or(false), min_items, max_items, default }
            }
            WireFieldKind::External { url } => Self::External { url },
            WireFieldKind::Unsupported => Self::Unsupported,
        }
    }
}

impl From<ElicitationFieldKind> for WireFieldKind {
    fn from(kind: ElicitationFieldKind) -> Self {
        match kind {
            ElicitationFieldKind::Text { rules, default } => {
                Self::String { rules, default, options: None, custom: None }
            }
            ElicitationFieldKind::SingleSelect { options, allow_custom, rules, default } => {
                Self::String { rules, default, options: Some(options), custom: allow_custom.then_some(true) }
            }
            ElicitationFieldKind::Number { integer, minimum, maximum, default } => {
                let number = WireNumber { minimum, maximum, default };
                if integer { Self::Integer(number) } else { Self::Number(number) }
            }
            ElicitationFieldKind::Boolean { default } => Self::Boolean { default },
            ElicitationFieldKind::MultiSelect { options, allow_custom, min_items, max_items, default } => {
                Self::Multiselect { options, custom: allow_custom.then_some(true), min_items, max_items, default }
            }
            ElicitationFieldKind::External { url } => Self::External { url },
            ElicitationFieldKind::Unsupported => Self::Unsupported,
        }
    }
}

const fn is_false(value: &bool) -> bool {
    !*value
}

/// One field of a prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationField {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Must be answered while it is active.
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// Neither shown nor answered; the engine uses its default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Conditions that must all hold for the field to be active.
    #[serde(default, rename = "when", skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<ElicitationCondition>,
    #[serde(flatten)]
    pub kind: ElicitationFieldKind,
}

/// A question waiting for the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationPrompt {
    pub id: ElicitationRequestId,
    #[serde(rename = "sessionID")]
    pub owner: ElicitationOwner,
    pub title: String,
    pub fields: Vec<ElicitationField>,
}

/// How a prompt ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ElicitationResolution {
    /// The user answered.
    Submitted { answer: ElicitationAnswer },
    /// The user declined, or the asker took the question back; `message` says why, when it is known.
    Cancelled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// Nobody answered while the asker waited.
    TimedOut,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The form of `packages/ui-mac/src/renderer/features/session-dock/form-fields.test.ts`, with the
    /// other kinds and members `packages/schema/src/form.ts` defines.
    const FORM: &str = r#"{
        "id": "frm_01", "sessionID": "ses_01", "title": "部署到哪里？",
        "metadata": { "tool": { "callID": "call_1" } },
        "fields": [
            { "key": "mode", "type": "string", "required": true,
              "options": [{ "value": "a", "label": "A" }, { "value": "b", "label": "B", "description": "第二个" }] },
            { "key": "path", "type": "string", "when": [{ "key": "mode", "op": "eq", "value": "b" }],
              "format": "uri", "minLength": 1, "maxLength": 9, "pattern": "^/", "placeholder": "/", "default": "/x" },
            { "key": "tags", "type": "multiselect", "custom": true, "minItems": 1, "maxItems": 2, "default": ["x"],
              "options": [{ "value": "x", "label": "X" }] },
            { "key": "extra", "type": "boolean", "title": "更多", "description": "说明", "default": false,
              "when": [{ "key": "tags", "op": "neq", "value": "x" }] },
            { "key": "secret", "type": "string", "hidden": true },
            { "key": "count", "type": "integer", "minimum": 1, "maximum": 5, "default": 2 },
            { "key": "ratio", "type": "number", "minimum": -0.5 },
            { "key": "elicitation", "type": "external", "url": "https://example.com/authorize" }
        ]
    }"#;

    fn number(value: f64) -> ElicitationNumber {
        ElicitationNumber::new(value).unwrap()
    }

    #[test]
    fn an_engine_form_reads_as_typed_fields_and_is_written_back_the_same() {
        let prompt: ElicitationPrompt = serde_json::from_str(FORM).unwrap();
        assert_eq!(prompt.id.as_str(), "frm_01");
        assert_eq!(prompt.owner, ElicitationOwner::Session(SessionId::new("ses_01").unwrap()));
        assert_eq!(prompt.title, "部署到哪里？");
        let field = |key: &str| prompt.fields.iter().find(|field| field.key == key).unwrap();

        let ElicitationFieldKind::SingleSelect { options, allow_custom: false, .. } = &field("mode").kind else {
            panic!("a string with options is a selection of one: {:?}", field("mode"));
        };
        assert_eq!(options.iter().map(|option| option.label.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert!(field("mode").required && !field("path").required && field("secret").hidden);
        assert_eq!(
            field("path").kind,
            ElicitationFieldKind::Text {
                rules: ElicitationTextRules {
                    format: Some(ElicitationTextFormat::Uri),
                    min_length: Some(1),
                    max_length: Some(9),
                    pattern: Some(String::from("^/")),
                    placeholder: Some(String::from("/")),
                },
                default: Some(String::from("/x")),
            }
        );
        assert_eq!(
            field("extra").conditions,
            [ElicitationCondition {
                key: String::from("tags"),
                operator: ElicitationOperator::Differs,
                value: ElicitationValue::Text(String::from("x")),
            }]
        );
        assert!(matches!(
            field("tags").kind,
            ElicitationFieldKind::MultiSelect { allow_custom: true, min_items: Some(1), max_items: Some(2), .. }
        ));
        assert_eq!(field("extra").kind, ElicitationFieldKind::Boolean { default: Some(false) });
        assert_eq!(
            field("count").kind,
            ElicitationFieldKind::Number {
                integer: true,
                minimum: Some(number(1.0)),
                maximum: Some(number(5.0)),
                default: Some(number(2.0)),
            }
        );
        assert!(matches!(field("ratio").kind, ElicitationFieldKind::Number { integer: false, maximum: None, .. }));
        assert_eq!(
            field("elicitation").kind,
            ElicitationFieldKind::External { url: String::from("https://example.com/authorize") }
        );

        let written = serde_json::to_string(&prompt).unwrap();
        assert_eq!(serde_json::from_str::<ElicitationPrompt>(&written).unwrap(), prompt);
        for wire in [r#""sessionID":"ses_01""#, r#""type":"multiselect""#, r#""minItems":1"#, r#""op":"neq""#] {
            assert!(written.contains(wire), "{wire} is missing from {written}");
        }
    }

    #[test]
    fn a_kind_this_build_does_not_know_keeps_the_prompt_and_its_other_fields() {
        let prompt: ElicitationPrompt = serde_json::from_str(
            r##"{ "id": "frm_02", "sessionID": "global", "title": "t", "fields": [
                { "key": "c", "type": "color", "swatch": "#fff" }, { "key": "ok", "type": "boolean" }] }"##,
        )
        .unwrap();
        assert_eq!(prompt.owner, ElicitationOwner::Global);
        assert_eq!(serde_json::to_string(&prompt.owner).unwrap(), "\"global\"");
        assert_eq!(prompt.fields[0].kind, ElicitationFieldKind::Unsupported);
        assert_eq!(prompt.fields[1].kind, ElicitationFieldKind::Boolean { default: None });
    }

    #[test]
    fn answers_are_the_engines_untagged_values() {
        let answer: ElicitationAnswer = BTreeMap::from([
            (String::from("mode"), ElicitationValue::Text(String::from("演示"))),
            (String::from("ok"), ElicitationValue::Boolean(true)),
            (String::from("ratio"), ElicitationValue::Number(number(2.5))),
            (String::from("tags"), ElicitationValue::Selection(vec![String::from("x")])),
        ]);
        let wire = r#"{"mode":"演示","ok":true,"ratio":2.5,"tags":["x"]}"#;
        assert_eq!(serde_json::to_string(&answer).unwrap(), wire);
        assert_eq!(serde_json::from_str::<ElicitationAnswer>(wire).unwrap(), answer);
        assert!(serde_json::from_str::<ElicitationAnswer>(r#"{"nested":{"a":1}}"#).is_err());

        for (resolution, wire) in [
            (ElicitationResolution::Submitted { answer: BTreeMap::new() }, r#"{"kind":"submitted","answer":{}}"#),
            (ElicitationResolution::Cancelled { message: None }, r#"{"kind":"cancelled"}"#),
            (ElicitationResolution::TimedOut, r#"{"kind":"timed-out"}"#),
        ] {
            assert_eq!(serde_json::to_string(&resolution).unwrap(), wire);
            assert_eq!(serde_json::from_str::<ElicitationResolution>(wire).unwrap(), resolution);
        }
    }

    #[test]
    fn form_numbers_are_finite_and_equal_numbers_are_equal() {
        for refused in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(ElicitationNumber::new(refused), Err(NonFiniteNumber));
        }
        assert_eq!(number(-0.0), number(0.0));
        assert!(number(-1.0) < number(0.5));
    }
}
