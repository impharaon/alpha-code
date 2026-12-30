//! Scenario (§6.10, INT-codepuppy-native-upgrade): what an answer draws, from the page a user has, in real windows of
//! the Production desktop over an engine that speaks its own HTTP protocol. The numbers of a chart and a table are in
//! the file the user names. A formula and a diagram are drawn where their source stood, without anybody touching the
//! window. A drawing is made larger, copied as it was written, and opened by itself. A picture is loaded from where the
//! answer says it is, moves if it is one that does, and is copied and saved from the menu on it, or copied from the
//! preview of its file. A time leads to the recording in the preview.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{PreviewResourceRef, SessionId, WindowId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::application::PreviewViewsPort;
use codepuppy_desktop::{DesktopHost, HostError, Surface, WindowShell};
use codepuppy_platform::web_surface::ViewContainer;
use codepuppy_platform::{
    DrawingDesk, DrawingPagePort, PictureFilePort, PreviewDocumentSource, WebSurfaceError, WebSurfaceHandle,
};
use codepuppy_preview::{
    Drawing, DrawingFailure, DrawingKind, Drawn, MediaFormat, NativeTarget, PageFormat, Picture, PreviewStatus,
    Snapshot, decode_icon,
};
use codepuppy_ui::host::{ElementInfo, Env, Runtime};
use codepuppy_ui::system::png_of;
use codepuppy_ui::{Command, Message};
use entrypoints::*;
use feature_workspace::{FeatureAction as WorkspaceAction, MARKDOWN_KEY, PREVIEW_SURFACE_KEY};
use support::*;

const CHART: &str = r#"{"type":"bar","title":"Takings 2026/27","labels":["January","February"],"series":[{"name":"Shop","values":[1200,-400.5]},{"name":"Web","values":[80,90]}]}"#;
/// Its numbers as a file.
const TAKINGS: &str = "\u{feff}Item,Shop,Web\r\nJanuary,1200,80\r\nFebruary,-400.5,90";
const TABLE: &str = r#"{"columns":[{"key":"name","label":"Name"},{"key":"price","label":"Price"}],"rows":[{"name":"Pear","price":3},{"name":"Fig","price":12.5}]}"#;
const DIAGRAM: &str = "flowchart TD\n  A --> B";

fn window(host: &DesktopHost, is_dark: bool) -> Runtime<WindowShell> {
    opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(is_dark, 2.0)))
}

/// Has the assistant answer the user of `rt` with `words`. Returns the chat.
fn answered(world: &World, rt: &mut Runtime<WindowShell>, words: &str) -> String {
    ready_to_chat(world, rt, "acct_a");
    let session = send(world, rt, "show me");
    world.engine.say(&session, words);
    world.engine.end_turn(&session);
    until(rt, "the answer", |rt| node(rt, "conversation/stop").is_none() && block(rt, 0, "").is_some());
    session
}

/// What is keyed `part` in the block `index` of the answer on the page.
fn block(rt: &Runtime<WindowShell>, index: usize, part: &str) -> Option<ElementInfo> {
    let end = format!(":body:block{index}{part}");
    let is_it = |key: &String| key.starts_with("conversation/item-") && key.ends_with(&end);
    rt.elements().into_iter().find(|info| info.key.as_ref().is_some_and(is_it))
}

fn press_in(rt: &mut Runtime<WindowShell>, index: usize, part: &str) {
    let key = block(rt, index, part).and_then(|info| info.key).unwrap_or_else(|| panic!("no {part}: {:?}", drawn(rt)));
    press(rt, &key);
    refresh(rt);
}

/// What the page put on the clipboard.
fn copied(rt: &mut Runtime<WindowShell>) -> String {
    let asked = rt.take_copy_request().expect("something is copied");
    let words = asked.content().text().to_owned();
    assert!(rt.complete_copy(asked.id().unwrap(), Ok(())));
    refresh(rt);
    words
}

/// The user says that the file goes to `place`, or closes the dialog.
fn save_to(rt: &mut Runtime<WindowShell>, place: Option<&Path>) {
    rt.resolve_file_dialog(place.map(Path::to_owned)).expect("the user is asked where it goes");
    refresh(rt);
}

fn error(rt: &Runtime<WindowShell>) -> Option<HostError> {
    host_of(rt).job_error(id_of(rt))
}

