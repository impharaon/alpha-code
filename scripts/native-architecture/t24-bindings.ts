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
import { dirname } from "node:path"
import { receiptOf } from "./records"
import type { PLAN_COMPONENTS, UPSTREAM_GROUPS } from "./verify-t24-parity"

/** A file of this checkout and what stands in it. */
type Source = { file: string; contains: string[] }
/** The texts of a row that give a reason. */
export type Reason = "gap" | "justification" | "closure" | "hold" | "correction"
/** What the test a row is proven by has to do: in itself or in the step `in` that it runs, and in this order. The code is quoted as it stands. */
export type Proof = { in?: string; says: string[] }
export type Binding = {
  /** The native name that does it, defined in the owner crate. For a row without a counterpart, a name the native desktop does not have. */
  action: string
  /** What shows it, in the test the row names as its proof. A row without a counterpart has none. */
  proof?: Proof
  /** What every other cited test says one of: a control of a page, a request, a call. `action` always counts. */
  seen?: string[]
  /** How many of its published channels nothing serves: one that is left out of the manifest is not thereby served. */
  unserved?: number
  /** What the native desktop would have if it did the part that is missing. Whoever adds one has to say so in the row. */
  absent?: string[]
  /** The word each of its reasons has to say. A reason without one is about something else, or about nothing. */
  says?: Partial<Record<Reason, string>>
  /** The live names it stands for: IPC channels and published files, menu entries and shortcuts, callbacks. Left out: its own id. */
  published?: RegExp
  /** The ids of the native commands it runs. Left out: its own id. */
  native?: RegExp
  /**
   * The ways out of a failure that it gives, by the names of the published desktop, and the code each goes through here from what is
   * pressed to what it does. One that nothing here does has none, and the gap is about it.
   */
  recovers?: Record<string, Source[]>
}

export const SURFACES: Record<string, Binding> = {
  "route.home": {
    action: "FIRST_PAGE",
    proof: {
      says: [
        "assert_eq!(headless_smoke(&options).unwrap().surface, Surface::Conversation);",
        "let mut rt = window(&host, FIRST_PAGE, WINDOW_SIZE.0);",
        'assert_eq!(label_of(&rt, GREETING).as_deref(), Some("What shall we work on?"));',
      ],
    },
    seen: ["NoWorkspace", "CONFIGURATION"],
  },
  "route.directory": {
    action: "DeepLinkRoute",
    proof: {
      says: [
        'let link = "codepuppy://chat?directory=%2Ftmp%2Fcp-t05-other&session=ses_review',
        'assert_eq!(review.directory.as_str(), "/tmp/cp-t05-other");',
      ],
    },
    seen: ["codepuppy://", "workspace/open-folder"],
  },
  "route.session-admission": {
    action: "SessionService",
    proof: {
      says: [
        'assert_eq!(host.ingest_deep_link("codepuppy://chat?prompt=Fresh%20start").unwrap(), LinkOutcome::Delivered(b));',
        "assert_eq!((fresh.workspace.clone(), fresh.session.clone()), (review.workspace.clone(), None));",
        'assert_eq!(host.draft(b), "Fresh start");',
      ],
    },
    seen: ["codepuppy://chat"],
  },
  "route.new-session": {
    action: "ChatSlot",
    proof: {
      says: [
        'desk.compose(first, "你好", " foundation proof 🐶");',
        'desk.press(first, "conversation/send");',
        'let session = desk.host.chat(one).unwrap().session.expect("the chat has its session");',
      ],
    },
    seen: ["GREETING", "NEW_CHAT_KEY", "start_another"],
    says: { gap: "新建对话" },
  },
  "route.session": {
    action: "HistoryView",
    proof: {
      in: "the_next_start",
      says: [
        "press_only(&mut run.rt, &chat);",
        'run.wait("the chat", |rt| shows(rt, "answer from custom"));',
        'run.answered("answer after the restart");',
      ],
    },
    seen: ["COMPOSER"],
    says: { gap: "并排" },
  },
  "shell.sidebar": {
    action: "Sidebar",
    proof: {
      says: [
        'press(&mut rt, &chat("ses_notes"));',
        'assert_eq!((shown.directory, title(&rt).as_str()), (notes.clone(), "Minutes of Monday"));',
        'assert!(element(&rt, &chat("ses_shop0")).is_none(), "it is still folded");',
      ],
    },
    seen: ["tab_key", "Surface::ALL", "SidebarTarget", "chat_key", "package_key", "REREAD_KEY"],
    says: { gap: "每个项目的对话" },
  },
  "overlay.onboarding": {
    action: "GuideAction",
    proof: {
      says: [
        "press(&mut rt, SIGN_IN);",
        'sign_in(&world, &mut rt, SIGN_IN, "sam");',
        "press(&mut rt, GO_ON);",
        "assert_eq!([guide_steps(&rt), guide_steps(&beside)], [None, None]);",
      ],
    },
    seen: ["guide_steps", "Welcome"],
    says: { gap: "引导" },
  },
  "overlay.extensions": {
    action: "CustomizationChannel",
    proof: {
      says: [
        "show_catalog(&mut rt);",
        'assert!(offered(&rt).len() > 10, "nobody pressed anything for it:',
        'install_offered(&mut rt, "Audio and video", &video);',
      ],
    },
    seen: ["SidebarTarget::Channel(CustomizationChannel::"],
    says: { gap: "定制中心" },
  },
  "overlay.automations": {
    action: "CREATE",
    proof: {
      in: "a_first_task_is_made_on_its_page",
      says: [
        'press(rt, "automation/new-create");',
        'until(rt, "the task", |rt| automation_row(rt, "巡检项目").is_some());',
      ],
    },
    seen: ["app/automation/", "task_key", "automation/result#"],
    says: { gap: "设置页里的开关" },
  },
  "inline.composer": {
    action: "COMPOSER",
    proof: {
      in: "a_prompt_with_a_file",
      says: [
        "attach(&mut run.rt, &notes);",
        'assert!(sent.starts_with("read the notes") && sent.contains("the notes say friday")',
      ],
    },
    seen: ["TIER_BUTTON", "attachment_input", "QueuedPromptView", "conversation/no-platform"],
    says: { gap: "四档权限" },
  },
  "overlay.model-picker": {
    action: "PickerAction",
    proof: {
      in: "an_account_and_models",
      says: [
        'press(&mut run.rt, "models/picker");',
        'choose(&mut run.rt, "models/picker-option-platform", FLASH);',
        "assert_eq!(run.host.window_models(id_of(&run.rt)).send_block, None);",
      ],
    },
    seen: ["models/picker", "models/badge", "view_picker", "MODEL_BUTTON"],
    says: { gap: "选择器" },
  },
  "inline.timeline": {
    action: "TimelineItemView",
    proof: {
      in: "a_stream_is_shown_and_stopped",
      says: ['held.say(" upon");', 'run.wait("the second piece", |rt| shows(rt, "once upon"));'],
    },
    seen: ["conversation/item-", "Markdown", ":steps", "left_files", "called(rt)"],
    says: { gap: "Markdown" },
  },
  "overlay.settings": {
    action: "SettingsSectionTab",
    proof: {
      in: "a_larger_font",
      says: [
        'element(&run.rt, "settings/show-custom-agents:row")',
        "type_font_size(&mut run.rt, FONT_SIZE);",
        "assert!(height(run) > drawn,",
      ],
    },
    seen: ["settings/tab-", "settings/sound-"],
    says: { gap: "十个分区" },
  },
  "overlay.session-search": {
    action: "open_found",
    proof: {
      says: [
        'search(&mut rt, "minutes");',
        'until(&mut rt, "the chat", |rt| shows(rt, "About Minutes of Monday"));',
        "assert_eq!(host.chat(id_of(&rt)).unwrap().directory, notes);",
      ],
    },
    seen: ["search(", "ranked", "files_named"],
    says: { gap: "未恢复的问题" },
  },
  "inline.permission": {
    action: "InlineApprovalView",
    proof: {
      in: "a_prompt_with_a_file",
      says: [
        'press(&mut run.rt, &card("allow-once"));',
        'assert_eq!(run.told(), "t22-allowed\\n", "the command really ran");',
      ],
    },
    seen: ["conversation/approval"],
  },
  "overlay.dialog": {
    action: "ChatDialog",
    proof: {
      says: [
        'choose(&mut rt, &actions("ses_shop0"), "Rename");',
        'assert!(shows_words(&rt, "The chat was not renamed. Try again."));',
        'assert_eq!(world.engine.state().chats["ses_shop0"].title.as_deref(), Some("Spring sale"));',
      ],
    },
    seen: ["ask_to_clear", "ClearLevel::Data", "allow-once"],
    says: { gap: "对话框" },
  },
  "boot.recovery": {
    action: "RecoveryWindow",
    proof: {
      says: [
        "shown.press(RecoveryAction::Restore);",
        "assert_eq!(*shown.opened.borrow(), 1);",
        '"what was there is kept"',
      ],
    },
    seen: ["Trouble::", "opencode-backup", "state/backups", "settings/repair"],
    says: { gap: "扩展账本" },
    recovers: {
      "restore-latest-backup": [
        {
          file: "codepuppy-desktop/apps/desktop/src/recovery.rs",
          contains: [
            "Self::ChatsDamaged { has_backup: true } => &[Restore, Quit, Continue]",
            "RecoveryAction::Restore => chats.is_some_and(|chats| chats.restore())",
          ],
        },
        { file: "codepuppy-desktop/apps/desktop/src/composition/chats.rs", contains: ["self.database.restore_newest("] },
      ],
      "backup-and-continue": [
        {
          file: "codepuppy-desktop/apps/desktop/src/recovery.rs",
          contains: [
            "Self::ChatsNewer => &[Quit, BackUpAndContinue, Continue]",
            "RecoveryAction::BackUpAndContinue => chats.is_some_and(|chats| chats.back_up())",
          ],
        },
        { file: "codepuppy-desktop/apps/desktop/src/composition/chats.rs", contains: ["self.database.back_up("] },
      ],
      "continue-startup": [
        {
          file: "codepuppy-desktop/apps/desktop/src/recovery.rs",
          contains: [
            "Self::ChatsDamaged { has_backup: false } => &[Quit, Continue]",
            'open_window(WindowSpec::from_app("application", app))',
          ],
        },
      ],
      "exit-app": [
        {
          file: "codepuppy-desktop/apps/desktop/src/recovery.rs",
          contains: ["Self::NotOpened(_) => &[Quit]", "notice.actions(offers.collect())", "window.press(action)", "tx.quit()"],
        },
      ],
    },
  },
  "inline.surface-recovery": {
    action: "unless_it_fails",
    proof: {
      says: [
        "break_at(Some((place, step)));",
        'says_soon(&mut rt, "错误记录保存失败");',
        "press(&mut rt, save);",
        'assert!(matches!(&saved[..], [line] if line.starts_with("[2026-12-24T04:05:06.000Z] panic at "))',
        "press(&mut rt, reload);",
        "assert!(!shows(&rt, broken::BROKEN_KEY) && !shows(&rt, broken::RAIL_KEY)",
      ],
    },
    seen: ["LazyEngine", "break_at", "job_error"],
    recovers: {
      "retry-engine": [
        {
          file: "codepuppy-desktop/features/conversation/src/composer.rs",
          contains: ["gone.action(READ_AGAIN, Message::ShellRetry, READ_AGAIN_COMMAND)"],
        },
        {
          file: "codepuppy-desktop/features/conversation/src/lib.rs",
          contains: ["UiIntent::Command(READ_AGAIN_COMMAND) => Some(PageAction::ReadAgain)"],
        },
        {
          file: "codepuppy-desktop/apps/desktop/src/application/conversation/page.rs",
          contains: ["PageAction::ReadAgain => {", "core.open_history(window, &session)"],
        },
      ],
      reloadRegion: [
        {
          file: "codepuppy-desktop/apps/desktop/src/bindings/broken.rs",
          contains: [
            "nodes![home, reload(RELOAD_KEY, record)]",
            "nodes![reload(RELOAD_RAIL_KEY, record)]",
            ".press(RELOAD)",
          ],
        },
        {
          file: "codepuppy-desktop/apps/desktop/src/application/system/broken.rs",
          contains: ["own.broken.retain(|(_, broken), _| *broken != place)"],
        },
      ],
      goHome: [
        {
          file: "codepuppy-desktop/apps/desktop/src/bindings/broken.rs",
          contains: ["Button::new(HOME_KEY, Message::ShellGoneHome).press(HOME)"],
        },
        {
          file: "codepuppy-desktop/apps/desktop/src/application/system/broken.rs",
          contains: ["if matches!(intent, UiIntent::Command(broken::HOME)) { self.go_home(window) }"],
        },
      ],
      "retry-failure-save": [
        {
          file: "codepuppy-desktop/apps/desktop/src/bindings/broken.rs",
          contains: ['missing(format!("{key}:record"), save, record)', ".actions(nodes![save.press(SAVE)])"],
        },
        {
          file: "codepuppy-desktop/apps/desktop/src/application/system/broken.rs",
          contains: ["core.save_record_again(window, place)", "log.keep_again(&record)"],
        },
        {
          file: "codepuppy-desktop/crates/codepuppy-platform/src/system/log_files.rs",
          contains: [
            "self.order(Order::Keep(Handed(Arc::clone(record))))",
            "self.append(record.part, &lines, File::sync_all)",
          ],
        },
      ],
    },
  },
  "dev.surface-map": {
    action: "Surface",
    proof: { says: ["for surface in Surface::ALL {", '.count(), 1, "{surface:?}")'] },
    says: { justification: "界面地图" },
  },
}

