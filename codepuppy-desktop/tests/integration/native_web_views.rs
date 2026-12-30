//! The web views of the system as they really are: each profile draws a page in a real window, against
//! servers of this test only, and what it guarantees is asked of the page, the servers and the disk.
//!
//! The main thread runs the application and the cases run one after the other beside it. The window lies
//! behind all others and the application never becomes active.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, unsafe_code)]

#[cfg(target_os = "macos")]
#[path = "../support/drawing_page.rs"]
mod drawing_page;
#[cfg(target_os = "macos")]
#[path = "../support/office_page.rs"]
mod office_page;
#[path = "../support/supervised.rs"]
mod supervised;

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    macos::main();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::ops::Range;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    use std::time::{Duration, Instant};
    use std::{fmt, fs, thread};

    use codepuppy_contracts::entities::{AccountEpoch, AccountId, McpAppViewId, OcclusionState, WindowId};
    use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
    use codepuppy_platform::crypto::sha256;
    use codepuppy_platform::page_files::PageRequestFiles;
    use codepuppy_platform::proxy::{DialFailure, DialScope, EgressDialer, EgressTarget};
    use codepuppy_platform::web_surface::{
        BackendOperation, McpAppBinding, NetworkAccess, OffscreenCaptureSpec, PageEvents, SurfaceBounds,
        WebsiteSession, application_draws, preview_document_url, preview_page_url, web_view_storage, web_view_stores,
    };
    use codepuppy_platform::{
        ManagedWebSurfaceCarrier, PlatformWebSurfaceBackend, PreviewDocumentSource, SurfaceSpec, WalletOwner,
        WebOrigin, WebSurfaceCarrier, WebSurfaceHandle,
    };
    use codepuppy_preview::{
        CancellationToken, Drawing, DrawingFailure, DrawingKind, Drawn, MediaFormat, NotDrawn, OfficeFormat, PageFault,
        PageFormat, PageOrder, PageReceipt, PageSize, PageUse, PageZoom, PagesUnderWay, Picture, PictureJob,
        PreviewRequestId, decode_picture,
    };
    use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
    use rune_objc::runtime::{class_addMethod, objc_getClass};
    use rune_objc::{
        AnyObject, BOOL, Class, Imp, NIL, NO, NSPoint, NSRect, NSSize, RcBlock, Sel, Weak, autoreleasepool, msg_send,
        msg_send_super, register_once, sel,
    };

    use crate::drawing_page::drawing_libraries;
    use crate::office_page::office_page;
    use crate::supervised;

    type Case = (&'static str, fn(&Desk));

    const CASES: [Case; 22] = [
        ("a_wallet_is_signed_in_stays_at_its_origin_and_leaves_nothing", wallet),
        ("a_storage_nobody_could_remove_is_not_taken_for_removed", not_removed),
        ("a_storage_is_gone_once_nobody_writes_to_it_any_more", written_late),
        ("a_storage_nothing_names_any_more_is_found_and_removed", unnamed),
        ("an_application_removes_a_storage_before_it_drew_any_page", never_drawn),
        ("an_application_in_another_home_leaves_that_of_the_account_alone", another_home),
        ("a_preview_is_drawn_without_script_or_network", preview),
        ("documents_are_drawn_as_they_are_laid_out_and_at_any_size", documents),
        ("the_page_that_lays_out_documents_reaches_nothing", layout_page),
        ("recordings_films_and_moving_pictures_are_shown", recordings),
        ("an_mcp_app_has_its_origins_its_bridge_and_no_storage", mcp_app),
        ("a_capture_has_the_pixels_it_was_asked_for", capture),
        ("a_page_the_assistant_wrote_is_a_picture_and_reaches_no_network", rendered),
        ("formulas_and_diagrams_are_drawn_as_the_released_client_draws_them", drawings),
        ("the_page_that_draws_reaches_nothing_and_one_that_hangs_is_left", drawing_page),
        ("an_answer_brings_no_script_to_where_it_is_drawn_and_nothing_it_names_is_loaded", untrusted),
        ("a_drawing_the_system_draws_in_part_is_drawn_whole_and_brings_nothing_in", drawing_of_a_file),
        ("a_page_that_cannot_be_loaded_is_told_and_loads_when_it_is_asked_for_again", unreachable),
        ("a_covered_view_stops_and_a_page_that_ended_comes_back", covered),
        ("a_page_has_the_keyboard_again_after_it_was_covered", keyboard),
        ("a_shortcut_pressed_in_a_page_reaches_the_window_once", shortcuts),
        ("fifty_rounds_leave_nothing_behind", fifty_rounds),
    ];
    const TICKET: &str = "ticket-nobody-may-read";
    const KEPT: &str = "kept-by-the-page";

    /// Has this program wipe the partitions in the folder it names, and be no application or one.
    const WIPES: &str = "CODEPUPPY_WEB_VIEW_TEST_WIPES";
    const WIPES_AS_APPLICATION: &str = "CODEPUPPY_WEB_VIEW_TEST_WIPES_AS_APPLICATION";

    // ── the process ──────────────────────────────────────────────────────────────────────────

    pub fn main() {
        if let Some(partitions) = std::env::var_os(WIPES) {
            wipe(partitions.into());
        }
        if std::env::var_os(WIPES_AS_APPLICATION).is_some() {
            return run(PathBuf::new(), vec![("wipes", wipe_as_application)]);
        }
        let (chosen, home) = supervised::begin(&CASES.map(|(name, _)| name));
        run(home, CASES.into_iter().filter(|(name, _)| chosen.contains(name)).collect());
    }

    fn run(home: PathBuf, cases: Vec<Case>) {
        const ACCESSORY: isize = 1;
        const BUFFERED: usize = 2;
        const TITLED: usize = 1;
        supervised::behind_the_others(Path::new(&std::env::var_os("HOME").unwrap()));
        let window = unsafe {
            let app: *mut AnyObject = msg_send![objc_getClass(c"NSApplication".as_ptr()), sharedApplication];
            let _: rune_objc::BOOL = msg_send![app, setActivationPolicy: ACCESSORY];
            let size = NSRect::new(NSPoint::new(40.0, 40.0), NSSize::new(WIDTH as f64, HEIGHT as f64));
            let window: *mut AnyObject = msg_send![objc_getClass(c"NSWindow".as_ptr()), alloc];
            let window: *mut AnyObject =
                msg_send![window, initWithContentRect: size, styleMask: TITLED, backing: BUFFERED, defer: NO];
            let (): () = msg_send![window, setReleasedWhenClosed: NO];
            let (): () = msg_send![window, orderBack: NIL];
            window as usize
        };
        let desk = Arc::new(Desk { home, window });
        let beside = |(name, case): Case| {
            let desk = Arc::clone(&desk);
            (name, Box::new(move || case(&desk)) as supervised::Work)
        };
        supervised::run_beside(cases.into_iter().map(beside).collect());
        unsafe {
            let app: *mut AnyObject = msg_send![objc_getClass(c"NSApplication".as_ptr()), sharedApplication];
            let (): () = msg_send![app, run];
        }
    }

    /// Runs `work` on the main thread and waits for it.
    fn on_main<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        type Work = Box<dyn FnOnce() + Send>;
        extern "C" fn carry_out(work: *mut c_void) {
            let work = unsafe { Box::from_raw(work.cast::<Work>()) };
            autoreleasepool(work);
        }
        let (done, said) = mpsc::channel();
        let work: Work = Box::new(move || drop(done.send(work())));
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(Box::new(work)).cast(), carry_out) };
        said.recv_timeout(Duration::from_secs(20)).expect("the main thread answers")
    }

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
        fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
        fn kill(process: c_int, signal: c_int) -> c_int;
    }

    // ── the window ───────────────────────────────────────────────────────────────────────────

    const WIDTH: usize = 480;
    const HEIGHT: usize = 320;

    struct Desk {
        home: PathBuf,
        /// The `NSWindow`, for the main thread.
        window: usize,
    }

    /// An empty view that fills the window, as the shell reserves one for a page.
    #[derive(Clone, Copy)]
    struct Container(usize);

    impl HasWindowHandle for Container {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = NonNull::new(self.0 as *mut c_void).ok_or(HandleError::Unavailable)?;
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))) })
        }
    }

    /// The keys that came to a container: which one, the modifiers and what was typed.
    static REACHED: Mutex<Vec<(usize, usize, String)>> = Mutex::new(Vec::new());

    /// The class of a container: a view that notes each key which reaches it, as the view of the shell takes
    /// it for the window.
    fn around_a_page() -> &'static Class {
        static CLASS: OnceLock<&'static Class> = OnceLock::new();
        extern "C-unwind" fn reached(view: *mut AnyObject, _: Sel, event: *mut AnyObject) {
            let (held, typed) = unsafe {
                let flags: usize = msg_send![event, modifierFlags];
                let typed: *mut AnyObject = msg_send![event, charactersIgnoringModifiers];
                let typed: *const c_char = msg_send![typed, UTF8String];
                (flags & (SHIFT | CONTROL | OPTION | COMMAND), CStr::from_ptr(typed).to_string_lossy().into_owned())
            };
            REACHED.lock().unwrap().push((view as usize, held, typed));
        }
        type Reached = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
        let view = unsafe { objc_getClass(c"NSView".as_ptr()).cast::<Class>().as_ref() }.unwrap();
        register_once(&CLASS, view, c"CodePuppyTestContainer", |class| {
            let reached = unsafe { std::mem::transmute::<Reached, Imp>(reached) };
            unsafe { class.add_method(sel!(keyDown:), reached, c"v@:@") };
        })
    }

    impl Desk {
        fn container(&self) -> Container {
            let window = self.window;
            on_main(move || unsafe {
                let content: *mut AnyObject = msg_send![window as *mut AnyObject, contentView];
                let bounds: NSRect = msg_send![content, bounds];
                let view: *mut AnyObject = msg_send![around_a_page(), alloc];
                let view: *mut AnyObject = msg_send![view, initWithFrame: bounds];
                let (): () = msg_send![content, addSubview: view];
                Container(view as usize)
            })
        }

        /// Colours at points of the content of the window. While the screen is locked no window is drawn: then they are
        /// those of the page that is in it, as WebKit draws it. `None` when there is no picture of that.
        fn colours(&self, points: &[(usize, usize)]) -> Option<Vec<[u8; 3]>> {
            if supervised::is_screen_locked() { self.drawn(points) } else { Some(self.on_screen(points)) }
        }

        /// The window as the window server has it.
        fn on_screen(&self, points: &[(usize, usize)]) -> Vec<[u8; 3]> {
            type Snapshot = unsafe extern "C" fn(NSRect, u32, u32, u32) -> *mut c_void;
            const THIS_WINDOW: u32 = 8;
            const WITHOUT_FRAME: u32 = 1;
            const DEFAULT: *mut c_void = -2_isize as *mut c_void;
            let (window, points) = (self.window, points.to_vec());
            on_main(move || unsafe {
                let snapshot = dlsym(DEFAULT, c"CGWindowListCreateImage".as_ptr());
                let snapshot: Snapshot = std::mem::transmute(NonNull::new(snapshot).unwrap());
                let number: isize = msg_send![window as *mut AnyObject, windowNumber];
                let everything = NSRect::new(NSPoint::new(f64::INFINITY, f64::INFINITY), NSSize::new(0.0, 0.0));
                let image = snapshot(everything, THIS_WINDOW, number as u32, WITHOUT_FRAME);
                let colours = colours_in(image, &points);
                CGImageRelease(image);
                colours
            })
        }

        /// The page in the window as WebKit itself draws it at this moment, which takes no screen. The page is asked for
        /// nothing and stays as it is.
        fn drawn(&self, points: &[(usize, usize)]) -> Option<Vec<[u8; 3]>> {
            let (window, points) = (self.window, points.to_vec());
            let (done, said) = mpsc::channel();
            on_main(move || unsafe {
                let view = page_in(window)?;
                let taken = RcBlock::<dyn Fn(*mut AnyObject, *mut AnyObject)>::new(
                    move |image: *mut AnyObject, _: *mut AnyObject| {
                        let mut whole = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH as f64, HEIGHT as f64));
                        // Null has none.
                        let image: *mut c_void =
                            msg_send![image, CGImageForProposedRect: &raw mut whole, context: NIL, hints: NIL];
                        done.send((!image.is_null()).then(|| colours_in(image, &points))).ok();
                    },
                );
                let (): () = msg_send![view, takeSnapshotWithConfiguration: NIL, completionHandler: taken.as_ptr()];
                Some(())
            })?;
            said.recv_timeout(Duration::from_secs(20)).expect("WebKit draws the page or says that it does not")
        }

        /// Waits until the window is about `wanted`: the display has colours of its own.
        fn shows(&self, wanted: [u8; 3]) {
            let mut seen = None;
            until(|| {
                seen = self.colours(&[(WIDTH / 2, HEIGHT / 2), (WIDTH / 4, HEIGHT / 4), (WIDTH - 20, HEIGHT - 20)]);
                seen.as_ref().is_some_and(|seen| seen.iter().all(|seen| is_about(*seen, wanted)))
            })
            .unwrap_or_else(|| panic!("the window shows {seen:?} and not {wanted:?}"));
        }

        /// How much of the row in the middle of the window is about `colour`.
        fn width_of(&self, colour: [u8; 3]) -> usize {
            let row: Vec<_> = (0..WIDTH).map(|x| (x, HEIGHT / 2)).collect();
            self.colours(&row).into_iter().flatten().filter(|seen| is_about(*seen, colour)).count()
        }

        /// Where the window shows the bar of a player. `None` when there is no picture of its page.
        fn player(&self) -> Option<Player> {
            /// The bar of `media_page/page.css`, and what there is to press and to read on it.
            const BAR: [u8; 3] = [24, 24, 27];
            const ON_THE_BAR: [u8; 3] = [250, 250, 250];
            let all: Vec<_> = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y))).collect();
            let mut player = Player::default();
            for (y, row) in self.colours(&all)?.chunks(WIDTH).enumerate() {
                let width_of = |colour| row.iter().filter(|seen| is_about(**seen, colour)).count();
                if width_of(ON_THE_BAR) > 10 {
                    player.bright.push(y);
                } else if width_of(BAR) > 400 {
                    player.bare.push(y);
                }
                // The bar has nothing on it that near to its end.
                player.edge.push(row[WIDTH - 10]);
            }
            Some(player)
        }
    }

    /// What the rows of the window tell of a player.
    #[derive(Default)]
    struct Player {
        /// Those that are nothing but as dark as its bar.
        bare: Vec<usize>,
        /// Those with something bright in them.
        bright: Vec<usize>,
        /// The colour of each beside all that: the film, the bar and the page below it.
        edge: Vec<[u8; 3]>,
    }

    impl Player {
        /// The rows with something to press and to read on the bar: it is bare close above them and close below them. An empty
        /// page has none: it is white or, where the system is dark, bare from its top to its end.
        fn on_the_bar(&self) -> Vec<usize> {
            const HALF_OF_IT: usize = 20;
            let is_bare = |mut rows: Range<usize>| rows.any(|y| self.bare.contains(&y));
            let is_on_it = |y: &usize| is_bare(y.saturating_sub(HALF_OF_IT)..*y) && is_bare(y + 1..y + 1 + HALF_OF_IT);
            self.bright.iter().copied().filter(is_on_it).collect()
        }
    }

    impl fmt::Debug for Player {
        fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
            let [bare, bright] = [&self.bare, &self.bright].map(|rows| {
                let together = rows.chunk_by(|one, next| one + 1 == *next);
                together.map(|rows| rows[0]..=rows[rows.len() - 1]).collect::<Vec<_>>()
            });
            let mut end = 0;
            let of_one_colour = self.edge.chunk_by(|one, next| one == next).map(|rows| {
                end += rows.len();
                (end - rows.len()..=end - 1, rows[0])
            });
            let edge: Vec<_> = of_one_colour.collect();
            write!(to, "as dark as the bar in rows {bare:?}, something bright in rows {bright:?}, at the edge {edge:?}")
        }
    }

    /// The colours of `image` at points of the content of the window, whose title bar may be above it.
    fn colours_in(image: *mut c_void, points: &[(usize, usize)]) -> Vec<[u8; 3]> {
        const RED_GREEN_BLUE_ALPHA: u32 = 1;
        let (width, height) = unsafe { (CGImageGetWidth(image), CGImageGetHeight(image)) };
        let mut pixels = vec![0_u8; width * height * 4];
        unsafe {
            let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            let data = pixels.as_mut_ptr().cast();
            let context = CGBitmapContextCreate(data, width, height, 8, width * 4, space, RED_GREEN_BLUE_ALPHA);
            let whole = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width as f64, height as f64));
            CGContextDrawImage(context, whole, image);
            CGContextRelease(context);
            CGColorSpaceRelease(space);
        }
        let scale = (width / WIDTH).max(1);
        let top = height - HEIGHT * scale;
        let at = |(x, y): (usize, usize)| ((top + y * scale) * width + x * scale) * 4;
        points.iter().map(|point| pixels[at(*point)..at(*point) + 3].try_into().unwrap()).collect()
    }

    /// The web view somebody before `window` has in front of them: the upmost one that is not hidden, if it fills the
    /// window. For the main thread.
    fn page_in(window: usize) -> Option<*mut AnyObject> {
        unsafe {
            let content: *mut AnyObject = msg_send![window as *mut AnyObject, contentView];
            let whole: NSRect = msg_send![content, bounds];
            let containers: *mut AnyObject = msg_send![content, subviews];
            let count: usize = msg_send![containers, count];
            let seen = (0..count).rev().find_map(|at| {
                let container: *mut AnyObject = msg_send![containers, objectAtIndex: at];
                let views: *mut AnyObject = msg_send![container, subviews];
                let view: *mut AnyObject = msg_send![views, lastObject];
                let is_hidden: bool = msg_send![view, isHiddenOrHasHiddenAncestor];
                (!view.is_null() && !is_hidden).then_some(view)
            })?;
            let bounds: NSRect = msg_send![seen, bounds];
            let place: NSRect = msg_send![seen, convertRect: bounds, toView: content];
            (place == whole).then_some(seen)
        }
    }

    fn is_about(seen: [u8; 3], wanted: [u8; 3]) -> bool {
        seen.iter().zip(wanted).all(|(seen, wanted)| seen.abs_diff(wanted) < 24)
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
            bits: usize,
            row: usize,
            space: *mut c_void,
            info: u32,
        ) -> *mut c_void;
        fn CGContextDrawImage(context: *mut c_void, rect: NSRect, image: *mut c_void);
        fn CGContextRelease(context: *mut c_void);
        fn CGImageGetWidth(image: *mut c_void) -> usize;
        fn CGImageGetHeight(image: *mut c_void) -> usize;
        fn CGImageRelease(image: *mut c_void);
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_proxy_config_get_failover_allowed(proxy: *mut AnyObject) -> bool;
    }

    impl Container {
        /// Whether a document in it may have hosts looked up that it only names. Nothing else shows that:
        /// the system's own resolver asks for them.
        fn looks_names_up(self) -> bool {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let configuration: *mut AnyObject = msg_send![view, configuration];
                let preferences: *mut AnyObject = msg_send![configuration, preferences];
                let features: *mut AnyObject = msg_send![objc_getClass(c"WKPreferences".as_ptr()), _features];
                let count: usize = msg_send![features, count];
                (0..count).any(|at| {
                    let feature: *mut AnyObject = msg_send![features, objectAtIndex: at];
                    let key: *mut AnyObject = msg_send![feature, key];
                    let key: *const c_char = msg_send![key, UTF8String];
                    CStr::from_ptr(key) == c"LinkDNSPrefetchEnabled"
                        && msg_send![preferences, _isEnabledForFeature: feature]
                })
            })
        }

        /// Whether all that the page in it asks another machine for goes to one proxy, or nowhere if that
        /// does not answer. The case of the MCP App shows that the system keeps to it.
        fn is_behind_a_proxy(self) -> bool {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let configuration: *mut AnyObject = msg_send![view, configuration];
                let store: *mut AnyObject = msg_send![configuration, websiteDataStore];
                let proxies: *mut AnyObject = msg_send![store, proxyConfigurations];
                let count: usize = msg_send![proxies, count];
                count == 1 && !nw_proxy_config_get_failover_allowed(msg_send![proxies, firstObject])
            })
        }

        /// Has the page in it run `script`, as if the user had done that. A page of this test says what became of
        /// it in its title.
        fn runs(self, script: &str) {
            let script = CString::new(script).unwrap();
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let text: *mut AnyObject =
                    msg_send![objc_getClass(c"NSString".as_ptr()), stringWithUTF8String: script.as_ptr()];
                let nothing: *mut AnyObject = std::ptr::null_mut();
                let (): () = msg_send![view, evaluateJavaScript: text, completionHandler: nothing];
            });
        }

        fn title(self) -> String {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let title: *mut AnyObject = msg_send![view, title];
                let title: *const c_char = msg_send![title, UTF8String];
                CStr::from_ptr(title).to_string_lossy().into_owned()
            })
        }

        /// Gives the page in it the keyboard, as a click on one of its fields does.
        fn is_clicked(self) {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let window: *mut AnyObject = msg_send![view, window];
                let taken: bool = msg_send![window, makeFirstResponder: view];
                assert!(taken);
            });
        }

        /// Gives the page in it a key, as the system does, and says how often that reached the container
        /// at once. What the page does with it comes later, and so does what WebKit does then.
        fn is_pressed(self, key: Key) -> usize {
            on_main(move || unsafe {
                let before = self.reached(key);
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let window: *mut AnyObject = msg_send![view, window];
                let holder: *mut AnyObject = msg_send![window, firstResponder];
                let event = key.event(window);
                // WebKit sends an event again that a page had no use for. It may not count then.
                for _ in 0..2 {
                    let is_offered = key.held & (COMMAND | CONTROL) != 0;
                    let is_taken: bool = is_offered && msg_send![view, performKeyEquivalent: event];
                    if !is_taken && holder == view {
                        let (): () = msg_send![view, keyDown: event];
                    }
                }
                self.reached(key) - before
            })
        }

        /// How often this key came to the container.
        fn reached(self, key: Key) -> usize {
            let is_it = |(view, held, typed): &&(usize, usize, String)| {
                (*view, *held, typed.as_str()) == (self.0, key.held, key.typed)
            };
            REACHED.lock().unwrap().iter().filter(is_it).count()
        }

        /// Whether what the user types goes to the page in it.
        fn has_keyboard(self) -> bool {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                let window: *mut AnyObject = msg_send![self.0 as *mut AnyObject, window];
                let responder: *mut AnyObject = msg_send![window, firstResponder];
                !view.is_null() && responder == view
            })
        }

        /// The web views in it.
        fn views(self) -> usize {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                msg_send![views, count]
            })
        }

        /// The process of the page in it, once it has one. The window is behind others, which is no reason
        /// for a page of this test to rest.
        fn process(self) -> Option<c_int> {
            on_main(move || unsafe {
                let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                let view: *mut AnyObject = msg_send![views, firstObject];
                if view.is_null() {
                    return None;
                }
                let (): () = msg_send![view, _setWindowOcclusionDetectionEnabled: NO];
                let process: c_int = msg_send![view, _webProcessIdentifier];
                Some(process).filter(|process| *process > 0)
            })
        }

        /// The process that keeps the storage and the cache of the page in it.
        fn writer(self) -> c_int {
            let writer = move || {
                on_main(move || unsafe {
                    let views: *mut AnyObject = msg_send![self.0 as *mut AnyObject, subviews];
                    let view: *mut AnyObject = msg_send![views, firstObject];
                    let configuration: *mut AnyObject = msg_send![view, configuration];
                    let store: *mut AnyObject = msg_send![configuration, websiteDataStore];
                    let process: c_int = msg_send![store, _networkProcessIdentifier];
                    process
                })
            };
            until(|| writer() > 0).expect("the page has a process for the network");
            writer()
        }
    }

    /// A process that gets no turn, like one on a machine with much to do, until this is dropped.
    struct Held(c_int);

    impl Held {
        fn new(process: c_int) -> Self {
            const STOP: c_int = 17;
            // Zero would be this program and all it was started with.
            assert!(process > 1 && unsafe { kill(process, STOP) } == 0);
            Self(process)
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            const CONTINUE: c_int = 19;
            unsafe { kill(self.0, CONTINUE) };
        }
    }

    fn until(mut holds: impl FnMut() -> bool) -> Option<()> {
        let end = Instant::now() + Duration::from_secs(30);
        while !holds() {
            if Instant::now() > end {
                return None;
            }
            thread::sleep(Duration::from_millis(15));
        }
        Some(())
    }

    /// Long enough for a page that may do something to have done it.
    fn settle() {
        thread::sleep(Duration::from_millis(500));
    }

    // ── the servers ──────────────────────────────────────────────────────────────────────────

    /// A website on this machine. It notes every request and even a connection without one.
    struct Site {
        port: u16,
        seen: Arc<Mutex<Vec<(String, String)>>>,
        connections: Arc<Mutex<usize>>,
    }

    impl Site {
        /// Answers with what `page` has for the path, or with nothing.
        fn start(page: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (seen, connections) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(0)));
            let (noted, counted, page) = (Arc::clone(&seen), Arc::clone(&connections), Arc::new(page));
            thread::spawn(move || {
                for stream in listener.incoming() {
                    *counted.lock().unwrap() += 1;
                    let (noted, page) = (Arc::clone(&noted), Arc::clone(&page));
                    thread::spawn(move || answer(stream.unwrap(), &noted, page.as_ref()));
                }
            });
            Self { port, seen, connections }
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        fn connections(&self) -> usize {
            *self.connections.lock().unwrap()
        }

        /// The head of every request for a path that begins with `path`.
        fn requests(&self, path: &str) -> Vec<String> {
            let seen = self.seen.lock().unwrap();
            seen.iter().filter(|(asked, _)| asked.starts_with(path)).map(|(_, head)| head.clone()).collect()
        }

        fn is_asked(&self, path: &str, times: usize) -> String {
            until(|| self.requests(path).len() >= times).unwrap_or_else(|| panic!("nobody asked for {path}"));
            self.requests(path).pop().unwrap()
        }
    }

    /// A page the server ends the connection for instead of sending it.
    const HANGS_UP: &str = "(hangs up)";

    /// What a handshake is noted as. This server speaks no TLS and hangs up.
    const HANDSHAKE: &str = "(handshake)";

    fn answer(mut stream: TcpStream, noted: &Mutex<Vec<(String, String)>>, page: &dyn Fn(&str) -> String) {
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(1) if head.is_empty() && byte[0] == 0x16 => {
                    noted.lock().unwrap().push((HANDSHAKE.to_owned(), String::new()));
                    return;
                }
                Ok(1) => head.push(byte[0]),
                _ => return,
            }
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
        noted.lock().unwrap().push((path.clone(), head));
        let body = page(&path);
        if body == HANGS_UP {
            return;
        }
        let answer = match body.strip_prefix("goto ") {
            Some(place) => format!("HTTP/1.1 302 Found\r\nLocation: {place}\r\nContent-Length: 0\r\n\r\n"),
            None => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        };
        stream.write_all(answer.as_bytes()).ok();
    }

    // ── the carrier ──────────────────────────────────────────────────────────────────────────

    /// What the pages told the application.
    #[derive(Default)]
    struct Heard {
        loaded: Mutex<BTreeMap<WebSurfaceHandle, usize>>,
        failed: Mutex<Vec<WebSurfaceHandle>>,
        left: Mutex<Vec<String>>,
        said: Mutex<Vec<String>>,
        not_laid_out: Mutex<Vec<WebSurfaceHandle>>,
        titled: Mutex<Vec<(WebSurfaceHandle, String)>>,
    }

    impl PageEvents for Heard {
        fn loaded(&self, handle: WebSurfaceHandle) {
            *self.loaded.lock().unwrap().entry(handle).or_default() += 1;
        }

        fn failed(&self, handle: WebSurfaceHandle) {
            self.failed.lock().unwrap().push(handle);
        }

        fn titled(&self, handle: WebSurfaceHandle, title: &str) {
            self.titled.lock().unwrap().push((handle, title.to_owned()));
        }

        fn not_laid_out(&self, handle: WebSurfaceHandle) {
            self.not_laid_out.lock().unwrap().push(handle);
        }

        fn leaves(&self, _: WebSurfaceHandle, url: &str) {
            self.left.lock().unwrap().push(url.to_owned());
        }

        fn app_message(&self, _: WebSurfaceHandle, message: &str) {
            self.said.lock().unwrap().push(message.to_owned());
        }
    }

    impl Heard {
        fn is_loaded(&self, handle: WebSurfaceHandle, times: usize) {
            let loaded = || self.loaded.lock().unwrap().get(&handle).copied().unwrap_or_default();
            until(|| loaded() >= times).unwrap_or_else(|| panic!("{handle:?} was loaded {} times", loaded()));
        }

        fn is_told(&self, message: &str) {
            let said = || self.said.lock().unwrap().clone();
            until(|| said().iter().any(|said| said.contains(message)))
                .unwrap_or_else(|| panic!("the application said {:?} and not {message}", said()));
        }
    }

    #[derive(Default)]
    struct Documents(Mutex<BTreeMap<[u8; 32], Arc<[u8]>>>);

    impl Documents {
        fn add(&self, html: &str) -> String {
            preview_document_url(&self.keep(html.as_bytes()))
        }

        fn keep(&self, bytes: &[u8]) -> Sha256Digest {
            let digest = sha256(bytes);
            self.0.lock().unwrap().insert(*digest.as_bytes(), Arc::from(bytes));
            digest
        }
    }

    impl PreviewDocumentSource for Documents {
        fn document(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
            self.0.lock().unwrap().get(digest.as_bytes()).cloned()
        }
    }

    struct Host {
        carrier: ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>,
        heard: Arc<Heard>,
        documents: Arc<Documents>,
        partitions: PathBuf,
        container: Container,
    }

    const FIRST: AccountEpoch = AccountEpoch::new(1);
    const SECOND: AccountEpoch = AccountEpoch::new(2);

    impl Host {
        fn new(desk: &Desk, name: &str, website: Option<&Site>) -> Arc<Self> {
            let partitions = desk.home.join(name).join("Partitions");
            let backend = PlatformWebSurfaceBackend::new(partitions.clone());
            let (heard, documents) = (Arc::new(Heard::default()), Arc::new(Documents::default()));
            backend.report_to(heard.clone());
            backend.serve_documents(documents.clone());
            let origin = website.map(|site| WebOrigin::parse(&site.url("")).unwrap());
            let carrier = ManagedWebSurfaceCarrier::new(backend, origin, FIRST);
            Arc::new(Self { carrier, heard, documents, partitions, container: desk.container() })
        }

        /// Puts `handle` in the window, as the shell does with a page it shows.
        fn show(self: &Arc<Self>, handle: WebSurfaceHandle) {
            let bounds = SurfaceBounds { x: 0, y: 0, width: WIDTH as u32, height: HEIGHT as u32 };
            self.carrier.set_bounds(handle, Some(bounds)).unwrap();
            let host = Arc::clone(self);
            on_main(move || host.carrier.host(handle, &host.container).unwrap());
            until(|| self.container.process().is_some()).expect("the page has a process");
        }

        fn sign_in(&self, epoch: AccountEpoch, account: &str) {
            self.carrier.begin_account_epoch(epoch, WalletOwner::SignedIn(AccountId::new(account).unwrap()));
        }

        fn open_wallet(&self, epoch: AccountEpoch, account: &str, url: &str) -> WebSurfaceHandle {
            let session = WebsiteSession {
                account: AccountId::new(account).unwrap(),
                ticket: Redacted::new(format!("{TICKET}-{account}")),
                expires_at: UtcTimestamp::from_epoch_millis(4_000_000_000_000),
                page: "/wallet",
            };
            self.carrier.open_wallet(epoch, url, session).unwrap()
        }

        fn open_preview(&self, html: &str) -> WebSurfaceHandle {
            let url = self.documents.add(html);
            let handle = self.carrier.open_surface(&SurfaceSpec::HtmlPreviewSandbox, FIRST).unwrap();
            self.carrier.navigate(handle, &url).unwrap();
            handle
        }

        /// Opens a document that is laid out, as the pane of a window does.
        fn open_document(&self, format: OfficeFormat, bytes: &[u8]) -> WebSurfaceHandle {
            self.open_page(PageFormat::Office(format), bytes)
        }

        fn open_page(&self, format: PageFormat, bytes: &[u8]) -> WebSurfaceHandle {
            let url = preview_page_url(&self.documents.keep(bytes), Some(format));
            let handle = self.carrier.open_surface(&SurfaceSpec::of_document(Some(format)), FIRST).unwrap();
            self.carrier.navigate(handle, &url).unwrap();
            handle
        }

        fn open_app(&self, binding: McpAppBinding) -> WebSurfaceHandle {
            let shell = format!("codepuppy-mcp-app://shell-{}/", binding.origin_id);
            let handle = self.carrier.open_surface(&SurfaceSpec::McpAppSandbox(binding), FIRST).unwrap();
            self.carrier.navigate(handle, &shell).unwrap();
            handle
        }

        fn is_closed(&self, processes: &BTreeSet<c_int>) {
            assert_eq!(self.container.views(), 0, "no view stays in the window");
            let left = || processes.iter().copied().filter(|process| is_running(*process)).collect::<Vec<_>>();
            until(|| left().is_empty()).unwrap_or_else(|| panic!("the processes {:?} still run", left()));
        }
    }

    fn is_running(process: c_int) -> bool {
        unsafe { kill(process, 0) == 0 }
    }

    fn files(folder: &Path) -> Vec<PathBuf> {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
        entries.flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
    }

    /// Every file below `folder` that holds `text`, in the encodings a web view stores text in.
    fn files_with(folder: &Path, text: &str) -> Vec<PathBuf> {
        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let holds = |bytes: &[u8], text: &[u8]| bytes.windows(text.len()).any(|found| found == text);
        let is_with =
            |path: &PathBuf| fs::read(path).is_ok_and(|bytes| holds(&bytes, text.as_bytes()) || holds(&bytes, &wide));
        files(folder).into_iter().filter(is_with).collect()
    }

    /// The storages the web view has on the disk.
    fn storages(home: &Path) -> Vec<PathBuf> {
        let apps = fs::read_dir(home.join("Library/WebKit")).into_iter().flatten().flatten();
        let stores = apps.flat_map(|app| fs::read_dir(app.path().join("WebsiteDataStore")).into_iter().flatten());
        stores.flatten().map(|store| store.path()).collect()
    }

    const GREEN: [u8; 3] = [20, 180, 60];
    const BLUE: [u8; 3] = [30, 80, 220];
    const ORANGE: [u8; 3] = [240, 140, 20];

    fn filled([red, green, blue]: [u8; 3]) -> String {
        format!("<!doctype html><style>html{{background:rgb({red},{green},{blue})}}</style>")
    }

    // ── the cases ────────────────────────────────────────────────────────────────────────────

    fn wallet(desk: &Desk) {
        let other = Site::start(|_| filled(ORANGE));
        let away = other.url("/pay");
        let page = move |path: &str| match path {
            "/wallet" => format!(
                "{}<script>const kept = localStorage.getItem('kept'); localStorage.setItem('kept', '{KEPT}');
                 fetch('/report?cookie=[' + document.cookie + ']&kept=[' + kept + ']')</script>",
                filled(GREEN)
            ),
            "/leaves" => format!("<script>location.href = '{away}?script'</script>"),
            "/redirected" => format!("goto {away}?redirect"),
            "/popup" => String::from("<script>window.open('/checkout')</script>"),
            "/popup-away" => format!("<script>window.open('{away}?window')</script>"),
            "/checkout" => filled(BLUE),
            _ => String::new(),
        };
        let site = Site::start(page);
        let host = Host::new(desk, "wallet", Some(&site));
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        host.show(wallet);
        desk.shows(GREEN);
        let cookie = format!("alpha_session={TICKET}-anna");
        assert!(site.is_asked("/wallet", 1).contains(&cookie), "the page is asked for with the session");
        let report = site.is_asked("/report", 1);
        assert!(report.contains(&cookie), "and so is what it asks for: {report}");
        assert!(report.starts_with("GET /report?cookie=[]&kept=[null] "), "no script reads it: {report}");

        // Its own pages stay in the view, a window of its own included.
        host.carrier.navigate(wallet, &site.url("/popup")).unwrap();
        site.is_asked("/checkout", 1);
        desk.shows(BLUE);
        // Another website's do not, however the page goes there.
        for (path, away) in [("/leaves", "?script"), ("/redirected", "?redirect"), ("/popup-away", "?window")] {
            host.carrier.navigate(wallet, &site.url(path)).unwrap();
            until(|| host.heard.left.lock().unwrap().iter().any(|url| url.ends_with(away)))
                .unwrap_or_else(|| panic!("{path} is for the browser"));
        }
        settle();
        assert_eq!(other.connections(), 0, "another website is never asked from here");
        assert_eq!(*host.heard.failed.lock().unwrap(), [], "a page that is shown elsewhere did not fail");

        // The next account finds nothing of this one, in the page or on the disk.
        let kept = |home: &Path| files_with(&home.join("Library"), KEPT).len();
        until(|| kept(&desk.home) > 0).expect("the page keeps what it stores, or nothing below says anything");
        assert_eq!((storages(&desk.home).len(), files_with(&desk.home, TICKET)), (1, Vec::new()));
        // The folder the application keeps closed to commands is all the system uses.
        let own = web_view_storage().unwrap();
        assert!(storages(&desk.home).iter().all(|store| store.starts_with(&own)), "{own:?}");
        let elsewhere = files(&desk.home.join("Library")).into_iter().find(|file| !file.starts_with(&own));
        assert_eq!(elsewhere, None);
        let processes = BTreeSet::from_iter(host.container.process());
        host.sign_in(SECOND, "berta");
        let wiped = host.carrier.wipe_ended_wallets();
        assert_eq!((wiped.wiped.len(), wiped.failures), (1, Vec::new()));
        assert_eq!((storages(&desk.home), kept(&desk.home)), (Vec::new(), 0), "nothing of the storage is left");
        assert_eq!(fs::read_dir(&host.partitions).unwrap().count(), 0);
        host.is_closed(&processes);
        let wallet = host.open_wallet(SECOND, "berta", &site.url("/wallet"));
        host.show(wallet);
        let report = site.is_asked("/report", 2);
        assert!(report.contains("kept=[null]") && report.contains(&format!("{TICKET}-berta")), "{report}");
        host.sign_in(AccountEpoch::new(3), "berta");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
        // Even of a page that was hardly loaded nothing comes back: its cache is written late.
        thread::sleep(Duration::from_millis(1_500));
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());
    }

    /// The process of the network writes to the cache a second after a page came, whether its view is still
    /// open or not, and ends when it has time for that. Its storage is gone after it, and not before.
    fn written_late(desk: &Desk) {
        let site = Site::start(|_| filled(GREEN));
        let host = Host::new(desk, "written-late", Some(&site));
        let records = || fs::read_dir(&host.partitions).unwrap().count();
        let opened = |epoch| {
            let wallet = host.open_wallet(epoch, "anna", &site.url("/wallet"));
            host.show(wallet);
            host.heard.is_loaded(wallet, 1);
            let writer = host.container.writer();
            (wallet, writer, Held::new(writer))
        };
        host.sign_in(FIRST, "anna");
        let (wallet, writer, held) = opened(FIRST);
        host.carrier.close(wallet).unwrap();
        // The account signs out long after that.
        thread::sleep(Duration::from_millis(1_600));
        host.sign_in(SECOND, "anna");
        let store = storages(&desk.home).remove(0);
        // What the process has not come to yet is written in its place, as it does it, once all was removed.
        let late = thread::spawn(move || {
            until(|| !store.exists()).expect("what is there goes at once");
            let record = store.join("NetworkCache/Version 17/Records/0/Resource");
            fs::create_dir_all(&record).unwrap();
            fs::write(record.join("late"), KEPT).unwrap();
            drop(held);
        });
        let wiped = host.carrier.wipe_ended_wallets();
        late.join().unwrap();
        assert_eq!((wiped.wiped.len(), wiped.failures), (1, Vec::new()));
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "it was said to be gone");
        assert!(!is_running(writer), "and who could write it again has ended");
        assert_eq!(records(), 0);

        // One that does not end may still write: nobody says that all is gone, and the next wipe knows of it.
        let (_, writer, held) = opened(SECOND);
        host.sign_in(AccountEpoch::new(3), "anna");
        let wiped = host.carrier.wipe_ended_wallets();
        assert_eq!((wiped.wiped.len(), wiped.failures), (0, vec![BackendOperation::WipePartition]));
        assert_eq!(records(), 1);
        drop(held);
        until(|| !is_running(writer)).expect("the process ends once it has its turn");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
        assert_eq!((storages(&desk.home), records()), (Vec::new(), 0));
    }

    /// A run that crashed or a cleared data root leaves a storage without the directory it is known by. The
    /// next start finds it on the disk, and leaves alone what another data root has there.
    fn unnamed(desk: &Desk) {
        let site = Site::start(|_| filled(GREEN));
        let start = |name| {
            let host = Host::new(desk, name, Some(&site));
            host.sign_in(FIRST, "anna");
            host
        };
        let (other, cleared) = (left_by(desk, "another-root", &site), left_by(desk, "cleared-root", &site));
        let stores = |partitions: &Path| web_view_stores(partitions).unwrap();
        let (others, left) = (stores(&other), stores(&cleared));
        assert_eq!((others.len(), left.len(), storages(&desk.home).len()), (1, 1, 2));
        fs::remove_dir_all(&cleared).unwrap();
        assert_eq!(stores(&cleared), left, "it is named without the directory");

        assert_eq!(start("cleared-root").carrier.wipe_ended_wallets().failures, Vec::new());
        assert_eq!((stores(&cleared), storages(&desk.home)), (Vec::new(), others));
        // That one goes with its own account.
        let host = start("another-root");
        host.sign_in(SECOND, "berta");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());
    }

    fn wipe_as_application(_: &Desk) {
        assert!(on_main(application_draws));
        wipe(std::env::var_os(WIPES_AS_APPLICATION).unwrap().into());
    }

    /// The run of a program on the data root. It says what it wiped.
    fn wipe(partitions: PathBuf) -> ! {
        let backend = PlatformWebSurfaceBackend::new(partitions);
        let wiped = ManagedWebSurfaceCarrier::new(backend, None, FIRST).wipe_ended_wallets();
        println!("{} wiped, {:?}", wiped.wiped.len(), wiped.failures);
        std::process::exit(0);
    }

    /// The directory of a partition is the only trace of the storage the system has for it. A program that
    /// cannot have that removed says so and leaves the directory for the next one that can.
    fn not_removed(desk: &Desk) {
        let site = Site::start(|_| format!("{}<script>localStorage.setItem('kept', '{KEPT}')</script>", filled(GREEN)));
        let host = Host::new(desk, "not-removed", Some(&site));
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        host.heard.is_loaded(wallet, 1);
        let kept = || files_with(&desk.home.join("Library"), KEPT).len();
        until(|| kept() > 0).expect("the page keeps what it stores");
        host.sign_in(SECOND, "berta");

        let mut other = Command::new(std::env::current_exe().unwrap());
        let said = other.env(WIPES, &host.partitions).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout), "0 wiped, [WipePartition]\n");
        assert_eq!((storages(&desk.home).len(), fs::read_dir(&host.partitions).unwrap().count()), (1, 1));

        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
        assert_eq!((storages(&desk.home), kept()), (Vec::new(), 0));
        assert_eq!(fs::read_dir(&host.partitions).unwrap().count(), 0);
        // Now that nothing is left, that program finds nothing undone either.
        fs::create_dir(host.partitions.join("wallet-epoch-9-left")).unwrap();
        let said = other.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout), "1 wiped, []\n");
    }

    /// An application on `partitions` that wipes them and never drew a page; what it says of that. It lives in
    /// `home`, and the system has the storages in `account`.
    fn wipes_in(home: &Path, account: &Path, partitions: &Path) -> String {
        let mut other = Command::new(std::env::current_exe().unwrap());
        supervised::at_home(&mut other, home).env("CFFIXED_USER_HOME", account);
        let said = other.env(WIPES_AS_APPLICATION, partitions).output().unwrap();
        assert!(said.status.success(), "{said:?}");
        String::from_utf8(said.stdout).unwrap()
    }

    /// The wallet was open in the run before, and this one has shown no page yet when the account signs out.
    fn never_drawn(desk: &Desk) {
        let site = Site::start(|_| filled(GREEN));
        let left = left_by(desk, "never-drawn", &site);
        assert_eq!(wipes_in(&desk.home, &desk.home, &left), "1 wiped, []\n");
        assert_eq!((storages(&desk.home), fs::read_dir(&left).unwrap().count()), (Vec::new(), 0));
    }

    /// The system has the storages in the home of the account. An application that was given another one, as a
    /// harness does, is none of that home: it leaves alone what it finds there and does not say that it is gone.
    fn another_home(desk: &Desk) {
        let site = Site::start(|_| filled(GREEN));
        let left = left_by(desk, "another-home", &site);
        let before = storages(&desk.home);
        assert_eq!(before.len(), 1);
        let elsewhere = desk.home.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        // Neither the partition it knows nor what may lie there without a name.
        assert_eq!(wipes_in(&elsewhere, &desk.home, &left), "0 wiped, [WipePartition, WipePartition]\n");
        assert_eq!((storages(&desk.home), fs::read_dir(&left).unwrap().count()), (before, 1));
        assert_eq!(wipes_in(&desk.home, &desk.home, &left), "1 wiped, []\n");
    }

    /// The partitions of a run called `name` whose wallet was open.
    fn left_by(desk: &Desk, name: &str, site: &Site) -> PathBuf {
        let host = Host::new(desk, name, Some(site));
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        host.show(wallet);
        host.heard.is_loaded(wallet, 1);
        let writer = host.container.writer();
        host.carrier.close(wallet).unwrap();
        // The process of the network goes with a run. This program goes on, and its process would write the
        // cache where another program has removed the storage meanwhile.
        until(|| !is_running(writer)).expect("the process ends when it has written");
        host.partitions.clone()
    }

    fn preview(desk: &Desk) {
        let site = Site::start(|_| String::new());
        let asked = |path: &str| site.url(path);
        let html = format!(
            "{}<meta http-equiv=refresh content='0;url={}'><link rel=stylesheet href='{}'><style>@import '{}';
             body{{background:url({})}} body *{{position:absolute;left:-2000px}}</style><img src='{}'><iframe src='{}'></iframe><video src='{}'></video>
             <link rel=preconnect href='{}'><object data='{}'></object>
             <script>document.documentElement.style.background = 'red'; fetch('{}')</script>",
            filled(BLUE),
            asked("/refresh"),
            asked("/link"),
            asked("/import"),
            asked("/background"),
            asked("/img"),
            asked("/frame"),
            asked("/video"),
            asked("/"),
            asked("/object"),
            asked("/fetch"),
        );
        let host = Host::new(desk, "preview", None);
        let shown = host.open_preview(&html);
        host.show(shown);
        host.heard.is_loaded(shown, 1);
        settle();
        desk.shows(BLUE);
        assert_eq!(site.connections(), 0, "a preview reaches no network: {:?}", site.requests("/"));
        assert!(!host.container.looks_names_up());
        assert!(host.container.is_behind_a_proxy(), "its rules and that switch are the only wall");
        assert_eq!(host.heard.left.lock().unwrap().len(), 0, "nor does it send the user there");
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "and it keeps nothing");
        let processes = BTreeSet::from_iter(host.container.process());
        host.carrier.close(shown).unwrap();
        host.is_closed(&processes);
    }

    fn documents(desk: &Desk) {
        const RED: [u8; 3] = [200, 0, 0];
        let host = Host::new(desk, "documents", None);
        let laid_out = || OfficeFormat::ALL.map(|format| host.carrier.backend().lays_out(PageFormat::Office(format)));
        assert_eq!(laid_out(), [false, false, false, true], "without the page the system has a PDF");
        host.carrier.backend().lay_out_with(office_page());
        assert_eq!(laid_out(), [true; 4]);
        // Each has a block of one colour, which no rendition of its text has.
        let samples: [(OfficeFormat, &[u8], [u8; 3]); 4] = [
            (
                OfficeFormat::Docx,
                include_bytes!("../../crates/codepuppy-preview/samples/python-docx-filled.docx"),
                GREEN,
            ),
            (OfficeFormat::Xlsx, include_bytes!("../../crates/codepuppy-preview/samples/openpyxl-filled.xlsx"), BLUE),
            (
                OfficeFormat::Pptx,
                include_bytes!("../../crates/codepuppy-preview/samples/python-pptx-filled.pptx"),
                ORANGE,
            ),
            (OfficeFormat::Pdf, include_bytes!("../../crates/codepuppy-preview/samples/reportlab-filled.pdf"), RED),
        ];
        for (format, bytes, colour) in samples {
            let shown = host.open_document(format, bytes);
            host.show(shown);
            host.heard.is_loaded(shown, 1);
            let mut wide = 0;
            // Waits until the block is as wide as `is_due` says.
            let mut widens = |what: &str, is_due: &dyn Fn(usize) -> bool| {
                until(|| {
                    wide = desk.width_of(colour);
                    is_due(wide)
                })
                .unwrap_or_else(|| panic!("{format:?} {what}: the block is {wide} wide"));
                wide
            };
            let fits = widens("fits the width", &|wide| wide > 100);
            let zoom = |zoom| host.carrier.zoom(shown, zoom).unwrap();
            zoom(PageZoom::Percent(50));
            let half = widens("at half its size", &|wide| wide > 40 && wide < fits * 9 / 10);
            zoom(PageZoom::Percent(75));
            widens("at three quarters", &|wide| wide > half * 5 / 4);
            zoom(PageZoom::FitWidth);
            widens("fits the width again", &|wide| wide.abs_diff(fits) < 4);
            assert_eq!(host.heard.not_laid_out.lock().unwrap().len(), 0);
            let processes = BTreeSet::from_iter(host.container.process());
            host.carrier.close(shown).unwrap();
            host.is_closed(&processes);
        }

        // A document that was cut off is not shown, and that is said once.
        for (format, bytes, _) in samples.into_iter().filter(|(format, ..)| *format != OfficeFormat::Pdf) {
            let shown = host.open_document(format, &bytes[..bytes.len() / 2]);
            host.show(shown);
            let said = || host.heard.not_laid_out.lock().unwrap().clone();
            until(|| said().contains(&shown)).unwrap_or_else(|| panic!("{format:?} was laid out"));
            settle();
            assert_eq!(said().iter().filter(|said| **said == shown).count(), 1);
            assert!(!host.heard.loaded.lock().unwrap().contains_key(&shown));
            host.carrier.close(shown).unwrap();
        }
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "and nothing is kept");

        // Without its files there is no page.
        let host = Host::new(desk, "no-page", None);
        host.carrier.backend().lay_out_with(desk.home.join("nowhere"));
        let shown = host.open_document(OfficeFormat::Docx, b"any");
        until(|| host.heard.not_laid_out.lock().unwrap().contains(&shown)).expect("somebody is told");
    }

    /// The page that lays documents out is the only preview with scripts. Whatever ran there would find
    /// the four files, the document and nothing else.
    fn layout_page(desk: &Desk) {
        let site = Site::start(|_| String::new());
        let folder = desk.home.join("page");
        fs::create_dir(&folder).unwrap();
        fs::copy(office_page().join("host.html"), folder.join("host.html")).unwrap();
        let (away, [red, green, blue]) = (site.url(""), GREEN);
        let script = format!(
            "const refused = (work) => Promise.race([work(), new Promise((_, no) => setTimeout(no, 1500))]).then(() => false, () => true);
             const image = (src) => new Promise((yes, no) => Object.assign(new Image(), {{ onload: yes, onerror: no, src }}));
             const tries = {{
               fetch: refused(() => fetch('{away}/fetch', {{ mode: 'no-cors' }})),
               script: refused(() => import('{away}/script.js')),
               image: refused(() => image('{away}/image')),
               socket: refused(() => new Promise((yes, no) => Object.assign(new WebSocket('{away}'.replace('http', 'ws')), {{ onopen: yes, onerror: no }}))),
               words: refused(async () => new Function('return 1')()),
               peer: Promise.resolve(typeof RTCPeerConnection === 'undefined'),
               file: fetch('/__codepuppy_office__/other.js').then((said) => said.status === 404, () => true),
               document: fetch('/__codepuppy_office__/document').then((said) => said.text()).then((said) => said === 'the document', () => false),
             }};
             location.href = '{away}/leave';
             window.open('{away}/window');
             globalThis.__codepuppyOfficeSettled = Promise.all(Object.entries(tries).map(async ([name, held]) => [name, await held]))
               .then((all) => {{
                 // Red names the first that did not hold: its green is 20 for every one before it.
                 const failed = all.findIndex(([, held]) => !held);
                 const colour = failed < 0 ? 'rgb({red},{green},{blue})' : `rgb(255,${{failed * 20}},0)`;
                 document.documentElement.style.background = colour;
                 document.body.style.background = 'transparent';
                 document.body.replaceChildren();
                 return {{ status: 'rendered' }};
               }});"
        );
        fs::write(folder.join("app.js"), script).unwrap();
        for worker in ["pptx.worker.js", "sheet.worker.js"] {
            fs::write(folder.join(worker), "").unwrap();
        }
        let host = Host::new(desk, "layout-page", None);
        host.carrier.backend().lay_out_with(folder);
        let shown = host.open_document(OfficeFormat::Docx, b"the document");
        host.show(shown);
        host.heard.is_loaded(shown, 1);
        desk.shows(GREEN);
        settle();
        assert_eq!(site.connections(), 0, "it reaches no network: {:?}", site.requests("/"));
        assert!(!host.container.looks_names_up());
        assert_eq!(host.heard.left.lock().unwrap().len(), 0, "nor does it send the user there");
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "and it keeps nothing");
        host.carrier.close(shown).unwrap();
    }

    /// What the application makes no pixels of itself is shown by its own page: a drawing whose script never
    /// runs, a picture that moves, a film and a recording. One the system cannot play is said.
    /// Presses the button of the player and says so once its time goes on. Without sound, as every recording here:
    /// one that sounds becomes what this Mac plays. It takes the headphones from the person's telephone and the
    /// play key from their music, and taking the headphones out pauses the case.
    const PLAYS: &str = "(() => {
        const media = document.querySelector('audio, video');
        media.muted = true;
        document.title = 'it stands';
        media.addEventListener('timeupdate', () => { if (media.currentTime > 0) document.title = 'it plays' });
        document.querySelector('.bar button').click();
    })()";

    /// Says in the title at which second the recording is whenever that changes, and whether it goes on.
    const SAYS_WHERE: &str = "(() => {
        const media = document.querySelector('audio, video');
        media.muted = true;
        const say = () => { document.title = `${Math.floor(media.currentTime)} ${media.paused ? 'stands' : 'plays'}` };
        for (const news of ['timeupdate', 'seeked', 'pause', 'ended']) media.addEventListener(news, say);
        say();
    })()";

    /// A time an answer names is where the recording goes on from, without a touch on its page. One behind its end does
    /// not begin it anew.
    fn a_time_is_gone_to(host: &Arc<Host>) {
        const RATE: usize = 8000;
        const LENGTH: usize = 90;
        let mut sound = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data".to_vec();
        sound.extend(((RATE * LENGTH) as u32).to_le_bytes());
        sound.resize(sound.len() + RATE * LENGTH, 128);
        let size = (sound.len() - 8) as u32;
        sound[4..8].copy_from_slice(&size.to_le_bytes());
        let view = host.open_page(PageFormat::Media(MediaFormat::Wav), &sound);
        host.show(view);
        host.heard.is_loaded(view, 1);
        host.container.runs(SAYS_WHERE);
        let title = || host.container.title();
        until(|| title() == "0 stands").unwrap_or_else(|| panic!("it began by itself: {}", title()));
        for second in [75_usize, 5] {
            host.carrier.play_from(view, second as u32).unwrap();
            let goes_on = || [1, 2].iter().any(|later| title() == format!("{} plays", second + later));
            until(goes_on).unwrap_or_else(|| panic!("{second}: {}", title()));
        }
        host.carrier.play_from(view, 4000).unwrap();
        until(|| title() == "90 stands").unwrap_or_else(|| panic!("behind the end: {}", title()));
        thread::sleep(Duration::from_millis(400));
        assert_eq!(title(), "90 stands", "it does not begin anew");
        host.carrier.close(view).unwrap();
    }

    fn recordings(desk: &Desk) {
        let site = Site::start(|_| String::new());
        let host = Host::new(desk, "recordings", None);
        assert!(
            PageFormat::all()
                .filter(|of| matches!(of, PageFormat::Media(_)))
                .all(|of| { host.carrier.backend().lays_out(of) })
        );
        let [red, green, blue] = GREEN;
        let away = site.url("/leave");
        let drawing = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='300' height='200'>\
             <rect width='300' height='200' fill='rgb({red},{green},{blue})'/><image href='{away}'/>\
             <script>document.documentElement.remove(); fetch('{away}')</script></svg>"
        );
        // One pixel of a table of two colours.
        let mut picture = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        picture.extend(b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b");
        let mut sound =
            b"RIFF\xa4\x1f\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x80\x1f\0\0"
                .to_vec();
        sound.extend([128; 8064]);
        let film: &[u8] = include_bytes!("../samples/platform-sample.mp4");
        // Real 48x32 AVIF encoded by macOS 26.3.1 `/usr/bin/sips -s format avif` from
        // `crates/codepuppy-preview/samples/pillow.png`.
        const AVIF: &[u8] = &[
            0x00, 0x00, 0x00, 0x20, 0x66, 0x74, 0x79, 0x70, 0x61, 0x76, 0x69, 0x66, 0x00, 0x00, 0x00, 0x00, 0x4d, 0x69,
            0x50, 0x72, 0x61, 0x76, 0x69, 0x66, 0x6d, 0x69, 0x61, 0x66, 0x6d, 0x69, 0x66, 0x31, 0x00, 0x00, 0x01, 0x21,
            0x6d, 0x65, 0x74, 0x61, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x21, 0x68, 0x64, 0x6c, 0x72, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x70, 0x69, 0x63, 0x74, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x24, 0x64, 0x69, 0x6e, 0x66, 0x00, 0x00, 0x00, 0x1c, 0x64,
            0x72, 0x65, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x0c, 0x75, 0x72, 0x6c,
            0x20, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x0e, 0x70, 0x69, 0x74, 0x6d, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x23, 0x69, 0x69, 0x6e, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x15, 0x69, 0x6e, 0x66, 0x65, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x61, 0x76, 0x30, 0x31, 0x00,
            0x00, 0x00, 0x00, 0x81, 0x69, 0x70, 0x72, 0x70, 0x00, 0x00, 0x00, 0x60, 0x69, 0x70, 0x63, 0x6f, 0x00, 0x00,
            0x00, 0x13, 0x63, 0x6f, 0x6c, 0x72, 0x6e, 0x63, 0x6c, 0x78, 0x00, 0x02, 0x00, 0x02, 0x00, 0x06, 0x80, 0x00,
            0x00, 0x00, 0x0c, 0x63, 0x6c, 0x6c, 0x69, 0x00, 0xcb, 0x00, 0x40, 0x00, 0x00, 0x00, 0x14, 0x69, 0x73, 0x70,
            0x65, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x30, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x09, 0x69,
            0x72, 0x6f, 0x74, 0x00, 0x00, 0x00, 0x00, 0x10, 0x70, 0x69, 0x78, 0x69, 0x00, 0x00, 0x00, 0x00, 0x03, 0x08,
            0x08, 0x08, 0x00, 0x00, 0x00, 0x0c, 0x61, 0x76, 0x31, 0x43, 0x81, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x19,
            0x69, 0x70, 0x6d, 0x61, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x06, 0x81, 0x02, 0x03,
            0x05, 0x86, 0x84, 0x00, 0x00, 0x00, 0x1e, 0x69, 0x6c, 0x6f, 0x63, 0x00, 0x00, 0x00, 0x00, 0x44, 0x00, 0x00,
            0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x51, 0x00, 0x00, 0x00, 0x29, 0x00, 0x00, 0x00,
            0x01, 0x6d, 0x64, 0x61, 0x74, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x39, 0x12, 0x00, 0x0a, 0x0d, 0x00,
            0x00, 0x00, 0x02, 0xa5, 0xff, 0x3f, 0xfe, 0x04, 0x08, 0x08, 0x1a, 0x10, 0x32, 0x16, 0x10, 0x01, 0x92, 0x00,
            0x08, 0x20, 0x82, 0x20, 0xb2, 0x8b, 0x49, 0xcf, 0x23, 0x72, 0x42, 0x56, 0x89, 0x90, 0xfb, 0x86, 0x3d, 0x5e,
        ];
        let shown: [(MediaFormat, &[u8]); 5] = [
            (MediaFormat::Svg, drawing.as_bytes()),
            (MediaFormat::Gif, &picture),
            (MediaFormat::Avif, AVIF),
            (MediaFormat::Mp4, film),
            (MediaFormat::Wav, &sound),
        ];
        for (format, bytes) in shown {
            let view = host.open_page(PageFormat::Media(format), bytes);
            host.show(view);
            host.heard.is_loaded(view, 1);
            if format == MediaFormat::Svg {
                until(|| desk.width_of(GREEN) > 100).expect("the drawing is there");
            }
            assert_eq!(host.heard.not_laid_out.lock().unwrap().len(), 0, "{format:?}");
            if matches!(format, MediaFormat::Mp4 | MediaFormat::Wav) {
                // The bar of a recording is at the top. That of a film is below its picture, wherever that ends. The picture
                // itself is not looked at: whether WebKit has the pixels of a film without a screen is not known.
                let is_in_place = |y: &usize| (*y < 40) == (format == MediaFormat::Wav);
                let mut seen = None;
                until(|| {
                    seen = desk.player();
                    seen.as_ref().is_some_and(|player| player.on_the_bar().iter().any(is_in_place))
                })
                .unwrap_or_else(|| panic!("{format:?} has no player to see: {seen:?}"));
                println!("the player of {format:?}: {:?}", seen.unwrap());
                host.container.runs(PLAYS);
                let title = || host.container.title();
                until(|| title() == "it plays").unwrap_or_else(|| panic!("{format:?} is {:?}", title()));
            }
            let processes = BTreeSet::from_iter(host.container.process());
            host.carrier.close(view).unwrap();
            host.is_closed(&processes);
        }
        a_time_is_gone_to(&host);
        for (format, bytes) in [
            (MediaFormat::Mp4, &film[..64]),
            (MediaFormat::Mp3, b"no sound"),
            (MediaFormat::Svg, b"<svg"),
            (MediaFormat::Avif, &AVIF[..32]),
        ] {
            let view = host.open_page(PageFormat::Media(format), bytes);
            host.show(view);
            let said = || host.heard.not_laid_out.lock().unwrap().contains(&view);
            until(said).unwrap_or_else(|| panic!("{format:?} was shown"));
            assert!(!host.heard.loaded.lock().unwrap().contains_key(&view));
            host.carrier.close(view).unwrap();
        }
        assert_eq!(site.connections(), 0, "it reaches no network: {:?}", site.requests("/"));
        assert_eq!(host.heard.left.lock().unwrap().len(), 0);
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "and nothing is kept");
    }

    /// Connects every destination to a server of this test and notes which one was asked for.
    struct Dialer {
        port: u16,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl EgressDialer for Dialer {
        fn dial(&self, target: &EgressTarget, _: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
            self.asked.lock().unwrap().push(target.authority());
            TcpStream::connect(("127.0.0.1", self.port)).map_err(|_| DialFailure::Unreachable)
        }
    }

    fn app(view: &str, document: &str, dialer: Dialer) -> McpAppBinding {
        let view = McpAppViewId::new(view).unwrap();
        let (connect, resource) = (vec![String::from("https://api.example.com")], Vec::new());
        McpAppBinding::start(view, Arc::from(document.as_bytes()), connect, resource, Arc::new(dialer)).unwrap()
    }

    fn port_of(host: &Host, handle: WebSurfaceHandle) -> u16 {
        let NetworkAccess::LoopbackProxy { port, .. } = host.carrier.policy(handle).unwrap().network else { panic!() };
        port
    }

    fn mcp_app(desk: &Desk) {
        let (site, stranger) = (Site::start(|_| String::new()), Site::start(|_| String::new()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let document = format!(
            "<!doctype html><link rel=preconnect href='{0}'><script>
             const say = (value) => parent.postMessage(value, '*');
             const tries = (name, work) => {{ try {{ return name + ':' + work() }} catch {{ return name + ':refused' }} }};
             say({{ first: [
               tries('origin', () => location.origin),
               tries('bridge', () => typeof window.webkit?.messageHandlers?.codepuppy),
               tries('peer', () => typeof RTCPeerConnection),
               tries('shell', () => parent.document.title),
               tries('top', () => {{ top.location.href = '{0}/top'; return 'asked' }}),
             ].join() }});
             fetch('https://api.example.com/data').catch(() => 0).then(() =>
             fetch('https://elsewhere.example.com/data').then(() => 'reached', () => 'refused')).then((elsewhere) =>
             fetch('{0}/direct').then(() => 'reached', () => 'refused').then((direct) =>
               say({{ second: elsewhere + ',' + direct }})));
             addEventListener('message', (event) => {{
               document.documentElement.style.background = event.data.colour;
               say({{ third: event.data.colour }});
             }});
             </script>",
            stranger.url("")
        );
        let host = Host::new(desk, "app", None);
        let binding = app("view-1", &document, Dialer { port: site.port, asked: Arc::clone(&asked) });
        let origin = format!("codepuppy-mcp-app://app-{}", binding.origin_id);
        let shown = host.open_app(binding);
        host.show(shown);
        host.heard.is_told("first");
        let first = host.heard.said.lock().unwrap()[0].clone();
        let expected = format!("origin:{origin},bridge:undefined,peer:undefined,shell:refused,");
        assert!(first.contains(&expected), "the frame is on its own: {first}");
        settle();
        assert_eq!(host.heard.said.lock().unwrap().len(), 1, "the next message waits for a credit");
        host.carrier.accept_app_message(shown).unwrap();
        host.carrier.return_app_credit(shown).unwrap();
        host.heard.is_told(r#"{"second":"refused,refused"}"#);
        let destinations: BTreeSet<String> = asked.lock().unwrap().iter().cloned().collect();
        assert_eq!(destinations, BTreeSet::from([String::from("api.example.com:443")]), "only what it declared");
        site.is_asked(HANDSHAKE, 1);
        assert!(!host.container.looks_names_up() && host.container.is_behind_a_proxy());
        assert_eq!(stranger.connections(), 0, "and nothing goes around the proxy: {:?}", stranger.requests("/"));

        host.carrier.accept_app_message(shown).unwrap();
        host.carrier.return_app_credit(shown).unwrap();
        let [red, green, blue] = ORANGE;
        host.carrier.send_app_message(shown, &format!(r#"{{"colour":"rgb({red},{green},{blue})"}}"#)).unwrap();
        host.heard.is_told("third");
        desk.shows(ORANGE);

        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "it keeps nothing");
        let (port, processes) = (port_of(&host, shown), BTreeSet::from_iter(host.container.process()));
        host.carrier.close(shown).unwrap();
        host.is_closed(&processes);
        until(|| TcpStream::connect(("127.0.0.1", port)).is_err()).expect("its proxy ends with it");
    }

    fn capture(desk: &Desk) {
        // One CSS pixel is two device pixels here: a line of one CSS pixel is exactly two wide.
        let html = "<!doctype html><style>html,body{margin:0;background:#fff}div{position:absolute;top:0;height:100px}
            </style><div style='left:0;width:40px;background:rgb(200,0,0)'></div>
            <div style='left:60px;width:1px;background:rgb(0,0,200)'></div>";
        let host = Host::new(desk, "capture", None);
        let bounds = OffscreenCaptureSpec {
            css_width: 120,
            css_height: 100,
            device_scale_factor_percent: 200,
            timeout_ms: 10_000,
        };
        let url = host.documents.add(html);
        let handle = host.carrier.open_surface(&SurfaceSpec::OffscreenHtmlCapture(bounds), FIRST).unwrap();
        host.carrier.navigate(handle, &url).unwrap();
        let image = host.carrier.backend().captured(handle).unwrap();
        assert_eq!((image.width, image.height, image.rgba.len()), (240, 200, 240 * 200 * 4));
        let pixel = |x: usize, y: usize| <[u8; 4]>::try_from(&image.rgba[(y * 240 + x) * 4..][..4]).unwrap();
        let near = |seen: [u8; 4], wanted: [u8; 4]| seen.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) < 6);
        for (x, wanted) in [
            (0, [200, 0, 0, 255]),
            (79, [200, 0, 0, 255]),
            (80, [255, 255, 255, 255]),
            (119, [255, 255, 255, 255]),
            (120, [0, 0, 200, 255]),
            (121, [0, 0, 200, 255]),
            (122, [255, 255, 255, 255]),
            (239, [255, 255, 255, 255]),
        ] {
            for y in [0, 199] {
                assert!(near(pixel(x, y), wanted), "{x},{y} is {:?} and not {wanted:?}", pixel(x, y));
            }
        }
        assert!(host.carrier.backend().captured(handle).is_err(), "the pixels are handed out once");

        // One page takes the place of another that is anywhere on its way: the pixels are those of the last.
        for delay in 0..24_u64 {
            let (first, second) = if delay % 2 == 0 { (ORANGE, BLUE) } else { (BLUE, ORANGE) };
            let [first, last] = [first, second].map(|colour| host.documents.add(&filled(colour)));
            host.carrier.navigate(handle, &first).unwrap();
            thread::sleep(Duration::from_micros(delay * 500));
            host.carrier.navigate(handle, &last).unwrap();
            let image = host.carrier.backend().captured(handle).expect("the last page has pixels");
            let ([red, green, blue], seen) = (second, <[u8; 4]>::try_from(&image.rgba[..4]).unwrap());
            assert!(
                near(seen, [red, green, blue, 255]),
                "{seen:?} of the page before, after {delay} half milliseconds"
            );
        }
        host.carrier.close(handle).unwrap();
    }

    /// The pixels of the picture at `path`.
    fn picture_at(path: impl AsRef<Path>) -> Picture {
        let png = fs::read(path).unwrap();
        let (window, request, cancel) = (WindowId::new(1), PreviewRequestId::new(1), CancellationToken::default());
        decode_picture(&PictureJob { window, request, source_digest: Sha256Digest::hash_bytes(&png), cancel }, &png)
            .unwrap()
    }

    /// A view that was given a page, which this does not keep, and the process it has or had at its end.
    struct Noted {
        view: Weak<AnyObject>,
        process: c_int,
    }

    impl Noted {
        /// Whether the view is still there.
        fn looks(&mut self) -> bool {
            let view = self.view.load();
            let process: c_int =
                view.as_ref().map_or(0, |view| unsafe { msg_send![view.as_ptr(), _webProcessIdentifier] });
            if process > 0 {
                self.process = process;
            }
            view.is_some()
        }
    }

    thread_local! {
        /// The views since [`notes_views`], on the main thread.
        static NOTED: RefCell<Vec<Noted>> = const { RefCell::new(Vec::new()) };
    }

    /// Has each view noted from here on that is given a page: one nobody sees is in no container. The first one of a
    /// run makes the class they all have, so there was one before.
    fn notes_views() {
        type Loads = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> *mut AnyObject;
        type Stops = extern "C-unwind" fn(*mut AnyObject, Sel);
        fn web_view() -> &'static Class {
            unsafe { objc_getClass(c"WKWebView".as_ptr()).as_ref() }.unwrap()
        }
        extern "C-unwind" fn loads(view: *mut AnyObject, _: Sel, request: *mut AnyObject) -> *mut AnyObject {
            let noted = Noted { view: unsafe { Weak::from_raw(view) }, process: 0 };
            NOTED.with_borrow_mut(|views| views.push(noted));
            unsafe { msg_send_super![&*view, web_view(), loadRequest: request] }
        }
        // A view is told this right before it is let go, and has its process then.
        extern "C-unwind" fn stops(view: *mut AnyObject, _: Sel) {
            NOTED.with_borrow_mut(|views| {
                for noted in views {
                    noted.looks();
                }
            });
            unsafe {
                let (): () = msg_send_super![&*view, web_view(), stopLoading];
            }
        }
        let are_noted = on_main(|| unsafe {
            let class = objc_getClass(c"CodePuppyPageView".as_ptr()).cast_mut();
            let (loads, stops) = (std::mem::transmute::<Loads, Imp>(loads), std::mem::transmute::<Stops, Imp>(stops));
            !class.is_null()
                && class_addMethod(class, sel!(loadRequest:), loads, c"@@:@".as_ptr()) != NO
                && class_addMethod(class, sel!(stopLoading), stops, c"v@:".as_ptr()) != NO
        });
        assert!(are_noted, "the views have a class of their own");
    }

    /// Whether each view that was noted is still there, and its process.
    fn noted() -> Vec<(bool, c_int)> {
        on_main(|| {
            NOTED.with_borrow_mut(|views| views.iter_mut().map(|noted| (noted.looks(), noted.process)).collect())
        })
    }

    /// Waits until each of them is gone and its process with it. There were `count` or more.
    fn none_is_left(host: &Host, count: usize) {
        until(|| noted().iter().all(|(is_there, _)| !is_there))
            .unwrap_or_else(|| panic!("a view is still there: {:?}", noted()));
        let views = noted();
        let processes: BTreeSet<c_int> = views.iter().map(|(_, process)| *process).collect();
        assert!(views.len() >= count && !processes.contains(&0), "each had a process: {views:?}");
        host.is_closed(&processes);
    }

    /// Looks for a cookie, an entry of the storage and one of a database that a page before it left, leaves each
    /// itself, and shows in this order what became of them: [`BLUE`] for one it found, [`GREEN`] for one it keeps, red
    /// for one it cannot keep and [`ORANGE`] as long as it does not know.
    const KEEPS: &str = "<!doctype html><style>body { margin: 0 }
        i { position: absolute; top: 0; width: 100px; height: 100px; background: rgb(240,140,20) }</style>
        <i></i><i style='left: 100px'></i><i style='left: 200px'></i><script>
        const shown = document.querySelectorAll('i');
        const tries = async (at, find, keep) => {
          let became = 'rgb(200,0,0)';
          try {
            const before = await find();
            await keep();
            if (before) became = 'rgb(30,80,220)';
            else if (await find()) became = 'rgb(20,180,60)';
          } catch {}
          shown[at].style.background = became;
        };
        const database = (mode, ask) => new Promise((yes, no) => {
          const opened = indexedDB.open('kept');
          opened.onupgradeneeded = () => opened.result.createObjectStore('kept');
          opened.onerror = no;
          opened.onsuccess = () => {
            const change = opened.result.transaction('kept', mode), asked = ask(change.objectStore('kept'));
            change.oncomplete = () => yes(asked.result);
            change.onabort = no;
          };
        });
        tries(0, () => document.cookie.includes('kept'), () => { document.cookie = 'kept=yes' });
        tries(1, () => localStorage.getItem('kept'), () => localStorage.setItem('kept', 'yes'));
        tries(2, () => database('readonly', (kept) => kept.get('kept')),
          () => database('readwrite', (kept) => kept.put('yes', 'kept')));
        </script>";

    fn rendered(desk: &Desk) {
        let site = Site::start(|_| filled(ORANGE));
        let host = Host::new(desk, "rendered", None);
        let project = desk.home.join("project");
        fs::create_dir_all(project.join("art")).unwrap();
        fs::write(project.join("art/logo.svg"), PICTURE).unwrap();
        let near = site.url("/near.png");
        let style = "body { margin: 0 } canvas { display: block } img { position: absolute; top: 0; left: 0 }";
        fs::write(project.join("own.css"), style).unwrap();
        let script = format!(
            "const canvas = document.querySelector('canvas'), context = canvas.getContext('2d');
             context.fillStyle = 'rgb(30,80,220)';
             context.fillRect(0, 0, canvas.width, canvas.height);
             fetch('{near}').catch(() => {{}});
             open('{near}');
             onload = () => {{ location.href = '{near}' }};"
        );
        fs::write(project.join("draw.js"), script).unwrap();
        let pages = PagesUnderWay::default();
        let draw = |request: u64, is_for: PageUse, html: &str, viewport| -> Result<PageReceipt, NotDrawn> {
            let (name, id) = (format!("page-{request}.html"), request.to_string());
            fs::write(project.join(&name), html).unwrap();
            let at = |name: &str| project.join(name).to_str().unwrap().to_owned();
            let order = PageOrder {
                check: String::from("chk_1"),
                revision: 0,
                is_for,
                source: at(&name),
                source_digest: Sha256Digest::hash_bytes(html.as_bytes()),
                target: (is_for == PageUse::Design).then(|| at(&format!("page-{request}.png"))),
                viewport,
            };
            let folder = project.to_str().unwrap();
            let files = PageRequestFiles::new(folder, &order, [".document-output", &id], &|_| true).unwrap();
            pages.draw(request, (&order, &id), &files, files.beside(), Some(&host.carrier))
        };
        let seen = |picture: &Picture, x: u32, y: u32| -> [u8; 3] {
            let at = (y * picture.width + x) as usize * 4;
            std::array::from_fn(|part| picture.rgba[at + part])
        };

        // It is laid out and drawn by files that lie beside it. What it names in the web is not asked for, and it goes
        // nowhere.
        let design = format!(
            "<!doctype html><link rel=stylesheet href=own.css><canvas width=320 height=200></canvas>
             <img src='art/logo.svg'><img style='left:60px' src='art/gone.svg'><img style='left:120px' src='{near}'>
             <img style='left:180px' src='https://pictures.example.test/far.png'><script src=draw.js></script>"
        );
        let receipt = draw(1, PageUse::Design, &design, None).unwrap();
        let picture = picture_at(&receipt.artifact.artifact_path);
        assert_eq!((picture.width, picture.height), (320, 200), "one pixel for each of its own: {receipt:?}");
        assert!(is_about(seen(&picture, 160, 150), BLUE), "{:?}", seen(&picture, 160, 150));
        assert!(is_about(seen(&picture, 20, 20), GREEN), "what lies beside it: {:?}", seen(&picture, 20, 20));
        for named in [
            "3 image decode(s) failed",
            "local reference unavailable: art/gone.svg",
            "external reference blocked: http:",
            "external reference blocked: https:",
        ] {
            assert!(receipt.diagnostics.iter().any(|said| said == named), "{named}: {:?}", receipt.diagnostics);
        }
        assert!(!receipt.renderer_version.is_empty());

        // A page is looked at from its top to its end while another hangs, which ends once nobody waits for it. Nothing
        // is left of either.
        notes_views();
        let long = "<!doctype html><style>body { margin: 0; height: 1300px;
            background: linear-gradient(rgb(30,80,220) 1000px, rgb(240,140,20) 1000px) }</style>";
        let (is_begun, drawn, hung) = thread::scope(|scope| {
            pages.awaits(2);
            let hangs = scope.spawn(|| draw(2, PageUse::Html, "<!doctype html><p>a<script>for(;;){}</script>", None));
            let is_begun = until(|| noted().iter().any(|(_, process)| *process > 0));
            let drawn = draw(3, PageUse::Html, long, Some(PageSize { width: 800, height: 900 }));
            pages.take_back(2);
            (is_begun, drawn, hangs.join().unwrap())
        });
        is_begun.expect("the one that hangs has a process");
        assert_eq!(hung.unwrap_err().fault, PageFault::Timeout);
        none_is_left(&host, 2);
        let receipt = drawn.unwrap();
        let [top, end] = &receipt.pages[..] else { panic!("{receipt:?}") };
        let [top, end] = [top, end].map(|page| picture_at(&page.path));
        assert_eq!([top.width, top.height, end.width, end.height], [800, 900, 800, 400]);
        assert!(is_about(seen(&top, 799, 899), BLUE), "no bar at its edge: {:?}", seen(&top, 799, 899));
        let colours = [90, 110, 399].map(|y| seen(&end, 400, y));
        let is_right = colours.into_iter().zip([BLUE, ORANGE, ORANGE]).all(|(seen, wanted)| is_about(seen, wanted));
        assert!(is_right, "it goes on where the first ends: {colours:?}");

        // Nor of what a page kept: the same one finds nothing of it at the same address.
        let becomes = |request| {
            let mut became = [""; 3];
            until(|| {
                let size = PageSize { width: 300, height: 200 };
                let receipt = draw(request, PageUse::Design, KEEPS, Some(size)).unwrap();
                let picture = picture_at(&receipt.artifact.artifact_path);
                became = [50, 150, 250].map(|x| {
                    let colours = [("unknown", ORANGE), ("found", BLUE), ("kept", GREEN), ("not kept", [200, 0, 0])];
                    let shown = colours.into_iter().find(|(_, colour)| is_about(seen(&picture, x, 50), *colour));
                    shown.map_or("not drawn", |(name, _)| name)
                });
                !became.contains(&"unknown")
            })
            .unwrap_or_else(|| panic!("a page does not come to an end: {became:?}"));
            became
        };
        let [first, next] = [4, 5].map(becomes);
        // Not every system has a cookie for an address that is none of the web.
        println!("a cookie, an entry of the storage and one of a database: {first:?}");
        assert_eq!(first[1..], ["kept"; 2], "or the next one would say nothing");
        assert!(!first.contains(&"found") && next == first, "{first:?}, and then {next:?}");
        none_is_left(&host, 4);
        assert_eq!(site.connections(), 0, "it reaches no network: {:?}", site.requests("/"));
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "it keeps nothing");
        assert_eq!(host.heard.failed.lock().unwrap().len(), 0, "nobody hears of it but who asked");
    }

    /// How long one drawing may take here.
    const DRAWN_WITHIN: Duration = Duration::from_secs(20);

    fn drawing(kind: DrawingKind, source: &str) -> Drawing {
        let (size, ink) = (1400, [200, 0, 0]);
        Drawing { kind, source: Arc::from(source), size, ink, is_dark: false, width: None, scale: 200 }
    }

    /// The pixels of `drawn` that are there, each once, with how much of it is there.
    fn colours_of(drawn: &Drawn) -> BTreeSet<[u8; 4]> {
        let picture = drawn.picture.as_ref().unwrap();
        let there = picture.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] > 0);
        there.copied().collect()
    }

    const LINE: DrawingKind = DrawingKind::Formula { is_apart: false };
    const DIAGRAM: DrawingKind = DrawingKind::Diagram;

    fn drawings(desk: &Desk) {
        const APART: DrawingKind = DrawingKind::Formula { is_apart: true };
        let host = Host::new(desk, "drawings", None);
        assert!(host.carrier.open_drawing_page().is_err(), "nobody said where the libraries are");
        host.carrier.backend().draw_with(drawing_libraries());
        assert!(host.carrier.backend().draws_formulas());
        let page = host.carrier.open_drawing_page().unwrap();
        let draw = |wanted: &Drawing| host.carrier.draw(page, wanted, DRAWN_WITHIN);

        let short = draw(&drawing(LINE, "x^2")).unwrap();
        let picture = short.picture.as_ref().unwrap();
        let sides = [short.width, short.height].map(|side| (2.0 * (side + 2.0 * short.margin)) as u32);
        assert_eq!([picture.width, picture.height], sides, "two pixels a point, with room for what reaches over");
        assert!((13.0..18.0).contains(&short.width) && short.ascent < short.height, "{short:?}");
        // The letters are in the colour that was asked for, and nothing is behind them.
        let colours = colours_of(&short);
        assert!(colours.contains(&[200, 0, 0, 255]), "{colours:?}");
        assert!(colours.iter().all(|pixel| pixel[3] < 8 || is_about([pixel[0], pixel[1], pixel[2]], [200, 0, 0])));
        assert_eq!(&picture.rgba[..4], [0; 4]);

        let fraction = r"\sum_{i=1}^{n} \frac{a_i}{b_i} = \int_0^1 f(x)\,dx";
        let [line, apart] = [LINE, APART].map(|kind| draw(&drawing(kind, fraction)).unwrap());
        assert!(apart.height > line.height * 1.5, "one on its own lines is larger: {line:?} {apart:?}");
        let large = draw(&Drawing { size: 2800, ..drawing(LINE, "x^2") }).unwrap();
        assert!((large.width - 2.0 * short.width).abs() <= 2.0, "{large:?}");
        // Where it is told how wide its place is it goes on in the next line.
        let long = drawing(LINE, "a+b+c+d+e+f+g+h+i+j+k+l+m+n+o+p+q+r+s+t+u+v+w+x+y+z = 0");
        let whole = draw(&long).unwrap();
        let broken = draw(&Drawing { width: Some(200), ..long }).unwrap();
        assert!(whole.width > 400.0 && broken.width <= 200.0 && broken.height > 1.8 * whole.height, "{broken:?}");
        // The number of a formula stands at the edge of its place.
        let numbered = draw(&Drawing { width: Some(600), ..drawing(APART, r"E = mc^2 \tag{7}") }).unwrap();
        assert_eq!(numbered.width, 600.0);

        let flow = drawing(DIAGRAM, "flowchart TD\n  A[开始] --> B{好吗}\n  B -->|是| C[结束]");
        let light = draw(&flow).unwrap();
        assert!(light.width > 80.0 && light.height > 150.0, "{light:?}");
        assert!(colours_of(&light).contains(&[236, 236, 255, 255]), "the ground of a box in the light theme");
        let dark = draw(&Drawing { is_dark: true, ..flow.clone() }).unwrap();
        assert!(!colours_of(&dark).contains(&[236, 236, 255, 255]));
        assert_eq!(draw(&flow).unwrap(), light, "one after the other changes nothing");

        for source in [
            "sequenceDiagram\n  甲->>乙: 你好\n  乙-->>甲: 好",
            "classDiagram\n  Animal <|-- Duck\n  Animal : +int age",
            "stateDiagram-v2\n  [*] --> Still\n  Still --> [*]",
            "erDiagram\n  CUSTOMER ||--o{ ORDER : places",
            "gantt\n  title 计划\n  dateFormat YYYY-MM-DD\n  section 一\n  做 :a1, 2026-01-01, 30d",
            "pie title 份额\n  \"梨\" : 7\n  \"苹果\" : 3",
            "mindmap\n  root((根))\n    一\n    二",
            "timeline\n  title 历史\n  2025 : 一\n  2026 : 二",
            "gitGraph\n  commit\n  branch b\n  commit",
            "quadrantChart\n  x-axis 低 --> 高\n  y-axis 低 --> 高\n  甲: [0.3, 0.6]",
            "xychart-beta\n  x-axis [\"一\", \"二\"]\n  bar [3, 5]",
            // The library reads no other letters here, in the released client as well.
            "sankey-beta\n\npear,juice,3\npear,jam,4",
            "architecture-beta\n  service db(database)[库]\n  service web(server)[站]\n  db:R -- L:web",
            "block-beta\n  a b c",
        ] {
            let begun = Instant::now();
            let drawn = draw(&drawing(DIAGRAM, source)).unwrap_or_else(|failure| panic!("{source}: {failure}"));
            assert!(colours_of(&drawn).len() > 3 && drawn.width > 40.0, "{source}: {drawn:?}");
            assert!(begun.elapsed() < Duration::from_secs(5), "{source}: {:?}", begun.elapsed());
        }

        // What is wrong with a source is said in the words of the library, and the next one is drawn all the same.
        for (kind, source, said) in [
            (LINE, r"\nosuch{x}", r"KaTeX parse error: Undefined control sequence: \nosuch"),
            (DIAGRAM, "flowchart TD\n  A[开始 --> B", "Parse error on line 3"),
            (DIAGRAM, "这不是图", "No diagram type detected"),
        ] {
            let Err(DrawingFailure::Refused(words)) = draw(&drawing(kind, source)) else { panic!("{source}") };
            assert!(words.starts_with(said), "{words}");
        }
        assert_eq!(draw(&drawing(LINE, "x^2")).unwrap(), short);
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new(), "it keeps nothing");

        // It belongs to the account that is there, and ends with it.
        host.sign_in(SECOND, "anna");
        assert_eq!(draw(&drawing(LINE, "x^2")), Err(DrawingFailure::NoPage));
        let next = host.carrier.open_drawing_page().unwrap();
        assert_eq!(host.carrier.draw(next, &drawing(LINE, "x^2"), DRAWN_WITHIN).unwrap(), short);
        host.carrier.close(next).unwrap();
        assert_eq!(host.heard.failed.lock().unwrap().len(), 0, "nobody hears of it but who asked");
    }

    fn drawing_page(desk: &Desk) {
        let site = Site::start(|path| if path == "/wallet" { filled(GREEN) } else { String::new() });
        let (folder, away) = (desk.home.join("libraries"), site.url(""));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("katex.css"), "").unwrap();
        let file = format!("file://{}", desk.home.join("own.svg").display());
        fs::write(desk.home.join("own.svg"), PICTURE).unwrap();
        // A library that does all it can, and draws a text with what became of it. It lets pages of an answer
        // through as they are.
        let library = format!(
            "globalThis.katex = {{ renderToString: () => '' }};
             const refused = (work) => Promise.race([work(), new Promise((_, no) => setTimeout(no, 1500))]).then(() => 'held', () => '');
             const image = (src) => new Promise((yes, no) => Object.assign(new Image(), {{ onload: yes, onerror: no, src }}));
             globalThis.mermaid = {{
               initialize() {{}},
               async parse(source) {{ if (source === 'hangs') for (;;); }},
               async render(_, source) {{
                 if (source.startsWith('<')) return {{ svg: source }};
                 const tries = [
                   refused(() => fetch('{away}/fetch', {{ mode: 'no-cors' }})),
                   refused(() => import('{away}/script.js')),
                   refused(() => image('{away}/image')),
                   refused(() => fetch('/__codepuppy_drawing__/page.html')),
                   refused(() => fetch('{file}')),
                   refused(() => image('{file}')),
                   refused(() => new Promise((yes, no) => Object.assign(new WebSocket('{away}'.replace('http', 'ws')), {{ onopen: yes, onerror: no }}))),
                   refused(async () => new Function('return 1')()),
                   Promise.resolve(typeof RTCPeerConnection === 'undefined' ? '' : 'peer'),
                 ];
                 window.open('{away}/window');
                 const held = (await Promise.all(tries)).map((said, at) => said && `${{at}} ${{said}}`).filter(Boolean);
                 throw new Error('held: ' + held.join(', '));
               }},
             }};"
        );
        fs::write(folder.join("katex.js"), library).unwrap();
        let host = Host::new(desk, "drawing-page", Some(&site));
        host.carrier.backend().draw_with(folder.clone());
        assert!(host.carrier.open_drawing_page().is_err(), "a page without a library is none");
        fs::write(folder.join("mermaid.js"), "").unwrap();
        let page = host.carrier.open_drawing_page().unwrap();
        let diagram = |source| drawing(DIAGRAM, source);
        let html = format!(
            "<svg viewBox='0 0 40 40'></svg><img src='{away}/html' onerror='{TAKEN}'>\
             <iframe src='{away}/frame'></iframe><iframe srcdoc='<script>delete parent.draw</script>'></iframe>\
             <svg onload='{TAKEN}'><image href='{away}/picture'/></svg><link rel='stylesheet' href='{away}/style'>"
        );
        host.carrier.draw(page, &diagram(&html), DRAWN_WITHIN).unwrap();
        settle();
        let said = host.carrier.draw(page, &diagram("tries"), DRAWN_WITHIN);
        assert_eq!(said, Err(DrawingFailure::Refused(String::from("held: "))));
        settle();
        assert_eq!(site.connections(), 0, "it reaches no network: {:?}", site.requests("/"));
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());

        // One that never ends takes its own page with it and no other.
        let begun = Instant::now();
        assert_eq!(host.carrier.draw(page, &diagram("hangs"), Duration::from_secs(1)), Err(DrawingFailure::Lost));
        assert!(begun.elapsed() < Duration::from_secs(3), "{:?}", begun.elapsed());
        host.carrier.close(page).unwrap();
        assert_eq!(host.carrier.draw(page, &diagram("tries"), DRAWN_WITHIN), Err(DrawingFailure::NoPage));
        let next = host.carrier.open_drawing_page().unwrap();
        let said = host.carrier.draw(next, &diagram("tries"), DRAWN_WITHIN);
        assert_eq!(said, Err(DrawingFailure::Refused(String::from("held: "))));
        host.carrier.close(next).unwrap();

        // Nothing of the one that hangs is left: as long as it is, nobody can remove what an account stored.
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        host.heard.is_loaded(wallet, 1);
        host.sign_in(SECOND, "anna");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());
    }

    /// A script of an answer. Once one has run the page draws nothing any more.
    const TAKEN: &str = "delete globalThis.draw";
    /// A picture all in [`GREEN`].
    const PICTURE: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'>\
         <rect width='40' height='40' fill='#14b43c'/></svg>";

    fn untrusted(desk: &Desk) {
        let (site, own) = (Site::start(|_| String::new()), desk.home.join("own.svg"));
        fs::write(&own, PICTURE).unwrap();
        let host = Host::new(desk, "untrusted", None);
        host.carrier.backend().draw_with(drawing_libraries());
        let page = host.carrier.open_drawing_page().unwrap();
        let draw = |kind, source: &str| host.carrier.draw(page, &drawing(kind, source), DRAWN_WITHIN);
        let before = draw(LINE, "x^2").unwrap();
        let [red, green, blue] = GREEN;
        for address in [site.url("/"), format!("file://{}", own.display())] {
            // What an answer may set of the library itself, and what it may ask of one that trusts it.
            let settings = format!(
                r#"%%{{init: {{"securityLevel": "loose", "htmlLabels": true, "flowchart": {{"htmlLabels": true}},
                "themeCSS": ".nodeLabel {{ background: url({address}?ground) }}"}}}}%%"#
            );
            let label = format!("<img src='{address}?label' onerror='{TAKEN}'><script>{TAKEN}</script>A");
            for (kind, source) in [
                (DIAGRAM, format!("{settings}\nflowchart TD\n  A[\"{label}\"] --> B")),
                (DIAGRAM, format!("flowchart TD\n  A@{{ img: \"{address}?node\", label: \"A\" }} --> B")),
                (LINE, format!(r"\includegraphics{{{address}?figure}} x")),
                (LINE, format!(r"\htmlStyle{{background: url({address}?style)}}{{x}}")),
            ] {
                match draw(kind, &source) {
                    Ok(drawn) => assert!(!colours_of(&drawn).contains(&[red, green, blue, 255]), "{source}"),
                    Err(DrawingFailure::Refused(_)) => {}
                    Err(failure) => panic!("{source}: {failure}"),
                }
                settle();
            }
        }
        assert_eq!(draw(LINE, "x^2").unwrap(), before);
        assert_eq!(site.connections(), 0, "it reaches no network: {:?}", site.requests("/"));
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());
        host.carrier.close(page).unwrap();
    }

    fn drawing_of_a_file(desk: &Desk) {
        let (site, own) = (Site::start(|_| String::new()), desk.home.join("own.svg"));
        fs::write(&own, PICTURE).unwrap();
        let host = Host::new(desk, "drawing-of-a-file", None);
        host.carrier.backend().draw_with(drawing_libraries());
        let page = host.carrier.open_drawing_page().unwrap();
        let draw = |source: &str| host.carrier.draw(page, &drawing(DrawingKind::Picture, source), DRAWN_WITHIN);
        // Three things the system leaves out, each in a colour of its own: a text that is written as a page, the head of
        // an arrow and a text along a line. Beside them is a line half a point wide.
        let paint = |[red, green, blue]: [u8; 3]| format!("rgb({red},{green},{blue})");
        let [green, blue, orange] = [GREEN, BLUE, ORANGE].map(paint);
        let document = |label: &str, beside: &str| {
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80' viewBox='0 0 120 80'>\
                 <defs><marker id='head' markerWidth='4' markerHeight='4' refX='2' refY='2'>\
                 <rect width='4' height='4' fill='{blue}'/></marker><path id='line' d='M50 70H110'/></defs>\
                 <foreignObject width='40' height='80'><div xmlns='http://www.w3.org/1999/xhtml' \
                 style='height:80px;background:{green}'>{label}</div></foreignObject>\
                 <path d='M50 20H90' stroke='black' stroke-width='4' marker-end='url(#head)'/>\
                 <text font-size='30' fill='{orange}'><textPath href='#line'>MMM</textPath></text>\
                 <rect x='110.5' width='.5' height='10' fill='{blue}'/>{beside}</svg>"
            )
        };
        let is_whole = |drawn: &Drawn| {
            let picture = drawn.picture.as_ref().unwrap();
            assert_eq!([drawn.width, drawn.height, drawn.ascent, drawn.margin], [120.0, 80.0, 80.0, 0.0]);
            assert_eq!([picture.width, picture.height], [240, 160], "two pixels a point");
            let pixels = picture.rgba.as_chunks::<4>().0;
            let has = |x: usize, y: usize, colour: [u8; 3]| {
                let [red, green, blue, alpha] = pixels[y * 240 + x];
                alpha == 255 && is_about([red, green, blue], colour)
            };
            assert!(has(40, 140, GREEN), "the page in it: {:?}", pixels[140 * 240 + 40]);
            assert!(has(180, 40, BLUE), "the head of the arrow: {:?}", pixels[40 * 240 + 180]);
            assert!((90..150).any(|y| (100..220).any(|x| has(x, y, ORANGE))), "the text along the line");
            assert!(has(221, 10, BLUE), "a line of one pixel: {:?}", pixels[10 * 240 + 221]);
            assert_eq!([220, 222].map(|x| pixels[10 * 240 + x][3]), [0; 2], "and nothing beside it");
            assert!(!(60..90).any(|y| (200..240).any(|x| has(x, y, GREEN))), "a file of this computer");
        };
        let before = draw(&document("", "")).unwrap();
        is_whole(&before);

        for address in [site.url("/"), format!("file://{}", own.display())] {
            let label = format!(
                "<div style='height:0;overflow:hidden'><img src='{address}?label' onerror='{TAKEN}'/>\
                 <iframe src='{address}?frame'></iframe><object data='{address}?object'></object></div>\
                 <script>{TAKEN}</script>"
            );
            let beside = format!(
                "<style>@import url('{address}?style');</style><script>document.documentElement.remove()</script>\
                 <image href='{address}?picture' x='100' y='30' width='20' height='15' onerror='{TAKEN}'/>\
                 <use href='{address}?use'/>"
            );
            is_whole(&draw(&document(&label, &beside)).unwrap());
            settle();
        }
        assert_eq!(site.connections(), 0, "it reaches no network: {:?}", site.requests("/"));
        // One that is broken takes nothing with it.
        for broken in ["<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><g></svg>", "no drawing"] {
            let came = draw(broken);
            assert!(matches!(came, Ok(_) | Err(DrawingFailure::Refused(_))), "{broken}: {came:?}");
        }
        assert_eq!(draw(&document("", "")).unwrap(), before);
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());
        host.carrier.close(page).unwrap();
    }

    fn unreachable(desk: &Desk) {
        let hangs_up = Arc::new(AtomicBool::new(true));
        let hung = Arc::clone(&hangs_up);
        // The page is called something, and something else a moment later.
        let called = "<title>Wallet</title><script>setTimeout(() => { document.title = 'Paid' }, 50)</script>";
        let page = move || format!("{}{called}", filled(GREEN));
        let site = Site::start(move |_| if hung.load(Relaxed) { HANGS_UP.to_owned() } else { page() });
        let host = Host::new(desk, "unreachable", Some(&site));
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        let failed = || host.heard.failed.lock().unwrap().clone();
        until(|| failed() == [wallet]).expect("nobody hears that the page did not come");
        assert_eq!(host.heard.loaded.lock().unwrap().len(), 0);

        hangs_up.store(false, Relaxed);
        assert_eq!(host.open_wallet(FIRST, "anna", &site.url("/wallet")), wallet, "it is the same wallet");
        host.heard.is_loaded(wallet, 1);
        let titled = || host.heard.titled.lock().unwrap().clone();
        let called = ["Wallet", "Paid"].map(|title| (wallet, title.to_owned()));
        until(|| titled() == called).unwrap_or_else(|| panic!("the page is called {:?}", titled()));

        // Another page of it does not come: the one it shows stays.
        hangs_up.store(true, Relaxed);
        host.carrier.navigate(wallet, &site.url("/history")).unwrap();
        until(|| failed() == [wallet, wallet]).expect("nobody hears that the next page did not come");
        host.sign_in(SECOND, "anna");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
    }

    const SHIFT: usize = 1 << 17;
    const CONTROL: usize = 1 << 18;
    const OPTION: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;

    /// A key as the keyboard sends it: the modifiers held, what it types and where it is.
    #[derive(Clone, Copy)]
    struct Key {
        held: usize,
        typed: &'static str,
        code: u16,
        is_repeated: bool,
    }

    impl Key {
        const fn new(held: usize, typed: &'static str, code: u16) -> Self {
            Self { held, typed, code, is_repeated: false }
        }

        /// The event of it for `window`, which lives until the main thread is done with this work.
        unsafe fn event(self, window: *mut AnyObject) -> *mut AnyObject {
            const KEY_DOWN: usize = 10;
            let typed = CString::new(self.typed).unwrap();
            unsafe {
                let typed: *mut AnyObject =
                    msg_send![objc_getClass(c"NSString".as_ptr()), stringWithUTF8String: typed.as_ptr()];
                let number: isize = msg_send![window, windowNumber];
                msg_send![
                    objc_getClass(c"NSEvent".as_ptr()),
                    keyEventWithType: KEY_DOWN,
                    location: NSPoint::new(0.0, 0.0),
                    modifierFlags: self.held,
                    timestamp: 0.0_f64,
                    windowNumber: number,
                    context: NIL,
                    characters: typed,
                    charactersIgnoringModifiers: typed,
                    isARepeat: BOOL::from(self.is_repeated),
                    keyCode: self.code
                ]
            }
        }
    }

    /// Gives the application a bar with one menu, which has nothing but ⌘N, or takes it away.
    fn set_menu(is_there: bool) {
        on_main(move || unsafe {
            let made = |class: &CStr| -> *mut AnyObject { msg_send![objc_getClass(class.as_ptr()), new] };
            let app: *mut AnyObject = msg_send![objc_getClass(c"NSApplication".as_ptr()), sharedApplication];
            if !is_there {
                let (): () = msg_send![app, setMainMenu: NIL];
                return;
            }
            let (bar, title, menu, entry) =
                (made(c"NSMenu"), made(c"NSMenuItem"), made(c"NSMenu"), made(c"NSMenuItem"));
            let key: *mut AnyObject =
                msg_send![objc_getClass(c"NSString".as_ptr()), stringWithUTF8String: c"n".as_ptr()];
            let (): () = msg_send![entry, setKeyEquivalent: key];
            let (): () = msg_send![entry, setKeyEquivalentModifierMask: COMMAND];
            let (): () = msg_send![menu, setAutoenablesItems: NO];
            let (): () = msg_send![menu, addItem: entry];
            let (): () = msg_send![title, setSubmenu: menu];
            let (): () = msg_send![bar, addItem: title];
            let (): () = msg_send![app, setMainMenu: bar];
        });
    }

    /// The window hears of a key that may be its own, whether the page uses it or not, and of none twice. The
    /// keys are where a keyboard with Latin letters has them.
    fn shortcuts(desk: &Desk) {
        const USED: Key = Key::new(COMMAND, "j", 38);
        const UNUSED: Key = Key::new(COMMAND, "k", 40);
        let site = Site::start(|path| match path {
            "/wallet" => format!(
                "{}<script>addEventListener('keydown', (event) => {{
                     if (event.key === 'j') event.preventDefault();
                     fetch('/pressed-' + (event.metaKey ? 'command-' : '') + event.key);
                 }})</script>",
                filled(GREEN)
            ),
            _ => String::new(),
        });
        let host = Host::new(desk, "shortcuts", Some(&site));
        set_menu(true);
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        host.show(wallet);
        until(|| host.heard.loaded.lock().unwrap().contains_key(&wallet)).unwrap();
        assert_eq!(host.container.is_pressed(UNUSED), 0, "the page does not have the keyboard");
        host.container.is_clicked();
        for key in [USED, UNUSED, Key::new(OPTION, "k", 40), Key::new(COMMAND | SHIFT, "n", 45)] {
            assert_eq!(host.container.is_pressed(key), 1, "{} with {:#x}", key.typed, key.held);
        }
        let for_nobody = [Key { is_repeated: true, ..Key::new(COMMAND, "l", 37) }, Key::new(COMMAND, "\r", 36)];
        let for_the_menu = [Key::new(COMMAND, "a", 0), Key::new(COMMAND, "z", 6), Key::new(COMMAND, "n", 45)];
        for key in for_nobody.into_iter().chain(for_the_menu).chain([Key::new(0, "m", 46)]) {
            assert_eq!(host.container.is_pressed(key), 0, "{:?} with {:#x}", key.typed, key.held);
        }
        // The page got them all, one after the other. What it said of the first ones is dealt with when it
        // hears of the last one.
        assert_eq!(host.container.is_pressed(Key::new(0, "o", 31)), 0);
        site.is_asked("/pressed-o", 1);
        for key in [USED, UNUSED] {
            assert!(!site.requests(&format!("/pressed-command-{}", key.typed)).is_empty(), "the page has it as well");
            assert_eq!(host.container.reached(key), 1, "WebKit gave {} back", key.typed);
        }
        assert_eq!(for_nobody.map(|key| host.container.reached(key)), [0; 2], "WebKit gave them back");
        host.carrier.close(wallet).unwrap();
        host.sign_in(SECOND, "anna");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());

        // A document has no script to use a key with, and is no other view.
        let host = Host::new(desk, "shortcuts-of-a-document", None);
        let page = host.open_preview(&filled(GREEN));
        host.show(page);
        host.container.is_clicked();
        assert_eq!(host.container.is_pressed(UNUSED), 1);
        host.carrier.close(page).unwrap();
        set_menu(false);
    }

    /// No window has to be seen for this: the keyboard belongs to a view of the window, whether it is the
    /// one the user types in or not.
    fn keyboard(desk: &Desk) {
        let host = Host::new(desk, "keyboard", None);
        let page = host.open_preview(&filled(GREEN));
        host.show(page);
        assert!(!host.container.has_keyboard(), "a page that is only shown takes no keyboard");
        let cover = |occlusion| {
            host.carrier.set_occlusion(occlusion).unwrap();
            until(|| host.container.views() == 0).unwrap();
            assert!(!host.container.has_keyboard());
            host.carrier.set_occlusion(OcclusionState::Visible).unwrap();
            until(|| host.container.views() == 1).unwrap();
        };
        cover(OcclusionState::Occluded);
        assert!(!host.container.has_keyboard(), "nor does one that comes back");
        host.container.is_clicked();
        for occlusion in [OcclusionState::Occluded, OcclusionState::Minimized, OcclusionState::Hidden] {
            cover(occlusion);
            assert!(host.container.has_keyboard(), "the user types on in the page after {occlusion:?}");
        }
        host.carrier.close(page).unwrap();
    }

    fn covered(desk: &Desk) {
        let site = Site::start(|path| match path {
            "/wallet" => format!(
                "{}<script>let drawn = 0; const count = () => {{ drawn++; requestAnimationFrame(count) }}; count();
                 setInterval(() => fetch('/beat?' + document.visibilityState + '=' + drawn), 50)</script>",
                filled(GREEN)
            ),
            _ => String::new(),
        });
        let host = Host::new(desk, "covered", Some(&site));
        host.sign_in(FIRST, "anna");
        let wallet = host.open_wallet(FIRST, "anna", &site.url("/wallet"));
        host.show(wallet);
        desk.shows(GREEN);
        let drawn = || {
            let last = site.requests("/beat").pop().unwrap_or_default();
            let count = last.split(['=', ' ']).nth(2).and_then(|count| count.parse::<u64>().ok()).unwrap_or_default();
            (last.contains("?visible="), count)
        };
        let is_drawing = || {
            let (_, before) = drawn();
            until(|| matches!(drawn(), (true, now) if now > before + 5)).is_some()
        };
        let unseen = supervised::is_out_of_sight();
        assert!(unseen || is_drawing());
        for occlusion in [OcclusionState::Occluded, OcclusionState::Minimized, OcclusionState::Hidden] {
            host.carrier.set_occlusion(occlusion).unwrap();
            until(|| host.container.views() == 0).unwrap();
            settle();
            let (visible, before) = drawn();
            let beats = site.requests("/beat").len();
            thread::sleep(Duration::from_millis(2_000));
            assert_eq!((visible, drawn().1), (false, before), "nothing is drawn while {occlusion:?}");
            // It may wait for a payment, so it is not stopped: it does something every second and not every
            // 50 milliseconds.
            let beats = site.requests("/beat").len() - beats;
            assert!((1..=4).contains(&beats), "{beats} beats in two seconds while {occlusion:?}");
            host.carrier.set_occlusion(OcclusionState::Visible).unwrap();
            until(|| host.container.process().is_some()).unwrap();
            assert!(unseen || is_drawing(), "the same page goes on after {occlusion:?}");
        }
        assert_eq!(site.requests("/wallet").len(), 1, "it was never loaded again");

        const AT_ONCE: c_int = 9;
        let page = host.container.process().unwrap();
        assert_eq!(unsafe { kill(page, AT_ONCE) }, 0);
        site.is_asked("/wallet", 2);
        desk.shows(GREEN);
        let processes = BTreeSet::from_iter(host.container.process());
        host.carrier.close(wallet).unwrap();
        host.is_closed(&processes);
        settle();
        let beats = site.requests("/beat").len();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(site.requests("/beat").len(), beats, "a closed page does nothing any more");
        host.sign_in(SECOND, "anna");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
    }

    fn fifty_rounds(desk: &Desk) {
        let site = Site::start(|_| filled(GREEN));
        let host = Host::new(desk, "rounds", Some(&site));
        host.sign_in(FIRST, "anna");
        let (mut processes, mut ports) = (BTreeSet::new(), Vec::new());
        // The first of each kind starts what the system keeps for all: the graphics process and its files.
        let mut files = 0;
        for round in 0..54 {
            let shown = match round % 3 {
                0 => host.open_wallet(FIRST, "anna", &site.url("/wallet")),
                1 => host.open_preview(&format!("{}{round}", filled(BLUE))),
                _ => {
                    let dialer = Dialer { port: site.port, asked: Arc::default() };
                    let shown = host.open_app(app(&format!("view-{round}"), &filled(ORANGE), dialer));
                    ports.push(port_of(&host, shown));
                    shown
                }
            };
            host.show(shown);
            host.heard.is_loaded(shown, 1);
            processes.extend(host.container.process());
            host.carrier.close(shown).unwrap();
            if round == 3 {
                host.is_closed(&processes);
                files = open_files();
            }
        }
        assert!(processes.len() > 3, "every page had a process: {processes:?}");
        host.is_closed(&processes);
        assert!(ports.iter().all(|port| TcpStream::connect(("127.0.0.1", *port)).is_err()), "every proxy ended");
        until(|| open_files() <= files + 4)
            .unwrap_or_else(|| panic!("{} files and sockets are open, and {files} were", open_files()));
        host.sign_in(SECOND, "anna");
        assert_eq!(host.carrier.wipe_ended_wallets().failures, Vec::new());
        assert_eq!(storages(&desk.home), Vec::<PathBuf>::new());
    }

    /// The files and sockets this process has open.
    fn open_files() -> usize {
        fs::read_dir("/dev/fd").unwrap().count()
    }
}
