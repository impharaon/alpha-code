// alpha-code ↔ platform 授权(browser-delegated OAuth/PKCE)。全部落自有 ui-mac 包,零改 opencode
// 源码(ADR-002/005)。当前契约与时序见 docs/contracts/platform-integration.md —— web(alpha-web)是 session
// 唯一权威,app 只持 token,续期/撤销/设备管理都在 web 侧。
//
// 三道接缝:
//   ① 发起   startAuth(): 生成 PKCE(verifier+state) → shell.openExternal(<CODEPUPPY_WEB_URL>/auth/authorize…)
//   ② 回调   handleAuthDeepLink(url): manifest auth callback + code/state → 校验 state → 换 token
//            → safeStorage 加密存(系统钥匙串,不落明文 codepuppy.env)。
//   ③ 消费   applyAuthEnv(): 据 purpose-keyed token bundle+mode 写 process.env(CODEPUPPY_BASE_URL/CODEPUPPY_API_KEY →
//            codepuppy-models.ts 的模型代理 provider;CODEPUPPY_MCP_TOKEN → 云 MCP 的 {file:} header 通道,#1195;
//            CODEPUPPY_CLOUD_MCP_URL/CODEPUPPY_CLOUD_TOKEN →
//            sidecar.ts 的 mcp.cloud)。env 在 sidecar fork 前算一次(server.ts 注释),身份/在场性变化
//            通过同 host/port/password 的受控 sidecar respawn 继承;同身份续期只原子重写凭据文件,
//            引擎在请求边界现读(REQ-236 `#1562`,applyCredentials)。
//
// dev:DEV_PLATFORM_TOKEN 把"已登录 + platform"静态短路,跳过 ①②(doc §A,不等 web)。

import { createHash, randomBytes, randomUUID } from "node:crypto"
import { readFileSync, rmSync } from "node:fs"
import { join } from "node:path"
import { app, safeStorage, shell, type BrowserWindow } from "electron"
import {
  ContractIncompatibleError,
  decodeTokenClaims,
  requireTokenPurpose,
  type RoutePurpose,
} from "@codepuppy/contracts-consumer"
import type { AuthErrorCode, AuthMode, AuthState } from "../preload/types"
import { getLogger } from "./logging"
import { CODEPUPPY_PATHS, type CodePuppyEndpoints } from "../shared/codepuppy-config"
import { deepLinkFor, matchAuthDeepLink } from "../shared/route-manifest"
import { hasUsableLifetime, isTokenExpired, shouldRefreshToken } from "./codepuppy-auth-clock"
import { decodeEndpointDiscovery, inheritedEngineEndpointEnv, preferredEndpoints, resolveEndpoints, setDiscoveredEndpoints } from "./codepuppy-endpoints"
import { reportContractFailure } from "./codepuppy-contract-health"
import { parseAccessTokenIdentity } from "./codepuppy-auth-identity"
import { errorOutcome, markStartupTimeline } from "./startup-timeline"
import type { HotApplyOutcome } from "./codepuppy-secret-files"
import type { SidecarRespawnTrigger } from "./sidecar-lifecycle"
import type { StoredSecretProbe } from "./keychain-name-migration"
import { layoutPaths } from "./user-data-layout"
import { writeLayerFile } from "./layer-file"

export { parseAccessTokenIdentity } from "./codepuppy-auth-identity"

type StoredAuth = {
  mode: AuthMode
  platformAccessTokens?: Partial<Record<RoutePurpose, string>>
  refreshToken?: string
  sessionId?: string
  expiresAt?: number
  /** access token 的签发寿命(ms)——B2 刷新提前量按它算(见 codepuppy-auth-clock.ts);旧凭证可缺。 */
  lifetimeMs?: number
  /** `#1195`(REQ-144 T2):登录铸的云 MCP 凭证(`token_use=mcp_access`,aud = …/mcp)。
   *  不透明保存 —— 不经 `decodeTokenClaims`(那个 decoder 钉死 platform_access/codepuppy-platform-api,
   *  对本 token 结构性不适用);随每次信封轮换整体覆盖,信封缺席 ⇒ 清除(I6 fail-closed)。 */
  mcpAccessToken?: string
  /** REQ-160(`#1324`):对话存档上报面的凭证(alpha-web 令牌端点的**顶层兄弟字段**,不进
   *  `platform_access_tokens` map)。与 `mcpAccessToken` 同法不透明保存 —— 真伪由上报面的 RS 验;
   *  随每次信封轮换整体覆盖,信封缺席 ⇒ 清除(缺席无回退)。 */
  archiveAccessToken?: string
  account?: { email?: string; plan?: string }
  /** alpha-web#283 AC4:这份凭据是用哪个 OAuth 客户端 id 签出 / 最近一次刷新的。登录与续期提交时写成
   *  `CLIENT_ID`;0.1.24 及更早写下的凭据没有这个字段。≠ `CLIENT_ID` ⇒ 在任何平台调用之前先用当前 id
   *  强制刷新一次,刷新成功前这份凭据不进 env、不交给任何调用方(见 `issuedToCurrentClient`)。
   *  与令牌同一次 `persist()` 落盘,所以「换了令牌却没记下标记」不可能出现;登出整份清掉。 */
  clientId?: string
}

export type TokenResponse = {
  platform_access_tokens: Record<RoutePurpose, string>
  /** `#1195`:可选顶层字段(基线 §2.2 —— 永不进 `platform_access_tokens` map)。缺席合法
   *  (alpha-web T1 未部署时就是缺席);存在则必须是非空字符串,余下当不透明凭证。 */
  mcp_access_token?: string
  /** REQ-160(`#1324`):同为可选顶层字段。缺席合法(alpha-web 上报面未部署时就是缺席);
   *  存在则必须是非空字符串。 */
  archive_access_token?: string
  refresh_token?: string
  session_id?: string
  expires_in?: number
  email?: string
  plan?: string
  /** ① optional endpoint discovery — alpha-web may tell the app where the gateway/account live, so a
   *  moved backend updates clients without a release (see codepuppy-endpoints.ts). Producer side optional. */
  endpoints?: { schema_version: 1 } & CodePuppyEndpoints
}

// #602 M2 / #600 B3:「成功但结果不可用」必须与 refreshed 分开建模 —— 签发端返回 200 却给不出
// 可用有效期时,若当作 refreshed 提交,就会 generation++ → 换血 → expiresAt 仍未知 → 调度器
// 30 秒后再刷 → 再换血,永久重复(与 #601 同类的自激,只是触发源换成无效有效期)。
export type RenewalOutcome = "refreshed" | "still-valid" | "transient-failure" | "invalid-grant" | "unusable-response"
export type RenewalResult = {
  outcome: RenewalOutcome
  generation: number
  expiresAt?: number
  /** `refreshed` 时新 token 是否已在引擎生效:热应用成功即 true;走结构性重启时只有捕获代 ≥ 本次续期代的
   *  fork 健康完成才 true(REQ-236 `#1562`)。false = 平台仍恢复中。 */
  applied?: boolean
}

export type PlatformAccessTokenBundleErrorReason =
  | "missing-bundle"
  | "invalid-bundle"
  | "empty-bundle"
  | "unknown-purpose"
  | "invalid-token"
  | "missing-required-purpose"
  | "purpose-key-mismatch"

export class PlatformAccessTokenBundleError extends Error {
  readonly code = "platform-access-token-bundle-invalid"

  constructor(
    readonly reason: PlatformAccessTokenBundleErrorReason,
    readonly purpose?: RoutePurpose,
  ) {
    super(`Invalid platform_access_tokens bundle: ${reason}${purpose ? ` (${purpose})` : ""}`)
    this.name = "PlatformAccessTokenBundleError"
  }
}

