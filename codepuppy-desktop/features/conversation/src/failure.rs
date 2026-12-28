//! What the user is told of something that failed, and what helps. The words are those of the released client
//! (`tool-cards.tsx`, `net-failure-copy.ts`).

use codepuppy_contracts::session::{FailureCause, KeptIn, NetLayer};
use codepuppy_ui::components::{TurnEnd, TurnNotice};
use codepuppy_ui::{I18nCatalog, Message, UiIntent};

use crate::models::TOGGLE_COMMAND;
use crate::{FeatureAction, PageAction, RetryView, TimelineItemView, TimelineRowView, TurnErrorView};

/// Something that helps: the end of its key, its words and the command it sends.
type Way = (&'static str, Message, &'static str);

const MODELS: Way = ("models", Message::FailureChooseModel, TOGGLE_COMMAND);
const TOP_UP: Way = ("top-up", Message::FailureTopUp, "conversation.failure.top-up");
const PAY_OVER: Way = ("pay-over", Message::FailurePayOver, "conversation.failure.pay-over");
const SIGN_IN: Way = ("sign-in", Message::AccountReauth, "conversation.failure.sign-in");
const SETTINGS: Way = ("settings", Message::FailureSettings, "conversation.failure.settings");
const NEW_CHAT: Way = ("new-chat", Message::FailureNewChat, "conversation.failure.new-chat");

/// What helps when a turn `failed`. Whoever has a key of their own for the model pays somebody else and signs in
/// nowhere.
fn ways(failed: &TurnErrorView) -> &'static [Way] {
    match &failed.cause {
        Some(FailureCause::Money) if failed.own_key => &[MODELS],
        Some(FailureCause::Money) => &[TOP_UP, MODELS],
        Some(FailureCause::Plan { .. }) => &[PAY_OVER],
        Some(FailureCause::RouteStopped) => &[MODELS],
        Some(FailureCause::SignIn) if failed.own_key => &[SETTINGS],
        Some(FailureCause::SignIn) => &[SIGN_IN, SETTINGS],
        Some(FailureCause::ChatFull) => &[NEW_CHAT, MODELS],
        _ => &[],
    }
}

/// What a turn that failed for `cause` goes on with, where that can help: the model goes on with what it has.
pub(crate) const fn goes_on(cause: Option<&FailureCause>) -> Option<Message> {
    match cause {
        Some(FailureCause::AnswerFull) => Some(Message::ConversationGoesOn),
        None
        | Some(FailureCause::RouteStopped | FailureCause::TooOften | FailureCause::BrokeOff)
        | Some(FailureCause::Net { .. } | FailureCause::NotAnswered)
        | Some(FailureCause::KeptIn { why: Some(KeptIn::NotAnswered | KeptIn::NotAsked), .. }) => {
            Some(Message::ShellRetry)
        }
        _ => None,
    }
}

/// What a press on one of them asks for, as long as a turn on the page offers it.
pub(crate) fn intent_action(rows: &[TimelineRowView], intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Command(command) = intent else { return None };
    let ways = rows.iter().flat_map(|row| match &row.item {
        TimelineItemView::TurnError(failed) => ways(failed),
        _ => &[],
    });
    let (way, ..) = ways.into_iter().find(|(_, _, sends)| *sends == command)?;
    Some(FeatureAction::Page(match *way {
        "models" => PageAction::ToggleModels,
        "top-up" => PageAction::TopUp,
        "pay-over" => PageAction::PayOver,
        "sign-in" => PageAction::SignIn,
        "settings" => PageAction::OpenSettings,
        "new-chat" => return Some(FeatureAction::NewChat),
        _ => return None,
    }))
}

/// Why, in one sentence, where that is not the title of a notice itself. It names no more than the host.
pub(crate) fn why(cause: &FailureCause, catalog: &I18nCatalog) -> Option<String> {
    Some(match cause {
        FailureCause::Net { layer, host } => {
            let words = match layer {
                NetLayer::Policy => Message::FailureNetPolicy,
                NetLayer::Dns => Message::FailureNetDns,
                NetLayer::Tcp => Message::FailureNetTcp,
                NetLayer::ConnectTimeout => Message::FailureNetConnectTimeout,
                NetLayer::TlsSilent => Message::FailureNetTlsSilent,
                NetLayer::TlsFailed => Message::FailureNetTlsFailed,
                NetLayer::TlsCertificate => Message::FailureNetTlsCertificate,
                NetLayer::Timeout => Message::FailureNetTimeout,
            };
            let told = catalog.filled(words, host.as_deref().unwrap_or(catalog.text(Message::FailureHost)));
            begun_large(told)
        }
        FailureCause::BrokeOff => catalog.text(Message::FailureNetBrokeOff).to_owned(),
        FailureCause::KeptIn { site, why } => match why {
            Some(KeptIn::ByTheUser) => catalog.filled(Message::FailureKeptInByUser, site),
            Some(KeptIn::NotPublic) => catalog.filled(Message::FailureKeptInNotPublic, site),
            Some(KeptIn::NotAnswered) => catalog.text(Message::FailureKeptInNotAnswered).to_owned(),
            Some(KeptIn::NotAsked) => catalog.text(Message::FailureKeptInNotAsked).to_owned(),
            None => catalog.filled(Message::FailureKeptIn, site),
        },
        FailureCause::NotAnswered => catalog.text(Message::FailureNotAnsweredWhy).to_owned(),
        _ => return None,
    })
}

