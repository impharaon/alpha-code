use std::sync::Arc;

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_extensions::definition::PackageTexts;
use codepuppy_extensions::standing::{ConnectorWait, Standing, Works};
use codepuppy_session::ChatEntry;
use codepuppy_storage::packages_db::{LedgerPackage, PackageKey};
use codepuppy_ui::components::{MenuEntry, Status, Switch, Trigger};
use codepuppy_ui::{BrandName, Locale};
use feature_automation::{SideList, SideView, TaskRow, Toggle};
use serde_json::json;

use super::*;
use crate::application::extensions_host::PackageView;

fn folder(path: &str) -> CanonicalDirectory {
    CanonicalDirectory::new(path).unwrap()
}

fn session(id: &str) -> SessionId {
    SessionId::new(id).unwrap()
}

/// The project in `path` with `total` chats, the first `listed` of them given.
fn project(path: &str, total: usize, listed: usize) -> ProjectEntry {
    let folder = folder(path);
    let name = path.rsplit('/').next().unwrap();
    let chats = (0..listed).map(|at| ProjectChat {
        chat: ChatEntry { session: session(&format!("ses_{name}_{at}")), title: Some(format!("{name} {at}")) },
        updated: Some(UtcTimestamp::from_epoch_millis(at as i64)),
        is_running: at == 1,
    });
    ProjectEntry { folder, name: name.to_owned(), total, chats: chats.collect() }
}

/// What the menu `node` offers, as its words with where they lead.
fn menu(sidebar: &Sidebar, node: Option<&Node>) -> Vec<(String, Option<SidebarTarget>)> {
    let menu: &Menu = node.unwrap().try_into().unwrap();
    let mut offered = Vec::new();
    for entry in &menu.entries {
        let MenuEntry::Item(item) = entry else { continue };
        offered.push((words(&item.label), item.press.and_then(|press| sidebar.target(press)).cloned()));
    }
    offered
}

fn words(label: &ChoiceLabel) -> String {
    match label {
        ChoiceLabel::Text(text) => text.clone(),
        ChoiceLabel::Message(key) => I18nCatalog::new(Locale::ZhCn).text(Message::from_key(key).unwrap()).to_owned(),
    }
}

/// Rows of `parts` that stand there, as their label with what is at their end.
fn rows(parts: &[SidePart]) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for part in parts {
        match part {
            SidePart::Row(row) => {
                let end = row.end.iter().filter_map(|mark| match mark {
                    SideMark::Words(text)
                    | SideMark::Running(text)
                    | SideMark::Busy(text)
                    | SideMark::Dot(_, text)
                    | SideMark::Status(_, text) => Some(words(text)),
                    _ => None,
                });
                rows.push((words(&row.label), end.collect::<Vec<_>>().join(" ")));
            }
            SidePart::Section(section) => rows.extend(self::rows(&section.parts)),
            SidePart::Page(_) => {}
        }
    }
    rows
}

#[test]
fn a_project_shows_its_latest_chats_and_the_others_once_they_are_asked_for() {
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let shown = session("ses_shop_1");
    let (folded, mut expanded) = (BTreeSet::from([folder("/work/notes")]), BTreeSet::new());
    let draw = |expanded: &BTreeSet<CanonicalDirectory>, listed| {
        let list = Projects {
            listed: vec![project("/work/shop", 7, listed), project("/work/notes", 3, 0)],
            folded: &folded,
            expanded,
            archived: Vec::new(),
            shown: Some(&shown),
            now: UtcTimestamp::from_epoch_millis(3 * 60_000),
            offset_minutes: 480,
        };
        chats(ChatList::Known(list), &catalog)
    };
    let sidebar = draw(&expanded, CHATS_SHOWN);
    let said = rows(&sidebar.drawn.parts);
    assert_eq!(said.len(), 6, "a folded project shows none: {said:?}");
    assert_eq!(said[0], (String::from("shop 0"), String::from("3 分钟")));
    assert_eq!(said[1], (String::from("shop 1"), String::from("正在回答")));
    assert_eq!(said[5].0, "显示另外 2 个");

    let drawn = sidebar.drawn.rows();
    assert_eq!(
        drawn.iter().filter(|row| row.is_selected).map(|row| row.key.as_str()).collect::<Vec<_>>(),
        ["app/chat/ses_shop_1"]
    );
    assert_eq!(sidebar.target(drawn[1].press), Some(&SidebarTarget::Chat(shown.clone())));
    let does = |words: &str, target| (words.to_owned(), Some(target));
    assert_eq!(
        menu(&sidebar, drawn[1].menu.as_ref()),
        [
            does("重命名", SidebarTarget::Rename(shown.clone())),
            does("复制对话内容", SidebarTarget::Copy(shown.clone())),
            does("删除", SidebarTarget::Delete(shown.clone()))
        ]
    );
    let shop = sidebar.drawn.sections()[1];
    assert_eq!(
        menu(&sidebar, shop.menu.as_ref()),
        [
            does("在此项目新建对话", SidebarTarget::NewChat(Some(folder("/work/shop")))),
            does("归档项目", SidebarTarget::Arrange(LayoutChange::ArchiveProject(folder("/work/shop"))))
        ]
    );
    assert_eq!(sidebar.target(drawn[5].press), Some(&SidebarTarget::ShowAll(folder("/work/shop"))));

    expanded.insert(folder("/work/shop"));
    assert_eq!(rows(&draw(&expanded, 7).drawn.parts).len(), 7, "every one of them, and no row for more");
}

