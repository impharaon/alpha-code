use codepuppy_session::ChatEntry;
use codepuppy_ui::Locale;
use codepuppy_ui::components::{MenuEntry, Trigger};

use super::*;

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
                let end = match &row.end {
                    Some(SideMark::Words(text) | SideMark::Running(text)) => words(text),
                    _ => String::new(),
                };
                rows.push((words(&row.label), end));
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
    let sidebar = settings(Surface::Settings, SettingsSectionTab::Memory);
    view(&sidebar).validate().unwrap();
    assert_eq!(sidebar.target(sidebar.drawn.back.as_ref().unwrap().press), Some(&SidebarTarget::Back));
}
