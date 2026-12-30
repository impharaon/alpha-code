//! What a press does about the start of a connector that stopped, which the user wrote into the configuration themselves:
//! on its row and in the list of the problems. Whoever tells of the starts is the [`Launcher`] of these cases, and the
//! engine the assistant is asked through keeps what it was sent.

use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{PromptAdmission, PromptPartSnapshotV1, PromptSubmissionSnapshot};
use codepuppy_extensions::start::{Diagnosis, Fetched, Obstacle};
use codepuppy_models::{
    AccountFacts, CatalogError, CatalogFacts, CatalogModel, EngineModelsSnapshot, ModelCatalog, RegistrationSource,
};
use codepuppy_session::{PromptReconcilePort, PromptTransportPort, ReconcileOutcome};
use codepuppy_ui::components::fold_key;
use feature_conversation::COMPOSER;

use super::*;
use crate::bindings::models as models_binding;
use crate::bindings::sidebar::{NEW_CHAT_KEY, chat_key, project_part_key};

const FOLDER: &str = "/tmp/cp-hub-project";

/// One connector of the user's own, which works in a folder of its own.
const SEARCH: &str = r#"{
  // what I search with
  "mcp": { "servers": { "search": { "type": "local", "command": ["uvx", "search-mcp"], "cwd": "/gone/notes" } } } }
"#;

fn row() -> String {
    written_key(&Written::Connector(String::from("search")))
}

fn help() -> String {
    format!("{}:help", row())
}

/// The connectors of `rt`, once an engine runs that has loaded the one of the user.
fn on_its_page(desk: &Desk, rt: &mut Runtime<WindowShell>) {
    if desk.launcher.present().is_none() {
        desk.launcher.is_replaced();
    }
    host(rt).set_surface(rt.state.window(), Surface::Customization);
    settle(rt);
    press(rt, "app/customize-connectors");
}

/// The engine tells that the start `attempt` in [`FOLDER`] is in `state`, which the page hears of with its next turn.
fn tells(desk: &Desk, rt: &mut Runtime<WindowShell>, attempt: &str, state: StartState) -> StartId {
    let of = desk.launcher.tells(FOLDER, "search", attempt, state);
    settle(rt);
    settle(rt);
    of
}

fn stopped(at: Obstacle) -> StartState {
    StartState::Stopped(at)
}

/// The line of the row and the word on its button. There is no mark beside its name, as the line says how it is.
fn shows(rt: &Runtime<WindowShell>) -> (Option<String>, Option<String>) {
    let (line, mark) = card_says(rt, &row()).expect("it is listed");
    assert_eq!(mark, None, "beside {line:?}");
    (line, page(rt).component::<Button>(&help()).map(|button| told(&button.label)))
}

fn is_so(line: &str, button: Option<Message>) -> (Option<String>, Option<String>) {
    (Some(line.to_owned()), button.and_then(says))
}

/// Presses the button of the start `of` in the list of the problems, which the title bar opens.
fn solves(rt: &mut Runtime<WindowShell>, of: &StartId) {
    let solve = format!("app/problems-list/app/connector/{}/{}-solve", of.connector, of.attempt);
    if rt.find(&solve).is_none() {
        press(rt, PROBLEMS_KEY);
    }
    press(rt, &solve);
}

/// Answers the system's window for a folder. The page hears of it with the next frame.
fn answer(rt: &mut Runtime<WindowShell>, folder: Option<&str>) {
    rt.resolve_file_dialog(folder.map(PathBuf::from)).unwrap();
    settle(rt);
    settle(rt);
}

fn asked_again(desk: &Desk) -> Vec<(String, String)> {
    std::mem::take(&mut desk.launcher.again.lock().unwrap())
}

fn in_folder(folder: &str) -> Vec<(String, String)> {
    vec![(String::from("search"), folder.to_owned())]
}