/// A sentence that begins with 「the server」 begins with a capital.
fn begun_large(words: String) -> String {
    let mut letters = words.chars();
    match letters.next() {
        Some(first) if words.starts_with("the ") => first.to_uppercase().chain(letters).collect(),
        _ => words,
    }
}

/// That a request is made again, how often and why.
pub(crate) fn again(retry: &RetryView, catalog: &I18nCatalog) -> String {
    let why = match &retry.cause {
        Some(FailureCause::Net { layer, .. }) => match layer {
            NetLayer::Policy => Message::FailureBriefPolicy,
            NetLayer::Dns => Message::FailureBriefDns,
            NetLayer::Tcp => Message::FailureBriefTcp,
            NetLayer::ConnectTimeout => Message::FailureBriefConnectTimeout,
            NetLayer::TlsSilent => Message::FailureBriefTlsSilent,
            NetLayer::TlsFailed => Message::FailureBriefTlsFailed,
            NetLayer::TlsCertificate => Message::FailureBriefTlsCertificate,
            NetLayer::Timeout => Message::FailureBriefTimeout,
        },
        Some(FailureCause::TooOften) => Message::FailureTooOften,
        Some(FailureCause::BrokeOff) => Message::FailureNetBrokeOff,
        _ => Message::FailureBriefUnknown,
    };
    let times = catalog.filled(Message::ConversationRetriesFor, &retry.attempt.to_string());
    format!("{times} · {}", catalog.text(why))
}

/// What stands at the end of a turn that failed, keyed `key`.
pub(crate) fn notice(key: String, failed: &TurnErrorView, catalog: &I18nCatalog) -> TurnNotice {
    let TurnErrorView { message, code, cause, returns, .. } = failed;
    let title = |words: Message| TurnNotice::new(key.clone(), TurnEnd::Failed, words);
    let notice = match cause {
        None => {
            // What the service says is all there is to say.
            let notice = title(Message::ConversationTurnFailed);
            let notice = notice.detail(Some(message.clone()).filter(|message| !message.is_empty()));
            return if code.is_empty() { notice } else { notice.code(code.clone()) };
        }
        Some(FailureCause::Plan { is_weekly, .. }) => {
            let (now, until) = match is_weekly {
                true => (Message::FailurePlanWeekly, Message::FailurePlanWeeklyUntil),
                false => (Message::FailurePlan, Message::FailurePlanUntil),
            };
            match returns {
                Some(at) => TurnNotice::new(key.clone(), TurnEnd::Failed, catalog.filled(until, at)),
                None => title(now),
            }
        }
        Some(FailureCause::Money) => title(Message::FailureMoney),
        Some(FailureCause::RouteStopped) => title(Message::FailureRouteStopped),
        Some(FailureCause::SignIn) => title(Message::FailureSignIn),
        Some(FailureCause::TooOften) => title(Message::FailureTooOften),
        Some(FailureCause::ChatFull) => title(Message::FailureChatFull),
        Some(FailureCause::AnswerFull) => title(Message::FailureAnswerFull),
        Some(FailureCause::NotAnswered) => {
            title(Message::FailureNotAnswered).detail(why(&FailureCause::NotAnswered, catalog))
        }
        Some(cause) => title(Message::ConversationTurnFailed).detail(why(cause, catalog)),
    };
    let notice = ways(failed).iter().fold(notice, |notice, (way, words, sends)| {
        notice.way(format!("{key}:{way}"), *words, UiIntent::Command(sends))
    });
    let said = [code.as_str(), message].into_iter().filter(|said| !said.is_empty()).collect::<Vec<_>>().join(" · ");
    if said.is_empty() { notice } else { notice.behind(said) }
}