#[test]
fn projects_that_were_put_away_come_back_from_the_foot() {
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let none = BTreeSet::new();
    let draw = |away: &[&str]| {
        let named = |name: &&str| (folder(&format!("/work/{name}")), (*name).to_owned());
        let list = Projects {
            listed: Vec::new(),
            folded: &none,
            expanded: &none,
            archived: away.iter().map(named).collect(),
            shown: None,
            now: UtcTimestamp::from_epoch_millis(0),
            offset_minutes: 0,
        };
        chats(ChatList::Known(list), &catalog)
    };
    let back = |words: &str, change| (words.to_owned(), Some(SidebarTarget::Arrange(change)));
    let one =
        |name: &str| back(&format!("恢复「{name}」"), LayoutChange::RestoreProject(folder(&format!("/work/{name}"))));
    let offers = |sidebar: &Sidebar| {
        let [SidePart::Page(node)] = sidebar.drawn.foot.as_slice() else { panic!("{sidebar:?}") };
        let button = <&Menu>::try_from(node).unwrap().trigger.clone();
        let Trigger::Button(button) = button else { panic!("{button:?}") };
        (words(&button.label), menu(sidebar, Some(node)))
    };
    let (said, offered) = offers(&draw(&["b", "a"]));
    assert_eq!(said, "已归档 2 个项目");
    assert_eq!(offered, [one("b"), one("a"), back("全部恢复", LayoutChange::RestoreEveryProject)]);
    assert_eq!(offers(&draw(&["a"])).1, [one("a")], "one needs no way back for all of them");
    assert_eq!(draw(&[]).drawn.foot, []);
}

#[test]
fn an_age_reads_as_in_the_released_client() {
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let ages = [
        (ChatAge::JustNow, "刚刚"),
        (ChatAge::Minutes(5), "5 分钟"),
        (ChatAge::Hours(3), "3 小时"),
        (ChatAge::Yesterday, "昨天"),
        (ChatAge::Days(6), "6 天"),
        (ChatAge::Date { month: 3, day: 9 }, "03-09"),
        (ChatAge::DateOfYear { year: 2025, month: 11, day: 30 }, "2025-11-30"),
    ];
    for (age, expected) in ages {
        assert_eq!(age_text(age, &catalog), expected);
    }
}

#[test]
fn every_state_of_the_list_can_be_drawn_and_leads_somewhere() {
    for list in [ChatList::Loading, ChatList::Failed] {
        let is_failed = matches!(list, ChatList::Failed);
        let sidebar = chats(list, &I18nCatalog::default());
        view(&sidebar).validate().unwrap();
        assert_eq!(sidebar.target(sidebar.drawn.buttons[0].press), Some(&SidebarTarget::NewChat(None)));
        let node = view(&sidebar);
        let again = node.component::<Button>(RETRY_KEY).and_then(|button| sidebar.target(button.press?));
        assert_eq!(again, is_failed.then_some(&SidebarTarget::Retry));
    }
    let sidebar = settings(Surface::Settings, SettingsSectionTab::Memory, 0, &I18nCatalog::new(Locale::ZhCn));
    view(&sidebar).validate().unwrap();
    assert_eq!(sidebar.target(sidebar.drawn.back.as_ref().unwrap().press), Some(&SidebarTarget::Back));
}

