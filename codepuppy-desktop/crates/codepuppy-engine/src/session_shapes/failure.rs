//! What the engine, the platform and whoever serves a model say of something that failed, and what that means for the
//! user. The rules are those of the released client (`turnErrorOf` and `turnErrorCauseOf` of `timeline-model.ts`,
//! `platformFailureOf` of `allowance-presentation.ts`, `egress-denial.ts`), which goes by codes and never by the words of
//! a service. One thing the engine keeps from us: it knows that a chat became too long and reports any wrong request, so
//! that is told here by the words it knows it by itself (`packages/ai/src/provider-error.ts`).

use codepuppy_contracts::session::{FailureCause, KeptIn, NetLayer};
use codepuppy_platform::release_manifest::parse_rfc3339;
use codepuppy_session::timeline::TurnErrorPart;
use codepuppy_session::tool_result;
use serde_json::Value;

use super::text;

/// How the proxy of this app begins what it says of a connection it did not open (`denial_line` of `proxy.rs`).
const KEPT_IN: &str = "alpha egress policy: ";
/// What it says then for the reasons that are the user's, or that the user can do something about.
const REASONS: [(&str, KeptIn); 4] = [
    ("the user denied this connection", KeptIn::ByTheUser),
    ("the destination is not a public address", KeptIn::NotPublic),
    ("the connection failed because nobody decided", KeptIn::NotAnswered),
    ("the connection failed because conversation approval is unavailable", KeptIn::NotAsked),
];
/// By what the engine knows itself that a chat is too long, the most of what services say today.
const CHAT_FULL: [&str; 12] = [
    "context_length_exceeded",
    "model_context_window_exceeded",
    "context window exceed",
    "context length exceeded",
    "maximum context length",
    "prompt is too long",
    "prompt too long",
    "prompt exceeds max length",
    "exceeds the context window",
    "exceeds the available context size",
    "input is too long for requested model",
    "reduce the length of the messages",
];

/// The `error` of a turn or of one of its steps.
pub(crate) fn of_turn(error: &Value) -> TurnErrorPart {
    let kind = text(error, "type").unwrap_or_default();
    let status = error.get("status").and_then(Value::as_u64);
    let body = error.get("response").and_then(|response| text(response, "body")).unwrap_or_default();
    let told = text(error, "message").unwrap_or_default();
    let (named, message) = named(told).map_or((None, told), |(code, host, rest)| (Some((code, host)), rest));
    let layer = named.and_then(|(code, host)| Some((NetLayer::of_code(code)?, host)));
    let cause = kept_in(told).or_else(|| kept_in(body)).or_else(|| match layer {
        Some((layer, host)) => Some(FailureCause::Net { layer, host: host.map(str::to_owned) }),
        None if kind == "provider.transport" => Some(FailureCause::BrokeOff),
        None => of_platform(message, body).or_else(|| of_service(kind, status, message, body)),
    });
    let code = [Some(kind.to_owned()).filter(|kind| !kind.is_empty()), status.map(|status| status.to_string())];
    let code = code.into_iter().flatten().collect::<Vec<_>>().join(" ");
    TurnErrorPart { message: tool_result::said_of_failure(message), code, cause }
}

/// Why a call of a tool failed, by its `words` and by what the policy wrote of the connection into its `metadata`
/// (`attachNetFailure`). Of a tool that is not `is_ours` only the engine speaks, which asks before it runs one.
pub(super) fn of_call(
    words: &str,
    metadata: Option<&Value>,
    input: Option<&Value>,
    is_ours: bool,
) -> Option<FailureCause> {
    if not_answered(words) {
        return Some(FailureCause::NotAnswered);
    }
    if !is_ours {
        return None;
    }
    kept_in(words).or_else(|| {
        let layer = text(metadata?.get("codepuppyNetFailure")?, "layer")?;
        let host = input.and_then(|input| text(input, "url")).and_then(host_of);
        Some(FailureCause::Net { layer: NetLayer::of_code(layer)?, host })
    })
}

/// Whether it was to be allowed and the time for that passed (`packages/core/src/permission.ts`).
fn not_answered(words: &str) -> bool {
    let waited =
        words.strip_prefix("审批请求等待 ").map(|rest| rest.trim_start_matches(|digit: char| digit.is_ascii_digit()));
    waited.is_some_and(|rest| rest.starts_with(" 秒无人应答"))
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let site = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let host = if site.starts_with('[') { site.split_inclusive(']').next()? } else { site.split(':').next()? };
    is_host(host).then(|| host.to_owned())
}

