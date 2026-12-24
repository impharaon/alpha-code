/** REQ-090 Settings persisted in default.dat/settings.v3. */
export type CodePuppySettings = {
  general: {
    autoSave: boolean
    releaseNotes: boolean
    followup: "queue" | "steer"
    showFileTree: boolean
    showNavigation: boolean
    showSearch: boolean
    showStatus: boolean
    showTerminal: boolean
    showReasoningSummaries: boolean
    shellToolPartsExpanded: boolean
    editToolPartsExpanded: boolean
    showSessionProgressBar?: boolean
    showCustomAgents: boolean
    /** 打开代码 / 文本文件用的编辑器 bundle id(`shared/editor-apps.ts`);空串 = 系统默认。 */
    openFilesWith: string
    mobileTitlebarPosition: "top" | "bottom"
    newLayoutDesigns?: boolean
    layoutTransitionEligible?: boolean
    newInterfaceNoticeDismissed?: boolean
    shouldDisplayTabsToast?: boolean
  }
  appearance: {
    fontSize: number
    mono: string
    sans: string
    terminal: string
    /** 原生桌面保存的明暗选择。这一代客户端的明暗仍由 `renderer/stores/theme.tsx` 自己保存,不读也不写这一项。 */
    colorScheme: "system" | "light" | "dark"
  }
  keybinds: Record<string, string>
  permissions: {
    autoApprove: boolean
  }
  notifications: {
    agent: boolean
    permissions: boolean
    errors: boolean
  }
  /** #2000 样张 #settings-memory-storage:长期记忆带不带进对话(关了 main 把带入的那份写空)。 */
  memory: {
    inject: boolean
    /** 每次对话最多带入几条(1–40);main 写进渲染目录的 limit.json,ext 读时按它截。 */
    maxItems: number
  }
  /** #2000 样张 #settings-models-byok:新对话默认模型,`服务商 id/模型 id`;空 = 自动(平台声明的默认)。 */
  models: {
    newChat: string
  }
  sounds: {
    agentEnabled: boolean
    agent: string
    permissionsEnabled: boolean
    permissions: string
    errorsEnabled: boolean
    errors: string
  }
}

export const CODEPUPPY_SETTINGS_DEFAULTS: CodePuppySettings = {
  general: {
    autoSave: true,
    releaseNotes: true,
    // #2000 样张 #shell-settings:「回答进行中继续发送」默认排队。
    followup: "queue",
    showFileTree: false,
    showNavigation: false,
    showSearch: false,
    showStatus: false,
    showTerminal: false,
    showReasoningSummaries: false,
    shellToolPartsExpanded: false,
    editToolPartsExpanded: false,
    showSessionProgressBar: true,
    showCustomAgents: false,
    openFilesWith: "",
    mobileTitlebarPosition: "top",
    // #1476:上游「Introducing tabs」推广卡不显示(主进程设置适配器同样把它钉为 false)。
    shouldDisplayTabsToast: false,
  },
  appearance: {
    fontSize: 14,
    mono: "",
    sans: "",
    terminal: "",
    colorScheme: "system",
  },
  keybinds: {},
  permissions: {
    autoApprove: false,
  },
  memory: {
    inject: true,
    maxItems: 5,
  },
  models: {
    newChat: "",
  },

  notifications: {
    agent: true,
    permissions: true,
    errors: false,
  },
  sounds: {
    agentEnabled: true,
    agent: "staplebops-01",
    permissionsEnabled: true,
    permissions: "staplebops-02",
    errorsEnabled: true,
    errors: "nope-03",
  },
}

export type SettingsAuthority = {
  value: CodePuppySettings
  /** Opaque compare-and-set token; callers must not interpret it. */
  revision: string
}

export type SettingsReadResult =
  | ({ ok: true } & SettingsAuthority)
  | { ok: false; code: "read-failed" }
  | { ok: false; code: "authority-invalid"; revision: string }

export type SettingsValidateResult = { ok: true } | { ok: false; code: "invalid-input" }

/**
 * design §4.5:window 级设置协调器(串行队列 + revision 冲突内部重基两次)。`CodePuppySettings`
 * 是唯一设置类型;renderer 各处只经此协调器改设置,不另开写队列。
 */
export type SettingsAuthorityCoordinator = {
  read(): Promise<SettingsAuthority>
  update(change: (current: CodePuppySettings) => CodePuppySettings): Promise<SettingsAuthority>
  /**
   * 显式修复入口:读取得到 `authority-invalid` 时,以 `{ value: CODEPUPPY_SETTINGS_DEFAULTS, revision }`
   * 为重基初值覆写恢复(只在用户显式修复时调用,update 不会静默覆盖损坏的设置)。读取正常时等同 update。
   */
  repair(change?: (current: CodePuppySettings) => CodePuppySettings): Promise<SettingsAuthority>
  subscribe(listener: (snapshot: SettingsAuthority) => void): () => void
}

export type SettingsWriteResult =
  | ({ ok: true; changed: boolean } & SettingsAuthority)
  | {
      ok: false
      code: "invalid-input" | "read-failed" | "revision-conflict" | "write-failed"
      authoritative?: SettingsAuthority
      revision?: string
    }

/** Renderer-safe GC projection. Keep this list closed: no reason, digest, path, bytes or warning detail. */
export type ExtensionStorageResult = {
  code: "ok" | "busy" | "fail-closed" | "worker-failed"
  blobsTotal: number
  sweepableCount: number
  sweptCount: number
  keptByGrace: number
  warningCount: number
}

export type ExtensionStorageSnapshot =
  | { state: "not-run" | "checking" | "collecting"; result: null }
  | { state: "ready"; result: ExtensionStorageResult }
