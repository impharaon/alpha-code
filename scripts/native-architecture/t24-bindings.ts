// What binds a row of `t24-parity-manifest.json` to its id.
//
// The manifest says for every published surface, entry point, component and authority what stands for it here and how that is
// known. Every such claim can be true of something and still sit in the wrong row, so each is held to the row it stands in: here
// is, for each id, the native name that does it, the words by which a test shows that it drove that, and the word its reason has to
// be about. `verify-t24-parity.ts` reads all of them in the sources: the name is defined in a cited file of the owner crate, a
// cited test says one of the words in the code it runs, and the live names an id covers are the ones of its own pattern. A row that
// carries what belongs to another one disagrees with this file, or with a source, whichever field was moved.
//
// When the product changes, both are changed: the manifest says what is true now, and this file why that is about the same thing.
import type { PLAN_COMPONENTS, UPSTREAM_GROUPS } from "./verify-t24-parity"

/** The texts of a row that give a reason. */
export type Reason = "gap" | "justification" | "closure" | "hold" | "correction"
export type Binding = {
  /** The native name that does it, defined in the owner crate. For a row without a counterpart, a name the native desktop does not have. */
  action: string
  /** What a cited test says when it drives it: a control of a page, a request, a call. `action` always counts. */
  seen: string[]
  /** What the native desktop would have if it did the part that is missing. Whoever adds one has to say so in the row. */
  absent?: string[]
  /** The word each of its reasons has to say. A reason without one is about something else, or about nothing. */
  says?: Partial<Record<Reason, string>>
  /** The live names it stands for: IPC channels and published files, menu entries and shortcuts, callbacks. Left out: its own id. */
  published?: RegExp
  /** The ids of the native commands it runs. Left out: its own id. */
  native?: RegExp
}

export const SURFACES: Record<string, Binding> = {
  "route.home": { action: "Surface::Models", seen: ["NoWorkspace"], says: { gap: "首页" } },
  "route.directory": { action: "DeepLinkRoute", seen: ["codepuppy://", "workspace/directory"] },
  "route.session-admission": { action: "SessionService", seen: ["codepuppy://chat"] },
  "route.new-session": { action: "NEW_CHAT", seen: ["begin_chat"], says: { gap: "新建对话" } },
  "route.session": { action: "dock_node", seen: ["COMPOSER"], says: { gap: "并排" } },
  "shell.sidebar": {
    action: "NavTab",
    seen: ["tab_key", "Surface::ALL"],
    absent: ["rename_session", "delete_session"],
    says: { gap: "会话树" },
  },
  "overlay.onboarding": {
    action: "launch_config",
    seen: ["NoWorkspace", "prepare_channel_root"],
    says: { justification: "引导" },
  },
  "overlay.extensions": { action: "CustomizationChannel", seen: ["customization/"], says: { gap: "定制中心" } },
  "overlay.automations": { action: "CREATE_COMMAND", seen: ["automation/task"], says: { gap: "每日定时" } },
  "inline.composer": {
    action: "COMPOSER",
    seen: ["TIER_BUTTON", "ATTACHMENT_INPUT", "attachment_input"],
    absent: ["SlashCommand", "NSOpenPanel"],
    says: { gap: "斜杠命令" },
  },
  "overlay.model-picker": {
    action: "PickerAction",
    seen: ["models/picker", "models/badge", "choose_model", "view_picker"],
    says: { gap: "选择器" },
  },
  "inline.timeline": {
    action: "TimelineItemView",
    seen: ["conversation/item-"],
    absent: ["pulldown_cmark"],
    says: { gap: "Markdown" },
  },
  "overlay.settings": { action: "SettingsSectionTab", seen: ["settings/tab-"], says: { gap: "九个分区" } },
  "overlay.session-search": { action: "chats_in", seen: ["CHAT_SEARCH"], says: { gap: "搜索" } },
  "inline.permission": { action: "InlineApprovalView", seen: ["conversation/approval"] },
  "overlay.dialog": {
    action: "ApprovalBanner",
    seen: ["settings/clear-data", "ClearData", "conversation/approval"],
    absent: ["DialogNode", "ConfirmDialog"],
    says: { gap: "没有对话框" },
  },
  "boot.recovery": { action: "quarantine_corrupt", seen: ["Repair", "repaired"], says: { gap: "恢复窗口" } },
  "inline.surface-recovery": {
    action: "window_error",
    seen: ["WINDOW_ERROR_KEY", "LazyEngine", "engine_lost"],
    says: { gap: "页面恢复" },
  },
  "dev.surface-map": { action: "Surface", seen: [], says: { justification: "界面地图" } },
}

