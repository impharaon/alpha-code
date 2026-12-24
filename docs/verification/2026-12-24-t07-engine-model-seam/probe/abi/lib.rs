//! T07: can the pinned `opencode-ai` run one model step inside Node with nothing but Node-API?
//!
//! `open` makes a request and returns what the SDK would send; `answer` gives it a response body and returns the events.
//! The future of the SDK is polled on the caller's thread by hand: no runtime, no thread and no HTTP client of its own.
#![allow(non_camel_case_types, clippy::missing_safety_doc)]

use std::collections::{BTreeMap, VecDeque};
use std::ffi::{CString, c_char, c_void};
use std::future::IntoFuture;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
use opencode_ai::providers::openai_compatible::OpenAiCompatible;
use opencode_ai::transport::{BodyStream, BoxFuture};
use opencode_ai::{AuthSource, Client, HttpOptions, HttpRequest, HttpResponse, Request, TimeoutConfig, Transport, TransportError};

type napi_env = *mut c_void;
type napi_value = *mut c_void;
type napi_callback = unsafe extern "C" fn(napi_env, *mut c_void) -> napi_value;

unsafe extern "C" {
    fn napi_create_function(env: napi_env, name: *const c_char, len: usize, cb: napi_callback, data: *mut c_void, out: *mut napi_value) -> i32;
    fn napi_set_named_property(env: napi_env, object: napi_value, name: *const c_char, value: napi_value) -> i32;
    fn napi_get_cb_info(env: napi_env, info: *mut c_void, argc: *mut usize, argv: *mut napi_value, this: *mut napi_value, data: *mut *mut c_void) -> i32;
    fn napi_get_value_string_utf8(env: napi_env, value: napi_value, buf: *mut c_char, size: usize, out: *mut usize) -> i32;
    fn napi_create_string_utf8(env: napi_env, text: *const c_char, len: usize, out: *mut napi_value) -> i32;
}

/// Keeps what the SDK asks to send and never answers it: sending is the engine's.
#[derive(Clone, Default)]
struct Handed(Arc<Mutex<Option<HttpRequest>>>, Arc<Mutex<VecDeque<Bytes>>>);

impl Transport for Handed {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        *self.0.lock().unwrap() = Some(request);
        let chunks: Vec<_> = self.1.lock().unwrap().drain(..).map(Ok).collect();
        Box::pin(async move {
            if chunks.is_empty() {
                std::future::pending::<()>().await;
            }
            let body: BodyStream = Box::pin(futures_util::stream::iter(chunks));
            Ok(HttpResponse { status: 200, headers: BTreeMap::from([("content-type".into(), "text/event-stream".into())]), body })
        })
    }
}

fn step(base_url: &str, body: Option<String>) -> String {
    let handed = Handed::default();
    let unanswered = body.is_none();
    if let Some(body) = body {
        // Split where a network would not: the SDK has to join the frames itself.
        handed.1.lock().unwrap().extend(body.into_bytes().chunks(7).map(Bytes::copy_from_slice));
    }
    let client = Client::builder().transport(Arc::new(handed.clone())).build().expect("a client without an HTTP stack");
    let model = OpenAiCompatible::with_id("probe", base_url).auth(AuthSource::None).model("m");
    let mut http = HttpOptions::default();
    // Without a deadline of the SDK nothing asks for a timer, so nothing needs a runtime.
    http.timeout = Some(TimeoutConfig::disabled());
    let mut call = Box::pin(client.stream(Request::prompt(model, "hello").http(http)).into_future());
    let mut cx = Context::from_waker(Waker::noop());
    let mut events = Vec::new();
    match call.as_mut().poll(&mut cx) {
        Poll::Pending if unanswered => {}
        Poll::Pending => return "the SDK waits for something that is not the response".into(),
        Poll::Ready(Err(error)) => return format!("error: {error}"),
        Poll::Ready(Ok(mut stream)) => {
            let mut next = Box::pin(async move {
                let mut all = Vec::new();
                while let Some(event) = stream.next().await {
                    all.push(event.map(|event| serde_json::to_value(event).unwrap()).map_err(|error| error.to_string()));
                }
                all
            });
            match next.as_mut().poll(&mut cx) {
                Poll::Ready(all) => events = all,
                Poll::Pending => return "the stream waits after its last byte".into(),
            }
        }
    }
    let sent = handed.0.lock().unwrap().take().expect("a request");
    serde_json::json!({
        "url": sent.url, "headers": sent.headers, "body": sent.body.map(|body| String::from_utf8_lossy(&body).into_owned()),
        "events": events.into_iter().map(|event| event.unwrap_or_else(|error| serde_json::json!({ "error": error }))).collect::<Vec<_>>(),
    }).to_string()
}

unsafe extern "C" fn step_js(env: napi_env, info: *mut c_void) -> napi_value {
    let mut argv = [null_mut(); 2];
    let mut argc = 2;
    // SAFETY: Node calls this on its own thread with a live `env`; every buffer below is as long as it is said to be.
    unsafe {
        napi_get_cb_info(env, info, &mut argc, argv.as_mut_ptr(), null_mut(), null_mut());
        let text = |value| {
            let mut len = 0;
            napi_get_value_string_utf8(env, value, null_mut(), 0, &mut len);
            let mut bytes = vec![0u8; len + 1];
            napi_get_value_string_utf8(env, value, bytes.as_mut_ptr().cast(), len + 1, &mut len);
            bytes.truncate(len);
            String::from_utf8(bytes).unwrap()
        };
        let said = step(&text(argv[0]), (argc > 1).then(|| text(argv[1])));
        let mut out = null_mut();
        napi_create_string_utf8(env, said.as_ptr().cast(), said.len(), &mut out);
        out
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_register_module_v1(env: napi_env, exports: napi_value) -> napi_value {
    let name = CString::new("step").unwrap();
    let mut function = null_mut();
    // SAFETY: as above.
    unsafe {
        napi_create_function(env, name.as_ptr(), 4, step_js, null_mut(), &mut function);
        napi_set_named_property(env, exports, name.as_ptr(), function);
    }
    exports
}
