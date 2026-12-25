import { layoutPaths } from "./user-data-layout"
import { configureUserDataPath } from "./user-data-path"
// Channel/registry selection is process-owned. Current mutable paths are derived from the independent
// desktop userData; initialization creates no filesystem topology. Legacy root parsing remains for
// the S14 copy boundary and the extension modules replaced by S11-D.

import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { CODEPUPPY_GITHUB_RELAY_HOST } from "../shared/codepuppy-config"
import { lstatSync, realpathSync, statSync } from "node:fs"
import { homedir } from "node:os"
import { basename, dirname, isAbsolute, join, normalize, relative, resolve } from "node:path"
export type AppEnvironment = "prod" | "beta" | "dev"
export type RegistryChannel = "stable" | "preview" | "dev"
export type BuildChannel = "dev" | "beta" | "prod"

/** REQ-098:App 运行环境快照(main 启动时由打包状态 + 构建渠道解析后冻结;renderer 只读,无写面)。preload/types.ts 原样转出。
 *  定义在这里而不是 preload/types.ts(`#1709`):sidecar 里的 ext 经 project-trust-truth.ts 引用本模块,类型图不能被拖进整张 IPC 类型。 */
export type CodePuppyEnvironmentInfo = {
  environment: "prod" | "beta" | "dev"
  registryChannel: "stable" | "preview" | "dev"
  buildChannel: "dev" | "beta" | "prod"
  packaged: boolean
  /** 本环境的可变状态根(config/receipts/grants/secret refs/enabled state 的分域落点)。 */
  mutableRoot: string
  userDataPath: string
  /** 共享 canonical 基根(REQ-102:CAS 落 <casBaseRoot>/cas,三环境 mutable root 落 env/ 下)。 */
  casBaseRoot: string
  /** base 由 unpackaged override 或内部 onboarding 隔离参数提供。 */
  rootOverridden: boolean
  updaterFeedChannel: "latest" | "beta" | null
}

// updater feed 只允许指向自有发布仓(B9:错 owner = 会把上游 OpenCode 当更新装回来)。
export const UPDATE_FEED_OWNER = "impharaon"
export const UPDATE_FEED_REPO = "alpha-code"
/** 每次检查依次尝试的主机:先香港转发入口,再 GitHub 直连(DESIGN-domestic-cloud-connectivity §4.6)。 */
export const UPDATE_FEED_HOSTS = [CODEPUPPY_GITHUB_RELAY_HOST, "github.com"] as const

/** 环境判定:打包 + 渠道 → 环境;未打包一律 dev(开发运行)。 */
export function resolveAppEnvironment(input: { isPackaged: boolean; channel: BuildChannel }): AppEnvironment {
  if (!input.isPackaged) return "dev"
  if (input.channel === "prod") return "prod"
  if (input.channel === "beta") return "beta"
  return "dev"
}

/** prod → stable、beta → preview、dev → dev(REQ-098 交付①)。 */
export function registryChannelFor(env: AppEnvironment): RegistryChannel {
  if (env === "prod") return "stable"
  if (env === "beta") return "preview"
  return "dev"
}

/** electron-updater channel:prod → latest(stable feed)、beta → beta(preview feed)、dev → null(禁用)。 */
export function updaterFeedChannelFor(env: AppEnvironment): "latest" | "beta" | null {
  if (env === "prod") return "latest"
  if (env === "beta") return "beta"
  return null
}

/** 新共享基根；appDataDir 由 Electron composition root 注入。 */
export function defaultCodePuppyBaseRoot(appDataDir: string): string {
  return join(appDataDir, "codepuppy-state")
}

/** 三环境 mutable root 恒为兄弟。 */
export function environmentMutableRoot(env: AppEnvironment, baseRoot: string): string {
  return join(baseRoot, "env", env)
}

/**
 * `environmentMutableRoot` 的逆映射(`#1392`):sidecar 进程没有冻结快照,从启动文档拿到 main 派生的 `paths.globalRoot`
 * = `<baseRoot>/env/<env>`;需要「状态根 + 环境名」的消费者(自定义节点真源 custom-provider-records.ts)从这里拿回来。
 * 形状不对(父目录不叫 `env`、末段不是三个环境名之一)⇒ undefined,不猜 —— 调用方按「位置未知」fail-closed。
 * 拓扑的文法只住在本文件:这里改了,上面那条也得跟着改。
 */
