//! What a chat says of an install the assistant asks for: what it is of, before the user allows it
//! (`PermissionDialog.tsx` of the released application), and then what became of it (`cards/hub-install-card.tsx`).

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_contracts::session::InstallCall;
use codepuppy_extensions::assistant::{InstallPlan, PackageKind, Publisher, Reaches, RunsItself};
use codepuppy_extensions::chat_install::{CardSays, ChatInstallFailure, InChat};
use codepuppy_extensions::provenance::SourceKind;
use codepuppy_extensions::standing::PackageRuntimeState;
use codepuppy_ui::components::{Mark, Status};
use codepuppy_ui::{BrandName, I18nCatalog, IconName, Locale, Message};
use feature_conversation::{InstallHelp, InstallView};
use feature_customization::Reading;

use super::customization::{name_of, status};
use super::problems::action;
use super::sources::source;
use crate::application::extensions_host::{ExtensionsView, PackageView};
use crate::application::language;

/// What is installed, as the card that asks for it names it, with its picture.
pub(crate) fn subject(plan: &InstallPlan, catalog: &I18nCatalog) -> (IconName, String) {
    let (icon, named) = match plan.kind {
        PackageKind::Connector => (IconName::Plug, Message::InstallOfConnector),
        PackageKind::Skill => (IconName::Zap, Message::InstallOfSkill),
        PackageKind::Agent => (IconName::Bot, Message::InstallOfAgent),
        PackageKind::Package => (IconName::Package, Message::InstallOfPackage),
    };
    (icon, catalog.filled(named, &plan.name))
}

fn counted(parts: &[(usize, Message)], catalog: &I18nCatalog) -> String {
    let parts = parts.iter().filter(|(count, _)| *count > 0);
    parts.map(|(count, words)| catalog.filled(*words, &count.to_string())).collect::<Vec<_>>().join(" · ")
}

/// What runs by itself of a package, in one line; `None` where nothing does.
pub(super) fn runs_itself(parts: &RunsItself, catalog: &I18nCatalog) -> Option<String> {
    let parts = [
        (parts.hooks, Message::InstallHooks),
        (parts.monitors, Message::InstallMonitors),
        (parts.language_servers, Message::InstallLanguageServers),
    ];
    let said = Some(counted(&parts, catalog)).filter(|said| !said.is_empty())?;
    Some(catalog.filled(Message::InstallRunsItself, &said))
}

/// Whom it is from, what it brings along, what of that runs by itself, what it needs, and what of this computer it goes
/// to: a line each.
pub(crate) fn lines(plan: &InstallPlan, catalog: &I18nCatalog) -> Vec<String> {
    let brings = [
        (plan.connectors, Message::InstallConnectors),
        (plan.skills, Message::InstallSkills),
        (plan.agents, Message::InstallAgents),
        (plan.commands, Message::InstallCommands),
        (plan.tools, Message::InstallTools),
    ];
    let sign_in = plan.needs_sign_in.then(|| catalog.filled(Message::InstallNeedsSignIn, &plan.name));
    let key = plan.needs_key.then(|| catalog.text(Message::InstallNeedsKey).to_owned());
    let needs: Vec<String> = sign_in.into_iter().chain(key).collect();
    let source = catalog.text(match plan.publisher {
        Some(Publisher::CodePuppy) => Message::InstallFromCodePuppy,
        Some(Publisher::Official) => Message::InstallFromOfficial,
        Some(Publisher::Community) => Message::InstallFromCommunity,
        None if plan.from == SourceKind::Catalog => Message::InstallFromHub,
        None => source(plan.from),
    });
    let line =
        |words, what: String| Some(what).filter(|what| !what.is_empty()).map(|what| catalog.filled(words, &what));
    let said = [
        line(Message::InstallSource, source.to_owned()),
        line(Message::InstallContents, counted(&brings, catalog)),
        runs_itself(&plan.runs_itself, catalog),
        line(Message::InstallNeeds, needs.join(" · ")),
    ];
    let code = plan.runs_code.then(|| catalog.text(Message::CustomizationRunsCodeShort).to_owned());
    said.into_iter().flatten().chain(code).chain(plan.reaches.iter().map(|reaches| goes_to(reaches, catalog))).collect()
}