/** `published` holds the channels of the capability, every live one in exactly one row, and the published files of one without. */
export const IPC: Record<string, Binding> = {
  "ipc.account": {
    action: "AccountService",
    seen: ["account/", "sign_in"],
    says: { gap: "余额", justification: "auth-set-mode" },
    published: /^(codepuppy-endpoints|auth-.+|account-(refresh|summary)|cloud-account-status)$/,
  },
  "ipc.cloud": {
    action: "CloudToolCall",
    seen: ["DispatchOutcome", "cloud_dispatch", "CloudDispatch", "GENERATE"],
    absent: ["quick_look", "cloud_git_diff"],
    says: { gap: "云端任务" },
    published:
      /^(codepuppy-moderation-check|cloud-(?!account-status$|open-billing-page$).+|run-artifacts?-.+|activity-.+)$/,
  },
  "ipc.wallet": {
    action: "PlatformWebSurfaceBackend",
    seen: ["open_wallet", "account/wallet"],
    absent: ["WKWebView", "WebView2"],
    says: { gap: "WalletSession" },
    published: /^(cloud-open-billing-page|account-(transactions|daily-usage))$/,
  },
  "ipc.models": {
    action: "decode_model_catalog_v4",
    seen: ["choose_model", "catalog_bytes", "platform_catalog", "check_send"],
    says: { gap: "保留旧目录" },
    published: /^(models-.+|codepuppy-catalog-.+)$/,
  },
  "ipc.byok": {
    action: "ByokKeyTable",
    seen: ["models/byok-", "ByokKeyStatus"],
    absent: ["test_provider", "provider_test"],
    says: { gap: "末四位" },
    published: /^providers-(set-key|remove-key|key-status|test-saved)$/,
  },
  "ipc.custom-providers": {
    action: "CustomProvidersV1",
    seen: ["models/custom-", "CustomProviderEdit"],
    absent: ["probe_provider"],
    says: { gap: "自定义端点" },
    published: /^providers-(add|list-custom|remove|test)$/,
  },
  "ipc.session": {
    action: "chats_in",
    seen: ["CHAT_SEARCH", "ListedChat", "open_chat_session"],
    absent: ["session_stats", "export_session", "UNUserNotificationCenter"],
    says: { gap: "八个通道" },
    published: /^(session-.+|plugin-session-.+|show-notification|parse-markdown)$/,
  },
  "ipc.turn": {
    action: "EngineControl",
    seen: ["conversation_action", "ATTACH", "COMPOSER"],
    says: { gap: "附件", justification: "读取令牌" },
    published: /^(composer-.+|open-file-picker|(read|release)-picked-files?|read-clipboard-image)$/,
  },
  "ipc.elicitation": {
    action: "settle_elicitation",
    seen: ["ELICITATION_SUBMIT", "ElicitationView"],
    says: { gap: "表单" },
    published: /elicitation\.ts$/,
  },
  "ipc.archive": {
    action: "ArchiveTurn",
    seen: ["archive_turn", "transcript", "not-archived"],
    says: { gap: "归档" },
    published: /\/chat-archive-/,
  },
  "ipc.permissions": {
    action: "CapabilityRulesDocument",
    seen: ["persist_rules_in", "conversation/approval"],
    absent: ["tool_inventory", "SessionGrantView"],
    says: { gap: "收回规则" },
    published: /^(tool-policy-.+|ext-session-grant.*)$/,
  },
  "ipc.tier": {
    action: "PermissionTier",
    seen: ["TIER_BUTTON"],
    published: /\/(composer-state|codepuppy-config-injection)\.ts$/,
  },
  "ipc.fence": {
    action: "decide_directory_write",
    seen: ["unfence", "WriteProbe", "LiveFence", "compile_seatbelt_profile", "fence-revision", "unsandboxed"],
    says: { gap: "围栏", justification: "围栏改版" },
    published: /^(directory-.+|workspace-writ.+)$/,
  },
  "ipc.egress": {
    action: "EgressPolicy",
    seen: ["EgressDesk", "EgressProxyHost", "forget_site"],
    says: { gap: "已允许的网站", justification: "渲染进程" },
    published: /^network-egress-/,
  },
  "ipc.cua": {
    action: "ComputerUsePolicy",
    seen: ["ComputerUse", "computer_use"],
    says: { gap: "屏幕" },
    published: /\/cua-daemon-host\.ts$/,
  },
  "ipc.workspace": {
    action: "WorkspaceRegistry",
    seen: ["workspace/directory", "workspace/choose", "drop_paths", "OpenDirectory", "last_active_workspace"],
    absent: ["install_wsl", "default_workspace"],
    says: { gap: "默认工作区" },
    published:
      /^(open-directory-picker|workspace-open-record|codepuppy-workspace-.+|codepuppy-engine-internal-directories|wsl-servers-.+)$/,
  },
  "ipc.files": {
    action: "PlatformPreviewReader",
    seen: ["FILES_KEY", "SaveFile", "workspace/file"],
    absent: ["NSWorkspace", "installed_editors", "reveal_file"],
    says: { gap: "访达" },
    published:
      /^(workspace-file-.+|save-file-picker|check-app-exists|resolve-app-path|installed-editors|open-(path|link))$/,
  },
  "ipc.diff": {
    action: "WorkspaceGit",
    seen: ["workspace/hunks", "porcelain"],
    says: { gap: "Git 改动" },
    published: /\/review-turn-diffs\.ts$/,
  },
  "ipc.terminal": {
    action: "SystemPtySupervisor",
    seen: ["workspace/terminal-", "WayOut", "PtySize"],
    says: { gap: "终端" },
    published: /\/terminal-rail-panel\.tsx$/,
  },
  "ipc.memory": {
    action: "MemoryScope",
    seen: ["SaveMemory"],
    says: { gap: "记忆" },
    published: /^memory-/,
  },
  "ipc.preview": {
    action: "PreviewService",
    seen: ["preview_pane", "workspace/preview", "PreviewResourceRef"],
    says: { gap: "运行产物", justification: "系统网页视图" },
    published: /^rail-preview-(?!plan$|open-high-fidelity$)/,
  },
  "ipc.office": {
    action: "OfficeRendition",
    seen: ["convert_office", "docx", "deck.pptx", "workspace/preview-pages"],
    says: { gap: "PowerPoint" },
    published: /^(rail-preview-(plan|open-high-fidelity)|ext-office-runtime)$/,
  },
  "ipc.raster": {
    action: "decode_picture",
    seen: ["RasterImage", "workspace/preview-picture"],
    absent: ["write_clipboard", "set_clipboard"],
    says: { gap: "WebP" },
    published: /^(image-action|write-clipboard)$/,
  },
  "ipc.web-surface": {
    action: "HtmlPreviewSandbox",
    seen: ["PreviewSurfaces", "McpAppSandbox", "SurfacePlacement"],
    absent: ["WKWebView", "WebView2"],
    says: { gap: "HtmlPreviewSandbox" },
    published: /^(native-view-|html-preview-|mcp-app-|mcp-view-)/,
  },
  "ipc.extensions": {
    action: "HostCodeSupervisor",
    seen: ["customization/", "PackagesDb", "unserved_shell", "PackageManagerReply"],
    absent: ["residuals_check", "list_generations"],
    says: { gap: "代次回滚", justification: "ext-factory-skill-ids" },
    published:
      /^(extensions-(status|diagnostics)|extension-storage-.+|ext-(installed-.+|entity-detail|set-.+|package-authorization|save-package-secrets|list-.+|uninstall-.+|advisory-active|trust-check|inventory-view|config-health|host-code-.+|reload-request|journal-.+|factory-skill-ids|check-runtime|native-sources|read-builtin-skill|rollback|project-residuals-.+)|builtin-.+|runtimes-.+)$/,
  },
  "ipc.hub-install": {
    action: "CatalogTrustV1",
    seen: ["customization/request", "CatalogSource"],
    says: { gap: "目录验签", justification: "渲染进程" },
    published:
      /^(ext-hub-.+|ext-remote-catalog|ext-install-(package|catalog)|extensions-install|ext-package-(installed|detail)|ext-seed-browse|ext-curation-blob|ext-check-package-updates)$/,
  },
  "ipc.local-import": {
    action: "LocalFile",
    seen: ["import_file", "customization/import-", "IMPORT_KEY"],
    absent: ["discover_external", "external_candidate"],
    says: { gap: "按路径导入" },
    published:
      /^(ext-import-agent-.+|ext-install-from-source|extensions-(import-selected|discover-external)-candidates|ext-prepare-plugin-source|ext-preflight-package-source|ext-sources-search.*)$/,
  },
  "ipc.connectors": {
    action: "ConnectionState",
    seen: ["credentials_of", "EngineConnectors", "AuthorizationRequest", "mcpServers"],
    absent: ["McpTask", "mcp_task"],
    says: { gap: "OAuth", justification: "登录由宿主" },
    published:
      /^(extensions-(reconnect|track-oauth-attempt|report-oauth-failure|cancel-prerequisite|save-credentials|reset-oauth-client)|connector-launch-.+|ext-(persist|remove)-mcp|mcp-(tasks|task-.+|tool-.+))$/,
  },
  "ipc.lsp": {
    action: "PackageLanguageOpen",
    seen: ["codepuppy.package.lsp.open"],
    says: { gap: "语言服务" },
    published: /\/codepuppy-sidecar-messages\.ts$/,
  },
  "ipc.skill-consent": {
    action: "SkillConsents",
    seen: ["SkillPrompt", "SkillConsent"],
    says: { justification: "渲染进程" },
    published: /^mcp-skill-consent/,
  },
  "ipc.automations": {
    action: "ScheduleSpec",
    seen: ["automation/new-", "automation/task"],
    absent: ["pause_all", "CloudSchedule", "SMAppService"],
    says: { gap: "cron", justification: "渲染进程" },
    published: /^(automations-(list|save|edit|delete|toggle|pause-all|login-item|nl-llm|cloud-sync)|automation-event)$/,
  },
  "ipc.runner": {
    action: "AutomationService",
    seen: ["publish_unattended", "run_due_work", "poll_automation_schedule", "start_background_schedule_ticker"],
    absent: ["SMAppService", "schtasks", "launchctl"],
    says: { gap: "launchd", justification: "共用一个引擎" },
    published: /^(automations-(run-now|stop|recheck)|automation-engine-connection)$/,
  },
  "ipc.settings": {
    action: "SettingsService",
    seen: ["settings/tab-", "patch_updater", "codepuppy://settings"],
    absent: ["check_for_updates", "zoom_factor"],
    says: { gap: "设置读写", justification: "键值桥" },
    published:
      /^(settings-.+|consume-initial-deep-links|deep-link|acknowledge-deep-links|menu-command|popup-app-menu|run-desktop-menu-action|recovery-.+|STARTUP_TIMELINE_CHANNEL|kill-sidecar|sidecar-generation.*|await-initialization|[gs]et-(default-server-url|display-backend|zoom-factor|pinch-zoom-enabled)|store-.+|get-window-.+|set-window-focus|show-window|set-(titlebar|background-color)|relaunch|codepuppy-(environment|surface-failure|recovery-incident|contract-.+)|record-fatal-renderer-error|updater-.+|app-version|build-identity|(pinch-)?zoom-.+-changed|zoom-factor-changed)$/,
  },
  "ipc.wipe": {
    action: "DataRootWiper",
    seen: ["ClearLevel", "ClearData", "settings/clear-data"],
    absent: ["storage_usage"],
    says: { gap: "清空数据根" },
    published: /^storage-usage$|\/data-clear(-boot)?\.ts$/,
  },
  "ipc.feedback": {
    action: "submit_feedback",
    seen: ["RuntimeInvariantReport"],
    absent: ["feedback", "submit_feedback", "export_debug_logs"],
    says: { gap: "反馈入口" },
    published: /^(feedback-submit|export-debug-logs)$|\/feedback-ipc\.ts$/,
  },
  "ipc.cli": {
    action: "install_cli",
    seen: ["parse", "parse_arguments"],
    absent: ["install_cli", "cli_installer"],
    says: { gap: "命令行工具" },
    published: /^install-cli$|\/cli-installer\.ts$/,
  },
}