/** `published` holds the channels of the capability, every live one in exactly one row, and the published files of one without. */
export const IPC: Record<string, Binding> = {
  "ipc.account": {
    action: "AccountService",
    proof: {
      in: "an_account_and_models",
      says: ['sign_in(&run.machine.world, &mut run.rt, "account/sign-in", SUBJECT);', "assert!(epoch(run) > before);"],
    },
    seen: ["account/", "sign_in", "ACCOUNT_KEY"],
    says: { gap: "余额", justification: "auth-set-mode" },
    published: /^(codepuppy-endpoints|auth-.+|account-(refresh|summary)|cloud-account-status)$/,
  },
  "ipc.cloud": {
    action: "CloudToolCall",
    unserved: 9,
    proof: {
      says: [
        "let reply = cloud_tool(&host.sidecar_answers(), epoch, &session, CloudCallTool::CloudDispatch, review);",
        'assert_eq!(text_of(&rt, "automation/run-0-cloud-0-status"), succeeded);',
      ],
    },
    seen: [
      "DispatchOutcome",
      "cloud_dispatch",
      "GENERATE",
      "cloud-task/",
      "CloudCallTool::CloudDispatch",
      "dispatched(&world)",
    ],
    absent: ["quick_look"],
    says: { gap: "云端任务" },
    published:
      /^(codepuppy-moderation-check|cloud-(?!account-status$|open-billing-page$).+|run-artifacts?-.+|activity-.+)$/,
  },
  "ipc.wallet": {
    action: "PlatformWebSurfaceBackend",
    proof: {
      says: [
        'press(&mut rt, "account/top-up");',
        'assert_eq!(wallet(), Some(format!("{}/wallet?tab=recharge", world.platform.url)));',
        'assert!(host.open_wallet().is_some(), "it has a window of its own");',
        "assert_eq!(change.wiped.closed.len(), 1,",
      ],
    },
    seen: ["open_wallet", "account/top-up", "account/bills-export"],
    absent: ["WebView2"],
    says: { gap: "WalletSession" },
    published: /^(cloud-open-billing-page|account-(transactions|daily-usage))$/,
  },
  "ipc.models": {
    action: "decode_model_catalog_v4",
    proof: {
      in: "an_account_and_models",
      says: [
        'run.wait("the platform\'s models", |rt| offers(rt, "models/picker-option-platform", FLASH).is_some());',
        'choose(&mut run.rt, "models/picker-option-platform", FLASH);',
        "assert_eq!(run.host.window_models(id_of(&run.rt)).send_block, None);",
      ],
    },
    seen: ["catalog_bytes", "platform_catalog", "check_send", "PLATFORM_LIST", "PROVIDER_LIST_LINE"],
    says: { gap: "旧清单的时间" },
    published: /^(models-.+|codepuppy-catalog-.+)$/,
  },
  "ipc.byok": {
    action: "ByokKeyTable",
    proof: {
      in: "an_account_and_models",
      says: [
        'fill(&mut run.rt, "models/custom-key", DEEPSEEK.1);',
        'press(&mut run.rt, "models/byok-save");',
        'run.wait("the key", |rt| offers(rt, "models/byok-configured", "deepseek").is_some());',
      ],
    },
    seen: ["models/byok-", "ByokKeyStatus", "TYPED_KEY"],
    says: { gap: "末四位" },
    published: /^providers-(set-key|remove-key|key-status|test-saved)$/,
  },
  "ipc.custom-providers": {
    action: "CustomProvidersV1",
    proof: {
      in: "an_account_and_models",
      says: [
        'press(&mut run.rt, "models/custom-save");',
        'run.wait("the own model", |rt| offers(rt, "models/picker-option-custom", LARGE).is_some());',
      ],
    },
    seen: ["models/custom-", "CustomProviderEdit", "models/custom-images"],
    says: { gap: "自定义端点" },
    published: /^providers-(add|list-custom|remove|test)$/,
  },
  "ipc.session": {
    action: "chats_in",
    proof: {
      in: "the_next_start",
      says: [
        'run.wait("the past chats", |rt| row(rt).is_some());',
        "press_only(&mut run.rt, &chat);",
        'run.wait("the chat", |rt| shows(rt, "answer from custom"));',
      ],
    },
    seen: ["ListedChat", "open_chat_session", "EXPORT_MARKDOWN", "chat_part_key", "ChatWaits"],
    says: { gap: "扩展会听到", justification: "Markdown" },
    published: /^(session-.+|plugin-session-.+|show-notification|parse-markdown)$/,
  },
  "ipc.turn": {
    action: "EngineControl",
    proof: {
      in: "a_stream_is_shown_and_stopped",
      says: [
        'press_only(&mut run.rt, "conversation/stop");',
        'run.wait("the end of the request to the model", |_| held.hung_up());',
      ],
    },
    seen: ["conversation_action", "COMPOSER"],
    says: { gap: "附件", justification: "读取令牌" },
    published: /^(composer-.+|open-file-picker|(read|release)-picked-files?|read-clipboard-image)$/,
  },
  "ipc.elicitation": {
    action: "ElicitationVerdict",
    proof: {
      in: "a_connector_asks_the_user",
      says: ["press(&mut run.rt, ELICITATION_SUBMIT);", 'assert!(run.told().contains("the user said friday"),'],
    },
    seen: ["ELICITATION_SUBMIT", "ElicitationView", "elicitation_page"],
    says: { gap: "表单能填写" },
    published: /elicitation\.ts$/,
  },
  "ipc.archive": {
    action: "ChatArchiveTurn",
    proof: {
      in: "a_chat_about_a_clip_that_may_use_the_computer",
      says: [
        "world.engine.end_turn(&session);",
        'until(rt, "the archive", |_| world.platform.state().archived.len() == 1);',
        'assert_eq!(kept["messages"][1]["text"], json!("周五交付，已记下"));',
      ],
    },
    seen: ["ArchiveTurn", "archive_turn", "not-archived", "platform.state().archived"],
    says: { gap: "归档" },
    published: /\/chat-archive-/,
  },
  "ipc.permissions": {
    action: "CapabilityRulesDocument",
    unserved: 4,
    proof: {
      in: "a_command_is_allowed_for_good",
      says: [
        'press(&mut run.rt, &card("allow-always"));',
        'assert!(kept.contains(COMMAND), "{kept}");',
        'run.follow("third prompt, allowed by the rule", None, "call_ruled");',
      ],
    },
    seen: ["save_rules", "conversation/approval", "SettingsToolsStateAsk"],
    absent: ["SessionGrantView"],
    says: { gap: "收回规则" },
    published: /^(tool-policy-.+|ext-session-grant.*)$/,
  },
  "ipc.tier": {
    action: "PermissionTier",
    proof: {
      in: "nothing_is_written_when_only_reading",
      says: ["run.choose_tier(PermissionTier::ReadOnly);", "assert!(!written.exists());"],
    },
    seen: ["TIER_BUTTON"],
    published: /\/(composer-state|codepuppy-config-injection)\.ts$/,
  },
  "ipc.fence": {
    action: "decide_directory_write",
    proof: {
      in: "folders_outside_the_project",
      says: [
        'assert_eq!(asked.action, "external_directory");',
        'assert_eq!(std::fs::read_to_string(&notes).unwrap(), "outside\\nrevised\\n");',
        "assert!(!everywhere.exists());",
      ],
    },
    seen: [
      "unfence",
      "WriteProbe",
      "LiveFence",
      "compile_seatbelt_profile",
      "fence-revision",
      "next_engine_writes",
      "ApprovalChanged",
    ],
    says: { gap: "FullUnsandboxed", justification: "围栏改版" },
    published: /^(directory-.+|workspace-writ.+)$/,
  },
  "ipc.egress": {
    action: "EgressPolicy",
    proof: {
      says: [
        'assert_eq!(run.connects("free", free, &[]), (Vec::new(), true), "nobody is asked in the automatic tier");',
        "press(&mut run.tools, &list_item_key(SITES, 0));",
        '(Some(&place(asked_about)), false), "the site is asked about again");',
      ],
    },
    seen: ["EgressDesk", "EgressProxyHost", "forget_site", "SITES"],
    says: { gap: "已允许的网站", justification: "状态直接从领域快照取" },
    published: /^network-egress-/,
  },
  "ipc.cua": {
    action: "ComputerUsePolicy",
    proof: {
      in: "a_chat_about_a_clip_that_may_use_the_computer",
      says: [
        'the_driver_asks(world, &session, "per_first");',
        'until(rt, "the permission", |rt| may(rt) && decided("per_first").len() == 1);',
        "assert!(!may(rt) && !world.engine.is_running(&session));",
      ],
    },
    seen: ["ComputerUse", "computer_use"],
    says: { gap: "电脑操作驱动" },
    published: /\/cua-daemon-host\.ts$/,
  },
  "ipc.workspace": {
    action: "WorkspaceRegistry",
    unserved: 14,
    proof: {
      in: "a_project_is_opened_and_looked_at",
      says: [
        'press(&mut run.rt, "workspace/open-folder");',
        'run.wait("the folder", |rt| rail::lists(rt, "chart.png"));',
      ],
    },
    seen: ["workspace/open-folder", "workspace/open-project", "drop_paths", "OpenDirectory", "last_active_workspace"],
    absent: ["install_wsl"],
    says: { gap: "WSL" },
    published:
      /^(open-directory-picker|workspace-open-record|codepuppy-workspace-.+|codepuppy-engine-internal-directories|wsl-servers-.+)$/,
  },
  "ipc.files": {
    action: "PlatformPreviewReader",
    unserved: 2,
    absent: ["resolve_app_path"],
    proof: {
      says: [
        'rail::enter(&mut rt, "main.rs");',
        'assert_eq!(taken(&mut rt, Message::WorkspaceFileOpenWith), [by("main.rs", EDITOR)]);',
        "assert_eq!((fs::read(&copy).unwrap(), error(&rt)), (vec![0, 1, 2], None));",
      ],
    },
    seen: ["FILES_KEY", "PRODUCED_KEY", "SaveFile", "rail::enter", "workspace/preview-text", "left_files"],
    says: { gap: "编辑器" },
    published:
      /^(workspace-file-.+|save-file-picker|check-app-exists|resolve-app-path|installed-editors|open-(path|link))$/,
  },
  "ipc.diff": {
    action: "WorkspaceGit",
    proof: {
      says: [
        'rail::of_folder(&mut rt, Message::WorkspaceReviewAll);',
        'assert!(is_in(&rt, "one") && is_in(&rt, "two"), "what went and what came");',
        'press(&mut rt, &change(0, "stage"));',
        '"git has it staged"',
      ],
    },
    seen: ["porcelain", "workspace/turn-state", "TURN_COMMENT_KEY"],
    says: { gap: "Git 改动" },
    published: /\/review-turn-diffs\.ts$/,
  },
  "ipc.terminal": {
    action: "SystemPtySupervisor",
    proof: {
      says: [
        "rt.set_viewport((1150.0, 1800.0), 2.0);",
        'run(&mut rt, ":wq", has_shell);',
        'assert_eq!(written, "你好 vim\\n\\tpasted\\n  as it is\\n");',
      ],
    },
    seen: ["WayOut", "PtySize", "terminal(&mut rt)", "OpenLink"],
    says: { gap: "macOS 的规定" },
    published: /\/terminal-rail-panel\.tsx$/,
  },
  "ipc.memory": {
    action: "MemoryScope",
    proof: {
      says: [
        'desk.press(settings, "settings/memory-save");',
        'assert_eq!(told(&mut desk, "two", "reply-two"), [PROJECT_MEMORY, USER_MEMORY]);',
      ],
    },
    seen: ["settings/memory-", "machine.remember("],
    says: { gap: "指定归属" },
    published: /^memory-/,
  },
  "ipc.preview": {
    action: "PreviewService",
    proof: {
      in: "a_project_is_opened_and_looked_at",
      says: [
        'rail::enter(&mut run.rt, "chart.png");',
        'run.wait("the picture", |rt| node(rt, "workspace/preview-picture").is_some());',
      ],
    },
    seen: ["preview_pane", "workspace/preview", "PreviewResourceRef"],
    says: { gap: "云端运行产物", justification: "系统网页视图" },
    published: /^rail-preview-(?!plan$|open-high-fidelity$)/,
  },
  "ipc.office": {
    action: "OfficeRendition",
    unserved: 1,
    proof: {
      in: "a_project_is_opened_and_looked_at",
      says: [
        'rail::enter(&mut run.rt, "contract.docx");',
        'assert!(text.contains("First bold & plain text")',
      ],
    },
    seen: ["convert_office", "docx", "deck.pptx", "workspace/preview-pages", "OfficeLayout", "chromiumRender"],
    says: { gap: "LibreOffice" },
    published: /^(rail-preview-(plan|open-high-fidelity)|ext-office-runtime)$/,
  },
  "ipc.raster": {
    action: "PictureJob",
    proof: {
      in: "a_project_is_opened_and_looked_at",
      says: [
        'let Picture { width, height, rgba } = <&PreviewPicture>::try_from(&shown).unwrap().picture.clone();',
        '"it is not black");',
      ],
    },
    seen: ["PreviewPicture", "RasterImage", "workspace/preview-picture", "MediaFormat"],
    says: { gap: "GIF" },
    published: /^(image-action|write-clipboard)$/,
  },
  "ipc.web-surface": {
    action: "ManagedWebSurfaceCarrier",
    unserved: 4,
    proof: {
      says: [
        "(SurfaceSpec::HtmlPreviewSandbox, report.clone()),",
        "assert_eq!(carrier.navigate(handle, url), Ok(()),",
        "Err(WebSurfaceError::NavigationRefused(profile))",
      ],
    },
    seen: ["PreviewSurfaces", "SurfacePlacement", "McpAppSandbox", "ConnectorView", "McpAppView"],
    absent: ["WebView2"],
    says: { gap: "HtmlPreviewSandbox" },
    published: /^(native-view-|html-preview-|mcp-app-|mcp-view-)/,
  },
  "ipc.extensions": {
    action: "HostCodeSupervisor",
    unserved: 9,
    proof: {
      says: [
        "answers.engine_broke(EngineGeneration::new(11), TripReason::SidecarUnexpectedExit);",
        "Some(PackageRuntimeState::Quarantined(_))",
        'press(&mut rt, "customization/detail:reset");',
        "assert_eq!(state_of(&host, &guard_id), Some(PackageRuntimeState::Active));",
      ],
    },
    seen: ["customization/", "PackagesDb", "ask(&engine, command)", "lease.nodes", "settings/storage-free"],
    absent: ["residuals_check", "list_generations"],
    says: { gap: "代次回滚", justification: "ext-factory-skill-ids" },
    published:
      /^(extensions-(status|diagnostics)|extension-storage-.+|ext-(installed-.+|entity-detail|set-.+|package-authorization|save-package-secrets|list-.+|uninstall-.+|advisory-active|trust-check|inventory-view|config-health|host-code-.+|reload-request|journal-.+|factory-skill-ids|check-runtime|native-sources|read-builtin-skill|rollback|project-residuals-.+)|builtin-.+|runtimes-.+)$/,
  },
  "ipc.hub-install": {
    action: "CatalogTrustV1",
    unserved: 1,
    proof: {
      in: "an_extension_is_installed_from_the_chat",
      says: [
        "show_packages(&mut run.rt);",
        'run.wait("the catalog", |rt| !offered(rt).is_empty());',
        "installed(machine) == with_the_kit",
      ],
    },
    seen: ["customization/request", "CatalogSource", "CHECK", "UPDATE_ALL", "install_request", "Checked::Newer"],
    says: { gap: "目录验签", justification: "只在当前项目" },
    published:
      /^(ext-hub-.+|ext-remote-catalog|ext-install-(package|catalog)|extensions-install|ext-package-(installed|detail)|ext-seed-browse|ext-curation-blob|ext-check-package-updates)$/,
  },
  "ipc.local-import": {
    action: "LocalFile",
    proof: {
      in: "a_connector_is_imported",
      says: [
        "import_from(&mut run.rt, config.to_str().unwrap());",
        'press(&mut run.rt, "customization/consent:allow");',
        'imported(machine).is_some_and(|id| element(rt, &card_of(&id)).is_some())',
      ],
    },
    seen: [
      "CustomizationCodeUnready",
      "import_file",
      "IMPORT_KEY",
      "IMPORT_CHOOSE_KEY",
      "FOREIGN_IMPORT_KEY",
      "SOURCE_ADD_KEY",
      "CustomizationAddFolder",
      "SEARCH_KEY",
    ],
    says: { gap: "按路径导入" },
    published:
      /^(ext-import-agent-.+|ext-install-from-source|extensions-(import-selected|discover-external)-candidates|ext-prepare-plugin-source|ext-preflight-package-source|ext-sources-search.*)$/,
  },
  "ipc.connectors": {
    action: "ConnectionState",
    proof: {
      in: "a_connector_asks_the_user",
      says: [
        '(call, "execute", json!({ "code": code }))',
        'assert!(run.told().contains("the user said friday"),',
      ],
    },
    seen: [
      "credentials_of",
      "EngineConnectors",
      "AuthorizationRequest",
      "mcpServers",
      "OWN_CONNECTOR_ADD",
      "tasks/get",
      "tasks/cancel",
      "connector_calls",
      "SIGN_IN_ADDRESS",
      "customization/sign-in:",
      ":authorize",
      "ConnectorAccountChange",
      "Obstacle",
      "CustomizationFailureFolder",
      "look_into",
      "CustomizationWrittenReady",
      "END_TASK",
    ],
    says: { gap: "OAuth", justification: "登录由宿主" },
    published:
      /^(extensions-(reconnect|track-oauth-attempt|report-oauth-failure|cancel-prerequisite|save-credentials|reset-oauth-client)|connector-launch-.+|ext-(persist|remove)-mcp|mcp-(tasks|task-.+|tool-.+))$/,
  },
  "ipc.lsp": {
    action: "PackageLanguageOpen",
    proof: {
      says: [
        'host.install_package(&with_language_service("pyright")).unwrap();',
        'open("one.py");',
        'assert_eq!(bench.heard(OPENED), [told("one.py")],',
      ],
    },
    says: { gap: "语言服务" },
    published: /\/codepuppy-sidecar-messages\.ts$/,
  },
  "ipc.skill-consent": {
    action: "SkillConsents",
    proof: {
      says: [
        'press(&mut rt, "customization/skill0:allow");',
        'assert_eq!(consent(&rt, read()), "approved");',
        'assert_eq!(consent(&rt, observe(b"three")), "changed");',
      ],
    },
    seen: ["AllowSkill"],
    says: { justification: "状态直接从领域快照取" },
    published: /^mcp-skill-consent/,
  },
  "ipc.automations": {
    action: "ScheduleSpec",
    proof: {
      in: "a_first_task_is_made_on_its_page",
      says: [
        'compose(rt, "automation/sentence", "mei xiao shi xun jian xiang mu", "每小时巡检项目");',
        'press(rt, "automation/new-create");',
        'until(rt, "the task", |rt| automation_row(rt, "巡检项目").is_some());',
      ],
    },
    seen: ["automation/", "LoginItemState"],
    says: { gap: "云端日程", justification: "状态直接从领域快照取" },
    published: /^(automations-(list|save|edit|delete|toggle|pause-all|login-item|nl-llm|cloud-sync)|automation-event)$/,
  },
  "ipc.runner": {
    action: "AutomationService",
    proof: {
      says: [
        "machine.outside.clock.advance_millis(5 * 60_000);",
        "assert!(matches!(run(&desk).phase, RunPhase::Running { .. }),",
        "assert!(matches!(run(&desk).phase, RunPhase::Succeeded { .. }),",
      ],
    },
    seen: ["run_due_work", "poll_automation_schedule", "start_background_schedule_ticker"],
    absent: ["schtasks"],
    says: { gap: "launchd", justification: "共用一个引擎" },
    published: /^(automations-(run-now|stop|recheck)|automation-engine-connection)$/,
  },
  "ipc.settings": {
    action: "SettingsService",
    proof: { in: "a_larger_font", says: ["type_font_size(&mut run.rt, FONT_SIZE);", ".font_size == FONT_SIZE);"] },
    seen: [
      "settings/tab-",
      "settings/repair",
      "codepuppy://settings",
      "INSTALL_KEY",
      "RecoveryAction",
      "build_line",
      "account/menu-version",
    ],
    absent: ["pinch_zoom"],
    says: { gap: "设置读写", justification: "键值桥" },
    published:
      /^(settings-.+|consume-initial-deep-links|deep-link|acknowledge-deep-links|menu-command|popup-app-menu|run-desktop-menu-action|recovery-.+|STARTUP_TIMELINE_CHANNEL|kill-sidecar|sidecar-generation.*|await-initialization|[gs]et-(default-server-url|display-backend|zoom-factor|pinch-zoom-enabled)|store-.+|get-window-.+|set-window-focus|show-window|set-(titlebar|background-color)|relaunch|codepuppy-(environment|surface-failure|recovery-incident|contract-.+)|record-fatal-renderer-error|updater-.+|app-version|build-identity|(pinch-)?zoom-.+-changed|zoom-factor-changed)$/,
  },
  "ipc.wipe": {
    action: "DataRootWiper",
    proof: {
      says: [
        'ask_to_clear(&mut rt, ClearLevel::Data);',
        '"no terminal is left"',
        "assert!(!composition.layout.path(LayoutKey::Settings).exists());",
      ],
    },
    seen: ["ClearLevel", "settings/storage-usage"],
    published: /^storage-usage$|\/data-clear(-boot)?\.ts$/,
  },
  "ipc.feedback": {
    action: "export_logs",
    proof: {
      says: [
        "assert_eq!(host.logs_export(), LogsExport::Done { place: place.clone(), left_out: vec![] });",
        "unpacked(&place, &opened);",
        "listening, apiKey=[REDACTED], for [REDACTED]",
      ],
    },
    seen: ["codepuppy.cn/feedback", "account/menu-help"],
    absent: ["submit_feedback"],
    says: { gap: "反馈入口", justification: "feedback-submit" },
    published: /^(feedback-submit|export-debug-logs)$|\/feedback-ipc\.ts$/,
  },
  "ipc.cli": {
    action: "CommandLineTool",
    proof: {
      says: [
        "assert_eq!(installs(&mut desktop), ready);",
        "CommandLineEntry::Found(Ok(CommandLineState::Taken(file.clone())))",
        "CommandLineEntry::NotInstalled(SystemFailure::NotPermitted)",
      ],
    },
    seen: ["install_command_line", "look_at_command_line", "tool"],
    says: { gap: "命令行工具" },
    published: /^install-cli$|\/cli-installer\.ts$/,
  },
}

