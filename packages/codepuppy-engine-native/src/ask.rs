//! What the engine asks, in the types of the SDK.

use std::collections::BTreeMap;

use opencode_ai::providers::alibaba::AlibabaChatOptions;
use opencode_ai::providers::anthropic::AnthropicOptions;
use opencode_ai::providers::minimax::MiniMaxChatOptions;
use opencode_ai::providers::moonshot::MoonshotChatOptions;
use opencode_ai::providers::openai::OpenAiResponsesOptions;
use opencode_ai::providers::openai_compatible::OpenAiChatOptions;
use opencode_ai::providers::zai::ZaiChatOptions;
use opencode_ai::providers::{Alibaba, Meta, MiniMax, Moonshot, OpenAi, Zai, ZaiCodingPlan};
use opencode_ai::{
    AiError, AiErrorReason, Api, ApiOverrides, AuthSource, CachePolicy, Capabilities, Compatibility, HttpOptions,
    Message, Model, ModelDefinition, Provider, Request, SystemPart, TimeoutConfig, ToolChoice, ToolEntry, apis,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// One step, as `engine/ask.ts` writes it.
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
    /// Anthropic's API as other hosts have it: the headers of the engine are all it gets.
    #[serde(default)]
    pub plain: bool,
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
        // The SDK keeps most protocols behind the provider they are for. `build` takes everything else of the provider away.
        let of = |model: Model| model.api().clone();
        let id = self.id.as_str();
        let none = ModelDefinition::default();
        Ok(match self.protocol.as_str() {
            "openai-chat" => (apis::chat_completions(), chat_options(none, options)),
            "minimax-chat" => (
                of(MiniMax::from_env().chat(id)),
                chat_options(none, options).provider_options(typed::<MiniMaxChatOptions>(options)?),
            ),
            "moonshot-chat" => (
                of(Moonshot::from_env().chat(id)),
                chat_options(none, options).provider_options(typed::<MoonshotChatOptions>(options)?),
            ),
            "alibaba-chat" => (
                of(alibaba().chat(id)),
                chat_options(none, options).provider_options(typed::<AlibabaChatOptions>(options)?),
            ),
            "zai-chat" => (
                of(Zai::from_env().chat(id)),
                chat_options(none, options).provider_options(typed::<ZaiChatOptions>(options)?),
            ),
            "anthropic-messages" => (
                if self.plain { of(Moonshot::from_env().messages(id)) } else { apis::messages() },
                none.provider_options(typed::<AnthropicOptions>(options)?),
            ),
            "alibaba-messages" => (of(alibaba().messages(id)), budgetless(options)?),
            "zai-messages" => (of(ZaiCodingPlan::from_env().messages(id)), budgetless(options)?),
            "meta-messages" => {
                (of(Meta::from_env().messages(id)), none.provider_options(typed::<AnthropicOptions>(options)?))
            }
            "openai-responses" => {
                (of(OpenAi::from_env().responses(id)), none.provider_options(typed::<OpenAiResponsesOptions>(options)?))
            }
            other => {
                return Err(AiError::new(
                    AiErrorReason::Unsupported {
                        operation: "stream".into(),
                        provider: Some(self.provider.as_str().into()),
                        route: Some(self.api.clone()),
                    },
                    format!(
                        "The Rust AI SDK of this engine does not speak {other}, which {}/{} needs",
                        self.provider, self.api
                    ),
                ));
            }
        })
    }
}

/// Alibaba has no address of its own. `build` puts that of the engine here.
fn alibaba() -> Alibaba {
    Alibaba::from_base_url("http://alibaba.invalid")
}

/// Alibaba and Z.AI take a thought without the budget Anthropic asks for, so Anthropic's type cannot hold it.
fn budgetless(options: &Map<String, Value>) -> Result<ModelDefinition, AiError> {
    let mut options = options.clone();
    let mut thinking = ZaiChatOptions::default();
    thinking.thinking = options.remove("thinking");
    Ok(ModelDefinition::default().provider_options(typed::<AnthropicOptions>(&options)?).provider_options(thinking))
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
