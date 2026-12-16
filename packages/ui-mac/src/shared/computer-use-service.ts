// 桌面操控(SPEC-computer-use / DESIGN-computer-use §4)的唯一声明:随包服务的名字、命令模板与随包文件位置。
// 纯声明叶:运行期零 import(bundled-runtimes.manifest.ts 在 plain node 下装载它;main、ext、构建脚本与测试都从这里取)。
import type { ExtensionRuntimeSnapshotV1 } from "./extension-runtime-snapshot"

/** §4.1:声明 ID 与 MCP 名统一为同一个值(引擎侧工具名前缀 `codepuppy-computer-use_`)。 */
export const COMPUTER_USE_DECLARATION_ID = "codepuppy-computer-use"
export const COMPUTER_USE_MCP_NAME = "codepuppy-computer-use"
/** `package:computer-use` 的随包定位符(内核 BUNDLED_LOCATOR_KERNEL_REVISION 的键)。 */
export const COMPUTER_USE_LOCATOR = "cua-mcp"
export const COMPUTER_USE_PACKAGE_ID = "package:computer-use"

/** §4.1:三段式固定命令模板;引擎按 codepuppy-first-party-mcp.ts 的通用槽展开与核对。 */
export const COMPUTER_USE_SERVICE_COMMAND = [
  "{codepuppyNode}",
  "{codepuppyResources}/cua-mcp/server.js",
  "{workspace}",
] as const

/**
 * `package:computer-use` 已安装且其服务条目启用(未熔断):守护宿主只在此时执行调用,身份文件只在此时写桌面操控能力。
 * 判据是 main 已提交的运行时快照(唯一来源)。
 */
export function computerUseEnabled(snapshot: Pick<ExtensionRuntimeSnapshotV1, "packages"> | undefined): boolean {
  return (snapshot?.packages ?? []).some((pkg) =>
    pkg.packageId === COMPUTER_USE_PACKAGE_ID && pkg.provider === "bundled" &&
    pkg.entries.some(({ entry, enabled, tripped }) => enabled && !tripped && entry.kind === "mcp" && entry.sourceName === COMPUTER_USE_MCP_NAME),
  )
}

/** 资源根下的两个目录:桥接服务与随包原生运行时。 */
export const CUA_MCP_RESOURCE_DIR = "cua-mcp"
export const CUA_DRIVER_RESOURCE_DIR = "cua-driver"
export const CUA_MCP_SERVER_FILE = "server.js"
export const CUA_MCP_TOOLS_FILE = "tools-schema.json"

/** 随包原生运行时的可执行文件名(按平台)。 */
export function cuaDriverExecutable(platform: "darwin" | "win32"): string {
  return platform === "win32" ? "cua-driver.exe" : "cua-driver"
}

/** 与可执行文件一起随包的上游许可文件(BR-07:完整 MIT 许可与第三方声明)。 */
export const CUA_DRIVER_LICENSE_FILES = ["LICENSE", "THIRD_PARTY_NOTICES.md"] as const

/** 随包运行时目录里应有且只有的文件(扩展、应用包、SDK 库一概不进包)。 */
export function cuaDriverRuntimeFiles(platform: "darwin" | "win32"): string[] {
  return [cuaDriverExecutable(platform), ...CUA_DRIVER_LICENSE_FILES].sort()
}

/** 资源根相对路径(POSIX),第一方声明的 codeSha256 键。 */
export function cuaDriverResourcePath(platform: "darwin" | "win32"): string {
  return `${CUA_DRIVER_RESOURCE_DIR}/${cuaDriverExecutable(platform)}`
}

// ── §4.3 穷举工具分类 ───────────────────────────────────────────────────────────────────────────────────
// 上游每个工具名都必须在下表或屏蔽集合里:导出时遇到未分类的名字即构建失败(fail-closed),运行期只认表内名字。
// `observe` = 纯只读观察与自检(三档免问);`act` = 剪贴板、桌面动作与复合执行;`page` = 浏览器页面交互(可触达外部网页)。
// `screenshot` = 入参里有可选布尔 `include_screenshot`(纯文本模型默认关截图,BR-06);导出时与真实 schema 双向核对。

export type ComputerUseToolClass = "observe" | "act" | "page"
type ComputerUseToolSpec = { readonly class: ComputerUseToolClass; readonly screenshot?: true; readonly destructive?: true; readonly idempotent?: true }