const MENUS = ["menu_label"]
const EVERY_PAGE = ["Surface::ALL", "{surface:?}"]
export const COMMANDS: Record<string, Binding> = {
  "session.new": {
    action: "SessionNew",
    proof: {
      says: [
        "key(&mut rt, Key::Command(pressed), mods);",
        "assert_eq!(host.chat(id_of(&rt)).unwrap().session, None);",
        'assert_eq!(host.open_windows().len(), 1, "it is the same window");',
      ],
    },
    seen: ["DesktopMenu", "Command::from_id_str"],
    says: { gap: "`mod+n`" },
  },
  "project.open": {
    action: "WorkspaceChoose",
    proof: {
      says: [
        "key(&mut rt, Key::Command('o'), Mods::CMD);",
        "answer(&mut rt, Some(&project));",
        'assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Conversation, "a new chat begins in it");',
      ],
    },
    native: /^workspace\.choose$/,
  },
  "settings.open": {
    action: "SurfaceSettings",
    proof: {
      says: [
        "rt.key(KeyEvent { key: Key::Command(','), mods: Mods::CMD });",
        "assert_eq!(rt.state.surface, Surface::Settings);",
        "assert_eq!(rt.state.commands.last(), Some(&Command::SurfaceSettings));",
      ],
    },
    seen: EVERY_PAGE,
  },
  "window.new": {
    action: "WindowNew",
    proof: {
      says: ["live.rt.key(KeyEvent { key: Key::Command('n'), mods: Mods::CMD.union(Mods::SHIFT) });", '"one press opens one window"'],
    },
  },
  "window.close": {
    action: "window_close_request",
    proof: { says: ["live.rt.request_close()", '"the host forgets a window that has gone"'] },
    seen: ["close_window", "closes_by_hiding"],
  },
  edit: {
    action: "EditChord",
    proof: { says: ['paste(&mut rt, "，世界");', "undo(&mut rt); assert_eq!(host.draft(window), before);"] },
    seen: ["select_all", "undo", ...MENUS],
    says: { gap: "撤销" },
    published: /^edit\./,
  },
  "view.zoom": {
    action: "ZoomStep",
    proof: {
      says: [
        "key(&mut windows[0], Key::Command(pressed), mods);",
        "assert!(drawn.iter().all(|drawn| (drawn - width).abs() < 0.6)",
        'until(&mut windows[1], "the size it had"',
      ],
    },
    seen: ["layout.zoomed("],
    native: /^view\.(resetZoom|zoomIn|zoomOut)$/,
    published: /^view\.(resetZoom|zoomIn|zoomOut)$/,
  },
  "view.toggleFullscreen": {
    action: "SystemAsk",
    proof: {
      says: [
        "key(&mut windows[0], Key::Command('f'), Mods::CMD.union(Mods::CTRL));",
        'assert_eq!(windows.each_mut().map(asked), [Some(String::from("Toggle")), None]);',
      ],
    },
    seen: ["close_in_full_screen();"],
    says: { gap: "全屏" },
  },
  "window.standard": {
    action: "menu_label",
    proof: {
      says: [
        "[Label::Minimize, Label::Zoom, Label::BringAllToFront, Label::Close].map(named);",
        'assert_eq!(window, [Some("最小化"), Some("最大化"), Some("前置全部窗口"), Some("关闭窗口")]);',
      ],
    },
    says: { gap: "最小化" },
    published: /^(window\.(minimize|toggleMaximize)|role:windowMenu)$/,
  },
  "app.standard": {
    action: "ShutdownReport",
    proof: {
      says: [
        "let report = host.shutdown(Duration::from_millis(50));",
        "assert!(took < Duration::from_millis(500),",
        "assert_eq!((report.unconfirmed_work, report.work_not_begun), (2, 1),",
      ],
    },
    seen: [...MENUS, "about_panel()"],
    says: { gap: "隐藏" },
    published: /^role:(about|hide|hideOthers|unhide|quit)$/,
  },
  "sidebar.toggle": {
    action: "Columns",
    proof: {
      says: [
        "key(&mut rt, Key::Command('b'), mods);",
        'assert_eq!(columns(&rt), shown, "{mods:?}");',
      ],
    },
    seen: ["columns("],
    native: /^(sidebar|rail)\.toggle$/,
    published: /^(sidebar|rail)\.toggle$/,
  },
  "command.palette": {
    action: "open_palette",
    proof: {
      says: [
        'for (words, page) in [("font size", Surface::Settings), ("go to customize", Surface::Customization)] {',
        "press(&mut rt, SEARCH_KEY);",
        'assert!(host.shows(id_of(&rt), page), "{words}");',
      ],
    },
    seen: ["search("],
    native: /^(command\.palette|common\.go(Back|Forward))$/,
  },
  "session.stop": {
    action: "ConversationStop",
    proof: {
      in: "a_stream_is_shown_and_stopped",
      says: [
        'press_only(&mut run.rt, "conversation/stop");',
        'run.wait("the end of the request to the model", |_| held.hung_up());',
      ],
    },
    seen: ["EngineControl", "STOP"],
    native: /^conversation\.stop$/,
  },
  "mode.chat": {
    action: "SurfaceConversation",
    proof: { says: ["for surface in Surface::ALL {", '.count(), 1, "{surface:?}")'] },
    seen: EVERY_PAGE,
  },
  "mode.extensions": {
    action: "SurfaceCustomization",
    proof: { says: ["for surface in Surface::ALL {", '.count(), 1, "{surface:?}")'] },
    seen: EVERY_PAGE,
  },
  "mode.automations": {
    action: "SurfaceAutomations",
    proof: { says: ["for surface in Surface::ALL {", '.count(), 1, "{surface:?}")'] },
    seen: EVERY_PAGE,
  },
  "app.checkForUpdates": {
    action: "CheckForUpdates",
    proof: {
      says: [
        "host.run_command(window, Command::CheckForUpdates).unwrap();",
        'says(&mut rt, "已是最新版本", &[DISMISS_KEY]);',
      ],
    },
  },
  "logs.export": {
    action: "ExportLogs",
    proof: {
      says: [
        "asks_for_a_place(&host, window, &mut rt);",
        "assert_eq!(host.logs_export(), LogsExport::Done { place: place.clone(), left_out: vec![] });",
        "apiKey=[REDACTED], for [REDACTED]",
      ],
    },
    seen: ["ExportLogs", "LogFiles", "logs_export"],
  },
  "app.relaunch": {
    action: "Relaunch",
    proof: {
      says: [
        "desktop.runs(Command::Relaunch);",
        "assert_eq!((again.arranged.load(Ordering::SeqCst), desktop.says()), (1, None));",
        "assert!(desktop.quits(),",
      ],
    },
    seen: ["RelaunchFailed", "arrange", "opens"],
    says: { gap: "真的重启" },
    native: /^app\.relaunch$/,
  },
  "view.reload": {
    action: "WindowShell",
    proof: { says: ["pages.push(rendered(&rt));", "assert_eq!(drawn_as[0], drawn_as[1],"] },
    says: { justification: "重新加载网页" },
    published: /^view\.(reload|toggleDevTools)$/,
  },
  "help.links": {
    action: "I18nCatalog",
    proof: { says: ["for &message in Message::ALL {", 'assert!(!text.contains("opencode"),'] },
    seen: ["DesktopMenu"],
    says: { justification: "议题页" },
    published: /^https:/,
  },
  "data.backup": {
    action: "BackUpChats",
    proof: {
      says: [
        "assert_eq!(*desktop.folders.opened.lock().unwrap(), std::slice::from_ref(&folder));",
        "let [copy] = desktop.backups().try_into().unwrap();",
        'assert_eq!(chats_in(&copy), "第一条对话\\n"',
      ],
    },
    seen: ["ExportChats", "ChatsNotBackedUp"],
    native: /^chats\.(backup|export|backups\.open)$/,
    published: /^label:.*(会话数据库|备份文件夹)/,
  },
  "data.clear": {
    action: "press_clear",
    proof: {
      says: [
        'ask_to_clear(&mut rt, ClearLevel::Data);',
        "ClearPhase::Completed { .. }",
        "assert_eq!(host.presented(id_of(&other)).unwrap().font_size, 14);",
      ],
    },
    seen: ["ClearData", "ClearLevel::Data", "clear_as_asked"],
    says: { gap: "清完应用不退出" },
    native: /^data\.clear$/,
    published: /^label:清除数据/,
  },
  "help.static": {
    action: "Licences",
    proof: {
      says: [
        "desktop.runs(Command::Licences);",
        "(vec![notice.clone()], None)",
        "assert_eq!(desktop.says(), refused(Message::LicencesMissing));",
      ],
    },
    seen: ["UninstallHelp", "ABOUT_DIALOG", "menu_label"],
    says: { gap: "开源声明" },
    native: /^(help\.(uninstall|licences)|app\.about)$/,
    published: /^label:(卸载|关于|开源声明)/,
  },
  "native.pages": {
    action: "SurfaceModels",
    proof: {
      in: "journey",
      says: [
        "show_models(&mut rt1);",
        "assert_eq!(host.window(id1).unwrap().surface, Surface::Models);",
      ],
    },
    seen: EVERY_PAGE,
    native: /^(mode\.models|account\.open)$/,
    published: /(?!)/,
  },
  "native.conversation": {
    action: "ConversationSend",
    proof: {
      says: [
        'press(&mut rt, "conversation/send");',
        'until(&mut rt, "the new turn", |_| world.engine.prompts_of("重新开始") == 1);',
      ],
    },
    seen: ["ConversationSendSteer", "AT_ONCE", "inserts_from_now_on"],
    says: { gap: "插入" },
    native: /^(models\.picker\.toggle|conversation\.(send.*|reconcile))$/,
    published: /(?!)/,
  },
  "native.approval": {
    action: "ApprovalAllowOnce",
    proof: {
      in: "a_chat_about_a_clip_that_may_use_the_computer",
      says: [
        'press(rt, &card("allow-once"));',
        'until(rt, "the upload", |_| world.platform.state().uploaded.len() == 1);',
      ],
    },
    seen: ["submit_approval", "ApprovalDismiss"],
    native: /^approval\./,
    published: /(?!)/,
  },
  "native.page-actions": {
    action: "AccountSignIn",
    proof: {
      says: [
        'sign_in(&world, &mut rt, "account/sign-in", "acct_a");',
        'assert_eq!(balance(&rt), yuan(100_000));',
      ],
    },
    seen: ["CustomizationRefresh"],
    native:
      /^(theme\.toggle|settings\.repair|account\.sign-(in|out)|automation\.run-now|customization\.refresh|models\.custom\.add)$/,
    published: /(?!)/,
  },
}