fn is_there(rt: &mut Runtime<WindowShell>, place: &Path) -> String {
    until(rt, "the file", |_| place.exists());
    assert_eq!(error(rt), None);
    fs::read_to_string(place).unwrap()
}

#[test]
fn the_numbers_of_a_chart_and_a_table_are_in_the_file_the_user_names() {
    let world = World::new("answers-numbers");
    let host = world.start();
    let mut rt = window(&host, false);
    answered(&world, &mut rt, &format!("```chart\n{CHART}\n```\n\n```datatable\n{TABLE}\n```"));
    let place = |name: &str| world.folder.path.join(name);

    // Closing the dialog saves nothing, and a place that takes nothing is said.
    press_in(&mut rt, 0, ":save");
    let (_, options) = rt.file_dialog().expect("the user says where it goes");
    assert_eq!(options.file_name.as_deref(), Some("Takings 2026_27.csv"));
    save_to(&mut rt, None);
    assert!(rt.file_dialog().is_none() && error(&rt).is_none());
    press_in(&mut rt, 0, ":save");
    save_to(&mut rt, Some(&place("no such folder").join("takings.csv")));
    let refused = HostError::OperationRefused(Message::AnswerTableNotSaved);
    until(&mut rt, "the refusal", |rt| error(rt) == Some(refused.clone()));

    press_in(&mut rt, 0, ":save");
    save_to(&mut rt, Some(&place("takings.csv")));
    assert_eq!(is_there(&mut rt, &place("takings.csv")), TAKINGS);

    // A table goes with its rows as the user has them, from the answer and when it is open by itself.
    let as_written = "\u{feff}Name,Price\r\nPear,3\r\nFig,12.5";
    press_in(&mut rt, 1, ":export");
    assert_eq!(rt.file_dialog().unwrap().1.file_name.as_deref(), Some("Table.csv"));
    save_to(&mut rt, Some(&place("as-written.csv")));
    assert_eq!(is_there(&mut rt, &place("as-written.csv")), as_written);
    press_in(&mut rt, 1, ":head0");
    press_in(&mut rt, 1, ":export");
    save_to(&mut rt, Some(&place("sorted.csv")));
    assert_eq!(is_there(&mut rt, &place("sorted.csv")), "\u{feff}Name,Price\r\nFig,12.5\r\nPear,3");
    press_in(&mut rt, 1, ":open");
    let export = format!("{MARKDOWN_KEY}:block0:export");
    until(&mut rt, "the table by itself", |rt| element(rt, &export).is_some());
    press(&mut rt, &export);
    refresh(&mut rt);
    save_to(&mut rt, Some(&place("by-itself.csv")));
    assert_eq!(is_there(&mut rt, &place("by-itself.csv")), as_written);
    world.nothing_left_this_computer();
}

#[test]
fn a_chart_is_made_larger_copied_as_it_was_written_and_opened_by_itself() {
    let world = World::new("answers-buttons");
    let host = world.start();
    let mut rt = window(&host, false);
    answered(&world, &mut rt, &format!("```chart\n{CHART}\n```"));
    let wide = |rt: &Runtime<WindowShell>| block(rt, 0, ":at0").unwrap().rect[2];
    let before = wide(&rt);
    press_in(&mut rt, 0, ":larger");
    assert!(wide(&rt) > 1.2 * before, "{} of {before}", wide(&rt));
    press_in(&mut rt, 0, ":actual");
    assert!((wide(&rt) - before).abs() < 1.0, "{} of {before}", wide(&rt));
    press_in(&mut rt, 0, ":smaller");
    assert!(wide(&rt) < 0.8 * before, "{} of {before}", wide(&rt));
    press_in(&mut rt, 0, ":copy");
    assert_eq!(copied(&mut rt), CHART);

    // By itself it has the same buttons, but the one that led there.
    press_in(&mut rt, 0, ":open");
    let own = |part: &str| format!("{MARKDOWN_KEY}:block0:{part}");
    until(&mut rt, "the chart by itself", |rt| element(rt, &own("at0")).is_some());
    let before = element(&rt, &own("at0")).unwrap().rect[2];
    press(&mut rt, &own("larger"));
    assert!(element(&rt, &own("at0")).unwrap().rect[2] > 1.2 * before);
    press(&mut rt, &own("copy"));
    assert_eq!(copied(&mut rt), CHART);
    assert!(element(&rt, &own("open")).is_none());
    press(&mut rt, &own("save"));
    refresh(&mut rt);
    let place = world.folder.path.join("by itself.csv");
    save_to(&mut rt, Some(&place));
    assert_eq!(is_there(&mut rt, &place), TAKINGS);
}