/// The row follows the start as far as the engine tells of it. One that stopped has a button, and two presses on it are
/// one start more: the second finds that another one has taken the place of what it was pressed for.
#[test]
fn a_start_that_stopped_says_what_at_and_is_begun_again_once() {
    let desk = Desk::new("start-again");
    configures(&desk, SEARCH);
    let mut rt = desk.start();
    on_its_page(&desk, &mut rt);
    assert_eq!(shows(&rt), is_so(Message::CustomizationStatusEnabled.key(), None));

    tells(&desk, &mut rt, "one", StartState::Preparing(Some(Fetched::Bytes(1 << 20, None))));
    assert_eq!(shows(&rt), is_so("正在准备（首次需要下载运行环境） · 1 MB", None));
    tells(&desk, &mut rt, "one", stopped(Obstacle::NotDownloaded(String::from("connect ETIMEDOUT"))));
    assert_eq!(shows(&rt), is_so("下载没有完成，检查网络后重试", Some(Message::CommonRetry)));
    let details = format!("{}:details", row());
    assert!(!format!("{:?}", rt.elements()).contains("ETIMEDOUT"), "it is folded");
    press(&mut rt, &fold_key(&details));
    assert!(format!("{:?}", rt.elements()).contains("ETIMEDOUT"));

    let held = host(&rt).core.borrow_mut().hold_lane(LaneName::ExtensionIo);
    press_only(&mut rt, &help());
    press_only(&mut rt, &help());
    drop(held);
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!((error(&rt), asked_again(&desk)), (None, in_folder(FOLDER)));
    assert_eq!(shows(&rt), is_so("正在连接", None));
    tells(&desk, &mut rt, "again-1", StartState::Connected);
    assert_eq!(shows(&rt).1, None);
    assert!(rt.find(PROBLEMS_KEY).is_none());

    // The same from the list of the problems, which every page has. Where nobody can start it the window says so.
    let of = tells(&desk, &mut rt, "two", stopped(Obstacle::NotLetOut { host: String::from("pypi.org"), port: 443 }));
    host(&rt).set_surface(rt.state.window(), Surface::Conversation);
    settle(&mut rt);
    desk.launcher.forgot.store(true, Ordering::SeqCst);
    solves(&mut rt, &of);
    let refused = HostError::OperationRefused(Message::CustomizationConnectorFailed);
    assert_eq!((error(&rt), asked_again(&desk)), (Some(refused), vec![]));
    desk.launcher.forgot.store(false, Ordering::SeqCst);
    solves(&mut rt, &of);
    assert_eq!(asked_again(&desk), in_folder(FOLDER));
    assert!(rt.find(PROBLEMS_KEY).is_none(), "it is on its way");

    // Whoever is in another folder has nothing to do with it.
    desk.launcher.tells("/elsewhere", "search", "three", stopped(Obstacle::DockerStopped));
    settle(&mut rt);
    settle(&mut rt);
    assert!(rt.find(PROBLEMS_KEY).is_none());
}

