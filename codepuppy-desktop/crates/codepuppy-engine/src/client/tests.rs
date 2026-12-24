use std::sync::mpsc;
use std::thread;

use serde_json::json;

use super::*;
use crate::test_support::{LoopbackServer, Reply, error, eventually};

const QUICK: ClientTimeouts = ClientTimeouts {
    connect: Duration::from_millis(500),
    write: Duration::from_millis(500),
    answer: Duration::from_millis(300),
    stream_idle: Duration::from_millis(1500),
};

fn endpoint(url: &str) -> EngineEndpoint {
    EngineEndpoint::parse(&ServerEndpoint::new(url).unwrap()).unwrap()
}

fn client(server: &LoopbackServer) -> EngineHttpClient {
    EngineHttpClient::new(endpoint(&server.url()), Some(&Redacted::new(String::from("pass:wörd"))), QUICK)
}

/// The same client speaking through the system's curl, without TLS.
fn curl_client(url: &str) -> EngineHttpClient {
    let tool = CurlTool { protocols: "=http", ..CurlTool::system() };
    EngineHttpClient::with_curl(endpoint(url), Some(&Redacted::new(String::from("pass:wörd"))), QUICK, Some(tool))
}

fn info() -> EngineRequest {
    EngineRequest::get(&["api", "info"])
}

