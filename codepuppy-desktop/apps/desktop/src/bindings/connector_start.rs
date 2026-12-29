//! What the user reads of the start of a connector they wrote into the configuration themselves, as the released client
//! says it (`connector-launch-presentation.ts`).

use std::path::PathBuf;

use codepuppy_extensions::start::{Diagnosis, Fetched, Obstacle, Question, Start, StartState, WayOn};
use codepuppy_session::AttachmentRef;
use codepuppy_ui::{I18nCatalog, Message};
use feature_customization::{StartRef, StartView, StoppedView};

use super::conversation::file_attachment;
use super::dialog::size_text;

/// What the file is called for the assistant that has all of it.
const ATTACHED: &str = "connector-diagnostic.txt";

/// What a start stopped at.
pub fn reason(obstacle: &Obstacle, catalog: &I18nCatalog) -> String {
    let message = match obstacle {
        Obstacle::NotDownloaded(_) => Message::CustomizationFailureDownload,
        Obstacle::NotLetOut { .. } => Message::CustomizationStartNetwork,
        Obstacle::KeysMissing(_) => Message::CustomizationStartKey,
        Obstacle::SignIn(_) => Message::CustomizationWordSignIn,
        Obstacle::FolderMissing => Message::CustomizationFailureFolder,
        Obstacle::FolderNoRepository => Message::CustomizationFailureRepository,
        Obstacle::ProgramMissing(program) => return catalog.filled(Message::CustomizationStartProgram, program),
        Obstacle::DockerMissing => Message::CustomizationFailureDockerMissing,
        Obstacle::DockerStopped => Message::CustomizationFailureDockerStopped,
        Obstacle::Unknown(_) => Message::CustomizationFailureStart,
    };
    catalog.text(message).to_owned()
}

/// The word on the button that helps against it.
pub fn way_on(obstacle: &Obstacle) -> Option<Message> {
    Some(match (obstacle.way_on()?, obstacle) {
        (WayOn::Again, Obstacle::NotLetOut { .. }) => Message::CustomizationStartNetworkOpen,
        (WayOn::Again, _) => Message::CommonRetry,
        (WayOn::OtherFolder, _) => Message::CustomizationStartFolder,
        (WayOn::Assistant, Obstacle::Unknown(_)) => Message::CustomizationStartInvestigate,
        (WayOn::Assistant, _) => Message::CustomizationStartHelp,
    })
}

fn amount(fetched: Fetched, catalog: &I18nCatalog) -> String {
    let of = |done: String, all: Option<String>| all.map_or_else(|| done.clone(), |all| format!("{done} / {all}"));
    match fetched {
        Fetched::Bytes(done, all) => of(size_text(done), all.map(size_text)),
        Fetched::Packages(done, all) => {
            catalog.filled(Message::CustomizationStartPackages, &of(done.to_string(), all.map(|all| all.to_string())))
        }
    }
}

/// `start` in the row of its connector. One that is there, or over, is told by the status alone.
pub fn view(start: &Start, catalog: &I18nCatalog) -> Option<StartView> {
    let (line, detail) = match &start.state {
        StartState::Connected | StartState::Over => return None,
        StartState::Preparing(fetched) => {
            let words = catalog.text(Message::CustomizationStartPrepares).to_owned();
            (words, fetched.map(|fetched| amount(fetched, catalog)))
        }
        StartState::Connecting => (catalog.text(Message::CustomizationStartConnects).to_owned(), None),
        StartState::Stopped(obstacle) => (reason(obstacle, catalog), obstacle.detail_in_a_line()),
    };
    let of = &start.of;
    let of = StartRef { folder: of.folder.clone(), connector: of.connector.clone(), attempt: of.attempt.clone() };
    let line = detail.map_or_else(|| line.clone(), |detail| format!("{line} · {detail}"));
    let stopped = start.stopped();
    let stopped = stopped.map(|(at, known)| StoppedView { way_on: way_on(at), details: known.text() });
    Some(StartView { of, line, stopped })
}

/// What the assistant is asked about a start of `connector` that stopped, of which this is `known`, and what goes with
/// that.
pub fn question(connector: &str, known: &Diagnosis, catalog: &I18nCatalog) -> (String, Vec<AttachmentRef>) {
    let asks = catalog.filled(Message::CustomizationStartQuestion, connector);
    let Question { text, file } = known.question(&asks, catalog.text(Message::CustomizationStartInFile));
    let attached = |file: PathBuf| AttachmentRef { filename: Some(ATTACHED.to_owned()), ..file_attachment(&file) };
    (text, file.map(attached).into_iter().collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_extensions::start::StartId;
    use codepuppy_ui::Locale;

    use super::*;

    /// The words of `codepuppy.connectorLaunch` in `zh.ts`, and those the page has for the same reasons elsewhere.
    #[test]
    fn a_start_reads_as_in_the_released_client() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let shown = |state| {
            let [folder, connector, attempt] = ["/work", "notes", "one"].map(String::from);
            view(&Start::new(StartId { folder, connector, attempt }, state), &catalog)
        };
        for (state, line) in [
            (StartState::Preparing(None), "正在准备（首次需要下载运行环境）"),
            (StartState::Preparing(Some(Fetched::Bytes(1_572_864, None))), "正在准备（首次需要下载运行环境） · 1.5 MB"),
            (
                StartState::Preparing(Some(Fetched::Bytes(1_572_864, Some(12 << 20)))),
                "正在准备（首次需要下载运行环境） · 1.5 MB / 12 MB",
            ),
            (
                StartState::Preparing(Some(Fetched::Packages(3, Some(10)))),
                "正在准备（首次需要下载运行环境） · 3 / 10 个包",
            ),
            (StartState::Connecting, "正在连接"),
        ] {
            let start = shown(state).unwrap();
            assert_eq!((start.line.as_str(), start.stopped), (line, None));
        }
        assert_eq!([shown(StartState::Connected), shown(StartState::Over)], [None, None]);

        let words = || String::from("exit 3");
        let out = Obstacle::NotLetOut { host: String::from("registry.npmjs.org"), port: 443 };
        for (obstacle, line, button) in [
            (Obstacle::NotDownloaded(words()), "下载没有完成，检查网络后重试", Some("重试")),
            (out, "需要你批准联网 · registry.npmjs.org:443", Some("打开批准卡片")),
            (Obstacle::KeysMissing(vec![String::from("TOKEN")]), "需要填写密钥 · TOKEN", None),
            (Obstacle::SignIn(String::from("Notes")), "需要登录 · Notes", None),
            (Obstacle::FolderMissing, "工作目录不存在", Some("换文件夹")),
            (Obstacle::FolderNoRepository, "这个文件夹不是 Git 仓库", Some("换文件夹")),
            (Obstacle::ProgramMissing(String::from("uvx")), "需要先安装 uvx", Some("让助手处理")),
            (Obstacle::DockerMissing, "需要先安装 Docker", Some("让助手处理")),
            (Obstacle::DockerStopped, "需要先打开 Docker", Some("让助手处理")),
            (Obstacle::Unknown(words()), "未能启动", Some("让助手排查")),
        ] {
            let start = shown(StartState::Stopped(obstacle)).unwrap();
            let stopped = start.stopped.unwrap();
            assert_eq!((start.line.as_str(), stopped.way_on.map(|word| catalog.text(word))), (line, button));
            assert!(stopped.details.contains(r#""attempt": "one""#), "{}", stopped.details);
        }
    }
}