const ROUTE_PURPOSES = [
  "model.invoke",
  "cloud.dispatch",
  "cloud.read",
  "artifact.read",
  "account.read",
] as const satisfies readonly RoutePurpose[]
const AUTH_ENV_PURPOSES = [
  ["model.invoke", "CODEPUPPY_API_KEY"],
  ["cloud.dispatch", "CODEPUPPY_CLOUD_TOKEN"],
] as const satisfies ReadonlyArray<readonly [RoutePurpose, "CODEPUPPY_API_KEY" | "CODEPUPPY_CLOUD_TOKEN"]>

// alpha-web#283(REQ-236 AC3):与 alpha-web `lib/oauth.ts` 的 OAUTH_CLIENTS 注册逐字相同;旧 id `alpha-code`
// 不并认。回调地址由路由清单派生(`codepuppy://auth/callback`),打包协议声明取同一份清单。
const CLIENT_ID = "codepuppy"
const REDIRECT_URI = deepLinkFor.authCallback()

// Endpoints come from the resolver (codepuppy-endpoints.ts): env override > userData pin > login discovery
// > shared/codepuppy-config default. webBase = alpha-web (C, identity/login/token).
// Env overrides CODEPUPPY_WEB_URL / CODEPUPPY_PLATFORM_URL still win.
const webBase = () => resolveEndpoints().web

let userDataPath = ""
let getWindow: () => BrowserWindow | null = () => null
/** #1686 R1 M1:全部产品窗口(菜单可以新建第二个)。未注入时只有 getWindow 那一个。 */
let getWindows: (() => BrowserWindow[]) | undefined
let respawnSidecar: (trigger: SidecarRespawnTrigger) => void = () => {}
// REQ-236 §2.1-2(`#1562`):续期提交后同步热应用凭据文件。缺省 = 还没有引擎可应用(setAuthDeps 之前),
// 与「还没 fork 过」同一结论:下一次 fork 的 syncSecretFiles 自然带上 env 里的新值。
let applyCredentials: () => HotApplyOutcome = () => "applied"
let onAuthChanged: () => void = () => {}
/** 身份代推进(登入 / 登出 / 清数据)时丢掉上一个账号的钱包窗口会话。 */
let onIdentityChanged: () => void = () => {}
let stored: StoredAuth = { mode: "byok" }
let pkce: { verifier: string; state: string } | null = null
let tokenGeneration = 0
// #601:身份代 —— 只有登入/登出推进,token 轮换不算。账户驱动刷新的 401 锁据此解锁,
// 所以「持续 401」不会因为一次普通续期就重新获得驱动 respawn 的资格。
let authIdentityEpoch = 0
// #600 M1 / REQ-236 `#1562`:续期需要结构性重启(凭据在场性变化或热写失败)时置位,直到捕获代 ≥ 它的
// fork 健康完成(markTokenGenerationApplied)—— 其间引擎仍握旧凭据或不存在,平台面保持 recovering。
// 普通续期热应用成功时从不置位。
let unappliedRenewalGeneration: number | null = null
// waitForApplied 的等待者:markTokenGenerationApplied(g) 解掉所有 generation ≤ g 的。
let appliedWaiters: Array<{ generation: number; resolve: (applied: boolean) => void }> = []
// #1543:最近一次续期因网络错误失败时所在的 token 代。只在仍是当前代时对外报 `refreshUnreachable`
// —— 续期成功 / 登录 / 登出 / 重新装载都推进 tokenGeneration,标记随之自然失效,不另设清除点。
let refreshUnreachableGeneration: number | null = null
/** 结构性续期等确认的上界。超时不取消重启(它有自愈阶梯),只是不再让调用方(account 401 路径)
 *  继续悬着:如实报 applied:false,平台面维持 recovering,直到那次 fork 健康完成。 */
const ROTATION_WAIT_MS = 10_000

// dev-only 静态短路。R1 Major4:此前任何构建读到 DEV_PLATFORM_TOKEN 都会把一个未知/过期的
// token 标成 ready 并物化给 sidecar —— 登录 shell 里设了这个变量的**生产**构建同样中招。
// 它只是 §A 的开发短路,故只在非 packaged 构建生效;packaged 里当它不存在。
function devPlatformToken(): string | undefined {
  try {
    if (app.isPackaged) return undefined
  } catch {
    return undefined // app 不可用(非 Electron 宿主)时同样保守失效
  }
  return process.env.DEV_PLATFORM_TOKEN
}

function log(message: string, meta?: unknown) {
  try {
    getLogger().log(message, meta)
  } catch {}
}
function warn(message: string, meta?: unknown) {
  try {
    getLogger().warn(message, meta)
  } catch {}
}

function authFilePath() {
  return layoutPaths(userDataPath).auth
}

function persist() {
  try {
    if (!safeStorage.isEncryptionAvailable()) {
      warn("codepuppy-auth: safeStorage unavailable, keeping auth in memory only")
      return
    }
    const enc = safeStorage.encryptString(JSON.stringify(stored)).toString("base64")
    writeLayerFile(authFilePath(), JSON.stringify({ v: 1, enc }))
  } catch (error) {
    warn("codepuppy-auth: persist failed", error)
  }
}

function load() {
  // 凭证文件存在但恢复失败必须 loud(B11):曾因 pre-ready 调用 safeStorage 静默失败,
  // 表现为"每次重启都要重新登录"却无任何日志线索(REQ-002 联调实锤,2026-07-03)。
  try {
    const read = readStoredAuth(authFilePath())
    if (read.state === "corrupt") {
      warn("codepuppy-auth: failed to restore stored credentials (corrupt file or keychain change)", read.error)
      return
    }
    if (read.state === "failed") {
      warn("codepuppy-auth: stored credentials present but safeStorage unavailable — staying logged-out")
      return
    }
    if (read.state === "absent" || !read.json) return // No stored auth yet — stay logged-out.
    const parsedAuth = JSON.parse(read.json) as StoredAuth
    stored = { ...parsedAuth, mode: parsedAuth.mode ?? "byok" }
  } catch (e) {
    warn("codepuppy-auth: failed to restore stored credentials (corrupt file or keychain change)", e)
  }
}

/**
 * #1571 钥匙串改名后的自检:登录文件还解得开吗。与 load() 走同一个读取函数,所以「自检解得开 = 启动读得出」。
 * 没有文件、或信封本身解析不出 ⇒ absent(信封坏与改名无关,用户本来就得重新登录;判 failed 会让每次启动都
 * 撤销迁移并退出);明文信封 ⇒ unencrypted;有密文而 safeStorage 不可用、或解密抛错 ⇒ failed。
 * 明文在这里用完即弃:不返回、不记日志。
 */
export function probeStoredAuthDecryption(dataPath: string): StoredSecretProbe {
  try {
    const read = readStoredAuth(layoutPaths(dataPath).auth)
    return read.state === "corrupt" ? "absent" : read.state
  } catch {
    return "failed"
  }
}

/** 读登录文件的信封并解密(load 与自检共用)。state 取自检的词汇:failed = 有密文但 safeStorage 不可用;
 *  corrupt = 信封解析不出。解密失败原样抛出。 */
function readStoredAuth(
  path: string,
):
  | { state: "absent" }
  | { state: "corrupt"; error: unknown }
  | { state: "failed" }
  | { state: "unencrypted"; json: string | undefined }
  | { state: "decrypted"; json: string } {
  let raw: string
  try {
    raw = readFileSync(path, "utf8")
  } catch {
    return { state: "absent" }
  }
  let parsed: { v: number; enc?: string; plain?: string } | null
  try {
    parsed = JSON.parse(raw)
  } catch (error) {
    return { state: "corrupt", error }
  }
  if (parsed === null) return { state: "corrupt", error: new Error("credential envelope is null") }
  if (parsed.v !== 1 || typeof parsed.enc !== "string" || "plain" in parsed) return { state: "absent" }
  if (!safeStorage.isEncryptionAvailable()) return { state: "failed" }
  return { state: "decrypted", json: safeStorage.decryptString(Buffer.from(parsed.enc, "base64")) }
}

