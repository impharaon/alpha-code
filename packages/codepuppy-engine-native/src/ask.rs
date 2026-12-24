//! What the engine asks, in the types of the SDK.

use std::collections::BTreeMap;

use opencode_ai::providers::anthropic::AnthropicOptions;
use opencode_ai::providers::minimax::MiniMaxChatOptions;
use opencode_ai::providers::moonshot::MoonshotChatOptions;
use opencode_ai::providers::openai_compatible::OpenAiChatOptions;
use opencode_ai::providers::{MiniMax, Moonshot};
use opencode_ai::{
    AiError, AiErrorReason, Api, ApiOverrides, AuthSource, CachePolicy, Capabilities, Compatibility, HttpOptions,
    Message, Model, ModelDefinition, Provider, Request, SystemPart, TimeoutConfig, ToolChoice, ToolEntry, apis,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// One step, as `engine/wire.ts` writes it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    /// Names the call on both sides. No other open call has it.
    pub call_id: String,
    pub model: AskedModel,
    pub request: AskedRequest,
}

/// The model the engine resolved, its layers of settings already merged.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskedModel {
    pub id: String,
    pub provider: String,
    /// The id of the wire protocol, the same in both SDKs.
    pub protocol: String,
    /// The name of the API, for errors.
    pub api: String,
    #[serde(default)]
    pub base_url: Option<String>,
    pub metadata_key: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub compatibility: Compatibility,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskedRequest {
    pub system: Vec<SystemPart>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolEntry>,
    pub tool_choice: Option<ToolChoice>,
    pub max_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u64>,
    pub frequency_penalty: Option<f64>,
    pub presence_penalty: Option<f64>,
    pub seed: Option<i64>,
    pub stop: Option<Vec<String>>,
    pub cache: Option<CachePolicy>,
    pub affinity: Option<String>,
    #[serde(default)]
    pub include_raw: bool,
    /// The provider options the protocol has a field for. The engine adds the others to the body.
    #[serde(default)]
    pub options: Map<String, Value>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
}

impl Ask {
    /// The request as the SDK takes it: no credential, no environment, no deadline of its own.
    pub fn into_request(self) -> Result<Request, AiError> {
        let Self { model, request, .. } = self;
        let model = model.build(&request.options)?;
        let mut http = HttpOptions::default();
        // The engine's executor holds the time limits. A limit here would also need a runtime for its timer.
        http.timeout = Some(TimeoutConfig::disabled());
        http.headers = request.headers;
        http.query = request.query;
        let mut out = Request::messages(model, request.messages).http(http);
        out.system = request.system;
        out.tools = request.tools;
        out.tool_choice = request.tool_choice;
        out.max_tokens = request.max_tokens;
        out.temperature = request.temperature;
        out.top_p = request.top_p;
        out.top_k = request.top_k;
        out.frequency_penalty = request.frequency_penalty;
        out.presence_penalty = request.presence_penalty;
        out.seed = request.seed;
        out.stop = request.stop;
        out.cache = request.cache;
        out.affinity = request.affinity;
        out.include_raw = request.include_raw;
        Ok(out)
    }
}

impl AskedModel {
    fn build(self, options: &Map<String, Value>) -> Result<Model, AiError> {
        let (api, definition) = self.api(options)?;
        let api = api.with(|own| {
            // The engine has merged the settings of the API into the model, so none of the SDK's own may add to them.
            *own = ApiOverrides::default();
            own.metadata_key = Some(self.metadata_key);
            own.query = self.query;
            own.capabilities = self.capabilities;
            own.compatibility = self.compatibility;
        });
        let mut provider = Provider::builder(self.provider).auth(AuthSource::None).api(api);
        if let Some(base_url) = self.base_url {
            provider = provider.base_url(base_url);
        }
        provider.build()?.try_model_with(self.id, definition)
    }

    /// The SDK's implementation of the protocol, and the options its fields take.
    fn api(&self, options: &Map<String, Value>) -> Result<(Api, ModelDefinition), AiError> {
        let none = ModelDefinition::default();
        match self.protocol.as_str() {
            "openai-chat" => Ok((apis::chat_completions(), chat_options(none, options))),
            // The SDK keeps these two protocols behind the provider they are for.
            "minimax-chat" => Ok((
                MiniMax::from_env().no_auth().chat(self.id.as_str()).api().clone(),
                chat_options(none, options).provider_options(typed::<MiniMaxChatOptions>(options)?),
            )),
            "moonshot-chat" => Ok((
                Moonshot::from_env().no_auth().chat(self.id.as_str()).api().clone(),
                chat_options(none, options).provider_options(typed::<MoonshotChatOptions>(options)?),
            )),
            "anthropic-messages" => Ok((apis::messages(), none.provider_options(typed::<AnthropicOptions>(options)?))),
            other => Err(AiError::new(
                AiErrorReason::Unsupported {
                    operation: "stream".into(),
                    provider: Some(self.provider.as_str().into()),
                    route: Some(self.api.clone()),
                },
                format!(
                    "The Rust AI SDK of this engine does not speak {other}, which {}/{} needs",
                    self.provider, self.api
                ),
            )),
        }
    }
}

fn typed<T: DeserializeOwned>(options: &Map<String, Value>) -> Result<T, AiError> {
    serde_json::from_value(Value::Object(options.clone()))
        .map_err(|error| AiError::invalid_request(format!("Invalid provider options: {error}")))
}

/// Chat options are read one at a time, so a malformed one is left out and does not cost the others.
fn chat_options(definition: ModelDefinition, options: &Map<String, Value>) -> ModelDefinition {
    options.iter().fold(definition, |definition, (key, value)| {
        let one = Map::from_iter([(key.clone(), value.clone())]);
        match typed::<OpenAiChatOptions>(&one) {
            Ok(option) => definition.provider_options(option),
            Err(_) => definition,
        }
    })
}
