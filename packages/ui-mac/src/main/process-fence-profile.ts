// REQ-159 (`#1321`) —— 引擎进程围栏的可写集:**唯一权威**。
//
// ADR-051:sidecar 导入引擎前安装子进程 spawn floor 与文件工作进程,每次派生按当前 profile 包装。
// 引擎本身不自封;仅主进程确认过的白名单交互调用可以跳过包装。
// 启动根由 main 确定;运行期通过 profile 修订应用到新进程(ADR-051)。
//
// ── 行的来源:勘破 §8.2 的 19 行,逐字照抄,不照 §7.6(其后 W10 / W19 按 D15 删掉)────────
// §8.2 是「跑通过的 profile」(装了 ext 的引擎在围栏里跑完五步工作负载),§7.6 是「写入面枚举」;
// 两者差两条,其中 zsh 存历史走 `.zsh_history.new` 再改名 —— 照 §7.6 原文立闸,用户每开一次终端
// 看一条 `failed to write history file`。逐行消融结论(§8.2 表):W2/W3/W4/W5/W6/W15 去掉引擎/注入/
// 终端直接死,W7 去掉 **静默**(provider 装不上而 health 仍 200),W8 去掉每开终端一条报错;
// W11–W14 的删减各自要实测(基线 I1)。#1759 将缓存迁到 W3 下的 package-managers,撤 W7/W17/W18。W16(`~/.opencode`)已删:计划目录移到引擎数据目录,
// 围栏里再没有写者要它,它整个是受保护配置位置 CF-9(DESIGN-engine-config-fence D13)。
//
// ── 与 REQ-138 那层的关系:替换,不叠加 ─────────────────────────────────────────────
// 嵌套 seatbelt 只在编译后策略完全相同时放行,否则 `sandbox_apply: Operation not permitted`、exit 71、
// 零执行(§6.5;§8.4 经真引擎 → 真工具 → 真 wrapper 量到:HTTP 200 而零执行)。所以 ext 的
// `wrapEngineShell`(cfg.shell → sandbox-exec wrapper)与本围栏**同一次变更**拆装(基线 I2)。
// ext 不再碰 cfg.shell 的判据在 packages/ext/src/codepuppy-ext-no-shell-layer.test.ts。
//
// ── 本文件渲染策略并判定目录身份,不落盘、不读 store、不跑 sandbox-exec ──────────────────────────
// 工作区并集的来源 / 试编译 / 落盘在 process-fence-plan.ts;试编译本体在 process-fence-compile.ts;
// 加载原生模块与 apply 在 process-fence-apply.ts。分层是为了让每一层各自可测:这里的判据是
// 「渲染出的 profile 逐 token 等于 §8.2 的形状」(process-fence-profile.test.ts)。
//
// ── 网络行(REQ-137 `#1337`):`#1334` Q1.2 那四行,逐字 ──────────────────────────────
// `(deny network*)` + loopback 的 `network-bind` / `network-inbound` + 只放行 loopback 上策略代理端口的
// `network-outbound`。四条硬要求全部来自 `#1334` 实测:①必须放行本地 bind / inbound —— 老勘破 §5 那两行照抄
// ⇒ sidecar(它就是 HTTP 服务器)`listen()` EPERM,出货形态 560 ms 死亡且五份日志零原因(Q1.1);②只写加法 ——
// 减法 `deny` 在 `deny network*` + `localhost:*` 组合下静默失效(老勘破 §1.3);③`(deny network*)` 连带拦掉 DNS
// (mDNSResponder 的 unix socket,Q2)—— 刻意不放行:走代理的客户端由代理解析,想直连的死在解析这一步(Q3);
// ④字节余量 39 倍(Q5),不为它做任何优化。代理跑在 Electron main(围栏外,`#1073` 裁决三),端口由 server.ts
// 在 fork 之前给出;策略(目的地授权)在 network-egress-proxy.ts / network-egress-registry.ts,不在这里。
// `#1761` N5(DESIGN-document-output-quality §4.11):N4 之后只加「本用户 LibreOffice 单实例管道名可 bind/accept」一行,紧跟拒绝
// 用户自己默认 profile 那个确切管道名的行;unix socket 的 connect 仍由 N1 全拒。
//
// ── 不要手写 `(subpath …)` 的 TypeScript 替身 ────────────────────────────────────────
// U2 裁决 §5.2 实测 seatbelt 的 subpath 按路径分段、解析软链、随卷的大小写策略匹配,字符串
// 谓词在三处说谎。本文件里凡是「这个目录在不在可写集里」的问题都不回答;例外只有三处,都是「拒绝」而不是「放行」:并集的
// **排除**规则(HOME / 根 / HOME 的祖先 / 与应用状态根相关的路径)、运行期签发前的静态包含判定(见「签发判定」一节,只用来决定
// **不**签发),以及主进程代引擎写之前的最终目标判定(server.ts 的 engineWrites,DESIGN-engine-config-fence D19,只会多拒)。

import { createHash } from "node:crypto"
import { realpathSync, statSync } from "node:fs"
import { dirname, isAbsolute, join, posix, resolve, win32 } from "node:path"
import { FENCE_TEMP_ROOTS } from "../../../util/src/codepuppy-fence-temp-roots"
import { defaultPolicyBaseDir } from "../../../ext/src/policy/resolver"
import { layoutPaths, USER_DATA_LAYOUT } from "./user-data-layout"

export const WORKSPACE_WRITE_EXTENSION_CLASS = "app.codepuppy.workspace-write"

/**
 * 可写集的行 id(勘破 §8.2 的 W 行,W9 在那一轮就不存在)。W2(当前环境根)与 W6(`<XDG_CONFIG_HOME>/opencode`)已删:
 * 两处都是受保护配置位置,写者已在 main(DESIGN-engine-config-fence §4.2、D2)。W10 `~/.zsh_sessions` 与 W19 `~/.zcompdump*` 已删
 * (DESIGN-engine-config-fence D15):围栏外的 shell 会执行它们的内容(Apple Terminal 的 zsh 恢复会话、带 compinit 的 rc 读 dump),
 * 应用内终端不需要它们(process-fence-zsh-startup.test.ts)。W16 `~/.opencode` 已删(D13):计划助手的计划目录移到了引擎数据目录(W4 之下),
 * `~/.opencode` 整个是受保护配置位置 CF-9。process-fence-write-sites.tsv 的每一条
 * 写盘登记都要点名它落在哪一行之下;点不出来的写入点 = 新的写入根 = 要么加行(带实测)要么改代码。
 */
export const WRITABLE_ROOT_IDS = {
  W1: "工作区(启动时并集,每个工作区一条 subpath)",
  W3: "<userDataPath>(opencode/locks/**、engine-scratch-cwd、package-managers …;其中的受保护配置位置,以及文档运行时的程序目录,由 profile 末尾的拒写块拿回)",
  W4: "<XDG_DATA_HOME>/opencode:上游引擎 log / *.db / -wal / -shm / repos / plan(其中的工具策略目录由 profile 末尾的拒写块拿回,CF-11)",
  W5: "<XDG_CACHE_HOME>/opencode:bin / models.json / packages",
  W8: "<HOME>/.zsh_history*(regex):登录 shell 存历史含 .zsh_history.new(§8.5 坑一)",
  W11: "/private/tmp",
  W12: "/private/var/folders($TMPDIR)",
  W13: "/dev/null /dev/stdout /dev/stderr",
  W14: "/dev/tty ^/dev/fd/",
  W15: "/dev/ptmx ^/dev/ttys:PTY 靠它(§6.4)",
  W21: "R1/R3/R7 绑定的固定全局安装与用户配置位置",
  W20: "R1/R7 绑定的包管理器缓存;Cargo 原生 Home 的精确缓存/锁/数据库",
} as const
export type WritableRootId = keyof typeof WRITABLE_ROOT_IDS

/** 引擎自己解析出的四个根 —— 与 OpenCode 2 packages/util/src/global-roots.ts(`#global-roots`)的取法逐字同形。 */
export type EngineRoots = {
  home: string
  dataHome: string
  cacheHome: string
  configHome: string
}

/**
 * 引擎的取法(OpenCode 2:@opencode/util/global 从 `#global-roots` 取根,即 packages/util/src/global-roots.ts;
 * v1 时是 packages/core/src/global.ts 经 xdg-basedir,同一规则):`env.XDG_*_HOME || join(homedir, …)`。
 * 这里镜像它而不是 import 它,因为 main 进程不带引擎的模块图;等价性由 process-fence-profile.test.ts
 * 对着引擎**那份** `#global-roots` 逐输入交叉验证。
 * `env` 必须是 **sidecar 将拿到的 env**(createSidecarEnv 的输出),不是 main 自己的 process.env ——
 * 白名单放行 XDG_ 前缀,所以两者对这几个键相同,但判据要键在被消费的那一份上。
 */
export function resolveEngineRoots(env: Record<string, string | undefined>, homeDir: string): EngineRoots {
  const pick = (key: string, fallback: string[]) => {
    const raw = env[key]
    return raw && raw.length > 0 ? raw : join(homeDir, ...fallback)
  }
  return {
    home: homeDir,
    dataHome: pick("XDG_DATA_HOME", [".local", "share"]),
    cacheHome: pick("XDG_CACHE_HOME", [".cache"]),
    configHome: pick("XDG_CONFIG_HOME", [".config"]),
  }
}

/**
 * 受保护配置集 CF 的一条(DESIGN-engine-config-fence §4.1 / §4.2)。交给渲染器的路径都已是真实路径(计划器负责,process-fence-plan.ts 的
 * planConfigFence);`dat-files` = dir 下一层的 `*.dat`(扩展名不分大小写,界面设置存储,CF-7)。`via` = 这个位置的配置路径(未解析)上、
 * 不在真实路径上的目录节点(实现期修订 2 B:例如住在项目里的软链节点与它上面的项目文件夹),计划器已按身份去重;只进上级目录块。
 */