/// The package `id` of `scope`, which its definition calls `name`.
pub(in crate::bindings) fn package(
    id: &str,
    name: Option<&str>,
    scope: InstallScope,
    standing: Standing,
) -> PackageView {
    let named = |name| {
        let locales = json!({ "zh": { "displayName": name } });
        PackageTexts::of(&json!({ "name": id, "presentation": { "displayName": "own", "locales": locales } }))
    };
    let package = LedgerPackage {
        key: PackageKey { id: PackageId::new(id).unwrap(), scope },
        project_path: None,
        manifest_digest: Sha256Digest::hash_bytes(b""),
        content: None,
        generation: 1,
        previous_digest: None,
        enabled: true,
        preinstalled: false,
        texts: name.and_then(named),
        facts: Arc::default(),
        is_from_catalog: false,
        components: Vec::new(),
    };
    PackageView {
        package,
        standing,
        connectors: Vec::new(),
        cloud: Vec::new(),
        awaits_code_consent: false,
        options: Vec::new(),
        update: None,
        is_withdrawn: false,
        services: Vec::new(),
    }
}

/// The parts of the center, then every package that is there for the project, once and by its name. What does not
/// simply work says so.
#[test]
fn the_center_lists_its_parts_and_the_packages_of_the_project_by_their_names() {
    let project = |name: &str| ProjectId::new(name).unwrap();
    let of = |name: &str| InstallScope::Project { project_id: project(name) };
    let on = Standing { is_on: true, allowed: Ok(()), waits: None, is_signed_in: false, works: Works::Unseen };
    let off = Standing { is_on: false, ..on };
    let packages = [
        package("package:video", Some("音视频"), InstallScope::Global, on),
        package(
            "package:github",
            Some("GitHub"),
            InstallScope::Global,
            Standing { waits: Some(ConnectorWait::SignIn), ..on },
        ),
        package("acme:audit", None, of("shop"), off),
        package("acme:audit", None, of("notes"), on),
    ];
    let shown = CustomizationChannel::Connectors;
    let sidebar = customization(shown, PackageList::Known(&packages), Some(&project("shop")), "zh");
    view(&sidebar).validate().unwrap();
    let said = |label: &str, end: &str| (label.to_owned(), end.to_owned());
    let parts = ["连接器", "技能", "助手", "扩展包"].map(|part| said(part, ""));
    let listed = [said("音视频", "已启用"), said("audit", "本项目 已关闭"), said("GitHub", "需要登录")];
    assert_eq!(rows(&sidebar.drawn.parts), [parts.as_slice(), &listed].concat());
    assert_eq!(sidebar.drawn.sections()[0].count.as_deref(), Some("3"));
    let drawn = sidebar.drawn.rows();
    assert_eq!(
        drawn.iter().map(|row| row.is_selected).collect::<Vec<_>>(),
        [true, false, false, false, false, false, false]
    );
    assert_eq!(sidebar.target(drawn[1].press), Some(&SidebarTarget::Channel(CustomizationChannel::Skills)));
    let audit = ItemRef { id: PackageId::new("acme:audit").unwrap(), scope: of("shop") };
    assert_eq!(sidebar.target(drawn[5].press), Some(&SidebarTarget::Package(audit)));
    assert_eq!(drawn[6].lead, Some(SideMark::Brand(BrandName::of("GitHub").unwrap())));
    let elsewhere = customization(shown, PackageList::Known(&packages), None, "zh");
    assert_eq!(rows(&elsewhere.drawn.parts).len(), 6, "a package of a project is in no other one");
}

#[test]
fn what_is_not_known_of_the_packages_and_automations_is_said_in_their_place() {
    let shown = CustomizationChannel::Packages;
    for (list, count) in
        [(PackageList::Loading, Some("…")), (PackageList::Failed, None), (PackageList::Known(&[]), Some("0"))]
    {
        let is_failed = matches!(list, PackageList::Failed);
        let sidebar = customization(shown, list, None, "zh");
        let node = view(&sidebar);
        node.validate().unwrap();
        assert_eq!((rows(&sidebar.drawn.parts).len(), sidebar.drawn.sections()[0].count.as_deref()), (4, count));
        let again = node.component::<Button>(REREAD_KEY).and_then(|button| sidebar.target(button.press?));
        assert_eq!(again, is_failed.then_some(&SidebarTarget::RereadPackages));
    }
    for list in [SideList::Loading, SideList::Unreadable, SideList::Tasks(Vec::new())] {
        let side =
            SideView { list, paused: None, filter: TaskFilter::Cloud, counts: [0; 3], login: None, login_waits: false };
        let sidebar = automations(&side, UtcTimestamp::from_epoch_millis(0));
        view(&sidebar).validate().unwrap();
        assert_eq!(sidebar.target(sidebar.drawn.buttons[0].press), Some(&SidebarTarget::NewAutomation));
        assert_eq!((sidebar.drawn.buttons.len(), sidebar.drawn.foot.len()), (1, 0), "nothing rests or starts");
    }
}