fn with_body(body: Vec<u8>) -> EngineRequest {
    EngineRequest { body: Some(body), ..info() }
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[test]
fn an_endpoint_is_an_http_address_without_credentials() {
    let parsed = endpoint("HTTP://LocalHost:4096/base/");
    assert_eq!((parsed.is_https(), parsed.authority().as_str()), (false, "localhost:4096"));
    assert_eq!(parsed.base_path, "/base");
    assert!(parsed.is_loopback());
    assert!(endpoint("http://[::1]:80").is_loopback() && endpoint("http://127.8.0.1").is_loopback());
    let remote = endpoint("https://engine.example.com");
    assert_eq!((remote.port, remote.authority().as_str(), remote.is_loopback()), (443, "engine.example.com", false));
    for (url, refusal) in [
        ("ftp://host", EndpointError::Scheme),
        ("host:4096", EndpointError::Scheme),
        ("http://user:pass@host", EndpointError::UserInfo),
        ("http://", EndpointError::Malformed),
        ("http://host:0", EndpointError::Malformed),
        ("http://host:99999", EndpointError::Malformed),
        ("http://[::1", EndpointError::Malformed),
        ("http://host/?x=1", EndpointError::Malformed),
        ("http://ho st", EndpointError::Malformed),
    ] {
        assert_eq!(EngineEndpoint::parse(&ServerEndpoint::new(url).unwrap()), Err(refusal), "{url}");
    }
}

#[test]
fn every_request_carries_the_basic_credential_and_encoded_segments() {
    let server = LoopbackServer::start(|_| Reply::Json(200, json!({})));
    let request = EngineRequest::get(&["api", "session", "../ä?#"]).query("location[directory]", "/a b&c");
    assert!(client(&server).send(&request).unwrap().is_success());
    let received = server.requests().remove(0);
    assert_eq!(received.line(), "GET /api/session/..%2F%C3%A4%3F%23?location%5Bdirectory%5D=%2Fa%20b%26c");
    // base64("opencode:pass:wörd")
    assert_eq!(received.header("authorization"), Some("Basic b3BlbmNvZGU6cGFzczp3w7ZyZA=="));

    let open = EngineHttpClient::new(endpoint(&server.url()), None, QUICK);
    open.send(&info()).unwrap();
    assert_eq!(server.requests()[1].header("authorization"), None, "no password, no header");

    let shown = format!("{:?} {:?}", client(&server), with_body(b"secret prompt".to_vec()));
    assert!(!shown.contains("b3Bl") && !shown.contains("secret"), "{shown}");
}

#[test]
fn base64_pads_every_remainder() {
    for (plain, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
        assert_eq!(base64(plain.as_bytes()), encoded);
    }
    assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
}

#[test]
fn the_handshake_tells_a_refused_credential_from_an_unreachable_or_foreign_server() {
    let server = LoopbackServer::start(|request| match request.header("authorization") {
        None => error(401, "UnauthorizedError"),
        Some(_) => Reply::Json(200, json!({ "version": "2.2.5", "pid": 1, "urls": [] })),
    });
    assert_eq!(client(&server).handshake(), Ok(EngineInfo { version: String::from("2.2.5") }));
    assert_eq!(server.lines(), ["GET /api/info"]);
    let anonymous = EngineHttpClient::new(endpoint(&server.url()), None, QUICK);
    assert_eq!(anonymous.handshake(), Err(HandshakeError::Unauthorized));

    let unreachable = EngineHttpClient::new(endpoint(&format!("http://127.0.0.1:{}", closed_port())), None, QUICK);
    let refused = HandshakeError::Unreachable(ExchangeFailure::NotSent(NotSentReason::Unreachable));
    assert_eq!(unreachable.handshake(), Err(refused));

    for foreign in [
        Reply::Json(200, json!({ "hello": "world" })),
        Reply::Json(404, json!({})),
        Reply::Json(302, json!({})),
        Reply::Raw(b"SSH-2.0-OpenSSH_9.9\r\n".to_vec()),
    ] {
        let reply = std::sync::Mutex::new(Some(foreign));
        let server = LoopbackServer::start(move |_| reply.lock().unwrap().take().unwrap_or(Reply::Drop));
        assert_eq!(client(&server).handshake(), Err(HandshakeError::Malformed));
    }
}

#[test]
fn a_body_is_read_in_every_framing_and_a_cut_one_is_no_answer() {
    let whole = |bytes: &'static str| {
        let server = LoopbackServer::start(move |_| Reply::Raw(bytes.as_bytes().to_vec()));
        client(&server).send(&info()).map(|answer| (answer.status, String::from_utf8(answer.body).unwrap()))
    };
    let hello = |status| Ok((status, String::from("hello world")));
    assert_eq!(whole("HTTP/1.1 200 OK\r\ncontent-LENGTH: 11\r\n\r\nhello world and more"), hello(200));
    assert_eq!(whole("HTTP/1.0 200 OK\r\n\r\nhello world"), hello(200), "until the connection closes");
    assert_eq!(
        whole(
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n5;x=1\r\nhello\r\n6\r\n world\r\n0\r\nTrailer: 1\r\n\r\n"
        ),
        hello(201)
    );
    assert_eq!(whole("HTTP/1.1 204 No Content\r\n\r\n"), Ok((204, String::new())));

    let cut = Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Transport));
    assert_eq!(whole("HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\nhello world"), cut);
    assert_eq!(whole("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n"), cut);
    assert_eq!(whole("HTTP/1.1 200 OK\r\nContent-Le"), cut);
    let foreign = Err(ExchangeFailure::Unconfirmed(AmbiguousCause::ServerError));
    assert_eq!(whole("HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab"), foreign);
    assert_eq!(whole("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n-5\r\nhello\r\n"), foreign);
}

#[test]
fn only_a_request_that_never_left_counts_as_not_sent() {
    let unreachable = format!("http://127.0.0.1:{}", closed_port());
    for client in [EngineHttpClient::new(endpoint(&unreachable), None, QUICK), curl_client(&unreachable)] {
        assert_eq!(client.send(&info()), Err(ExchangeFailure::NotSent(NotSentReason::Unreachable)));
    }

    let dropping = LoopbackServer::start(|_| Reply::Drop);
    for client in [client(&dropping), curl_client(&dropping.url())] {
        assert_eq!(client.send(&info()), Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Transport)));
    }
    assert_eq!(dropping.requests().len(), 2, "sent once each");

    let silent = LoopbackServer::start(|_| Reply::Hang);
    for client in [client(&silent), curl_client(&silent.url())] {
        assert_eq!(client.send(&info()), Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout)));
    }
    assert_eq!(silent.requests().len(), 2, "sent once each");
}