export type ConfigFenceRule = ({ kind: "subpath" | "literal"; path: string } | { kind: "dat-files"; dir: string }) & { via?: readonly string[] }

/**
 * configFenceLocations 列出的一个位置。`neverCreate` 只标在 CF-9 那一条上:应用从不建 `~/.opencode`(BR-07),计划器的预建按这一条
 * 跳过 —— 绑定在这一条上,不按路径串比:用户经 OPENCODE_CONFIG_DIR 亲自把同一个目录指定为引擎全局配置目录时,CF-8 那一条照常预建,
 * 怎么拼写都一样(审查 R1,编排器裁决)。
 */
export type ConfigFenceLocation = ConfigFenceRule & { neverCreate?: true }

/**
 * CF-1–11 的原始位置(还不是真实路径)。名字取 USER_DATA_LAYOUT、store 常量与 ext 的工具策略目录名(defaultPolicyBaseDir:ext 读、main 写的同一处)。
 * 环境根恒列(在状态根之内时是一条冗余规则);两个引擎配置目录相同只列一份。顺序即渲染顺序。
 */
export function configFenceLocations(input: {
  userDataPath: string
  appStateRoot: string
  codepuppyGlobalRoot: string
  /** server.ts 交给启动文档的同一个值(engineGlobalConfigDirectory:OPENCODE_CONFIG_DIR 或 <XDG_CONFIG_HOME>/opencode)。 */
  engineConfigDirectory: string
  standaloneConfigDirectory: string
  configHome: string
  home: string
  /** 引擎的数据根(resolveEngineRoots 的 dataHome:`XDG_DATA_HOME` 或 `~/.local/share`);CF-11 在它的 `opencode/` 之下。 */
  dataHome: string
  /** CF-4 的另一份:用户设置的 `$CODEPUPPY_ENV_FILE`(codepuppy-secrets.ts 的 userEnvFile;实现期修订 2 A)。 */
  envFile?: string
}): ConfigFenceLocation[] {
  const paths = layoutPaths(input.userDataPath)
  const configDirectories = [...new Set([resolve(input.engineConfigDirectory), resolve(input.standaloneConfigDirectory), resolve(input.configHome, "opencode")])]
  return [
    { kind: "literal", path: paths.settings },
    { kind: "literal", path: paths.config },
    { kind: "subpath", path: paths.state },
    { kind: "subpath", path: paths.cache },
    { kind: "subpath", path: paths.pinnedFiles },
    { kind: "subpath", path: paths.connectorLaunchers },
    ...(input.envFile ? [{ kind: "literal" as const, path: resolve(input.envFile) }] : []), // CF-4 $CODEPUPPY_ENV_FILE
    ...configDirectories.map((path) => ({ kind: "subpath" as const, path, ...(path !== resolve(input.engineConfigDirectory) ? { neverCreate: true as const } : {}) })), // CF-8
    { kind: "subpath", path: join(input.home, ".opencode"), neverCreate: true }, // CF-9 整个 ~/.opencode(应用从不建它,计划器不预建)
    { kind: "literal", path: join(input.home, "opencode.json") }, // CF-10
    { kind: "literal", path: join(input.home, "opencode.jsonc") }, // CF-10
    // CF-11 工具策略文档(启用 / 每次询问 / 停用):在 W4 之下,写者在 main(经 codepuppy.tool-policy.write.* 窄消息,片 ③)
    { kind: "subpath", path: defaultPolicyBaseDir(join(input.dataHome, "opencode")) },
  ]
}

export type ProcessFenceProfileInput = {
  homebrewFence: readonly Exclude<ConfigFenceRule, { kind: "dat-files" }>[]
  userWritableLocations?: readonly ProcessFenceWriteRule[]
  /** W1:启动时并集,顺序即优先级(裁剪从尾部丢)。 */
  workspaces: readonly string[]
  /**
   * SPEC v8 BR-08 (design v7 NP5): new paths directly in HOME the user approved during this run (planner-validated, `stored`),
   * each rendered right after W1 in the same shape — that one path and everything below it, whether it became a file or a folder.
   */
  newPaths?: readonly string[]
  packageManagerCaches?: readonly ProcessFenceWriteRule[]
  /** 当前环境根:W2 删掉之后不再渲染进放行块,它作为 CF-1 的一条由计划器放进 configFence(冻结设计「既有字段不变」)。 */
  codepuppyGlobalRoot: string
  userDataPath: string
  /**
   * 引擎的 state 根 —— sidecar.ts 把 XDG_STATE_HOME 设成 `process.env.XDG_STATE_HOME ?? userDataPath`,
   * 这里消费同一个决定:等于 userDataPath 时已在 W3 之下,不另出一行;用户显式导出别处时多一行 W3。
   */
  stateHome: string
  roots: EngineRoots
  /**
   * REQ-137 `#1337`:loopback 上策略代理的端口 —— sidecar 那棵树 TCP/UDP 出网的**唯一**放行。main 在 fork 之前
   * 起代理再渲染(server.ts),所以这里永远是一个已经在听的真端口;没有端口就没有 profile(fail-closed)。
   */
  egressProxyPort: number
  /**
   * SPEC-engine-config-fence BR-01:受保护配置集(已是真实路径,含软链位置的真实目标)。渲染成 N4 之后的两块拒写 —— 规则一块、
   * 它们每一级上级目录节点一块 —— 放在最后,任何放行都盖不过它们(全部写入放行在前)。生产计划器恒给非空;空列表两块都不渲染。
   */
  configFence: readonly ConfigFenceRule[]
  /**
   * DESIGN-stored-credentials-fence §4.5 C1:Code Puppy 的凭据存放点(已是真实路径,含软链位置的真实目标;计划器 planCredentialStores 给)。
   * 渲染成全文最后两块 —— 拒读拒写的存放点一块、它们每一级上级目录节点拒写一块(挡住把 userData / 临时目录整个改名搬走)。空列表两块都不渲染。
   */
  credentialStores: readonly CredentialStoreRule[]
  /**
   * N5(DESIGN-document-output-quality §4.11,`#1761`):围栏内允许监听的 unix socket 汇合点。省略或 [] 时不渲染任何 N5 行;
   * 生产计划器在 darwin 上恒给 LibreOffice 单实例管道这一条。
   */
  unixListen?: readonly FenceUnixListen[]
}

/** N5:围栏内进程可以创建并接受连接的本机 unix socket 汇合点;绝不放行 connect(出站仍归 N1)。 */
export type FenceUnixListen = {
  kind: "libreoffice-single-instance"
  /** 非负安全整数,管道名里的 <uid> */
  uid: number
  /** 用户自己 LibreOffice 使用的 UserInstallation 绝对系统路径(已像 LibreOffice 那样解析软链);每条推出一个确切管道名,在放行行之后拒绝 bind/accept */
  userInstallations: readonly string[]
}

/**
 * LibreOffice 26.8.3.1 给某个 UserInstallation 建的单实例管道名(§4.11,F-21/F-23 逐字):`file://` 加上路径 UTF-8 字节逐个编码
 * (``!$&'()*+,-./0-9:=@A-Z_a-z~`` 原样,其余写成大写 `%XX`,`sal/osl/unx/file_url.cxx`);对这个 URL 的 UTF-16LE 码元取 MD5,
 * 16 个字节各自写成小写十六进制、不补零(`dp_misc.cxx`)。这里只推算:LibreOffice 先解析软链,所以调用方给的必须是已按它的方式解析的路径
 * (计划器:已存在部分的真实路径 + 尚未创建的后缀)。
 */
