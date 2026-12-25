//! What one MCP App brings along when its view opens: its document, its origins and a proxy of its own.

use std::io;
use std::sync::Arc;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, McpAppViewId};

use super::{McpAppBinding, SESSION_DIGITS, WebOrigin, validate_mcp_app_origins};
use crate::crypto::{OsSecretSource, mint_token};
use crate::proxy::{
    EgressDecision, EgressDecisionPort, EgressDenyReason, EgressDialer, EgressProxyHost, EgressRequestContext,
    EgressServerLimits, EgressTarget, LoopbackEgressServer, ProxyFence,
};

/// The proxy one MCP App view leaves through. It serves that view's credential and the origins the
/// application declared, and it ends with the last who holds it.
#[derive(Debug)]
pub struct McpAppProxy(LoopbackEgressServer);

/// One port has one server.
impl PartialEq for McpAppProxy {
    fn eq(&self, other: &Self) -> bool {
        self.0.port() == other.0.port()
    }
}

impl Eq for McpAppProxy {}

/// The destinations an application declared. Even those are dialled only at public addresses.
struct Declared(Vec<EgressTarget>);

impl EgressDecisionPort for Declared {
    fn decide(&self, _: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
        if self.0.contains(target) {
            EgressDecision::AllowPublic
        } else {
            EgressDecision::Deny { reason: EgressDenyReason::Undeclared }
        }
    }
}

impl McpAppBinding {
    /// Everything `view` needs to show the application `document`: an origin nobody had before, and a
    /// proxy that connects through `dialer` to the public https origins it declared and to nothing else.
    /// Both end with the view.
    pub fn start(
        view: McpAppViewId,
        document: Arc<[u8]>,
        connect_origins: Vec<String>,
        resource_origins: Vec<String>,
        dialer: Arc<dyn EgressDialer>,
    ) -> io::Result<Self> {
        let declared: Vec<String> = connect_origins.iter().chain(&resource_origins).cloned().collect();
        let origins = validate_mcp_app_origins(&declared).0;
        let targets = origins.iter().filter_map(|origin| WebOrigin::of_url(origin));
        let targets = targets.map(|origin| EgressTarget { host: origin.host, port: origin.port }).collect();
        // The proxy lives and dies with the view, so what it was minted under never changes.
        let fence = ProxyFence { account_epoch: AccountEpoch::new(0), engine_generation: EngineGeneration::new(0) };
        let host = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
        let minted = host.mint_engine_lease(fence).map_err(io::Error::other)?;
        let origin_id = mint_token(&OsSecretSource)?;
        let origin_id = origin_id.expose_secret().get(..SESSION_DIGITS).unwrap_or_default().to_owned();
        let server =
            LoopbackEgressServer::start(host, Arc::new(Declared(targets)), dialer, EgressServerLimits::default())?;
        Ok(Self {
            view,
            origin_id,
            proxy_port: server.port(),
            proxy_token: minted.token,
            connect_origins,
            resource_origins,
            document,
            proxy: Some(Arc::new(McpAppProxy(server))),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;
    use std::time::Duration;

    use super::super::{SurfaceSpec, WebSurfaceHandle, policy_for};
    use super::*;
    use crate::crypto::encode_base64;
    use crate::network::test_server::until_closed;
    use crate::proxy::{DialFailure, DialScope, PROXY_USER};

    /// Reaches a server of this test instead of the destination, and notes both.
    struct Dialer {
        port: u16,
        asked: Mutex<Vec<(String, DialScope)>>,
    }

    impl EgressDialer for Dialer {
        fn dial(&self, target: &EgressTarget, scope: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
            self.asked.lock().unwrap().push((target.authority(), scope));
            TcpStream::connect(("127.0.0.1", self.port)).map_err(|_| DialFailure::Unreachable)
        }
    }

    /// The status the proxy at `port` answers a tunnel to `target` with.
    fn tunnel(port: u16, target: &str, token: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let credential = encode_base64(format!("{PROXY_USER}:{token}").as_bytes());
        let request =
            format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic {credential}\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut status = [0; 12];
        stream.read_exact(&mut status).unwrap();
        String::from_utf8_lossy(&status[9..]).into_owned()
    }

    #[test]
    fn an_application_reaches_the_origins_it_declared_with_its_own_credential_until_it_closes() {
        let far = TcpListener::bind("127.0.0.1:0").unwrap();
        let dialer = Arc::new(Dialer { port: far.local_addr().unwrap().port(), asked: Mutex::default() });
        let start = |view: &str| {
            let connect = vec![String::from("https://api.example.com"), String::from("http://plain.example.com")];
            let resource = vec![String::from("https://cdn.example.com:8443")];
            let (view, document) = (McpAppViewId::new(view).unwrap(), Arc::from(*b"<p>app"));
            McpAppBinding::start(view, document, connect, resource, dialer.clone()).unwrap()
        };
        let (first, second) = (start("view-1"), start("view-2"));
        let (port, token) = (first.proxy_port, first.proxy_token.expose_secret().clone());
        assert_ne!(
            (&first.origin_id, port, &first.proxy_token),
            (&second.origin_id, second.proxy_port, &second.proxy_token)
        );
        for (target, answer) in [
            ("api.example.com:443", "200"),
            ("cdn.example.com:8443", "200"),
            ("cdn.example.com:443", "403"),
            ("plain.example.com:80", "403"),
            ("elsewhere.example.com:443", "403"),
            ("127.0.0.1:443", "403"),
        ] {
            assert_eq!(tunnel(port, target, &token), answer, "{target}");
        }
        assert_eq!(
            tunnel(port, "api.example.com:443", second.proxy_token.expose_secret()),
            "407",
            "not its credential"
        );
        let public = |target: &str| (target.to_owned(), DialScope::PublicOnly);
        let asked = std::mem::take(&mut *dialer.asked.lock().unwrap());
        assert_eq!(asked, [public("api.example.com:443"), public("cdn.example.com:8443")]);

        // The policy of the open view is the last to hold it.
        let policy =
            policy_for(&SurfaceSpec::McpAppSandbox(first), AccountEpoch::new(1), WebSurfaceHandle(1), None).unwrap();
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        // The proxy ends with the view.
        drop(policy);
        until_closed(port);
        assert_eq!(tunnel(second.proxy_port, "api.example.com:443", second.proxy_token.expose_secret()), "200");
    }
}
