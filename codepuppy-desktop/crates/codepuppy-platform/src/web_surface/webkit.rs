//! The web views of macOS (`WKWebView`) behind the backend. It carries out the orders it is given and
//! decides nothing: what a page may do is in its [`SurfacePolicy`] and in [`judge`], and who gets a key besides
//! the page in [`handed_on`].
//!
//! This module uses `unsafe`, as two others of the crate do: the system's web view has no other interface.
//! Three rules hold for all of it, and each block says what else it relies on.
//! - **Main thread.** AppKit and WebKit are used there only. Orders come through the main queue, WebKit
//!   calls its delegates on the main thread, and [`host`] looks where it is. Only [`draws`], [`storage`],
//!   [`stores`], [`remove_store`] and [`give`] run elsewhere, and they touch no view.
//! - **Messages.** Every message goes to an object of the class that documents it, with the argument and
//!   result types of the macOS 13.3 SDK or newer. What needs a newer system is asked for in [`draws`]
//!   first, and a missing object ends the function that needs it.
//! - **Ownership.** What `new` and `alloc` return is owned and taken with `from_retained`; every other
//!   object is somebody else's and kept with `retain_raw` before it is used later.
//!
//! Nothing is called while [`VIEWS`] is borrowed, because WebKit may call back at once.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use codepuppy_contracts::entities::WebSurfaceProfile;
use codepuppy_preview::{BesidePage, Drawing, Drawn, OfficeFormat, PageFormat, PageSize, PageZoom, Picture};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rune_objc::cf::NSString;
use rune_objc::foundation::NSData;
use rune_objc::runtime::{objc_getProtocol, objc_lookUpClass};
use rune_objc::{
    AnyObject, BOOL, Block, Class, Imp, NIL, NO, NSPoint, NSRect, NSSize, RcBlock, Retained, Sel, YES, autoreleasepool,
    msg_send, msg_send_super, register_once, sel,
};

use super::drawing::{laid, request};
use super::page::{
    Answer, BRIDGE, CapturedImage, HandedOn, Order, Page, PageEvents, PagePress, Place, StoreId, Verdict,
    bridge_script, handed_on, judge,
};
use super::page_render::{FRAMES, PageCut, PageQuestion, WATCH, beside_page};
use super::partitioned::app_origin_of;
use super::{
    CaptureFrame, DRAWING_PAGE_CSP, DrawingFailure, HTML_PREVIEW_SCHEME, MCP_APP_SCHEME, NetworkAccess, SessionCookie,
    SurfacePlacement, SurfacePolicy, WebSurfaceHandle,
};
use crate::crypto::decode_hex;
use crate::proxy::PROXY_USER;

type Object = Retained<AnyObject>;

/// How long the removal of a storage waits for the views that used it to end, and how often it asks.
const REMOVED_WITHIN: Duration = Duration::from_secs(2);
const RETRY_REMOVAL: Duration = Duration::from_millis(50);
/// How long it waits for the processes that write to the storage to end. One does at once when its view closes,
/// but not before it ran for two seconds, and later on a machine with much to do.
const ENDED_WITHIN: Duration = Duration::from_secs(5);
/// A page whose process ends again sooner than this stays empty.
const REVIVE_EVERY: Duration = Duration::from_secs(10);
/// What a web view calls the name of its page.
const TITLE: &str = "title";
/// The size of a view that has no place yet, in points.
const UNPLACED: NSSize = NSSize { width: 800.0, height: 480.0 };

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    /// The application object, once the shell made it.
    static NSApp: *mut AnyObject;
}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    fn NSHomeDirectory() -> *mut AnyObject;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        info: u32,
    ) -> *mut c_void;
    fn CGContextDrawImage(context: *mut c_void, rect: NSRect, image: *mut c_void);
    fn CGContextRelease(context: *mut c_void);
}

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_after_f(when: u64, queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_time(from: u64, nanoseconds: i64) -> u64;
    fn pthread_main_np() -> c_int;
    fn kill(process: c_int, signal: c_int) -> c_int;
}

/// A web view that is open.
struct View {
    policy: SurfacePolicy,
    events: Option<Arc<dyn PageEvents>>,
    view: Object,
    store: Object,
    /// What `store` is on the disk by, if it is there.
    stored: Option<StoreId>,
    placement: SurfacePlacement,
    page: Option<Rc<Page>>,
    /// The navigation that loads `page`. WebKit names it when it tells how one ended, which may still be
    /// that of the page before.
    navigation: Option<Object>,
    keyboard: Keyboard,
    /// When its page was last loaded again because its process had ended.
    revived: Option<Instant>,
    zoom: PageZoom,
}

impl View {
    /// Whether it is to show a document that is laid out here.
    fn has_document(&self) -> bool {
        self.page.as_ref().is_some_and(|page| page.format.is_some())
    }

    /// Whether it is the one that draws formulas and diagrams.
    fn is_drawing(&self) -> bool {
        is_drawing(&self.policy)
    }
}

/// Whether the user types in a view. A view that leaves its window loses the keyboard, and gets it back
/// when it is there again.
#[derive(Clone, Copy, Default)]
struct Keyboard {
    /// It had it when it was last seen in its window.
    held: bool,
    /// It is in its window again and does not have it yet.
    owed: bool,
}

thread_local! {
    /// The web views there are, on the main thread.
    static VIEWS: RefCell<BTreeMap<WebSurfaceHandle, View>> = const { RefCell::new(BTreeMap::new()) };
    /// The container the shell has for each of them. It may come before the view.
    static CONTAINERS: RefCell<BTreeMap<WebSurfaceHandle, Object>> = const { RefCell::new(BTreeMap::new()) };
    /// The files pages wait for while they are read, each by a number of its own.
    static TASKS: RefCell<BTreeMap<u64, Object>> = const { RefCell::new(BTreeMap::new()) };
}

/// What `pick` takes from the view `handle`; `None` once it is closed.
fn open<T>(handle: WebSurfaceHandle, pick: impl FnOnce(&mut View) -> T) -> Option<T> {
    VIEWS.with_borrow_mut(|views| views.get_mut(&handle).map(pick))
}

/// The surface that `view` draws.
fn handle_of(view: *mut AnyObject) -> Option<WebSurfaceHandle> {
    VIEWS.with_borrow(|views| views.iter().find(|(_, open)| open.view.as_ptr() == view).map(|(handle, _)| *handle))
}

// ── what this system can do ──────────────────────────────────────────────────────────────────

/// The class `name` of WebKit or Foundation.
fn class(name: &CStr) -> Option<&'static Class> {
    // SAFETY: the name is a C string, and a class once registered stays for good.
    unsafe { objc_lookUpClass(name.as_ptr()).as_ref() }
}

// Only its classes are used, and those are looked up by name.
#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_endpoint_create_host(host: *const c_char, port: *const c_char) -> *mut AnyObject;
    #[link_name = "codepuppy_proxy_functions"]
    static PROXY_FUNCTIONS: ProxyFunctions;
}

/// The functions of the Network framework that give a proxy its address and credential, as
/// `Network/proxy_config.h` declares them. They came with macOS 14, and an older system has to start the
/// application all the same: they are weak references, which are null there.
#[repr(C)]
struct ProxyFunctions {
    connect: Option<unsafe extern "C" fn(*mut AnyObject, *mut AnyObject) -> *mut AnyObject>,
    credential: Option<unsafe extern "C" fn(*mut AnyObject, *const c_char, *const c_char)>,
    failover: Option<unsafe extern "C" fn(*mut AnyObject, bool)>,
}

// Rust has no weak references of its own. This is `PROXY_FUNCTIONS`, in the order of its fields.
std::arch::global_asm!(
    ".weak_reference _nw_proxy_config_create_http_connect",
    ".weak_reference _nw_proxy_config_set_username_and_password",
    ".weak_reference _nw_proxy_config_set_failover_allowed",
    ".section __DATA,__const",
    ".private_extern _codepuppy_proxy_functions",
    ".globl _codepuppy_proxy_functions",
    ".p2align 3",
    "_codepuppy_proxy_functions:",
    ".quad _nw_proxy_config_create_http_connect",
    ".quad _nw_proxy_config_set_username_and_password",
    ".quad _nw_proxy_config_set_failover_allowed",
    ".text",
);

/// Whether this system has what a page of `profile` needs. A storage of its own for a wallet and a proxy
/// of its own for an MCP App came with macOS 14. An MCP App also needs the switch that keeps WebRTC from
/// going around its proxy, and every page the switches of [`switch_off`].
pub(super) fn draws(profile: WebSurfaceProfile) -> bool {
    let class_has = |name: &CStr, selector: Sel| {
        // SAFETY: as above, for a method of the class itself.
        class(name).is_some_and(|class| unsafe { msg_send![class, respondsToSelector: selector] })
    };
    // SAFETY: a constant table; the system filled it in when it started the process.
    let ProxyFunctions { connect, credential, failover } = unsafe { &PROXY_FUNCTIONS };
    let own = match profile {
        WebSurfaceProfile::WalletSession => class_has(c"WKWebsiteDataStore", sel!(dataStoreForIdentifier:)),
        WebSurfaceProfile::McpAppSandbox => {
            has(c"WKWebsiteDataStore", sel!(setProxyConfigurations:))
                && has(c"WKPreferences", sel!(_setPeerConnectionEnabled:))
                && connect.is_some()
                && credential.is_some()
                && failover.is_some()
        }
        WebSurfaceProfile::HtmlPreviewSandbox | WebSurfaceProfile::OffscreenHtmlCapture => true,
    };
    own && class_has(c"WKPreferences", sel!(_features)) && has(c"WKPreferences", sel!(_setEnabled:forFeature:))
}

/// Whether objects of the system's class `name` have the method `selector`.
fn has(name: &CStr, selector: Sel) -> bool {
    // SAFETY: the class is registered. This looks the method up and calls nothing.
    class(name).is_some_and(|class| unsafe { msg_send![class, instancesRespondToSelector: selector] })
}