/// Stands in for the page that draws: whatever it is given is a picture, once the test lets it, but for a source
/// with a mistake.
#[derive(Default)]
struct Drawer {
    /// The test has it as long as nothing is to be drawn.
    gate: Mutex<()>,
    asked: Mutex<Vec<Drawing>>,
}

impl DrawingPagePort for Drawer {
    fn open_page(&self) -> Option<WebSurfaceHandle> {
        Some(WebSurfaceHandle(1))
    }

    fn draw_in_page(&self, _: WebSurfaceHandle, drawing: &Drawing, _: Duration) -> Result<Drawn, DrawingFailure> {
        drop(self.gate.lock().unwrap());
        self.asked.lock().unwrap().push(drawing.clone());
        if drawing.source.contains("\\nosuch") {
            let said = "KaTeX parse error: Undefined control sequence: \\nosuch";
            return Err(DrawingFailure::Refused(said.to_owned()));
        }
        let [width, height] = if drawing.kind == DrawingKind::Diagram { [300.0, 150.0] } else { [60.0, 50.0] };
        let picture = Some(Picture { width: 1, height: 1, rgba: Arc::new([200, 0, 0, 255]) });
        Ok(Drawn { width, height, ascent: 40.0, margin: 4.0, picture, film: None })
    }

    fn close_page(&self, _: WebSurfaceHandle) {}
}

impl Drawer {
    /// The looks a diagram was asked for in: whether it is for a dark window, and how many pixels a point has.
    fn diagrams(&self) -> Vec<(bool, u16)> {
        let asked = self.asked.lock().unwrap();
        let diagrams = asked.iter().filter(|drawing| drawing.kind == DrawingKind::Diagram);
        diagrams.map(|drawing| (drawing.is_dark, drawing.scale)).collect()
    }
}

/// How large the diagram on the page is, if one is drawn.
fn diagram(rt: &Runtime<WindowShell>) -> Option<[f32; 2]> {
    let is_it = |info: &ElementInfo| info.role == "img" && info.label.as_deref() == Some("Diagram");
    rt.elements().into_iter().find(is_it).map(|info| [info.rect[2], info.rect[3]])
}

