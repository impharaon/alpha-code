//! `CustomProvidersDocumentV1`: the custom provider truth file, checked and written exactly as the
//! published reader and writer do (`packages/ui-mac/src/main/custom-provider-truth.ts`,
//! `custom-provider-truth-write.ts`): version 1, no key beyond the known ones (a secret never lives
//! here), unique ids, and the fixed key order and final newline the writer produces.

use serde::Serialize;
use serde_json::{Map, Value};

/// `v` of the document this build reads and writes.
pub const CUSTOM_PROVIDERS_VERSION: u64 = 1;

const TOP_KEYS: [&str; 2] = ["v", "providers"];
const RECORD_KEYS: [&str; 6] = ["id", "name", "compat", "baseURL", "models", "imageInput"];

/// The wire protocol a custom endpoint speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomProviderCompat {
    Openai,
    Anthropic,
}

impl CustomProviderCompat {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "openai" => Some(Self::Openai),
            "anthropic" => Some(Self::Anthropic),
            _ => None,
        }
    }
}

/// One custom endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct CustomProviderRecordV1 {
    pub id: String,
    pub name: String,
    pub compat: CustomProviderCompat,
    #[serde(rename = "baseURL")]
    pub base_url: String,
    pub models: Vec<String>,
    /// Models the user declared can see images, a subset of `models`; empty when none can.
    #[serde(rename = "imageInput", skip_serializing_if = "Vec::is_empty")]
    pub image_input: Vec<String>,
}

/// The whole document, in the user's order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CustomProvidersDocumentV1 {
    pub providers: Vec<CustomProviderRecordV1>,
}

/// Why a document is not a valid custom provider truth file. No variant carries a stored value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum CustomProvidersInvalid {
    #[error("the document is not JSON")]
    NotJson,
    #[error("the document is not a JSON object")]
    NotAnObject,
    #[error("the document has an unsupported version")]
    UnsupportedVersion,
    #[error("the document has an unexpected top-level key")]
    UnexpectedTopLevelKey,
    #[error("`providers` is not an array")]
    ProvidersNotAnArray,
    #[error("a provider is not an object")]
    RecordNotAnObject,
    #[error("a provider has an unexpected key (secrets never live here)")]
    UnexpectedRecordKey,
    #[error("a provider id is empty")]
    EmptyId,
    #[error("a provider name is empty")]
    EmptyName,
    #[error("a provider compat is neither openai nor anthropic")]
    UnknownCompat,
    #[error("a provider base URL is not a URL")]
    BaseUrlNotUrl,
    #[error("a provider has no models")]
    NoModels,
    #[error("a provider model name is empty")]
    EmptyModel,
    #[error("a provider's image input list is empty")]
    EmptyImageInput,
    #[error("an image input model is not one of the provider's models")]
    ImageInputNotAModel,
    #[error("an image input model is listed twice")]
    DuplicateImageInput,
    #[error("two providers share an id")]
    DuplicateId,
}

fn non_empty_string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|text| !text.is_empty())
}

/// The WHATWG URL parser's acceptance for the absolute URLs a base URL is: a scheme, then a host for
/// the special schemes that need one. Whitespace and control characters are refused.
fn parses_as_url(text: &str) -> bool {
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((scheme, rest)) = text.split_once(':') else { return false };
    let mut chars = scheme.chars();
    let scheme_valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_valid {
        return false;
    }
    let needs_host = ["http", "https", "ws", "wss", "ftp"].iter().any(|special| scheme.eq_ignore_ascii_case(special));
    if !needs_host {
        return true;
    }
    let authority = rest.trim_start_matches(['/', '\\']);
    let host_end = authority.find(['/', '\\', '?', '#']).unwrap_or(authority.len());
    let authority = authority.get(..host_end).unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = if host.starts_with('[') { host } else { host.split_once(':').map_or(host, |(host, _)| host) };
    !host.is_empty()
}

