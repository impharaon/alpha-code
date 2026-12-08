// Canonical frontend composition manifest.
//
// This is deliberately broader than a URL sitemap: Code Puppy mounts user-visible ownership
// boundaries as routes, overlays, inline takeovers, and boot-time recovery hosts. Keep
// mutable delivery state in GitHub; this file records only executable composition facts.

import type { SurfaceId } from "./codepuppy-surfaces"
import type { Route } from "./route-manifest"

export const FRONTEND_SURFACE_MANIFEST_VERSION = 1

export type FrontendSurfaceLineage = "codepuppy" | "opencode" | "hybrid"
export type FrontendSurfaceAvailability = "default" | "gated" | "development"

export type FrontendSurfaceMount =
  | { kind: "route"; path: string; host: "app-router"; role: "page" | "redirect" }
  | { kind: "overlay"; host: string }
  | { kind: "inline"; route: "*" | "session"; slot: string }
  | { kind: "boot"; host: string; phase: "pre-window" | "renderer" }
  /** #1908:外壳的模式页(定制中心、自动化、设置)—— 挂在外壳主区的模式槽里,随文档流排版,不是全页浮层。 */
  | { kind: "shell-mode"; mode: "extensions" | "automations" | "settings"; slot: "main" }

export interface FrontendSurfaceEntry {
  id: string
  label: string
  description: string
  owner: string
  lineage: FrontendSurfaceLineage
  /**
   * Intended end-state lineage (设计意图,非当前态). `target !== lineage` marks a
   * surface still being replaced — the replacement backlog, queryable via
   * `frontendSurfacesPendingReplacement()`. `target === lineage` is stable (either
   * already codepuppy-owned, or a deliberately kept upstream compat surface). Method:
   * docs/design/system/replacing-opencode.md. Sequencing/priority live in Issues,
   * never here.
   */
  target: FrontendSurfaceLineage
  mount: FrontendSurfaceMount
  availability: FrontendSurfaceAvailability
  source: string
  releaseSurface?: SurfaceId
  entrypoints: readonly string[]
  transitions: readonly { label: string; target: string }[]
}

/**
 * Top-level composition boundaries only. Small popovers, tabs, and leaf controls belong to
 * their enclosing surface and must not become independent entries merely because they render.
 */
