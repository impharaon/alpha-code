//! Typed message catalog (E4). Every user-visible string the native desktop draws is a
//! [`Message`]: a closed set whose wire keys are the `I18nKey`s pages put in their view trees.
//! Each locale is one exhaustive `match`, so a message without a translation does not compile.
//! The typed helpers map domain reason codes to their messages in one place.

use codepuppy_contracts::entities::I18nKey;
use codepuppy_contracts::models::{ModelSource, PreflightBlockReason, SelectedInvalidReason, SendBlockReason};
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptDelivery};
use codepuppy_contracts::settings::SettingsWriteError;

use crate::Node;
use crate::theme::ThemeChoice;

/// Display languages of the native desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

impl Locale {
    pub const ALL: [Locale; 2] = [Locale::ZhCn, Locale::EnUs];

    /// BCP 47 tag.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    /// The locale for a BCP 47 tag (`zh`, `zh-CN`, `zh-Hans-CN`, `en`, `en-GB`, …), ignoring case
    /// and `_` separators. Traditional Chinese and other languages have no catalog yet.
    pub fn from_tag(tag: &str) -> Option<Locale> {
        let lower = tag.trim().to_ascii_lowercase().replace('_', "-");
        let mut parts = lower.split('-');
        match parts.next() {
            Some("zh") => {
                let rest: Vec<&str> = parts.collect();
                let traditional = rest.iter().any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo"));
                (!traditional).then_some(Locale::ZhCn)
            }
            Some("en") => Some(Locale::EnUs),
            _ => None,
        }
    }

    /// The first supported locale among the system's preferred languages, else Simplified Chinese.
    pub fn negotiate<'a>(preferred: impl IntoIterator<Item = &'a str>) -> Locale {
        preferred.into_iter().find_map(Locale::from_tag).unwrap_or_default()
    }
}

macro_rules! messages {
    ($($(#[$meta:meta])* $name:ident = $key:literal { zh: $zh:literal, en: $en:literal })+) => {
        /// A user-visible message. Its [`Message::key`] is the `I18nKey` pages reference.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Message {
            $($(#[$meta])* $name,)+
        }

        impl Message {
            /// Every message, in declaration order.
            pub const ALL: &'static [Message] = &[$(Message::$name,)+];

            /// Wire key referenced by view trees (`domain.part` form).
            pub const fn key(self) -> &'static str {
                match self {
                    $(Self::$name => $key,)+
                }
            }

            const fn zh_cn(self) -> &'static str {
                match self {
                    $(Self::$name => $zh,)+
                }
            }

            const fn en_us(self) -> &'static str {
                match self {
                    $(Self::$name => $en,)+
                }
            }
        }
    };
}