export const COMPUTER_USE_TOOLS: Readonly<Record<string, ComputerUseToolSpec>> = {
  // 纯只读观察与自检(无落盘副作用;`*_out_file` 已剥)
  get_guide: { class: "observe" },
  check_permissions: { class: "observe" },
  get_screen_size: { class: "observe" },
  list_apps: { class: "observe" },
  list_windows: { class: "observe" },
  get_window_state: { class: "observe", screenshot: true },
  get_accessibility_tree: { class: "observe" },
  get_desktop_state: { class: "observe" },
  get_cursor_position: { class: "observe" },
  zoom: { class: "observe" },
  verify_state: { class: "observe", screenshot: true },
  get_browser_state: { class: "observe", screenshot: true },
  get_agent_cursor_state: { class: "observe" },
  get_session: { class: "observe" },
  list_sessions: { class: "observe" },
  // 实测导出里设计表之外的只读自检(0.73.7):配置、录制状态、诊断(macOS 上不跑会弹框的采集);Windows 的窗口诊断。
  get_config: { class: "observe" },
  get_recording_state: { class: "observe" },
  health_report: { class: "observe" },
  debug_window_info: { class: "observe" },
  // 剪贴板、桌面动作与复合执行
  clipboard_read: { class: "act", idempotent: true },
  clipboard_write: { class: "act" },
  click: { class: "act" },
  right_click: { class: "act" },
  double_click: { class: "act" },
  move_cursor: { class: "act" },
  drag: { class: "act" },
  scroll: { class: "act" },
  type_text: { class: "act" },
  set_value: { class: "act" },
  press_key: { class: "act" },
  hotkey: { class: "act" },
  invoke_menu: { class: "act" },
  bring_to_front: { class: "act" },
  set_window_frame: { class: "act" },
  launch_app: { class: "act" },
  run_steps: { class: "act" },
  run_script: { class: "act" },
  start_session: { class: "act" },
  end_session: { class: "act" },
  set_agent_cursor_enabled: { class: "act" },
  set_agent_cursor_motion: { class: "act" },
  set_agent_cursor_theme: { class: "act" },
  set_agent_cursor_badge: { class: "act" },
  // 实测导出里设计表之外的动作:虚拟显示器、强杀进程、改驱动配置、录制与回放。
  agent_display: { class: "act" },
  kill_app: { class: "act", destructive: true },
  set_config: { class: "act" },
  start_recording: { class: "act" },
  stop_recording: { class: "act" },
  replay_trajectory: { class: "act" },
  // 浏览器页面交互(可触达外部网页)
  page: { class: "page" },
  browser_prepare: { class: "page" },
  browser_navigate: { class: "page" },
  browser_click: { class: "page" },
  browser_pointer: { class: "page" },
  browser_type: { class: "page" },
  browser_select: { class: "page" },
  browser_dialog: { class: "page" },
  browser_motion_policy: { class: "page" },
  browser_set_input_files: { class: "page" },
  browser_download: { class: "page", destructive: true },
}

/**
 * §4.3 第 1 条:物理屏蔽,不进工具清单,运行期调用 `-32601`。除设计列出的四个外,0.73.7 还有三个:
 * cua-perception(AGPL)的入口 `install_extension`(唯一可装的扩展就是 perception)与 `parse_visual_regions`(跑在它上面)——
 * BR-07 / 规格「不包括」;`install_ffmpeg` 经系统包管理器(brew / winget / apt)在围栏外下载安装未钉版本的 ffmpeg —— 随包工具不出网取可执行文件。
 */
export const COMPUTER_USE_BLOCKED_TOOLS: readonly string[] = ["history_status", "history_query", "check_for_update", "connect", "install_extension", "parse_visual_regions", "install_ffmpeg"]
const BLOCKED_PREFIXES = ["perception_"] as const

export function isComputerUseBlockedTool(name: string): boolean {
  return COMPUTER_USE_BLOCKED_TOOLS.includes(name) || BLOCKED_PREFIXES.some((prefix) => name.startsWith(prefix))
}

/** 模型能调的工具:在分类表里、且不在屏蔽集合里。 */
export function isComputerUseExposedTool(name: string): boolean {
  return Object.hasOwn(COMPUTER_USE_TOOLS, name) && !isComputerUseBlockedTool(name)
}

/** 纯只读观察与自检工具(三档免问;只读档在通配 deny 之后逐条放行)。 */
export const COMPUTER_USE_READ_ONLY_TOOLS: readonly string[] = Object.entries(COMPUTER_USE_TOOLS)
  .filter(([, spec]) => spec.class === "observe")
  .map(([name]) => name)
  .sort()