fn record(entry: &Value) -> Result<CustomProviderRecordV1, CustomProvidersInvalid> {
    let Value::Object(entry) = entry else { return Err(CustomProvidersInvalid::RecordNotAnObject) };
    if entry.keys().any(|key| !RECORD_KEYS.contains(&key.as_str())) {
        return Err(CustomProvidersInvalid::UnexpectedRecordKey);
    }
    let id = non_empty_string(entry.get("id")).ok_or(CustomProvidersInvalid::EmptyId)?;
    let name = non_empty_string(entry.get("name")).ok_or(CustomProvidersInvalid::EmptyName)?;
    let compat = entry
        .get("compat")
        .and_then(Value::as_str)
        .and_then(CustomProviderCompat::parse)
        .ok_or(CustomProvidersInvalid::UnknownCompat)?;
    let base_url = entry
        .get("baseURL")
        .and_then(Value::as_str)
        .filter(|url| parses_as_url(url))
        .ok_or(CustomProvidersInvalid::BaseUrlNotUrl)?;
    let models = strings(entry, "models", CustomProvidersInvalid::NoModels, CustomProvidersInvalid::EmptyModel)?;
    let image_input = match entry.get("imageInput") {
        None => Vec::new(),
        Some(_) => strings(
            entry,
            "imageInput",
            CustomProvidersInvalid::EmptyImageInput,
            CustomProvidersInvalid::ImageInputNotAModel,
        )?,
    };
    let record = CustomProviderRecordV1 {
        id: id.to_owned(),
        name: name.to_owned(),
        compat,
        base_url: base_url.to_owned(),
        models,
        image_input,
    };
    check_image_input(&record)?;
    Ok(record)
}

/// A non-empty array of non-empty strings at `field`: `empty` when it is not, `bad_item` for an item
/// that is not a non-empty string.
fn strings(
    entry: &Map<String, Value>,
    field: &str,
    empty: CustomProvidersInvalid,
    bad_item: CustomProvidersInvalid,
) -> Result<Vec<String>, CustomProvidersInvalid> {
    let Some(Value::Array(items)) = entry.get(field) else { return Err(empty) };
    if items.is_empty() {
        return Err(empty);
    }
    items.iter().map(|item| non_empty_string(Some(item)).map(str::to_owned).ok_or(bad_item)).collect()
}