/// Whether previews can lay out documents: the page that does runs scripts, so it needs the switch that
/// keeps WebRTC out as well.
pub(super) fn lays_out() -> bool {
    draws(WebSurfaceProfile::HtmlPreviewSandbox) && has(c"WKPreferences", sel!(_setPeerConnectionEnabled:))
}

/// Whether pictures of a page can be had with nothing behind what is drawn in it.
pub(super) fn draws_formulas() -> bool {
    lays_out()
        && has(c"WKWebView", sel!(_setDrawsBackground:))
        && has(c"WKSnapshotConfiguration", sel!(_setUsesTransparentBackground:))
}

/// The version of WebKit, as its bundle has it.
pub(super) fn version() -> String {
    autoreleasepool(|| {
        let key = text("CFBundleVersion");
        let (Some(view), Some(bundles)) = (class(c"WKWebView"), class(c"NSBundle")) else { return String::new() };
        // SAFETY: a class has a bundle, which has a string or null for the key. Both may be asked on any thread.
        unsafe {
            let bundle: *mut AnyObject = msg_send![bundles, bundleForClass: view];
            read(msg_send![bundle, objectForInfoDictionaryKey: key.as_objc_ptr()])
        }
    })
}

/// Whether this process is an application that runs its events: in any other nothing carries out an order,
/// and nothing was ever drawn. The main thread says so; no other one asks the application.
static APPLICATION: AtomicU8 = AtomicU8::new(NONE);
const NONE: u8 = 0;
const RUNS: u8 = 1;
const ENDED: u8 = 2;

fn is_main_thread() -> bool {
    // SAFETY: only asks which thread this is.
    unsafe { pthread_main_np() != 0 }
}

pub(super) fn application_draws() -> bool {
    // SAFETY: AppKit sets the pointer once and keeps the object; `isRunning` only reads a flag.
    let runs = is_main_thread() && unsafe { !NSApp.is_null() && msg_send![NSApp, isRunning] };
    if runs {
        APPLICATION.store(RUNS, Ordering::Release);
    }
    runs
}

/// Whether somebody carries out the orders.
pub(super) fn runs() -> bool {
    APPLICATION.load(Ordering::Acquire) == RUNS
}

pub(super) fn application_ends() {
    APPLICATION.compare_exchange(RUNS, ENDED, Ordering::AcqRel, Ordering::Acquire).ok();
}

pub(super) fn between_events<W: FnOnce() + 'static>(delay: Duration, work: W) {
    extern "C" fn carry_out<W: FnOnce()>(work: *mut c_void) {
        // SAFETY: the pointer is the box made below, and the queue calls this once for it.
        let work = unsafe { Box::from_raw(work.cast::<W>()) };
        autoreleasepool(work);
    }
    const NOW: u64 = 0;
    // Another thread may not hand its work over.
    if !is_main_thread() {
        return;
    }
    let work = Box::into_raw(Box::new(work)).cast();
    let delay = i64::try_from(delay.as_nanos()).unwrap_or(i64::MAX);
    // SAFETY: the main queue lasts as long as the process, and `carry_out` takes the box over. The work was
    // made on the thread that carries it out.
    unsafe { dispatch_after_f(dispatch_time(NOW, delay), &raw const _dispatch_main_q, work, carry_out::<W>) }
}

// ── the orders ───────────────────────────────────────────────────────────────────────────────

/// Has the main thread carry out `order` after those given before it. Waits for nothing.
pub(super) fn give(order: Order) {
    extern "C" fn carry_out(order: *mut c_void) {
        // SAFETY: the pointer is the box made below, and the queue calls this once for it.
        let order = unsafe { Box::from_raw(order.cast::<Order>()) };
        application_draws();
        autoreleasepool(|| execute(*order));
    }
    let order = Box::into_raw(Box::new(order)).cast();
    // SAFETY: the main queue lasts as long as the process, and `carry_out` takes the box over. An order is
    // `Send`; what it creates stays on the main thread.
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, order, carry_out) }
}

fn execute(order: Order) {
    match order {
        Order::Create { handle, policy, store: stored, events } => {
            if let Some((view, store)) = create(&policy, stored) {
                if let Some(stored) = stored {
                    writers(stored, |writers| writers.unknown += 1);
                }
                let placement = SurfacePlacement::Detached;
                let (page, navigation, keyboard, revived) = (None, None, Keyboard::default(), None);
                let (policy, zoom) = (*policy, PageZoom::default());
                let open =
                    View { policy, events, view, store, stored, placement, page, navigation, keyboard, revived, zoom };
                VIEWS.with_borrow_mut(|views| views.insert(handle, open));
            }
        }
        Order::Load { handle, page } => load(handle, page),
        Order::Place { handle, placement } => {
            let before = open(handle, |open| std::mem::replace(&mut open.placement, placement));
            let had_focus = matches!(before, Some(SurfacePlacement::Attached { focused: true, .. }));
            settle(handle, !had_focus);
        }
        Order::Zoom { handle, zoom } => {
            open(handle, |open| open.zoom = zoom);
            size(handle);
        }
        Order::PlayFrom { handle, seconds } => play_from(handle, seconds),
        Order::Draw { handle, drawing, done } => draw(handle, drawing, done),
        Order::Ask { handle, asked, done } => ask(handle, &asked, done),
        Order::Take { handle, cut, done } => take(handle, cut, done),
        Order::Serve { task, address, found } => serve(task, &address, found),
        Order::Tell { handle, message, credit } => tell(handle, message.as_deref(), credit),
        Order::Destroy { handle } => destroy(handle),
        Order::Remove { store, done } => remove(store, done),
    }
}

/// Who may write to a storage. No view does: each has a process of the system for the network, which keeps the
/// storage and the cache. It may still make a folder that was removed when the view is long closed: it writes what
/// came for a page a second later, and whenever it has its turn. Only its end is the end of that.
#[derive(Default)]
struct Writers {
    /// The views that are open, and those closed whose process the system has not named yet.
    unknown: usize,
    /// The processes of the closed ones.
    processes: BTreeSet<c_int>,
}

/// The storages this run had a view on, until nobody writes to them any more.
static WRITERS: Mutex<BTreeMap<StoreId, Writers>> = Mutex::new(BTreeMap::new());

fn writers(store: StoreId, change: impl FnOnce(&mut Writers)) {
    change(WRITERS.lock().unwrap_or_else(PoisonError::into_inner).entry(store).or_default());
}

/// Whether somebody may still write to `store`.
fn is_written(store: StoreId) -> bool {
    let mut all = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(writers) = all.get_mut(&store) else { return false };
    // SAFETY: signal 0 is none: this only asks whether the process is there.
    writers.processes.retain(|process| unsafe { kill(*process, 0) } == 0);
    let is_written = writers.unknown > 0 || !writers.processes.is_empty();
    if !is_written {
        all.remove(&store);
    }
    is_written
}

/// Notes which process writes to `store`, called `stored` on the disk, for a view that is closed now. One that is
/// just being started has no number yet: `store` is kept until it has, but not after `deadline`. One that stays
/// without a number may always write. A system that names no process leaves it to the look at the disk.
fn leave(stored: StoreId, store: Object, deadline: Instant) {
    // SAFETY: the storage is asked whether it knows the private methods before it gets them. Neither starts a
    // process.
    let process: Option<c_int> = unsafe {
        let known: bool = msg_send![store.as_ptr(), respondsToSelector: sel!(_networkProcessExists)];
        let known = known && msg_send![store.as_ptr(), respondsToSelector: sel!(_networkProcessIdentifier)];
        let exists = known && msg_send![store.as_ptr(), _networkProcessExists];
        exists.then(|| msg_send![store.as_ptr(), _networkProcessIdentifier])
    };
    match process {
        Some(..=0) if Instant::now() < deadline => {
            between_events(RETRY_REMOVAL, move || leave(stored, store, deadline));
        }
        Some(..=0) => {}
        process => writers(stored, |writers| {
            writers.unknown -= 1;
            writers.processes.extend(process);
        }),
    }
}

/// Has the cookies a page set in `store` written to the disk now. The system does that by itself ten seconds
/// after the last one, its process for the network lives until then, and it would write them where the storage
/// was removed meanwhile. Nobody waits for the answer, and nothing keeps the storage for it: a process that is
/// stuck would hold up the removal. A system without the method takes its ten seconds.
fn write_cookies(store: &Object) {
    let written = RcBlock::<dyn Fn()>::new(|| ());
    // SAFETY: the cookie store is the data store's and is asked for the private method before it gets it. It
    // keeps the block until it called it.
    unsafe {
        let cookies: *mut AnyObject = msg_send![store.as_ptr(), httpCookieStore];
        if msg_send![cookies, respondsToSelector: sel!(_flushCookiesToDiskWithCompletionHandler:)] {
            msg_send![cookies, _flushCookiesToDiskWithCompletionHandler: written.as_ptr()]
        }
    }
}

/// Removes the storage `store` and waits until it is gone for good: what is there by now at once, and what was
/// written meanwhile when nobody writes any more. Never from the main thread, which does it. Returns
/// whether the disk shows nothing of it and nobody can change that: without an application nobody removes what
/// another run left there, and what the system has in another home than ours stays there ([`storage`]).
pub(super) fn remove_store(store: StoreId) -> bool {
    if storage().is_none() {
        return false;
    }
    match APPLICATION.load(Ordering::Acquire) {
        RUNS if is_main_thread() => return false,
        RUNS => {}
        _ => return !is_written(store) && !is_stored(store),
    }
    let is_ended = || {
        let deadline = Instant::now() + ENDED_WITHIN;
        while is_written(store) {
            if Instant::now() > deadline || has_ended() {
                return false;
            }
            thread::sleep(RETRY_REMOVAL);
        }
        true
    };
    // The system says that all is removed even if somebody wrote meanwhile. The disk says what is there.
    is_removed(store) && is_ended() && (!is_stored(store) || is_removed(store) && !is_stored(store))
}

