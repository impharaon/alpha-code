//! Whether a model service answers with a key: the smallest question there is, one word to one model
//! (`packages/ui-mac/src/main/provider-test.ts`). It goes straight to the service the user has set up,
//! never through the platform, and nothing of the answer is kept.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::Redacted;
use serde_json::{Value, json};

use crate::network::http::{HttpExchangePort, HttpRequest, HttpUrl, HttpVerb, RequestError, TransportFailure};

/// How long a service has to answer.
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(12);
/// The version of its interface a service of the Anthropic kind is asked in.
const ANTHROPIC_VERSION: &str = "2023-06-01";
/// How much of what a service said is told, in characters.
const SAID_MAX: usize = 160;

/// What stands where a service repeated the key.
const KEY_DOTS: &str = "••••";

/// The interface a model service has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelApi {
    OpenAi,
    Anthropic,
}

/// The service that is asked, and with what.
#[derive(Clone, Debug)]
pub struct ProbeTarget {
    pub api: ModelApi,
    pub base_url: String,
    pub model: String,
    pub key: Redacted<String>,
}

/// Why a service did not answer as it should.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProbeFailure {
    #[error("the address is not one a key is sent to: {0}")]
    Address(RequestError),
    #[error("the key cannot stand in a request")]
    Key,
    #[error("the service did not answer in time")]
    Timeout,
    #[error("the service could not be reached")]
    Unreachable,
    /// What it answered instead of the answer of a model, whatever the status. As much of it as is told, without
    /// the key it was asked with.
    #[error("the service answered with status {status}")]
    Refused { status: u16, said: String },
}

/// Asks model services.
pub struct ServiceProbe {
    http: Arc<dyn HttpExchangePort>,
    timeout: Duration,
}

impl fmt::Debug for ServiceProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceProbe").finish_non_exhaustive()
    }
}

impl ServiceProbe {
    pub fn new(http: Arc<dyn HttpExchangePort>) -> Self {
        Self { http, timeout: DEFAULT_PROBE_TIMEOUT }
    }

    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How long the service took to have the model answer.
    pub fn ask(&self, target: ProbeTarget) -> Result<Duration, ProbeFailure> {
        let ProbeTarget { api, base_url, model, key } = target;
        let sent = key.clone();
        let path = match api {
            ModelApi::OpenAi => "chat/completions",
            ModelApi::Anthropic => "messages",
        };
        let url =
            HttpUrl::parse(&format!("{}/{path}", base_url.trim_end_matches('/'))).map_err(ProbeFailure::Address)?;
        let question = json!({ "model": model, "max_tokens": 1, "messages": [{ "role": "user", "content": "ping" }] });
        let request = HttpRequest::new(HttpVerb::Post, url, self.timeout)
            .header("Content-Type", "application/json")
            .and_then(|request| match api {
                ModelApi::OpenAi => request.bearer(key),
                ModelApi::Anthropic => request.header("anthropic-version", ANTHROPIC_VERSION)?.api_key(key),
            })
            .map_err(|_| ProbeFailure::Key)?
            .body(question.to_string().into_bytes());
        let asked = Instant::now();
        let response = self.http.exchange(&request).map_err(|failure| match failure {
            TransportFailure::Timeout => ProbeFailure::Timeout,
            _ => ProbeFailure::Unreachable,
        })?;
        let took = asked.elapsed();
        let said = String::from_utf8_lossy(&response.body);
        if (200..300).contains(&response.status) && has_answered(api, &said) {
            return Ok(took);
        }
        let said = without_key(&said, sent.expose_secret());
        Err(ProbeFailure::Refused { status: response.status, said: said.chars().take(SAID_MAX).collect() })
    }
}