/// The folder of a connector is in the configuration, so that is where another one goes, and nothing else in it changes.
/// The engine starts it with that. One that is there again under the same name, and a connector that names none, have to
/// be started for it.
#[test]
fn another_folder_is_chosen_for_a_connector_and_kept_where_the_user_wrote_it() {
    let desk = Desk::new("start-folder");
    configures(&desk, SEARCH);
    let mut rt = desk.start();
    on_its_page(&desk, &mut rt);
    tells(&desk, &mut rt, "one", stopped(Obstacle::FolderMissing));
    let gone = is_so("工作目录不存在", Some(Message::CustomizationStartFolder));
    assert_eq!(shows(&rt), gone);

    let chooses = |rt: &mut Runtime<WindowShell>, folder: Option<&str>| {
        press(rt, &help());
        settle(rt);
        let begins_in = rt.file_dialog().and_then(|(_, options)| options.directory.clone());
        assert_eq!(begins_in.as_deref(), Some(Path::new(FOLDER)));
        answer(rt, folder);
        assert_eq!(error(rt), None);
        (configured(&desk), asked_again(&desk))
    };
    assert_eq!(chooses(&mut rt, None), (SEARCH.to_owned(), vec![]), "nothing was chosen");
    let moved = SEARCH.replace("/gone/notes", "/work/notes");
    assert_eq!(chooses(&mut rt, Some("/work/notes")), (moved.clone(), vec![]), "the engine loads what is there now");
    tells(&desk, &mut rt, "two", stopped(Obstacle::FolderMissing));
    assert_eq!(chooses(&mut rt, Some("/work/notes")), (moved, in_folder(FOLDER)), "it was made again");

    let without = SEARCH.replace(", \"cwd\": \"/gone/notes\"", "");
    configures(&desk, &without);
    // The page is opened again, which reads what an editor wrote.
    in_chat(&mut rt);
    on_its_page(&desk, &mut rt);
    tells(&desk, &mut rt, "three", stopped(Obstacle::FolderNoRepository));
    assert!(rt.find(PROBLEMS_KEY).is_none(), "it has nothing to do here");
    assert_eq!(chooses(&mut rt, Some("/work/notes")), (without, in_folder("/work/notes")));
}

/// The user mends the place in an editor while the dialog for another folder is open, and chooses one in it all the same.
/// What they wrote stands: the engine starts the connector with that, and the row tells of that start.
#[test]
fn a_folder_that_was_mended_while_the_dialog_was_open_stays_as_it_was_written() {
    let desk = Desk::new("start-folder-mended");
    configures(&desk, SEARCH);
    let mut rt = desk.start();
    on_its_page(&desk, &mut rt);
    tells(&desk, &mut rt, "one", stopped(Obstacle::FolderMissing));
    press(&mut rt, &help());
    settle(&mut rt);
    assert!(rt.file_dialog().is_some());
    let mended = SEARCH.replace("/gone/notes", "/mended/notes");
    configures(&desk, &mended);
    answer(&mut rt, Some("/work/notes"));
    assert_eq!((configured(&desk), error(&rt)), (mended, None));
    assert_eq!(asked_again(&desk), vec![], "the engine loads what is there now");
    assert_eq!(shows(&rt).1, None, "what the start before stopped at is over");
    tells(&desk, &mut rt, "two", StartState::Connecting);
    assert_eq!(shows(&rt), is_so("正在连接", None));
}

/// An engine that keeps what it was sent.
#[derive(Default)]
struct Assistant(Mutex<Vec<PromptSubmissionSnapshot>>);

impl PromptTransportPort for Assistant {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.0.lock().unwrap().push(submission.clone());
        PromptAdmission::Admitted
    }
}

impl PromptReconcilePort for Assistant {
    fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
        ReconcileOutcome::StillUnknown
    }
}

struct Offers(EngineModelRef);

impl RegistrationSource for Offers {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        Ok(EngineModelsSnapshot { generation: GENERATION, facts: EngineModelFacts::Ready(vec![self.0.clone()]) })
    }
}

/// A start as the application makes it, of somebody whose messages go to `assistant`, with `default` as the folder of
/// whoever is in no project.
fn asks_through(desk: &Desk, assistant: &Arc<Assistant>, default: Option<PathBuf>) -> Runtime<WindowShell> {
    let model =
        EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new("fable").unwrap() };
    let mut config = crate::bootstrap::launch_config(Some(Path::new(FOLDER))).unwrap();
    let offered = CatalogModel { id: model.model_id.clone(), name: String::from("Fable"), variants: Vec::new() };
    config.catalog = CatalogFacts {
        platform_provider_id: Some(model.provider_id.clone()),
        catalog: Some(ModelCatalog {
            default_platform_model: Some(model.model_id.clone()),
            platform_models: vec![offered],
            byok_providers: Vec::new(),
        }),
        ..CatalogFacts::default()
    };
    let mut environment = HostEnvironment::system(|_| None);
    environment.clock = Arc::<ManualClock>::clone(&desk.clock);
    environment.engine_generation = GENERATION;
    environment.start = StartOrder::AfterFirstFrame;
    environment.registration = Some(Box::new(Offers(model)));
    environment.prompts = Some(Arc::<Assistant>::clone(assistant));
    environment.approvals = Some(Arc::<Replies>::clone(&desk.replies));
    environment.user_files.default_folder = default;
    let host = desk.compose().desktop_host(config, environment);
    host.set_foreign_source_env(ForeignSourceEnv::isolated(desk.root.join("home"), BTreeMap::new()));
    host.connect_customization(desk.services()).unwrap();
    let mut rt = goes_on(&host);
    can_pay(&host);
    settle(&mut rt);
    rt
}