/// Lets the window go on as it does when nobody touches it, until `done`.
#[track_caller]
fn by_itself(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(rt) {
        assert!(Instant::now() < deadline, "{what} did not happen: {:?}", drawn(rt));
        rt.frame(1.0 / 60.0);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn formulas_and_a_diagram_are_drawn_where_their_source_stood_without_a_touch() {
    let world = World::new("answers-drawn");
    let drawer = Arc::<Drawer>::default();
    let mut composed = world.compose();
    let desk = DrawingDesk::new(Some(drawer.clone()), None);
    composed.environment.drawings = Some(desk.clone());
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, false);
    let held = drawer.gate.lock().unwrap();
    let words = format!("Energy is $E = mc^2$.\n\n```mermaid\n{DIAGRAM}\n```\n\n```math\n\\nosuch{{x}}\n```");
    let session = answered(&world, &mut rt, &words);

    // The answer waits for no drawing.
    let source = "Energy is $E = mc^2$.";
    let line = |rt: &Runtime<WindowShell>| block(rt, 0, "").unwrap();
    let before = line(&rt);
    assert_eq!(before.text.as_deref(), Some(source));
    assert!(says_of(&rt, "A --> B").is_some() && diagram(&rt).is_none(), "{:?}", drawn(&rt));
    // Every window on the screen looks through the windows there are now and then. That ends none of them.
    drop(host.open_windows());
    drop(held);
    by_itself(&mut rt, "the drawings", |rt| {
        diagram(rt).is_some() && line(rt).rect[3] > before.rect[3] + 10.0 && says_of(rt, "cannot be set").is_some()
    });
    assert_eq!(diagram(&rt), Some([308.0, 158.0]));
    assert_eq!(says_of(&rt, "A --> B"), None);
    assert_eq!(line(&rt).text.as_deref(), Some(source), "the source is what is read and copied");
    let why = "The formula cannot be set: Undefined control sequence: \\nosuch";
    assert_eq!(says_of(&rt, "cannot be set").as_deref(), Some(why));
    assert!(says_of(&rt, "\\nosuch{x}").is_some(), "one with a mistake is still there as it was written");

    // Made larger it is drawn anew, as sharp as it was.
    press_in(&mut rt, 1, ":larger");
    assert_eq!(diagram(&rt), Some([385.0, 197.5]));
    by_itself(&mut rt, "the larger one", |_| drawer.diagrams().contains(&(false, 250)));
    press_in(&mut rt, 1, ":copy");
    assert_eq!(copied(&mut rt), DIAGRAM);

    // A dark window beside it has the diagram in its own colours.
    let mut dark = window(&host, true);
    host.open_chat_session(id_of(&dark), Some(SessionId::new(&session).unwrap())).unwrap();
    refresh(&mut dark);
    by_itself(&mut dark, "the diagram in the dark", |rt| diagram(rt).is_some());
    assert_eq!(drawer.diagrams(), [(false, 200), (false, 250), (true, 200)], "each look is drawn once");

    // By itself it is drawn too.
    press_in(&mut rt, 1, ":open");
    let own = format!("{MARKDOWN_KEY}:block0:copy");
    until(&mut rt, "the diagram by itself", |rt| element(rt, &own).is_some());
    press(&mut rt, &own);
    assert_eq!(copied(&mut rt), DIAGRAM);
    assert_eq!(error(&rt), None);

    // A window that is closed waits for nothing any more.
    let closed = id_of(&dark);
    assert!(desk.news(closed, "") > 0);
    host.close_window(closed);
    assert_eq!(desk.news(closed, ""), 0);
    drop(dark);
    world.nothing_left_this_computer();
}

/// A drawing has the pixels its place has on the screen, however large the user has everything: none of them is made up,
/// and none is drawn for nothing.
#[test]
fn a_drawing_has_the_pixels_of_its_place_at_every_size_of_the_page() {
    let world = World::new("answers-zoomed");
    let drawer = Arc::<Drawer>::default();
    let mut composed = world.compose();
    composed.environment.drawings = Some(DrawingDesk::new(Some(drawer.clone()), None));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, false);
    answered(&world, &mut rt, &format!("```mermaid\n{DIAGRAM}\n```"));
    by_itself(&mut rt, "the diagram", |rt| diagram(rt).is_some());

    // A point has two pixels here. One step makes it 80 % as large, and four steps make that 160 %.
    let mut asked = vec![(false, 200)];
    for (command, steps, pixels) in [(Command::ZoomOut, 1, 160), (Command::ZoomIn, 4, 320)] {
        let before = drawer.diagrams().len();
        for _ in 0..steps {
            host.run_command(id_of(&rt), command).unwrap();
        }
        by_itself(&mut rt, "the diagram in its new size", |_| drawer.diagrams().len() > before);
        // Whatever else is asked for is asked for by then.
        let moment = Instant::now() + Duration::from_millis(300);
        by_itself(&mut rt, "a moment", |_| Instant::now() > moment);
        asked.push((false, pixels));
        assert_eq!(drawer.diagrams(), asked, "{command:?}");
    }
}

/// Stands in for the views of the system: has laid out what it is to show at once, and notes from where it is played.
#[derive(Default)]
struct Player {
    laid_out: Mutex<Vec<(WindowId, Sha256Digest, bool)>>,
    shown: Mutex<Option<Sha256Digest>>,
    played: Mutex<Vec<u32>>,
}

impl PreviewViewsPort for Player {
    fn serve_documents(&self, _: Arc<dyn PreviewDocumentSource>) {}

    fn laid_out_formats(&self) -> Vec<PageFormat> {
        MediaFormat::ALL.map(PageFormat::Media).to_vec()
    }

    fn layouts_ended(&self) -> Vec<(WindowId, Sha256Digest, bool)> {
        std::mem::take(&mut *self.laid_out.lock().unwrap())
    }

    fn follow_panes(&self, panes: &Snapshot) -> Vec<(WindowId, WebSurfaceError)> {
        let wanted = panes.panes.iter().find_map(|pane| match &pane.native.placement.as_ref()?.target {
            NativeTarget::Document { digest, .. } => Some((pane.window, *digest)),
            NativeTarget::McpApp { .. } => None,
        });
        let mut shown = self.shown.lock().unwrap();
        if *shown != wanted.map(|(_, digest)| digest) {
            *shown = wanted.map(|(_, digest)| digest);
            self.laid_out.lock().unwrap().extend(wanted.map(|(window, digest)| (window, digest, true)));
        }
        Vec::new()
    }