/// Has `store` removed. The system refuses while a view that used it is still closing, so it is asked
/// again.
fn is_removed(store: StoreId) -> bool {
    let deadline = Instant::now() + REMOVED_WITHIN;
    loop {
        let (done, said) = mpsc::channel();
        give(Order::Remove { store, done });
        let answer = loop {
            match said.recv_timeout(RETRY_REMOVAL) {
                // The main thread may be waiting for this one by now: it is asked no more once it ends.
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline && !has_ended() => {}
                answer => break answer,
            }
        };
        match answer {
            Ok(true) => return true,
            Ok(false) if Instant::now() + RETRY_REMOVAL < deadline && !has_ended() => thread::sleep(RETRY_REMOVAL),
            _ => return false,
        }
    }
}

fn has_ended() -> bool {
    APPLICATION.load(Ordering::Acquire) == ENDED
}

/// Whether the system has something on the disk under `store`. What cannot be looked at may be there.
fn is_stored(store: StoreId) -> bool {
    stores().map_or(true, |stores| stores.iter().any(|(found, _)| *found == store))
}

/// Every storage the system has on the disk for this application, and its folder there.
pub(super) fn stores() -> io::Result<Vec<(StoreId, PathBuf)>> {
    let storage = storage().ok_or(io::ErrorKind::NotFound)?;
    let folders = match fs::read_dir(storage.join("WebsiteDataStore")) {
        Ok(folders) => folders,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let folders = folders.map(|folder| Ok(folder?.path())).collect::<io::Result<Vec<PathBuf>>>()?;
    let id = |folder: &Path| {
        let name = folder.file_name()?.to_str()?.replace('-', "");
        decode_hex(&name)?.try_into().ok()
    };
    Ok(folders.into_iter().filter_map(|folder| Some((id(&folder)?, folder))).collect())
}

/// The folder with every storage of this application: the system names it after the bundle or, for a program
/// without one, after the process. The system has it in the home of the account, whatever home this process
/// was given. Where that is another one, what lies there is of another installation: it is not named here, so
/// nobody lists or removes it.
pub(super) fn storage() -> Option<PathBuf> {
    autoreleasepool(|| {
        // SAFETY: what is asked is an object or null, messages to null answer null, and all of it may be
        // asked on any thread. The strings are copied before the pool ends.
        let (home, name) = unsafe {
            let bundle: *mut AnyObject = msg_send![class(c"NSBundle")?, mainBundle];
            let mut name = read(msg_send![bundle, bundleIdentifier]);
            if name.is_empty() {
                let process: *mut AnyObject = msg_send![class(c"NSProcessInfo")?, processInfo];
                name = read(msg_send![process, processName]);
            }
            (read(NSHomeDirectory()), name)
        };
        let is_own = !name.is_empty() && is_home_of_this_process(Path::new(&home));
        is_own.then(|| PathBuf::from(home).join("Library/WebKit").join(name))
    })
}

/// Whether `home` is the home this process was given, however the two are spelled.
fn is_home_of_this_process(home: &Path) -> bool {
    let Ok(given) = crate::data_root::user_home() else { return false };
    let [given, home] = [&given, home].map(fs::canonicalize);
    given.is_ok_and(|given| home.is_ok_and(|home| home == given))
}

fn remove(store: StoreId, done: mpsc::Sender<bool>) {
    let removed = RcBlock::<dyn Fn(*mut AnyObject)>::new(move |error: *mut AnyObject| {
        done.send(error.is_null()).ok();
    });
    // The system crashes when it removes a storage before anything of its web view was made. This makes some of
    // it, and it is not needed for longer.
    drop(new(c"WKWebViewConfiguration"));
    if let (Some(stores), Some(id)) = (class(c"WKWebsiteDataStore"), uuid(store)) {
        // SAFETY: the profile that has storage needs the class method. The block lives until it was called.
        unsafe { msg_send![stores, removeDataStoreForIdentifier: id.as_ptr(), completionHandler: removed.as_ptr()] }
    }
}

// ── a view ───────────────────────────────────────────────────────────────────────────────────

fn new(name: &CStr) -> Option<Object> {
    // SAFETY: `new` returns an owned object of a class without arguments.
    unsafe { Retained::from_retained(msg_send![class(name)?, new]) }
}

fn text(value: &str) -> NSString {
    NSString::from_str(value)
}

/// The characters of the `NSString` at `string`; nothing for null.
fn read(string: *mut AnyObject) -> String {
    if string.is_null() {
        return String::new();
    }
    // SAFETY: the caller has an `NSString`. Its characters are copied before the pool that owns them ends.
    unsafe {
        let characters: *const c_char = msg_send![string, UTF8String];
        if characters.is_null() { String::new() } else { CStr::from_ptr(characters).to_string_lossy().into_owned() }
    }
}

fn url(address: &str) -> Option<Object> {
    let address = text(address);
    // SAFETY: `URLWithString:` takes a string and returns a URL or null.
    unsafe { Retained::retain_raw(msg_send![class(c"NSURL")?, URLWithString: address.as_objc_ptr()]) }
}

fn uuid(id: StoreId) -> Option<Object> {
    // SAFETY: the initializer reads the sixteen bytes and returns the owned object.
    unsafe {
        let allocated: *mut AnyObject = msg_send![class(c"NSUUID")?, alloc];
        Retained::from_retained(msg_send![allocated, initWithUUIDBytes: id.as_ptr()])
    }
}

/// The address of the `NSURLRequest` at `request`.
fn address_of(request: *mut AnyObject) -> String {
    // SAFETY: a request has a URL, and messages to null answer null.
    unsafe {
        let url: *mut AnyObject = msg_send![request, URL];
        read(msg_send![url, absoluteString])
    }
}

/// The storage of a page under `policy`: the wallet's own, `stored` on the disk, or one in memory that is
/// gone with the view, behind the proxy of the view if it has one.
fn data_store(policy: &SurfacePolicy, stored: Option<StoreId>) -> Option<Object> {
    let stores = class(c"WKWebsiteDataStore")?;
    if let Some(stored) = stored {
        let id = uuid(stored)?;
        // SAFETY: `draws` found the method before the surface was opened.
        return unsafe { Retained::retain_raw(msg_send![stores, dataStoreForIdentifier: id.as_ptr()]) };
    }
    // SAFETY: returns a new storage in memory.
    let store: Object = unsafe { Retained::retain_raw(msg_send![stores, nonPersistentDataStore]) }?;
    match &policy.network {
        NetworkAccess::LoopbackProxy { port, token, .. } => put_behind_proxy(&store, *port, token.expose_secret())?,
        // Nothing is behind it. A system without the functions leaves the page to its rules and switches.
        NetworkAccess::None => put_behind_proxy(&store, NOBODY, "").unwrap_or_default(),
        NetworkAccess::PinnedOrigin(_) => {}
    }
    Some(store)
}

/// A port of this machine nobody answers on: it is reserved, and only the system itself could take it.
const NOBODY: u16 = 1;

/// Sends everything a page asks for from `store` to the proxy on `port`, and nowhere if that does not answer.
/// Only what is on this machine itself the system asks directly, whatever the proxy: there the rules of the
/// page are the wall.
fn put_behind_proxy(store: &Object, port: u16, token: &str) -> Option<()> {
    let [port, token, user] = [&port.to_string(), token, PROXY_USER].map(|text| std::ffi::CString::new(text).ok());
    let (port, token, user) = (port?, token?, user?);
    // SAFETY: the functions have the signatures of their headers and are there with the one of the storage,
    // the strings live through the calls, and `create` functions return owned objects. The array keeps the
    // configuration.
    unsafe {
        let ProxyFunctions { connect, credential, failover } = &PROXY_FUNCTIONS;
        let (connect, credential, failover) = ((*connect)?, (*credential)?, (*failover)?);
        let endpoint = Retained::from_retained(nw_endpoint_create_host(c"127.0.0.1".as_ptr(), port.as_ptr()))?;
        let proxy = Retained::from_retained(connect(endpoint.as_ptr(), NIL))?;
        credential(proxy.as_ptr(), user.as_ptr(), token.as_ptr());
        // A proxy that does not answer is no reason to go without it.
        failover(proxy.as_ptr(), false);
        let proxies: *mut AnyObject = msg_send![class(c"NSArray")?, arrayWithObject: proxy.as_ptr()];
        let (): () = msg_send![store.as_ptr(), setProxyConfigurations: proxies];
    }
    Some(())
}

/// What a document has the system do for a page it only announces: connect to its host, and look the host
/// up. No CSP covers either, so a document could tell a server that it was opened, or in the name of a
/// host all that a script knows. The first is as old as the systems this runs on, the second is not.
const ANNOUNCED: [&str; 2] = ["LinkPreconnect", "LinkDNSPrefetchEnabled"];

/// Screen Time watches the pages of an application since macOS 26. The system ends the application when a
/// view closes before Screen Time answered for it, so no page takes part, as none did before.
const SCREEN_TIME: &str = "ScreenTimeEnabled";

/// Switches off what the pages of `profile` do without. A page of a document that could still announce
/// others is not made.
fn switch_off(preferences: *mut AnyObject, profile: WebSurfaceProfile) -> Option<()> {
    let is_document = profile != WebSurfaceProfile::WalletSession;
    let mut quiet = !is_document;
    // SAFETY: `draws` found both methods. The array is the class's own list of features, each of which has
    // a key, and the preferences take any of them.
    unsafe {
        let features: *mut AnyObject = msg_send![class(c"WKPreferences")?, _features];
        let count: usize = msg_send![features, count];
        for at in 0..count {
            let feature: *mut AnyObject = msg_send![features, objectAtIndex: at];
            let key = read(msg_send![feature, key]);
            if key == SCREEN_TIME || is_document && ANNOUNCED.contains(&key.as_str()) {
                let (): () = msg_send![preferences, _setEnabled: NO, forFeature: feature];
                quiet |= key == ANNOUNCED[0];
            }
        }
    }
    quiet.then_some(())
}

/// A new web view under `policy`, in no window, and its storage, which is `stored` on the disk if it is there.
fn create(policy: &SurfacePolicy, stored: Option<StoreId>) -> Option<(Object, Object)> {
    let (configuration, store, delegate) = (new(c"WKWebViewConfiguration")?, data_store(policy, stored)?, delegate()?);
    let (wallet, app) = (WebSurfaceProfile::WalletSession, WebSurfaceProfile::McpAppSandbox);
    let size = match &policy.capture {
        Some(capture) => NSSize::new(f64::from(capture.css_width), f64::from(capture.css_height)),
        None => UNPLACED,
    };
    // SAFETY: the setters are WKWebViewConfiguration's and those of the objects it has; the private one was
    // found by `draws` or `lays_out`. The configuration is copied by the view, which keeps what it needs. The delegate
    // lives as long as the thread.
    unsafe {
        let (): () = msg_send![configuration.as_ptr(), setWebsiteDataStore: store.as_ptr()];
        if policy.profile != wallet {
            let scheme = text(if policy.profile == app { MCP_APP_SCHEME } else { HTML_PREVIEW_SCHEME });
            let (): () = msg_send![configuration.as_ptr(), setURLSchemeHandler: delegate.as_ptr(),
                forURLScheme: scheme.as_objc_ptr()];
        }
        switch_off(msg_send![configuration.as_ptr(), preferences], policy.profile)?;
        let runs_scripts = policy.lays_out() || policy.renders_page();
        if policy.profile == app || runs_scripts {
            let preferences: *mut AnyObject = msg_send![configuration.as_ptr(), preferences];
            let (): () = msg_send![preferences, _setPeerConnectionEnabled: NO];
        }
        if policy.renders_page() {
            let preferences: *mut AnyObject = msg_send![configuration.as_ptr(), preferences];
            // Nobody sees the page, and it is waited for: its timers go on as they would in a window. A system that
            // has no such switch lets it take a little longer.
            if msg_send![preferences, respondsToSelector: sel!(_setHiddenPageDOMTimerThrottlingEnabled:)] {
                let (): () = msg_send![preferences, _setHiddenPageDOMTimerThrottlingEnabled: NO];
            }
            let controller: *mut AnyObject = msg_send![configuration.as_ptr(), userContentController];
            add_script(controller, FRAMES, &page_world()?)?;
            add_script(controller, WATCH, &bridge_world()?)?;
        }
        if policy.profile == app {
            install_bridge(msg_send![configuration.as_ptr(), userContentController], &delegate, policy)?;
        } else if policy.profile != wallet {
            let page: *mut AnyObject = msg_send![configuration.as_ptr(), defaultWebpagePreferences];
            // The page that lays out Office documents runs its own scripts, which its CSP names, and so does one that
            // is drawn.
            let (): () = msg_send![page, setAllowsContentJavaScript: BOOL::from(runs_scripts)];
        }
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let allocated: *mut AnyObject = msg_send![page_view()?, alloc];
        let view: *mut AnyObject = msg_send![allocated, initWithFrame: frame, configuration: configuration.as_ptr()];
        let view: Object = Retained::from_retained(view)?;
        let (): () = msg_send![view.as_ptr(), setNavigationDelegate: delegate.as_ptr()];
        let (): () = msg_send![view.as_ptr(), setUIDelegate: delegate.as_ptr()];
        if is_drawing(policy) {
            let (): () = msg_send![view.as_ptr(), _setDrawsBackground: NO];
        }
        // A preview of a link would load a page nobody decided about.
        let (): () = msg_send![view.as_ptr(), setAllowsLinkPreview: NO];
        if policy.profile == wallet {
            const ONLY_THAT_IT_CHANGED: usize = 0;
            let title = text(TITLE);
            let (): () = msg_send![view.as_ptr(), addObserver: delegate.as_ptr(), forKeyPath: title.as_objc_ptr(),
                options: ONLY_THAT_IT_CHANGED, context: std::ptr::null_mut::<c_void>()];
        }
        Some((view, store))
    }
}

/// The world the scripts of a page run in.
fn page_world() -> Option<Object> {
    // SAFETY: returns the one there is.
    unsafe { Retained::retain_raw(msg_send![class(c"WKContentWorld")?, pageWorld]) }
}

/// The world of the application, apart from every page. The bridge of an MCP App runs there.
fn bridge_world() -> Option<Object> {
    let name = text(BRIDGE);
    // SAFETY: returns the world of that name, the same one every time.
    unsafe { Retained::retain_raw(msg_send![class(c"WKContentWorld")?, worldWithName: name.as_objc_ptr()]) }
}

/// Puts the bridge in the trusted shell of the MCP App, and in none of its frames.
fn install_bridge(controller: *mut AnyObject, delegate: &Object, policy: &SurfacePolicy) -> Option<()> {
    let (world, name) = (bridge_world()?, text(BRIDGE));
    // SAFETY: the controller is the configuration's. It keeps the handler.
    unsafe {
        let (): () = msg_send![controller, addScriptMessageHandler: delegate.as_ptr(),
            contentWorld: world.as_ptr(), name: name.as_objc_ptr()];
    }
    add_script(controller, &bridge_script(&app_origin_of(policy)?), &world)
}

/// Has `source` run in `world` of every page `controller` is for, before the page has anything, and in none of its
/// frames.
fn add_script(controller: *mut AnyObject, source: &str, world: &Object) -> Option<()> {
    const AT_START: isize = 0;
    let source = text(source);
    // SAFETY: the controller is that of a configuration. It keeps the script.
    unsafe {
        let allocated: *mut AnyObject = msg_send![class(c"WKUserScript")?, alloc];
        let script: *mut AnyObject = msg_send![allocated, initWithSource: source.as_objc_ptr(),
            injectionTime: AT_START, forMainFrameOnly: YES, inContentWorld: world.as_ptr()];
        let script: Object = Retained::from_retained(script)?;
        let (): () = msg_send![controller, addUserScript: script.as_ptr()];
    }
    Some(())
}

fn load(handle: WebSurfaceHandle, page: Page) {
    let page = Rc::new(page);
    let kept = open(handle, |open| {
        open.page = Some(Rc::clone(&page));
        // Whatever ends from here on until this page is on its way is another one.
        open.navigation = None;
        (open.view.clone(), open.store.clone())
    });
    let Some((view, store)) = kept else { return };
    if page.format.is_some() {
        show(&view, false);
    }
    let Some(cookie) = &page.cookie else { return visit(handle, &page) };
    let signed_in = Rc::clone(&page);
    sign_in(&store, cookie, move || visit(handle, &signed_in));
}

/// Has the view `handle` go to `page`, if it is still the one it is to show.
fn visit(handle: WebSurfaceHandle, page: &Rc<Page>) {
    // Another page may have been asked for since, or the view closed.
    let still =
        |open: &mut View| open.page.as_ref().is_some_and(|now| Rc::ptr_eq(now, page)).then(|| open.view.clone());
    let Some(view) = open(handle, still).flatten() else { return };
    let navigation = go(&view, &page.url);
    if navigation.is_none() {
        drop((page.capture.take(), page.loaded.take()));
        not_shown(handle);
    }
    open(handle, |open| open.navigation = navigation);
}

/// Has `view` go to `address`. Returns the navigation, if that is an address.
fn go(view: &Object, address: &str) -> Option<Object> {
    let (url, requests) = (url(address)?, class(c"NSURLRequest")?);
    // SAFETY: the view keeps the request it is given. The navigation is its own, or null.
    unsafe {
        let request: *mut AnyObject = msg_send![requests, requestWithURL: url.as_ptr()];
        Retained::retain_raw(msg_send![view.as_ptr(), loadRequest: request])
    }
}

/// Puts `cookie` in `store` as its origin would have set it, then calls `then`. It has no expiry of its
/// own, so WebKit keeps it in memory and never writes it down.
fn sign_in(store: &Object, cookie: &SessionCookie, then: impl Fn() + 'static) {
    let made = || {
        let (value, name) = (text(cookie.header().expose_secret()), text("Set-Cookie"));
        let origin = url(&cookie.origin().serialize())?;
        // SAFETY: the dictionary keeps both strings, and the array that is returned its cookies.
        unsafe {
            let header: *mut AnyObject = msg_send![class(c"NSDictionary")?, dictionaryWithObject: value.as_objc_ptr(),
                forKey: name.as_objc_ptr()];
            let cookies: *mut AnyObject = msg_send![class(c"NSHTTPCookie")?, cookiesWithResponseHeaderFields: header,
                forURL: origin.as_ptr()];
            Retained::retain_raw(msg_send![cookies, firstObject])
        }
    };
    let Some(cookie): Option<Object> = made() else { return then() };
    let done = RcBlock::<dyn Fn()>::new(then);
    // SAFETY: the cookie store is the data store's, and it keeps the block until it called it.
    unsafe {
        let cookies: *mut AnyObject = msg_send![store.as_ptr(), httpCookieStore];
        msg_send![cookies, setCookie: cookie.as_ptr(), completionHandler: done.as_ptr()]
    }
}

/// Brings the view `handle` to where it was placed: into its container, or out of every window. A view
/// in no window draws nothing. `focus` is whether it takes the keyboard if it is placed with it: a view
/// that only moved leaves the keyboard where the user has it now.
fn settle(handle: WebSurfaceHandle, focus: bool) {
    let Some((view, placement)) = open(handle, |open| (open.view.clone(), open.placement)) else { return };
    let container = CONTAINERS.with_borrow(|containers| containers.get(&handle).cloned());
    // SAFETY: both are views of this application. The container keeps what is put into it.
    unsafe {
        let within: *mut AnyObject = msg_send![view.as_ptr(), superview];
        match (placement, container) {
            (SurfacePlacement::Attached { focused, .. }, Some(container)) => {
                if within != container.as_ptr() {
                    note_keyboard(handle, &view);
                    const WIDTH_AND_HEIGHT: usize = 2 | 16;
                    let bounds: NSRect = msg_send![container.as_ptr(), bounds];
                    let (): () = msg_send![view.as_ptr(), setFrame: bounds];
                    let (): () = msg_send![view.as_ptr(), setAutoresizingMask: WIDTH_AND_HEIGHT];
                    let (): () = msg_send![container.as_ptr(), addSubview: view.as_ptr()];
                    open(handle, |open| open.keyboard.owed = open.keyboard.held);
                }
                if focused && focus {
                    open(handle, |open| open.keyboard.owed = true);
                }
                note_keyboard(handle, &view);
            }
            _ if !within.is_null() => {
                note_keyboard(handle, &view);
                let (): () = msg_send![view.as_ptr(), removeFromSuperview];
            }
            _ => {}
        }
    }
}

/// Gives the view `handle` the keyboard if it is owed it, or notes whether it has it. Only of a view the
/// user can see: the window takes the keyboard from one it hides.
fn note_keyboard(handle: WebSurfaceHandle, view: &Object) {
    // SAFETY: a view has a window or null, which answers null, and the responder is asked whether it knows
    // the message of a view before it gets that.
    unsafe {
        let window: *mut AnyObject = msg_send![view.as_ptr(), window];
        if window.is_null() || msg_send![view.as_ptr(), isHiddenOrHasHiddenAncestor] {
            return;
        }
        if open(handle, |open| std::mem::take(&mut open.keyboard.owed)) == Some(true) {
            let _: BOOL = msg_send![window, makeFirstResponder: view.as_ptr()];
        }
        let responder: *mut AnyObject = msg_send![window, firstResponder];
        let is_view: bool = msg_send![responder, respondsToSelector: sel!(isDescendantOf:)];
        let held = is_view && msg_send![responder, isDescendantOf: view.as_ptr()];
        open(handle, |open| open.keyboard.held = held);
    }
}

/// Has the view `handle` drawn in `container`, whenever it is placed. Only the thread that draws has one.
pub(super) fn host(handle: WebSurfaceHandle, container: &dyn HasWindowHandle) {
    if !is_main_thread() {
        return;
    }
    let Ok(RawWindowHandle::AppKit(container)) = container.window_handle().map(|handle| handle.as_raw()) else {
        return;
    };
    // SAFETY: the handle names a live `NSView` while it is borrowed, and it is kept before that ends.
    let Some(container) = (unsafe { Retained::retain_raw(container.ns_view.as_ptr().cast::<AnyObject>()) }) else {
        return;
    };
    let known = CONTAINERS
        .with_borrow(|containers| containers.get(&handle).is_some_and(|known| known.as_ptr() == container.as_ptr()));
    if !known {
        CONTAINERS.with_borrow_mut(|containers| containers.insert(handle, container));
        settle(handle, true);
    } else if let Some(view) = open(handle, |open| open.view.clone()) {
        note_keyboard(handle, &view);
    }
}

fn destroy(handle: WebSurfaceHandle) {
    CONTAINERS.with_borrow_mut(|containers| containers.remove(&handle));
    let Some(closed) = VIEWS.with_borrow_mut(|views| views.remove(&handle)) else { return };
    // SAFETY: the view is still kept here. It ends with `closed`, and its process with it. The one delegate
    // watches the title of every wallet from its first moment on.
    unsafe {
        if let Some(delegate) = delegate().filter(|_| closed.policy.profile == WebSurfaceProfile::WalletSession) {
            let title = text(TITLE);
            let (): () =
                msg_send![closed.view.as_ptr(), removeObserver: delegate.as_ptr(), forKeyPath: title.as_objc_ptr()];
        }
        let (): () = msg_send![closed.view.as_ptr(), stopLoading];
        let (): () = msg_send![closed.view.as_ptr(), setNavigationDelegate: NIL];
        let (): () = msg_send![closed.view.as_ptr(), setUIDelegate: NIL];
        let (): () = msg_send![closed.view.as_ptr(), removeFromSuperview];
    }
    if let Some(stored) = closed.stored {
        write_cookies(&closed.store);
        leave(stored, closed.store, Instant::now() + ENDED_WITHIN);
    }
}

/// Lets the window behind `view` be seen or not. A view that is not seen is drawn all the same, which a
/// hidden one is not: what is laid out in it needs that.
fn show(view: &Object, is_seen: bool) {
    // SAFETY: every view takes an alpha value.
    unsafe { msg_send![view.as_ptr(), setAlphaValue: f64::from(u8::from(is_seen))] }
}

/// Shows the document of `handle` at the size it is to have. The page that lays it out fits it to the
/// width itself, and has slides of its own size; the rest is the zoom of the view.
fn size(handle: WebSurfaceHandle) {
    let known = open(handle, |open| {
        let format = open.page.as_ref().and_then(|page| page.format);
        (open.view.clone(), open.zoom, format, open.policy.lays_out())
    });
    let Some((view, zoom, format, lays_out)) = known else { return };
    let percent = match zoom {
        PageZoom::FitWidth => None,
        PageZoom::Percent(percent) => Some(percent),
    };
    if lays_out {
        let zoom = percent.map_or_else(
            || String::from(r#"{"kind":"fit-width"}"#),
            |percent| format!(r#"{{"kind":"percent","value":{percent}}}"#),
        );
        let body = "return String(globalThis.__codepuppyOfficeZoom?.(JSON.parse(zoom)))";
        ask_page(&view, body, Some(("zoom", &zoom)), |_| {});
    }
    let factor = percent
        .filter(|_| format != Some(PageFormat::Office(OfficeFormat::Pptx)))
        .map_or(1.0, |percent| f64::from(percent) / 100.0);
    // SAFETY: takes a factor above zero.
    unsafe { msg_send![view.as_ptr(), setPageZoom: factor] }
}

/// Has the page in `handle` play what it has laid out from `seconds` on.
fn play_from(handle: WebSurfaceHandle, seconds: u32) {
    let Some(view) = open(handle, |open| open.view.clone()) else { return };
    let body = "globalThis.__codepuppyPlayFrom?.(Number(seconds))";
    ask_page(&view, body, Some(("seconds", &seconds.to_string())), |_| {});
}

/// Runs `body` in the page of `view`, with one named string if it needs one, and hands its answer to
/// `answered`: a string, or nothing when there is none.
fn ask_page(view: &Object, body: &str, given: Option<(&str, &str)>, answered: impl Fn(String) + 'static) {
    ask_in(page_world(), view, body, given, answered);
}

/// The same in `world`.
fn ask_in(
    world: Option<Object>,
    view: &Object,
    body: &str,
    given: Option<(&str, &str)>,
    answered: impl Fn(String) + 'static,
) {
    let (Some(world), Some(dictionaries), Some(strings)) = (world, class(c"NSDictionary"), class(c"NSString")) else {
        return answered(String::new());
    };
    let done =
        RcBlock::<dyn Fn(*mut AnyObject, *mut AnyObject)>::new(move |said: *mut AnyObject, _: *mut AnyObject| {
            // SAFETY: what is asked of the answer is every object's, and messages to null answer null.
            let is_string: BOOL = unsafe { msg_send![said, isKindOfClass: strings] };
            answered(if is_string { read(said) } else { String::new() });
        });
    let body = text(body);
    let given = given.map(|(name, value)| (text(name), text(value)));
    // SAFETY: the dictionary keeps both strings, the call copies what it is given, and the block is kept
    // until it was called.
    unsafe {
        let arguments: *mut AnyObject = match &given {
            Some((name, value)) => {
                msg_send![dictionaries, dictionaryWithObject: value.as_objc_ptr(), forKey: name.as_objc_ptr()]
            }
            None => NIL,
        };
        msg_send![view.as_ptr(), callAsyncJavaScript: body.as_objc_ptr(), arguments: arguments, inFrame: NIL,
            inContentWorld: world.as_ptr(), completionHandler: done.as_ptr()]
    }
}

/// The view `handle` with its page. One whose process ended has none any more.
fn with_page(handle: WebSurfaceHandle) -> Option<Object> {
    open(handle, |open| open.page.is_some().then(|| open.view.clone())).flatten()
}

fn set_size(view: &Object, size: NSSize) {
    // SAFETY: a view of this application takes any size.
    unsafe { msg_send![view.as_ptr(), setFrameSize: size] }
}

/// Asks the page the assistant wrote in `handle` something. Its own scripts neither hear nor answer it.
fn ask(handle: WebSurfaceHandle, asked: &PageQuestion, done: mpsc::Sender<String>) {
    let Some(view) = with_page(handle) else { return };
    if let Some(PageSize { width, height }) = asked.window {
        set_size(&view, NSSize::new(f64::from(width), f64::from(height)));
    }
    ask_in(bridge_world(), &view, asked.script, Some(("given", &asked.given)), move |said| drop(done.send(said)));
}

/// Takes a picture of a part of that page.
fn take(handle: WebSurfaceHandle, cut: PageCut, done: mpsc::Sender<CapturedImage>) {
    let Some(view) = with_page(handle) else { return };
    let PageCut { from, size: PageSize { width, height } } = cut;
    let part = NSRect::new(NSPoint::new(0.0, from), NSSize::new(f64::from(width), f64::from(height)));
    capture_page(&view, Some(part), [width, height], false, move |taken| {
        if let Some(taken) = taken {
            done.send(taken).ok();
        }
    });
}

fn is_drawing(policy: &SurfacePolicy) -> bool {
    policy.document_csp.as_deref() == Some(DRAWING_PAGE_CSP)
}

/// Has the page in `handle` draw `drawing`, makes the view as large as that is, and tells `done` what it shows.
fn draw(handle: WebSurfaceHandle, drawing: Drawing, done: mpsc::Sender<Result<Drawn, DrawingFailure>>) {
    let Some(view) = with_page(handle) else {
        done.send(Err(DrawingFailure::NoPage)).ok();
        return;
    };
    let asked = request(&drawing);
    let body = "return String(await globalThis.draw?.(JSON.parse(request)))";
    ask_page(&view, body, Some(("request", &asked)), move |said| {
        let laid = match laid(&drawing, &said) {
            Ok(laid) => laid,
            Err(failure) => return drop(done.send(Err(failure))),
        };
        // This block has no view of its own: a page that hangs never answers, and would stay for it.
        let Some(view) = open(handle, |open| open.view.clone()) else {
            return drop(done.send(Err(DrawingFailure::NoPage)));
        };
        let [width, height] = laid.view().map(f64::from);
        set_size(&view, NSSize::new(width, height));
        let done = done.clone();
        capture_page(&view, None, laid.pixels, true, move |image| {
            let picture = image.map(|CapturedImage { width, height, rgba }| Picture { width, height, rgba });
            done.send(picture.map(|picture| laid.drawn(picture)).ok_or(DrawingFailure::Lost)).ok();
        });
    });
}

/// Asks the page that lays out Office documents what became of the one it was given. The page is loaded
/// before its script runs, and one that never runs says nothing.
const SETTLED: &str = "const end = Date.now() + 15000;
    while (!globalThis.__codepuppyOfficeSettled && Date.now() < end) await new Promise((go) => setTimeout(go, 10));
    return String((await globalThis.__codepuppyOfficeSettled)?.status)";

/// The document of `handle` is laid out: it is shown, at the size it is to have.
fn laid_out(handle: WebSurfaceHandle) {
    size(handle);
    let known = open(handle, |open| (open.view.clone(), open.events.clone()));
    let Some((view, events)) = known else { return };
    show(&view, true);
    if let Some(events) = events {
        events.loaded(handle);
    }
}

/// The page of `handle` is not shown: a document could not be laid out and somebody else has to show it,
/// any other page could not be loaded.
fn not_shown(handle: WebSurfaceHandle) {
    match open(handle, |open| (open.events.clone(), open.has_document())) {
        Some((Some(events), true)) => events.not_laid_out(handle),
        Some((Some(events), false)) => events.failed(handle),
        _ => {}
    }
}

/// Hands `message` and a `credit` to the bridge in the shell of `handle`.
fn tell(handle: WebSurfaceHandle, message: Option<&str>, credit: bool) {
    let Some(view) = open(handle, |open| open.view.clone()) else { return };
    let (Some(world), Some(dictionaries), Some(numbers)) = (bridge_world(), class(c"NSDictionary"), class(c"NSNumber"))
    else {
        return;
    };
    let (message, names) = (text(message.unwrap_or_default()), [text("message"), text("credit")]);
    let body = text("globalThis.fromHost?.(message, credit)");
    // SAFETY: the two arrays have two objects each, the dictionary keeps them, and the call copies what it
    // is given. No answer is asked for.
    unsafe {
        let credit: *mut AnyObject = msg_send![numbers, numberWithBool: BOOL::from(credit)];
        let values = [message.as_objc_ptr(), credit.cast_const()];
        let names = names.each_ref().map(NSString::as_objc_ptr);
        let arguments: *mut AnyObject =
            msg_send![dictionaries, dictionaryWithObjects: values.as_ptr(), forKeys: names.as_ptr(), count: 2_usize];
        msg_send![view.as_ptr(), callAsyncJavaScript: body.as_objc_ptr(), arguments: arguments, inFrame: NIL,
            inContentWorld: world.as_ptr(), completionHandler: NIL]
    }
}

// ── what the user presses in a page ──────────────────────────────────────────────────────────

/// The modifiers of a key, as AppKit has them.
const SHIFT: usize = 1 << 17;
const CONTROL: usize = 1 << 18;
const OPTION: usize = 1 << 19;
const COMMAND: usize = 1 << 20;

unsafe extern "C" {
    fn objc_getAssociatedObject(object: *mut AnyObject, key: *const c_void) -> *mut AnyObject;
    fn objc_setAssociatedObject(object: *mut AnyObject, key: *const c_void, value: *mut AnyObject, policy: usize);
}

/// The class of every view: WebKit's own, which gives the page all keys while it has the keyboard. Here the
/// window gets those that are for it as well.
fn page_view() -> Option<&'static Class> {
    static CLASS: OnceLock<&'static Class> = OnceLock::new();
    type Pressed = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
    type Offered = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> BOOL;
    const SAYS_WHETHER: &CStr = if cfg!(target_arch = "aarch64") { c"B@:@" } else { c"c@:@" };
    let web_view = class(c"WKWebView")?;
    Some(register_once(&CLASS, web_view, c"CodePuppyPageView", |class| {
        // SAFETY: both functions have the arguments and the result of the method of a view they stand for,
        // which the encoding repeats, after the receiver and the selector.
        unsafe {
            let offered = std::mem::transmute::<Offered, Imp>(offered);
            class.add_method(sel!(performKeyEquivalent:), offered, SAYS_WHETHER);
            let pressed = std::mem::transmute::<Pressed, Imp>(pressed);
            class.add_method(sel!(keyDown:), pressed, c"v@:@");
        }
    }))
}

/// A key with ⌘ or ⌃: the views are asked for it before the menu is.
extern "C-unwind" fn offered(view: *mut AnyObject, _: Sel, event: *mut AnyObject) -> BOOL {
    press(view, event, |above| {
        // SAFETY: WebKit's own method, with the arguments this one was called with.
        unsafe { msg_send_super![&*view, above, performKeyEquivalent: event] }
    })
}

/// Every other key.
extern "C-unwind" fn pressed(view: *mut AnyObject, _: Sel, event: *mut AnyObject) {
    press(view, event, |above| {
        // SAFETY: as in `offered`.
        unsafe {
            let (): () = msg_send_super![&*view, above, keyDown: event];
        }
        YES
    });
}

/// Gives the key `event` to the page, by `to_page`, and to the window if it is for that too. Says whether
/// that was all, or whether the menu is to be asked.
///
/// When the page had no use for a key, WebKit sends it to the application once more, for the menu and for what
/// lies around the view. One that the window had, or that is for nobody else, goes no further then: one press
/// runs one command.
fn press(view: *mut AnyObject, event: *mut AnyObject, to_page: impl FnOnce(&'static Class) -> BOOL) -> BOOL {
    /// The mark of an event that goes no further. It is on the event itself, so it is there as long as WebKit
    /// has the event, however long the page takes.
    static IS_DONE: u8 = 0;
    const NOT_KEPT: usize = 0;
    let mark: *const c_void = (&raw const IS_DONE).cast();
    // SAFETY: AppKit calls a method of a live view with a live event, and the view is kept for what follows
    // the answer of WebKit, which may run events meanwhile. The mark is the event itself and is not retained.
    // What lies around a view is a responder, or null, which takes every message.
    unsafe {
        if !objc_getAssociatedObject(event, mark).is_null() {
            return YES;
        }
        let (Some(above), Some(kept)) = (class(c"WKWebView"), Retained::retain_raw(view)) else {
            return NO;
        };
        let who = who_gets(view, event);
        let taken = to_page(above);
        if who == HandedOn::WhenUnused {
            return taken;
        }
        objc_setAssociatedObject(event, mark, event, NOT_KEPT);
        if who == HandedOn::ToTheWindow {
            let around: *mut AnyObject = msg_send![kept.as_ptr(), nextResponder];
            let (): () = msg_send![around, keyDown: event];
        }
        YES
    }
}

/// Who gets the key `event` besides the page of `view`. A page that does not have the keyboard was not meant by it.
fn who_gets(view: *mut AnyObject, event: *mut AnyObject) -> HandedOn {
    // SAFETY: the methods are NSView's, NSWindow's and those of an NSEvent of a key. A view in no window has null,
    // which answers null, and so does the application before it has a menu.
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        let holder: *mut AnyObject = msg_send![window, firstResponder];
        if holder != view {
            return HandedOn::WhenUnused;
        }
        let flags: usize = msg_send![event, modifierFlags];
        let held = flags & (SHIFT | CONTROL | OPTION | COMMAND);
        // What the key types under ⌘: a Latin letter, whatever the layout has there.
        let mut typed = read(msg_send![event, charactersByApplyingModifiers: COMMAND]);
        if typed.is_empty() {
            typed = read(msg_send![event, charactersIgnoringModifiers]);
        }
        handed_on(PagePress {
            typed: &typed,
            with_command: held & (COMMAND | CONTROL) != 0,
            with_option: held & OPTION != 0,
            is_repeated: msg_send![event, isARepeat],
            is_in_menu: has_entry(msg_send![NSApp, mainMenu], &typed, held),
        })
    }
}

/// Whether `menu`, or a menu below it, has an entry for the key that types `typed` while `held` is held.
fn has_entry(menu: *mut AnyObject, typed: &str, held: usize) -> bool {
    // SAFETY: the methods are NSMenu's and NSMenuItem's; null, where there is no menu, has no entries.
    unsafe {
        let count: isize = msg_send![menu, numberOfItems];
        (0..count).any(|at| {
            let entry: *mut AnyObject = msg_send![menu, itemAtIndex: at];
            let key = read(msg_send![entry, keyEquivalent]);
            let modifiers: usize = msg_send![entry, keyEquivalentModifierMask];
            // A capital letter stands for the one with ⇧.
            let shift = if key.chars().any(char::is_uppercase) { SHIFT } else { 0 };
            let is_it = !key.is_empty()
                && key.to_lowercase() == typed.to_lowercase()
                && (modifiers | shift) & (SHIFT | CONTROL | OPTION | COMMAND) == held;
            is_it || has_entry(msg_send![entry, submenu], typed, held)
        })
    }
}

// ── what a page asks ─────────────────────────────────────────────────────────────────────────

/// The one object WebKit asks about every view. It holds nothing: the view it is called with says which
/// surface is meant, and a view that was closed is meant no more.
fn delegate() -> Option<Object> {
    static CLASS: OnceLock<&'static Class> = OnceLock::new();
    thread_local! {
        static DELEGATE: RefCell<Option<Object>> = const { RefCell::new(None) };
    }
    type One = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
    type Two = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);
    type Three = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject);
    type Watching =
        extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject, *mut c_void);
    type Deciding = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut Answers);
    type Opening = extern "C-unwind" fn(
        *mut AnyObject,
        Sel,
        *mut AnyObject,
        *mut AnyObject,
        *mut AnyObject,
        *mut AnyObject,
    ) -> *mut AnyObject;
    type Asking =
        extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject, isize, *mut Answers);
    let object = class(c"NSObject")?;
    let class = register_once(&CLASS, object, c"CodePuppyPageDelegate", |class| {
        for name in [c"WKURLSchemeHandler", c"WKNavigationDelegate", c"WKUIDelegate", c"WKScriptMessageHandler"] {
            // SAFETY: a registered protocol stays for good; WebKit asks for the methods and not for it.
            if let Some(protocol) = unsafe { objc_getProtocol(name.as_ptr()).as_ref() } {
                class.add_protocol(protocol);
            }
        }
        // SAFETY: every function has the arguments and the result its selector is documented with, which
        // the encoding repeats, after the receiver and the selector.
        unsafe {
            let of_two = |function: Two| std::mem::transmute::<Two, Imp>(function);
            let start = of_two(answer);
            class.add_method(sel!(webView:startURLSchemeTask:), start, c"v@:@@");
            class.add_method(sel!(webView:stopURLSchemeTask:), of_two(stopped), c"v@:@@");
            class.add_method(sel!(webView:didCommitNavigation:), of_two(came), c"v@:@@");
            class.add_method(sel!(webView:didFinishNavigation:), of_two(finished), c"v@:@@");
            class.add_method(sel!(userContentController:didReceiveScriptMessage:), of_two(received), c"v@:@@");
            let failed = std::mem::transmute::<Three, Imp>(failed);
            class.add_method(sel!(webView:didFailProvisionalNavigation:withError:), failed, c"v@:@@@");
            class.add_method(sel!(webView:didFailNavigation:withError:), failed, c"v@:@@@");
            let ended = std::mem::transmute::<One, Imp>(process_ended);
            class.add_method(sel!(webViewWebContentProcessDidTerminate:), ended, c"v@:@");
            let titled = std::mem::transmute::<Watching, Imp>(titled);
            class.add_method(sel!(observeValueForKeyPath:ofObject:change:context:), titled, c"v@:@@@^v");
            let decide = std::mem::transmute::<Deciding, Imp>(decide);
            class.add_method(sel!(webView:decidePolicyForNavigationAction:decisionHandler:), decide, c"v@:@@@?");
            let open_window = std::mem::transmute::<Opening, Imp>(open_window);
            class.add_method(
                sel!(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:),
                open_window,
                c"@@:@@@@",
            );
            let permit = std::mem::transmute::<Asking, Imp>(permit);
            class.add_method(
                sel!(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:),
                permit,
                c"v@:@@@q@?",
            );
        }
    });
    DELEGATE.with_borrow_mut(|known| {
        if known.is_none() {
            // SAFETY: `new` returns an owned object of the class made above.
            *known = unsafe { Retained::from_retained(msg_send![class, new]) };
        }
        known.clone()
    })
}