const MENUS = ["menu_label"]
const EVERY_PAGE = ["Surface::ALL", "{surface:?}"]
export const COMMANDS: Record<string, Binding> = {
  "session.new": { action: "NEW_CHAT", seen: [], says: { gap: "新建对话" } },
  "project.open": { action: "WorkspaceChoose", seen: ["workspace/directory"], native: /^workspace\.choose$/ },
  "settings.open": { action: "SurfaceSettings", seen: EVERY_PAGE },
  "window.new": { action: "WindowNew", seen: ["open_window"] },
  "window.close": { action: "window_close_request", seen: ["close_window", "request_close", "closes_by_hiding"] },
  edit: { action: "EditChord", seen: ["select_all", "undo", ...MENUS], says: { gap: "撤销" }, published: /^edit\./ },
  "view.zoom": {
    action: "font_size_control",
    seen: ["settings/font-size", "font_size"],
    absent: ["zoom_in", "ZoomIn"],
    says: { gap: "缩小" },
    published: /^view\.(resetZoom|zoomIn|zoomOut)$/,
  },
  "view.toggleFullscreen": { action: "standard_menus", seen: ["full_screen"], says: { gap: "全屏" } },
  "window.standard": {
    action: "name_menus",
    seen: ["Minimize"],
    says: { gap: "最小化" },
    published: /^(window\.(minimize|toggleMaximize)|role:windowMenu)$/,
  },
  "app.standard": {
    action: "on_quit_cleanup",
    seen: ["shutdown", ...MENUS],
    says: { gap: "隐藏" },
    published: /^role:(about|hide|hideOthers|unhide|quit)$/,
  },
  "sidebar.toggle": {
    action: "NavTab",
    seen: ["tab_key"],
    says: { gap: "左栏" },
    published: /^(sidebar|rail)\.toggle$/,
  },
  "command.palette": { action: "CHAT_SEARCH", seen: [], says: { gap: "命令面板" } },
  "session.stop": {
    action: "ConversationStop",
    seen: ["conversation/stop", "EngineControl"],
    says: { gap: "mod+period" },
    native: /^conversation\.stop$/,
  },
  "mode.chat": { action: "SurfaceConversation", seen: EVERY_PAGE },
  "mode.extensions": { action: "SurfaceCustomization", seen: EVERY_PAGE, says: { gap: "mod+2" } },
  "mode.automations": { action: "SurfaceAutomations", seen: EVERY_PAGE, says: { gap: "mod+4" } },
  "app.checkForUpdates": {
    action: "ReleaseManifestV1",
    seen: [],
    absent: ["check_for_updates", "CheckForUpdates"],
    says: { gap: "检查更新" },
  },
  "logs.export": {
    action: "export_logs",
    seen: ["RuntimeInvariantReport"],
    absent: ["export_debug_logs", "export_logs"],
    says: { gap: "导出日志" },
  },
  "app.relaunch": { action: "LazyEngine", seen: ["shutdown"], says: { gap: "重启应用" } },
  "view.reload": {
    action: "WindowShell",
    seen: ["headless"],
    says: { justification: "重新加载网页" },
    published: /^view\.(reload|toggleDevTools)$/,
  },
  "help.links": {
    action: "I18nCatalog",
    seen: ["DesktopMenu"],
    says: { justification: "议题页" },
    published: /^https:/,
  },
  "data.backup": {
    action: "back_up_ledger",
    seen: ["restore_from_backup"],
    says: { gap: "导出会话数据库" },
    published: /^label:.*(会话数据库|备份文件夹)/,
  },
  "data.clear": {
    action: "press_clear",
    seen: ["ClearData", "begin_clear", "settings/clear-data"],
    says: { gap: "二次确认" },
    published: /^label:清除数据/,
  },
  "help.static": {
    action: "name_menus",
    seen: ["Help"],
    absent: ["NOTICE"],
    says: { gap: "开源声明" },
    published: /^label:(卸载|关于|开源声明)/,
  },
  "native.pages": {
    action: "SurfaceModels",
    seen: EVERY_PAGE,
    native: /^(mode\.(models|workspace)|account\.open)$/,
    published: /(?!)/,
  },
  "native.conversation": {
    action: "ConversationSendSteer",
    seen: ["conversation/send"],
    says: { gap: "插入" },
    native: /^(models\.picker\.toggle|conversation\.(send.*|reconcile))$/,
    published: /(?!)/,
  },
  "native.approval": {
    action: "ApprovalAllowOnce",
    seen: ["submit_approval", "ApprovalDismiss", "conversation/approval"],
    native: /^approval\./,
    published: /(?!)/,
  },
  "native.page-actions": {
    action: "SettingsRepair",
    seen: ["account/sign-in", "CustomizationRefresh"],
    native:
      /^(theme\.toggle|settings\.repair|account\.sign-(in|out)|automation\.run-now|customization\.refresh|models\.custom\.add)$/,
    published: /(?!)/,
  },
}