messages! {
    // ── navigation ──────────────────────────────────────────────────────────────────────
    NavConversation = "nav.conversation" { zh: "对话", en: "Chat" }
    NavModels = "nav.models" { zh: "模型", en: "Models" }
    NavSettings = "nav.settings" { zh: "设置", en: "Settings" }
    NavLabel = "nav.label" { zh: "主导航", en: "Main navigation" }
    StatusReady = "app.status.ready" { zh: "已就绪", en: "Ready" }
    StatusFollowupQueue = "app.status.followup-queue" {
        zh: "回答进行中继续发送：排队",
        en: "Sending while answering: queue"
    }
    StatusFollowupSteer = "app.status.followup-steer" {
        zh: "回答进行中继续发送：插入",
        en: "Sending while answering: steer"
    }

    // ── models ──────────────────────────────────────────────────────────────────────────
    ModelsPickerOpen = "models.picker.open" { zh: "选择模型", en: "Choose model" }
    ModelsListLabel = "models.list.label" { zh: "可用模型", en: "Available models" }
    ModelsPreflightNotReady = "models.preflight.not-ready" {
        zh: "正在获取模型清单，稍候即可发送",
        en: "Loading models. You can send in a moment."
    }
    ModelsPreflightNeedsLogin = "models.preflight.needs-login" {
        zh: "登录解锁 Code Puppy 模型",
        en: "Sign in to unlock Code Puppy models"
    }
    ModelsPreflightNothingUsable = "models.preflight.nothing-usable" {
        zh: "暂无可用模型。登录 Code Puppy，或在设置中接入自带密钥的服务",
        en: "No model is available. Sign in to Code Puppy or add your own key in Settings."
    }
    ModelsPreflightByokNotRegistered = "models.preflight.byok-not-registered" {
        zh: "自带密钥的模型尚未就绪，请在设置中检查密钥",
        en: "Your own-key model isn’t ready yet. Check its key in Settings."
    }
    ModelsSelectedNeedsLogin = "models.selected.needs-login" {
        zh: "需登录后使用，已暂停",
        en: "Requires sign-in and is paused"
    }
    ModelsSelectedNeedsCredit = "models.selected.needs-credit" {
        zh: "需会员或钱包余额，已暂停。可在 Code Puppy 账户中开通会员或充值",
        en: "Requires membership or wallet balance and is paused. Get one in your Code Puppy account."
    }
    ModelsSelectedProviderGone = "models.selected.provider-gone" {
        zh: "对应节点或模型已不可用，已暂停",
        en: "Its endpoint or model is unavailable and paused"
    }
    ModelsSendNoModel = "models.send.no-model" {
        zh: "暂无可发送的模型，请先选择一个模型",
        en: "There is no model to send with. Choose a model first."
    }
    ModelsSourcePlatform = "models.source.platform" { zh: "Code Puppy 模型", en: "Code Puppy models" }
    ModelsSourceByok = "models.source.byok" { zh: "国内直连 · 自带密钥", en: "Direct providers · your own key" }
    ModelsSourceCustom = "models.source.custom" { zh: "自定义节点", en: "Custom endpoint" }

    // ── settings ────────────────────────────────────────────────────────────────────────
    SettingsTitle = "settings.title" { zh: "设置", en: "Settings" }
    SettingsFollowupLabel = "settings.followup.label" { zh: "回答进行中继续发送", en: "Send while answering" }
    SettingsFollowupQueue = "settings.followup.queue" { zh: "排队", en: "Queue" }
    SettingsFollowupSteer = "settings.followup.steer" { zh: "插入", en: "Steer" }
    SettingsFontSizeLabel = "settings.font-size.label" { zh: "字号", en: "Font size" }
    SettingsThemeLabel = "settings.theme.label" { zh: "浅色与深色", en: "Light and dark" }
    SettingsThemeSystem = "settings.theme.system" { zh: "跟随系统", en: "Match system" }
    SettingsThemeLight = "settings.theme.light" { zh: "浅色", en: "Light" }
    SettingsThemeDark = "settings.theme.dark" { zh: "深色", en: "Dark" }
    SettingsAutoSaveLabel = "settings.auto-save.label" { zh: "自动保存", en: "Auto-save" }
    SettingsNewChatModelLabel = "settings.new-chat-model.label" { zh: "新对话默认模型", en: "Default model for new chats" }
    SettingsNewChatModelAutomatic = "settings.new-chat-model.automatic" { zh: "自动", en: "Automatic" }
    SettingsRepair = "settings.repair" { zh: "修复设置文件", en: "Repair settings file" }
    SettingsHealthUiInvalid = "settings.health.ui-invalid" {
        zh: "设置文件里的界面偏好无效，其余设置照常可用。修复会先备份原文件，再恢复默认偏好",
        en: "The interface preferences in the settings file are invalid; other settings still work. Repair backs up the file first, then restores the default preferences."
    }
    SettingsHealthCorrupt = "settings.health.corrupt" {
        zh: "设置文件已损坏，暂时使用默认值。修复会先备份原文件，再重建设置文件",
        en: "The settings file is damaged and defaults are in use. Repair backs up the file first, then rebuilds it."
    }
    SettingsErrorInvalidInput = "settings.error.invalid-input" {
        zh: "这个值无效，没有保存",
        en: "That value is invalid and wasn’t saved."
    }
    SettingsErrorReadFailed = "settings.error.read-failed" {
        zh: "读不到当前设置，没有保存，请稍后重试",
        en: "Couldn’t read the current settings, so nothing was saved. Try again."
    }
    SettingsErrorRevisionConflict = "settings.error.revision-conflict" {
        zh: "设置已在其他窗口修改，请确认后重新保存",
        en: "Settings changed in another window. Review and save again."
    }
    SettingsErrorWriteFailed = "settings.error.write-failed" {
        zh: "没有保存下来，请重试",
        en: "Couldn’t save. Try again."
    }

    // ── workspace, account, customization ───────────────────────────────────────────────
    WorkspaceChoose = "workspace.choose" { zh: "选择工作目录", en: "Choose a folder" }
    AccountSignIn = "account.sign-in" { zh: "登录 Code Puppy", en: "Sign in to Code Puppy" }
    CustomizationEmpty = "customization.empty" { zh: "还没有安装扩展", en: "No extensions installed yet" }
    CustomizationPackagesLabel = "customization.packages.label" { zh: "已安装的扩展", en: "Installed extensions" }

    // ── conversation ────────────────────────────────────────────────────────────────────
    ConversationComposerLabel = "conversation.composer.label" { zh: "输入消息", en: "Message" }
    ConversationComposerPlaceholder = "conversation.composer.placeholder" {
        zh: "问点什么，输入 / 调命令，@ 引用上下文…",
        en: "Ask anything, type / for commands, @ to add context…"
    }
    ConversationSend = "conversation.send" { zh: "发送", en: "Send" }
    ConversationSendQueue = "conversation.send-queue" { zh: "排队发送", en: "Send to queue" }
    ConversationSendSteer = "conversation.send-steer" { zh: "插入发送", en: "Steer now" }
    ConversationReconcileNow = "conversation.reconcile" { zh: "核实发送结果", en: "Check whether it was sent" }
    ConversationEngineOffline = "conversation.engine-offline" {
        zh: "引擎尚未连接，草稿已保留，没有发送",
        en: "The engine isn’t connected yet. Your draft is kept and nothing was sent."
    }
    ConversationRejectedConflict = "conversation.rejected.conflict" {
        zh: "会话状态已变化，这条消息没有发送，草稿已保留",
        en: "The session changed, so this message wasn’t sent. Your draft is kept."
    }
    ConversationRejectedInvalid = "conversation.rejected.invalid" {
        zh: "这条消息无法发送，草稿已保留，请检查内容后重试",
        en: "This message couldn’t be sent. Your draft is kept; check it and try again."
    }
    ConversationRejectedSessionGone = "conversation.rejected.session-gone" {
        zh: "这个会话已不存在，草稿已保留，可在新会话中发送",
        en: "This session no longer exists. Your draft is kept; send it in a new session."
    }
    ConversationRejectedSelection = "conversation.rejected.selection" {
        zh: "所选模型或助手不可用，这条消息没有发送，草稿已保留",
        en: "The selected model or agent isn’t available, so this message wasn’t sent. Your draft is kept."
    }
    ConversationReconciling = "conversation.reconciling" {
        zh: "暂未核实刚才的发送是否已受理，输入内容已保留，不会自动重发",
        en: "Not yet confirmed whether your last message was accepted. Your draft is kept and won’t be resent automatically."
    }
    ConversationReconcileTransport = "conversation.reconcile.transport" {
        zh: "网络中断，正在只读核实这条消息",
        en: "The connection dropped. Checking this message without resending it."
    }
    ConversationReconcileTimeout = "conversation.reconcile.timeout" {
        zh: "请求超时，正在只读核实这条消息",
        en: "The request timed out. Checking this message without resending it."
    }
    ConversationReconcileServerError = "conversation.reconcile.server-error" {
        zh: "服务暂时出错，正在只读核实这条消息",
        en: "The service had an error. Checking this message without resending it."
    }
    ConversationReconcileDurabilityUnconfirmed = "conversation.reconcile.durability-unconfirmed" {
        zh: "消息可能已保存但未确认，正在只读核实",
        en: "The message may be saved but isn’t confirmed yet. Checking without resending it."
    }

    // ── commands ────────────────────────────────────────────────────────────────────────
    CommandThemeToggle = "command.theme.toggle" { zh: "切换浅色与深色", en: "Toggle light and dark" }
}

