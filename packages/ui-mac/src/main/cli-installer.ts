// 命令行入口(spec 设置保留表「LibreOffice / 语音 / CLI」一行:不丢 CLI 可达能力;design §4.6 RuntimesService)。
//
// 本版本的引擎嵌在 app 里(ADR-047 决策 3),没有单独的命令行二进制;runAsNode fuse 关着,app 本身也不能当 Node 跑。所以「命令行工具」
// 能诚实给出的就是一个打开 Code Puppy 的命令:`~/.local/bin/codepuppy`(用户可写,不要 sudo)。
//   codepuppy           打开 Code Puppy
//   codepuppy <目录>    在 Code Puppy 里打开这个目录(既有的打开项目深链,经 deep-link 队列,与系统打开深链同一条路)
// 只装在 macOS 安装版上:开发版的可执行文件是裸 electron,装上也打不开 app。已存在但不是本程序写的文件一律不覆盖。
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { deepLinkFor } from "../shared/route-manifest"

export const CLI_COMMAND = "codepuppy"
const MARKER = "# codepuppy-cli launcher v1"

export type CliState =
  | { state: "ready"; path: string; onPath: boolean }
  | { state: "missing"; repair: boolean; detail?: string }
  | { state: "blocked"; path: string }
  | { state: "unsupported"; detail: string }

/** 可执行文件所在的 `.app` 包;不在 `.app` 里(开发版、Windows)⇒ undefined。 */
export function appBundleOf(executable: string): string | undefined {
  const marker = ".app/Contents/MacOS/"
  const at = executable.indexOf(marker)
  return at < 0 ? undefined : executable.slice(0, at + ".app".length)
}

const quote = (value: string) => `'${value.replace(/'/g, `'\\''`)}'`

/** 打开项目深链里目录参数之前的部分,取自路由清单(深链的 scheme 与查询形状只有清单一份)。 */
function openProjectLinkPrefix(): string {
  const sample = "/codepuppy-cli-dir"
  const link = deepLinkFor.openProject(sample)
  const encoded = encodeURIComponent(sample)
  if (!link.endsWith(encoded)) throw new Error(`open-project deep link no longer ends with its directory: ${link}`)
  return link.slice(0, -encoded.length)
}

/** 启动脚本正文。目录逐字节转成 %XX(decodeURIComponent 能还原任意字节),不依赖 shell 的 locale。 */
export function launcherScript(bundle: string): string {
  return [
    "#!/bin/sh",
    MARKER,
    `APP=${quote(bundle)}`,
    'if [ "$#" -eq 0 ]; then exec /usr/bin/open -a "$APP"; fi',
    'DIR=$(cd -- "$1" 2>/dev/null && pwd -P) || { echo "codepuppy: not a directory: $1" >&2; exit 1; }',
    "ENCODED=$(printf '%s' \"$DIR\" | /usr/bin/od -An -v -tx1 | /usr/bin/tr -d ' \\n' | /usr/bin/sed 's/../%&/g')",
    `exec /usr/bin/open -a "$APP" "${openProjectLinkPrefix()}$ENCODED"`,
    "",
  ].join("\n")
}

export function createCliInstaller(deps: { platform: NodeJS.Platform; executable: () => string; home?: () => string; pathEnv?: () => string | undefined }) {
  const home = deps.home ?? os.homedir
  const target = () => path.join(home(), ".local", "bin", CLI_COMMAND)
  const bundle = () => (deps.platform === "darwin" ? appBundleOf(deps.executable()) : undefined)

  const read = (file: string) => {
    try {
      return fs.readFileSync(file, "utf8")
    } catch {
      return undefined
    }
  }

  function state(): CliState {
    if (deps.platform !== "darwin") return { state: "unsupported", detail: "命令行入口只在 macOS 上提供" }
    const app = bundle()
    if (!app) return { state: "unsupported", detail: "开发版不安装命令行入口" }
    const file = target()
    const text = read(file)
    if (text === undefined) return fs.existsSync(file) ? { state: "blocked", path: file } : { state: "missing", repair: false }
    if (!text.split("\n").includes(MARKER)) return { state: "blocked", path: file }
    let executable = false
    try {
      fs.accessSync(file, fs.constants.X_OK)
      executable = true
    } catch {
      /* 失去执行位:修复即可。 */
    }
    if (text !== launcherScript(app) || !executable) return { state: "missing", repair: true, detail: "命令行入口指向的不是当前安装的 Code Puppy" }
    const dir = path.dirname(file)
    const onPath = (deps.pathEnv?.() ?? process.env.PATH ?? "").split(path.delimiter).some((entry) => path.resolve(entry) === dir)
    return { state: "ready", path: file, onPath }
  }

  /** 写入(或修复)启动脚本,返回它的路径。占用的同名文件不是本程序写的 ⇒ 抛,不覆盖。 */
  function install(): string {
    const current = state()
    if (current.state === "unsupported") throw new Error(current.detail)
    if (current.state === "blocked") throw new Error(`${current.path} 已被别的程序占用,没有覆盖`)
    const file = target()
    fs.mkdirSync(path.dirname(file), { recursive: true })
    const temp = `${file}.${process.pid}.tmp`
    fs.writeFileSync(temp, launcherScript(bundle()!), { mode: 0o755 })
    fs.chmodSync(temp, 0o755)
    fs.renameSync(temp, file)
    return file
  }

  return { state, install, target }
}

export type CliInstaller = ReturnType<typeof createCliInstaller>

/** 主进程里唯一的一份:`process.execPath` 在 Electron 主进程里就是 app 的可执行文件(与 app.getPath("exe") 同值)。 */
export const cliInstaller = createCliInstaller({ platform: process.platform, executable: () => process.execPath })
