// 桌面操控(SPEC-computer-use / DESIGN-computer-use §4)的唯一声明:随包服务的名字、命令模板与随包文件位置。
// 纯声明叶:运行期零 import(bundled-runtimes.manifest.ts 在 plain node 下装载它;main、ext、构建脚本与测试都从这里取)。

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