impl Message {
    /// The message whose wire key is `key`.
    pub fn from_key(key: &str) -> Option<Message> {
        Self::ALL.iter().copied().find(|message| message.key() == key)
    }

    pub const fn model_source(source: ModelSource) -> Message {
        match source {
            ModelSource::Platform => Self::ModelsSourcePlatform,
            ModelSource::Byok => Self::ModelsSourceByok,
            ModelSource::Custom => Self::ModelsSourceCustom,
        }
    }

    pub const fn selected_invalid(reason: SelectedInvalidReason) -> Message {
        match reason {
            SelectedInvalidReason::NeedsLogin => Self::ModelsSelectedNeedsLogin,
            SelectedInvalidReason::NeedsCredit => Self::ModelsSelectedNeedsCredit,
            SelectedInvalidReason::ProviderGone => Self::ModelsSelectedProviderGone,
        }
    }

    /// The message for why a send cannot go out: the kept selection's reason, the preflight's,
    /// or that there is no model at all.
    pub const fn send_block(reason: SendBlockReason) -> Message {
        match reason {
            SendBlockReason::Selected(reason) => Self::selected_invalid(reason),
            SendBlockReason::Preflight(reason) => Self::preflight(reason),
            SendBlockReason::NoModel => Self::ModelsSendNoModel,
        }
    }

