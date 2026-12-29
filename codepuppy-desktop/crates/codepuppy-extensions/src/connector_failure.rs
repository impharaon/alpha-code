//! What the engine says a connector failed at.
//!
//! It puts a code before its words, as `[codepuppy:<code>] …` or `[codepuppy:<code>|<host>] …`
//! (`parseFailureCode` of `packages/schema/src/codepuppy-net-failure.ts`). The words are the service's own; what
//! the page says goes by the code.

use codepuppy_contracts::session::NetLayer;

/// Why a connector does not run, or nobody is signed in to its service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorFailure {
    Net(NetLayer),
    /// The service answered with an error.
    Http,
    /// Nothing listens at an address of this computer.
    NothingServes,
    FolderMissing,
    FolderNoRepository,
    ProgramMissing,
    DockerMissing,
    DockerStopped,
    /// What it is started from did not come.
    NotDownloaded,
    /// The application of this computer it works in is not there, or not open, or lets nobody in.
    AppMissing,
    AppClosed,
    AppSilent,
    /// Another program listens where the application does.
    AppDisplaced,
    NotStarted,
    StartTimeout,
    /// The service wants somebody to sign in again.
    SignIn,
    Protocol,
    /// The connection ended.
    Broken,
    /// The service does not take the client the sign-in was made with; only a new one can help.
    ClientInvalid,
    ClientUnknown,
    Denied,
    Expired,
    Cancelled,
}

/// Each with the code of the engine; the first is a case of its `tcp` that only its words tell, and those of an
/// application only the host finds out (`local_app.rs`).
const CODES: [(&str, ConnectorFailure); 30] = [
    ("service-unavailable", ConnectorFailure::NothingServes),
    ("policy", ConnectorFailure::Net(NetLayer::Policy)),
    ("dns", ConnectorFailure::Net(NetLayer::Dns)),
    ("tcp", ConnectorFailure::Net(NetLayer::Tcp)),
    ("connect-timeout", ConnectorFailure::Net(NetLayer::ConnectTimeout)),
    ("tls-silent", ConnectorFailure::Net(NetLayer::TlsSilent)),
    ("tls-failed", ConnectorFailure::Net(NetLayer::TlsFailed)),
    ("tls-cert", ConnectorFailure::Net(NetLayer::TlsCertificate)),
    ("http", ConnectorFailure::Http),
    ("timeout", ConnectorFailure::Net(NetLayer::Timeout)),
    ("workspace_missing", ConnectorFailure::FolderMissing),
    ("workspace_not_git", ConnectorFailure::FolderNoRepository),
    ("dependency_missing", ConnectorFailure::ProgramMissing),
    ("docker_missing", ConnectorFailure::DockerMissing),
    ("docker_stopped", ConnectorFailure::DockerStopped),
    ("download_failed", ConnectorFailure::NotDownloaded),
    ("app_missing", ConnectorFailure::AppMissing),
    ("app_closed", ConnectorFailure::AppClosed),
    ("app_silent", ConnectorFailure::AppSilent),
    ("app_displaced", ConnectorFailure::AppDisplaced),
    ("spawn_failed", ConnectorFailure::NotStarted),
    ("handshake_timeout", ConnectorFailure::StartTimeout),
    ("auth", ConnectorFailure::SignIn),
    ("protocol", ConnectorFailure::Protocol),
    ("transport", ConnectorFailure::Broken),
    ("invalid_client", ConnectorFailure::ClientInvalid),
    ("unrecognized_client_id", ConnectorFailure::ClientUnknown),
    ("access_denied", ConnectorFailure::Denied),
    ("expired", ConnectorFailure::Expired),
    ("cancelled", ConnectorFailure::Cancelled),
];

/// What a proxy of this app says of an address of this computer that nothing listens at
/// (`PLUGIN_MCP_SERVICE_UNAVAILABLE`).
const NOTHING_SERVES: &str = "Plugin MCP service-unavailable";

impl ConnectorFailure {
    /// The failure the engine names before its `words`, if it does.
    pub fn in_words(words: &str) -> Option<Self> {
        Self::split(words).0
    }