#[test]
fn an_answer_given_before_the_whole_body_was_read_still_counts() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        io::Read::read_exact(&mut stream, &mut [0; 16]).unwrap();
        io::Write::write_all(&mut stream, b"HTTP/1.1 413 Too Large\r\nContent-Length: 0\r\n\r\n").unwrap();
        // Keeps the socket open, unread, so the client's write blocks instead of being reset.
        thread::sleep(Duration::from_millis(1200));
    });
    let client = EngineHttpClient::new(endpoint(&url), None, QUICK);
    let answer = client.send(&with_body(vec![b'x'; 32 * 1024 * 1024])).unwrap();
    assert_eq!(answer.status, 413);
    server.join().unwrap();
}

#[test]
fn curl_carries_the_same_request_and_follows_no_redirect() {
    let server = LoopbackServer::start(|request| match request.method.as_str() {
        "GET" if request.body.is_empty() => {
            Reply::Raw(b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 4\r\n\r\nmove".to_vec())
        }
        _ => Reply::Raw(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n".to_vec()),
    });
    let client = curl_client(&server.url());
    let moved = client.send(&EngineRequest::get(&["api", "x"]).query("q", "a\"b\\")).unwrap();
    assert_eq!((moved.status, moved.body.as_slice()), (302, b"move".as_slice()));
    let body = "{\"text\":\"a \\\"quoted\\\"\\n line\\\\ ü\"}";
    let answer = client.send(&with_body(body.as_bytes().to_vec())).unwrap();
    assert_eq!((answer.status, answer.body.as_slice()), (200, b"ok".as_slice()));
    let received = server.requests();
    assert_eq!(received[0].line(), "GET /api/x?q=a%22b%5C");
    assert_eq!(received[0].header("authorization"), Some("Basic b3BlbmNvZGU6cGFzczp3w7ZyZA=="));
    assert_eq!(String::from_utf8(received[1].body.clone()).unwrap(), body);
    assert_eq!(received.len(), 2, "the redirect was not followed");
}

#[test]
fn an_https_engine_without_a_valid_certificate_receives_nothing() {
    let server = LoopbackServer::start(|_| Reply::Json(200, json!({ "version": "1" })));
    let url = format!("https://127.0.0.1:{}", server.port);
    let client = EngineHttpClient::new(endpoint(&url), Some(&Redacted::new(String::from("secret"))), QUICK);
    let sent = client.send(&info());
    assert!(sent.is_err(), "{sent:?}");
    assert!(server.requests().iter().all(|request| request.header("authorization").is_none()));
}

#[test]
fn draining_awaits_answers_due_then_ends_the_rest_as_unconfirmed() {
    let server = LoopbackServer::start(|_| Reply::Hang);
    let patient = ClientTimeouts { answer: Duration::from_secs(20), ..QUICK };
    let clients = [
        EngineHttpClient::new(endpoint(&server.url()), None, patient),
        EngineHttpClient::with_curl(
            endpoint(&server.url()),
            None,
            patient,
            Some(CurlTool { protocols: "=http", ..CurlTool::system() }),
        ),
    ];
    for (index, client) in clients.into_iter().enumerate() {
        let sender = client.clone();
        let sent = thread::spawn(move || sender.send(&info()));
        eventually("the request arrived", || server.requests().len() == index + 1);
        let started = Instant::now();
        assert_eq!(client.drain(Duration::from_millis(100)), 1);
        assert_eq!(sent.join().unwrap(), Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Transport)));
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert_eq!(client.send(&info()), Err(ExchangeFailure::NotSent(NotSentReason::Closed)));
    }

    let slow = LoopbackServer::start(|_| {
        thread::sleep(Duration::from_millis(100));
        Reply::Json(200, json!({}))
    });
    let client = EngineHttpClient::new(endpoint(&slow.url()), None, patient);
    let sender = client.clone();
    let sent = thread::spawn(move || sender.send(&info()));
    eventually("the request arrived", || slow.requests().len() == 1);
    assert_eq!(client.drain(Duration::from_secs(5)), 0, "an answer within the grace period is awaited");
    assert_eq!(sent.join().unwrap().unwrap().status, 200);
}