    pub const fn preflight(reason: PreflightBlockReason) -> Message {
        match reason {
            PreflightBlockReason::NotReady => Self::ModelsPreflightNotReady,
            PreflightBlockReason::PlatformNeedsLogin => Self::ModelsPreflightNeedsLogin,
            PreflightBlockReason::NothingUsable => Self::ModelsPreflightNothingUsable,
            PreflightBlockReason::ByokNotRegistered => Self::ModelsPreflightByokNotRegistered,
        }
    }

    pub const fn followup(delivery: PromptDelivery) -> Message {
        match delivery {
            PromptDelivery::Queue => Self::SettingsFollowupQueue,
            PromptDelivery::Steer => Self::SettingsFollowupSteer,
        }
    }

    pub const fn theme_choice(choice: ThemeChoice) -> Message {
        match choice {
            ThemeChoice::System => Self::SettingsThemeSystem,
            ThemeChoice::Light => Self::SettingsThemeLight,
            ThemeChoice::Dark => Self::SettingsThemeDark,
        }
    }

    pub const fn settings_error(error: SettingsWriteError) -> Message {
        match error {
            SettingsWriteError::InvalidInput => Self::SettingsErrorInvalidInput,
            SettingsWriteError::ReadFailed => Self::SettingsErrorReadFailed,
            SettingsWriteError::RevisionConflict => Self::SettingsErrorRevisionConflict,
            SettingsWriteError::WriteFailed => Self::SettingsErrorWriteFailed,
        }
    }

    /// The status line naming the follow-up delivery in effect.
    pub const fn status_followup(delivery: PromptDelivery) -> Message {
        match delivery {
            PromptDelivery::Queue => Self::StatusFollowupQueue,
            PromptDelivery::Steer => Self::StatusFollowupSteer,
        }
    }

    /// The explicit send control for `delivery`.
    pub const fn send_with(delivery: PromptDelivery) -> Message {
        match delivery {
            PromptDelivery::Queue => Self::ConversationSendQueue,
            PromptDelivery::Steer => Self::ConversationSendSteer,
        }
    }