    fn draw_in(&self, _: WindowId, _: &dyn ViewContainer) {}

    fn play_from(&self, _: WindowId, seconds: u32) {
        assert!(self.shown.lock().unwrap().is_some(), "there is no view");
        self.played.lock().unwrap().push(seconds);
    }
}

/// A time is a word until there is a recording. A press on it goes to the recording, wherever the rail is.
#[test]
fn a_time_in_an_answer_plays_the_recording_in_the_preview_from_there() {
    let world = World::new("answers-times");
    fs::write(world.folder.path.join("call.wav"), b"RIFF\x24\0\0\0WAVEfmt ").unwrap();
    let player = Arc::<Player>::default();
    let mut composed = world.compose();
    composed.environment.preview_views = Some(player.clone());
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, false);
    answered(&world, &mut rt, "The price comes at [12:30], the end at [1:02:03].");
    let time = |rt: &Runtime<WindowShell>, label: &str| {
        let is_it = |info: &ElementInfo| info.role == "link" && info.label.as_deref() == Some(label);
        rt.elements().into_iter().find(is_it).and_then(|info| info.key)
    };
    assert_eq!(time(&rt, "Jump to 12:30"), None);

    let page = |rt: &Runtime<WindowShell>| element(rt, PREVIEW_SURFACE_KEY).is_some();
    host.workspace_action(id_of(&rt), WorkspaceAction::OpenFile { path: String::from("call.wav") }).unwrap();
    until(&mut rt, "the times", |rt| time(rt, "Jump to 1:02:03").is_some());
    let pressed = |rt: &mut Runtime<WindowShell>, label: &str, played: &[u32]| {
        press(rt, &time(rt, label).unwrap());
        until(rt, label, |_| *player.played.lock().unwrap() == *played);
        assert!(page(rt), "{label}: {:?}", drawn(rt));
    };
    pressed(&mut rt, "Jump to 12:30", &[750]);
    pressed(&mut rt, "Jump to 1:02:03", &[750, 3723]);
    // A recording is over when its page is left. A press goes back to it from the files, and with the rail closed.
    for (away, played) in [("workspace/tab-files", vec![750, 3723, 750]), ("nav/workspace", vec![750, 3723, 750, 750])]
    {
        press(&mut rt, away);
        until(&mut rt, away, |rt| !page(rt) && player.shown.lock().unwrap().is_none());
        pressed(&mut rt, "Jump to 12:30", &played);
    }
    host.workspace_action(id_of(&rt), WorkspaceAction::ClosePreview).unwrap();
    until(&mut rt, "words again", |rt| time(rt, "Jump to 12:30").is_none());
    assert_eq!(error(&rt), None);
    world.nothing_left_this_computer();
}

/// What stands on the page for the picture with these words.
fn picture(rt: &Runtime<WindowShell>, words: &str) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|info| info.role == "img" && info.label.as_deref() == Some(words))
}

/// Picks `entry` from the menu of a right click on the picture with these words. Returns what saving and copying it is
/// called there.
fn picks(rt: &mut Runtime<WindowShell>, words: &str, entry: &str) -> [Option<String>; 2] {
    let [left, top, width, height] = picture(rt, words).expect("the picture").rect;
    let (x, y) = (left + width / 2.0, top + height / 2.0);
    rt.pointer_move(x, y);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    refresh(rt);
    let menu = rt.popup_menu().expect("a menu");
    let titles = ["save", "copy"].map(|entry| menu.find(entry).map(|item| item.title().to_owned()));
    rt.resolve_popup(Some(entry)).expect("the entry");
    refresh(rt);
    titles
}