export function environmentFromMutableRoot(mutableRoot: string): { environment: AppEnvironment; casBaseRoot: string } | undefined {
  if (current?.mutableRoot === mutableRoot) return { environment: current.environment, casBaseRoot: current.casBaseRoot }
  const published = tryCodePuppyBootstrap()
  if (published?.paths.globalRoot === mutableRoot && published.registryChannel) {
    const environment = published.registryChannel === "stable" ? "prod" : published.registryChannel === "preview" ? "beta" : "dev"
    return { environment, casBaseRoot: layoutPaths(published.paths.userData).state }
  }
  const root = normalize(mutableRoot)
  const envDir = dirname(root)
  if (basename(envDir) !== "env") return undefined
  const environment = basename(root)
  if (environment !== "prod" && environment !== "beta" && environment !== "dev") return undefined
  const casBaseRoot = dirname(envDir)
  if (casBaseRoot === envDir || basename(casBaseRoot) === "") return undefined // `/env/<env>`:base 没有名字,不算
  return { environment, casBaseRoot }
}

export type CodePuppyStateBase = { ok: true; casBaseRoot: string; environment: AppEnvironment } | { ok: false; reason: string }

/**
 * 「这个进程的状态根 + 环境名」(`#1392` / `#1381`):main 走冻结快照;sidecar(无快照)走启动文档 `paths.globalRoot` 的逆映射
 * (environmentFromMutableRoot)。形状不对 ⇒ ok:false 且不猜 —— 调用方按「位置未知」fail-closed。`subject` 只进拒绝理由
 * (哪个真源的位置未知),两个真源(custom-providers / mcp-servers)共用这一份解析,不各自抄一遍。
 */
export function resolveCodePuppyStateBase(subject: string): CodePuppyStateBase {
  const info = tryGetCodePuppyEnvironment()
  if (info) return { ok: true, casBaseRoot: info.casBaseRoot, environment: info.environment }
  let root: string
  try {
    // 既有校验照旧(绝对路径、与退休根无关);位置却按 main 派生的原值**按字面**推出,不经 realpath(`#1709` 审计):
    // `env/<env>` 本身是围栏可写根 W2,围栏内的进程能把这个目录挪走、原地换成指向围栏外伪造状态根的链接
    // (project-trust-truth-fence.test.ts 实测);沿 realpath 推出的状态根就落进伪造的那一份。main 派生的值本来就是 canonical,
    // 按字面推出的 `<casBaseRoot>/<真源>/<env>.json` 不经过 `env/<env>`,每一级祖先都不在可写集里。
    resolveCodePuppyGlobalRoot()
    root = normalize(tryCodePuppyBootstrap()?.paths.globalRoot ?? process.env.CODEPUPPY_GLOBAL_DIR!.trim())
  } catch (error) {
    return { ok: false, reason: `alpha environment root unavailable (${error instanceof Error ? error.message : String(error)})` }
  }
  const derived = environmentFromMutableRoot(root)
  if (!derived) return { ok: false, reason: `bootstrap.paths.globalRoot ${root} is not of the form <base>/env/<prod|beta|dev>; the ${subject} location is unknown` }
  return { ok: true, ...derived }
}

let current: CodePuppyEnvironmentInfo | undefined

export type InitEnvironmentInput = {
  isPackaged: boolean
  channel: BuildChannel
  /** Electron `app.getPath("appData")`；本模块不自行推导。 */
  appDataDir: string
  userDataPath: string
  /** 默认 process.env；注入以便单测。 */
  env?: NodeJS.ProcessEnv
  /** 仅 composition root 内部生成的 base（packaged onboarding）；不读取环境变量。 */
  baseRoot?: string
  /** 仅用于退休根 denial；默认真实 home。 */
  homeDir?: string
}

/**
 * 启动早期调用一次；校验规范 userData 后发布路径与环境快照，不创建旧共享拓扑。
 */
export function initCodePuppyEnvironment(input: InitEnvironmentInput): CodePuppyEnvironmentInfo {
  if (current) return current
  const env = input.env ?? process.env
  if (env.CODEPUPPY_GLOBAL_DIR !== undefined) throw new Error("external CODEPUPPY_GLOBAL_DIR override is retired")
  if (!input.userDataPath.trim() || !isAbsolute(input.userDataPath)) throw new Error("desktop userData requires an absolute path")
  rejectTerminalSymlink(input.userDataPath, "desktop userData")
  assertOutsideRetiredRoot([normalize(input.userDataPath)], input.homeDir ?? homedir(), false)
  const userDataPath = prospectiveCanonical(input.userDataPath)
  assertOutsideRetiredRoot([userDataPath], input.homeDir ?? homedir(), true)
  const paths = layoutPaths(userDataPath)
  const environment = resolveAppEnvironment(input)
  // Environment selection is pure. S14's copy and the layer owners create only their own directories.
  configureUserDataPath(userDataPath)
  env.CODEPUPPY_GLOBAL_DIR = paths.engine
  current = Object.freeze({
    environment, registryChannel: registryChannelFor(environment), buildChannel: input.channel,
    packaged: input.isPackaged, mutableRoot: paths.engine, casBaseRoot: paths.state, userDataPath,
    rootOverridden: false, updaterFeedChannel: updaterFeedChannelFor(environment),
  })
  return current
}