export const CALLBACKS: Record<string, Binding> = {
  "deep-link": {
    action: "parse_deep_link",
    seen: ["on_open_url", "ingest_deep_link", "codepuppy://"],
    says: { gap: "Info.plist" },
    published: /^app:(open-url|setAsDefaultProtocolClient)$/,
  },
  "single-instance": {
    action: "claim_instance",
    seen: ["HandedLaunch", "answer_launches", "claim_data_root"],
    published: /^app:(requestSingleInstanceLock|second-instance|activate)$/,
  },
  "cli-installer": {
    action: "install_cli",
    seen: ["parse_arguments"],
    absent: ["install_cli", "cli_installer"],
    says: { gap: "命令行工具安装器" },
    published: /(?!)/,
  },
  "feedback-report": {
    action: "submit_feedback",
    seen: ["RuntimeInvariantReport"],
    absent: ["feedback", "submit_feedback"],
    says: { gap: "反馈报告" },
    published: /(?!)/,
  },
  "data-wipe": {
    action: "DataRootWiper",
    seen: ["ClearLevel", "ClearData"],
    says: { gap: "停不下来" },
    published: /(?!)/,
  },
  "sleep-wake": {
    action: "WakeDetector",
    seen: ["CatchUpPolicy", "catch_up", "notify_system_wake"],
    absent: ["SMAppService", "schtasks", "launchctl"],
    says: { gap: "睡眠通知" },
    published: /^power:/,
  },
  "shutdown-drain": {
    action: "release_all",
    seen: ["shutdown", "shutdown_and_drain", "StopOutcome"],
    published: /^app:(before|will)-quit$/,
  },
  "engine-process-gone": {
    action: "EngineLost",
    seen: ["engine_lost", "LazyEngine", "AlreadyExited"],
    published: /^app:child-process-gone$/,
  },
  "renderer-process-gone": {
    action: "WindowShell",
    seen: [],
    says: { justification: "渲染进程" },
    published: /^app:render-process-gone$/,
  },
  notifications: {
    action: "SetNotification",
    seen: ["settings/tab-sounds"],
    absent: ["UNUserNotificationCenter", "NSUserNotification", "show_notification"],
    says: { gap: "系统通知" },
    published: /^notification$/,
  },
  "login-item": {
    action: "start_background_schedule_ticker",
    seen: [],
    absent: ["SMAppService", "login_item"],
    says: { gap: "登录时启动" },
    published: /^app:setLoginItemSettings$/,
  },
  updater: {
    action: "ReleaseManifestV1",
    seen: ["NotNewer"],
    absent: ["check_for_updates"],
    says: { gap: "安装更新" },
    published: /^autoUpdater$/,
  },
}

