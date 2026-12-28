//! Which build of the application this is and what it runs on: what the page 运行环境 says of it, and what copying
//! the version puts on the clipboard for whoever helps. The words and their order are those of the released
//! client (`packages/ui-mac/src/shared/build-identity.ts` and its card 「版本」).

use std::sync::LazyLock;

use codepuppy_contracts::layout::BuildChannel;
use codepuppy_platform::system::version::system_version;
use codepuppy_platform::{HostTarget, host_target};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use feature_settings::VersionView;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What `scripts/native-package/build-candidate.ts` told the build of itself. One made by hand knows none of it.
const COMMIT: Option<&str> = option_env!("CODEPUPPY_NATIVE_COMMIT");
const DATE: Option<&str> = option_env!("CODEPUPPY_NATIVE_DATE");
const ORIGIN: Option<&str> = option_env!("CODEPUPPY_NATIVE_ORIGIN");

/// The version of the engine that comes with the application. It is built from the same tree, of which the
/// released client takes this very line.
static ENGINE: LazyLock<Option<String>> = LazyLock::new(|| {
    let package = include_str!("../../../../../packages/core/package.json");
    let package = serde_json::from_str::<serde_json::Value>(package).ok()?;
    package.get("version")?.as_str().map(str::to_owned)
});

/// The operating system with its version and the processor. It does not change while the application runs.
static SYSTEM: LazyLock<String> = LazyLock::new(|| {
    let system = match host_target() {
        HostTarget::MacOs => "macOS",
        HostTarget::Windows => "Windows",
        HostTarget::Linux => "Linux",
        HostTarget::Other => std::env::consts::OS,
    };
    let version = system_version().map(|version| format!(" {version}")).unwrap_or_default();
    format!("{system}{version} {}", std::env::consts::ARCH.replace("aarch64", "arm64"))
});

/// The version, the channel and the system, as the assistant's diagnosis names them (`ExtensionDiagnosticsReport`).
pub fn diagnosed_build() -> [String; 3] {
    let channel = match crate::bootstrap::BUILD_CHANNEL {
        BuildChannel::Prod => "prod",
        BuildChannel::Dev => "dev",
        BuildChannel::Beta => "beta",
    };
    [VERSION, channel, SYSTEM.as_str()].map(str::to_owned)
}

/// What copying the version puts on the clipboard.
pub fn build_line(locale: Locale) -> String {
    let catalog = I18nCatalog::new(locale);
    let unknown = catalog.text(Message::BuildUnknown);
    let channel = match crate::bootstrap::BUILD_CHANNEL {
        BuildChannel::Prod => Message::BuildProd,
        BuildChannel::Dev => Message::BuildDev,
        BuildChannel::Beta => Message::BuildBeta,
    };
    let origin = if ORIGIN == Some("release") { Message::BuildReleased } else { Message::BuildLocal };
    [
        &format!("Code Puppy {VERSION}"),
        catalog.text(channel),
        COMMIT.unwrap_or(unknown),
        DATE.unwrap_or(unknown),
        catalog.text(origin),
        SYSTEM.as_str(),
    ]
    .join(" · ")
}

/// What the page 运行环境 says of the build. `is_copied` is whether it was put on the clipboard a moment ago.
pub fn version_view(catalog: &I18nCatalog, is_copied: bool) -> VersionView {
    let channel = match crate::bootstrap::BUILD_CHANNEL {
        BuildChannel::Prod => Message::SettingsVersionRelease,
        BuildChannel::Dev => Message::SettingsVersionDevelopment,
        BuildChannel::Beta => Message::BuildBeta,
    };
    VersionView {
        application: format!("{VERSION} · {}", catalog.text(channel)),
        build: DATE.into_iter().chain([SYSTEM.as_str()]).collect::<Vec<_>>().join(" · "),
        engine: ENGINE.clone().unwrap_or_else(|| catalog.text(Message::BuildUnknown).to_owned()),
        is_copied,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The line of the released client, part for part: `formatBuildIdentity` writes 「未知」 for what is not known.
    #[test]
    fn the_copied_line_has_the_parts_of_the_released_client() {
        let line = build_line(Locale::ZhCn);
        let parts: Vec<&str> = line.split(" · ").collect();
        assert_eq!(parts.len(), 6, "{line}");
        assert_eq!(parts[..2], [&format!("Code Puppy {VERSION}"), "开发"], "{line}");
        assert_eq!(parts[2..4], [COMMIT.unwrap_or("未知"), DATE.unwrap_or("未知")], "{line}");
        assert_eq!(parts[4], "本机构建");
        assert_eq!(parts[5], SYSTEM.as_str());
        assert!(build_line(Locale::EnUs).contains(" · dev · "));
    }

    #[test]
    fn the_card_names_the_engine_of_this_tree() {
        let view = version_view(&I18nCatalog::new(Locale::ZhCn), false);
        assert_eq!(view.application, format!("{VERSION} · 开发版"));
        assert_eq!(view.engine.split('.').filter(|part| part.parse::<u32>().is_ok()).count(), 3, "{}", view.engine);
        assert!(view.build.ends_with(SYSTEM.as_str()), "{}", view.build);
        assert!(!SYSTEM.contains("aarch64"), "{}", SYSTEM.as_str());
    }
}
