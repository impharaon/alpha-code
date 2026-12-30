use super::*;
use crate::network::test_server::{Reply, TestServer, closed_port};

const TOKEN: &str = "tok-SECRET-123";

fn url(text: &str) -> HttpUrl {
    HttpUrl::parse(text).unwrap()
}

#[test]
fn urls_accept_https_and_loopback_http_only() {
    assert!(url("https://cloud.example.dev/v1/x?q=1").is_https());
    assert!(url("http://127.0.0.1:8080/v1").is_loopback());
    assert!(url("http://[::1]:9/").is_loopback());
    assert!(url("http://LOCALHOST:9").is_loopback());
    assert_eq!(url("http://127.0.0.1:9?x=1").target, "/?x=1");
    assert_eq!(HttpUrl::parse("http://cloud.example.dev/"), Err(RequestError::InsecureScheme));
    assert_eq!(HttpUrl::parse("https://u:p@host/"), Err(RequestError::UrlCredentialsOrFragment));
    assert_eq!(HttpUrl::parse("https://host/#frag"), Err(RequestError::UrlCredentialsOrFragment));
    for bad in ["", "ftp://host/", "https://", "https://host:0/", "https://host:99999/", "https://ho st/", "file:///x"]
    {
        assert!(HttpUrl::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(format!("{:?}", url("https://h.dev/a?sig=SECRET")), "HttpUrl(https://h.dev/a)");
}

#[test]
fn headers_refuse_injection_and_client_owned_names() {
    let request = || HttpRequest::new(HttpVerb::Get, url("https://h.dev/"), Duration::from_secs(1));
    assert!(request().header("X-Request-Id", "req_1").is_ok());
    for (name, value) in
        [("X-A", "a\r\nInjected: 1"), ("Bad Name", "v"), ("Authorization", "Bearer x"), ("host", "h"), ("", "v")]
    {
        assert_eq!(request().header(name, value).err(), Some(RequestError::InvalidHeader), "{name:?}");
    }
    assert!(request().bearer(Redacted::new(String::from("a b"))).is_err());
    let debug = format!("{:?}", request().bearer(Redacted::new(TOKEN.to_owned())).unwrap());
    assert!(!debug.contains(TOKEN) && debug.contains("[REDACTED]"), "{debug}");
}

#[test]
fn a_loopback_post_carries_the_bearer_and_body_and_reads_the_response() {
    let server = TestServer::start(vec![Reply::json(200, r#"{"ok":true}"#)]);
    let request = HttpRequest::new(
        HttpVerb::Post,
        url(&format!("{}/v1/tools/web_search?x=1", server.base())),
        Duration::from_secs(5),
    )
    .header("Content-Type", "application/json")
    .unwrap()
    .bearer(Redacted::new(TOKEN.to_owned()))
    .unwrap()
    .body(br#"{"q":"rust"}"#.to_vec());
    let response = LoopbackHttpClient::default().exchange(&request).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"ok":true}"#);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let received = server.next_request();
    assert_eq!(received.request_line(), "POST /v1/tools/web_search?x=1 HTTP/1.1");
    assert_eq!(received.header("authorization").unwrap(), format!("Bearer {TOKEN}"));
    assert_eq!(received.header("host").unwrap(), format!("127.0.0.1:{}", server.port));
    assert_eq!(received.header("content-type").unwrap(), "application/json");
    assert_eq!(received.body, br#"{"q":"rust"}"#);
}

#[test]
fn chunked_and_close_delimited_bodies_are_read_whole() {
    let chunked =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\n".to_vec();
    let close = b"HTTP/1.0 404 Not Found\r\nX-A: b\r\n\r\nuntil close".to_vec();
    let server = TestServer::start(vec![Reply::Raw(chunked), Reply::Raw(close)]);
    let client = LoopbackHttpClient::default();
    let get = || HttpRequest::new(HttpVerb::Get, url(&server.base()), Duration::from_secs(5));
    assert_eq!(client.exchange(&get()).unwrap().body, b"hello world");
    let response = client.exchange(&get()).unwrap();
    assert_eq!((response.status, response.body.as_slice()), (404, &b"until close"[..]));
}

#[test]
fn a_silent_server_times_out_a_closed_port_is_unreachable_and_a_drop_is_lost() {
    let server = TestServer::start(vec![Reply::Hang, Reply::Close, Reply::Raw(b"garbage\r\n\r\n".to_vec())]);
    let client = LoopbackHttpClient::default();
    let started = Instant::now();
    let slow = HttpRequest::new(HttpVerb::Get, url(&server.base()), Duration::from_millis(300));
    assert_eq!(client.exchange(&slow), Err(TransportFailure::Timeout));
    assert!(started.elapsed() < Duration::from_secs(5));
    let get = HttpRequest::new(HttpVerb::Get, url(&server.base()), Duration::from_secs(5));
    assert_eq!(client.exchange(&get), Err(TransportFailure::ConnectionLost));
    assert_eq!(client.exchange(&get), Err(TransportFailure::TlsOrProtocol));

    let refused =
        HttpRequest::new(HttpVerb::Get, url(&format!("http://127.0.0.1:{}", closed_port())), Duration::from_secs(5));
    assert_eq!(client.exchange(&refused), Err(TransportFailure::Unreachable));
    let https = HttpRequest::new(HttpVerb::Get, url("https://127.0.0.1:1/"), Duration::from_secs(1));
    assert_eq!(client.exchange(&https), Err(TransportFailure::NotPermitted));
}

#[test]
fn a_response_past_the_cap_is_refused() {
    let server = TestServer::start([(); 3].map(|()| Reply::json(200, "0123456789")).into());
    let request = HttpRequest::new(HttpVerb::Get, url(&server.base()), Duration::from_secs(5));
    assert_eq!(LoopbackHttpClient::with_response_cap(4).exchange(&request), Err(TransportFailure::ResponseTooLarge));
    // A request that expects more, or wants less, says so itself.
    let keeping = |bytes, cap| LoopbackHttpClient::with_response_cap(cap).exchange(&request.clone().keeping(bytes));
    assert_eq!(keeping(10, 4).unwrap().body, b"0123456789");
    assert_eq!(keeping(9, 64), Err(TransportFailure::ResponseTooLarge));
}

#[test]
fn a_server_of_somebody_else_is_reached_as_the_user_reaches_it() {
    assert_eq!(proxy_config(None).unwrap(), "", "there is none");
    let proxy = |url: &str| UserProxy {
        url: Redacted::new(url.to_owned()),
        bypass: vec![String::from("localhost"), String::from(".example.com")],
    };
    let told = proxy_config(Some(&proxy("http://me:pa\"ss@proxy.example:3128"))).unwrap();
    assert_eq!(told, "proxy = \"http://me:pa\\\"ss@proxy.example:3128\"\nnoproxy = \"localhost,.example.com\"\n");
    let told = proxy_config(Some(&proxy("http://proxy\nurl = \"https://else.example\""))).unwrap();
    assert_eq!(told.lines().count(), 2, "an address never becomes another instruction");
}

#[test]
fn the_curl_configuration_carries_every_secret_and_escapes_it() {
    let request =
        HttpRequest::new(HttpVerb::Post, url("https://cloud.example.dev/v1/cloud/jobs"), Duration::from_millis(2500))
            .header("Idempotency-Key", "cp-abc")
            .unwrap()
            .bearer(Redacted::new(TOKEN.to_owned()))
            .unwrap()
            .body(b"{\"text\":\"a \\\"quote\\\"\nline\"}".to_vec());
    let config = curl_config(&request, None).unwrap();
    assert!(config.contains("url = \"https://cloud.example.dev/v1/cloud/jobs\"\n"));
    assert!(config.contains(&format!("header = \"Authorization: Bearer {TOKEN}\"\n")));
    assert!(config.contains("header = \"Idempotency-Key: cp-abc\"\n"));
    assert!(config.contains("data-raw = \"{\\\"text\\\":\\\"a \\\\\\\"quote\\\\\\\"\\nline\\\"}\"\n"));
    assert!(config.contains("proto = \"=https\"\n"));
    assert!(config.contains("max-time = \"2.500\"\n"));
}

/// What the configuration cannot carry goes into a file nobody else can read, which does not
/// outlive the exchange.
#[test]
fn a_body_curl_cannot_be_told_inline_travels_in_a_private_file() {
    let request = HttpRequest::new(HttpVerb::Post, url("https://cloud.example.dev/v1"), Duration::from_secs(1));
    for body in [vec![0xff, 0xfe], b"\x01".to_vec(), vec![b'a'; CURL_INLINE_BODY_MAX + 1]] {
        let request = request.clone().body(body.clone());
        assert_eq!(inline_body(&body), None);
        assert_eq!(curl_config(&request, None), Err(TransportFailure::NotPermitted), "never sent without its body");
        let file = BodyFile::create(&body).unwrap();
        let path = file.0.clone();
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert_ne!(crate::hardening::owner_only_effective(&path).unwrap(), Some(false));
        let config = curl_config(&request, Some(&file)).unwrap();
        assert!(config.contains("data-binary = \"@") && !config.contains("data-raw"), "{config}");
        drop(file);
        assert!(!path.exists());
    }
}

/// Hears how much of a body has left.
fn hears() -> (SentPort, Arc<std::sync::Mutex<Vec<usize>>>) {
    let heard = Arc::<std::sync::Mutex<Vec<usize>>>::default();
    let hears = Arc::clone(&heard);
    (Arc::new(move |sent| hears.lock().unwrap().push(sent)), heard)
}

#[test]
fn whoever_waits_for_a_body_hears_how_much_of_it_has_left() {
    let server = TestServer::start(vec![Reply::json(200, "{}"), Reply::json(200, "{}")]);
    let to = || {
        HttpRequest::new(HttpVerb::Post, url(&format!("http://127.0.0.1:{}/v1", server.port)), Duration::from_secs(5))
    };
    let (sent, heard) = hears();
    let body = vec![b'a'; 2 * BODY_PART + 1];
    LoopbackHttpClient::default().exchange(&to().body(body.clone()).telling(sent)).unwrap();
    assert_eq!(*heard.lock().unwrap(), [BODY_PART, 2 * BODY_PART, 2 * BODY_PART + 1]);
    assert!(server.next_request().body == body, "the body arrives whole");
}

/// What curl 8.7.1 of macOS 26 wrote to its error output for a body of 20 MB, sent over the loopback with a limit on the
/// speed on 2026-12-28: a bar about every tenth of a second, over the one before.
#[test]
fn the_bar_curl_draws_says_how_much_of_the_body_has_left() {
    let (sent, heard) = hears();
    let mut bar = bar_of(sent, 20_000_000);
    let said = b"\r                                                                           0.0%\r##########                                                                14.4%\r####################################################################### 100.0%\n";
    // It comes in pieces, wherever they end.
    let (first, rest) = said.split_at(150);
    bar(first);
    assert_eq!(*heard.lock().unwrap(), [0]);
    bar(rest);
    assert_eq!(*heard.lock().unwrap(), [0, 2_880_000, 20_000_000]);
    // What is no bar says nothing.
    bar(b"curl: (60) 12 % of nothing\r##### 250.0%\n");
    assert_eq!(heard.lock().unwrap().len(), 3);

    let plain = HttpRequest::new(HttpVerb::Post, url("https://cloud.example.dev/v1"), Duration::from_secs(1));
    let options = |request: &HttpRequest| {
        let config = curl_config(request, None).unwrap();
        ["silent", "progress-bar"].map(|option| config.lines().any(|line| line == option))
    };
    assert_eq!(options(&plain), [true, false]);
    assert_eq!(options(&plain.telling(hears().0)), [false, true], "it draws none while it is silent");
}

#[test]
fn curl_is_never_told_to_follow_a_redirect() {
    for verb in [HttpVerb::Get, HttpVerb::Post] {
        let config =
            curl_config(&HttpRequest::new(verb, url("https://h.dev/v1/x"), Duration::from_secs(1)), None).unwrap();
        let options: Vec<&str> = config.lines().map(|line| line.split([' ', '=']).next().unwrap()).collect();
        for followed in ["location", "location-trusted", "L", "-L", "--location", "follow", "max-redirs"] {
            assert!(!options.contains(&followed), "{verb:?}: {followed} in {options:?}");
        }
    }
}

#[test]
fn curl_output_skips_interim_responses_and_a_redirect_is_the_final_answer() {
    let output = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 201\r\ncontent-length: 4\r\n\r\nbody";
    let response = parse_curl_output(output).unwrap();
    assert_eq!((response.status, response.body.as_slice()), (201, &b"body"[..]));
    for status in [301, 302, 303, 307, 308] {
        // A body that looks like another response is still this response's body.
        let output = format!("HTTP/2 {status}\r\nLocation: https://b.dev/\r\n\r\nHTTP/2 200\r\n\r\nok");
        let response = parse_curl_output(output.as_bytes()).unwrap();
        assert_eq!((response.status, response.header("location")), (status, Some("https://b.dev/")));
        assert_eq!(response.body, b"HTTP/2 200\r\n\r\nok");
    }
    assert_eq!(parse_curl_output(b"not http"), Err(TransportFailure::TlsOrProtocol));
    assert_eq!(curl_failure(Some(28)), TransportFailure::Timeout);
    assert_eq!(curl_failure(Some(7)), TransportFailure::Unreachable);
    assert_eq!(curl_failure(Some(56)), TransportFailure::ConnectionLost);
    assert_eq!(curl_failure(Some(60)), TransportFailure::TlsOrProtocol);
    assert_eq!(curl_failure(None), TransportFailure::TlsOrProtocol);
}

#[cfg(unix)]
mod fake_curl {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A client whose curl is the script `body`, in a folder of the test `name`.
    fn played(name: &str, body: impl FnOnce(&Path) -> String) -> (PathBuf, CurlHttpsClient) {
        let dir = std::env::temp_dir().join(format!("cp-fake-curl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("curl");
        std::fs::write(&script, body(&dir)).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dir, CurlHttpsClient::new(script, 1024))
    }

    /// One that writes down what it is told and has an answer.
    fn answering(dir: &Path) -> String {
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{argv}'\ncat > '{stdin}'\nprintf 'HTTP/1.1 200 OK\\r\\ncontent-length: 2\\r\\n\\r\\nok'\n",
            argv = dir.join("argv").display(),
            stdin = dir.join("stdin").display(),
        )
    }

    #[test]
    fn curl_runs_with_a_fixed_argument_list_and_reads_the_secrets_from_stdin() {
        let (dir, client) = played("told", answering);
        let request = HttpRequest::new(
            HttpVerb::Get,
            url("https://cloud.example.dev/v1/cloud/jobs/job_1"),
            Duration::from_secs(5),
        )
        .bearer(Redacted::new(TOKEN.to_owned()))
        .unwrap();
        let response = client.exchange(&request).unwrap();
        assert_eq!((response.status, response.body.as_slice()), (200, &b"ok"[..]));
        let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
        assert_eq!(argv, "--disable\n--config\n-\n", "nothing request-specific is an argument");
        let stdin = std::fs::read_to_string(dir.join("stdin")).unwrap();
        assert!(stdin.contains(TOKEN) && stdin.contains("cloud.example.dev/v1/cloud/jobs/job_1"));
        assert_eq!(
            client.exchange(&HttpRequest::new(HttpVerb::Get, url("http://127.0.0.1:1"), Duration::from_secs(1))),
            Err(TransportFailure::NotPermitted)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_server_that_is_reached_by_one_proxy_is_reached_by_no_other_way() {
        let (dir, client) = played("through", answering);
        let proxy = Redacted::new(format!("http://me:{TOKEN}@127.0.0.1:9"));
        let request = HttpRequest::new(HttpVerb::Get, url("https://example.dev/a"), Duration::from_secs(5));
        client.exchange(&request.through(proxy)).unwrap();
        let told = std::fs::read_to_string(dir.join("stdin")).unwrap();
        // Without any exception: that is what the empty one says to curl, whatever its surroundings say.
        assert!(told.contains(&format!("proxy = \"http://me:{TOKEN}@127.0.0.1:9\"\nnoproxy = \"\"\n")), "{told}");
        let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
        assert_eq!(argv, "--disable\n--config\n-\n", "its credential is no argument");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_answer_nobody_waits_for_any_more_is_given_up() {
        let (dir, client) = played("given-up", |_| String::from("#!/bin/sh\nexec sleep 60\n"));
        let looks = Arc::new(AtomicUsize::new(0));
        let looked = Arc::clone(&looks);
        let request = HttpRequest::new(HttpVerb::Get, url("https://example.dev/a"), Duration::from_secs(50))
            .while_waited_for(move || looked.fetch_add(1, Ordering::SeqCst) < 3);
        let began = Instant::now();
        assert_eq!(client.exchange(&request), Err(TransportFailure::Timeout));
        assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
        assert_eq!(looks.load(Ordering::SeqCst), 4);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// The real system curl reads the stdin configuration and its failures map as documented:
/// a plain TCP listener fails the TLS handshake, a closed port refuses the connection.
#[cfg(target_os = "macos")]
#[test]
fn the_system_curl_parses_the_stdin_configuration_and_maps_its_failures() {
    let server = TestServer::start(vec![Reply::Raw(b"not tls".to_vec())]);
    let client = CurlHttpsClient::default();
    let tls = HttpRequest::new(
        HttpVerb::Post,
        url(&format!("https://127.0.0.1:{}/v1/x", server.port)),
        Duration::from_secs(30),
    )
    .bearer(Redacted::new(TOKEN.to_owned()))
    .unwrap()
    .body(b"{\"a\":1}".to_vec());
    assert_eq!(client.exchange(&tls), Err(TransportFailure::TlsOrProtocol));
    let refused =
        HttpRequest::new(HttpVerb::Get, url(&format!("https://127.0.0.1:{}/", closed_port())), Duration::from_secs(30));
    assert_eq!(client.exchange(&refused), Err(TransportFailure::Unreachable));
}

#[test]
fn the_system_client_routes_by_scheme() {
    let server = TestServer::start(vec![Reply::json(204, "")]);
    let client = SystemHttpClient::default();
    let request = HttpRequest::new(HttpVerb::Get, url(&server.base()), Duration::from_secs(5));
    assert_eq!(client.exchange(&request).unwrap().status, 204);
}