/// What concerns every automation is beside the list: that all of them rest, and that the application starts when
/// the user logs in.
#[test]
fn all_automations_rest_and_the_application_starts_at_login_from_the_side_of_their_page() {
    let draw = |is_on: bool, is_busy: bool, login_waits: bool| {
        let toggle = Some(Toggle { is_on, is_busy });
        let (list, filter) = (SideList::Tasks(Vec::new()), TaskFilter::All);
        let side = SideView { list, paused: toggle, filter, counts: [0; 3], login: toggle, login_waits };
        automations(&side, UtcTimestamp::from_epoch_millis(0))
    };
    let catalog = I18nCatalog::new(Locale::ZhCn);
    for (is_on, said) in [(false, Message::AutomationPauseAll), (true, Message::AutomationResumeAll)] {
        let sidebar = draw(is_on, false, is_on);
        let node = view(&sidebar);
        node.validate().unwrap();
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&node), Vec::<&str>::new());
        }
        let pause = &sidebar.drawn.buttons[0];
        assert_eq!((pause.key.as_str(), words(&pause.label).as_str()), (PAUSE_KEY, catalog.text(said)));
        assert_eq!(sidebar.target(pause.press), Some(&SidebarTarget::PauseAutomations(!is_on)));
        let switch = node.component::<Switch>(LOGIN_KEY).unwrap();
        assert_eq!(
            (switch.is_on, sidebar.target(switch.press.unwrap())),
            (is_on, Some(&SidebarTarget::StartAtLogin(!is_on)))
        );
        let allow = node.component::<Button>(ALLOW_LOGIN_KEY).map(|button| sidebar.target(button.press.unwrap()));
        assert_eq!(allow, is_on.then_some(Some(&SidebarTarget::AllowLogin)));
    }
    let busy = draw(true, true, false);
    assert!(view(&busy).component::<Switch>(LOGIN_KEY).unwrap().is_busy, "its press is on its way");
}

/// A row is an automation with what is next for it. The list is drawn again as the second changes, and only while
/// it says how long one runs.
#[test]
fn an_automation_says_what_is_next_and_a_running_one_how_long() {
    let task = |id: &str, status: Status, detail: &str| TaskRow {
        id: AutomationId::new(id).unwrap(),
        name: format!("task {id}"),
        detail: detail.to_owned(),
        status,
        is_in_cloud: id == "b",
        is_shown: id == "a",
    };
    let at = UtcTimestamp::from_epoch_millis;
    let list = |status| SideView {
        list: SideList::Tasks(vec![task("a", status, "明天 09:00"), task("b", Status::Idle, "已暂停")]),
        paused: None,
        filter: TaskFilter::All,
        counts: [2, 1, 1],
        login: None,
        login_waits: false,
    };
    let sidebar = automations(&list(Status::Pending), at(10_000));
    let node = view(&sidebar);
    node.validate().unwrap();
    let drawn = sidebar.drawn.rows();
    assert_eq!(drawn.iter().map(|row| row.detail.as_deref()).collect::<Vec<_>>(), [Some("明天 09:00"), Some("已暂停")]);
    assert_eq!(drawn.iter().map(|row| (row.is_selected, row.end.len())).collect::<Vec<_>>(), [(true, 0), (false, 1)]);
    assert_eq!(sidebar.target(drawn[1].press), Some(&SidebarTarget::Automation(AutomationId::new("b").unwrap())));
    let filter = |index| sidebar.target(UiIntent::Choose { listbox: FILTER_KEY, index });
    assert_eq!(filter(2), Some(&SidebarTarget::Automations(TaskFilter::Cloud)));
    assert!(!sidebar.is_late(at(99_000)));
    let running = automations(&list(Status::Running), at(10_000));
    assert_eq!([10_999, 11_000].map(|now| running.is_late(at(now))), [false, true]);
}