function deriveState(): AuthState {
  const devToken = Boolean(devPlatformToken())
  const loggedIn = hasRequiredPlatformAccessTokens(stored.platformAccessTokens) || devToken
  // #602 M2:有效期未知/已过期 ⇒ recovering(isTokenExpired 已 fail-closed)。
  // #600 M1:续期走结构性重启、尚未确认时同样是 recovering —— sidecar 还握着旧凭据(普通续期热应用不置位)。
  // devPlatformToken() 只在非 packaged 构建返回值(见该函数),是没有续期手段的静态短路,
  // 按 fail-closed 会永久停在 recovering(违反 ③′2「fail-closed 必须有有界自证路径」),
  // 故 dev 短路报 ready;生产一律按 expiresAt + 换血结果判定。
  // alpha-web#283 AC4:旧客户端 id 签出的凭据在强制刷新成功前同样是 recovering(不可用,不是登出)。
  const platformReady =
    devToken ||
    (issuedToCurrentClient() && !isTokenExpired(stored.expiresAt, Date.now()) && unappliedRenewalGeneration === null)
  return {
    status: loggedIn ? "logged-in" : "logged-out",
    mode: stored.mode ?? "byok",
    account: stored.account,
    expiresAt: stored.expiresAt,
    ...(loggedIn ? { platformStatus: platformReady ? ("ready" as const) : ("recovering" as const) } : {}),
    ...(loggedIn && refreshUnreachableGeneration === tokenGeneration ? { refreshUnreachable: true } : {}),
    // #1686:不透明的登录代(不是账号标识),让渲染层的签名与本侧 publish 的身份判据一样细。
    ...(loggedIn ? { identityEpoch: authIdentityEpoch } : {}),
  }
}

// Broadcast IDENTITY changes only. doRefresh() calls publish() on every token rotation, but a
// rotation changes only expiresAt — never status/mode/account — so an unguarded broadcast made every
// auth-subscribed renderer surface (sidebar, model picker, model chain) re-fetch the account on every
// refresh. When a downstream endpoint 401s (→ triggers a refresh → publish → refetch → 401 → refresh)
// that closed into a ~50/s refresh/publish storm that flashed the whole UI. Suppress broadcasts whose
// identity signature is unchanged: fresh renderers still get current state via the `auth-get-state`
// invoke inside preload's subscribe(), so no subscriber is starved. expiresAt is intentionally NOT in
// the signature — a bare token rotation must not wake the UI.
let lastPublishedSig: string | undefined

/**
 * #1897(D-12):云能力就绪只看凭据与续期态,不看对话模型走平台还是自带密钥。主进程原生云工具、ext 的
 * `codepuppy_access` 与身份事实都读它;变化时推给每个已连接的 sidecar,不重启引擎。
 */