    /// Alert shown when the engine definitely refused a submission; the draft is kept.
    pub const fn send_rejected(error: DefiniteSendError) -> Message {
        match error {
            DefiniteSendError::Conflict => Self::ConversationRejectedConflict,
            DefiniteSendError::InvalidRequest => Self::ConversationRejectedInvalid,
            DefiniteSendError::SessionNotFound => Self::ConversationRejectedSessionGone,
            DefiniteSendError::SelectionFailed => Self::ConversationRejectedSelection,
        }
    }

    /// Banner shown while an ambiguous submission is reconciled read-only.
    pub const fn reconciling(cause: AmbiguousCause) -> Message {
        match cause {
            AmbiguousCause::Transport => Self::ConversationReconcileTransport,
            AmbiguousCause::Timeout => Self::ConversationReconcileTimeout,
            AmbiguousCause::ServerError => Self::ConversationReconcileServerError,
            AmbiguousCause::DurabilityUnconfirmed => Self::ConversationReconcileDurabilityUnconfirmed,
        }
    }
}

/// The catalog of one locale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct I18nCatalog {
    locale: Locale,
}

impl I18nCatalog {
    pub const fn new(locale: Locale) -> Self {
        Self { locale }
    }

    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// Text of `message` in this locale.
    pub const fn text(&self, message: Message) -> &'static str {
        match self.locale {
            Locale::ZhCn => message.zh_cn(),
            Locale::EnUs => message.en_us(),
        }
    }

    /// Text of a typed key, `None` when no message has that key.
    pub fn resolve(&self, key: &I18nKey) -> Option<&'static str> {
        self.resolve_str(key.as_str())
    }

    /// Text of a raw key, `None` when no message has that key.
    pub fn resolve_str(&self, key: &str) -> Option<&'static str> {
        Message::from_key(key).map(|message| self.text(message))
    }

    /// Text of a raw key, or the key itself so a missing translation stays visible.
    pub fn text_or_key(&self, key: &'static str) -> &'static str {
        self.resolve_str(key).unwrap_or(key)
    }

    /// The body font size as shown next to the font size control.
    pub fn font_size_value(&self, font_size: u32) -> String {
        match self.locale {
            Locale::ZhCn => format!("{font_size} 磅"),
            Locale::EnUs => format!("{font_size} pt"),
        }
    }

    /// The new-chat default model: empty means automatic, otherwise its `provider/model` name.
    pub fn new_chat_default(&self, configured: &str) -> String {
        let configured = configured.trim();
        if configured.is_empty() {
            self.text(Message::SettingsNewChatModelAutomatic).to_owned()
        } else {
            configured.to_owned()
        }
    }

    /// Every message key in `node` that this catalog cannot resolve, in tree order.
    pub fn missing_keys(&self, node: &Node) -> Vec<&'static str> {
        let mut missing = Vec::new();
        self.collect_missing(node, &mut missing);
        missing
    }

    fn collect_missing(&self, node: &Node, missing: &mut Vec<&'static str>) {
        let message = match node {
            Node::Column { children, .. } => {
                children.iter().for_each(|child| self.collect_missing(child, missing));
                None
            }
            Node::Text { .. } => None,
            Node::Heading { message, .. }
            | Node::Notice { message, .. }
            | Node::Alert { message, .. }
            | Node::Button { message, .. }
            | Node::Switch { message, .. }
            | Node::Textbox { message, .. } => Some(*message),
            Node::Listbox { message, choices, .. } => {
                if self.resolve_str(message).is_none() {
                    missing.push(message);
                }
                for key in choices.iter().filter_map(crate::Choice::message_key) {
                    if self.resolve_str(key).is_none() {
                        missing.push(key);
                    }
                }
                None
            }
        };
        if let Some(key) = message.filter(|key| self.resolve_str(key).is_none()) {
            missing.push(key);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_message_key_is_a_unique_valid_i18n_key_with_both_translations() {
        let mut keys = BTreeSet::new();
        for &message in Message::ALL {
            assert!(I18nKey::new(message.key()).is_ok(), "{message:?}");
            assert!(keys.insert(message.key()), "duplicate key {}", message.key());
            for locale in Locale::ALL {
                let text = I18nCatalog::new(locale).text(message);
                assert!(!text.trim().is_empty(), "{message:?} {locale:?}");
            }
            assert_eq!(Message::from_key(message.key()), Some(message));
        }
    }

    #[test]
    fn catalog_text_carries_no_upstream_brand_or_billing_wording() {
        for &message in Message::ALL {
            for locale in Locale::ALL {
                let text = I18nCatalog::new(locale).text(message).to_lowercase();
                assert!(!text.contains("opencode"), "{message:?} {locale:?}");
                assert!(!text.contains("chatgpt plan"), "{message:?} {locale:?}");
                assert!(
                    !text.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "zen"),
                    "{message:?} {locale:?}"
                );
            }
        }
    }

    #[test]
    fn typed_helpers_resolve_domain_codes_in_both_locales() {
        let zh = I18nCatalog::new(Locale::ZhCn);
        let en = I18nCatalog::new(Locale::EnUs);
        assert_eq!(zh.text(Message::model_source(ModelSource::Byok)), "国内直连 · 自带密钥");
        assert_eq!(en.text(Message::model_source(ModelSource::Platform)), "Code Puppy models");
        assert!(zh.text(Message::selected_invalid(SelectedInvalidReason::NeedsCredit)).contains("Code Puppy 账户"));
        assert_eq!(Message::preflight(PreflightBlockReason::NotReady).key(), "models.preflight.not-ready");
        assert_eq!(zh.text(Message::followup(PromptDelivery::Steer)), "插入");
        assert_eq!(en.text(Message::theme_choice(ThemeChoice::System)), "Match system");
        assert_eq!(
            Message::settings_error(SettingsWriteError::RevisionConflict).key(),
            "settings.error.revision-conflict"
        );
        assert_eq!(Message::reconciling(AmbiguousCause::Timeout).key(), "conversation.reconcile.timeout");
        assert_eq!(zh.font_size_value(16), "16 磅");
        assert_eq!(en.new_chat_default("  "), "Automatic");
        assert_eq!(zh.new_chat_default("deepseek/chat"), "deepseek/chat");
        assert_eq!(zh.text_or_key("nowhere.key"), "nowhere.key");
        assert_eq!(en.resolve(&I18nKey::new("conversation.send").unwrap()), Some("Send"));
    }

    #[test]
    fn locale_negotiation_prefers_supported_tags() {
        assert_eq!(Locale::from_tag("zh-Hans-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_tag("zh_TW"), None);
        assert_eq!(Locale::from_tag("EN-gb"), Some(Locale::EnUs));
        assert_eq!(Locale::negotiate(["fr-FR", "en-US", "zh-CN"]), Locale::EnUs);
        assert_eq!(Locale::negotiate(["ja"]), Locale::ZhCn);
    }

    #[test]
    fn feature_message_keys_used_in_view_trees_resolve() {
        // Keys the seven feature pages put into their trees today.
        let used = [
            "models.picker.open",
            "models.list.label",
            "models.preflight.not-ready",
            "models.preflight.needs-login",
            "models.preflight.nothing-usable",
            "models.preflight.byok-not-registered",
            "settings.title",
            "settings.followup.label",
            "settings.error.invalid-input",
            "settings.error.read-failed",
            "settings.error.revision-conflict",
            "settings.error.write-failed",
            "customization.empty",
            "customization.packages.label",
            "workspace.choose",
            "account.sign-in",
            "conversation.composer.label",
            "conversation.send",
            "conversation.reconciling",
        ];
        let catalog = I18nCatalog::new(Locale::ZhCn);
        for key in used {
            assert!(catalog.resolve_str(key).is_some(), "{key}");
        }
        let tree = Node::Column {
            key: "probe/root",
            children: vec![
                Node::Heading { key: "probe/title", message: "settings.title" },
                Node::Notice { key: "probe/missing", message: "probe.untranslated" },
            ],
        };
        assert_eq!(catalog.missing_keys(&tree), ["probe.untranslated"]);
    }
}
