// Registration names for main's package writes. PackagesStore owns serialization and recovery.
export const GATED_WRITE_CHANNELS = {
  hostCodeRecover: "ext-host-code-recover",
  hostCodeConfirm: "ext-host-code-confirm",
  installCatalog: "ext-install-catalog",
  installPackage: "ext-install-package",
  installFromSource: "ext-install-from-source",
  setPackageState: "ext-set-package-state",
  /** D6 片 6b:本机文件条目的开关 / 移除 / 重新加入(只写账本绑定,不碰来源文件)。 */
  setNativeSourceState: "ext-set-native-source-state",
  savePackageSecrets: "ext-save-package-secrets",
  uninstallV2: "ext-uninstall-v2",
  /** `#698`:整包卸载。与 `uninstallV2` 分开是因为**意图形状不同** —— 这里传的是 packageId,
   *  而 main 要删什么完全由它自己的账本图算出;把它塞进 key-based 卸载会让 renderer 的一次
   *  点击可以指名某个 child 而实际删掉一整个包。 */
  uninstallPackage: "ext-uninstall-package",
  setInstallState: "ext-set-install-state",
  removeMcpLegacy: "ext-remove-mcp",
  persistMcp: "ext-persist-mcp",
  importAgentConfirm: "ext-import-agent-confirm",
  /** REQ-234 `#1529`:请 ext 调度器重载(global 或某项目目录;等会话空闲,`force` = 用户「现在重载」)。
   *  它不写账本与 config,但它改变引擎正在用什么 —— 与安装体同一道恢复准入(半恢复的根上不该重载)。 */
  reloadRequest: "ext-reload-request",
} as const


export const HUB_READ_CHANNELS = {
  hubView: "ext-hub-view",
  hubRequest: "ext-hub-request",
  sourcesSearch: "ext-sources-search",
} as const

/** Main-owned source preparation and installed package reads never enter the write mutex. */
export const LOCAL_PACKAGE_READ_CHANNELS = {
  preparePluginSource: "ext-prepare-plugin-source",
  /** 列出本机已装的 V3 包图(安全投影)。 */
  listInstalledPackages: "ext-installed-packages",
  /** D6 片 6b:本机文件条目行(账本绑定 + 本进程见过的来源 + 说明 + 项目同意)。 */
  listNativeSources: "ext-native-sources",
  /** 逐包对照来源查有没有更新;只发出候选,安装仍走既有写通道。 */
  checkPackageUpdates: "ext-check-package-updates",
  /** 安装前核对包里的连接器与语言服务要启动的程序,本机缺哪些(不执行任何程序)。 */
  preflightPackageSource: "ext-preflight-package-source",
  /** 定制中心单个技能 / 助手的详情(包账本里的条目或看得见的本机绑定;只读)。 */
  entityDetail: "ext-entity-detail",
} as const