/// Over both transports: its answer comes when it does, and until then its name or the end of the connection ends
/// it, however long the other answers would be awaited.
#[test]
fn a_request_that_lasts_ends_with_its_answer_its_name_or_its_connection() {
    let server = LoopbackServer::start(|request| match request.line().as_str() {
        "GET /slow" => {
            thread::sleep(QUICK.write + 2 * QUICK.answer);
            Reply::Json(200, json!({}))
        }
        _ => Reply::Hang,
    });
    let cut = Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Transport));
    for client in [client(&server), curl_client(&server.url())] {
        let slow = client.send(&EngineRequest::get(&["slow"]).lasting("a"));
        assert_eq!(slow.map(|answer| answer.status), Ok(200));
        let arrived = || server.requests().iter().filter(|request| request.line() == "GET /endless").count();
        let endless = |name: &'static str| {
            let (sender, before) = (client.clone(), arrived());
            let sent = thread::spawn(move || sender.send(&EngineRequest::get(&["endless"]).lasting(name)));
            eventually("the request arrived", || arrived() > before);
            sent
        };
        let (first, second) = (endless("b"), endless("c"));
        client.end("b");
        assert_eq!(first.join().unwrap(), cut);
        client.end("d");
        let before = arrived();
        let ended = client.send(&EngineRequest::get(&["endless"]).lasting("d"));
        assert_eq!((ended, arrived()), (Err(ExchangeFailure::NotSent(NotSentReason::Ended)), before));
        let started = Instant::now();
        assert_eq!(client.drain(Duration::from_secs(20)), 1);
        assert_eq!(second.join().unwrap(), cut);
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    }
}

#[test]
fn the_event_stream_opens_over_both_transports_and_resumes_after_its_cursor() {
    let (feed, events) = mpsc::channel();
    let events = std::sync::Mutex::new(vec![events]);
    let server = LoopbackServer::start(move |_| Reply::Events(events.lock().unwrap().pop().unwrap()));
    let exchanges = Arc::new(Exchanges::default());
    let cursor = EventCursor::new("evt_7").unwrap();
    // The engine opens every stream with an event.
    feed.send(String::from("data: 0\n\n")).unwrap();
    let mut stream = curl_client(&server.url()).open_events(Some(&cursor), &exchanges).map_err(|_| "refused").unwrap();
    let mut buffer = [0; 64];
    let mut next = || {
        let count = stream.read(&mut buffer).unwrap();
        String::from_utf8(buffer[..count].to_vec()).unwrap()
    };
    assert_eq!(next(), "data: 0\n\n");
    feed.send(String::from("data: 1\n\n")).unwrap();
    assert_eq!(next(), "data: 1\n\n", "each event arrives as it is sent");
    assert_eq!(server.requests()[0].header("last-event-id"), Some("evt_7"));
    let started = Instant::now();
    assert_eq!(exchanges.drain(Duration::ZERO), 1);
    assert!(!matches!(stream.read(&mut buffer), Ok(count) if count > 0));
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());

    for (status, refusal) in [(401, StreamRefusal::Unauthorized), (503, StreamRefusal::Unavailable)] {
        let server = LoopbackServer::start(move |_| error(status, "X"));
        assert_eq!(client(&server).open_events(None, &Arc::default()).err(), Some(refusal));
    }
}

#[test]
fn a_cursor_is_a_single_header_value() {
    assert!(EventCursor::new("evt_1").is_some());
    for value in ["", "a b", "a\r\nX: 1", "ü"] {
        assert_eq!(EventCursor::new(value), None, "{value:?}");
    }
}
