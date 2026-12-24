// What main tells the engine about where plugins come from: the sources and what a search found in them, the subject of an install the
// assistant asks for, and what a package still needs from the user. Types only: main fills them, the extension reads them.
import type { ConnectorApp, ConnectorSetup } from "@codepuppy/kernel"
import type { InstallConnectsV1 } from "./plugin-install"

/** The channel of the catalog that main reads its packages from. */
export type ChannelName = "stable" | "preview" | "dev"
/** Whether this Mac can run a container connector now. */
export type DockerStateV1 = "ready" | "not-installed" | "not-running"
export type PluginSourceIdV1 = "catalog" | "claude-marketplace" | "codex-marketplace" | "opencode-npm" | "mcp-registry"
export type SourceStatusV1 =
  | { source: PluginSourceIdV1; status: "ok"; matched: number; skipped: number }
  | { source: PluginSourceIdV1; status: "failed"; reason: "network" | "http" | "format"; detail: string }
export type CandidateV1 = {
  id: string; source: PluginSourceIdV1; name: string; displayName: string; description: string; kind: "plugin" | "mcp" | "skill" | "agent"
  sameAs?: string
  installed?: { packageId: string; enabled: boolean }
  publisher?: { kind: "github"; account: string } | { kind: "domain"; domain: string }
  /** #2000: where it runs — on this Mac (`local`) or as a hosted service (`cloud`); absent when the source does not say. */
  runs?: "local" | "cloud"
  /** #2000: the user must sign in or enter a key or setting before it works. */
  needsLogin?: boolean
  /** #2000: the app, add-on and last user step a local connector in it needs, as its catalog entry declares (kernel revision 6). */
  setup?: ConnectorSetup
  /** #2000: the loopback ports on this Mac its local connector reaches (an app add-on's server), as the package declares. */
  loopbackPorts?: number[]
  /** Revision 7: the app (by bundle ID) whose own open endpoints its local connector reaches while it runs. */
  appEndpoints?: ConnectorApp
  /** Revision 7: its local connector is this container image (not pinned yet when searched). */
  container?: { image: string }
  upstream: { repository?: string; commit?: string; path?: string; serverName?: string; version?: string; npm?: string }
}
/** `docker` (DESIGN-connector-local-reach C-1/C-2): given only when a candidate runs in a container — main's Docker state now. */
export type SourceSearchResultV1 = { searchId: string; query: string; sources: SourceStatusV1[]; candidates: CandidateV1[]; docker?: DockerStateV1 }

/**
 * #2000(冻结稿 #hub-in-chat):助手发起安装时审批卡上的主题 —— 名称与来源,外加卡上「安装 <名称> 连接器？」的种类和
 * 「内容 / 需要」两行。种类来自候选,内容与需要来自已验目录包;referenceDigest 同时绑住那份包的内容(审计 R2 #1)。
 */
export type InstallSubjectV1 = {
  name: string
  source: PluginSourceIdV1 | "created"
  kind?: CandidateV1["kind"]
  contents?: InstallSubjectContentsV1
  needs?: InstallSubjectNeedV1[]
  /** 目录包写明的出品方(`ownership.authored`:Code Puppy / 官方上游 / 第三方社区);没写或认不出 ⇒ 不写,卡上「来源」仍是定制中心。 */
  publisher?: InstallSubjectPublisherV1
  /** #2000:安装计划里每个会被放行连这台 Mac 上端口的本机连接器,卡上各一行(连哪个应用或连接器、哪些端口)。 */
  connects?: InstallConnectsV1[]
  /** #2000:这个候选或自制插件会按定制中心里同一个条目安装,端口只按该条目自己声明的给。 */
  listed?: true
}
export type InstallSubjectPublisherV1 = "codepuppy" | "official" | "community"
export type InstallSubjectContentsV1 = { connectors?: number; skills?: number; agents?: number; commands?: number; tools?: number }
export type InstallSubjectNeedV1 = "sign-in" | "key"

export type PackageAuthorizationItemV1 =
  | { kind: "mcp-version"; componentId: string; prerequisiteId: string; serviceName: string; label: string; key: string; token: string; value: string; suggestion?: string }
  | { kind: "option"; componentId: string; prerequisiteId: string; serviceName: string; label: string; key: string; type: "string" | "number" | "boolean"; description: string; required: boolean; sensitive: boolean; helpUrl?: string; configured: boolean; value?: string | number | boolean }
  | { kind: "secret"; componentId: string; prerequisiteId: string; serviceName: string; label: string; description?: string; helpUrl?: string; optional?: boolean; saved: boolean }
  /** `required`: the package declares the account needed before the connector works; otherwise the service only offers one. */
  | { kind: "mcp-oauth"; componentId: string; prerequisiteId: string; serviceName: string; label: string; required: boolean; authenticated: boolean; status: string }
  | { kind: "connection"; componentId: string; prerequisiteId: string; serviceName: string; label: string; ready: boolean }
export type PackageAuthorizationResultV1 =
  | { ok: true; packageId: string; items: PackageAuthorizationItemV1[] }
  | { ok: false; reason: string }