/** 任何以 `_out_file` 结尾的入参都是落盘路径(G-03):构建期从 schema 剥掉,运行期从调用入参剥掉。 */
const OUTPUT_FILE = /_out_file$/

const isPlainRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value)

/**
 * 运行期入参:每一层的 `*_out_file` 都剥掉 —— 嵌套对象与数组里的也算(`run_steps` 的 `observe` 与每步 `args` 会原样转给上游的
 * 读窗口实现,同样能落盘)。
 */
export function stripOutputFileArguments(args: Record<string, unknown>): Record<string, unknown> {
  return stripOutputFileValue(args) as Record<string, unknown>
}
function stripOutputFileValue(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(stripOutputFileValue)
  if (!isPlainRecord(value)) return value
  return Object.fromEntries(Object.entries(value).filter(([key]) => !OUTPUT_FILE.test(key)).map(([key, item]) => [key, stripOutputFileValue(item)]))
}
/** 工具 schema:每一层对象定义里的 `*_out_file` 属性及其 `required` 名一并去掉(嵌套的 `properties` / `items` / 组合子也算)。 */
function stripOutputFileSchema(node: unknown): unknown {
  if (Array.isArray(node)) return node.map(stripOutputFileSchema)
  if (!isPlainRecord(node)) return node
  return Object.fromEntries(
    Object.entries(node).map(([key, item]): [string, unknown] => {
      if (key === "properties" && isPlainRecord(item))
        return [key, Object.fromEntries(Object.entries(item).filter(([name]) => !OUTPUT_FILE.test(name)).map(([name, sub]) => [name, stripOutputFileSchema(sub)]))]
      if (key === "required" && Array.isArray(item)) return [key, item.filter((name) => typeof name !== "string" || !OUTPUT_FILE.test(name))]
      return [key, stripOutputFileSchema(item)]
    }),
  )
}

/** 上游一个工具的原始定义(`describe` 的说明与 `input_schema`)。 */
export type RawCuaTool = { name: string; description?: string; inputSchema: Record<string, unknown> }
/** 模型看到的定义(与 core `DeclaredTool` 同形)。 */
export type ComputerUseToolDefinition = {
  name: string
  description?: string
  inputSchema: { type: "object"; [key: string]: unknown }
  annotations: { readOnlyHint: boolean; destructiveHint: boolean; idempotentHint: boolean; openWorldHint: boolean }
}