export type CloudAccessState = "ready" | "recovering" | "logged-out"
export function cloudAccessState(): CloudAccessState {
  const state = deriveState()
  if (state.status !== "logged-in") return "logged-out"
  return state.platformStatus === "ready" ? "ready" : "recovering"
}
const cloudAccessListeners = new Set<(state: CloudAccessState) => void>()
let lastCloudAccess: CloudAccessState | undefined
export function onCloudAccessChanged(listener: (state: CloudAccessState) => void): () => void {
  cloudAccessListeners.add(listener)
  return () => cloudAccessListeners.delete(listener)
}
function notifyCloudAccess() {
  const next = cloudAccessState()
  if (next === lastCloudAccess) return
  lastCloudAccess = next
  for (const listener of cloudAccessListeners) {
    try {
      listener(next)
    } catch (error) {
      getLogger().warn(`codepuppy-auth: cloud access listener threw: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
}

function publish() {
  notifyCloudAccess()
  // #1686 R1 M1:身份变化要送达每一个产品窗口,否则第二个窗口留着上一个账号的余额与结论。
  const wins = (getWindows ? getWindows() : [getWindow()]).filter((win): win is BrowserWindow => !!win && !win.isDestroyed())
  if (wins.length === 0) return
  const state = deriveState()
  const sig = JSON.stringify({
    status: state.status,
    mode: state.mode,
    email: state.account?.email,
    plan: state.account?.plan,
    platformStatus: state.platformStatus,
    // #1543:「正在续」与「续不上」对渲染层是两句不同的话 —— 只翻这一位也必须送达。
    refreshUnreachable: state.refreshUnreachable,
    // #1686:签发端的桌面令牌响应不带 email / plan,不先退出就换号时上面各项都不变 ——
    // 账号标记(`account.read` 的 sub 哈希,跨续期稳定)让真换号必发、纯续期仍不发。只进签名,不进推送的状态。
    identity: getAuthIdentityTag(),
  })
  if (sig === lastPublishedSig) return
  // R2 Minor2:先记账后发送会在 IPC 抛出时把这次状态「记成已发布」——后续同签名的 publish
  // (例如换血落定后补发的那次 ready)会被身份门控静默吞掉,平台面永远停在 recovering。
  // 只有真的送出去才记账;抛出降级为一条日志(权威状态仍可经 auth-get-state 回读)。
  // 任一窗口送达失败就不记账:下一次同签名的 publish 会重送全部窗口(同 R2 Minor2 的理由)。
  let delivered = true
  for (const win of wins) {
    try {
      win.webContents.send("auth-state", state)
    } catch (error) {
      delivered = false
      warn("codepuppy-auth: auth-state publish failed", error)
    }
  }
  if (delivered) lastPublishedSig = sig
}

// B11 复扫行16:登录整链失败不再只留日志 —— 推 auth-error 给 renderer(sidebar 订阅 → error toast),
// 用户从浏览器点完授权回到 app 时能看到「为什么没登录上」。main 无 i18n 设施,只送 code,文案在
// renderer 侧按 code 映射。已知边界:深链冷启动时窗口尚未建成 → 事件丢失(与登录成功路径的
// 「冷启动不 respawn」同一边界,ADR-017),用户所见 = 停留在未登录态。
function publishAuthError(code: AuthErrorCode) {
  const win = getWindow()
  if (win && !win.isDestroyed()) win.webContents.send("auth-error", { code })
}

// Map the current token + mode onto the env vars the sidecar reads. Preserve inherited user URL exports;
// app-filled addresses follow preferred endpoints on every generation. TOKEN vars are login-derived and written
// AUTHORITATIVELY (A8): applyAuthEnv also runs before each in-session respawn — which snapshots the
// CURRENT env, not a clean one — so the old set-if-unset left a STALE token after re-login (the proxy
// 401'd until a full quit). On logout the token vars are cleared explicitly + the sidecar respawns
// (see logout). DEV_PLATFORM_TOKEN acts as a static platform login.
export function applyAuthEnv() {
  const exported = inheritedEngineEndpointEnv()
  const devToken = devPlatformToken()
  // alpha-web#283 AC4:旧客户端 id 签出的凭据在强制刷新成功前一律不物化(连同下面的 MCP 凭证)——
  // 引擎拿不到它,就不会带着它去调平台。
  // #1897(D-12):这个判定只决定平台模型代理地址(`routesPlatformModels`);云工具在不在场看 cloudAccessState()。
  const routesPlatformModels =
    deriveState().status === "logged-in" &&
    (Boolean(devToken) || (stored.mode === "platform" && issuedToCurrentClient()))
  const ep = preferredEndpoints()
  const base = ep.platform
  delete process.env.CODEPUPPY_API_KEY
  delete process.env.CODEPUPPY_CLOUD_TOKEN
  delete process.env.CODEPUPPY_MCP_TOKEN
  // 不走平台模型时清掉应用自己写的平台模型地址(用户导出的保留),不留无凭据的平台节点。
  if (!routesPlatformModels && !exported.model) delete process.env.CODEPUPPY_BASE_URL
  if (!routesPlatformModels || !base) return
  if (!exported.model) process.env.CODEPUPPY_BASE_URL = `${base}${CODEPUPPY_PATHS.modelProxy}`
  // mcp: a discovered/pinned mcp URL wins; else derive from the CLOUD worker base (ADR-016: the MCP
  // facade lives on `alpha-cloud`, NOT the model gateway which 404s /mcp). ep.cloud always resolves
  // (has a default), so this points at alpha-cloud/mcp instead of the old gateway/mcp 404.
  if (!exported.cloud)
    process.env.CODEPUPPY_CLOUD_MCP_URL = ep.mcp ?? `${ep.cloud ?? base}${CODEPUPPY_PATHS.mcpGateway}`
  // DEV_PLATFORM_TOKEN remains the single-token development fallback and is attempted for both
  // sidecar seams. Each attempt still requires the destination purpose, so a purpose-specific JWT
  // is never silently repurposed. Normal logins source each seam from its keyed bundle entry.
  AUTH_ENV_PURPOSES.forEach(([purpose, env]) => {
    const token = devToken ?? stored.platformAccessTokens?.[purpose]
    if (!token) return
    try {
      requireTokenPurpose(token, purpose)
      process.env[env] = token
    } catch (error) {
      reportContractFailure(error)
    }
  })
  // `#1195`:云 MCP 凭证走同一 A6 通道(env → syncSecretFiles → {file:})。不透明写入,
  // 不经 requireTokenPurpose(它是 platform_access 的形状闸);**不**让 DEV_PLATFORM_TOKEN
  // 顶进来 —— 那是 platform_access 形状的静态短路,受众错了,静默挪用正是 I4 要禁止的。
  // 缺席 ⇒ 上面已 delete ⇒ 密钥文件被 syncSecretFiles 收走 ⇒ 注入面 fail-closed(I6)。
  if (stored.mcpAccessToken && issuedToCurrentClient()) process.env.CODEPUPPY_MCP_TOKEN = stored.mcpAccessToken
}

// Called once at startup, AFTER preferAppEnv() and BEFORE the sidecar forks (index.ts), so the
// derived platform env is present in the sidecar's inherited environment.
export function initAuthEnv(dataPath: string) {
  userDataPath = dataPath
  stored = { mode: "byok" }
  load()
  tokenGeneration++
  unappliedRenewalGeneration = null
  applyAuthEnv()
}

// Called after the main window exists, so state pushes have a target + login can respawn the sidecar.
export function setAuthDeps(deps: {
  getWindow: () => BrowserWindow | null
  /** #1686 R1 M1:全部产品窗口;auth-state 广播到每一个。 */
  getWindows?: () => BrowserWindow[]
  respawn: (trigger: SidecarRespawnTrigger) => void
  /** REQ-236 §2.1-2(`#1562`):把 `applyAuthEnv` 刚写进 env 的凭据热应用到引擎读的文件。同步;
   *  `needs-structural` ⇒ 本次续期走结构性重启并等它确认。 */
  applyCredentials: () => HotApplyOutcome
  onChanged?: () => void
  /** 登入 / 登出 / 清数据推进身份代时调用:钱包窗口的会话不得跨账号残留。 */
  onIdentityChanged?: () => void
}) {
  getWindow = deps.getWindow
  getWindows = deps.getWindows
  respawnSidecar = deps.respawn
  applyCredentials = deps.applyCredentials
  onAuthChanged = deps.onChanged ?? (() => {})
  onIdentityChanged = deps.onIdentityChanged ?? (() => {})
  publish()
}

export function getAuthState(): AuthState {
  return deriveState()
}

export function getTokenGeneration(): number {
  return tokenGeneration
}

/** 外部 auth 身份代:登入/登出才推进(token 轮换不算)。#601 的账户驱动刷新锁据此解锁。 */
export function getAuthIdentityEpoch(): number {
  return authIdentityEpoch
}

export function getAuthRenewalTiming() {
  return {
    active: hasRequiredPlatformAccessTokens(stored.platformAccessTokens) && Boolean(stored.refreshToken),
    // 凭证身份:调度器的降级/尝试记账按它判定,不用 expiresAt 代理(R3 Minor1)。
    generation: tokenGeneration,
    // alpha-web#283 AC4:旧客户端 id 的凭据「立即到期」—— 开机那次强制刷新若暂时失败,调度器按地板节奏
    // 重试,而不是等旧 access token 自己走到续期窗口(其间平台面一直不可用)。
    expiresAt: issuedToCurrentClient() ? stored.expiresAt : undefined,
    lifetimeMs: stored.lifetimeMs,
  }
}

// Raw bearer token for direct authed reads (account-server). Mirrors applyAuthEnv's derivation —
// the dev short-circuit wins, else the stored platform access token. MAIN-ONLY: never expose this
// to the renderer; its only callers are main-process clients (codepuppy-account.ts).
export function getAccessToken(purpose: RoutePurpose): string | undefined {
  // alpha-web#283 AC4:旧客户端 id 签出的令牌 = 这个 purpose 暂无可用凭据(与缺席同义,不报契约故障)。
  const token =
    devPlatformToken() ?? (issuedToCurrentClient() ? stored.platformAccessTokens?.[purpose] : undefined)
  if (!token) return undefined
  try {
    requireTokenPurpose(token, purpose)
    return token
  } catch (error) {
    reportContractFailure(error)
    throw error
  }
}

/** REQ-160(`#1324`)对话存档上报面的 bearer。MAIN-ONLY,与 `getAccessToken` 同样绝不给 renderer。
 *  它不经 `decodeTokenClaims` —— 那个 decoder 钉死 platform_access/codepuppy-platform-api,对本 token
 *  结构性不适用(与 `mcp_access_token` 同法)。缺席 = 不上报,不是报错。
 *
 *  R1 审计 BLOCKER:**已过期也当缺席**。信封整体轮换(TTL 15 分钟、约 10 分钟刷一轮),睡眠唤醒
 *  之后或一次刷新失败之后,`archiveAccessToken` 会处在「在场但已过期」的状态;拿它去发只会换回
 *  一串 401。真正的止损在 `chat-archive-cursor.classifyArchiveResponse`(401 不推进游标),
 *  这一行只是**省掉那一发注定失败的请求**——两者不是替代关系,少哪一个都不行。 */
export function getArchiveAccessToken(): string | undefined {
  if (!stored.archiveAccessToken) return undefined
  if (isStoredTokenExpired()) return undefined
  return stored.archiveAccessToken
}

/**
 * REQ-160(`#1324`,R2)**跨刷新稳定**的账号标识,给对话存档游标判「这份游标是不是这个账号的」。
 *
 * 取的是 `account.read` 令牌的 `sub`(`codepuppy-auth-identity.ts`)—— 它在刷新之间不变,而且只要
 * 登录着就一定在(`account.read` 是 `ROUTE_PURPOSES` 的必需成员,存进来之前已被
 * `decodeTokenClaims` + `requireTokenPurpose` 验过)。
 *
 * **刻意不用 `sessionId`**:它随每次刷新轮换(本文件 refresh 分支的 `sessionId: tokens.session_id ?? …`),
 * 拿它当标记会每 10 分钟被判成「换了账号」,于是把本账号还没上报的积压反复清掉。
 * **也不用 `account.email`**:那是签发端的可选字段,缺席就退化成「谁都一样」。
 *
 * 返回 `undefined` = **不知道是谁**(登出、或 dev 短路的不透明令牌),**不是**「换了账号」——
 * 消费方据此不重铸,登出因此不会把本账号的积压丢掉。
 */
export function getAuthIdentityTag(): string | undefined {
  const token = devPlatformToken() ?? stored.platformAccessTokens?.["account.read"]
  if (!token) return undefined
  let subject: string
  try {
    subject = parseAccessTokenIdentity(token, "account.read").tenantId
  } catch {
    return undefined
  }
  // 只做相等比较,所以存哈希而不是 subject 原文 —— 游标文件因此不带任何账号标识符的明文。
  return createHash("sha256").update(subject).digest("hex").slice(0, 32)
}

export function getAccessTokenIdentity(purpose: RoutePurpose) {
  const token = getAccessToken(purpose)
  return token ? parseAccessTokenIdentity(token, purpose) : undefined
}

function base64url(buf: Buffer) {
  return buf.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")
}

// PKCE(verifier+state)落盘,使其跨「app 冷启动/重启」存活:授权回调若把 app 从未运行状态
// 唤醒(macOS open-url 冷启动),内存里的 pkce 为空会误判 state mismatch。文件短命、单次、用后即删。
function pkceFilePath() {
  return layoutPaths(userDataPath).pkce
}
function savePkce(p: { verifier: string; state: string }) {
  try {
    writeLayerFile(pkceFilePath(), JSON.stringify(p))
  } catch (error) {
    warn("codepuppy-auth: pkce persist failed", error)
  }
}
function loadPkce(): { verifier: string; state: string } | null {
  try {
    const p = JSON.parse(readFileSync(pkceFilePath(), "utf8")) as { verifier?: string; state?: string }
    if (typeof p.verifier === "string" && typeof p.state === "string") return { verifier: p.verifier, state: p.state }
  } catch {}
  return null
}
function clearPkce() {
  pkce = null
  try {
    rmSync(pkceFilePath(), { force: true })
  } catch {}
}

// ① 发起:浏览器代理授权。PKCE(S256) + state,跳到 web 授权页。
export async function startAuth(): Promise<void> {
  const verifier = base64url(randomBytes(32))
  const challenge = base64url(createHash("sha256").update(verifier).digest())
  const state = randomUUID()
  pkce = { verifier, state }
  savePkce(pkce)
  const url = new URL(`${webBase()}${CODEPUPPY_PATHS.authorize}`)
  url.searchParams.set("response_type", "code")
  url.searchParams.set("client_id", CLIENT_ID)
  url.searchParams.set("redirect_uri", REDIRECT_URI)
  url.searchParams.set("code_challenge", challenge)
  url.searchParams.set("code_challenge_method", "S256")
  url.searchParams.set("state", state)
  url.searchParams.set("scope", "openid profile platform")
  log("codepuppy-auth: opening authorize url", { url: url.origin + url.pathname })
  await shell.openExternal(url.toString())
}

// ② 回调:消费 manifest auth scheme 的任何 deep link(返回 true = 已吞,不转发给 renderer);
// callback endpoint 由 manifest 匹配,其余同 scheme 链接也吞掉(避免误投 renderer)。
export function handleAuthDeepLink(url: string): boolean {
  const matched = matchAuthDeepLink(url)
  if (matched.kind === "outside") return false
  if (matched.kind === "callback") {
    void completeAuth(matched.url).catch((error) => {
      warn("codepuppy-auth: callback failed", error)
      publishAuthError(reportContractFailure(error) ? "contract_incompatible" : "exchange_failed")
    })
    return true
  }
  log("codepuppy-auth: ignoring non-auth deep link", { path: matched.path })
  return true
}

async function completeAuth(parsed: URL) {
  const code = parsed.searchParams.get("code")
  const state = parsed.searchParams.get("state")
  const error = parsed.searchParams.get("error")
  if (error) {
    warn("codepuppy-auth: provider returned error", { error })
    return publishAuthError("provider_error")
  }
  if (!code || !state) {
    warn("codepuppy-auth: callback missing code/state")
    return publishAuthError("invalid_callback")
  }
  // 内存 pkce 为空(app 被回调冷启动唤醒)时回退读落盘的 pkce。
  const active = pkce ?? loadPkce()
  if (!active || active.state !== state) {
    warn("codepuppy-auth: state mismatch — possible CSRF, ignoring")
    return publishAuthError("state_mismatch")
  }
  const verifier = active.verifier
  clearPkce()

  const tokens = await exchangeCode(code, verifier)
  // ① Learn gateway/account/cloud locations from alpha-web's current token response so a moved
  // backend can update clients without a desktop release.
  if (tokens.endpoints) setDiscoveredEndpoints(tokens.endpoints)
  const loginNow = Date.now()
  const loginExpiresAt = usableExpiresAt(tokens.expires_in, loginNow)
  stored = {
    // The ALPHA proxy (代理节点) is the recommended path, so login opts into platform-pays BY DEFAULT
    // (ADR-016 product direction). applyAuthEnv() below writes the proxy env for the NEXT sidecar fork,
    // so subsequent launches come up with the proxy live and zero clicks; the CURRENT session activates
    // via enableProxy() (a controlled relaunch). We deliberately do NOT auto-relaunch on login: a
    // deep-link callback can cold-start the app, and ad-hoc-signed builds quit on relaunch (see ADR-017).
    mode: "platform",
    platformAccessTokens: tokens.platform_access_tokens,
    mcpAccessToken: tokens.mcp_access_token,
    archiveAccessToken: tokens.archive_access_token,
    refreshToken: tokens.refresh_token,
    sessionId: tokens.session_id,
    // #600 B3:换算出的期限必须真的还有可用余量,否则视为「未知」→ fail-closed recovering
    // + 启动续期路径,绝不把一个当场就到期的期限当成可用。
    expiresAt: loginExpiresAt,
    lifetimeMs: loginExpiresAt === undefined ? undefined : loginExpiresAt - loginNow,
    account: { email: tokens.email, plan: tokens.plan },
    clientId: CLIENT_ID,
  }
  tokenGeneration++
  authIdentityEpoch++
  onIdentityChanged()
  // 登录自带 structural respawn(下方);清掉上一身份留下的未应用标记,
  // 否则新身份会挂在旧身份的 recovering 上。
  unappliedRenewalGeneration = null
  persist()
  applyAuthEnv()
  publish()
  onAuthChanged()
  log("codepuppy-auth: login complete", { plan: tokens.plan, mode: stored.mode })
  // Auto-activate the proxy in THIS session: respawn the sidecar in place (NOT a full app relaunch,
  // ADR-017) so the new fork inherits CODEPUPPY_BASE_URL/CODEPUPPY_API_KEY → provider.codepuppy appears with no
  // "启用代理" click and no restart. The composition-root callback coalesces a cold-start callback
  // with the first fork generation; a live sidecar takes the structural path below.
  respawnSidecar("identity-change")
}

async function exchangeCode(code: string, verifier: string): Promise<TokenResponse> {
  const res = await fetch(`${webBase()}${CODEPUPPY_PATHS.token}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      grant_type: "authorization_code",
      client_id: CLIENT_ID,
      code,
      code_verifier: verifier,
      redirect_uri: REDIRECT_URI,
    }),
  })
  if (!res.ok) throw new Error(`token exchange failed: HTTP ${res.status}`)
  return decodeTokenResponse(await res.json())
}

export function decodeTokenResponse(value: unknown): TokenResponse {
  if (!isRecord(value)) throw invalidTokenResponse()
  const response = value
  if (response.platform_access_tokens === undefined) {
    throw new PlatformAccessTokenBundleError("missing-bundle")
  }
  if (!isRecord(response.platform_access_tokens)) {
    throw new PlatformAccessTokenBundleError("invalid-bundle")
  }
  const entries = Object.entries(response.platform_access_tokens).map(([purpose, token]) => {
    if (!isRoutePurpose(purpose)) throw new PlatformAccessTokenBundleError("unknown-purpose")
    if (typeof token !== "string" || !token) throw new PlatformAccessTokenBundleError("invalid-token", purpose)
    return [purpose, token] as const
  })
  if (entries.length === 0) throw new PlatformAccessTokenBundleError("empty-bundle")
  const purposes = new Set(entries.map(([purpose]) => purpose))
  const missing = ROUTE_PURPOSES.find((purpose) => !purposes.has(purpose))
  if (missing) throw new PlatformAccessTokenBundleError("missing-required-purpose", missing)
  const platformAccessTokens: Record<RoutePurpose, string> = {
    "model.invoke": "",
    "cloud.dispatch": "",
    "cloud.read": "",
    "artifact.read": "",
    "account.read": "",
  }
  entries.forEach(([purpose, token]) => {
    // Keep token-schema failures as ContractIncompatibleError. Only a valid token filed under the
    // wrong key becomes the distinct bundle-envelope error, so diagnostics identify the real layer.
    decodeTokenClaims(token)
    try {
      requireTokenPurpose(token, purpose)
    } catch (error) {
      if (error instanceof ContractIncompatibleError && error.failure.reason === "route-purpose-mismatch") {
        throw new PlatformAccessTokenBundleError("purpose-key-mismatch", purpose)
      }
      throw error
    }
    platformAccessTokens[purpose] = token
  })
  // `#1195`:可选顶层 `mcp_access_token`。缺席合法;存在则必须是非空字符串(空串/非字符串
  // 是签发端契约破损,fail-loud),内容当不透明凭证 —— 真伪由 RS(MCP 面)验。
  if (response.mcp_access_token !== undefined && (typeof response.mcp_access_token !== "string" || !response.mcp_access_token))
    throw invalidTokenResponse()
  // `#1324`(REQ-160):同一条规矩 —— 缺席合法,存在则必须是非空字符串(空串/非字符串是签发端
  // 契约破损,fail-loud),内容当不透明凭证。
  if (
    response.archive_access_token !== undefined &&
    (typeof response.archive_access_token !== "string" || !response.archive_access_token)
  )
    throw invalidTokenResponse()
  if (response.refresh_token !== undefined && typeof response.refresh_token !== "string") throw invalidTokenResponse()
  if (response.session_id !== undefined && typeof response.session_id !== "string") throw invalidTokenResponse()
  if (response.expires_in !== undefined && typeof response.expires_in !== "number") throw invalidTokenResponse()
  // #602 M2:有效期必须是有限正数。0 / 负数 / 非有限值不是可用寿命 —— 一律当「未知」丢弃,
  // 让下游 fail-closed 走 recovering + 续期路径,而不是把一个算不出来的期限当成可用。
  const expiresIn = usableExpiresIn(response.expires_in)
  if (response.email !== undefined && typeof response.email !== "string") throw invalidTokenResponse()
  if (response.plan !== undefined && typeof response.plan !== "string") throw invalidTokenResponse()
  const endpoints = response.endpoints !== undefined ? decodeEndpointDiscovery(response.endpoints) : undefined
  return {
    platform_access_tokens: platformAccessTokens,
    ...(response.mcp_access_token !== undefined ? { mcp_access_token: response.mcp_access_token } : {}),
    ...(response.archive_access_token !== undefined ? { archive_access_token: response.archive_access_token } : {}),
    ...(response.refresh_token !== undefined ? { refresh_token: response.refresh_token } : {}),
    ...(response.session_id !== undefined ? { session_id: response.session_id } : {}),
    ...(expiresIn !== undefined ? { expires_in: expiresIn } : {}),
    ...(response.email !== undefined ? { email: response.email } : {}),
    ...(response.plan !== undefined ? { plan: response.plan } : {}),
    ...(endpoints ? { endpoints: { schema_version: 1, ...endpoints } } : {}),
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value)
}

/** 结构上合法的签发寿命(秒):有限正数才算。这是 decoder 层的形状判据,
 *  「换算出来的期限是否真的可用」由 usableExpiresAt 在提交前判(#600 B3)。 */
function usableExpiresIn(value: unknown): number | undefined {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) return undefined
  return value
}

// #600 B3(rev2c ③″2-6):把 expires_in 换算成**绝对期限**,并要求它相对 now 真的还有可用
// 余量;拿不出就是「未知」。判据必须落在换算结果上 —— `Number.MIN_VALUE` 是合法的有限正数,
// 但 `now + 5e-324*1000` 被浮点吸收后就等于 now,旧判据放它过关 ⇒ 提交、推进代际、换血,
// 随后每 30 秒重来一次,正是本票要消灭的那条循环。
//
// 依赖的不变量与强制手段(rev2c ③″1):
//  ① 这是 stored.expiresAt 的**唯一**写入口(completeAuth 与 doRefresh 都经过它);
//     强制手段 = codepuppy-auth.cases.ts 的「不可用有效期不提交/登录不标 ready」两组用例。
//  ② 「可用余量」的下界 = 续期调度器的唤醒地板(MIN_USABLE_TOKEN_LIFETIME_MS,同一常量
//     派生出 AUTH_RENEWAL_MIN_INTERVAL_MS);强制手段 = auth-renewal.test.ts 的常量相等断言。
function usableExpiresAt(expiresIn: number | undefined, now: number): number | undefined {
  if (expiresIn === undefined) return undefined
  const expiresAt = now + expiresIn * 1000
  return hasUsableLifetime(expiresAt, now) ? expiresAt : undefined
}

function isRoutePurpose(value: string): value is RoutePurpose {
  return ROUTE_PURPOSES.some((purpose) => purpose === value)
}

function hasRequiredPlatformAccessTokens(
  tokens: Partial<Record<RoutePurpose, string>> | undefined,
): tokens is Record<RoutePurpose, string> {
  return ROUTE_PURPOSES.every((purpose) => typeof tokens?.[purpose] === "string" && tokens[purpose].length > 0)
}

function invalidTokenResponse() {
  return new ContractIncompatibleError({
    surface: "identity",
    received_version: "missing",
    reason: "schema-validation",
  })
}

// ── B2:refresh token 续期 ─────────────────────────────────────────────────────────────────────
// alpha-web grant_type=refresh_token(refresh 每次轮换)。生产 access token TTL = 15min，提前量与
// expiresAt 驱动调度见 codepuppy-auth-clock.ts / auth-renewal.ts。
// 失败语义(B2「失败降级」):
//   - HTTP 400(invalid_grant:会话 revoked / refresh 已被轮换)→ 凭证死了,降级登出(logout():
//     清 env + 删凭证 + respawn 停代理 + 发布 logged-out,renderer 账户面板即显示重新登录);
//   - 网络/5xx(暂时性)→ 保留现有 token 静默重试下一轮,不打断用户。
// 单飞:并发触发(到期调度 + 401 拦截同时到)只发一次请求。

let refreshing: Promise<RenewalResult> | null = null

/** 尝试续期一次；并发调用合并为同一结果，失败分类不会坍缩成 boolean。 */
export function refreshTokens(): Promise<RenewalResult> {
  if (refreshing) return refreshing
  const started = performance.now()
  markStartupTimeline("main.auth.refresh.start")
  // 提前续期时旧 token 仍经验证且可用，不把平台误降成恢复中；只有已经过期的 token 才
  // fail-closed 呈现 recovering，直到续期成功或 invalid-grant 登出。
  publish()
  const attempt = doRefresh().then(async (outcome): Promise<RenewalResult> => {
    const result: RenewalResult = {
      outcome,
      generation: tokenGeneration,
      ...(stored.expiresAt === undefined ? {} : { expiresAt: stored.expiresAt }),
    }
    if (outcome !== "refreshed") {
      onAuthChanged()
      return result
    }
    // REQ-236 §2.1-2(`#1562`)两种完成合同:热应用成功时 doRefresh 不置 unapplied ⇒ 当场 applied;
    // 结构性时等捕获代 ≥ 本次续期代的 fork 健康完成(markTokenGenerationApplied),有界。
    const applied =
      unappliedRenewalGeneration === null ? true : await waitForApplied(result.generation, ROTATION_WAIT_MS)
    // 失败/超时 ⇒ 仍 recovering(结构性自愈阶梯在跑,或等用户在恢复面上重试引擎)。
    publish()
    onAuthChanged()
    return { ...result, applied }
  })
  void attempt.then(
    (result) =>
      markStartupTimeline("main.auth.refresh.end", {
        durationMs: performance.now() - started,
        outcome: "ok",
        result: result.outcome,
        generation: result.generation,
      }),
    (error) =>
      markStartupTimeline("main.auth.refresh.end", {
        durationMs: performance.now() - started,
        outcome: errorOutcome(error),
      }),
  )
  refreshing = attempt.finally(() => {
    refreshing = null
  })
  return refreshing
}

/** 结构性续期的确认:为真当且仅当 `markTokenGenerationApplied(g)` 以 `g ≥ generation` 被调用,且在
 *  `timeoutMs` 之内。超时如实回 false,不取消那次重启;它之后健康完成仍会经 markTokenGenerationApplied 补发 ready。 */
function waitForApplied(generation: number, timeoutMs: number): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    const timer = setTimeout(() => {
      appliedWaiters = appliedWaiters.filter((waiter) => waiter !== entry)
      warn("codepuppy-auth: structural credential apply still pending — reporting the platform as recovering")
      resolve(false)
    }, timeoutMs)
    timer.unref?.()
    const entry = {
      generation,
      resolve: (applied: boolean) => {
        clearTimeout(timer)
        resolve(applied)
      },
    }
    appliedWaiters.push(entry)
  })
}