/// How WebKit takes the answer to a question it asked.
type Answers = Block<dyn Fn(isize)>;

/// A page asks its registered scheme for a document.
extern "C-unwind" fn answer(_: *mut AnyObject, _: Sel, view: *mut AnyObject, task: *mut AnyObject) {
    // SAFETY: a scheme task has a request.
    let address = address_of(unsafe { msg_send![task, request] });
    let page = handle_of(view).and_then(|handle| open(handle, |open| open.page.clone()).flatten());
    let found = page.as_ref().and_then(|page| page.answer(&address));
    match page.and_then(|page| page.beside.clone()).filter(|_| found.is_none()) {
        Some(beside) => look_beside(beside, task, address),
        None => drop(respond(task, &address, found)),
    }
}

/// Has another thread read the file at `address` beside a page, which waits for it as `task`: the disk may take its
/// time.
fn look_beside(beside: Arc<BesidePage>, task: *mut AnyObject, address: String) {
    static NUMBERS: AtomicU64 = AtomicU64::new(0);
    let number = NUMBERS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the task is WebKit's, and it is kept before this returns.
    let Some(kept) = (unsafe { Retained::retain_raw(task) }) else { return };
    TASKS.with_borrow_mut(|tasks| tasks.insert(number, kept));
    let asked = address.clone();
    let read = move || {
        let found = beside_page(&beside, &asked);
        give(Order::Serve { task: number, address: asked, found });
    };
    if thread::Builder::new().name(String::from("page-file")).spawn(read).is_err() {
        serve(number, &address, None);
    }
}