export const CALLBACKS: Record<string, Binding> = {
  "deep-link": {
    action: "parse_deep_link",
    proof: {
      says: [
        'live.link("codepuppy://settings?section=memory");',
        "assert_eq!(host.settings_section(window), Some(SettingsSectionTab::Memory));",
      ],
    },
    seen: ["ingest_deep_link", "codepuppy://"],
    says: { gap: "Info.plist" },
    published: /^app:(open-url|setAsDefaultProtocolClient)$/,
  },
  "single-instance": {
    action: "claim_instance",
    proof: {
      says: [
        'open_application(program, &spelled, &[&format!("codepuppy://settings?section={section}")]);',
        "assert_eq!(host.settings_section(window), Some(shown),",
        "assert_eq!(host.open_windows().len(), 1);",
      ],
    },
    seen: ["HandedLaunch", "claim_data_root"],
    published: /^app:(requestSingleInstanceLock|second-instance|activate)$/,
  },
  "cli-installer": {
    action: "CommandLineTool",
    proof: {
      says: [
        "assert_eq!(installs(&mut desktop), ready);",
        "CommandLineEntry::Found(Ok(CommandLineState::Taken(file.clone())))",
        "CommandLineEntry::NotInstalled(SystemFailure::NotPermitted)",
      ],
    },
    seen: ["install_command_line", "look_at_command_line", "tool"],
    says: { gap: "命令行工具安装器" },
    published: /(?!)/,
  },
  "feedback-report": {
    action: "submit_feedback",
    seen: ["RuntimeInvariantReport"],
    absent: ["submit_feedback"],
    says: { gap: "反馈报告" },
    published: /(?!)/,
  },
  "data-wipe": {
    action: "DataRootWiper",
    proof: { says: ["host.clear_as_asked(window, ClearLevel::Data).unwrap();", "assert_eq!(entries(), 0);"] },
    seen: ["ClearLevel"],
    says: { gap: "停不下来" },
    published: /(?!)/,
  },
  "sleep-wake": {
    action: "WakeDetector",
    proof: { says: ["world.clock.sleep_millis(HOUR / 2);", 'drive(&host, "the end", has_ended);'] },
    seen: ["CatchUpPolicy", "catch_up", "notify_system_wake", "PowerChange::", "PowerEvent::"],
    absent: ["schtasks"],
    says: { gap: "睡过去的时间" },
    published: /^power:/,
  },
  "shutdown-drain": {
    action: "release_all",
    proof: {
      in: "the_application_ends",
      says: [
        "let report = run.host.shutdown(END);",
        "(report.stopped, report.owned_children_remaining, report.unconfirmed_work), (1, 0, 0)",
        "assert!(!lives(process.pid()),",
      ],
    },
    seen: ["shutdown", "shutdown_and_drain", "StopOutcome"],
    published: /^app:(before|will)-quit$/,
  },
  "engine-process-gone": {
    action: "EngineLost",
    proof: {
      says: [
        "world.engine.crash();",
        'until(&mut rt, "the failure", alert);',
        'until(&mut rt, "the turn", |_| world.engine.prompts_of("try this") == 1);',
      ],
    },
    seen: ["LazyEngine", "AlreadyExited", "CUT_OFF"],
    published: /^app:child-process-gone$/,
  },
  "renderer-process-gone": {
    action: "WindowShell",
    proof: { says: ['assert_eq!(host.job_error(id_of(&other)), None, "the window that did not ask hears nothing");'] },
    says: { justification: "渲染进程" },
    published: /^app:render-process-gone$/,
  },
  notifications: {
    action: "tell_user",
    proof: {
      says: [
        "chat.answers(None);",
        '(notice("助手已完成回答", ""), sound("staplebops-01"))',
        "chat.sets(SettingsAction::SetNotification(AlertKind::Agent, false));",
        'assert_eq!(chat.hears(), (vec![], sound("yup-02")));',
      ],
    },
    seen: ["NotificationTarget", "ExecutionInterrupted", "NotificationPermission", ".sounds.agent"],
    says: { gap: "弹过通知" },
    published: /^notification$/,
  },
  "login-item": {
    action: "LoginSwitch",
    proof: {
      says: [
        "press(&mut rt, LOGIN_KEY);",
        "assert_eq!((shown(), entry.is()), (Some((true, false)), LoginItemState::On));",
      ],
    },
    seen: ["LoginItemPort"],
    says: { gap: "登录时启动" },
    published: /^app:setLoginItemSettings$/,
  },
  updater: {
    action: "install_update",
    proof: {
      says: [
        'assert_eq!(installed.releases.calls(), ["check", "fetch 0.5.0"], "nothing is put in place by itself");',
        'assert_eq!(installed.releases.calls(), ["install 0.5.0"]);',
      ],
    },
    seen: ["UpdateState::", "--stage-warm", "ReleaseManifestV1", "NotNewer"],
    says: { gap: "重启安装" },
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

const PROBE_267 = `${dirname(receiptOf("probe-manifest.json"))}/`
/** What the probe of 2.6.7 recorded of one part of the engine. */
const of267 = (recorded: string) => `^${PROBE_267}probe-manifest\\.json#/t06/(${recorded})$`
const PORT_267 = `${dirname(receiptOf("t06-evidence.json"))}/`
/** That 2.6.7 came in by its own commit, and that nothing upstream was changed without being on the list. */
const TAKEN_267 = `^${PORT_267}t06-evidence\\.json#/(upstream/ancestryRecorded|takeovers/unregistered)$`
export type UpstreamBinding = Binding & {
  /** What its component is called. */
  component: string
  /**
   * What uses it, and by what: each is cited, and nothing else is. An import, a dependency or a name says whose it is and uses
   * nothing yet, so the call stands beside it.
   */
  consumers: Source[]
  /** Where its probes and its recorded facts (`file#pointer`) are. */
  probes: RegExp
  facts: RegExp
}
export const UPSTREAM: Record<Group, UpstreamBinding> = {
  "rune-ui-primitives": {
    action: "DesktopTheme",
    proof: {
      says: [
        "let way = a11y_node(&rt, surface.tab_key()).unwrap();",
        'assert_eq!((way.role(), is_shown), (A11yRole::Button, Some(true)), "{surface:?}");',
        "pages.push(rendered(&rt));",
      ],
    },
    seen: ["I18nCatalog", "A11yNodeKey"],
    says: { hold: "Rune 基础件" },
    component: "Rune",
    consumers: [
      { file: "codepuppy-desktop/Cargo.toml", contains: ["https://github.com/anomalyco/rune"] },
      { file: "codepuppy-desktop/crates/codepuppy-ui/Cargo.toml", contains: ["rune = { workspace = true }"] },
      {
        file: "codepuppy-desktop/crates/codepuppy-ui/src/render.rs",
        contains: ["render_with(node, &context, parts, &Rc::new(dispatch))"],
      },
      {
        file: "codepuppy-desktop/apps/desktop/src/shell.rs",
        contains: ['open_window(WindowSpec::from_app(format!("window-{}", window.get())'],
      },
    ],
    probes: /\/upstream-rust-inventory\.json$/,
    facts: /\/architecture\.json#\/pins\//,
  },
  "agent-turn-orchestration": {
    action: "EngineControl",
    proof: {
      in: "a_stream_is_shown_and_stopped",
      says: [
        'run.send("tell a long story");',
        'press_only(&mut run.rt, "conversation/stop");',
        'run.idle("the end of the turn");',
      ],
    },
    seen: ["RuntimeState", "agent-turn-orchestration"],
    says: { hold: "回合编排" },
    component: "回合编排",
    consumers: [
      { file: "packages/core/src/session/runner/step.ts", contains: ["llm.stream("] },
      {
        file: "packages/ext/engine/engine-embed.ts",
        contains: ["@opencode/server/process", "start(options, undefined, (served) => {"],
      },
    ],
    probes: new RegExp(`^${PORT_267}README\\.md$`),
    facts: new RegExp(`${TAKEN_267}|/readiness-report\\.json#/candidate/engine$`),
  },
  "model-protocol-streaming": {
    action: "SseParser",
    proof: {
      in: "a_stream_is_shown_and_stopped",
      says: [
        'held.say("once");',
        'run.wait("the first piece", |rt| shows(rt, "once"));',
        'held.say(" upon");',
        'run.wait("the second piece", |rt| shows(rt, "once upon"));',
      ],
    },
    seen: ["reasoning", "assistantMessageID"],
    says: { hold: "TypeScript AI SDK", gap: "流式回答" },
    component: "模型协议",
    consumers: [
      { file: "packages/core/src/session/model-request.ts", contains: ["@opencode/ai/effect", "ai.request({"] },
      { file: "packages/core/src/aisdk.ts", contains: ["@ai-sdk/provider", "language.doStream(options)"] },
    ],
    probes: /^packages\/core\/test\/session-runner-recorded\.test\.ts$/,
    facts: /\/t12-evidence\.json#\/ac03Status$|\/readiness-report\.json#\/candidate\/engine$/,
  },
  "engine-model-registration": {
    action: "ModelsService",
    proof: {
      in: "the_other_models_answer_where_they_are",
      says: [
        "run.choose_model(kind, name);",
        "assert_eq!((last.host.as_str(), last.bearer.as_deref()), (host, Some(secret)));",
      ],
    },
    seen: ["EngineModelFacts"],
    says: { hold: "注册了哪些模型" },
    component: "模型注册",
    consumers: [
      { file: "codepuppy-desktop/crates/codepuppy-contracts/src/models.rs", contains: ["EngineModelFacts"] },
      { file: "codepuppy-desktop/crates/codepuppy-engine/src/ports.rs", contains: ['&["api", "model"]'] },
      { file: "packages/protocol/src/groups/model.ts", contains: ['"/api/model"'] },
    ],
    probes: new RegExp(`^${PROBE_267}README\\.md$`),
    facts: new RegExp(of267("runtimeProbe/(notCovered/5|observed/extState)")),
  },
  "builtin-tool-execution": {
    action: "compile_seatbelt_profile",
    proof: {
      in: "folders_outside_the_project",
      says: [
        '("call_outside", "write", input)',
        '("call_revised", "shell", shell)',
        'assert_eq!(std::fs::read_to_string(&notes).unwrap(), "outside\\nrevised\\n");',
      ],
    },
    seen: ["WriteProbe", "SANDBOX_EXEC", "conversation/approval", "builtin-tool-execution"],
    says: { hold: "codepuppy-fence", gap: "在围栏里走过" },
    component: "工具执行",
    consumers: [
      { file: "packages/core/src/tool/plugin/shell.ts", contains: ['export const name = "shell"'] },
      { file: "packages/core/src/tool/plugin/read.ts", contains: ['export const name = "read"'] },
      { file: "packages/core/src/tool/plugin/edit.ts", contains: ['export const name = "edit"'] },
      { file: "packages/core/src/tool/plugin/write.ts", contains: ['export const name = "write"'] },
      { file: "packages/core/src/tool/plugin/glob.ts", contains: ['export const name = "glob"'] },
      { file: "packages/core/src/tool/plugin/grep.ts", contains: ['export const name = "grep"'] },
      {
        file: "packages/core/src/plugin/internal.ts",
        contains: ["Shell", "Read", "Edit", "Write", "Glob", "Grep"].map((tool) => `${tool}Tool.Plugin,`),
      },
      {
        file: "packages/ext/host/main/execution-file-worker.ts",
        contains: ['request.port === "files" ? localFiles : fsUtil'],
      },
      { file: "packages/ext/engine/execution-local-files.js", contains: ["localFiles"] },
      { file: "packages/ext/host/main/execution-host.ts", contains: ["await createExecutionFileClient("] },
    ],
    probes: /\/process-fence-engine\.test\.ts$/,
    facts: new RegExp(of267("trialMerge/takeoverPathsConflicting|runtimeProbe/notCovered/1")),
  },
  "generic-mcp-runtime": {
    action: "ConnectionState",
    proof: {
      in: "a_connector_asks_the_user",
      says: [
        '("return await tools.calendar.ask_day({})", format!("answer to {call}"));',
        'assert!(run.told().contains("the user said friday"),',
      ],
    },
    seen: ["ConnectorState", "EngineConnectors", "bind_plugin_mcp", "mcpServers", "generic-mcp-runtime", ":account"],
    says: { hold: "MCP 协议", gap: "MCP 任务" },
    component: "MCP",
    consumers: [
      { file: "packages/core/src/mcp/index.ts", contains: ["@opencode/MCP"] },
      { file: "packages/core/src/mcp/client.ts", contains: ["export const connect = "] },
      { file: "packages/core/src/mcp/connection.ts", contains: ["McpClient.connect("] },
      { file: "packages/ui-mac/src/main/plugin-mcp-proxy.ts", contains: ["bindPluginMcpProxy"] },
      { file: "packages/ui-mac/src/main/package-mcp-activation.ts", contains: ["await bindPluginMcpProxy(name, {"] },
    ],
    probes: /\/plugin-mcp-proxy\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/notCovered/[25]")),
  },
  "plugin-api-execution": {
    action: "HostCodeSupervisor",
    proof: {
      says: [
        "let first = begin(11);",
        "assert!(matches!(first, HostCodeBeginReply::Admitted(_)),",
        "assert_eq!(begin(12), HostCodeBeginReply::Refused(HostCodeError::Quarantined));",
      ],
    },
    seen: [
      "allow_consent",
      "begin_host_code",
      "customization/detail-crashed",
      "SupervisorEvent",
      "hangs_and_is_ended",
      "heartbeats",
      "plugin-api-execution",
    ],
    says: { hold: "host-code-supervisor", gap: "第三方插件" },
    component: "插件接口",
    consumers: [
      {
        file: "packages/ext/src/plugin.ts",
        contains: [
          'import type { Plugin } from "@opencode/plugin"',
          "export const CodePuppyExt: Plugin.Plugin = {",
        ],
      },
      { file: "packages/core/src/plugin/supervisor.ts", contains: ["plugin-supervisor", "registry.activate("] },
      { file: "packages/core/src/config/codepuppy-project-gate.ts", contains: ["runtimePluginTargets("] },
      { file: "packages/ui-mac/src/main/host-code-supervisor.ts", contains: ["createHostCodeSupervisor"] },
      { file: "packages/ui-mac/src/main/index.ts", contains: ["createHostCodeSupervisor({ store: packagesStore()"] },
    ],
    probes: /\/host-code-supervisor\.scenario\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/(notCovered/5|observed/pluginCount)")),
  },
  "session-history-persistence": {
    action: "read_messages",
    proof: {
      in: "the_next_start",
      says: [
        'run.wait("the past chats", |rt| row(rt).is_some());',
        'assert_eq!(machine.gateway.calls(), calls, "reading it asks no model");',
        'assert!(said.iter().any(|text| text.contains("the notes say friday")),',
      ],
    },
    seen: ["opencode.db", "HistoryMessage", "ListedChat", "session-history-persistence"],
    says: { hold: "opencode.db", gap: "迁移" },
    component: "会话历史",
    consumers: [
      { file: "packages/core/src/database/migration.ts", contains: ['CREATE TABLE ${sql.identifier("migration")}'] },
      { file: "packages/core/src/database/database.ts", contains: ["@opencode/storage/Database"] },
      { file: "packages/ext/host/main/engine-server-options.ts", contains: ["path: input.databasePath"] },
      { file: "packages/core/src/permission/saved.ts", contains: ["@opencode/PermissionSaved"] },
    ],
    probes: /\/engine-db-records\.engine\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/notCovered/3")),
  },
  "engine-config-interpretation": {
    action: "project_user_engine_config",
    proof: {
      in: "the_other_models_answer_where_they_are",
      says: [
        '[("byok", "deepseek-flash", DEEPSEEK), ("custom", LARGE, LAB)]',
        "assert_eq!((last.host.as_str(), last.bearer.as_deref()), (host, Some(secret)));",
      ],
    },
    seen: ["EngineConfigFiles", "BEHAVIOR", "LayoutKey::Config", "ManagedEngineConfig"],
    says: { hold: "引擎解释配置" },
    component: "引擎配置",
    consumers: [
      { file: "packages/core/src/config.ts", contains: ["@opencode/Config"] },
      { file: "packages/ext/host/main/codepuppy-config-injection.ts", contains: ["CodePuppyConfigInjectionFailure"] },
      {
        file: "packages/ext/host/main/engine-server-options.ts",
        contains: ["...(input.config.file ? { file: input.config.file } : {}),", "content: input.config.content"],
      },
    ],
    probes: /\/config-injection-throat\.test\.ts$/,
    facts: new RegExp(of267("runtimeProbe/observed/injectionLine")),
  },
  "engine-server-event-stream": {
    action: "EventByteStream",
    proof: {
      in: "a_broken_stream_is_caught_up",
      says: [
        "(before.len(), break_connections_to(port)), (1, 1)",
        'run.answered("they lived happily");',
        "after.len() == 1 && after.keys().all(|socket| !before.contains_key(socket))",
      ],
    },
    seen: ["SseParser", "EngineHttpClient", "StartFailed", "disconnected", "the event stream"],
    says: { hold: "断开事件流" },
    component: "事件流",
    consumers: [
      { file: "packages/ext/host/main/sidecar.ts", contains: ["await installExecutionHost({"] },
      { file: "packages/server/src/process.ts", contains: ["ServerProcess.start"] },
      { file: "packages/server/src/event-feed.ts", contains: ["EventFeed"] },
      { file: "packages/server/src/handlers/event.ts", contains: [".subscribe(ctx.query.types)"] },
    ],
    probes: new RegExp(`^${PORT_267}README\\.md$|/engine-runtime\\.ts$|/upstream-rust-inventory\\.json$`),
    facts: new RegExp(`${TAKEN_267}|/readiness-report\\.json#/candidate/node$`),
  },
  "rust-ai-sdk-candidate": {
    action: "LocalModelStream",
    proof: {
      says: [
        "prepare_call(spec(byok(), ModelSource::Byok), &credentials).unwrap_err(),",
        "ModelStreamError::MissingCredential { route: RouteKind::Byok }",
      ],
    },
    seen: ["MissingCredential", "Call::open"],
    says: { hold: "ADR-037#switch", gap: "没有进入生产" },
    component: "Rust AI SDK",
    consumers: [
      { file: "scripts/native-sdk-probe/verify-t12.ts", contains: ["switchAxes"] },
      {
        file: "packages/codepuppy-engine-native/src/call.rs",
        contains: ["opencode_ai", "Client::builder().transport(Arc::new(wire))"],
      },
    ],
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
    proof: { says: ["assert_eq!(desk.host.pending_approvals(), [],", '(of_run.session_id.as_str(), Some("build"))'] },
    seen: ["unattended"],
    says: { closure: "无人值守名单" },
    crate: "codepuppy-automation",
  },
  "tool-policy-execution-gate": {
    action: "project_user_engine_config",
    proof: {
      in: "nothing_is_written_when_only_reading",
      says: [
        'run.asks_for("write a file", ("call_write", "write", write), "answer to a refused write");',
        "assert!(!written.exists());",
      ],
    },
    seen: ["echo c5-deny"],
    says: { gap: "先于其他钩子" },
    crate: "codepuppy-engine",
  },
  "tool-policy-three-state-ask": {
    action: "submit_approval",
    proof: {
      in: "a_prompt_with_a_file",
      says: [
        "let asked = run.card();",
        '"nothing goes on before the answer"',
        'press(&mut run.rt, &card("allow-once"));',
      ],
    },
    seen: ["conversation/approval", "pending_approvals"],
    says: { gap: "询问会等用户" },
    crate: "codepuppy-desktop",
  },
  "tool-policy-document": {
    action: "ToolPolicyRecord",
    proof: {
      says: [
        'run.chooses(SHELL, "Disable", Message::SettingsToolsStateDisabled);',
        'assert_eq!(chosen(&machine), [("builtin::shell".to_owned(), "disabled".to_owned())]);',
        '"the next engine goes by it too");',
      ],
    },
    seen: ["tool_policy_document", "saved"],
    says: { gap: "整份文档" },
  },
  "tool-policy-partitions": {
    action: "partition_of",
    proof: {
      says: [
        'bootstrap.policy_account.expect("somebody is signed in");',
        'document["partitions"].as_object().unwrap().keys().collect::<Vec<_>>(), [&told]',
      ],
    },
    seen: ["project_of"],
    says: { closure: "账户分区" },
  },
  "tool-policy-tier-default": {
    action: "PermissionTier",
    proof: {
      in: "nothing_is_written_when_only_reading",
      says: ["assert_eq!(tier(&run.rt), Some(PermissionTier::Auto));"],
    },
    seen: ["TIER_BUTTON", "{name}: one tier throughout"],
    says: { closure: "默认值" },
    crate: "codepuppy-contracts",
  },
  "composer-tier-matrix": {
    action: "TIER_BUTTON",
    proof: {
      in: "folders_outside_the_project",
      says: [
        "run.choose_tier(PermissionTier::Auto);",
        "run.choose_tier(PermissionTier::FullUnsandboxed);",
        'assert_eq!(std::fs::read_to_string(&everywhere).unwrap(), "free\\n");',
      ],
    },
    seen: ["UNSANDBOXED_AGENT"],
    says: { closure: "四档选择器" },
    crate: "feature-conversation",
  },
  "tool-policy-settings-api": {
    action: "write_tool_policy",
    proof: {
      says: [
        'assert_eq!(chosen(&machine), both("disabled", "ask"));',
        'until_within(&mut run.tools, ENGINE_PATIENCE, "the refusal", |rt| shown(rt, READ).2);',
        "assert_eq!(std::fs::read(&document).unwrap(), before);",
      ],
    },
    seen: ["bindingDigest", "put_aside"],
    says: { closure: "工具策略写入", gap: "按工具改策略" },
    crate: "codepuppy-desktop",
  },
  "adr041-display-snapshot": {
    action: "ToolDisplaySnapshotV1",
    proof: {
      says: [
        'None, "nothing vouches for it yet"',
        'assert_eq!((shown.canonical_id.as_str(), shown.provenance()), ("builtin:opencode:shell", ToolProvenance::Builtin));',
      ],
    },
    seen: ["TrustedBinding"],
    says: { gap: "快照" },
    crate: "codepuppy-session",
  },
  "adr033-receipt-premises": {
    action: "canonical_permission_fingerprint",
    proof: {
      in: "what_is_planted_in_the_engine_allows_nothing",
      says: [
        'assert!(planted.starts_with("1 [") && planted.contains("allow"),',
        "let asked = run.card();",
        'assert!(!marker.exists() && !shows(&run.rt, "answer to a refusal"), "it went on");',
      ],
    },
    seen: ["fingerprint", "StaleFence"],
    says: { gap: "指纹" },
  },
  "adr033-decision-receipt": {
    action: "PermissionsService",
    proof: {
      in: "a_prompt_with_a_file",
      says: [
        'press(&mut run.rt, &card("allow-once"));',
        'run.follow("first prompt, allowed once", Some(&asked), "call_once");',
      ],
    },
    seen: ["DecisionPendingReconciliation", "conversation/approval"],
    says: { gap: "重放原决定" },
  },
  "permission-session-grant": {
    action: "CapabilityRulesDocument",
    proof: {
      in: "a_command_is_allowed_for_good",
      says: [
        'press(&mut run.rt, &card("allow-always"));',
        'run.follow("third prompt, allowed by the rule", None, "call_ruled");',
      ],
    },
    seen: ["persistable_rules_for_call", "save_rules", "PolicyInputs", "conversation/approval"],
    says: { closure: "始终允许" },
  },
  "engine-db-records-not-honoured": {
    action: "opencode.db",
    proof: {
      in: "what_is_planted_in_the_engine_allows_nothing",
      says: [
        '"insert into permission(id, project_id, action, resource, time_created, time_updated)',
        'assert!(!marker.exists() && !shows(&run.rt, "answer to a refusal"), "it went on");',
      ],
    },
    says: { closure: "引擎的库", gap: "库里的其他记录" },
    crate: "codepuppy-storage",
  },
  "plan-directory-in-engine-data": {
    action: "resolve_engine_storage_paths",
    proof: {
      in: "plans_and_planted_sources",
      says: [
        'let plan = storage.data.join("plan/plan.md");',
        'assert_eq!(std::fs::read_to_string(&plan).unwrap(), "a plan",',
      ],
    },
    says: { closure: "计划", gap: "plan 代理" },
    crate: "codepuppy-storage",
  },
  "stored-credentials-in-memory": {
    action: "CredentialTable",
    proof: {
      says: [
        "account.settle_renewal(ticket_id, epoch, renewed).unwrap();",
        'assert_eq!((second, machine.traffic.starts.load(Ordering::SeqCst)), (first, 1), "the engine goes on");',
        "assert_eq!(bearers(&machine.model), [signed_in.as_str(), &renewed]);",
      ],
    },
  },
  "adr041-history-display-conversion": {
    action: "ToolDisplaySnapshotV1",
    proof: {
      says: [
        "tool_event(ToolOrigin::Mcp, cloud(0xab), ToolCallStatus::Completed)",
        "assert_eq!((card.origin, card.authority.clone()), (ToolOrigin::Plugin, cloud(0xab)));",
      ],
    },
    seen: ["HistorySnapshot"],
    says: { closure: "历史", gap: "转换" },
  },
  "l1r-platform-credential-header": {
    action: "TokenPurpose",
    proof: {
      says: [
        'turn.authorization.unwrap().replace("Bearer ", "")',
        "assert_eq!(bearers(&machine.model), [signed_in.as_str()]);",
      ],
    },
  },
  "l1r-telemetry-credential": {
    action: "PASSED",
    proof: {
      says: [
        "assert_eq!(ambient, []);",
        'assert_eq!(*credential, credential_of(line, subject, serial), "{line}");',
        "without_account(host_of(&rt));",
      ],
    },
    seen: ["OPENCODE_CONFIG_DIR"],
    says: { closure: "遥测" },
  },
  "l1r-review-turn-supply": {
    action: "SessionService",
    proof: {
      says: [
        "pick(&host, window, PermissionTier::ReadOnly);",
        'Some(READONLY_AGENT), "{text}");',
        '(&files, Some(&model())), "{text}");',
      ],
    },
    says: { closure: "审查回合", gap: "审查过" },
  },
  "chat-install-main-owned": {
    action: "request_from_chat",
    proof: {
      in: "an_extension_is_installed_from_the_chat",
      says: [
        '("call_install", "codepuppy_hub_install", install)',
        'press(&mut run.rt, &card("allow-once"));',
        "installed(machine) == with_the_kit",
        'assert!(element(&run.rt, REQUEST_KEY).is_none(), "it was asked about twice");',
      ],
    },
    seen: ["customization/request"],
    says: { closure: "安装请求", gap: "在扩展页再确认一次" },
    crate: "codepuppy-desktop",
  },
  "sidecar-stop-drains": {
    action: "stop_all",
    proof: {
      in: "the_application_ends",
      says: ["let report = run.host.shutdown(END);", "assert!(!lives(process.pid()),"],
    },
    seen: ["shutdown", "shutdown_and_drain", "drain"],
  },
  "project-file-change-events": {
    action: "filesystem.changed",
    proof: {
      says: [
        "EngineLiveNotification::FolderChanged { event, directory, file }",
        'assert!(!host.folder_changed(&change), "the folder has heard of it");',
      ],
    },
    seen: ["FolderChanged"],
    says: { closure: "filesystem.changed", gap: "事件由测试引擎" },
  },
  "project-agent-permissions": {
    action: "ProjectExtensions",
    proof: {
      says: [
        "brings_programs(&world.folder.path);",
        "assert_eq!(asked(&rt).unwrap(), ASKED);",
        'assert_eq!((asked(&rt), decisions(&world)), (None, decided(project, "trusted")));',
      ],
    },
    says: { gap: "只读代理" },
    crate: "codepuppy-extensions",
  },
  "provider-allowlist": {
    action: "preflight_block_reason",
    proof: {
      in: "the_other_models_answer_where_they_are",
      says: [
        "run.choose_model(kind, name);",
        "assert_eq!((last.host.as_str(), last.bearer.as_deref()), (host, Some(secret)));",
      ],
    },
    seen: ["models/picker", "SetByokKey"],
    says: { gap: "名单" },
  },
  "project-opencode-config-trust": {
    action: "decide_project_trust",
    proof: {
      says: [
        "press(&mut rt, TEXT_ONLY);",
        'assert_eq!((decisions(&world), toast(&rt)), (decided(&world.folder.path, "denied"), None));',
        "assert_eq!(now, both);",
      ],
    },
    seen: ["asked", "decisions"],
    says: { gap: "单独确认" },
    crate: "codepuppy-desktop",
  },
  "package-disable-pending-mcp-requests": {
    action: "set_enabled",
    proof: {
      says: [
        "choose(&mut rt, Message::CustomizationTurnOn);",
        'assert_eq!(denied(), ["apr_1", "apr_2"]);',
        '"each is settled once"',
      ],
    },
    seen: ["waits_in", "report_host_code_crash"],
    says: { closure: "只被拒绝一次", gap: "停用过包" },
    crate: "codepuppy-desktop",
  },
  "plugin-local-mcp": {
    action: "LocalProcess",
    proof: {
      in: "a_connector_is_imported",
      says: [
        'let file = json!({ "mcpServers": { "calendar": { "command": runtime, "args": [program] } } });',
        'imported(machine).is_some_and(|id| element(rt, &card_of(&id)).is_some())',
        'assert!(run.told().contains("the user said friday"),',
      ],
    },
    seen: ["mcpServers", "IMPORT_KEY"],
    says: { closure: "本机连接器" },
  },
  "plugin-hook-elicitation": {
    action: "ElicitationVerdict",
    proof: {
      says: [
        "press(&host, window, ELICITATION_SUBMIT);",
        'assert_eq!((told, waiting_questions(&host)), (vec![String::from("frm_1")], Vec::new()));',
      ],
    },
    says: { closure: "钩子提的问题", gap: "由插件钩子发起" },
    crate: "codepuppy-session",
  },
  "plugin-language-services": {
    action: "tell_opened_files",
    proof: {
      says: [
        'host.install_package(&with_language_service("pyright")).unwrap();',
        'assert_eq!(bench.heard(OPENED), [told("one.py")],',
        "assert_eq!(bench.heard(OPENED).len(), 3);",
      ],
    },
    says: { closure: "codepuppy.package.lsp.open", gap: "语言服务" },
    crate: "codepuppy-desktop",
  },
  "mcp-elicitation-reaches-user": {
    action: "form.created",
    proof: {
      in: "a_connector_asks_the_user",
      says: [
        'run.wait("the question", |rt| element(rt, elicitation_input(0)).is_some());',
        "press(&mut run.rt, ELICITATION_SUBMIT);",
        'assert!(run.told().contains("the user said friday"),',
      ],
    },
    seen: ["ELICITATION_SUBMIT"],
    says: { closure: "重新查找", gap: "本机连接器提问" },
    crate: "codepuppy-engine",
  },
  "engine-data-config-sovereignty": {
    action: "plan_instructions",
    proof: {
      says: [
        'identity: told(IDENTITY).includes("You are running inside **Code Puppy**"), behavior: told(BEHAVIOR) === guidance',
        "expect(instructions.identity && instructions.behavior,",
      ],
    },
    seen: ["BEHAVIOR", "engine_storage"],
    says: { closure: "身份与行为说明", gap: "模型请求里带着这些说明" },
  },
  "execution-fence-scope": {
    action: "compile_seatbelt_profile",
    proof: {
      in: "folders_outside_the_project",
      says: [
        'assert_eq!(asked.action, "external_directory");',
        "assert!(!everywhere.exists());",
        "run.choose_tier(PermissionTier::FullUnsandboxed);",
        'assert_eq!(std::fs::read_to_string(&everywhere).unwrap(), "free\\n");',
      ],
    },
    seen: ["fence-revision", "UNSANDBOXED_AGENT", "WriteProbe", "SANDBOX_EXEC", "LiveFence", "ApprovalChanged"],
    says: { gap: "FullUnsandboxed" },
  },
  "mcp-oauth-client-and-revocation": {
    action: "start_sign_in",
    proof: {
      says: [
        "let second = page_after(&mut run, |rt| choose_only(rt, &menu, Message::ConnectorAccountChange));",
        'assert_eq!(notes.did().clients, ["Code Puppy"; 4],',
        'assert!(notes.did().taken_back.iter().any(|key| key.ends_with("-2")),',
      ],
    },
    seen: ["SignIn::anew()", "sign_out("],
    says: { gap: "Code Puppy" },
    crate: "codepuppy-engine",
  },
  "runtime-plugin-admission": {
    action: "prepare_runtime",
    proof: {
      says: [
        'press(&mut rt, "customization/consent:allow");',
        "HostCodeBeginReply::Refused(HostCodeError::IntegrityMismatch)",
        "HostCodeBeginReply::Refused(HostCodeError::Quarantined)",
      ],
    },
    seen: ["HOST_CODE_CAPABILITY"],
    says: { gap: "绑定到来源" },
  },
  "mcp-2026-skills-and-tasks": {
    action: "SkillConsents",
    proof: {
      says: [
        'assert_eq!(consent(&rt, observe(b"one")), "unapproved");',
        'assert_eq!(consent(&rt, read()), "approved");',
      ],
    },
    seen: ["tasks/get", "tasks/cancel"],
    says: { closure: "连接器技能", gap: "MCP 任务" },
  },
  "mcp-local-first-use-start": {
    action: "reclaim_idle_connectors",
    proof: {
      in: "measure",
      says: [
        'let known = numbered(|index| matches!(handle.connector(&format!("connector-{index}"), None), Ok(Some(_))));',
        'counted.add(Z::UnusedPluginProcesses, "connector programs that ran", count(started));',
      ],
    },
    seen: ["EngineConnectors", "manifest_scans"],
    crate: "codepuppy-desktop",
  },
  "location-viewed-not-idle": {
    action: "folder_viewed",
    proof: {
      says: ["let viewed = told();", "let [directory] = viewed.as_slice() else", 'assert_eq!(told(), viewed, "opening: {is_opening}");'],
    },
    seen: ["codepuppy.location-view", "viewed"],
    says: { closure: "正被查看", gap: "不回收该目录" },
  },
  // On the engine's side, and with a reason of their own: no engine runs a check of this repository or the start of its tests.
  "mcp-declared-tools-before-connect": {
    action: "",
    says: { closure: "office-mcp/tools.json", gap: "Office 连接器" },
  },
  "adr043-owned-file-predicate": { action: "", says: { gap: "north-star-guard.sh" } },
  "test-isolation-default": { action: "", says: { gap: "test-isolation/preload.ts" } },
}

/**
 * `corrects` are the facts of the earlier readiness report that a correction takes back, and `requires` each place of the product that
 * says otherwise now: without one of them it is an opinion.
 */
export const CORRECTIONS: Record<string, { says: string; corrects: string[]; requires: Source[] }> = {
  "execution-fence-scope": {
    says: "一次批准多个文件夹",
    corrects: ["/authorities/[id=execution-fence-scope]/level", "/authorities/[id=execution-fence-scope]/gaps"],
    requires: [
      { file: "codepuppy-desktop/crates/codepuppy-engine/src/sidecar_wire.rs", contains: ["fence-revision"] },
      { file: "codepuppy-desktop/crates/codepuppy-engine/src/managed.rs", contains: ["revise_fence"] },
      {
        file: "codepuppy-desktop/apps/desktop/src/composition/managed_engine.rs",
        contains: ["LiveFence", "revise_fence"],
      },
      {
        file: "codepuppy-desktop/crates/codepuppy-permissions/src/unfence.rs",
        contains: ["UNSANDBOXED_AGENT", "may_leave_fence"],
      },
      { file: "codepuppy-desktop/apps/desktop/src/application/sidecar_answers.rs", contains: ["unfence"] },
    ],
  },
  "execution-host-is-bundled": {
    says: "execution-host.ts",
    corrects: ["/authorities/[id=execution-fence-scope]/carriedBy"],
    requires: [
      { file: "packages/ext/host/main/sidecar.ts", contains: ["await installExecutionHost("] },
      { file: "packages/ext/host/main/execution-host.ts", contains: ["export async function installExecutionHost"] },
      { file: "scripts/native-package/engine-runtime.ts", contains: ['"host/main/sidecar.ts"'] },
      { file: "scripts/native-package/candidate.ts", contains: ["sidecar.js"] },
    ],
  },
  "tool-policy-partitions": {
    says: "policy_account",
    corrects: ["/authorities/[id=tool-policy-partitions]/gaps"],
    requires: [
      {
        file: "codepuppy-desktop/crates/codepuppy-permissions/src/partitions.rs",
        contains: ["pub fn policy_account"],
      },
      { file: "codepuppy-desktop/apps/desktop/src/composition/managed_engine.rs", contains: ["policy_account"] },
      { file: "codepuppy-desktop/crates/codepuppy-engine/src/sidecar_wire/launch.rs", contains: ["policy_account"] },
    ],
  },
  "unattended-run-permissions": {
    says: "publish_unattended",
    corrects: ["/authorities/[id=unattended-run-permissions]/gaps"],
    requires: [
      { file: "codepuppy-desktop/crates/codepuppy-automation/src/lib.rs", contains: ["AUTOMATIC_AGENT", '"build"'] },
      { file: "codepuppy-desktop/apps/desktop/src/composition/engine.rs", contains: ["publish_unattended"] },
      {
        file: "codepuppy-desktop/apps/desktop/src/application/automation_host.rs",
        contains: ["publish_unattended", "workspace_directory"],
      },
    ],
  },
}