export function libreOfficeSingleInstancePipe(uid: number, userInstallation: string): string {
  let url = "file://"
  for (const byte of Buffer.from(userInstallation, "utf8"))
    url += byte < 0x80 && /[!$&'()*+,\-./0-9:=@A-Z_a-z~]/.test(String.fromCharCode(byte)) ? String.fromCharCode(byte) : `%${byte.toString(16).toUpperCase().padStart(2, "0")}`
  const hash = [...createHash("md5").update(Buffer.from(url, "utf16le")).digest()].map((byte) => byte.toString(16)).join("")
  return `OSL_PIPE_${uid}_SingleOfficeIPC_${hash}`
}

/**
 * N5 的行:放行本用户 LO 单实例管道族的 bind/accept,紧跟每条用户 profile 的确切管道名拒绝行(后写者胜);再对同样的名字各一行
 * `file-write-unlink` 拒绝 —— 那个活管道文件在 W11 之下,删掉它用户下次启动会另起实例(代码审查 R1-2)。只拒这几个文件的删除,
 * 产品 job 管道的创建与清理不受影响。只写 hash,不写用户路径。
 */
function renderUnixListen(entries: readonly FenceUnixListen[]): string[] {
  return entries.flatMap((entry) => {
    if (!Number.isSafeInteger(entry.uid) || entry.uid < 0) throw new Error(`process fence: unix listen uid must be a non-negative safe integer, got ${JSON.stringify(entry.uid)}`)
    entry.userInstallations.forEach((path, i) => {
      if (typeof path !== "string" || !isAbsolute(path)) throw new Error(`process fence: unixListen userInstallations[${i}] must be absolute, got ${JSON.stringify(path)}`)
    })
    const pipes = entry.userInstallations.map((path) => `/private/tmp/${libreOfficeSingleInstancePipe(entry.uid, path)}`)
    return [
      `(allow network-bind network-inbound (local unix-socket (path-regex #"^/private/tmp/OSL_PIPE_${entry.uid}_SingleOfficeIPC_[0-9a-f]+$"))) ; N5 LibreOffice 单实例管道:只 bind/accept,不 connect`,
      ...pipes.map((pipe) => `(deny network-bind network-inbound (local unix-socket (path-literal "${pipe}"))) ; N5 用户自己 LibreOffice 的管道`),
      ...pipes.map((pipe) => `(deny file-write-unlink (literal "${pipe}")) ; N5 用户自己 LibreOffice 的活管道文件不可删`),
    ]
  })
}

/** C1 的一条:存放点目录(subpath)或文件(literal),真实路径。 */
export type CredentialStoreRule = { kind: "subpath" | "literal"; path: string }

/** 端口必须是 1..65535 的整数 —— 渲染进 `(remote ip "localhost:<port>")` 的是字面量,不是表达式;坏值 = 坏 profile。 */
export function assertEgressProxyPort(port: unknown): number {
  if (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65535)
    throw new Error(`process fence: egress proxy port must be an integer in 1..65535, got ${JSON.stringify(port)}`)
  return port
}

/** seatbelt 字符串字面量里我们**不解释**转义:含引号 / 反斜杠 / 控制字符的路径直接拒绝(fail-closed)。 */
export function assertSeatbeltSafePath(p: string, what: string): string {
  if (!isAbsolute(p)) throw new Error(`process fence: ${what} must be absolute, got ${JSON.stringify(p)}`)
  if (/["\\\u0000-\u001f\u007f]/.test(p)) throw new Error(`process fence: ${what} contains characters seatbelt literals cannot carry: ${JSON.stringify(p)}`)
  return p
}

/** HOME(W8)与 userData(CF-7)会进 regex 行。把正则元字符转义掉,免得 `/Users/j.doe` 的 `.` 变成「任意一个字符」。 */
function regexLiteral(p: string): string {
  return p.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
}

/** The package managers whose install, cache and configuration locations the fence makes writable (they install inside it). */
export const PACKAGE_MANAGERS = ["bun", "pnpm", "yarn", "npm", "pip", "uv", "go", "cargo"] as const
export type PackageManager = (typeof PACKAGE_MANAGERS)[number]
export const PACKAGE_MANAGERS_DIRNAME = "package-managers"
export type PackageManagerPlatform = "darwin" | "linux" | "win32"
export type PackageManagerLocationInput = {
  platform: PackageManagerPlatform
  home: string
  userDataPath: string
  configHome: string
  appData: string
  localAppData: string
  goInstallBin: string | null
  xdgCacheHome: string | null
  bunInstall: string | null
}
export type PackageManagerLocations = {
  env: Readonly<Record<string, string>>
  /** `onlyIfExisting`: a version manager's own location; binding (creating) it when absent would change where that tool installs itself. */
  writable: readonly { manager: PackageManager; rule: ProcessFenceWriteRule; purpose: "cache" | "global-install"; onlyIfExisting?: true }[]
}

/** Candidate locations only: the main planner binds their identities before any rule is applied. */
export function resolvePackageManagerLocations(input: PackageManagerLocationInput): PackageManagerLocations {
  const path = packageManagerPath(input)
  const cache = path.join(input.userDataPath, PACKAGE_MANAGERS_DIRNAME)
  const bun = input.bunInstall ?? path.join(input.xdgCacheHome ?? input.home, ".bun")
  const pnpm = input.platform === "win32" ? path.join(input.localAppData, "pnpm") : input.platform === "darwin" ? path.join(input.home, "Library", "pnpm") : path.join(input.home, ".local", "share", "pnpm")
  const env = {
    ...(input.bunInstall === null ? { BUN_INSTALL: bun } : {}),
    BUN_INSTALL_CACHE_DIR: path.join(cache, "bun", "install-cache"),
    BUN_RUNTIME_TRANSPILER_CACHE_PATH: path.join(cache, "bun", "transpiler-cache"),
    ...Object.fromEntries(["store", "cache", "state"].flatMap((name) => ["pnpm", "npm"].map((prefix) => [`${prefix}_config_${name}_dir`, path.join(cache, "pnpm", name)]))),
    PNPM_HOME: pnpm,
    YARN_CACHE_FOLDER: path.join(cache, "yarn", "cache"),
    YARN_GLOBAL_FOLDER: path.join(cache, "yarn", "berry"),
    npm_config_cache: path.join(cache, "npm", "cache"),
    PIP_CACHE_DIR: path.join(cache, "pip", "cache"),
    UV_CACHE_DIR: path.join(cache, "uv", "cache"),
    UV_PYTHON_INSTALL_DIR: path.join(cache, "uv", "python"),
    ...(input.goInstallBin === null ? {} : { GOPATH: path.join(cache, "go", "gopath"), GOBIN: input.goInstallBin }),
    GOMODCACHE: path.join(cache, "go", "mod"),
    GOCACHE: path.join(cache, "go", "build"),
    CARGO_INSTALL_ROOT: path.join(input.home, ".cargo"),
  }
  const writable: PackageManagerLocations["writable"][number][] = []
  const add = (manager: PackageManager, purpose: "cache" | "global-install", kind: ProcessFenceWriteRule["kind"], ...values: string[]) => {
    values.forEach((value) => writable.push({ manager, purpose, rule: { kind, value } }))
  }
  const addVersionManager = (manager: PackageManager, kind: ProcessFenceWriteRule["kind"], ...values: string[]) => {
    values.forEach((value) => writable.push({ manager, purpose: "global-install", rule: { kind, value }, onlyIfExisting: true }))
  }
  add("bun", "cache", "subpath", env.BUN_INSTALL_CACHE_DIR, env.BUN_RUNTIME_TRANSPILER_CACHE_PATH)
  add("pnpm", "cache", "subpath", ...["store", "cache", "state"].map((name) => path.join(cache, "pnpm", name)))
  add("yarn", "cache", "subpath", env.YARN_CACHE_FOLDER, env.YARN_GLOBAL_FOLDER)
  add("npm", "cache", "subpath", env.npm_config_cache)
  add("pip", "cache", "subpath", env.PIP_CACHE_DIR)
  add("uv", "cache", "subpath", env.UV_CACHE_DIR, env.UV_PYTHON_INSTALL_DIR)
  add("go", "cache", "subpath", path.join(cache, "go", "gopath"), env.GOMODCACHE, env.GOCACHE)
  add("cargo", "cache", "subpath", ...["registry", "git"].map((name) => path.join(input.home, ".cargo", name)))
  add("cargo", "cache", "literal", ...[".package-cache", ".package-cache-mutate", ".global-cache", ".global-cache-journal"].map((name) => path.join(input.home, ".cargo", name)))
  add("bun", "global-install", "subpath", path.join(bun, "install", "global"), path.join(bun, "bin"))
  add("pnpm", "global-install", "subpath", ...["global", "bin", ".tools"].map((name) => path.join(pnpm, name)))
  // pnpm creates executable shims directly in PNPM_HOME; its recursive store is not an install root.
  add("pnpm", "global-install", "regex", `^${regexLiteral(pnpm)}${input.platform === "win32" ? "\\\\[^\\\\]+" : "/[^/]+"}$`)
  add("go", "global-install", "subpath", path.join(input.home, "go", "bin"))
  add("cargo", "global-install", "subpath", path.join(input.home, ".cargo", "bin"))
  add("cargo", "global-install", "literal", ...[".crates.toml", ".crates2.json"].map((name) => path.join(input.home, ".cargo", name)))
  if (input.platform === "win32") {
    add("npm", "global-install", "subpath", path.join(input.appData, "npm"))
    add("yarn", "global-install", "subpath", path.join(input.localAppData, "Yarn", "config", "global"), path.join(input.localAppData, "Yarn", "bin"))
    add("pip", "global-install", "regex", `^${regexLiteral(path.join(input.appData, "Python"))}\\\\Python[^\\\\]+\\\\(site-packages|Scripts)(\\\\.*)?$`)
    add("uv", "global-install", "subpath", path.join(input.appData, "uv", "tools"), path.join(input.home, ".local", "bin"))
    return { env, writable }
  }
  add("yarn", "global-install", "subpath", path.join(input.home, ".config", "yarn", "global"), path.join(input.home, ".yarn", "bin"))
  for (const prefix of ["/opt/homebrew", "/usr/local", path.join(input.home, ".npm-global"), path.join(input.home, ".local")]) {
    add("npm", "global-install", "subpath", path.join(prefix, "lib", "node_modules"), path.join(prefix, "bin"))
    add("yarn", "global-install", "subpath", path.join(prefix, "bin"))
  }
  for (const manager of ["npm", "yarn"] as const) {
    for (const [root, suffix] of [
      [path.join(input.home, ".nvm"), "/versions/node/[^/]+"],
      [path.join(input.configHome, "nvm"), "/versions/node/[^/]+"],
      ...(input.platform === "darwin" ? [[path.join(input.home, "Library", "Application Support", "fnm"), "/node-versions/[^/]+/installation"]] : []),
      [path.join(input.home, ".local", "share", "fnm"), "/node-versions/[^/]+/installation"],
      [path.join(input.home, ".fnm"), "/node-versions/[^/]+/installation"],
      [path.join(input.home, ".volta"), "/tools/image/node/[^/]+"],
      [path.join(input.home, ".asdf"), "/installs/nodejs/[^/]+"],
      [path.join(input.home, ".local", "share", "mise"), "/installs/node/[^/]+"],
    ]) addVersionManager(manager, "regex", `^${regexLiteral(root!)}${suffix}/(lib/node_modules|bin)(/.*)?$`)
    addVersionManager(manager, "subpath", ...["tools/image/packages", "tools/user/packages", "tools/user/bins", "tools/shared", "bin", "tmp", "log"].map((suffix) => path.join(input.home, ".volta", suffix)), path.join(input.home, ".asdf", "shims"), path.join(input.home, ".local", "share", "mise", "shims"))
  }
  if (input.platform === "darwin") add("pip", "global-install", "subpath", path.join(input.home, "Library", "Python"))
  add("pip", "global-install", "regex", `^${regexLiteral(path.join(input.home, ".local", "lib"))}/python[^/]+(/.*)?$`)
  add("pip", "global-install", "subpath", path.join(input.home, ".local", "bin"))
  add("uv", "global-install", "subpath", path.join(input.home, ".local", "share", "uv", "tools"), path.join(input.home, ".local", "bin"))
  return { env, writable }
}

export function userConfigurationLocations(input: PackageManagerLocationInput): readonly ConfigFenceRule[] {
  const path = packageManagerPath(input)
  const files = [
    ...[".gitconfig", ".gitconfig.lock", ".zshenv", ".zprofile", ".zshrc", ".zlogin", ".zlogout", ".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".profile", ".npmrc", ".yarnrc", ".yarnrc.yml", ".bunfig.toml", ".cargo/config", ".cargo/config.toml"].map((name) => path.join(input.home, name)),
    path.join(input.configHome, "git", "config"), path.join(input.configHome, "git", "config.lock"),
  ]
  if (input.platform === "win32") {
    files.push(path.join(input.appData, "pip", "pip.ini"), path.join(input.appData, "uv", "uv.toml"), path.join(input.appData, "go", "env"))
    // Windows shell profiles require the OS-resolved Documents location; Windows is outside this increment.
    return files.map((file) => ({ kind: "literal", path: file }))
  }
  files.push(path.join(input.configHome, "fish", "config.fish"), path.join(input.configHome, "pip", "pip.conf"), path.join(input.home, ".pip", "pip.conf"), path.join(input.configHome, "uv", "uv.toml"))
  files.push(input.platform === "darwin" ? path.join(input.home, "Library", "Application Support", "go", "env") : path.join(input.configHome, "go", "env"))
  if (input.platform === "darwin") files.push(path.join(input.home, "Library", "Application Support", "pip", "pip.conf"))
  return [...files.map((file): ConfigFenceRule => ({ kind: "literal", path: file })), { kind: "subpath", path: path.join(input.configHome, "fish", "conf.d") }]
}

function packageManagerPath(input: PackageManagerLocationInput) {
  if (!["darwin", "linux", "win32"].includes(input.platform)) throw new Error("package manager locations: unsupported platform")
  const path = input.platform === "win32" ? win32 : posix
  for (const key of ["home", "userDataPath", "configHome", "appData", "localAppData"] as const)
    if (typeof input[key] !== "string" || !path.isAbsolute(input[key])) throw new Error(`package manager locations: ${key} must be an absolute path`)
  for (const key of ["xdgCacheHome", "bunInstall"] as const)
    if (input[key] !== null && (typeof input[key] !== "string" || !path.isAbsolute(input[key]))) throw new Error(`package manager locations: ${key} must be an absolute path or null`)
  if (input.goInstallBin !== null && (typeof input.goInstallBin !== "string" || !path.isAbsolute(input.goInstallBin))) throw new Error("package manager locations: goInstallBin must be an absolute path or null")
  return path
}

/**
 * 渲染 profile —— 勘破 §8.2 的行(去掉 W10 / W19,见 WRITABLE_ROOT_IDS),参数已代入(不用 `(param …)`:sidecar 里 `sandbox_init` 不带
 * 参数表,而且把根写死进文本才能让「试编译的」与「apply 的」是同一串字节)。
 * 顺序、注释 id 与 §8.2 一致,便于对照;注释在编译期被剥离,不影响策略(§6.5 第 9 行实测)。
 */
export function renderProcessFenceProfile(input: ProcessFenceProfileInput): string {
  const ws = input.workspaces.map((w, i) => assertSeatbeltSafePath(w, `workspace[${i}]`))
  const userDataPath = assertSeatbeltSafePath(input.userDataPath, "userDataPath")
  const home = assertSeatbeltSafePath(input.roots.home, "HOME")
  const dataHome = assertSeatbeltSafePath(input.roots.dataHome, "XDG_DATA_HOME")
  const cacheHome = assertSeatbeltSafePath(input.roots.cacheHome, "XDG_CACHE_HOME")
  const stateHome = assertSeatbeltSafePath(input.stateHome, "XDG_STATE_HOME")
  const egressProxyPort = assertEgressProxyPort(input.egressProxyPort)
  const homeRe = regexLiteral(home)
  const { configFence, credentialStores } = seatbeltSafeFenceRules(input)

  const lines: string[] = [
    "(version 1)",
    "(allow default)",
    "(deny file-write*)",
    "(allow file-write*",
    ...ws.map((w) => `  (subpath "${w}")                                  ; W1`),
    ...(input.newPaths ?? []).map((path, i) => `  (subpath "${assertSeatbeltSafePath(path, `newPaths[${i}]`)}") ; NP5 本人批准的主目录下新路径`),
    ...(input.packageManagerCaches ?? []).map((rule) => `  (${rule.kind} ${rule.kind === "regex" ? "#" : ""}"${assertSeatbeltSafePath(rule.value, "package manager cache")}") ; W20`),
    ...(input.userWritableLocations ?? []).map((rule) => {
      if (rule.kind !== "regex") return `  (${rule.kind} "${assertSeatbeltSafePath(rule.value, "user writable location")}") ; W21`
      new RegExp(rule.value)
      if (/["\u0000-\u001f\u007f]/.test(rule.value)) throw new Error("process fence: invalid user writable pattern")
      return `  (regex #"${rule.value}") ; W21`
    }),
    `  (subpath "${userDataPath}")                             ; W3`,
    ...(stateHome === userDataPath ? [] : [`  (subpath "${join(stateHome, "opencode")}")               ; W3 (XDG_STATE_HOME)`]),
    `  (subpath "${join(dataHome, "opencode")}")               ; W4`,
    `  (subpath "${join(cacheHome, "opencode")}")               ; W5`,
    `  (regex #"^${homeRe}/\\.zsh_history")                       ; W8`,
    `  (subpath "${FENCE_TEMP_ROOTS.W11}")                               ; W11`,
    `  (subpath "${FENCE_TEMP_ROOTS.W12}")                       ; W12`,
    `  (literal "/dev/null") (literal "/dev/stdout") (literal "/dev/stderr")   ; W13`,
    `  (literal "/dev/tty") (regex #"^/dev/fd/")              ; W14`,
    `  (literal "/dev/ptmx") (regex #"^/dev/ttys")            ; W15`,
    ")",
    `(deny file-issue-extension generic-issue-extension mach-issue-extension iokit-issue-extension ipc-posix-issue-extension (extension-class "${WORKSPACE_WRITE_EXTENSION_CLASS}")) ; X2 围栏内五种方式都签不出本类`,
    // ── 网络行:`#1334` Q1.2 逐字(顺序、形状都不改;`network-bind` 按 Q1.1 是冗余的,但它是 bind() 语义的显式声明)
    "(deny network*)                                          ; N1 出网默认全拒(含 DNS 的 unix socket,Q2)",
    '(allow network-bind (local ip "localhost:*"))             ; N2 sidecar 自己的 HTTP 服务器要 bind',
    '(allow network-inbound (local ip "localhost:*"))          ; N3 …还要 accept —— 缺它 listen() EPERM(Q1.1)',
    `(allow network-outbound (remote ip "localhost:${egressProxyPort}"))     ; N4 唯一出口:loopback 上的策略代理(main 进程内)`,
    ...renderUnixListen(input.unixListen ?? []),
    ...renderConfigFence(input.homebrewFence),
    ...renderConfigFence(configFence),
    ...renderCredentialFence(credentialStores),
  ]
  return lines.join("\n") + "\n"
}

/** 受保护集与凭据存放点进 profile 之前逐条过同一道字面量校验(两份 profile 共用)。 */
function seatbeltSafeFenceRules(input: Pick<ProcessFenceProfileInput, "configFence" | "credentialStores">) {
  return {
    configFence: input.configFence.map((rule, i): ConfigFenceRule => {
      const via = rule.via?.length ? { via: rule.via.map((node) => assertSeatbeltSafePath(node, `configFence[${i}]`)) } : {}
      return rule.kind === "dat-files"
        ? { kind: "dat-files", dir: assertSeatbeltSafePath(rule.dir, `configFence[${i}]`), ...via }
        : { kind: rule.kind, path: assertSeatbeltSafePath(rule.path, `configFence[${i}]`), ...via }
    }),
    credentialStores: input.credentialStores.map((rule, i): CredentialStoreRule => ({ kind: rule.kind, path: assertSeatbeltSafePath(rule.path, `credentialStores[${i}]`) })),
  }
}

/**
 * DESIGN-local-plugin-install §4.16(R1-M3):市场 `source: command` 的查找子进程在 exec `/bin/sh` 之前由 `sandbox-exec` 套上这份 profile。
 * 普通文件访问照旧(查找工具要在它自己的目录里生成插件目录),不复制引擎的写目录白名单;保护面与引擎围栏同一权威:N1/N4 出网 + 受保护配置
 * 两块拒写 + 凭据 C1 两块,渲染函数与 renderProcessFenceProfile 共用,规则由同一计划器给出(含真实路径与上级节点)。
 */
export function renderCommandSourceProfile(input: Pick<ProcessFenceProfileInput, "egressProxyPort" | "configFence" | "credentialStores">): string {
  const egressProxyPort = assertEgressProxyPort(input.egressProxyPort)
  const { configFence, credentialStores } = seatbeltSafeFenceRules(input)
  return [
    "(version 1)",
    "(allow default)",
    "(deny network*)                                          ; N1 出网默认全拒",
    `(allow network-outbound (remote ip "localhost:${egressProxyPort}"))     ; N4 唯一出口:loopback 上的策略代理(main 进程内)`,
    ...renderConfigFence(configFence),
    ...renderCredentialFence(credentialStores),
  ].join("\n") + "\n"
}

/**
 * SPEC-engine-config-fence BR-01 / DESIGN §4.2:受保护集的两块拒写,写在 N4 之后 —— 显式规则后写者胜,所以它们之后不许再有任何文件写的放行。
 * 第一块是规则本身;第二块是每条规则锚点(dat-files 取 `dir/x`)的每一级上级目录,从父目录起到 `/` 之前,再接上它的 `via`(配置路径上的节点,
 * 实现期修订 2 B),去重,只冻结节点本身(目录里新建 / 改名 / 删文件照常;节点是软链时冻结的是链本身)。排版就是 processFenceWriteRules 的文法:表头在行首,收尾括号落在最后一条条目的行末,其后可带注释;上级目录块一行写完。
 */
function renderConfigFence(rules: readonly ConfigFenceRule[]): string[] {
  if (!rules.length) return []
  const entry = (rule: ConfigFenceRule) =>
    rule.kind === "dat-files" ? `(regex #"^${regexLiteral(rule.dir)}/[^/]+\\.[dD][aA][tT]$")` : `(${rule.kind} "${rule.path}")`
  const ancestors: string[] = []
  for (const rule of rules) {
    for (let node = dirname(rule.kind === "dat-files" ? join(rule.dir, "x") : rule.path); node !== dirname(node); node = dirname(node))
      if (!ancestors.includes(node)) ancestors.push(node)
    for (const node of rule.via ?? []) if (!ancestors.includes(node)) ancestors.push(node)
  }
  return [
    "(deny file-write*",
    ...rules.map((rule, i) => `  ${entry(rule)}${i === rules.length - 1 ? ")                                         ; CF 受保护配置" : ""}`),
    ...(ancestors.length ? [`(deny file-write* ${ancestors.map((node) => `(literal "${node}")`).join(" ")})      ; CF 上级目录节点`] : []),
  ]
}

/**
 * DESIGN-stored-credentials-fence §4.5 C1:凭据存放点拒读拒写一块,它们每一级上级目录(从父目录起到 `/` 之前,去重)拒写一块 —— 全文最后的文件规则
 * (显式规则后写者胜;P-08)。排版与受保护集同一种文法(processFenceWriteRules 认得:表头在行首,收尾括号落在最后一条条目的行末,其后可带注释;
 * 上级目录块一行写完)。存在性测试不拦(P-13)。
 */
function renderCredentialFence(rules: readonly CredentialStoreRule[]): string[] {
  if (!rules.length) return []
  const ancestors: string[] = []
  for (const rule of rules) for (let node = dirname(rule.path); node !== dirname(node); node = dirname(node)) if (!ancestors.includes(node)) ancestors.push(node)
  return [
    "(deny file-read* file-write*",
    ...rules.map((rule, i) => `  (${rule.kind} "${rule.path}")${i === rules.length - 1 ? ")                                         ; C1 凭据存放点" : ""}`),
    `(deny file-write* ${ancestors.map((node) => `(literal "${node}")`).join(" ")})      ; C1 上级目录节点`,
  ]
}

// ── 签发判定:这一代已经写得到哪里(只用来拒绝:签发、主进程代引擎写、不信任方向)──────────────────
//
// 运行期签发(process-fence-workspaces.ts)要先回答「这个目录在不在本代可写范围里」—— 在范围里的永不签发。答案只取 main
// 自己的知识:本代 apply 的那份 profile 正是本文件渲染的字节,这里把它的写规则解析回来(唯一来源,不另立清单),再加上本代已放行 /
// 正在放行的目录。不看 sidecar 的探针,也不看候选目录此刻在盘上的样子。放行块之后的拒写块(受保护配置集与它的上级目录块;
// DESIGN-stored-credentials-fence 的 C1 两块同一种排版)读成 deny。覆盖判定分三种问法(DESIGN-engine-config-fence §4.2、D20):
// "directory" / "file" 等于 seatbelt 的实际语义、不偏向任何一侧(编译后核对让两个方向的误判都被用户碰到);"reach" 只用于不信任方向,
// 偏向判「能写」。签发安全不靠这里的偏向:路径的任一上级分量能被本代或本运行里别的代作为节点改写就不签(process-fence-workspaces.ts 的 ancestorsRewritable,D22)。
// 解析不认识的写法一律抛,调用方按「覆盖」处理(本代不签发)。

export type ProcessFenceWriteRule = { kind: "subpath" | "literal" | "regex"; value: string }
export type ProcessFenceWriteRules = { allow: ProcessFenceWriteRule[]; deny: ProcessFenceWriteRule[] }

const WRITE_RULE = /\((subpath|literal) "([^"]*)"\)|\(regex #"([^"]*)"\)/g
/**
 * 渲染点写出的拒写表头(受保护集与上级目录块、C1 的上级目录块;C1 的读写块;N5 的 unlink 拒绝行)。必须在行首,后面紧跟空格或行尾。
 * unlink 只是写操作的一种,按「拒」记进 deny 偏向判「不覆盖」,那几个 /private/tmp 下的 socket 文件不会是签发对象。
 */
const DENY_HEADERS = ["(deny file-write*", "(deny file-read* file-write*", "(deny file-write-unlink"] as const
/** 通配操作 `file*`(含写)出现在任何 allow / deny 形式里:渲染点从不写它(审查 B 第 3 条)。 */
const WILDCARD_FILE_OPERATION = /\((?:allow|deny)(?:\s+[\w*-]+)*?\s+file\*(?=[\s)]|$)/

/**
 * 一段只由三种条目与空白组成的文本 ⇒ 条目;别的任何东西(过滤器、别的写法)或一条都没有 ⇒ 抛。`comment`:余下的文字可以是一个 `;` 注释
 * (放行块的条目行带 `; Wn`;路径里本身可以有 `;`,所以先去掉条目再看余下的)。拒写块的块体里不许注释。
 */
function writeRuleEntries(text: string, where: string, comment = false): ProcessFenceWriteRule[] {
  const found = [...text.matchAll(WRITE_RULE)]
  const rest = text.replace(WRITE_RULE, "").trim()
  if (!found.length || (rest && !(comment && rest.startsWith(";")))) throw new Error(`process fence: unrecognised file-write rule: ${where}`)
  return found.map((match) => {
    if (match[3] !== undefined) new RegExp(match[3]) // an invalid pattern throws here, not at decision time
    return match[3] !== undefined ? { kind: "regex" as const, value: match[3] } : { kind: match[1] as "subpath" | "literal", value: match[2]! }
  })
}

/** 从表头之后起,到括号配平处为止(只数 `"…"` 与 `#"…"` 之外的括号);返回块体、收尾所在行与收尾之后的余下文字。 */
function denyBlock(lines: readonly string[], start: number, header: string): { body: string; end: number; rest: string } {
  let depth = 1
  let body = ""
  for (let index = start; index < lines.length; index++) {
    const text = index === start ? lines[index]!.slice(header.length) : lines[index]!
    let quoted = false
    for (let at = 0; at < text.length; at++) {
      const char = text[at]
      if (quoted) {
        if (char === '"') quoted = false
      } else if (char === '"') quoted = true
      else if (char === "(") depth++
      else if (char === ")" && --depth === 0) return { body: body + text.slice(0, at), end: index, rest: text.slice(at + 1) }
    }
    if (quoted) throw new Error(`process fence: unterminated string in a file-write deny block: ${text}`)
    body += `${text}\n`
  }
  throw new Error(`process fence: unterminated ${header} block`)
}

/**
 * renderProcessFenceProfile 的严格逆。放行块:形状照旧(表头单独一行、条目带 `; Wn` 注释、`)` 单独一行),运行期项目通过同一可写块表达。
 * 放行块之后只认渲染点写出的拒写块 —— 表头在行首、恰为 `(deny file-write*` 或 `(deny file-read* file-write*`;条目只有
 * `(subpath "…")`、`(literal "…")`、`(regex #"…")`;块在引号外括号配平处结束,收尾括号可以落在最后一条条目的行末,其后只许 `;` 注释;
 * 整块写在一行同样合法;条目进 deny。第一个拒写块之后再出现任何文件写的放行(含 X1 行),或任何别的含 `file-write` 的行、表头、条目,都抛。
 * 通配操作 `file*` 也含写:写在 profile 任何位置都抛。只涉及读的规则不改写集,照旧忽略。
 */
export function processFenceWriteRules(profile: string): ProcessFenceWriteRules {
  const lines = profile.split("\n")
  const allow: ProcessFenceWriteRule[] = []
  const deny: ProcessFenceWriteRule[] = []
  let allowed = false
  let denied = false
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index]!
    if (WILDCARD_FILE_OPERATION.test(line)) throw new Error(`process fence: wildcard file operation (includes writes) the renderer never writes: ${line}`)
    const header = allowed ? DENY_HEADERS.find((candidate) => line.startsWith(candidate) && (line.length === candidate.length || line[candidate.length] === " ")) : undefined
    if (header) {
      const block = denyBlock(lines, index, header)
      const rest = block.rest.trim()
      if (rest && !rest.startsWith(";")) throw new Error(`process fence: unrecognised text after a file-write deny block: ${block.rest}`)
      deny.push(...writeRuleEntries(block.body, line))
      denied = true
      index = block.end
      continue
    }
    if (!line.includes("file-write")) continue
    if (!allowed && !line.includes("(allow file-write*")) continue // the global `(deny file-write*)` before the allow block
    if (denied) throw new Error(`process fence: file-write rule after the protected deny blocks: ${line}`)
    if (!line.includes("(allow file-write*")) throw new Error(`process fence: unrecognised file-write rule form: ${line}`)
    allowed = true
    if (line !== "(allow file-write*") throw new Error(`process fence: unrecognised file-write rule form: ${line}`)
    const end = lines.indexOf(")", index + 1)
    if (end < 0) throw new Error("process fence: unterminated (allow file-write* block")
    for (const entry of lines.slice(index + 1, end)) allow.push(...writeRuleEntries(entry, entry, true))
    index = end
  }
  return { allow, deny }
}

/**
 * The name APFS stores a path under: Unicode normalization (NFD) and full case folding, as measured on APFS (plan.md, slice
 * seven, fix verification): `σ`/`ς`/`Σ`, `µ`/`μ`, `ß`/`ss`/`ẞ`, `ﬁ`/`fi` and the Kelvin sign/`k` are one name each, dotless
 * `ı` stays its own. JS has no case fold: lowercase, then each character's upper → lower round trip (which lands `ς`, `µ`,
 * `ß`, `ﬁ` on their fold) except `ı`, which APFS does not fold. Two paths with the same key are the same entry.
 */
export function fenceNameKey(path: string): string {
  return path.normalize("NFD").toLowerCase().replace(/[^\u0131]/gu, (char) => char.toUpperCase().toLowerCase()).normalize("NFD")
}

/** A child name no render point writes (assertSeatbeltSafePath refuses control characters), so no literal or subpath names it. */
const CONTENTS_PROBE = "\u0001"

/**
 * 「本代围栏写得到吗」的唯一判据;kind 选问哪一种写(DESIGN-engine-config-fence §4.2、D20):
 * · "directory"(默认):这个已存在、已 realpath 的文件夹**里面**(任意深度)的写入落得了地 —— 等于把它下面两级渲染点写不出的名字
 *   (`\u0001`、`\u0001/\u0001`)都按 "file" 问(R4:只问一级时,只匹配一级的 regex 行的父目录,如 W21 的 `~/Library/pnpm`,会被误判)。
 *   subpath 放行、能匹配到下一级以下任意深度的 regex 放行算;literal 放行与只匹配一级的 regex(W21)只让那一级可写,不算;节点上的 literal
 *   deny(CF / C1 上级目录节点、R11 剩下的 via 父节点)只冻结节点,不扣;subpath deny、匹配到里面的 regex deny 照旧扣。还不存在的位置
 *   用 process-fence-plan.ts 的 plannedWriteCovered。
 * · "file":这一个写目标本身(节点):subpath 沿祖先匹配,literal / regex 只匹配目标本身。
 * · "reach":不信任方向 ——「围栏能不能动到这个位置」= 祖先上任何放行都算(含 literal / regex)、节点 literal deny 只在其下没有拒写
 *   规则时扣(1dd5094c58 的判法)∪ "directory"。只用来决定**不信任**某个位置(容器 App、App 包、cargo 缓存),偏向判「能写」。
 * "directory" 与 "file" 等于 seatbelt 的实际语义,不偏向任何一侧(server.ts 的编译后核对让两个方向的误判都被用户碰到);签发安全由
 * process-fence-plan.ts 的 fenceWritesAnyComponent 判。按 APFS 折叠(fenceNameKey):大小写与 Unicode 规范化不同的写法是同一个名字。
 * 纯判定,不抛。
 */
export function processFenceRulesCover(rules: ProcessFenceWriteRules, path: string, kind: "directory" | "file" | "reach" = "directory"): boolean {
  if (kind === "directory") return [1, 2].every((depth) => processFenceRulesCover(rules, join(resolve(path), ...Array<string>(depth).fill(CONTENTS_PROBE)), "file"))
  const chain = [resolve(path)]
  while (chain.at(-1) !== dirname(chain.at(-1)!)) chain.push(dirname(chain.at(-1)!))
  const hits = (rule: ProcessFenceWriteRule, node: string) =>
    rule.kind === "regex"
      ? [node, node.normalize("NFC"), node.normalize("NFD")].some((spelled) => new RegExp(rule.value, "i").test(spelled))
      : fenceNameKey(resolve(rule.value)) === fenceNameKey(node)
  if (kind === "file") {
    const matches = (rule: ProcessFenceWriteRule) => rule.kind === "subpath" ? chain.some((node) => hits(rule, node)) : hits(rule, chain[0]!)
    return rules.allow.some(matches) && !rules.deny.some(matches)
  }
  const nodeOnly = fenceDenyBeneath(rules, chain[0]!)
  const reaches = chain.some((node) => rules.allow.some((rule) => hits(rule, node))) && !rules.deny.some((rule) => (rule.kind === "literal" ? !nodeOnly && hits(rule, chain[0]!) : chain.some((node) => hits(rule, node))))
  return reaches || processFenceRulesCover(rules, path, "directory")
}

/**
 * 有没有一条拒写规则落在 path **之下**(D23 的 frozenOnly 与上面 "reach" 的 nodeOnly 共用这一个表达式)。regex 规则取
 * regexLiteralPrefix 给的字面前缀;不以 `^` 锚定的 regex 前缀为 "",不算在下面 —— 少算只会让节点留在 protected,方向保守。
 * 纯判定,不抛。
 */
export function fenceDenyBeneath(rules: ProcessFenceWriteRules, path: string): boolean {
  const inside = `${fenceNameKey(resolve(path))}/`
  return rules.deny.some((rule) => fenceNameKey(rule.kind === "regex" ? regexLiteralPrefix(rule.value) : resolve(rule.value)).startsWith(inside))
}

/**
 * DESIGN-connector-local-reach C4 (B-6): whether the fence's write rules reach an app bundle — what decides that neither the
 * app's endpoints nor its card name come from it. A rule reaches it when it covers the bundle or an ancestor (which could
 * replace it), or any path inside it (its Info.plist, its executable; Codex round 1, 3). A regex rule reaches it when the
 * literal prefix every match starts with could lead into the bundle.
 */
export function processFenceRulesReachBundle(rules: ProcessFenceWriteRules, bundle: string): boolean {
  if (processFenceRulesCover(rules, bundle, "reach")) return true
  const inside = fenceNameKey(resolve(bundle)) + "/"
  return rules.allow.some((rule) => {
    if (rule.kind === "regex") {
      const prefix = fenceNameKey(regexLiteralPrefix(rule.value))
      return prefix.startsWith(inside) || inside.startsWith(prefix)
    }
    const target = resolve(rule.value)
    return fenceNameKey(target).startsWith(inside) && processFenceRulesCover(rules, target, rule.kind === "literal" ? "file" : "reach")
  })
}
/** The literal text every match of an anchored rule regex starts with (`^/a/\\.b/[^/]+` → `/a/.b/`); unanchored ⇒ "" (anything). */
function regexLiteralPrefix(pattern: string): string {
  if (!pattern.startsWith("^")) return ""
  let prefix = ""
  let at = 1
  while (at < pattern.length) {
    const char = pattern[at]!
    if (char === "\\") {
      const next = pattern[at + 1]
      // `\d`, `\w`, … are classes, not literals.
      if (next === undefined || /[A-Za-z0-9]/.test(next)) break
      prefix += next
      at += 2
      continue
    }
    if (".*+?()[]{}|$^".includes(char)) break
    prefix += char
    at += 1
  }
  // A `*`, `?` or `{0,…}` after the last literal makes that character optional.
  const after = pattern[at]
  return after !== undefined && "*?{".includes(after) ? prefix.slice(0, -1) : prefix
}

// ── W1:启动时并集 ────────────────────────────────────────────────────────────────
//
// U2 裁决(`#1317`)定了「取并集、封顶、按最近使用序」,把 K 与排序留给了本票。这里定的规则:
//
//   1. `~/code-puppy` 恒在集合首位(ADR-025 默认对话目录;renderer 重载后的启动草稿恒落在它上面,
//      不在集合里 = 每次重启后落地即不可写)。
//   2. 其后按 `tabs.recent.key` 指向的那个目录 → `tabs` 数组顺序(draft tab 的裸 directory)→
//      `tabs.info` 的插入顺序(session tab 的 directory)。`tabs.recent` 是 store 里唯一的「最近」
//      信号(tabs.tsx:67),数组顺序是 tab 栏顺序 —— 没有更细的 LRU,本票不造一个。
//   3. 只认本地引擎的 tab(`server === "sidecar"`,与 catalog-liveness.ts 同一判据):wsl:/ssh:/URL
//      的目录属于别的引擎,本围栏罩不到它们。
//   4. 只收**绝对路径且盘上存在的目录**。不存在的路径编译得过(U2 §2.2 pad 臂),但它们是历史垃圾
//      (本机真实读数里就有一条 `$TMPDIR` 下的旧测试目录),白占字节;不代建(ADR-025「绝不代建」)。
//   5. 排除 `/`、HOME、HOME 的任何祖先。放行 HOME = 没有围栏(U2 §4 表「不定价」的那一行)。
//      用户若真把家目录当项目打开,走披露面(基线 §五 子票 4),不靠放宽。
//   5b. 排除与**应用状态根**(`<appData>/codepuppy-state`,三个 env 根与 CAS 的父目录)相关的候选:同一路径、
//      在它之内、或包含它(`#1390`)。比较在 **realpath 之后**按 device + inode 沿祖先链做(APFS 大小写不敏感,`~/LIBRARY/application support` 词法
//      比不出来;软链、`/System/Volumes/Data` 拼写同理);realpath 拿不到(ENOENT 等)⇒ 不合格,**不退回词法放行**。这是 `#1390` 的第一步:候选那时还来自
//      `opencode.global.dat`(W3 之下,**被围栏的引擎树自己写得了**),一条伪造的 draft 记录就能在下次启动把
//      `~/Library/Application Support` 放进可写集。第二步(`#1394`,见 5c)把清单本身搬出了围栏可写处;本条留着做第二道闸 ——
//      真源就算被写坏,状态根也进不来。
//   5c. 候选**从哪来**(`#1394`):不再是 store,而是 `<appData>/codepuppy-state/fence-workspaces/<env>.json` —— 与三个 env 根、
//      `cas/` 同级,不在任何可写根之下,只有 main 写(process-fence-workspaces.ts:首次启动从 store 播种一次,之后只经
//      renderer → store-set IPC → main 更新;boot 时「store 里有、真源里没有」的目录本会话检疫,renderer 原样写回也进不了)。
//      本函数只吃一个 `candidates` 列表,不知道也不该知道它从哪个文件来;`workspaceCandidatesFromStore` 留在本文件是给
//      **写入侧**用的(真源里的顺序 = 它给出的顺序),planner 不再调它。
//   6. 去重后取前 K = MAX_WORKSPACES(32)。本机真实读数 99 个 tab 收敛成 5 个目录(U2 §2.3),
//      32 是 6 倍余量;它不是字节上限(那道墙在 65 535 字节且单位没有精确刻画),只是让试编译的
//      循环有界、日志可读。字节上限由 trimUntilCompiles 用真编译器判(process-fence-compile.ts)。
export const MAX_WORKSPACES = 32

export const LOCAL_SIDECAR_SERVER_KEY = "sidecar"

/** Renderer tab store read by the workspace union (`opencode.global.dat` with the three tab keys). */
export const GLOBAL_RENDERER_STORE = "opencode.global.dat"
export const TABS_KEY = "tabs"
export const TABS_RECENT_KEY = "tabs.recent"
export const TABS_INFO_KEY = "tabs.info"

export type WorkspaceUnionSources = {
  /** `opencode.global.dat` 的 `tabs`(JSON 字符串或裸数组)。 */
  tabs: unknown
  /** `opencode.global.dat` 的 `tabs.recent`。 */
  recent: unknown
  /** `opencode.global.dat` 的 `tabs.info`。 */
  info: unknown
}

export type WorkspaceUnionInput = {
  /**
   * `#1394`:工作区候选(绝对路径,顺序即优先级 —— 裁剪从尾丢),由 planner 从围栏写不到的真源读来
   * (process-fence-workspaces.ts);**不是** store 的三个键。规则 4 / 5 / 5b 仍逐条过。
   */
  candidates: readonly string[]
  /** `~/code-puppy`(codepuppyUserWorkspaceDir());调用方负责 ensureUserWorkspaceDir。 */
  defaultWorkspace: string
  homeDir: string
  /** 盘上是否为目录(fs.statSync(p).isDirectory());调用方注入,便于测试。 */
  isDirectory: (p: string) => boolean
  /**
   * `#1390`:应用状态根 `<appData>/codepuppy-state`(codepuppy-environment.ts 的 casBaseRoot —— 三个 env 根与 CAS 的父目录)。
   * 与它相关的候选一律排除(规则 5b)。由 server.ts 从冻结的环境快照取来传入;本模块不解析它。
   */
  appStateRoot: string
  /**
   * SPEC-engine-config-fence BR-05 / DESIGN §4.3:受保护配置集里的目录位置(含软链位置的真实目标)—— 计划器渲染进 profile 的同一份;
   * 本运行尚未计划时由同一个位置清单按主进程环境现算(server.ts 的 currentConfigFenceRoots);非 darwin 为空。每次判定都调一次。
   * 与其中某个根是同一对象或在其内的候选不合格(原因 protected-config);包含它们的照常(末尾的拒写块盖过新增项目范围)。
   */
  configFenceRoots: () => readonly string[]
  /**
   * `#1390`:路径归一(生产 = `fenceRealpath`,它内部用 `fs.realpathSync.native`;D21)。**必须是 native**:Electron 内嵌 node(实测 v24.15.0,
   * electron 42.3.3)与 node 22 的 JS 实现 `fs.realpathSync` 只解软链、**不归一大小写**,`LIBRARY/application support`
   * 原样返回;`.native` 走 libc realpath(3),在 APFS 上给出盘上的真实大小写。bun 的两种都归一,所以只在 bun 里测
   * 测不出这个差别 —— 生产接线不许换成 JS 版。抛出(ENOENT 等)⇒ 不合格,不退回词法路径放行。
   */
  realpath: (p: string) => string
  /** Test filesystem metadata; production uses statSync with bigint identities. */
  stat?: (p: string) => { dev: number | bigint | string; ino: number | bigint | string }
  maxWorkspaces?: number
}

export type WorkspaceExclusion = { directory: string; reason: string }
/** `candidates` = 去重后的绝对路径候选数(含被排除的),给日志用。 */
export type WorkspaceUnion = { selected: string[]; excluded: WorkspaceExclusion[]; candidates: number }

function parseStoreValue(raw: unknown): unknown {
  if (typeof raw === "string") {
    try {
      return JSON.parse(raw)
    } catch {
      return undefined
    }
  }
  if (raw !== null && typeof raw === "object") return raw
  return undefined
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === "object" && !Array.isArray(v)
}

/**
 * 按 store 形状取出候选目录,保持「最近 → tab 栏顺序 → info 顺序」。
 * `#1394` 起只有**写入侧**调它(process-fence-workspaces.ts 把 renderer 经 IPC 报上来的 tab 状态变成真源里的清单);
 * planner 不再直接吃 store —— 那份文件在 W3 之下,被围栏的引擎树写得了。
 */
export function workspaceCandidatesFromStore(sources: WorkspaceUnionSources): string[] {
  const out: string[] = []
  const tabs = parseStoreValue(sources.tabs)
  const info = parseStoreValue(sources.info)
  const recent = parseStoreValue(sources.recent)
  const infoDir = (key: string): string | undefined => {
    if (!isRecord(info)) return undefined
    const entry = info[key]
    return isRecord(entry) && typeof entry.directory === "string" ? entry.directory : undefined
  }
  const draftDir = (draftID: string): string | undefined => {
    if (!Array.isArray(tabs)) return undefined
    const draft = tabs.find((t) => isRecord(t) && t.type === "draft" && t.draftID === draftID)
    return isRecord(draft) && draft.server === LOCAL_SIDECAR_SERVER_KEY && typeof draft.directory === "string" ? draft.directory : undefined
  }
  // ① 最近的那个 tab
  if (isRecord(recent) && typeof recent.key === "string" && recent.key.length) {
    const key = recent.key
    if (key.startsWith("draft:")) {
      const d = draftDir(key.slice("draft:".length))
      if (d) out.push(d)
    } else if (key.startsWith(`${LOCAL_SIDECAR_SERVER_KEY}\n`)) {
      const d = infoDir(key)
      if (d) out.push(d)
    }
  }
  // ② tab 栏顺序:draft tab 带裸 directory;session tab 经 info 查
  if (Array.isArray(tabs)) {
    for (const t of tabs) {
      if (!isRecord(t)) continue
      if (t.type === "draft") {
        if (t.server === LOCAL_SIDECAR_SERVER_KEY && typeof t.directory === "string") out.push(t.directory)
        continue
      }
      // 现行窗口外壳(renderer/stores/tabs.tsx)的会话页签自带目录。
      if (t.type === "session" && t.server === LOCAL_SIDECAR_SERVER_KEY && typeof t.directory === "string") {
        out.push(t.directory)
        continue
      }
      if (typeof t.server === "string" && t.server === LOCAL_SIDECAR_SERVER_KEY && typeof t.sessionID === "string") {
        // session tabKey = `${server}\n${sessionHref}`(app/src/context/tabs.tsx);这里不重算 href,
        // 而是让 ③ 按 info 的插入顺序兜住 —— 少一条 LRU 精度,不手写别人的 key 文法。
        continue
      }
    }
  }
  // ③ info 里全部本地引擎的 session tab
  if (isRecord(info)) {
    for (const [key, entry] of Object.entries(info)) {
      if (!key.startsWith(`${LOCAL_SIDECAR_SERVER_KEY}\n`)) continue
      if (isRecord(entry) && typeof entry.directory === "string") out.push(entry.directory)
    }
  }
  return out
}

export type WorkspaceDirectoryInput = Pick<WorkspaceUnionInput, "homeDir" | "appStateRoot" | "configFenceRoots" | "realpath" | "isDirectory" | "stat">

export type WorkspaceDirectoryCheck =
  | { eligible: true; directory: string }
  /** `missing`: the path cannot be resolved right now (e.g. an unmounted volume) — unknown, not "elsewhere". */
  | { eligible: false; reason: "home-or-app-state" | "protected-config" | "not-a-directory"; detail: string; missing?: true }

/** APFS Data volume. Electron Node's realpath(3) keeps this spelling for firmlinked paths (`/Users/...`). */
const DATA_VOLUME = "/System/Volumes/Data"

/** The identity spelling below: the `realpath` result, the Data-volume spelling collapsed only onto the same device + inode. */
export function canonicalWorkspacePath(input: Pick<WorkspaceDirectoryInput, "realpath" | "stat">, path: string): string {
  const stat = input.stat ?? ((p: string) => statSync(p, { bigint: true }))
  const directory = resolve(input.realpath(path))
  if (directory !== DATA_VOLUME && !directory.startsWith(`${DATA_VOLUME}/`)) return directory
  const plain = directory.slice(DATA_VOLUME.length) || "/"
  try {
    const [real, other] = [stat(directory), stat(plain)]
    return `${real.dev}:${real.ino}` === `${other.dev}:${other.ino}` ? plain : directory
  } catch {
    return directory // The other spelling does not exist: nothing to collapse.
  }
}

/**
 * D21: the one spelling of every path rendered into the profile or compared with its rule text — `canonicalWorkspacePath`
 * over `realpath` (seatbelt matches only the plain spelling of a firmlinked path; Electron's realpath keeps the Data-volume
 * one). Idempotent; realpath errors propagate; a stat error keeps the realpath result. Callers that already resolved the
 * path pass `(x) => x` and only the spelling changes.
 */
export function fenceRealpath(path: string, realpath: (path: string) => string = realpathSync.native): string {
  return canonicalWorkspacePath({ realpath }, path)
}

/**
 * The one identity / validity rule (INT-safety R7/R8) behind explicit-open registration, W1 selection,
 * start-time seeding, quarantine and the runtime grant.
 *  - Identity = the `realpath` result, with the Data-volume spelling collapsed only when the plain
 *    spelling names the same device + inode.
 *  - Protected relations (HOME, an ancestor of it, `/`, the app-state root, inside it or containing it; then a
 *    protected engine-configuration location or inside it — `protected-config`, SPEC-engine-config-fence BR-05)
 *    compare device + inode along ancestor chains, never string prefixes: `/System/Volumes/Data/Users/<me>`
 *    is refused exactly like HOME.
 *  - `open`: the identity now (an explicit open, the default workspace, a literal path seen first).
 *    `stored` = stillSelf: a stored identity stays valid only while it still resolves to itself and is a
 *    directory; otherwise it is excluded (the caller logs it), never re-pointed at its new target. A path that
 *    cannot be resolved now is `missing`: never eligible now, but a stored entry is not dropped for it.
 * Synchronous by contract (design §4). Every call re-resolves; a caller that caches literal paths owns it.
 */
export function checkWorkspaceDirectory(input: WorkspaceDirectoryInput, raw: string, mode: "open" | "stored" | "application" = "open"): WorkspaceDirectoryCheck {
  if (!raw || !isAbsolute(raw)) return { eligible: false, reason: "not-a-directory", detail: "not an absolute path" }
  const stat = input.stat ?? ((path: string) => statSync(path, { bigint: true }))
  const objectId = (path: string) => {
    const meta = stat(path)
    return `${meta.dev}:${meta.ino}`
  }
  const sameObject = (a: string, b: string) => {
    try {
      return objectId(a) === objectId(b)
    } catch {
      return false // The other spelling does not exist: nothing to collapse or to add.
    }
  }
  const canonical = (path: string) => canonicalWorkspacePath({ realpath: input.realpath, stat }, path)
  const chain = (path: string) => {
    const out = [path]
    while (out.at(-1) !== dirname(out.at(-1)!)) out.push(dirname(out.at(-1)!))
    return out
  }
  // A protected directory and every ancestor, also along its Data-volume spelling: `/System/Volumes/Data`
  // contains HOME through the firmlink although its inode is not `/`'s. A protected root that is not on
  // disk is represented by its nearest existing ancestor (anything there would contain it).
  const protectedIds = (path: string) => {
    let base = resolve(path)
    for (;;) {
      try {
        base = canonical(base)
        break
      } catch (error) {
        if (base === dirname(base)) throw error
        base = dirname(base)
      }
    }
    const alias = resolve(`${DATA_VOLUME}${base}`)
    return new Set([...chain(base), ...(sameObject(base, alias) ? chain(alias) : [])].map(objectId))
  }
  let directory: string
  try {
    directory = canonical(raw)
  } catch {
    return { eligible: false, reason: "not-a-directory", detail: "not on disk now", missing: true }
  }
  try {
    const self = objectId(directory)
    if (protectedIds(input.homeDir).has(self))
      return { eligible: false, reason: "home-or-app-state", detail: "would put HOME inside the writable set (fence would be void)" }
    let state: string | undefined
    try {
      state = canonical(input.appStateRoot)
    } catch {
      // Not on disk yet: nothing can be inside it; containing it is checked through its ancestors below.
    }
    const stateId = state === undefined ? undefined : objectId(state)
    // Main validates its fixed W3 application anchor through the same HOME/config identity checks.
    // It contains state/ by construction; that relation still excludes all user workspace candidates.
    if (mode !== "application" && (protectedIds(input.appStateRoot).has(self) || (stateId !== undefined && chain(directory).some((entry) => objectId(entry) === stateId))))
      return {
        eligible: false,
        reason: "home-or-app-state",
        detail: `related to the app state root ${state ?? resolve(input.appStateRoot)} (same path, inside it, or contains it)` +
          (directory === resolve(raw) ? "" : ` (resolves to ${directory})`) +
          " — the fence's own state must never be a workspace (#1390)",
      }
    // After the HOME / app-state relations (a folder inside the state root keeps that reason and sentence): the same object
    // as a protected configuration location, or inside it. A root that is not on disk has nothing inside it.
    for (const root of input.configFenceRoots()) {
      let rootId: string
      try {
        rootId = objectId(canonical(root))
      } catch {
        continue
      }
      if (chain(directory).some((entry) => objectId(entry) === rootId))
        return {
          eligible: false,
          reason: "protected-config",
          detail: `inside the protected engine configuration location ${root}` + (directory === resolve(raw) ? "" : ` (resolves to ${directory})`),
        }
    }
    if (mode === "stored" && directory !== resolve(raw))
      return { eligible: false, reason: "not-a-directory", detail: `stored workspace identity no longer resolves to itself (now ${directory})` }
    if (input.isDirectory(directory)) return { eligible: true, directory }
  } catch {
    // Missing / unreadable now ⇒ not eligible now. No lexical fallback ever grants a path.
  }
  return { eligible: false, reason: "not-a-directory", detail: "not a directory on disk" }
}

/** 并集选择(规则见上)。返回值里 `excluded` 逐条给理由,给 main 日志用。 */
export function selectWorkspaceUnion(input: WorkspaceUnionInput): WorkspaceUnion {
  const max = input.maxWorkspaces ?? MAX_WORKSPACES
  const selected: string[] = []
  const excluded: WorkspaceExclusion[] = []
  const seen = new Set<string>()
  const candidates = [input.defaultWorkspace, ...input.candidates]
  for (const [index, raw] of candidates.entries()) {
    if (typeof raw !== "string" || !isAbsolute(raw)) {
      excluded.push({ directory: String(raw), reason: "not an absolute path" })
      continue
    }
    const dir = resolve(raw)
    if (seen.has(dir)) continue
    seen.add(dir)
    // The default workspace is configuration, resolved now. Every truth entry is a stored identity:
    // stillSelf, so an entry later replaced by a symlink is excluded rather than following it.
    const candidate = checkWorkspaceDirectory(input, dir, index === 0 ? "open" : "stored")
    if (!candidate.eligible) {
      excluded.push({ directory: dir, reason: candidate.detail })
      continue
    }
    if (selected.includes(candidate.directory)) continue
    if (selected.length >= max) {
      excluded.push({ directory: dir, reason: `beyond MAX_WORKSPACES=${max}` })
      continue
    }
    selected.push(candidate.directory)
  }
  return { selected, excluded, candidates: seen.size }
}

// ── 试编译封顶 ───────────────────────────────────────────────────────────────────
//
// seatbelt 编译有一道硬墙:`data object length … exceeds maximum (65535)`,单位是编译后数据对象的
// 字节,**没有精确刻画**(220 字符 × 340 条 = 74 513 B 仍通过而工具报 76 413;U2 §6)。所以不许靠算:
// 用**真编译器**试一次,失败就从并集尾部丢一个工作区再试,直到通过;丢到只剩 `~/code-puppy`(并集首位,
// 不可丢)仍失败 ⇒ 抛出 —— 这是 fail-closed 到「引擎不起」的那一档,而不是「少放几个工作区」。
//
// ── 归因(REQ-137 `#1337`,`#1334` Q5 末节)────────────────────────────────────────────
// 裁剪只丢工作区,网络行不可丢。所以**只有**编译器报的是那道字节墙(`exceeds maximum`)时,丢工作区才可能
// 有用;别的失败(语法坏了、根路径异常 —— 比如把老勘破 §1.1 已证不存在的 `(remote host …)` 写进网络行)
// 丢光工作区也编不过,却会抛出「最小可写集都编不过(4 dropped, 5 attempts)」,把运维指向并集大小。
// 因此第一次失败若不是字节墙 ⇒ **一个工作区都不丢**,当场抛,消息点名「这不是并集大小的问题」。
// `exceeds maximum` 这个原文由 process-fence-compile.test.ts 对着真 /usr/bin/sandbox-exec 钉住(已知撞墙的
// profile 必须报它),不是这里猜的。

export type TrialCompile = (profile: string) => { ok: true } | { ok: false; reason: string }

export type TrimResult = {
  profile: string
  workspaces: string[]
  /** 留下的本人批准新路径(design v7 NP5;它们排在 W1 之后,先于工作区被裁)。 */
  newPaths: string[]
  /** 因编译失败被丢掉的新路径与工作区(尾部起),按丢弃顺序。 */
  dropped: string[]
  /** 试编译次数(≥ 1)。 */
  attempts: number
  /** 最后一次失败原因(仅当 dropped 非空时有意义)。 */
  lastFailure?: string
}

/** libsandbox 撞 65535 字节墙时的原文片段(process-fence-compile.test.ts 对真编译器钉住)。 */
export const COMPILE_BYTE_WALL = /exceeds maximum/

export function trimUntilCompiles(
  input: Omit<ProcessFenceProfileInput, "workspaces"> & { workspaces: readonly string[] },
  compile: TrialCompile,
): TrimResult {
  const workspaces = [...input.workspaces]
  const newPaths = [...(input.newPaths ?? [])]
  const dropped: string[] = []
  let attempts = 0
  let lastFailure: string | undefined
  for (;;) {
    const profile = renderProcessFenceProfile({ ...input, workspaces, newPaths })
    attempts++
    const result = compile(profile)
    if (result.ok) return { profile, workspaces, newPaths, dropped, attempts, lastFailure }
    lastFailure = result.reason
    if (!COMPILE_BYTE_WALL.test(result.reason)) {
      // 不是字节墙 ⇒ 丢工作区救不了,别把运维指向并集大小。
      throw new Error(
        `process fence profile does not compile, and the compiler error is not the 65535-byte data-object wall — dropping workspaces cannot fix it, so none were dropped (${workspaces.length} workspace${workspaces.length === 1 ? "" : "s"}, ${dropped.length} dropped, ${attempts} attempt${attempts === 1 ? "" : "s"}): ${result.reason}`,
      )
    }
    if (workspaces.length <= 1 && newPaths.length === 0) {
      throw new Error(
        `process fence profile does not compile even with the minimum writable set (${workspaces.length} workspace, ${dropped.length} dropped, ${attempts} attempts): ${result.reason}`,
      )
    }
    // The tail of the allow block goes first: approved new paths (after W1), then the carried end of W1.
    dropped.push(newPaths.length ? newPaths.pop()! : workspaces.pop()!)
  }
}