/// What the engine names before its words, as `[codepuppy:tcp|api.example.com] …`: the code, the host and the rest
/// (`parseFailureCode`).
fn named(words: &str) -> Option<(&str, Option<&str>, &str)> {
    let (head, rest) = words.strip_prefix("[codepuppy:")?.split_once("] ")?;
    let (code, host) = head.split_once('|').map_or((head, None), |(code, host)| (code, Some(host)));
    let is_code = |code: &str| code.bytes().all(|byte| byte.is_ascii_lowercase() || matches!(byte, b'_' | b'-'));
    (!code.is_empty() && is_code(code)).then(|| (code, host.filter(|host| is_host(host)), rest))
}

/// Whether nothing but the name or the address of a computer is in `host`.
fn is_host(host: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-');
    let address =
        |inside: &str| inside.contains(':') && inside.bytes().all(|b| b.is_ascii_hexdigit() || b":.".contains(&b));
    match host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
        Some(inside) => address(inside),
        None => (1..=253).contains(&host.len()) && host.bytes().all(plain),
    }
}

/// Where the proxy of this app did not let something go, and why. That it could not reach an address it had let through
/// is no refusal of it.
fn kept_in(words: &str) -> Option<FailureCause> {
    let rest = &words[words.find(KEPT_IN)? + KEPT_IN.len()..];
    let (site, why) = rest.split_once(" denied (reason=unregistered)")?;
    let (host, port) = site.rsplit_once(':')?;
    if !is_host(host) || port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let why = why.strip_prefix(" — ").unwrap_or_default();
    let why = REASONS.iter().find(|(begins, _)| why.starts_with(begins)).map(|(_, why)| *why);
    Some(FailureCause::KeptIn { site: site.to_owned(), why })
}

/// What the platform names itself. It writes its code into the words where the protocol has no room for one.
fn of_platform(message: &str, body: &str) -> Option<FailureCause> {
    let stated = |words: &str| -> Option<Value> {
        let (begins, ends) = (words.find('{')?, words.rfind('}')?);
        serde_json::from_str(words.get(begins..=ends)?).ok().filter(Value::is_object)
    };
    let stated: Vec<Value> = [body, message].into_iter().filter_map(stated).collect();
    let marked = |words: &str| Some(words.split_once("[failure_code=")?.1.split_once(']')?.0.to_owned());
    let member = |name: &str| {
        let of = |value: &Value| value.get(name).or_else(|| value.get("error")?.get(name)).cloned();
        stated.iter().find_map(of)
    };
    let code = || member("code").and_then(|code| code.as_str().map(str::to_owned));
    let plan = member("allowance").filter(Value::is_object);
    let code = marked(message).or_else(|| marked(body)).or_else(code);
    match code.as_deref() {
        Some("route_usage_stopped") => return Some(FailureCause::RouteStopped),
        Some("account_allowance_exhausted") => {}
        Some(_) => return None,
        None => drop(plan.as_ref()?),
    }
    let has = |window: &str| {
        let windows = plan.as_ref().and_then(|plan| plan.get("windows")).and_then(Value::as_array);
        windows.is_some_and(|windows| windows.iter().any(|known| known == window))
    };
    let returns = plan.as_ref().and_then(|plan| text(plan, "reset_at")).and_then(parse_rfc3339);
    // There is no such thing as five hours for the user any more, whatever the platform still counts.
    Some(FailureCause::Plan { is_weekly: has("7d") && !has("5h"), returns })
}

fn of_service(kind: &str, status: Option<u64>, message: &str, body: &str) -> Option<FailureCause> {
    let is_full = || {
        let words = format!("{message}\n{body}").to_lowercase();
        CHAT_FULL.iter().any(|full| words.contains(full))
    };
    match (kind, status) {
        ("output-limit", _) => Some(FailureCause::AnswerFull),
        ("empty-response", _) => Some(FailureCause::AnswerEmpty),
        ("provider.invalid-request", _) if is_full() => Some(FailureCause::ChatFull),
        ("provider.quota", _) | (_, Some(402)) => Some(FailureCause::Money),
        ("provider.auth", _) | (_, Some(401 | 403)) => Some(FailureCause::SignIn),
        ("provider.rate-limit", _) | (_, Some(429)) => Some(FailureCause::TooOften),
        _ => None,
    }
}