/// Answers the page that waits as the task `number`, if it still does.
fn serve(number: u64, address: &str, found: Option<Answer>) {
    if let Some(task) = TASKS.with_borrow_mut(|tasks| tasks.remove(&number)) {
        respond(task.as_ptr(), address, found);
    }
}

/// A page waits for `task` no more. WebKit ends the application that answers it all the same.
extern "C-unwind" fn stopped(_: *mut AnyObject, _: Sel, _view: *mut AnyObject, task: *mut AnyObject) {
    let number = TASKS.with_borrow(|tasks| tasks.iter().find(|(_, kept)| kept.as_ptr() == task).map(|(at, _)| *at));
    let kept = number.and_then(|number| TASKS.with_borrow_mut(|tasks| tasks.remove(&number)));
    drop(kept);
}

/// Answers the scheme `task` for `address` with `found`, or that there is no such document.
fn respond(task: *mut AnyObject, address: &str, found: Option<Answer>) -> Option<()> {
    let status: isize = if found.is_some() { 200 } else { 404 };
    let Answer { headers, body, .. } =
        found.unwrap_or_else(|| Answer { url: String::new(), headers: Vec::new(), body: Arc::from([]) });
    let names: Vec<NSString> = headers.iter().map(|(name, _)| text(name)).collect();
    let values: Vec<NSString> = headers.iter().map(|(_, value)| text(value)).collect();
    let names: Vec<*const AnyObject> = names.iter().map(NSString::as_objc_ptr).collect();
    let values: Vec<*const AnyObject> = values.iter().map(NSString::as_objc_ptr).collect();
    let (url, version, body) = (url(address)?, text("HTTP/1.1"), NSData::with_bytes(&body));
    // SAFETY: names and values are as many, and the strings behind them live to the end of the function.
    // The task is answered at once or was not stopped until now, on the thread WebKit stops it on, in the order it
    // demands.
    unsafe {
        let headers: *mut AnyObject = msg_send![class(c"NSDictionary")?, dictionaryWithObjects: values.as_ptr(),
            forKeys: names.as_ptr(), count: names.len()];
        let allocated: *mut AnyObject = msg_send![class(c"NSHTTPURLResponse")?, alloc];
        let response: *mut AnyObject = msg_send![allocated, initWithURL: url.as_ptr(), statusCode: status,
            HTTPVersion: version.as_objc_ptr(), headerFields: headers];
        let response: Object = Retained::from_retained(response)?;
        let (): () = msg_send![task, didReceiveResponse: response.as_ptr()];
        let (): () = msg_send![task, didReceiveData: body.as_objc_ptr()];
        let (): () = msg_send![task, didFinish];
    }
    Some(())
}