fn goes_to(reaches: &Reaches, catalog: &I18nCatalog) -> String {
    match reaches {
        Reaches::Ports { name, ports } => {
            let and = if catalog.locale() == Locale::ZhCn { "、" } else { ", " };
            let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
            catalog.text(Message::InstallConnects).replacen("{}", name, 1).replacen("{}", &ports.join(and), 1)
        }
        Reaches::App { identifier } => catalog.filled(Message::InstallConnectsApp, identifier),
        // The digest of an image tells the user nothing.
        Reaches::Container { image } => {
            let image = image.split_once("@sha256:").map_or(image.as_str(), |(image, _)| image);
            catalog.filled(Message::InstallRunsContainer, image)
        }
    }
}

/// What the application knows of the installed extensions, beside what a call says of the one it installed.
pub(crate) struct Known<'a> {
    pub view: &'a ExtensionsView,
    /// How far they were read.
    pub ledger: Reading,
    /// The project of the chat.
    pub project: Option<&'a ProjectId>,
}

/// The extension of an install as it is now.
enum Now<'a> {
    IsRead,
    Unread,
    /// Nobody said which it is.
    Unnamed,
    Gone,
    There(&'a PackageView),
}

impl<'a> Known<'a> {
    /// That of `call` where it wanted it, which is not the one of another scope.
    fn now(&self, call: &InstallCall, asked: Option<&'a InChat>) -> Now<'a> {
        let scope = match self.project {
            _ if !call.is_for_project => InstallScope::Global,
            Some(project) => InstallScope::Project { project_id: project.clone() },
            None => return Now::Unread,
        };
        match (self.ledger, asked.and_then(|asked| asked.package.as_ref()).or(call.package.as_ref())) {
            (Reading::Loading, _) => Now::IsRead,
            (Reading::Failed, _) => Now::Unread,
            (Reading::Known, None) => Now::Unnamed,
            (Reading::Known, Some(id)) => self.view.package(id, &scope).map_or(Now::Gone, Now::There),
        }
    }
}

/// What a card says of an install that came to nothing, and what helps then.
const fn failed(why: Option<ChatInstallFailure>) -> (Message, Option<(Message, InstallHelp)>) {
    match why {
        Some(ChatInstallFailure::UnknownId) => {
            (Message::InstallCardGone, Some((Message::InstallCardFind, InstallHelp::OpenPage)))
        }
        Some(ChatInstallFailure::SourceUnreachable) => (Message::InstallCardUnreachable, None),
        Some(ChatInstallFailure::SourceChanged) => {
            (Message::InstallCardChanged, Some((Message::InstallCardFind, InstallHelp::OpenPage)))
        }
        // To try again would not help: only that page can ask whether it may run its code.
        Some(ChatInstallFailure::ConsentRequired) => {
            (Message::InstallCardAllowCode, Some((Message::InstallCardShow, InstallHelp::OpenPage)))
        }
        Some(ChatInstallFailure::InvalidConnector) => (Message::InstallCardIncomplete, None),
        Some(ChatInstallFailure::NotSearched) => {
            (Message::InstallCardNotSearched, Some((Message::InstallCardFind, InstallHelp::OpenPage)))
        }
        Some(ChatInstallFailure::InvalidDraft) => (Message::CustomizationSourceContent, None),
        Some(ChatInstallFailure::NothingRunnable) => (Message::CustomizationSourceNothing, None),
        Some(ChatInstallFailure::TransactionFailed) | None => (Message::InstallCardTryAgain, None),
    }
}

pub(super) const fn kind_words(kind: PackageKind) -> Message {
    match kind {
        PackageKind::Connector => Message::ContextConnector,
        PackageKind::Skill => Message::ContextSkill,
        PackageKind::Agent => Message::CustomizationForeignKindAgent,
        PackageKind::Package => Message::CustomizationPackage,
    }
}

/// What an installed package is and where it runs, in the words of its card.
fn installed(row: &PackageView, catalog: &I18nCatalog) -> (String, (IconName, String)) {
    let (package, facts) = (&row.package, &row.package.facts);
    let kind = kind_words(PackageKind::of(facts));
    // What its publisher lists is there once it works.
    let tools = facts.tools.len();
    let tools = (row.standing.state() == PackageRuntimeState::Works && tools > 0)
        .then(|| catalog.filled(Message::InstallTools, &tools.to_string()));
    let about = [Some(catalog.text(kind).to_owned()), tools].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let from = if package.is_from_catalog { Message::InstallFromHub } else { source(facts.provenance.kind) };
    let from = catalog.text(from);
    let from = match facts.is_hosted() {
        Some(true) => (IconName::Cloud, catalog.filled(Message::InstallRunsElsewhere, from)),
        Some(false) => (IconName::Monitor, catalog.filled(Message::InstallRunsHere, from)),
        None => (IconName::CircleHelp, from.to_owned()),
    };
    (about, from)
}

/// The card of `call`. A package goes by its name and never by its id, which tells the user nothing.
pub(crate) fn card(call: &InstallCall, known: &Known<'_>, catalog: &I18nCatalog) -> InstallView {
    let asked = call.request.as_ref().and_then(|request| known.view.in_chats.get(request));
    let now = known.now(call, asked);
    let row = if let Now::There(row) = now { Some(row) } else { None };
    let name = row.map_or_else(|| call.name.clone(), |row| name_of(&row.package, language(catalog.locale())));
    let brand = BrandName::of(&name).map(Mark::from);
    let from = match call.source.as_deref() {
        Some("catalog") => Some(Message::InstallFromHub),
        Some("created") => Some(Message::CustomizationSourceOwn),
        Some("claude-marketplace") => Some(Message::CustomizationSourceClaude),
        Some("codex-marketplace") => Some(Message::CustomizationSourceCodex),
        Some("opencode-npm") => Some(Message::CustomizationSourceNpm),
        Some("mcp-registry") => Some(Message::CustomizationSourceRegistry),
        _ => None,
    };
    let from = from.map(|from| (IconName::CircleHelp, catalog.text(from).to_owned()));
    let titled = |words| Some(catalog.filled(words, &name));
    let nothing = InstallView {
        is_search: false,
        mark: brand.unwrap_or_else(|| Mark::Letters(name.clone())),
        from: None,
        title: None,
        about: None,
        lines: Vec::new(),
        outcome: None,
        state: None,
        dot: Status::Idle,
        help: None,
        package: None,
        name: name.clone(),
    };
    let goes =
        |words, status: Status| InstallView { state: Some((words, status.clone())), dot: status, ..nothing.clone() };
    match CardSays::of(&call.stage, asked.map(|asked| asked.became)) {
        CardSays::Searches => {
            let title = titled(Message::InstallCardSearches);
            InstallView { is_search: true, title, dot: Status::Running, ..nothing }
        }
        CardSays::AwaitsUser => {
            InstallView { title: titled(Message::InstallCardAwaits), from, dot: Status::Warning, ..nothing }
        }
        CardSays::Declined => {
            let (title, mark) = (titled(Message::InstallCardDeclined), IconName::Ban.into());
            InstallView { title, mark, from, dot: Status::Cancelled, ..nothing }
        }
        CardSays::Installs => goes(Message::InstallCardInstalls, Status::Running),
        CardSays::AwaitsPage => InstallView {
            lines: vec![Message::InstallCardAllowCode],
            help: Some((Message::InstallCardShow, InstallHelp::OpenPage)),
            ..goes(Message::CustomizationWordConfirm, Status::Warning)
        },
        CardSays::Failed(why) => {
            let (reason, help) = failed(why);
            InstallView { lines: vec![reason], help, ..goes(Message::InstallCardFailed, Status::Error) }
        }
        CardSays::Over { is_sure } => {
            let state = match now {
                Now::IsRead => (Message::ShellPackagesLoading, Status::Running),
                Now::Unread => (Message::InstallCardUnread, Status::Error),
                Now::Unnamed => (Message::InstallCardUnseen, Status::Idle),
                Now::Gone => (Message::InstallCardRemoved, Status::Cancelled),
                Now::There(row) => match row.standing.state() {
                    // It may run, and no engine said yet that it works.
                    PackageRuntimeState::Active => (Message::InstallCardUnseen, Status::Idle),
                    state => status(state).word(),
                },
            };
            let (about, from) = row.map(|row| installed(row, catalog)).unzip();
            let done = (Message::InstallCardDone, Status::Success);
            InstallView {
                about,
                from,
                outcome: Some(if is_sure { done } else { (Message::InstallCardUnsure, Status::Idle) }),
                dot: if is_sure { state.1.clone() } else { Status::Idle },
                state: Some(state),
                help: row.and_then(|row| row.standing.trouble()).map(|trouble| (action(trouble), InstallHelp::Solve)),
                package: row.map(|row| (row.package.key.id.clone(), row.package.key.scope.clone())),
                ..nothing
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use codepuppy_contracts::entities::PackageId;
    use codepuppy_contracts::session::InstallStage;
    use codepuppy_extensions::facts::PackageFacts;
    use codepuppy_extensions::standing::{Standing, Works};
    use codepuppy_storage::packages_db::LedgerPackage;
    use serde_json::json;

    use super::*;
    use crate::bindings::sidebar::tests::package;

    /// `installRequest` of `PermissionDialog.tsx` with the words of `codepuppy.permission.install*`.
    #[test]
    fn the_card_of_an_install_says_whom_it_is_from_what_it_brings_and_what_it_goes_to() {
        let plan = InstallPlan {
            name: "数据库".into(),
            from: SourceKind::Catalog,
            kind: PackageKind::Package,
            publisher: Some(Publisher::Community),
            connectors: 2,
            skills: 1,
            runs_itself: RunsItself { hooks: 2, monitors: 1, language_servers: 3 },
            runs_code: true,
            tools: 12,
            needs_sign_in: true,
            needs_key: true,
            reaches: vec![
                Reaches::Ports { name: "Postgres".into(), ports: vec![5432, 5433] },
                Reaches::App { identifier: "com.figma.Desktop".into() },
                Reaches::Container { image: format!("mcp/postgres:1.2@sha256:{}", "a".repeat(64)) },
            ],
            ..InstallPlan::default()
        };
        let zh = I18nCatalog::new(Locale::ZhCn);
        assert_eq!(subject(&plan, &zh), (IconName::Package, "数据库 扩展包".into()));
        assert_eq!(
            lines(&plan, &zh),
            [
                "来源：第三方社区",
                "内容：2 个连接器 · 1 个技能 · 12 个工具",
                "会自动运行：2 个 hooks · 1 个后台监视 · 3 个语言服务",
                "需要：登录 数据库 账户 · 填写密钥",
                "运行代码 · 无沙盒",
                "它会连接本机的 Postgres（端口 5432、5433）",
                "它会连接本机正在运行的 com.figma.Desktop",
                "它会用 Docker 运行 mcp/postgres:1.2",
            ]
        );
        let bare =
            InstallPlan { kind: PackageKind::Skill, name: plan.name.clone(), skills: 1, ..InstallPlan::default() };
        let en = I18nCatalog::new(Locale::EnUs);
        assert_eq!(subject(&bare, &en).1, "the 数据库 skill");
        assert_eq!(lines(&bare, &en), ["Source: Customization center", "Contents: Skills: 1"]);
        for (from, words) in [
            (SourceKind::Own, "来源：我的插件"),
            (SourceKind::ClaudeMarket, "来源：Claude 插件市场"),
            (SourceKind::CodexMarket, "来源：Codex 插件市场"),
            (SourceKind::Npm, "来源：npm 插件包"),
            (SourceKind::Registry, "来源：官方 MCP"),
        ] {
            assert_eq!(lines(&InstallPlan { from, ..bare.clone() }, &zh), [words, "内容：1 个技能"]);
        }
    }

    /// What a card of `call` shows where `installed` is, as far as `ledger` was read: what it says of the extension and
    /// under it, where that is from, how the install ended, how the extension is now and the word on its first button.
    fn shown(call: &InstallCall, installed: Vec<PackageView>, ledger: Reading) -> [String; 6] {
        let zh = I18nCatalog::new(Locale::ZhCn);
        let view = ExtensionsView { packages: installed, ..ExtensionsView::default() };
        let card = card(call, &Known { view: &view, ledger, project: None }, &zh);
        let said = |words: Option<Message>| words.map_or("", |words| zh.text(words)).to_owned();
        let title = card.title.unwrap_or(card.name);
        [
            [title].into_iter().chain(card.about).collect::<Vec<_>>().join(" · "),
            card.lines.iter().map(|line| zh.text(*line)).collect(),
            card.from.map_or_else(String::new, |(_, from)| from),
            said(card.outcome.map(|(words, _)| words)),
            said(card.state.map(|(words, _)| words)),
            said(card.help.map(|(words, _)| words)),
        ]
    }

    fn call(stage: InstallStage) -> InstallCall {
        let (source, package) = (Some(String::from("catalog")), PackageId::new("mcp:git").ok());
        InstallCall { name: "Git".into(), source, request: None, package, is_for_project: false, stage }
    }

    /// `card` and `installFailureReason` of `cards/hub-install-card.tsx`, in its words. It says of an install that has
    /// to be allowed on the page that nothing could be installed, and to try again, which does not help.
    #[test]
    fn the_card_of_a_call_says_how_the_install_went_and_what_helps() {
        let says = |stage: InstallStage| shown(&call(stage), Vec::new(), Reading::Known);
        assert_eq!(says(InstallStage::Searches), ["正在查找 Git", "", "", "", "", ""]);
        assert_eq!(says(InstallStage::Asks), ["等待你允许安装『Git』", "", "定制中心", "", "", ""]);
        assert_eq!(says(InstallStage::Declined), ["已拒绝，未安装『Git』", "", "定制中心", "", "", ""]);
        assert_eq!(says(InstallStage::Submitted), ["Git", "", "", "", "正在连接工具", ""]);
        for (code, why, help) in [
            ("unknown-id", "目录里已没有这一项", "在定制中心查找"),
            ("source-changed", "来源内容已变化，请重新搜索或选择。", "在定制中心查找"),
            ("source-unreachable", "未能读取插件来源，请重试。", ""),
            ("transaction-failed", "未能安装，请重试。", ""),
            ("invalid-connector", "工具配置不完整，暂时无法连接", ""),
            ("consent-required", "请前往定制中心允许此插件运行代码", "在定制中心查看"),
            ("not-searched", "请先搜索插件，再安装所选条目。", "在定制中心查找"),
            ("invalid-draft", "未能读取插件内容，请检查后重试。", ""),
            ("nothing-runnable", "此包没有可启用的技能或 MCP。", ""),
            ("no-such-code", "未能安装，请重试。", ""),
        ] {
            let failed = says(InstallStage::Failed(Some(code.to_owned())));
            assert_eq!(failed, ["Git", why, "", "", "未能安装", help], "{code}");
        }
        for (source, words) in [
            ("created", "我的插件"),
            ("claude-marketplace", "Claude 插件市场"),
            ("codex-marketplace", "Codex 插件市场"),
            ("opencode-npm", "npm 插件包"),
            ("mcp-registry", "官方 MCP"),
            // Nobody knows where it is from.
            ("npm", ""),
        ] {
            let call = InstallCall { source: Some(source.into()), ..call(InstallStage::Asks) };
            assert_eq!(shown(&call, Vec::new(), Reading::Known)[2], words, "{source}");
        }
    }

    /// That one was installed stays true, whatever the extension is now (AC-10 of the execution feedback).
    #[test]
    fn the_card_of_an_install_that_is_over_says_beside_it_how_the_extension_is_now() {
        let on = Standing { is_on: true, allowed: Ok(()), waits: None, is_signed_in: false, works: Works::Yes };
        let git = |standing: Standing| {
            let facts = PackageFacts::of(&json!({
                "source": { "kind": "folder", "locator": "/me/git" },
                "entries": [{ "kind": "mcp", "id": "mcp:git", "sourceName": "git", "transport": "stdio" }],
                "presentation": { "tools": ["status", "log"] },
            }));
            let row = package("mcp:git", Some("Git 仓库"), InstallScope::Global, standing);
            vec![PackageView { package: LedgerPackage { facts: Arc::new(facts), ..row.package }, ..row }]
        };
        let (committed, unsaid) = (|| call(InstallStage::Committed), || call(InstallStage::Unsaid));
        let is = |call: InstallCall, installed, ledger| {
            let [title, lines, from, outcome, state, help] = shown(&call, installed, ledger);
            assert_eq!(lines, "");
            [title, from, outcome, state, help]
        };
        let (known, done) = (Reading::Known, "已提交安装");
        let works = ["Git 仓库 · 连接器 · 2 个工具", "本地 · 本地文件夹", done, "已就绪", ""];
        assert_eq!(is(committed(), git(on), known), works);
        let named = |state, help| ["Git 仓库 · 连接器", "本地 · 本地文件夹", done, state, help];
        let of = |works: Works| git(Standing { works, ..on });
        assert_eq!(is(committed(), of(Works::Unseen), known), named("未观测到", ""));
        assert_eq!(is(committed(), of(Works::NeedsSignIn), known), named("需要登录", "登录"));
        assert_eq!(is(committed(), git(Standing { is_on: false, ..on }), known), named("已关闭", ""));
        let bare = |outcome, state| ["Git", "", outcome, state, ""];
        assert_eq!(is(committed(), Vec::new(), known), bare(done, "已移除"));
        assert_eq!(is(committed(), Vec::new(), Reading::Loading), bare(done, "读取中…"));
        assert_eq!(is(committed(), Vec::new(), Reading::Failed), bare(done, "读取失败"));
        assert_eq!(is(unsaid(), Vec::new(), known), bare("未确认", "已移除"));
        assert_eq!(is(InstallCall { package: None, ..unsaid() }, Vec::new(), known), bare("未确认", "未观测到"));
        // It went to a project nobody knows here: the one for all projects is another.
        let elsewhere = InstallCall { is_for_project: true, ..committed() };
        assert_eq!(is(elsewhere, git(on), known), bare(done, "读取失败"));
    }
}