/**
 * 当前环境根的唯一解析(design §4.3、§10 R31):main 读冻结快照;sidecar 没有快照,读本进程已发布的启动文档
 * (`paths.globalRoot`,main 由同一个快照算出);两样都没有的只剩不初始化快照的单元测试,才读环境里显式、绝对且不指向
 * 退休根的派生值。生产启动里 sidecar 的环境没有这个键(sidecar-env.ts 的前缀拒绝),文档又先于一切读方发布,
 * 环境这一支到不了(bootstrap-launch-parity.engine.cases.ts 断言)。
 */
export function resolveCodePuppyGlobalRoot(env: NodeJS.ProcessEnv = process.env, homeDir: string = homedir()): string {
  if (current) return current.mutableRoot
  const published = tryCodePuppyBootstrap()
  if (published) return published.paths.globalRoot
  const raw = env.CODEPUPPY_GLOBAL_DIR?.trim()
  if (!raw || !isAbsolute(raw)) throw new Error("CODEPUPPY_GLOBAL_DIR requires an absolute initialized root")
  assertOutsideRetiredRoot([normalize(raw)], homeDir, false)
  const canonical = prospectiveCanonical(raw)
  assertOutsideRetiredRoot([canonical], homeDir, true)
  return canonical
}

/** 高风险批次入口调用：冻结的 base、三环境根与 CAS endpoint 身份必须仍然完全一致。 */
export function assertCodePuppyEnvironmentIdentity(): void {
  const info = getCodePuppyEnvironment()
  for (const root of [info.userDataPath, info.casBaseRoot, info.mutableRoot]) {
    if (prospectiveCanonical(root) !== root) throw new Error("frozen desktop root identity changed")
    rejectTerminalSymlink(root, "desktop state")
  }
}

/** 三根恒为兄弟(见文件头③):当前环境之外的另外两根,固定序 prod → beta → dev。
 *  REQ-155 `#1244`:随包 Office 连接器的 boot reconcile(codepuppy-office-instance.ts)只**读**它们,绝不写。 */
export function siblingEnvironmentRoots(
  environment: AppEnvironment,
  baseRoot: string,
): Array<{ environment: AppEnvironment; root: string }> {
  return (["prod", "beta", "dev"] as const)
    .filter((candidate) => candidate !== environment)
    .map((candidate) => ({ environment: candidate, root: environmentMutableRoot(candidate, baseRoot) }))
}

/** 冻结快照派生的兄弟根;未初始化即抛(与 getCodePuppyEnvironment 同一 fail-fast)。 */
export function codepuppySiblingEnvironmentRoots(): Array<{ environment: AppEnvironment; root: string }> {
  const info = getCodePuppyEnvironment()
  return siblingEnvironmentRoots(info.environment, info.casBaseRoot)
}

function prospectiveCanonical(input: string): string {
  const suffix: string[] = []
  let cursor = normalize(input)
  while (true) {
    try {
      lstatSync(cursor)
    } catch (error) {
      if (errorCode(error) !== "ENOENT") throw new Error("alpha root identity cannot be confirmed", { cause: error })
      const parent = dirname(cursor)
      if (parent === cursor) throw new Error("alpha root identity cannot be confirmed", { cause: error })
      suffix.push(basename(cursor))
      cursor = parent
      continue
    }
    try {
      if (suffix.length > 0 && !statSync(cursor).isDirectory()) throw new Error("existing ancestor is not a directory")
      return resolve(realpathSync(cursor), ...suffix.reverse())
    } catch {
      throw new Error("alpha root identity cannot be confirmed")
    }
  }
}

function rejectTerminalSymlink(directory: string, label: string): void {
  try {
    if (lstatSync(directory).isSymbolicLink()) throw new Error(`${label} cannot be a symlink`)
  } catch (error) {
    if (errorCode(error) === "ENOENT") return
    throw error
  }
}

function errorCode(error: unknown): unknown {
  if (!error || typeof error !== "object" || !("code" in error)) return undefined
  return error.code
}

function assertOutsideRetiredRoot(candidates: string[], homeDir: string, canonical: boolean): void {
  const retiredLexical = normalize(join(homeDir, ".alpha"))
  const retired = canonical ? retiredCanonical(retiredLexical, homeDir) : retiredLexical
  if (candidates.some((candidate) => related(normalize(candidate), retired)))
    throw new Error("alpha root is related to the retired global root")
}