/// The pictures come over the network of the Production assembly, from a server on this computer.
#[test]
fn a_picture_is_shown_copied_and_saved_as_it_came_and_one_that_does_not_come_says_so() {
    const PLACE: &str = "https://codepuppy.cn/catalog/pictures";
    let world = World::new("answers-pictures");
    let file = include_bytes!("../../crates/codepuppy-preview/samples/pillow-rgb.png");
    world.platform.state().catalog.insert("pictures/a%20cat.png".to_owned(), file.to_vec());
    let host = world.start();
    let mut rt = window(&host, false);
    let words = format!(
        "Look:\n\n![A cat]({PLACE}/a%20cat.png)\n\n![Gone]({PLACE}/gone.png) ![Plain](http://plain.example.com/a.png)"
    );
    answered(&world, &mut rt, &words);
    by_itself(&mut rt, "the picture", |rt| picture(rt, "A cat").is_some());
    assert_eq!(picture(&rt, "A cat").unwrap().rect[2..], [40.0, 24.0], "a point for each pixel");
    by_itself(&mut rt, "the words of the others", |rt| {
        ["Gone", "Plain"].iter().all(|words| picture(rt, words).is_some())
    });

    // Its file goes where the user says, letter for letter, and is called as it is there.
    let [save, copy] = ["Save Image As…", "Copy Image"].map(|title| Some(title.to_owned()));
    assert_eq!(picks(&mut rt, "A cat", "save"), [save.clone(), copy]);
    assert_eq!(rt.file_dialog().unwrap().1.file_name.as_deref(), Some("a cat.png"));
    save_to(&mut rt, None);
    assert!(rt.file_dialog().is_none() && error(&rt).is_none());
    picks(&mut rt, "A cat", "save");
    save_to(&mut rt, Some(&world.folder.path.join("no such folder/cat.png")));
    let refused = |message: Message| Some(HostError::OperationRefused(message));
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::AnswerPictureNotSaved));
    let kept = world.folder.path.join("cat.png");
    picks(&mut rt, "A cat", "save");
    save_to(&mut rt, Some(&kept));
    until(&mut rt, "the file", |_| fs::read(&kept).is_ok_and(|there| there == file));
    assert_eq!(error(&rt), None);

    // The picture itself is on the clipboard, whatever its file is.
    picks(&mut rt, "A cat", "copy");
    let mut asked = rt.take_copy_request().expect("something is copied");
    asked.encode_image().unwrap();
    assert_eq!(asked.content().image().expect("a picture").size(), (40, 24));

    // One that did not come is asked for once more when it is saved. Nobody is asked where nothing goes.
    assert_eq!(picks(&mut rt, "Gone", "save"), [save, None]);
    until(&mut rt, "the refusal", |rt| error(rt) == refused(Message::AnswerPictureNotLoaded));
    assert!(rt.file_dialog().is_none());

    // Nobody learns who looks at it.
    let asked = world.platform.state().asked.clone();
    let asked: Vec<_> = asked.iter().filter(|(line, _)| line.contains("/pictures/")).collect();
    let cat = (String::from("GET /catalog/pictures/a%20cat.png"), None);
    assert_eq!(asked.iter().filter(|asked| ***asked == cat).count(), 1, "{asked:?}");
    assert!(asked.iter().all(|(_, whose)| whose.is_none()), "{asked:?}");
    // What is not read in secret is not asked for at all.
    world.nothing_left_this_computer();
}

/// A GIF of 40 by 24 pixels, of which the first is red, green and blue, a tenth of a second each, over and over.
#[cfg(target_os = "macos")]
fn moving() -> Vec<u8> {
    let mut file = b"GIF89a\x28\0\x18\0\x91\0\0".to_vec();
    file.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]);
    file.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    for colour in 0..3 {
        file.extend(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
        file.extend([0x44 | colour << 3, 1, 0]);
    }
    file.push(0x3b);
    file
}

/// A photo in AVIF, which the system makes of one in PNG. That one has 40 by 24 pixels.
#[cfg(target_os = "macos")]
fn photo(folder: &Path) -> Vec<u8> {
    let [from, to] = ["made.png", "made.avif"].map(|name| folder.join(name));
    fs::write(&from, include_bytes!("../../crates/codepuppy-preview/samples/pillow-rgb.png")).unwrap();
    let mut sips = std::process::Command::new("/usr/bin/sips");
    let made = sips.args(["-s", "format", "avif"]).arg(from).arg("--out").arg(&to).output().unwrap();
    assert!(made.status.success(), "{made:?}");
    fs::read(to).unwrap()
}

/// The first colour of each picture in the window as it is painted now.
#[cfg(target_os = "macos")]
fn corners(rt: &Runtime<WindowShell>) -> Vec<[u8; 3]> {
    let pages = &rt.core().images.pages;
    let painted = rt.instances().iter().filter(|instance| format!("{:?}", instance.kind()) == "Some(Image)");
    let first = painted.map(|instance| {
        let page = &pages[instance.params[0] as usize];
        let at = (instance.uv[1] as u32 * page.width + instance.uv[0] as u32) as usize * 4;
        [0, 1, 2].map(|channel| page.data()[at + channel])
    });
    first.collect()
}