type Group = (typeof UPSTREAM_GROUPS)[number]
const INVENTORY = "scripts/native-architecture/upstream-rust-inventory.json"
const POLICY = "scripts/native-architecture/baseline/architecture.json"
/**
 * The group of each component of the plan, and the file that shows the component itself: its manifest in the upstream inventory, or
 * the pin it comes by. Its group cites that file for that name, so a component does not change its group alone.
 */
export const COMPONENTS: Record<(typeof PLAN_COMPONENTS)[number], { group: Group; file: string; names: string }> = {
  "rune-kit": { group: "rune-ui-primitives", file: POLICY, names: "/pins/rune" },
  "opencode-ui": {
    group: "rune-ui-primitives",
    file: INVENTORY,
    names: "packages/desktop/crates/opencode-ui/Cargo.toml",
  },
  "opencode-pickers": {
    group: "rune-ui-primitives",
    file: INVENTORY,
    names: "packages/desktop/crates/opencode-pickers/Cargo.toml",
  },
  "session-view": {
    group: "rune-ui-primitives",
    file: INVENTORY,
    names: "packages/desktop/crates/session-view/Cargo.toml",
  },
  "opencode-code-view": {
    group: "rune-ui-primitives",
    file: INVENTORY,
    names: "packages/desktop/crates/opencode-code-view/Cargo.toml",
  },
  terminal: { group: "rune-ui-primitives", file: INVENTORY, names: "packages/desktop/crates/terminal/Cargo.toml" },
  "opencode-feature-composer-input": {
    group: "rune-ui-primitives",
    file: INVENTORY,
    names: "packages/desktop/features/composer-input/Cargo.toml",
  },
  "opencode-kit": {
    group: "engine-server-event-stream",
    file: INVENTORY,
    names: "packages/desktop/crates/opencode-kit/Cargo.toml",
  },
  "opencode-runtime": {
    group: "engine-server-event-stream",
    file: INVENTORY,
    names: "packages/desktop/crates/opencode-runtime/Cargo.toml",
  },
  "opencode-servers": {
    group: "engine-server-event-stream",
    file: INVENTORY,
    names: "packages/desktop/crates/opencode-servers/Cargo.toml",
  },
  ai: { group: "rust-ai-sdk-candidate", file: INVENTORY, names: "packages/ai-rs/crates/opencode-ai/Cargo.toml" },
}

