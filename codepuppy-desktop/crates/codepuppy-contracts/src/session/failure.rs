//! Why a turn or a step of one did not come to its end, as far as what was said of it tells.

use crate::primitives::UtcTimestamp;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureCause {
    /// Nothing is left to pay for it with.
    Money,
    /// What the plan gives for a time is used up, `is_weekly` that of seven days. There is more at `returns`.
    Plan {
        is_weekly: bool,
        returns: Option<UtcTimestamp>,
    },
    /// The platform takes no money for this model until somebody looked at it.
    RouteStopped,
    /// Nobody is signed in, or the key is none.
    SignIn,
    TooOften,
    /// The model cannot read as much as was said in the chat.
    ChatFull,
    /// The answer became longer than the model may write.
    AnswerFull,
    /// The model said nothing, however often it was asked.
    AnswerEmpty,
    /// It was to be allowed and nobody answered.
    NotAnswered,
    /// This computer did not let it out to `site`.
    KeptIn {
        site: String,
        why: Option<KeptIn>,
    },
    /// The connection to `host` failed at this.
    Net {
        layer: NetLayer,
        host: Option<String>,
    },
    /// The connection broke off, nobody knows at what.
    BrokeOff,
}

/// Why this computer let something not out, where that is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptIn {
    ByTheUser,
    /// The address is none of the public internet.
    NotPublic,
    NotAnswered,
    /// The user could not be asked.
    NotAsked,
}

/// What a connection failed at (`NetFailureLayer` of `packages/schema/src/codepuppy-net-failure.ts`). That a service
/// answered with an error is none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetLayer {
    Policy,
    Dns,
    Tcp,
    ConnectTimeout,
    TlsSilent,
    TlsFailed,
    TlsCertificate,
    Timeout,
}

impl NetLayer {
    /// The layer the engine calls `code`.
    pub fn of_code(code: &str) -> Option<Self> {
        Some(match code {
            "policy" => Self::Policy,
            "dns" => Self::Dns,
            "tcp" => Self::Tcp,
            "connect-timeout" => Self::ConnectTimeout,
            "tls-silent" => Self::TlsSilent,
            "tls-failed" => Self::TlsFailed,
            "tls-cert" => Self::TlsCertificate,
            "timeout" => Self::Timeout,
            _ => return None,
        })
    }
}