fn check_image_input(record: &CustomProviderRecordV1) -> Result<(), CustomProvidersInvalid> {
    for (index, model) in record.image_input.iter().enumerate() {
        if !record.models.contains(model) {
            return Err(CustomProvidersInvalid::ImageInputNotAModel);
        }
        if record.image_input[..index].contains(model) {
            return Err(CustomProvidersInvalid::DuplicateImageInput);
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Wire<'a> {
    v: u64,
    providers: &'a [CustomProviderRecordV1],
}

impl CustomProvidersDocumentV1 {
    /// Reads a document as the published reader does; any deviation is refused, never repaired.
    pub fn decode(bytes: &[u8]) -> Result<Self, CustomProvidersInvalid> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| CustomProvidersInvalid::NotJson)?;
        let Value::Object(document) = value else { return Err(CustomProvidersInvalid::NotAnObject) };
        if document.get("v").and_then(Value::as_u64) != Some(CUSTOM_PROVIDERS_VERSION) {
            return Err(CustomProvidersInvalid::UnsupportedVersion);
        }
        if document.keys().any(|key| !TOP_KEYS.contains(&key.as_str())) {
            return Err(CustomProvidersInvalid::UnexpectedTopLevelKey);
        }
        let Some(Value::Array(entries)) = document.get("providers") else {
            return Err(CustomProvidersInvalid::ProvidersNotAnArray);
        };
        let providers = entries.iter().map(record).collect::<Result<Vec<_>, _>>()?;
        let decoded = Self { providers };
        decoded.validate()?;
        Ok(decoded)
    }

    /// The checks the published writer runs before it writes.
    pub fn validate(&self) -> Result<(), CustomProvidersInvalid> {
        for (index, provider) in self.providers.iter().enumerate() {
            if provider.id.is_empty() {
                return Err(CustomProvidersInvalid::EmptyId);
            }
            if provider.name.is_empty() {
                return Err(CustomProvidersInvalid::EmptyName);
            }
            if !parses_as_url(&provider.base_url) {
                return Err(CustomProvidersInvalid::BaseUrlNotUrl);
            }
            if provider.models.is_empty() {
                return Err(CustomProvidersInvalid::NoModels);
            }
            if provider.models.iter().any(String::is_empty) {
                return Err(CustomProvidersInvalid::EmptyModel);
            }
            check_image_input(provider)?;
            if self.providers[..index].iter().any(|earlier| earlier.id == provider.id) {
                return Err(CustomProvidersInvalid::DuplicateId);
            }
        }
        Ok(())
    }

    /// The bytes the published writer produces for this document: `{"v":1,"providers":[...]}` with
    /// each record's keys in the fixed order, `imageInput` only when non-empty, and a final newline.
    pub fn encode(&self) -> Result<Vec<u8>, CustomProvidersInvalid> {
        self.validate()?;
        let mut bytes = serde_json::to_vec(&Wire { v: CUSTOM_PROVIDERS_VERSION, providers: &self.providers })
            .map_err(|_| CustomProvidersInvalid::NotJson)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn local() -> CustomProviderRecordV1 {
        CustomProviderRecordV1 {
            id: String::from("local"),
            name: String::from("本机 Ollama"),
            compat: CustomProviderCompat::Openai,
            base_url: String::from("http://localhost:11434/v1"),
            models: vec![String::from("qwen3"), String::from("llava")],
            image_input: vec![String::from("llava")],
        }
    }

    #[test]
    fn every_deviation_the_published_reader_refuses_is_refused() {
        let ok = r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"anthropic","baseURL":"https://x.example/v1","models":["m"]}]}"#;
        assert!(CustomProvidersDocumentV1::decode(ok.as_bytes()).is_ok());
        let cases = [
            ("{not json", CustomProvidersInvalid::NotJson),
            ("[]", CustomProvidersInvalid::NotAnObject),
            (r#"{"v":2,"providers":[]}"#, CustomProvidersInvalid::UnsupportedVersion),
            (r#"{"v":1,"providers":[],"extra":1}"#, CustomProvidersInvalid::UnexpectedTopLevelKey),
            (r#"{"v":1,"providers":{}}"#, CustomProvidersInvalid::ProvidersNotAnArray),
            (r#"{"v":1,"providers":[1]}"#, CustomProvidersInvalid::RecordNotAnObject),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://x.example","models":["m"],"apiKey":"k"}]}"#,
                CustomProvidersInvalid::UnexpectedRecordKey,
            ),
            (
                r#"{"v":1,"providers":[{"id":"","name":"A","compat":"openai","baseURL":"https://x.example","models":["m"]}]}"#,
                CustomProvidersInvalid::EmptyId,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"gemini","baseURL":"https://x.example","models":["m"]}]}"#,
                CustomProvidersInvalid::UnknownCompat,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"x.example/v1","models":["m"]}]}"#,
                CustomProvidersInvalid::BaseUrlNotUrl,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://","models":["m"]}]}"#,
                CustomProvidersInvalid::BaseUrlNotUrl,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://x.example","models":[]}]}"#,
                CustomProvidersInvalid::NoModels,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://x.example","models":["m"],"imageInput":[]}]}"#,
                CustomProvidersInvalid::EmptyImageInput,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://x.example","models":["m"],"imageInput":["n"]}]}"#,
                CustomProvidersInvalid::ImageInputNotAModel,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://x.example","models":["m"],"imageInput":["m","m"]}]}"#,
                CustomProvidersInvalid::DuplicateImageInput,
            ),
            (
                r#"{"v":1,"providers":[{"id":"a","name":"A","compat":"openai","baseURL":"https://x.example","models":["m"]},{"id":"a","name":"B","compat":"openai","baseURL":"https://y.example","models":["m"]}]}"#,
                CustomProvidersInvalid::DuplicateId,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(CustomProvidersDocumentV1::decode(text.as_bytes()), Err(expected), "{text}");
        }
    }

    #[test]
    fn encoding_is_the_published_writers_bytes_and_round_trips() {
        let document = CustomProvidersDocumentV1 {
            providers: vec![
                local(),
                CustomProviderRecordV1 { id: String::from("b"), image_input: Vec::new(), ..local() },
            ],
        };
        let bytes = document.encode().unwrap();
        assert_eq!(
            String::from_utf8(bytes.clone()).unwrap(),
            concat!(
                r#"{"v":1,"providers":[{"id":"local","name":"本机 Ollama","compat":"openai","baseURL":"http://localhost:11434/v1","models":["qwen3","llava"],"imageInput":["llava"]},"#,
                r#"{"id":"b","name":"本机 Ollama","compat":"openai","baseURL":"http://localhost:11434/v1","models":["qwen3","llava"]}]}"#,
                "\n"
            )
        );
        assert_eq!(CustomProvidersDocumentV1::decode(&bytes), Ok(document));
        let duplicate = CustomProvidersDocumentV1 { providers: vec![local(), local()] };
        assert_eq!(duplicate.encode(), Err(CustomProvidersInvalid::DuplicateId), "an invalid list is never written");
    }
}