const PROBE_267 = "docs/verification/2026-12-22-t06-t07-opencode-267-probe/"
/** What the probe of 2.6.7 recorded of one part of the engine. */
const of267 = (recorded: string) => `^${PROBE_267}probe-manifest\\.json#/t06/(${recorded})$`
const MERGE = "trialMerge/(conflictedPaths|takeoverPathsConflicting)"
export type UpstreamBinding = Binding & {
  /** What its component is called. */
  component: string
  /** Where its consumers, its probes and its recorded facts (`file#pointer`) are. */
  consumers: RegExp
  probes: RegExp
  facts: RegExp
}
export const UPSTREAM: Record<Group, UpstreamBinding> = {
  "rune-ui-primitives": {
    action: "DesktopTheme",
    seen: ["Surface::ALL", "I18nCatalog", "A11yNodeKey", "tab_key"],
    says: { hold: "Rune 基础件" },
    component: "Rune",
    consumers: /^codepuppy-desktop\/(Cargo\.toml|crates\/codepuppy-ui\/)/,
    probes: /\/upstream-rust-inventory\.json$/,
    facts: /\/architecture\.json#\/pins\//,
  },
  "agent-turn-orchestration": {
    action: "EngineControl",
    seen: ["a_stream_is_shown_and_stopped", "RuntimeState"],
    says: { hold: "回合编排", gap: "2.6.7 的移植" },
    component: "回合编排",
    consumers: /^packages\/(core\/src\/session\/runner\/|ui-mac\/engine\/)/,
    probes: new RegExp(`^${PROBE_267}README\\.md$`),
    facts: new RegExp(`${of267(`${MERGE}|runtimeProbe/notCovered/5`)}|/readiness-report\\.json#/candidate/engine$`),
  },
  "model-protocol-streaming": {
    action: "SseParser",
    seen: ["reasoning", "assistantMessageID"],
    says: { hold: "TypeScript AI SDK", gap: "流式回答" },
    component: "模型协议",
    consumers: /^packages\/core\/src\/(session\/model-request|aisdk)\.ts$/,
    probes: /^packages\/core\/test\/session-runner-recorded\.test\.ts$/,
    facts: /\/t12-evidence\.json#\/ac03Status$|\/readiness-report\.json#\/candidate\/engine$/,
  },
  "engine-model-registration": {
    action: "ModelsService",
    seen: ["EngineModelFacts", "models/picker", "choose_model"],
    says: { hold: "注册了哪些模型" },
    component: "模型注册",
    consumers:
      /\/(codepuppy-contracts\/src\/models|codepuppy-engine\/src\/ports)\.rs$|^packages\/protocol\/src\/groups\/model\.ts$/,
    probes: new RegExp(`^${PROBE_267}README\\.md$`),
    facts: new RegExp(of267("runtimeProbe/(notCovered/5|observed/extState)")),
  },
  "builtin-tool-execution": {
    action: "Seatbelt",
    seen: ["WriteProbe", "SANDBOX_EXEC", "unsandboxed", "conversation/approval"],
    says: { hold: "codepuppy-fence", gap: "在围栏里走过" },
    component: "工具执行",
    consumers: /^packages\/(core\/src\/tool\/plugin\/|ui-mac\/src\/main\/execution-)/,
    probes: /\/process-fence-engine\.test\.ts$/,
    facts: new RegExp(of267("trialMerge/takeoverPathsConflicting|runtimeProbe/notCovered/1")),
  },
  "generic-mcp-runtime": {
    action: "ConnectionState",
    seen: ["ConnectorState", "EngineConnectors", "bind_plugin_mcp", "mcpServers", "customization/import-"],
    says: { hold: "MCP 协议", gap: "MCP 任务" },
    component: "MCP",
    consumers: /^packages\/(core\/src\/mcp\/|ui-mac\/src\/main\/plugin-mcp-proxy\.ts$)/,
    probes: /\/plugin-mcp-proxy\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/notCovered/[25]")),
  },
  "plugin-api-execution": {
    action: "HostCodeSupervisor",
    seen: ["allow_consent", "begin_host_code", "customization/quarantined", "SupervisorEvent"],
    says: { hold: "host-code-supervisor", gap: "第三方插件" },
    component: "插件接口",
    consumers: /^packages\/(ext\/src\/plugin\.ts|core\/src\/plugin\/|ui-mac\/src\/main\/host-code-)/,
    probes: /\/host-code-supervisor\.scenario\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/(notCovered/5|observed/pluginCount)")),
  },
  "session-history-persistence": {
    action: "read_messages",
    seen: ["opencode.db", "HistoryMessage", "CHAT_SEARCH", "ListedChat"],
    says: { hold: "opencode.db", gap: "迁移" },
    component: "会话历史",
    consumers: /^packages\/core\/src\/(database\/|permission\/saved\.ts)/,
    probes: /\/engine-db-records\.engine\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/notCovered/3")),
  },
  "engine-config-interpretation": {
    action: "project_user_engine_config",
    seen: ["EngineConfigFiles", "BEHAVIOR", "LayoutKey::Config", "ManagedEngineConfig"],
    says: { hold: "引擎解释配置" },
    component: "引擎配置",
    consumers: /^packages\/(core\/src\/config\.ts|ui-mac\/src\/main\/codepuppy-config-injection\.ts)$/,
    probes: /\/config-injection-throat\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/observed/injectionLine")),
  },
  "engine-server-event-stream": {
    action: "PipeMultiplexer",
    seen: ["SseParser", "EngineHttpClient", "StartFailed", "disconnected", "the event stream"],
    says: { hold: "HTTP、SSE", gap: "断开事件流" },
    component: "事件流",
    consumers: /^packages\/(server\/src\/|ui-mac\/src\/main\/sidecar\.ts$)/,
    probes: new RegExp(`^${PROBE_267}README\\.md$|/engine-runtime\\.ts$|/upstream-rust-inventory\\.json$`),
    facts: new RegExp(
      `${of267(`${MERGE}|takeoverSurvival/count|runtimeProbe/notCovered/5`)}|^${PROBE_267}probe-manifest\\.json#/inputs/runtimes/|/readiness-report\\.json#/candidate/node$`,
    ),
  },
  "rust-ai-sdk-candidate": {
    action: "LocalModelStream",
    seen: ["MissingCredential"],
    says: { hold: "ADR-037#switch", gap: "没有进入生产" },
    component: "Rust AI SDK",
    consumers: /^scripts\/native-sdk-probe\//,
    probes: /^scripts\/native-sdk-probe\/|\/upstream-rust-inventory\.json$/,
    facts:
      /\/t12-evidence\.json#\/(capabilityInventory|switchAxes)\/|\/probe-manifest\.json#\/t07\/|\/rust-workspaces\.json#\/classes\/engineNative\//,
  },
}