/// Whoever is signed in can pay for an answer.
fn can_pay(host: &DesktopHost) {
    let epoch = host.account_snapshot().unwrap().epoch;
    let signed_in = AccountFacts { epoch, account: None, logged_in: true, account_usable: true, verified: true };
    host.account_facts_arrived(signed_in).unwrap();
}

/// What the assistant was asked so far.
fn asked(rt: &Runtime<WindowShell>, assistant: &Assistant) -> Vec<PromptSubmissionSnapshot> {
    let models = host(rt).window_models(rt.state.window());
    let sent = assistant.0.lock().unwrap().clone();
    assert!(!sent.is_empty(), "{:?} {:?} {:?}", error(rt), draft(rt), models_binding::check_send(&models, "goes out"));
    sent
}

fn in_chat(rt: &mut Runtime<WindowShell>) {
    host(rt).set_surface(rt.state.window(), Surface::Conversation);
    settle(rt);
}

fn draft(rt: &Runtime<WindowShell>) -> String {
    host(rt).draft(rt.state.window())
}

fn folder(rt: &Runtime<WindowShell>) -> CanonicalDirectory {
    host(rt).chat(rt.state.window()).expect("a chat").directory
}

/// The chat the window is in, if that has begun.
fn chat(rt: &Runtime<WindowShell>) -> Option<SessionId> {
    host(rt).draft_key(rt.state.window())?.session
}