/// Whether `said` holds what a model answered in `api`, in one piece or in events, and no error. Some services say
/// no with a status that says yes.
fn has_answered(api: ModelApi, said: &str) -> bool {
    let events: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("data:")).collect();
    let parts = if events.is_empty() { vec![said] } else { events };
    let parts: Vec<Value> = parts.into_iter().filter_map(|part| serde_json::from_str(part).ok()).collect();
    let is_error = |part: &Value| !part["error"].is_null() || part["type"] == "error";
    let is_answer = |part: &Value| match api {
        ModelApi::OpenAi => part["choices"].as_array().is_some_and(|choices| choices.iter().any(Value::is_object)),
        ModelApi::Anthropic => part["content"].is_array() || part["message"]["content"].is_array(),
    };
    !parts.iter().any(is_error) && parts.iter().any(is_answer)
}

/// `said` without `key`, as it is or as it stands in JSON.
fn without_key(said: &str, key: &str) -> String {
    let quoted = json!(key).to_string();
    let quoted = quoted.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(key);
    let ways = [quoted.replace('/', "\\/"), quoted.to_owned(), key.to_owned()];
    ways.iter().filter(|way| !way.is_empty()).fold(said.to_owned(), |said, way| said.replace(way.as_str(), KEY_DOTS))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::network::SystemHttpClient;
    use crate::network::test_server::{Reply, TestServer, closed_port};

    /// The two requests, answers and addresses of `packages/ui-mac/src/main/provider-test.fast.test.ts`.
    #[test]
    fn a_service_is_asked_one_word_in_its_own_interface_and_its_answer_is_told() {
        let server = TestServer::start(vec![
            Reply::json(200, r#"{"choices":[{"message":{"role":"assistant","content":""}}],"error":null}"#),
            Reply::json(200, r#"{"type":"message","role":"assistant","content":[]}"#),
            Reply::json(401, "err"),
            Reply::json(500, ""),
            Reply::Hang,
        ]);
        let probe = ServiceProbe::new(Arc::new(SystemHttpClient::default())).with_timeout(Duration::from_millis(300));
        let target = |api, base_url: String| ProbeTarget {
            api,
            base_url,
            model: String::from("deepseek-chat"),
            key: Redacted::new(String::from("sk-raw")),
        };
        probe.ask(target(ModelApi::OpenAi, format!("{}/v1", server.base()))).unwrap();
        let received = server.next_request();
        assert_eq!(received.request_line(), "POST /v1/chat/completions HTTP/1.1");
        assert_eq!(received.header("authorization").as_deref(), Some("Bearer sk-raw"));
        assert_eq!(received.header("content-type").as_deref(), Some("application/json"));
        let question: Value = serde_json::from_slice(&received.body).unwrap();
        let expected =
            json!({ "model": "deepseek-chat", "max_tokens": 1, "messages": [{ "role": "user", "content": "ping" }] });
        assert_eq!(question, expected);

        probe.ask(target(ModelApi::Anthropic, format!("{}/v1//", server.base()))).unwrap();
        let received = server.next_request();
        assert_eq!(received.request_line(), "POST /v1/messages HTTP/1.1");
        assert_eq!(received.header("x-api-key").as_deref(), Some("sk-raw"));
        assert_eq!(received.header("anthropic-version").as_deref(), Some("2023-06-01"));
        assert_eq!(received.header("authorization"), None);

        let ask = || probe.ask(target(ModelApi::OpenAi, server.base()));
        assert_eq!(ask(), Err(ProbeFailure::Refused { status: 401, said: String::from("err") }));
        assert_eq!(ask(), Err(ProbeFailure::Refused { status: 500, said: String::new() }));
        assert_eq!(ask(), Err(ProbeFailure::Timeout));
        let nobody = target(ModelApi::OpenAi, format!("http://127.0.0.1:{}", closed_port()));
        assert_eq!(probe.ask(nobody), Err(ProbeFailure::Unreachable));
        let plain = target(ModelApi::OpenAi, String::from("http://llm.corp.example/v1"));
        assert_eq!(probe.ask(plain), Err(ProbeFailure::Address(RequestError::InsecureScheme)));
        let open = target(ModelApi::Anthropic, server.base());
        assert!(!format!("{open:?}").contains("sk-raw"), "a target never shows its key");
    }

    /// The status says yes, and only what stands in the answer says whether a model answered.
    #[test]
    fn a_service_passes_only_with_the_answer_of_a_model_whatever_its_status_is() {
        let (openai, anthropic) = (ModelApi::OpenAi, ModelApi::Anthropic);
        let answers = [
            (openai, r#"{"choices":[{"index":0,"message":{"content":"p"},"finish_reason":"length"}]}"#),
            // Some answer in events whether they are asked to or not.
            (
                openai,
                "data: {\"choices\":[]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"p\"}}]}\n\ndata: [DONE]\n\n",
            ),
            (anthropic, r#"{"type":"message","content":[{"type":"text","text":"p"}],"stop_reason":"max_tokens"}"#),
            (anthropic, "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"content\":[]}}\n\n"),
        ];
        let refusals = [
            (openai, r#"{"error":{"code":"model_not_found","message":"no such model"}}"#),
            (openai, r#"{"choices":null,"base_resp":{"status_code":1004,"status_msg":"login fail"}}"#),
            (openai, "data: {\"error\":{\"message\":\"out of quota\"}}\n\n"),
            (openai, r#"{"choices":[]}"#),
            (openai, r#"{"choices":[null]}"#),
            (openai, "{}"),
            (openai, "<html><title>Sign in</title></html>"),
            (openai, ""),
            (openai, r#"{"type":"message","content":[{"type":"text","text":"p"}]}"#),
            (anthropic, r#"{"type":"error","error":{"type":"not_found_error","message":"model: m"}}"#),
            (anthropic, r#"{"type":"error","message":"bad request"}"#),
            (anthropic, "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}\n\n"),
            (anthropic, r#"{"choices":[{"message":{"content":"p"}}]}"#),
            (anthropic, "{}"),
        ];
        let leak = r#"{"error":{"message":"invalid key sk-raw"}}"#;
        let replies = answers
            .iter()
            .chain(&refusals)
            .map(|(_, body)| Reply::json(200, body))
            .chain([Reply::json(200, leak)])
            .collect();
        let server = TestServer::start(replies);
        let probe = ServiceProbe::new(Arc::new(SystemHttpClient::default()));
        let ask = |api| {
            let key = Redacted::new(String::from("sk-raw"));
            probe.ask(ProbeTarget { api, base_url: server.base(), model: String::from("m"), key })
        };
        for (api, body) in answers {
            assert!(ask(api).is_ok(), "{api:?} {body}");
        }
        for (api, body) in refusals {
            assert_eq!(ask(api), Err(ProbeFailure::Refused { status: 200, said: body.to_owned() }), "{api:?}");
        }
        let leaked = ask(openai).unwrap_err();
        assert!(!format!("{leaked:?}").contains("sk-raw"), "{leaked:?}");
        assert_eq!(
            leaked,
            ProbeFailure::Refused {
                status: 200, said: String::from(r#"{"error":{"message":"invalid key ••••"}}"#)
            }
        );
    }

    /// Some services repeat the key they refuse. It is taken out before what they said is cut to its length.
    #[test]
    fn a_service_that_repeats_the_key_is_told_without_it() {
        let long = "x".repeat(SAID_MAX - 4);
        let server = TestServer::start(vec![
            Reply::json(401, r#"{"error":"invalid api key: sk/raw\"1"}"#),
            Reply::json(403, r#"{"error":"sk\/raw\"1 and Bearer sk/raw\"1"}"#),
            Reply::json(400, format!("{long}sk/raw\"1").leak()),
        ]);
        let probe = ServiceProbe::new(Arc::new(SystemHttpClient::default()));
        let cut = format!("{long}••••");
        for told in [r#"{"error":"invalid api key: ••••"}"#, r#"{"error":"•••• and Bearer ••••"}"#, &cut]
        {
            let key = Redacted::new(String::from("sk/raw\"1"));
            let target = ProbeTarget { api: ModelApi::OpenAi, base_url: server.base(), model: String::from("m"), key };
            let refused = probe.ask(target).unwrap_err();
            assert!(!format!("{refused:?}").contains("raw"), "{refused:?}");
            assert!(matches!(&refused, ProbeFailure::Refused { said, .. } if said == told), "{refused:?}");
        }
    }
}