/// As in the released client a picture that moves does so, and a drawing and a photo in AVIF are seen: the system makes
/// pixels of these two. Each is copied as a picture and saved as the file it is.
#[cfg(target_os = "macos")]
#[test]
fn a_picture_that_moves_a_drawing_and_a_photo_in_avif_are_shown_copied_and_saved() {
    const PLACE: &str = "https://codepuppy.cn/catalog/pictures";
    const DRAWING: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='40' height='30'>\
        <rect width='40' height='30' fill='navy'/></svg>";
    let world = World::new("answers-pictures-kinds");
    // The words, the file, the points it takes on the page, and the pixels that are copied.
    let pictures = [
        ("Moving", "moving.gif", moving(), [40.0, 24.0], (40, 24)),
        ("Drawing", "drawing.svg", DRAWING.to_vec(), [40.0, 30.0], (80, 60)),
        ("Photo", "photo.avif", photo(&world.folder.path), [40.0, 24.0], (40, 24)),
    ];
    for (_, name, file, ..) in &pictures {
        world.platform.state().catalog.insert(format!("pictures/{name}"), file.clone());
    }
    let host = world.start();
    let mut rt = window(&host, false);
    let answer = pictures.each_ref().map(|(words, name, ..)| format!("![{words}]({PLACE}/{name})")).join("\n\n");
    answered(&world, &mut rt, &answer);
    for (words, _, _, size, _) in &pictures {
        by_itself(&mut rt, words, |rt| picture(rt, words).is_some_and(|shown| shown.rect[2..] == *size));
    }
    for colour in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 0, 0]] {
        by_itself(&mut rt, "the next picture", |rt| corners(rt).contains(&colour));
    }
    // It holds still as long as nobody sees the window.
    rt.set_live_visible(false);
    assert!(rt.animated_images_paused());
    rt.set_live_visible(true);
    assert!(!rt.animated_images_paused());

    for (words, name, file, _, pixels) in &pictures {
        let titles = picks(&mut rt, words, "copy");
        assert!(titles.iter().all(Option::is_some), "{words}: {titles:?}");
        let mut asked = rt.take_copy_request().expect("something is copied");
        asked.encode_image().unwrap();
        assert_eq!(asked.content().image().expect("a picture").size(), *pixels, "{words}");
        picks(&mut rt, words, "save");
        until(&mut rt, "the question where it goes", |rt| rt.file_dialog().is_some());
        assert_eq!(rt.file_dialog().unwrap().1.file_name.as_deref(), Some(*name));
        let place = world.folder.path.join(name);
        save_to(&mut rt, Some(&place));
        until(&mut rt, "the file", |_| fs::read(&place).is_ok_and(|there| there == *file));
        assert_eq!(error(&rt), None);
    }
    world.nothing_left_this_computer();
}

