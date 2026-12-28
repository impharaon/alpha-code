//! What does not work where a window is and the user can do something about: the unresolved problems of the
//! released client (`renderer/codepuppy-ui/problems.ts`), in the words of `extension-status-word.ts` and
//! `catalog-problem-watcher.tsx`. The settings list them, the title bar has them one press away and the search
//! finds them. Nothing takes one off the list but that it works again.

use codepuppy_contracts::entities::ProjectId;
use codepuppy_extensions::standing::PackageTrouble;
use codepuppy_models::ListFailure;
use codepuppy_ui::components::{
    Align, Badge, Button, Divider, Ink, Place as PopupPlace, Popover, Pressable, Stack, Text, TextSize,
};
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{I18nCatalog, IconName, Message, Node, UiIntent, nodes};
use feature_customization::ItemRef;
use feature_settings::ProblemView;

use super::customization::name_of;
use super::sidebar::package_key;
use crate::application::extensions_host::PackageView;

/// Key of what the title bar says of them.
pub const PROBLEMS_KEY: &str = "app/problems";
const LIST_KEY: &str = "app/problems-list";
const SOLVE: &str = "app/problems-solve";

/// The word on the button that does something about `trouble`.
pub(crate) const fn action(trouble: PackageTrouble) -> Message {
    match trouble {
        PackageTrouble::NeedsKey => Message::ProblemEnterKey,
        PackageTrouble::NeedsSignIn => Message::ProblemSignIn,
        PackageTrouble::Paused => Message::CommonRetry,
        PackageTrouble::Disconnected => Message::ProblemReconnect,
        PackageTrouble::Failed => Message::ProblemView,
    }
}

/// Something that does not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Package {
        item: ItemRef,
        name: String,
        trouble: PackageTrouble,
    },
    /// The list of the platform's models never came.
    Models(ListFailure),
}

impl Problem {
    pub fn key(&self) -> String {
        match self {
            Self::Package { item, .. } => package_key(item),
            Self::Models(_) => String::from("app/models-missing"),
        }
    }

    /// What is said of it, and the word on the button that does something about it.
    pub fn view(&self, catalog: &I18nCatalog) -> ProblemView {
        let (title, detail, action) = match self {
            Self::Package { name, trouble, .. } => {
                let title = match trouble {
                    PackageTrouble::NeedsKey => Message::ProblemNeedsKey,
                    PackageTrouble::NeedsSignIn => Message::ProblemNeedsSignIn,
                    PackageTrouble::Paused => Message::ProblemPaused,
                    PackageTrouble::Disconnected => Message::ProblemDisconnected,
                    PackageTrouble::Failed => Message::ProblemNotEnabled,
                };
                (catalog.filled(title, name), None, action(*trouble))
            }
            Self::Models(why) => {
                let why = match why {
                    ListFailure::Network => Message::ProblemNetwork,
                    ListFailure::Server => Message::ProblemServer,
                    ListFailure::NeedsUpdate => Message::ProblemOutdated,
                };
                (catalog.text(Message::ProblemModels).to_owned(), Some(why), Message::CommonRetry)
            }
        };
        ProblemView { key: self.key(), title, detail, action }
    }
}

/// What does not work of `packages` where the project `project` is open, called as in `language`, and of the
/// `models` of the platform.
pub fn problems(
    packages: &[PackageView],
    project: Option<&ProjectId>,
    language: &str,
    models: Option<ListFailure>,
) -> Vec<Problem> {
    let of_package = |view: &PackageView| {
        let key = &view.package.key;
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        Some(Problem::Package { item, name: name_of(&view.package, language), trouble: view.standing.trouble()? })
    };
    let packages = packages.iter().filter(|view| view.package.key.counts_with(project)).filter_map(of_package);
    models.map(Problem::Models).into_iter().chain(packages).collect()
}