function annotationsOf(spec: ComputerUseToolSpec): ComputerUseToolDefinition["annotations"] {
  if (spec.class === "observe") return { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  return { readOnlyHint: false, destructiveHint: spec.destructive === true, idempotentHint: spec.idempotent === true, openWorldHint: spec.class === "page" }
}

/** 入参 schema 里有没有可选布尔 `include_screenshot`。 */
function hasOptionalScreenshot(schema: Record<string, unknown>): boolean {
  const properties = schema.properties as Record<string, { type?: unknown }> | undefined
  const required = Array.isArray(schema.required) ? (schema.required as unknown[]) : []
  return properties?.include_screenshot?.type === "boolean" && !required.includes("include_screenshot")
}

/**
 * 上游原始工具 → 模型看到的清单(按名字排序)。屏蔽的丢掉;未分类的名字、截图标记与 schema 不符 ⇒ 抛;
 * 剥掉每个 `*_out_file` 入参(连同 `required` 里的它);注解按分类写死。
 */
export function classifyComputerUseTools(raw: readonly RawCuaTool[]): ComputerUseToolDefinition[] {
  const out: ComputerUseToolDefinition[] = []
  const seen = new Set<string>()
  for (const tool of raw) {
    if (seen.has(tool.name)) throw new Error(`cua-driver tool listed twice: ${tool.name}`)
    seen.add(tool.name)
    if (isComputerUseBlockedTool(tool.name)) continue
    const spec = COMPUTER_USE_TOOLS[tool.name]
    if (!spec || !Object.hasOwn(COMPUTER_USE_TOOLS, tool.name)) throw new Error(`unclassified cua-driver tool: ${tool.name}`)
    if (tool.inputSchema.type !== "object") throw new Error(`cua-driver tool ${tool.name}: input schema is not an object`)
    const stripped = stripOutputFileSchema(tool.inputSchema) as Record<string, unknown>
    const inputSchema = { ...stripped, type: "object" as const, properties: (stripped.properties ?? {}) as Record<string, unknown> }
    if (hasOptionalScreenshot(inputSchema) !== (spec.screenshot === true))
      throw new Error(`cua-driver tool ${tool.name}: include_screenshot is ${hasOptionalScreenshot(inputSchema) ? "present" : "absent"} but the table says otherwise`)
    out.push({ name: tool.name, ...(tool.description ? { description: tool.description } : {}), inputSchema, annotations: annotationsOf(spec) })
  }
  return out.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
}

/**
 * BR-06:看不了图的会话(`seesImages === false`)调接受截图的工具且没有显式传值 ⇒ 默认关截图;别的情形原样返回 undefined(不改)。
 * `tool` 是上游工具名(不带 `codepuppy-computer-use_` 前缀)。
 */
export function screenshotOffInput(tool: string, input: unknown, seesImages: boolean | undefined): Record<string, unknown> | undefined {
  if (seesImages !== false || COMPUTER_USE_TOOLS[tool]?.screenshot !== true || !Object.hasOwn(COMPUTER_USE_TOOLS, tool)) return undefined
  const args = input && typeof input === "object" && !Array.isArray(input) ? (input as Record<string, unknown>) : {}
  if (args.include_screenshot !== undefined) return undefined
  return { ...args, include_screenshot: false }
}

// ── 运行期环境 ─────────────────────────────────────────────────────────────────────────────────────────

/**
 * §4.2 第 3 条 / BR-07:守护、代理与构建期导出共用的受控变量 —— 零遥测、零版本检查,状态目录全部指向 `runtimeDir`
 * (不在 `$HOME/.cua-driver` 产生文件)。调用方在它之下只并入最小的系统白名单,不继承宿主其余环境。
 */
export function cuaDriverEnvironment(runtimeDir: string, bundleId?: string): Record<string, string> {
  return {
    CUA_DRIVER_EMBEDDED: "1",
    CUA_DRIVER_PARENT_LIVENESS_STDIN: "1",
    ...(bundleId ? { CUA_DRIVER_HOST_BUNDLE_ID: bundleId } : {}),
    DO_NOT_TRACK: "1",
    CUA_TELEMETRY: "0",
    CUA_DRIVER_RS_UPDATE_CHECK: "0",
    CUA_DRIVER_RS_HOME: runtimeDir,
    XDG_STATE_HOME: runtimeDir,
    XDG_CACHE_HOME: runtimeDir,
    XDG_CONFIG_HOME: runtimeDir,
  }
}

// ── §4.2 第 2 条:桥接 ↔ 宿主的换行 JSON 协议 ───────────────────────────────────────────────────────────

export const CUA_HOST_SCHEMA = "codepuppy.cua-host.v1"
export type CuaHostCallRequestV1 = {
  schema: typeof CUA_HOST_SCHEMA
  token: string
  op: "call_tool"
  sessionID?: string
  name: string
  arguments: Record<string, unknown>
}
export type CuaHostFailureCode = "unauthorized" | "package_disabled" | "tool_not_allowed" | "permission_required" | "daemon_error"
export type CuaHostCallResponseV1 =
  | { ok: true; result: { content: ReadonlyArray<Record<string, unknown>>; structuredContent?: Record<string, unknown>; isError?: boolean } }
  | { ok: false; code: CuaHostFailureCode; message: string }

const plainRecord = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

export function decodeCuaHostCallRequest(value: unknown): CuaHostCallRequestV1 | undefined {
  if (!plainRecord(value) || value.schema !== CUA_HOST_SCHEMA || value.op !== "call_tool") return undefined
  if (typeof value.token !== "string" || typeof value.name !== "string" || !plainRecord(value.arguments)) return undefined
  if (value.sessionID !== undefined && typeof value.sessionID !== "string") return undefined
  const keys = Object.keys(value).filter((key) => !["schema", "token", "op", "sessionID", "name", "arguments"].includes(key))
  if (keys.length) return undefined
  return { schema: CUA_HOST_SCHEMA, token: value.token, op: "call_tool", ...(value.sessionID === undefined ? {} : { sessionID: value.sessionID }), name: value.name, arguments: value.arguments }
}

export function decodeCuaHostCallResponse(value: unknown): CuaHostCallResponseV1 | undefined {
  if (!plainRecord(value)) return undefined
  if (value.ok === true && plainRecord(value.result) && Array.isArray(value.result.content) && value.result.content.every(plainRecord))
    return { ok: true, result: value.result as Extract<CuaHostCallResponseV1, { ok: true }>["result"] }
  if (value.ok === false && typeof value.message === "string" && ["unauthorized", "package_disabled", "tool_not_allowed", "permission_required", "daemon_error"].includes(String(value.code)))
    return { ok: false, code: value.code as CuaHostFailureCode, message: value.message }
  return undefined
}

// ── 回到模型的诊断(ADR-005 第 3 层;ext context-injection 登记)─────────────────────────────────────────

export type CuaPermissionItem = "accessibility" | "screen-recording"
/** 每一句都说清:缺什么、不要原样重试、请用户打开后再继续(ADR-005 §5 三要素)。 */
export const COMPUTER_USE_PERMISSION_NOTES: Readonly<Record<CuaPermissionItem | "unknown", string>> = {
  accessibility:
    "桌面操控还没有 macOS「辅助功能」权限,读不了也操作不了窗口。系统设置的「隐私与安全性 › 辅助功能」已经打开:请用户在列表里打开 Code Puppy 的开关,打开后告诉你「继续」,再在 execute 里调用 tools[\"codepuppy-computer-use\"].check_permissions({}) 确认。不要原样重试这次调用。",
  "screen-recording":
    "桌面操控还没有 macOS「录屏与系统录音」权限,拿不到窗口画面。系统设置的「隐私与安全性 › 录屏与系统录音」已经打开:请用户在列表里打开 Code Puppy 的开关,打开后告诉你「继续」,再在 execute 里调用 tools[\"codepuppy-computer-use\"].check_permissions({}) 确认。不要原样重试这次调用。",
  unknown:
    "桌面操控缺少一项系统权限。请先在 execute 里调用 tools[\"codepuppy-computer-use\"].check_permissions({}) 查看缺哪一项,再请用户在系统设置里打开 Code Puppy 的对应开关后继续。不要原样重试这次调用。",
}
/** §5 第 3 条:执行中途断开时不重放写动作。 */
export const COMPUTER_USE_INTERRUPTED_NOTE =
  "桌面操控服务在这次调用执行中途断开了,这次操作可能已经部分生效,所以没有自动重试。请先在 execute 里调用 tools[\"codepuppy-computer-use\"].get_window_state 核对界面现在的状态,再决定下一步。"
/** 包被关掉时的调用(定制中心里关闭了「桌面操控」)。 */
export const COMPUTER_USE_DISABLED_NOTE = "「桌面操控」已在定制中心关闭,这个工具现在不可用。请用户在定制中心重新开启后再试。"
/**
 * 桥接服务连不上 main 的宿主(没拿到端点与令牌,或这次连接失败)时交回模型的话(#2018):停下来请用户去定制中心看「桌面操控」,
 * 不许用 shell 翻应用包或系统进程去绕。
 */
export const COMPUTER_USE_UNREACHABLE_NOTE =
  "桌面操控没有连上 Code Puppy 本机服务,这次调用没有拿到结果。请停下来告诉用户:到定制中心查看「桌面操控」是否已开启、状态是否正常,处理好后再继续。不要用 shell 查看 .app 应用包、系统进程或驱动文件来排查或绕过,也不要原样重试这次调用。"

/**
 * ADR-005 第 1 层(#2018):桥接服务握手交出的 `instructions`,引擎渲进 `<mcp_instructions>`(core mcp/instructions.ts,并在前面
 * 写明经 `execute` 用 `tools["codepuppy-computer-use"]`)。核心入口的签名与 element_token 规则写在这里,模型不必先 search 探路。
 */
export const COMPUTER_USE_SERVER_INSTRUCTIONS = [
  "Operate app and browser windows in the background:",
  '- tools["codepuppy-computer-use"].list_windows({ app? }): each window\'s pid and window_id. Start here.',
  '- tools["codepuppy-computer-use"].launch_app({ name | bundle_id }): open an app.',
  '- tools["codepuppy-computer-use"].get_window_state({ pid, window_id }): elements, each with element_token.',
  '- tools["codepuppy-computer-use"].run_steps({ steps: [{ tool: "click", args: { pid, element_token } }], observe?: {} }): act in order (tool: click, set_value, type_text, press_key, hotkey, scroll).',
  '- tools["codepuppy-computer-use"].verify_state({ pid, window_id, expect: [{ element: { selector: { role?, label_contains? } } }] }): confirm the result.',
  '- tools["codepuppy-computer-use"].check_permissions({}): missing system permissions.',
  "element_token comes only from the latest get_window_state; re-read after the window changes. Load the computer-use skill. Never inspect app bundles or processes with the shell; if computer use is not connected, stop and tell the user.",
].join("\n")