/// Decides where `view` may go, and sees to what becomes of the page it may not show itself.
fn follow(view: *mut AnyObject, address: &str, place: Place) -> bool {
    let known = handle_of(view).and_then(|handle| {
        open(handle, |open| {
            let loaded = open.page.as_ref().map(|page| page.url.as_str()).unwrap_or_default();
            (handle, judge(&open.policy, loaded, address, place), open.view.clone(), open.events.clone())
        })
    });
    let Some((handle, verdict, view, events)) = known else { return false };
    match verdict {
        Verdict::Allow => return true,
        Verdict::Refuse => {}
        Verdict::LoadHere => drop(go(&view, address)),
        Verdict::Leave => {
            if let Some(events) = events {
                events.leaves(handle, address);
            }
        }
    }
    false
}

extern "C-unwind" fn decide(
    _: *mut AnyObject,
    _: Sel,
    view: *mut AnyObject,
    action: *mut AnyObject,
    answers: *mut Answers,
) {
    // SAFETY: the action has a request and, unless it opens a window, the frame it is for.
    let (address, place, download): (String, Place, bool) = unsafe {
        let frame: *mut AnyObject = msg_send![action, targetFrame];
        let place = if frame.is_null() {
            Place::NewWindow
        } else if msg_send![frame, isMainFrame] {
            Place::Page
        } else {
            Place::Frame
        };
        (address_of(msg_send![action, request]), place, msg_send![action, shouldPerformDownload])
    };
    // No page saves a file.
    let allowed = !download && follow(view, &address, place);
    // SAFETY: WebKit's block, called once with cancel (0) or allow (1).
    unsafe { (*answers).call((isize::from(allowed),)) }
}