/// How many `problems` there are, in the title bar, and behind it each of them with what can be done about it.
pub fn title_bar(problems: &[ProblemView], catalog: &I18nCatalog) -> Option<Node> {
    if problems.is_empty() {
        return None;
    }
    let count = problems.len().to_string();
    let mark = Badge::new("app/problems-count", catalog.filled(Message::ProblemsOpen, &count));
    let mark = mark.tone(Tone::Warning).icon(IconName::CircleAlert).control();
    let open = Pressable::new(PROBLEMS_KEY, catalog.filled(Message::ProblemsUnsolved, &count), nodes![mark]);
    let rows = problems.iter().enumerate().map(|(index, problem)| {
        let line =
            (index + 1 < problems.len()).then(|| Divider::new(format!("{LIST_KEY}/{}-line", problem.key)).into());
        let parts = [listed(index, problem)].into_iter().chain(line).collect();
        Stack::column(format!("{LIST_KEY}/{}-row", problem.key)).gap(0).children(parts).into()
    });
    let rows = rows.collect();
    let list = Popover::new(open.corner(12).padding([0; 4])).title(Message::ProblemsTitle);
    Some(list.place(PopupPlace::BottomEnd).children(vec![Stack::column(LIST_KEY).gap(4).children(rows).into()]).into())
}

fn listed(index: usize, problem: &ProblemView) -> Node {
    let key = |part: &str| format!("{LIST_KEY}/{}{part}", problem.key);
    let title = Text::new(key("-title"), problem.title.clone()).into();
    let detail =
        problem.detail.map(|detail| Text::new(key("-detail"), detail).size(TextSize::Micro).ink(Ink::Secondary).into());
    let words = Stack::column(key("-words")).gap(2).grow().children([title].into_iter().chain(detail).collect());
    let solve = Button::new(key("-solve"), problem.action).xs().press(UiIntent::Choose { listbox: SOLVE, index });
    Stack::row(key(""))
        .gap(8)
        .align(Align::Start)
        .one_line()
        .padding([6, 0, 6, 4])
        .children(nodes![words, solve])
        .into()
}

/// The problem whose button in the title bar `intent` is a press on, by its place in the list.
pub fn press(intent: UiIntent) -> Option<usize> {
    match intent {
        UiIntent::Choose { listbox: SOLVE, index } => Some(index),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use codepuppy_contracts::entities::{InstallScope, PackageId};
    use codepuppy_ui::Locale;

    use super::*;

    fn of_package(trouble: PackageTrouble) -> Problem {
        let item = ItemRef { id: PackageId::new("package:github").unwrap(), scope: InstallScope::Global };
        Problem::Package { item, name: String::from("GitHub"), trouble }
    }

    /// The words of `EXTENSION_PROBLEM_TITLE`, `extension-status-word.ts` and `catalogFailureReason`.
    #[test]
    fn each_problem_reads_as_in_the_released_client() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let said = |problem: Problem| {
            let view = problem.view(&catalog);
            [
                view.title,
                view.detail.map_or("", |detail| catalog.text(detail)).to_owned(),
                catalog.text(view.action).to_owned(),
            ]
        };
        for (trouble, title, action) in [
            (PackageTrouble::NeedsKey, "GitHub 缺少密钥", "填写密钥"),
            (PackageTrouble::NeedsSignIn, "GitHub 需要登录", "登录"),
            (PackageTrouble::Paused, "GitHub 启动异常，已暂停", "重试"),
            (PackageTrouble::Failed, "GitHub 未能启用", "查看"),
            (PackageTrouble::Disconnected, "GitHub 工具未连接", "重连"),
        ] {
            assert_eq!(said(of_package(trouble)), [title, "", action], "{trouble:?}");
        }
        for (why, detail) in [
            (ListFailure::Network, "网络连接失败"),
            (ListFailure::Server, "服务器出错"),
            (ListFailure::NeedsUpdate, "需要更新 Code Puppy"),
        ] {
            assert_eq!(said(Problem::Models(why)), ["平台模型清单暂时取不到", detail, "重试"]);
        }
    }

    #[test]
    fn the_title_bar_has_them_behind_one_button_and_nothing_without_any() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        assert_eq!(title_bar(&[], &catalog), None);
        let problems = [Problem::Models(ListFailure::Server), of_package(PackageTrouble::NeedsKey)];
        let views = problems.map(|problem| problem.view(&catalog));
        let bar = title_bar(&views, &catalog).unwrap();
        bar.validate().unwrap();
        assert_eq!(catalog.missing_keys(&bar), Vec::<&str>::new());
        for (index, problem) in views.iter().enumerate() {
            let solve = bar.component::<Button>(&format!("{LIST_KEY}/{}-solve", problem.key)).unwrap();
            assert_eq!(solve.press.and_then(press), Some(index));
        }
        assert_eq!(press(UiIntent::Command("app.update.install")), None);
    }
}