/// The question is the first message of a chat of its own, which the window goes to and the sidebar lists. What the user
/// was writing in the new chat is neither sent nor lost, and two presses are one question.
#[test]
fn the_assistant_is_asked_what_a_start_stopped_at_in_a_chat_of_its_own() {
    let (desk, assistant) = (Desk::new("start-asked"), Arc::<Assistant>::default());
    desk.has_a_folder();
    configures(&desk, SEARCH);
    let default = CanonicalDirectory::new(desk.root.join("documents/default").to_str().unwrap()).unwrap();
    let mut rt = asks_through(&desk, &assistant, Some(PathBuf::from(default.as_str())));
    in_chat(&mut rt);
    type_text(&mut rt, COMPOSER, "half a thought");
    on_its_page(&desk, &mut rt);
    tells(&desk, &mut rt, "one", stopped(Obstacle::ProgramMissing(String::from("uvx"))));
    assert_eq!(shows(&rt), is_so("需要先安装 uvx", Some(Message::CustomizationStartHelp)));

    let held = host(&rt).core.borrow_mut().hold_lane(LaneName::Folder);
    press_only(&mut rt, &help());
    press_only(&mut rt, &help());
    drop(held);
    settle(&mut rt);
    settle(&mut rt);
    let sent = self::asked(&rt, &assistant);
    let [asked] = &sent[..] else { panic!("{sent:?}") };
    assert!(asked.text.starts_with("连接器「search」启动失败。请从这个失败直接排查"), "{}", asked.text);
    assert!(asked.text.contains(r#""detail": "uvx""#) && asked.parts.is_empty(), "{asked:?}");
    let of = (asked.directory.as_str(), asked.agent.as_deref(), asked.tier);
    assert_eq!(of, (FOLDER, None, Some(PermissionTier::default())), "as any new chat begins");

    let of_it = asked.session_id.clone().unwrap();
    assert_eq!((error(&rt), chat(&rt)), (None, Some(of_it.clone())));
    assert!(format!("{:?}", page(&rt)).contains("连接器「search」启动失败"), "the window is where it was asked");
    assert_eq!(draft(&rt), "");
    let is_listed = |rt: &Runtime<WindowShell>| rt.find(&chat_key(&of_it)).is_some();
    assert!(is_listed(&rt));
    // Nothing of it is in the new chat of no project, which is in the default folder.
    press(&mut rt, NEW_CHAT_KEY);
    settle(&mut rt);
    assert_eq!((folder(&rt), chat(&rt), draft(&rt)), (default, None, String::new()));
    let project = CanonicalDirectory::new(FOLDER).unwrap();
    let menu = project_part_key(&project, "menu");
    press(&mut rt, &menu);
    press(&mut rt, &menu_item_key(&menu, 0));
    settle(&mut rt);
    assert_eq!((folder(&rt), chat(&rt), draft(&rt).as_str()), (project, None, "half a thought"));
    assert!(is_listed(&rt));

    // Another start that stopped is another question.
    on_its_page(&desk, &mut rt);
    let of = tells(&desk, &mut rt, "two", stopped(Obstacle::DockerStopped));
    solves(&mut rt, &of);
    settle(&mut rt);
    let sent = self::asked(&rt, &assistant);
    assert_eq!((error(&rt), sent.len()), (None, 2));
    assert!(sent[1].session_id.is_some() && sent[1].session_id != sent[0].session_id);
}

/// The user presses, the sign-in is over while the folder is looked up, and whoever is there next could pay for an answer:
/// they did not press for one. The question is in its chat, the window is there, and one press sends it for them. What
/// was being written in the new chat is where it was.
#[test]
fn a_question_pressed_under_a_sign_in_that_is_over_is_sent_by_the_next_press_only() {
    let (desk, assistant) = (Desk::new("start-asked-before"), Arc::<Assistant>::default());
    desk.has_a_folder();
    configures(&desk, SEARCH);
    let mut rt = asks_through(&desk, &assistant, Some(desk.root.join("documents/default")));
    in_chat(&mut rt);
    type_text(&mut rt, COMPOSER, "half a thought");
    let new_chat = host(&rt).draft_key(rt.state.window()).unwrap();
    on_its_page(&desk, &mut rt);
    tells(&desk, &mut rt, "one", stopped(Obstacle::DockerMissing));

    let held = host(&rt).core.borrow_mut().hold_lane(LaneName::Folder);
    press_only(&mut rt, &help());
    host(&rt).account_service().unwrap().forget_all_credentials();
    host(&rt).account_changed();
    can_pay(&host(&rt));
    drop(held);
    settle(&mut rt);
    settle(&mut rt);
    assert!(assistant.0.lock().unwrap().is_empty(), "nobody who is there now pressed");
    assert!(draft(&rt).starts_with("连接器「search」启动失败"), "{}", draft(&rt));
    let of_it = chat(&rt).expect("it is in a chat of its own");
    assert_eq!(host(&rt).session_snapshot().drafts[&new_chat].text, "half a thought");

    let send = feature_conversation::FeatureAction::Send;
    host(&rt).conversation_action(rt.state.window(), send).unwrap();
    settle(&mut rt);
    settle(&mut rt);
    let sent = self::asked(&rt, &assistant);
    let [asked] = &sent[..] else { panic!("{sent:?}") };
    assert!(asked.text.starts_with("连接器「search」启动失败"), "{}", asked.text);
    assert_eq!((asked.session_id.as_ref(), chat(&rt).as_ref()), (Some(&of_it), Some(&of_it)));
    assert_eq!((draft(&rt).as_str(), error(&rt)), ("", None));
}

/// As `packages/core/src/mcp/codepuppy-connector-diagnostic.ts` writes it.
fn written_down(of: &StartId, stderr: &str) -> Vec<u8> {
    let identity = json!({ "directory": of.folder, "server": of.connector, "attempt": of.attempt });
    serde_json::to_vec(&json!({ "identity": identity, "exitCode": 1, "stderr": stderr })).unwrap()
}

/// It happened in no project of the user, so it is asked where whoever is in none is, and that folder is made for it.
/// What the connector said is too long for the message and goes with it as the file the engine wrote.
#[test]
fn a_question_about_no_project_is_asked_in_the_default_folder_with_all_that_was_said() {
    let (desk, assistant) = (Desk::new("start-asked-at-home"), Arc::<Assistant>::default());
    desk.has_a_folder();
    configures(&desk, SEARCH);
    let default = desk.root.join("documents/default");
    let mut rt = asks_through(&desk, &assistant, Some(default.clone()));
    on_its_page(&desk, &mut rt);
    let of = desk.launcher.tells("/elsewhere", "search", "one", stopped(Obstacle::Unknown(String::from("exit 1"))));
    let (file, written) = (desk.root.join("transcript.json"), written_down(&of, &"no such package\n".repeat(400)));
    write_durable(&file, &written, Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
    let known = Diagnosis::read(&written, file.clone(), &of).unwrap();
    Arc::make_mut(&mut desk.launcher.starts.lock().unwrap()).learn(&of, known);
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!(shows(&rt), is_so("未能启动", Some(Message::CustomizationStartInvestigate)));
    // Unfolded it scrolls in its place: the rest of the list stays within reach.
    press(&mut rt, &fold_key(&format!("{}:details", row())));
    let place = format!("{}:details-box", row());
    let place = rt.elements().into_iter().find(|info| info.key.as_deref() == Some(place.as_str())).unwrap();
    assert_eq!((place.rect[3], place.scroll_axes[1]), (320.0, true), "of four hundred lines");
    press(&mut rt, &help());
    settle(&mut rt);
    let sent = self::asked(&rt, &assistant);
    let [asked] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((error(&rt), Path::new(asked.directory.as_str())), (None, default.as_path()));
    assert!(codepuppy_platform::directory_identity(&default).is_ok(), "it is there");
    assert!(asked.text.contains("完整 stderr 见诊断附件") && !asked.text.contains("no such package"), "{}", asked.text);
    let [PromptPartSnapshotV1::File { url, filename, .. }] = &asked.parts[..] else { panic!("{asked:?}") };
    assert_eq!(*url, format!("file://{}", file.display()));
    assert_eq!(filename.as_deref(), Some("connector-diagnostic.txt"));
}

/// Nothing can answer: the question waits in the composer of the new chat, which says why, for the user to send when it
/// can. Where they have something of their own that stays, and nothing is sent of either.
#[test]
fn a_question_nobody_can_answer_waits_where_the_user_can_send_it() {
    for (has, stays) in [("", "连接器「search」启动失败"), ("half a thought", "half a thought")] {
        let desk = Desk::new(&format!("start-unasked-{}", has.len()));
        configures(&desk, SEARCH);
        let mut rt = desk.start();
        in_chat(&mut rt);
        if !has.is_empty() {
            type_text(&mut rt, COMPOSER, has);
        }
        on_its_page(&desk, &mut rt);
        tells(&desk, &mut rt, "one", stopped(Obstacle::DockerMissing));
        press(&mut rt, &help());
        settle(&mut rt);
        assert_eq!((error(&rt), chat(&rt)), (None, None), "{has}");
        let surface = host(&rt).core.borrow().windows.get(&rt.state.window()).unwrap().summary.surface;
        assert_eq!(surface, Surface::Conversation);
        assert!(draft(&rt).starts_with(stays), "{}", draft(&rt));
        let snapshot = host(&rt).session_snapshot();
        assert!(snapshot.outgoing.is_empty() && snapshot.submissions.is_empty());
    }
}