function retiredCanonical(retiredRoot: string, homeDir: string): string {
  try {
    return normalize(realpathSync(retiredRoot))
  } catch (error) {
    if (errorCode(error) !== "ENOENT") throw new Error("retired alpha root identity cannot be confirmed", { cause: error })
    return join(prospectiveCanonical(homeDir), ".alpha")
  }
}

function related(left: string, right: string): boolean {
  return sameOrInside(left, right) || sameOrInside(right, left)
}

function sameOrInside(child: string, parent: string): boolean {
  const rel = relative(parent, child)
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel))
}

export function getCodePuppyEnvironment(): CodePuppyEnvironmentInfo {
  if (!current) throw new Error("alpha environment not initialized (initCodePuppyEnvironment must run at boot)")
  return current
}

/** 非抛出变体:main 进程消费者用它读取冻结根;未初始化(纯单测 / sidecar 进程)返回 undefined,
 *  调用方退回 process.env(REQ-098 #301:冻结快照是 main 的单一真源)。 */
export function tryGetCodePuppyEnvironment(): CodePuppyEnvironmentInfo | undefined {
  return current
}

/** catalog 拉取通道的**唯一权威取值点**(REQ-098 #302,review #364 接线缝):恒等于冻结快照的
 *  registryChannel。composition root 必须经此取值传给 refreshRemoteCatalog —— 不得另行推导或
 *  写死字面量;未初始化即抛(fail-fast,catalog 拉取不允许发生在环境解析之前)。 */
export function catalogRegistryChannel(): RegistryChannel {
  return getCodePuppyEnvironment().registryChannel
}

/** 仅测试:重置单例。生产代码不得调用 —— 环境一经解析在进程生命周期内不可变。 */
export function __resetCodePuppyEnvironmentForTests(): void {
  current = undefined
}

// ── T4:updater feed 对齐校验(AC#2 loud-fail 判定核)─────────────────────────────────────────
// 三侧一致:构建发布 channel(app-update.yml,electron-builder publish 配置落盘)/ 运行时检查
// channel(autoUpdater.channel)/ 环境映射(updaterFeedChannelFor)。任何不一致 = 错误 feed 映射,
// 调用方必须 loud-fail(禁用 updater + 显式报错),绝不带错 feed 去 update-check。

export type PackagedFeed = { provider?: string; owner?: string; repo?: string; channel?: string }

export type FeedVerdict = { ok: true } | { ok: false; reason: string }

export function verifyUpdaterFeed(input: {
  environment: AppEnvironment
  /** 运行时将要请求的 channel(autoUpdater.channel)。 */
  runtimeChannel: string
  /** 打包内 app-update.yml 解析结果;null = 无发布元数据可核(本地 dir 构建)→ 只核运行时映射。 */
  packaged: PackagedFeed | null
}): FeedVerdict {
  const expected = updaterFeedChannelFor(input.environment)
  if (expected === null) {
    return { ok: false, reason: `dev environment must not update-check (runtime channel: ${input.runtimeChannel})` }
  }
  if (input.runtimeChannel !== expected) {
    return {
      ok: false,
      reason: `runtime channel "${input.runtimeChannel}" != "${expected}" required by environment "${input.environment}"`,
    }
  }
  const packaged = input.packaged
  if (packaged) {
    if (packaged.owner !== undefined && packaged.owner !== UPDATE_FEED_OWNER) {
      return { ok: false, reason: `packaged feed owner "${packaged.owner}" != "${UPDATE_FEED_OWNER}" (wrong-owner feed, B9)` }
    }
    if (packaged.repo !== undefined && packaged.repo !== UPDATE_FEED_REPO) {
      return { ok: false, reason: `packaged feed repo "${packaged.repo}" != "${UPDATE_FEED_REPO}"` }
    }
    // electron-builder 对 channel=latest 可能省略该键 —— 缺省 = latest 语义,只在显式声明时比对。
    if (packaged.channel !== undefined && packaged.channel !== expected) {
      return {
        ok: false,
        reason: `packaged feed channel "${packaged.channel}" != "${expected}" required by environment "${input.environment}"`,
      }
    }
  }
  return { ok: true }
}

/** app-update.yml 的极简行解析(只取 provider/owner/repo/channel 四个标量键,不引 yaml 依赖)。 */
export function parseAppUpdateYml(text: string): PackagedFeed {
  const out: PackagedFeed = {}
  for (const line of text.split(/\r?\n/)) {
    const m = /^(provider|owner|repo|channel):\s*(.+?)\s*$/.exec(line)
    if (!m) continue
    const value = m[2].replace(/^['"]|['"]$/g, "")
    out[m[1] as keyof PackagedFeed] = value
  }
  return out
}