/// A script opens a window: there is none, but the page it is for may be shown elsewhere.
extern "C-unwind" fn open_window(
    _: *mut AnyObject,
    _: Sel,
    view: *mut AnyObject,
    _configuration: *mut AnyObject,
    action: *mut AnyObject,
    _features: *mut AnyObject,
) -> *mut AnyObject {
    // SAFETY: the action has a request.
    let address = address_of(unsafe { msg_send![action, request] });
    follow(view, &address, Place::NewWindow);
    NIL
}

/// No page uses the camera or the microphone.
extern "C-unwind" fn permit(
    _: *mut AnyObject,
    _: Sel,
    _view: *mut AnyObject,
    _origin: *mut AnyObject,
    _frame: *mut AnyObject,
    _kind: isize,
    answers: *mut Answers,
) {
    const DENY: isize = 2;
    // SAFETY: WebKit's block, called once.
    unsafe { (*answers).call((DENY,)) }
}

/// The bridge of an MCP App hands a message on.
extern "C-unwind" fn received(_: *mut AnyObject, _: Sel, _: *mut AnyObject, message: *mut AnyObject) {
    // SAFETY: the bridge posts strings only, from the view the message names.
    let (view, text) = unsafe { (msg_send![message, webView], read(msg_send![message, body])) };
    let events = handle_of(view).and_then(|handle| Some((handle, open(handle, |open| open.events.clone())??)));
    if let Some((handle, events)) = events {
        events.app_message(handle, &text);
    }
}