export const FRONTEND_SURFACE_MANIFEST = [
  {
    id: "route.home",
    label: "首页",
    description: "Code Puppy 自有首页叶；致命渲染错误进入 Code Puppy Recovery，不改变 composition。",
    owner: "codepuppy.home",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "route", path: "/", host: "app-router", role: "page" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/CodePuppyHome.tsx",
    releaseSurface: "home",
    entrypoints: ["应用启动", "侧栏品牌按钮", "返回首页"],
    transitions: [
      { label: "首页提交", target: "route.session" },
      { label: "选择项目新会话", target: "route.session-admission" },
      { label: "打开已有会话", target: "route.session" },
    ],
  },
  {
    id: "route.directory",
    label: "项目入口重定向",
    description: "兼容深链入口；外壳路由处置把 /:dir 重定向到同一项目的 session admission。",
    owner: "codepuppy.shell",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "route", path: "/:dir", host: "app-router", role: "redirect" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/shell/routes.ts",
    entrypoints: ["兼容深链", "项目导航"],
    transitions: [{ label: "Navigate session", target: "route.session-admission" }],
  },
  {
    id: "route.session-admission",
    label: "新会话准入",
    description: "无 session id 的兼容路由；外壳创建 draft 后转入 Code Puppy 新会话页。",
    owner: "codepuppy.shell",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "route", path: "/:dir/session", host: "app-router", role: "redirect" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/shell/routes.ts",
    entrypoints: ["侧栏新会话", "项目入口重定向"],
    transitions: [{ label: "创建 draft", target: "route.new-session" }],
  },
  {
    id: "route.new-session",
    label: "新会话",
    description: "Code Puppy 自有 draft 叶；保留上游 DraftProviders 与 tab 晋升生命周期。",
    owner: "codepuppy.new-session",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "route", path: "/new-session?draftId=…", host: "app-router", role: "page" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-new-session.tsx",
    releaseSurface: "newSession",
    entrypoints: ["新会话准入", "draft 深链"],
    transitions: [{ label: "首次提交并晋升", target: "route.session" }],
  },
  {
    id: "route.session",
    label: "会话工作区",
    description: "Code Puppy 自有会话工作区叶（顶栏/时间线/右栏四面板），零消费上游 session 叶；这是该路由唯一的组合。",
    owner: "codepuppy.session-seam",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "route", path: "/:dir/session/:id", host: "app-router", role: "page" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx",
    releaseSurface: "session",
    entrypoints: ["首页提交", "新会话晋升", "侧栏会话", "通知深链"],
    transitions: [
      { label: "新建会话", target: "route.session-admission" },
      { label: "返回首页", target: "route.home" },
    ],
  },
  {
    id: "shell.sidebar",
    label: "Code Puppy 侧栏",
    description: "全路由常驻的 Code Puppy 导航壳，拥有项目、会话和非 URL 工作面的入口。",
    owner: "codepuppy.sidebar",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "inline", route: "*", slot: "app-shell" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/shell/chat-sidebar.tsx",
    entrypoints: ["AppShell"],
    transitions: [
      { label: "首页", target: "route.home" },
      { label: "新会话", target: "route.session-admission" },
      { label: "定制中心", target: "overlay.extensions" },
      { label: "自动化", target: "overlay.automations" },
    ],
  },
  {
    id: "overlay.onboarding",
    label: "首次使用引导",
    description: "Code Puppy 自有全局 onboarding overlay，不改变当前内存路由。",
    owner: "codepuppy.onboarding",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "overlay", host: "app-root" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/CodePuppyOnboarding.tsx",
    entrypoints: ["首次启动门控"],
    transitions: [{ label: "完成或关闭", target: "current-route" }],
  },
  {
    id: "overlay.extensions",
    label: "定制中心",
    description: "Code Puppy 外壳的定制中心模式页，挂在主区模式槽里；由模块级瞬态状态开合，URL 保持不变。",
    owner: "codepuppy.extension-hub",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "shell-mode", mode: "extensions", slot: "main" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/extensions/extension-hub.tsx",
    entrypoints: ["侧栏定制中心", "Composer 扩展入口"],
    transitions: [{ label: "关闭", target: "current-route" }],
  },
  {
    id: "overlay.automations",
    label: "自动化",
    description: "Code Puppy 外壳的自动化模式页，挂在主区模式槽里；关闭回到原路由，打开运行记录可跳入会话。",
    owner: "codepuppy.automations",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "shell-mode", mode: "automations", slot: "main" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/features/automations/automations-page.tsx",
    entrypoints: ["侧栏自动化"],
    transitions: [
      { label: "关闭", target: "current-route" },
      { label: "打开运行会话", target: "route.session" },
    ],
  },
  // REQ-126 AC3（#654）：`overlay.artifacts`（全页产物工作台）已下线 —— 侧栏入口与全页挂载都删了，
  // 它不再是一个可组合的 surface。产物只经会话右栏 artifacts 面板到达，那属于 route.session 的组合，
  // 与其余三个右栏面板一样不单列条目。
  {
    id: "inline.composer",
    label: "会话 Composer",
    description:
      "CodePuppyComposer 在 seam 会话页直挂（session-composer-dock，零 Portal/零选择器/零收养）；旧 ComposerTakeover DOM 接管已删除。",
    owner: "codepuppy.composer",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "inline", route: "session", slot: "composer" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/session-workspace/session-composer-dock.tsx",
    entrypoints: ["会话工作区"],
    transitions: [{ label: "提交消息", target: "route.session" }],
  },
  {
    id: "overlay.model-picker",
    label: "模型选择器",
    description: "Code Puppy Composer 锚定的自有 picker；通过 typed model list/switch contract 读取并切换。",
    owner: "codepuppy.composer-model",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "overlay", host: "codepuppy-composer-model" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer-model.tsx",
    entrypoints: ["首页 Composer", "会话 Composer"],
    transitions: [{ label: "选择或关闭", target: "current-route" }],
  },
  {
    id: "inline.timeline",
    label: "会话时间线",
    description: "Code Puppy 自有 typed 时间线 leaf：SDK 数据源、行模型/虚拟化/卡片全集；旧的上游 DOM 注入与 reskin CSS 已退役删除。",
    owner: "codepuppy.session-timeline",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "inline", route: "session", slot: "timeline" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/session-timeline.tsx",
    entrypoints: ["会话工作区"],
    transitions: [{ label: "消息定位", target: "route.session" }],
  },
  {
    id: "overlay.settings",
    label: "设置",
    description: "Code Puppy 外壳的设置模式页，挂在主区模式槽里；通用、快捷键与扩展存储只消费 typed adapters。",
    owner: "codepuppy.settings",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "shell-mode", mode: "settings", slot: "main" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/features/settings/settings-page.tsx",
    entrypoints: ["侧栏账户菜单", "命令面板"],
    transitions: [{ label: "返回应用", target: "current-route" }],
  },
  {
    id: "overlay.session-search",
    label: "会话搜索",
    description:
      "Code Puppy 自有会话搜索；壳内唯一的 command.palette 注册点，按标题过滤已加载会话并按结果来源 server 跳转。",
    owner: "codepuppy.session-search",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "overlay", host: "app-root" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/features/command-palette/command-palette.tsx",
    entrypoints: ["侧栏搜索", "命令面板快捷键"],
    transitions: [
      { label: "打开搜到的会话", target: "route.session" },
      { label: "关闭", target: "current-route" },
    ],
  },
  {
    id: "inline.permission",
    label: "权限确认",
    description: "Code Puppy 自有确认面读取公开 PermissionV2 请求，并通过 Code Puppy Dialog 原子提交三态决定。",
    owner: "codepuppy.permission",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "overlay", host: "codepuppy-permission-dialog" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/permission-watcher.tsx",
    entrypoints: ["工具权限请求"],
    transitions: [{ label: "回复后继续", target: "route.session" }],
  },
  {
    id: "overlay.dialog",
    label: "通用 Dialog",
    description:
      "通用上游消费者显式进入唯一 Code Puppy Dialog host；Settings、Model、Provider 与 Permission 仍由各自迁移线负责。",
    owner: "codepuppy.dialog",
    lineage: "hybrid",
    target: "codepuppy",
    mount: { kind: "overlay", host: "codepuppy-dialog-root" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/Dialog.tsx",
    entrypoints: ["各 Code Puppy/上游确认流程"],
    transitions: [{ label: "确认或关闭", target: "current-route" }],
  },
  {
    id: "boot.recovery",
    label: "启动恢复",
    description: "产品窗口创建前由独立、最小 preload 的 Code Puppy renderer 呈现 DbSafety 恢复动作。",
    owner: "codepuppy.recovery",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "boot", host: "codepuppy-recovery-window", phase: "pre-window" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/RecoverySurface.tsx",
    entrypoints: ["数据库损坏", "数据库版本过新"],
    transitions: [
      { label: "恢复后启动", target: "route.home" },
      { label: "退出", target: "application-exit" },
    ],
  },
  {
    id: "inline.surface-recovery",
    label: "页面恢复",
    description:
      "唯一运行时 Code Puppy Recovery host；承接 sidecar 停手、surface 崩溃与失败记录保存重试，绝不 reload legacy。",
    owner: "codepuppy.recovery",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "overlay", host: "codepuppy-runtime-recovery-root" },
    availability: "default",
    source: "packages/ui-mac/src/renderer/codepuppy-ui/RuntimeRecoveryHost.tsx",
    entrypoints: ["Sidecar 自动恢复停手", "Code Puppy route 叶致命渲染错误", "错误记录保存失败"],
    transitions: [{ label: "执行安全恢复动作", target: "current-route" }],
  },
  {
    id: "dev.surface-map",
    label: "Frontend Surface Map",
    description: "由本 Manifest 生成的开发检查面板；不加入产品路由，不进入生产构建。",
    owner: "codepuppy.dev-surface-map",
    lineage: "codepuppy",
    target: "codepuppy",
    mount: { kind: "overlay", host: "dev-inspector-root" },
    availability: "development",
    source: "packages/ui-mac/src/renderer/dev/surface-map-inspector.tsx",
    entrypoints: ["右上角 MAP 按钮", "Cmd/Ctrl + Shift + M"],
    transitions: [{ label: "关闭", target: "current-route" }],
  },
] as const satisfies readonly FrontendSurfaceEntry[]