/// As in the released client the menu of the preview copies any picture. These three are in the view of the system, which
/// hands out no pixels: what is copied is made of the file, and of one that moves it is the first picture.
#[cfg(target_os = "macos")]
#[test]
fn a_picture_that_moves_a_drawing_and_a_photo_in_avif_are_copied_from_their_preview() {
    const DRAWING: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='40' height='30'>\
        <rect width='40' height='30' fill='rgb(40,80,200)'/></svg>";
    let world = World::new("answers-preview-pictures");
    // The file, the pixels that are copied, and the first of them where it is known to the letter.
    let pictures = [
        ("moving.gif", moving(), (40, 24), Some([255, 0, 0, 255])),
        ("drawing.svg", DRAWING.to_vec(), (80, 60), Some([40, 80, 200, 255])),
        ("photo.avif", photo(&world.folder.path), (40, 24), None),
    ];
    for (name, file, ..) in &pictures {
        fs::write(world.folder.path.join(name), file).unwrap();
    }
    let mut composed = world.compose();
    composed.environment.preview_views = Some(Arc::<Player>::default());
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = opened(host.open_window(Surface::Workspace).headless(VIEWPORT, Env::new(false, 2.0)));
    for (name, _, size, first) in &pictures {
        host.workspace_action(id_of(&rt), WorkspaceAction::OpenFile { path: String::from(*name) }).unwrap();
        let is_seen = |rt: &Runtime<WindowShell>| {
            let Some(pane) = host_of(rt).preview_pane(id_of(rt)) else { return false };
            let of = pane.current().map(|entry| &entry.resource);
            let is_it =
                matches!(of, Some(PreviewResourceRef::WorkspaceFile { relative_path, .. }) if relative_path == name);
            is_it && matches!(pane.status, PreviewStatus::Ready(_)) && pane.laying_out.is_none()
        };
        until(&mut rt, name, is_seen);
        rail::of_file(&mut rt, Message::WorkspaceImageCopy);
        let since = Instant::now();
        let asked = loop {
            refresh(&mut rt);
            if let Some(asked) = rt.take_copy_request() {
                break asked;
            }
            assert!(since.elapsed() < Duration::from_secs(20), "{name}: {:?} {:?}", error(&rt), drawn(&rt));
            thread::sleep(Duration::from_millis(5));
        };
        assert!(rt.complete_copy(asked.id().unwrap(), Ok(())));
        let copied = decode_icon(asked.content().image().expect("a picture").png()).expect("a whole one");
        assert_eq!((copied.width, copied.height), *size, "{name}");
        let is_it = |wanted: &[u8; 4]| copied.rgba.iter().zip(wanted).all(|(is, wanted)| is.abs_diff(*wanted) < 8);
        assert!(first.as_ref().is_none_or(is_it), "{name}: {:?}", &copied.rgba[..4]);
        assert_eq!(error(&rt), None);
    }
    world.nothing_left_this_computer();
}

/// What stands at the addresses of pictures.
#[derive(Default)]
struct Addresses(Mutex<BTreeMap<String, Vec<u8>>>);

impl PictureFilePort for Addresses {
    fn picture_file(&self, address: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(address).cloned()
    }
}

/// The user saves what they see. There is no room for the files of all pictures on the screen, and by the time they save
/// one another picture stands at its address.
#[test]
fn a_picture_is_saved_as_it_is_shown_whatever_stands_at_its_address_by_then() {
    const RED: [u8; 4] = [200, 40, 60, 255];
    const BLUE: [u8; 4] = [40, 60, 200, 255];
    let file = |colour: [u8; 4]| png_of(40, 24, &colour.repeat(40 * 24)).unwrap();
    // Together they are more than the files that are kept.
    let large = |colour| [file(colour), vec![0; 33 * 1024 * 1024]].concat();
    let world = World::new("answers-pictures-renewed");
    let at = |name: &str| format!("https://pictures.example.com/{name}.jpg");
    let web = Arc::<Addresses>::default();
    web.0.lock().unwrap().extend([(at("one"), large(RED)), (at("two"), large(BLUE))]);
    let mut composed = world.compose();
    composed.environment.drawings = Some(DrawingDesk::new(None, Some(web.clone())));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, false);
    answered(&world, &mut rt, &format!("![One]({})\n\n![Two]({})", at("one"), at("two")));
    by_itself(&mut rt, "both pictures", |rt| {
        ["One", "Two"].iter().all(|words| picture(rt, words).is_some_and(|shown| shown.rect[2..] == [40.0, 24.0]))
    });

    let other = file([0, 0, 0, 255]);
    web.0.lock().unwrap().extend([(at("one"), other.clone()), (at("two"), other)]);
    let mut saved = Vec::new();
    for words in ["One", "Two"] {
        picks(&mut rt, words, "save");
        until(&mut rt, "the question where it goes", |rt| rt.file_dialog().is_some());
        let name = rt.file_dialog().unwrap().1.file_name.clone().unwrap();
        let place = world.folder.path.join(words);
        save_to(&mut rt, Some(&place));
        until(&mut rt, "the file", |_| place.exists());
        let there = decode_icon(&fs::read(&place).unwrap()).expect("a whole picture");
        saved.push((name, there.width, <[u8; 4]>::try_from(&there.rgba[..4]).unwrap()));
    }
    assert_eq!(saved, [(String::from("one.png"), 40, RED), (String::from("two.png"), 40, BLUE)]);
    assert_eq!(error(&rt), None);
    world.nothing_left_this_computer();
}

/// The words on the page that hold `part`.
fn says_of(rt: &Runtime<WindowShell>, part: &str) -> Option<String> {
    rt.elements().into_iter().filter_map(|info| info.text).find(|words| words.contains(part))
}