/// What waits for the pixels of the page, if `navigation` is the one that loads it.
fn capture_of(open: &View, navigation: *mut AnyObject) -> Option<(CaptureFrame, mpsc::Sender<CapturedImage>)> {
    page_of(open, navigation).and_then(|page| page.capture.take())
}

/// The page that `navigation` loads, if that is the one the view is to show.
fn page_of(open: &View, navigation: *mut AnyObject) -> Option<&Rc<Page>> {
    let own = open.navigation.as_ref().filter(|own| own.as_ptr() == navigation);
    own.and(open.page.as_ref())
}

/// `webView:didCommitNavigation:`
extern "C-unwind" fn came(_: *mut AnyObject, _: Sel, view: *mut AnyObject, _: *mut AnyObject) {
    let Some(handle) = handle_of(view) else { return };
    if let Some(events) = open(handle, |open| open.events.clone()).flatten() {
        events.came(handle);
    }
}

extern "C-unwind" fn finished(_: *mut AnyObject, _: Sel, view: *mut AnyObject, navigation: *mut AnyObject) {
    let Some(handle) = handle_of(view) else { return };
    let loaded = open(handle, |open| {
        if let Some(waits) = page_of(open, navigation).and_then(|page| page.loaded.take()) {
            waits.send(()).ok();
        }
        (open.view.clone(), open.events.clone(), capture_of(open, navigation))
    });
    let Some((view, events, capture)) = loaded else { return };
    match open(handle, |open| open.page.as_ref().and_then(|page| page.format)).flatten() {
        Some(PageFormat::Office(OfficeFormat::Pdf)) => return laid_out(handle),
        // The page says itself when the document is there, and whether it is.
        Some(_) => {
            let page = open(handle, |open| open.page.clone()).flatten();
            return ask_page(&view, SETTLED, None, move |status| {
                let still = |open: &mut View| match (&open.page, &page) {
                    (Some(now), Some(asked)) => Rc::ptr_eq(now, asked),
                    _ => false,
                };
                if open(handle, still) == Some(true) {
                    if status == "rendered" { laid_out(handle) } else { not_shown(handle) }
                }
            });
        }
        None => {}
    }
    if let Some(events) = events {
        events.loaded(handle);
    }
    if let Some((frame, taken)) = capture {
        capture_page(&view, None, [frame.pixel_width, frame.pixel_height], false, move |pixels| {
            if let Some(pixels) = pixels {
                taken.send(pixels).ok();
            }
        });
    }
}

/// The page of the wallet `view` is called something else, whether another page was loaded for that or not.
/// Between two pages it is called nothing, which is no news.
extern "C-unwind" fn titled(
    _: *mut AnyObject,
    _: Sel,
    _key: *mut AnyObject,
    view: *mut AnyObject,
    _change: *mut AnyObject,
    _context: *mut c_void,
) {
    // SAFETY: only web views are watched. Each has a title, which is a string or null.
    let title = read(unsafe { msg_send![view, title] });
    let events = handle_of(view).and_then(|handle| Some((handle, open(handle, |open| open.events.clone())??)));
    if let Some((handle, events)) = events.filter(|_| !title.is_empty()) {
        events.titled(handle, &title);
    }
}

/// A page could not be loaded, so there is nothing to capture or to lay out of it.
extern "C-unwind" fn failed(
    _: *mut AnyObject,
    _: Sel,
    view: *mut AnyObject,
    navigation: *mut AnyObject,
    error: *mut AnyObject,
) {
    let Some(handle) = handle_of(view) else { return };
    let is_given_up = is_given_up(error);
    let is_missed = open(handle, |open| {
        drop((capture_of(open, navigation), page_of(open, navigation).and_then(|page| page.loaded.take())));
        let is_own = open.navigation.as_ref().is_some_and(|own| own.as_ptr() == navigation);
        // Whatever kept a document from being shown here, somebody else has to show it.
        if open.has_document() { is_own } else { !is_given_up }
    });
    if is_missed == Some(true) {
        not_shown(handle);
    }
}

/// Whether the page of the `NSError` at `error` was left for another one, or was not to be shown here:
/// nobody misses it.
fn is_given_up(error: *mut AnyObject) -> bool {
    const CANCELLED: isize = -999;
    const DECIDED_AGAINST: isize = 102;
    // SAFETY: an error has a domain, which is a string, and a code.
    let (domain, code): (String, isize) = unsafe { (read(msg_send![error, domain]), msg_send![error, code]) };
    matches!((domain.as_str(), code), ("NSURLErrorDomain", CANCELLED) | ("WebKitErrorDomain", DECIDED_AGAINST))
}

/// The process that drew the page ended, which leaves the view empty: the page is loaded once more. One
/// that ends again at once is not loadable.
extern "C-unwind" fn process_ended(_: *mut AnyObject, _: Sel, view: *mut AnyObject) {
    let now = Instant::now();
    let Some(handle) = handle_of(view) else { return };
    let again = open(handle, |open| {
        // Whoever has it draw finds it empty and opens another one, and whoever has it drawn hears that it is gone.
        if open.is_drawing() || open.policy.renders_page() {
            open.page = None;
        }
        let due = open.revived.is_none_or(|last| now.duration_since(last) > REVIVE_EVERY);
        open.revived = Some(now);
        open.page.clone().filter(|_| due)
    });
    match again.flatten() {
        Some(page) => visit(handle, &page),
        None => not_shown(handle),
    }
}

// ── pixels ───────────────────────────────────────────────────────────────────────────────────

/// Hands `taken` all that `view` shows, or that `part` of it, in a picture of `width` by `height` pixels, or nothing if
/// there is none. `is_clear` leaves out what is behind the page, for a view that draws none.
fn capture_page(
    view: &Object,
    part: Option<NSRect>,
    [width, height]: [u32; 2],
    is_clear: bool,
    taken: impl Fn(Option<CapturedImage>) + 'static,
) -> Option<()> {
    let configuration = new(c"WKSnapshotConfiguration")?;
    let drawn =
        RcBlock::<dyn Fn(*mut AnyObject, *mut AnyObject)>::new(move |image: *mut AnyObject, _error: *mut AnyObject| {
            taken(pixels(image, width, height, is_clear));
        });
    // SAFETY: a screen's scale is a number above zero, null answers zero, and the block is kept until it
    // was called.
    unsafe {
        let screen: *mut AnyObject = msg_send![class(c"NSScreen")?, mainScreen];
        let scale: f64 = msg_send![screen, backingScaleFactor];
        if is_clear {
            let (): () = msg_send![configuration.as_ptr(), _setUsesTransparentBackground: YES];
        }
        if let Some(part) = part {
            let (): () = msg_send![configuration.as_ptr(), setRect: part];
        }
        // The width is given in points of the screen.
        let width = f64::from(width) / if scale > 0.0 { scale } else { 1.0 };
        let width: *mut AnyObject = msg_send![class(c"NSNumber")?, numberWithDouble: width];
        let (): () = msg_send![configuration.as_ptr(), setSnapshotWidth: width];
        let (): () = msg_send![view.as_ptr(), takeSnapshotWithConfiguration: configuration.as_ptr(),
            completionHandler: drawn.as_ptr()];
    }
    Some(())
}

/// The `NSImage` at `image` as exactly `width` by `height` pixels in sRGB, the colours CSS names. Where something
/// `is_clear` a pixel has the colour of what is drawn there and how much of it there is.
fn pixels(image: *mut AnyObject, width: u32, height: u32, is_clear: bool) -> Option<CapturedImage> {
    if image.is_null() {
        return None;
    }
    const RED_GREEN_BLUE_ALPHA: u32 = 1;
    let (columns, rows) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    let mut rgba = vec![0_u8; columns.checked_mul(rows)?.checked_mul(4)?];
    let whole = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(f64::from(width), f64::from(height)));
    // SAFETY: the context writes into `rgba`, which has its rows times their bytes and outlives it. The
    // image keeps the bitmap it hands out. What the create functions returned is released once.
    unsafe {
        let mut proposed = whole;
        let bitmap: *mut c_void = msg_send![image, CGImageForProposedRect: &raw mut proposed, context: NIL, hints: NIL];
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let data = rgba.as_mut_ptr().cast();
        let context = CGBitmapContextCreate(data, columns, rows, 8, columns * 4, space, RED_GREEN_BLUE_ALPHA);
        CGColorSpaceRelease(space);
        if bitmap.is_null() || context.is_null() {
            CGContextRelease(context);
            return None;
        }
        CGContextDrawImage(context, whole, bitmap);
        CGContextRelease(context);
    }
    if is_clear {
        // The system has the colours of what shines through darker by just that.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            if (1..255).contains(&alpha) {
                for part in &mut pixel[..3] {
                    *part = u8::try_from((u32::from(*part) * 255 + alpha / 2) / alpha).unwrap_or(u8::MAX);
                }
            }
        }
    }
    Some(CapturedImage { width, height, rgba: Arc::from(rgba) })
}