/** 平台面「恢复中 → ready」的唯一解除点(REQ-236 `#1562`):只由 main 的 doRespawnSidecar 在**那次** fork
 *  健康完成后调用,参数是那次 fork 捕获的 token 代。fork 失败、20 秒超时都不调用;迟到完成的旧 fork 捕获的是
 *  旧代,`g < unapplied` 不动作。 */
export function markTokenGenerationApplied(generation: number): void {
  const settled = appliedWaiters.filter((waiter) => waiter.generation <= generation)
  appliedWaiters = appliedWaiters.filter((waiter) => waiter.generation > generation)
  settled.forEach((waiter) => waiter.resolve(true))
  if (unappliedRenewalGeneration === null || generation < unappliedRenewalGeneration) return
  unappliedRenewalGeneration = null
  publish()
}

/** #602 B4:提交/降级之前都必须确认 auth 状态没被 logout / 新账号登录改代。 */
function isStaleRefresh(startedGeneration: number, refreshToken: string): boolean {
  return tokenGeneration !== startedGeneration || stored.refreshToken !== refreshToken
}

async function doRefresh(): Promise<Exclude<RenewalOutcome, "still-valid">> {
  const refreshToken = stored.refreshToken
  if (!refreshToken) {
    publish()
    return "transient-failure"
  }
  // #602 B4:CAS 基线 —— 提交响应前必须确认 auth 状态没被 logout / 新账号登录改代。
  const startedGeneration = tokenGeneration
  let res: Response
  try {
    res = await fetch(`${webBase()}${CODEPUPPY_PATHS.token}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      // #79 Breaking v1: refresh is keyed ONLY by the opaque rotating refresh_token.
      // The issuer rejects any refresh request carrying a `sid` (Object.hasOwn(body,"sid")
      // → invalid_request 400), so we must NOT send it. (Was sending `sid: sessionId`,
      // which 400'd every refresh → forced logout right after a successful login.)
      body: JSON.stringify({
        grant_type: "refresh_token",
        client_id: CLIENT_ID,
        refresh_token: refreshToken,
      }),
      signal: AbortSignal.timeout(10_000),
    })
  } catch (error) {
    warn("codepuppy-auth: refresh network failure — keeping current tokens", error)
    refreshUnreachableGeneration = startedGeneration
    publish()
    return "transient-failure"
  }
  // R1 Blocker2:CAS 必须先于**任何**提交或降级 —— 成功响应受保护而拒绝响应不受时,
  // 账号 A 的迟到 400/401 会把刚登录的账号 B 直接 logout(清 env、清持久态、structural respawn)。
  if (isStaleRefresh(startedGeneration, refreshToken)) {
    warn("codepuppy-auth: discarding a refresh response whose auth generation changed mid-flight (logout/login)")
    return "transient-failure"
  }
  if (res.status === 400 || res.status === 401) {
    // invalid_grant:会话已 revoked,或 refresh 已被别处轮换(可能被盗用)。凭证不可恢复 → 降级登出。
    warn("codepuppy-auth: refresh rejected (session revoked / token rotated elsewhere) — degrading to logged-out")
    await logout()
    return "invalid-grant"
  }
  if (!res.ok) {
    warn(`codepuppy-auth: refresh failed HTTP ${res.status} — transient, keeping current tokens`)
    publish()
    return "transient-failure"
  }
  let tokens: TokenResponse
  try {
    tokens = decodeTokenResponse(await res.json())
  } catch (error) {
    if (error instanceof PlatformAccessTokenBundleError) {
      warn("codepuppy-auth: refresh response token bundle invalid — keeping the prior validated bundle", {
        reason: error.reason,
        purpose: error.purpose,
      })
      publishAuthError("exchange_failed")
      publish()
      return "transient-failure"
    }
    if (reportContractFailure(error)) {
      warn("codepuppy-auth: refresh response contract incompatible — keeping the prior validated token")
      publishAuthError("contract_incompatible")
      publish()
      return "transient-failure"
    }
    warn("codepuppy-auth: refresh response unparsable — keeping current tokens")
    publish()
    return "transient-failure"
  }
  // #602 B4:decode 期间(await res.json())状态仍可能改代 —— 提交前再 CAS 一次。整份丢弃:
  // 不发现端点、不持久化、不发布、不换血,返回既有的非 refreshed 终态。
  if (isStaleRefresh(startedGeneration, refreshToken)) {
    warn("codepuppy-auth: discarding a refresh response whose auth generation changed mid-flight (logout/login)")
    return "transient-failure"
  }
  // #602 M2 / R1 Blocker3:有效期不可用的 200 是「成功但结果不可用」,**不得提交** ——
  // 提交就意味着 generation++ → 换血 → expiresAt 仍未知 → 调度器 30 秒后再刷 → 再换血,
  // 永久重复(与 #601 同类的自激)。按既有「保留上一份已验证 bundle」的降级语义处理,
  // 由 unusable-response 让调度器降频续跑(auth-renewal.ts)。
  const refreshedNow = Date.now()
  const refreshedExpiresAt = usableExpiresAt(tokens.expires_in, refreshedNow)
  if (refreshedExpiresAt === undefined) {
    warn("codepuppy-auth: refresh response carries no usable expiry — keeping the prior validated bundle", {
      expiresIn: tokens.expires_in,
    })
    publish()
    return "unusable-response"
  }
  if (tokens.endpoints) setDiscoveredEndpoints(tokens.endpoints)
  stored = {
    ...stored,
    platformAccessTokens: tokens.platform_access_tokens,
    // `#1195`:整体覆盖,**不** `?? stored.mcpAccessToken` —— 信封缺席就清除。留旧值没有意义
    // (15 分钟 TTL,留到下个周期已过期)且违反 I6 的「缺席无回退」。
    mcpAccessToken: tokens.mcp_access_token,
    // `#1324`:与上一行同法整体覆盖 —— 存档凭证随每次刷新更新,信封缺席即清除。
    archiveAccessToken: tokens.archive_access_token,
    refreshToken: tokens.refresh_token ?? stored.refreshToken,
    sessionId: tokens.session_id ?? stored.sessionId,
    expiresAt: refreshedExpiresAt,
    lifetimeMs: refreshedExpiresAt - refreshedNow,
    // alpha-web#283 AC4:用当前客户端 id 刷新成功 = 一次性迁移完成,此后按到期时间正常续期。
    clientId: CLIENT_ID,
  }
  tokenGeneration++
  persist()
  applyAuthEnv()
  // REQ-236 §2.1-2(`#1562`):同一个同步块里把新凭据原子写进引擎现读的文件 —— 与上面两次 CAS 之间
  // 没有 await,登出 / 换号(它们先推进 tokenGeneration)不可能插进来,续期写入不会晚于撤权生效。
  // 热应用成功:不置 unapplied、不重启,平台面直接 ready,在途回答与会话授权都不动。
  // 凭据在场性变化或热写失败:置 unapplied ⇒ 下面这次 publish 发出 recovering,请求结构性重启,
  // ready 只可能在捕获代 ≥ 本代的 fork 健康完成后由 markTokenGenerationApplied 发出。
  const hot = applyCredentials()
  if (hot === "needs-structural") unappliedRenewalGeneration = tokenGeneration
  publish()
  log("codepuppy-auth: tokens refreshed", { expiresAt: stored.expiresAt, apply: hot })
  if (hot === "needs-structural") respawnSidecar("credential-change")
  return "refreshed"
}

/** 到点才真的刷(提前量内)；给启动宽限与 expiresAt 调度使用。 */
export async function ensureFreshToken(): Promise<RenewalResult> {
  const started = performance.now()
  markStartupTimeline("main.auth.ensure.start")
  if (!hasRequiredPlatformAccessTokens(stored.platformAccessTokens) || !stored.refreshToken) {
    markStartupTimeline("main.auth.ensure.end", {
      durationMs: performance.now() - started,
      outcome: "skipped:no-credentials",
    })
    return {
      outcome: "still-valid",
      generation: tokenGeneration,
      ...(stored.expiresAt === undefined ? {} : { expiresAt: stored.expiresAt }),
    }
  }
  // alpha-web#283 AC4:启动续期受到期时间控制,旧 iss 的 access token 未到期时会被这里跳过 ——
  // 旧客户端 id 签出的凭据不看到期时间,强制刷新一次。
  if (issuedToCurrentClient() && !shouldRefreshToken(stored.expiresAt, stored.lifetimeMs, Date.now())) {
    markStartupTimeline("main.auth.ensure.end", {
      durationMs: performance.now() - started,
      outcome: "skipped:not-due",
    })
    return {
      outcome: "still-valid",
      generation: tokenGeneration,
      ...(stored.expiresAt === undefined ? {} : { expiresAt: stored.expiresAt }),
    }
  }
  try {
    const result = await refreshTokens()
    markStartupTimeline("main.auth.ensure.end", {
      durationMs: performance.now() - started,
      outcome: "ok",
      result: result.outcome,
      generation: result.generation,
    })
    return result
  } catch (error) {
    markStartupTimeline("main.auth.ensure.end", {
      durationMs: performance.now() - started,
      outcome: errorOutcome(error),
    })
    throw error
  }
}

/** 存储的 access token 在续期之前不可用:已过期,或(alpha-web#283 AC4)是旧客户端 id 签出的。
 *  启动路径据此进入有界续期宽限(而非无界阻塞 fork);目录刷新与存档凭证据此等续期完成。 */
export function isStoredTokenExpired(): boolean {
  return (
    hasRequiredPlatformAccessTokens(stored.platformAccessTokens) &&
    (!issuedToCurrentClient() || isTokenExpired(stored.expiresAt, Date.now()))
  )
}

/** alpha-web#283 AC4:当前凭据是否由本构建的 `CLIENT_ID` 签出 / 刷新过。一次性标记就是 `stored.clientId`,
 *  不比较版本号 —— 判据是「本地还没有用新客户端 id 刷新过」,与装的是哪个版本无关。 */
function issuedToCurrentClient(): boolean {
  return stored.clientId === CLIENT_ID
}

export async function logout(): Promise<void> {
  stored = { mode: "byok" }
  tokenGeneration++
  authIdentityEpoch++
  onIdentityChanged()
  unappliedRenewalGeneration = null
  // deriveState() also treats DEV_PLATFORM_TOKEN as a static platform login, so while it's set an
  // explicit logout would leave the state pinned to "logged-in" (the user sees nothing happen). Drop
  // it for this session so the logged-out state actually takes effect; it re-applies on next launch.
  delete process.env.DEV_PLATFORM_TOKEN
  // A8: explicitly drop the platform proxy credentials from THIS process's env (applyAuthEnv early-
  // returns when logged out, so it can't clear them, and set-if-unset never did). Otherwise the live
  // sidecar kept billing on the old token and a later login could bleed the prior identity.
  delete process.env.CODEPUPPY_API_KEY
  delete process.env.CODEPUPPY_CLOUD_TOKEN
  delete process.env.CODEPUPPY_MCP_TOKEN
  try {
    rmSync(authFilePath(), { force: true })
  } catch {}
  persist()
  applyAuthEnv()
  publish()
  onAuthChanged()
  log("codepuppy-auth: logged out")
  // Re-fork the running sidecar IN PLACE so the proxy stops immediately. respawnSidecar is NOT
  // app.relaunch() (which closed the window / quit on ad-hoc-signed builds — the reason a full relaunch
  // was ruled out); it re-forks on the same host/port + reloads the renderer, so the new fork inherits
  // the now-cleared env → provider.codepuppy goes dark this session, not just on the next launch.
  respawnSidecar("identity-change")
}

// Switch BYOK ↔ platform-pays. The sidecar reads proxy env at fork time, so this uses the structural
// in-place respawn below; structural changes intentionally retain the historical renderer reload.
export async function setAuthMode(mode: AuthMode): Promise<void> {
  if (mode !== "byok" && mode !== "platform") return
  if (stored.mode === mode) return
  stored.mode = mode
  persist()
  applyAuthEnv()
  publish()
  onAuthChanged()
  log("codepuppy-auth: mode changed", { mode })
  respawnSidecar("identity-change")
}

// One-click "activate the ALPHA proxy in THIS running session". Login already defaults mode → platform
// and applyAuthEnv() wrote the proxy env, but the sidecar that's currently running forked BEFORE that,
// so provider.codepuppy only appears after a fresh fork. Force mode=platform (covers a pre-fix stored
// "byok") and respawn so the new sidecar inherits CODEPUPPY_BASE_URL/CODEPUPPY_API_KEY. Later launches pick it
// up automatically (initAuthEnv runs before the fork), so this is a one-time step after the first login.
export function enableProxy() {
  if (stored.mode !== "platform") {
    stored.mode = "platform"
    persist()
  }
  applyAuthEnv()
  onAuthChanged()
  respawnSidecar("identity-change")
}