/** What an authority is proven by on the engine's side alone, for the code that runs there. */
export const ENGINE_SIDE = "只有引擎侧的 TypeScript 用例证明。这部分代码随引擎在受管 sidecar 里运行"
/**
 * `crate` is the one that carries the authority here, where it is not the crate that writes its role (`writers` of the architecture
 * baseline): there the role decides, and this decision of it is kept somewhere else.
 */
export const AUTHORITIES: Record<string, Binding & { crate?: string }> = {
  "unattended-run-permissions": {
    action: "AUTOMATIC_AGENT",
    seen: ["publish_unattended", "unattended"],
    says: { closure: "无人值守名单" },
    crate: "codepuppy-automation",
  },
  "tool-policy-execution-gate": {
    action: "project_user_engine_config",
    seen: ["plans_and_planted_sources", "echo c5-deny"],
    says: { gap: "先于其他钩子" },
    crate: "codepuppy-engine",
  },
  "tool-policy-three-state-ask": {
    action: "submit_approval",
    seen: ["conversation/approval", "pending_approvals"],
    says: { gap: "询问会等用户" },
    crate: "codepuppy-desktop",
  },
  "tool-policy-document": {
    action: "ToolPolicyRecord",
    seen: ["tool_policy_document", "codepuppy.tool-policy.write.request"],
    says: { gap: "整份文档" },
  },
  "tool-policy-partitions": {
    action: "partition_of",
    seen: ["engine_project"],
    says: { closure: "账户分区" },
    crate: "codepuppy-desktop",
  },
  "tool-policy-tier-default": {
    action: "PermissionTier",
    seen: ["TIER_BUTTON", "FullUnsandboxed", "permission_tier", "{name}: one tier throughout"],
    says: { closure: "默认值" },
    crate: "codepuppy-contracts",
  },
  "composer-tier-matrix": {
    action: "tier_nodes",
    seen: ["TIER_BUTTON", "TIER_BADGE", "UNSANDBOXED_AGENT"],
    says: { closure: "四档选择器" },
    crate: "feature-conversation",
  },
  "tool-policy-settings-api": {
    action: "write_tool_policy",
    seen: ["codepuppy.tool-policy.write.request", "bindingDigest"],
    says: { closure: "工具策略写入", gap: "按工具改策略" },
    crate: "codepuppy-desktop",
  },
  "adr041-display-snapshot": {
    action: "ToolDisplaySnapshotV1",
    seen: ["codepuppyDisplay", "TrustedBinding"],
    says: { gap: "快照" },
    crate: "codepuppy-session",
  },
  "adr033-receipt-premises": {
    action: "PermissionFingerprint",
    seen: ["fingerprint", "StaleFence", "what_is_planted_in_the_engine_allows_nothing"],
    says: { gap: "指纹" },
  },
  "adr033-decision-receipt": {
    action: "PermissionsService",
    seen: ["DecisionPendingReconciliation", "conversation/approval"],
    says: { gap: "重放原决定" },
  },
  "permission-session-grant": {
    action: "CapabilityRulesDocument",
    seen: ["persistable_rules_for_call", "persist_rules_in", "PolicyInputs", "conversation/approval"],
    says: { closure: "始终允许" },
  },
  "engine-db-records-not-honoured": {
    action: "opencode.db",
    seen: ["what_is_planted_in_the_engine_allows_nothing"],
    says: { closure: "引擎的库", gap: "库里的其他记录" },
    crate: "codepuppy-storage",
  },
  "plan-directory-in-engine-data": {
    action: "resolve_engine_storage_paths",
    seen: ["plans_and_planted_sources"],
    says: { closure: "计划", gap: "plan 代理" },
    crate: "codepuppy-storage",
  },
  "stored-credentials-in-memory": { action: "CredentialTable", seen: ["IssuedCredentials", "access_token"] },
  "adr041-history-display-conversion": {
    action: "ToolDisplaySnapshotV1",
    seen: ["HistorySnapshot", "TrustedBinding"],
    says: { closure: "历史", gap: "转换" },
  },
  "l1r-platform-credential-header": { action: "TokenPurpose", seen: ["access_token", "api_key"] },
  "l1r-telemetry-credential": { action: "PASSED", seen: ["OTEL", "OPENCODE_CONFIG_DIR"], says: { closure: "遥测" } },
  "l1r-review-turn-supply": {
    action: "SessionService",
    seen: ["PermissionTier", "review"],
    says: { closure: "审查回合", gap: "审查过" },
  },
  "chat-install-main-owned": {
    action: "request_from_chat",
    seen: ["customization/request"],
    says: { closure: "安装请求", gap: "codepuppy.hub.request.request" },
    crate: "codepuppy-desktop",
  },
  "sidecar-stop-drains": { action: "stop_all", seen: ["shutdown", "shutdown_and_drain", "drain"] },
  "project-file-change-events": {
    action: "filesystem.changed",
    seen: ["FolderChanged"],
    says: { closure: "filesystem.changed", gap: "事件由测试引擎" },
  },
  "project-agent-permissions": {
    action: "ProjectConfigView",
    seen: ["ProjectConfigSections"],
    says: { gap: "只读代理" },
    crate: "codepuppy-desktop",
  },
  "provider-allowlist": {
    action: "preflight_block_reason",
    seen: ["choose_model", "models/picker", "SetByokKey"],
    says: { gap: "名单" },
  },
  "project-opencode-config-trust": {
    action: "grant_project_trust",
    seen: ["ProjectConfigView", "trusted"],
    crate: "codepuppy-desktop",
  },
  "package-disable-pending-mcp-requests": {
    action: "set_enabled",
    seen: ["waits_in", "report_host_code_crash"],
    says: { closure: "只被拒绝一次", gap: "真实引擎" },
    crate: "codepuppy-desktop",
  },
  "plugin-local-mcp": { action: "LocalProcess", seen: ["mcpServers", "IMPORT_KEY"], says: { closure: "本机连接器" } },
  "plugin-hook-elicitation": {
    action: "settle_elicitation",
    seen: ["ELICITATION_SUBMIT"],
    says: { closure: "钩子提的问题", gap: "插件钩子" },
    crate: "codepuppy-session",
  },
  "plugin-language-services": {
    action: "tell_opened_files",
    seen: ["codepuppy.package.lsp.open"],
    says: { closure: "codepuppy.package.lsp.open", gap: "语言服务" },
    crate: "codepuppy-desktop",
  },
  "mcp-elicitation-reaches-user": {
    action: "form.created",
    seen: ["ELICITATION_SUBMIT"],
    says: { closure: "form.*", gap: "本机连接器提问" },
    crate: "codepuppy-engine",
  },
  "engine-data-config-sovereignty": {
    action: "plan_instructions",
    seen: ["codepuppy-identity.md", "BEHAVIOR", "instructions", "engine_storage"],
    says: { closure: "身份与行为说明", gap: "说明" },
  },
  "execution-fence-scope": {
    action: "Seatbelt",
    seen: ["fence-revision", "UNSANDBOXED_AGENT", "WriteProbe", "SANDBOX_EXEC", "LiveFence", "unsandboxed"],
    says: { gap: "FullUnsandboxed" },
  },
  "runtime-plugin-admission": {
    action: "prepare_runtime",
    seen: ["allow_consent", "HOST_CODE_CAPABILITY"],
    says: { gap: "绑定到来源" },
  },
  "mcp-2026-skills-and-tasks": {
    action: "SkillConsents",
    seen: ["SkillConsent"],
    says: { closure: "连接器技能", gap: "MCP 任务" },
  },
  "mcp-local-first-use-start": {
    action: "reclaim_idle_connectors",
    seen: ["EngineConnectors", "reclaimed", "capability_counters", "ConnectorState"],
    crate: "codepuppy-desktop",
  },
  "location-viewed-not-idle": {
    action: "folder_viewed",
    seen: ["codepuppy.location-view", "viewed"],
    says: { closure: "正被查看", gap: "不回收该目录" },
  },
  // On the engine's side, and with a reason of their own: no engine runs a check of this repository or the start of its tests.
  "mcp-declared-tools-before-connect": {
    action: "",
    seen: [],
    says: { closure: "office-mcp/tools.json", gap: "Office 连接器" },
  },
  "adr043-owned-file-predicate": { action: "", seen: [], says: { gap: "north-star-guard.sh" } },
  "test-isolation-default": { action: "", seen: [], says: { gap: "test-isolation/preload.ts" } },
}

/** `action` is a name its sources have to hold, `corrects` what the readiness report had said of the authority. */
export const CORRECTIONS: Record<string, { action: string; says: string; corrects: RegExp }> = {
  "execution-fence-scope": { action: "fence-revision", says: "一次批准多个文件夹", corrects: /\/(level|gaps)$/ },
  "execution-host-is-bundled": { action: "sidecar.js", says: "execution-host.ts", corrects: /\/carriedBy$/ },
  "tool-policy-partitions": { action: "policy_account", says: "policy_account", corrects: /\/gaps$/ },
  "unattended-run-permissions": { action: "publish_unattended", says: "publish_unattended", corrects: /\/gaps$/ },
}
