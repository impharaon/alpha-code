//! What the plugins in a managed engine hear of the user ([`NewsOfChat`]), as its extension takes it
//! (`PackageSessionMessage`, `packages/ext/host/main/codepuppy-sidecar-messages.ts`). It answers once they have done what
//! they have for it.

use std::time::Duration;

use codepuppy_contracts::entities::SessionId;
use codepuppy_session::{ChatLeft, ChatNews, ChatWaits, NewsOfChat};
use serde::Serialize;

use super::EngineConnectionHandle;
use crate::managed::PendingReply;
use crate::sidecar_wire::kind;

/// How long a chat that is to be deleted is kept for its plugins to end with it. They read it to do so.
const ENDS_WITHIN: Duration = Duration::from_secs(5);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Message<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    session_id: &'a SessionId,
    #[serde(flatten)]
    action: Action<'a>,
}

#[derive(Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Action<'a> {
    Leave { reason: &'static str },
    Notification { notification: Notification<'a> },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Notification<'a> {
    notification_type: &'static str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    occurrence_id: &'a str,
}

impl<'a> From<&'a NewsOfChat> for Message<'a> {
    fn from(NewsOfChat { session, title, news }: &'a NewsOfChat) -> Self {
        let title = title.as_deref();
        let action = match news {
            ChatNews::Left(why) => Action::Leave {
                reason: match why {
                    ChatLeft::ForAnother => "resume",
                    ChatLeft::ForNone => "clear",
                    ChatLeft::SignedOut => "logout",
                },
            },
            ChatNews::Waits { for_what, occurrence } => {
                let (notification_type, message) = match for_what {
                    ChatWaits::Permission(what) => ("permission_prompt", what.as_str()),
                    ChatWaits::Answer(what) => ("elicitation_dialog", what.as_str()),
                    ChatWaits::NextMessage => ("idle_prompt", title.unwrap_or(session.as_str())),
                };
                let notification = Notification { notification_type, message, title, occurrence_id: occurrence };
                Action::Notification { notification }
            }
        };
        Self { message_type: kind::PLUGIN_SESSION, session_id: session, action }
    }
}

impl EngineConnectionHandle {
    /// Has the plugins of the engine hear `news`, once. `None` where none is there to hear it: the engine is gone, or
    /// is none of the desktop's own.
    pub fn plugins_hear(&self, news: &NewsOfChat) -> Option<PendingReply> {
        let pipe = self.inner.pipe.get()?;
        pipe.request(kind::PLUGIN_SESSION, kind::PLUGIN_SESSION_REPLY, &Message::from(news)).ok()
    }

    /// `session` is about to be deleted: its plugins end with it while it can still be read. Whatever they do about
    /// that, it is deleted.
    pub(crate) fn ends_for_plugins(&self, session: &SessionId) {
        let news = NewsOfChat { session: session.clone(), title: None, news: ChatNews::Left(ChatLeft::ForNone) };
        if let Some(asked) = self.plugins_hear(&news) {
            asked.wait(ENDS_WITHIN);
        }
    }
}