export type FrontendSurfaceId = (typeof FRONTEND_SURFACE_MANIFEST)[number]["id"]

export function frontendSurfaceById(id: string) {
  return FRONTEND_SURFACE_MANIFEST.find((surface) => surface.id === id)
}

/**
 * The replacement backlog: surfaces whose intended end-state differs from their
 * current lineage (`target !== lineage`). Sequencing/priority is NOT here — it
 * lives in GitHub Issues + the Alpha Delivery Project. See
 * docs/design/system/replacing-opencode.md.
 */
export function frontendSurfacesPendingReplacement() {
  return FRONTEND_SURFACE_MANIFEST.filter((surface) => surface.target !== surface.lineage)
}

export function frontendSurfaceIdForRoute(route: Route): FrontendSurfaceId | undefined {
  if (route.identity.routeId === "home") return "route.home"
  if (route.identity.routeId === "directory") return "route.directory"
  if (route.identity.routeId === "session-admission") return "route.session-admission"
  if (route.identity.routeId === "new-session") return "route.new-session"
  if (route.identity.routeId === "legacy-session" || route.identity.routeId === "session") return "route.session"
  if (route.identity.routeId === "settings") return "overlay.settings"
  if (route.identity.routeId === "dialog") return "overlay.dialog"
  if (route.identity.routeId === "recovery") return "inline.surface-recovery"
  return undefined
}