    /// The failure the engine names before its `words`, and what stands after it: all of them where it names none.
    pub fn split(words: &str) -> (Option<Self>, &str) {
        let named = || {
            let (head, rest) = words.trim_start().strip_prefix("[codepuppy:")?.split_once(']')?;
            let failure = Self::of_code(head.split_once('|').map_or(head, |(code, _)| code))?;
            let nothing_serves = failure == Self::Net(NetLayer::Tcp) && rest.contains(NOTHING_SERVES);
            Some((if nothing_serves { Self::NothingServes } else { failure }, rest))
        };
        named().map_or((None, words), |(failure, rest)| (Some(failure), rest))
    }

    /// What the user mends first when the engine names `said` and the application the connector works in is not as it
    /// needs it: one that did not come as far as that application has a reason of its own, and all else may come of it.
    pub fn first_of(said: Option<Self>, of_the_application: Option<Self>) -> Option<Self> {
        let may_come_of_it = match said {
            None => true,
            Some(said) => matches!(
                said,
                Self::NothingServes | Self::NotStarted | Self::StartTimeout | Self::Protocol | Self::Broken
            ),
        };
        of_the_application.filter(|_| may_come_of_it).or(said)
    }

    pub fn of_code(code: &str) -> Option<Self> {
        CODES.iter().find(|(own, _)| *own == code).map(|(_, failure)| *failure)
    }

    /// The code it goes by where only a label may stand.
    pub fn code(self) -> &'static str {
        CODES.iter().find(|(_, failure)| *failure == self).map_or("", |(code, _)| code)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The words are what the engine lists of connectors that did not start.
    #[test]
    fn a_code_is_read_with_or_without_the_host_it_names_and_nothing_else_is_one() {
        for (words, failure) in [
            ("[codepuppy:spawn_failed] MCP server process exited with code 3", ConnectorFailure::NotStarted),
            ("[codepuppy:dependency_missing] ENOENT: no such file or directory", ConnectorFailure::ProgramMissing),
            ("[codepuppy:http] HTTP 500", ConnectorFailure::Http),
            ("[codepuppy:tls-cert|notes.example] self signed", ConnectorFailure::Net(NetLayer::TlsCertificate)),
            ("[codepuppy:tcp] ECONNREFUSED: Unable to connect", ConnectorFailure::Net(NetLayer::Tcp)),
            ("[codepuppy:tcp] Plugin MCP service-unavailable: nothing there", ConnectorFailure::NothingServes),
        ] {
            assert_eq!(ConnectorFailure::in_words(words), Some(failure), "{words}");
        }
        for words in
            ["", "refused", "[codepuppy:something] refused", "[codepuppy:tcp refused", "said [codepuppy:tcp] refused"]
        {
            assert_eq!(ConnectorFailure::in_words(words), None, "{words}");
        }
    }

    #[test]
    fn what_a_connector_did_not_even_start_for_is_mended_before_its_application() {
        use ConnectorFailure as F;
        for (said, first) in [
            (None, F::AppClosed),
            (Some(F::NotStarted), F::AppClosed),
            (Some(F::NothingServes), F::AppClosed),
            (Some(F::ProgramMissing), F::ProgramMissing),
            (Some(F::NotDownloaded), F::NotDownloaded),
            (Some(F::Net(NetLayer::Dns)), F::Net(NetLayer::Dns)),
        ] {
            assert_eq!(F::first_of(said, Some(F::AppClosed)), Some(first), "{said:?}");
            assert_eq!(F::first_of(said, None), said);
        }
    }

    #[test]
    fn every_code_of_the_engine_is_known_and_every_failure_has_one() {
        let schema = include_str!("../../../../packages/schema/src/codepuppy-net-failure.ts");
        let codes = schema.lines().filter_map(|line| line.trim().strip_suffix(": true,"));
        let codes: Vec<_> = codes.map(|code| code.trim_matches('"')).collect();
        assert_eq!(codes.len(), 25, "{codes:?}");
        for code in codes {
            assert!(ConnectorFailure::of_code(code).is_some_and(|failure| failure.code() == code), "{code}");
        }
        assert_eq!(
            ConnectorFailure::of_code(ConnectorFailure::NothingServes.code()),
            Some(ConnectorFailure::NothingServes)
        );
    }
}
