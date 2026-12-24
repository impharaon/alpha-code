#!/usr/bin/env bun
import { officePythonPath } from "../../ext/host/shared/document-resources"
import { officeRuntimeDir } from "./build-office-runtime"
// gen-office-mcp-tools — #1565(REQ-236 §2.3):四个随包文档工具的「声明定义」清单(产品实例只在忽略输出 out/generated-inputs/office-mcp/tools.json;#1882)。
//
// 引擎在文档工具连上之前就要把它们的用法告诉模型(连上要几秒;那几秒里模型会以为没有文档工具)。用法只有一个来源:
// server.py 的 tools_for()。本脚本以模块方式载入 server.py(它的 `__main__` 守卫不让 stdio 循环跑起来;`-B` 不写
// 字节码,server.py 所在目录一个字节都不动),逐格式取 tools_for(),连同每个格式的随包命令模板
// (office-advisories.ts 的 codepuppyOfficeInstallCommand,`{codepuppyResources}` 槽原样保留)与 server.py 的 sha256 写成
// `{formats}`,写入忽略输出(不入库;测试样本见 src/main/fixtures/office-mcp/,带 PROVENANCE)。引擎只对命令与模板逐 token 相等、且随包 server.py 摘要仍与清单一致的条目使用它
// (packages/opencode/src/mcp/codepuppy-first-party-mcp.ts)。
//
// 改了 server.py 的工具 schema 或命令模板之后重跑:`bun scripts/gen-office-mcp-tools.ts`。
// office-mcp-tools-snapshot.test.ts 重新渲染并与测试样本比较,样本过期即红。
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { GENERATED_INPUTS_DIR } from "../src/shared/desktop-resources"

import { videoToolDefinitions } from "../../ext/host/video-mcp/contracts"
import { videoRecipes } from "../resources/video-mcp/asset-recipes"
import { VIDEO_RUNTIME_BUILD_DIR } from "./target-arch"
import { VIDEO_DECLARATION_ID, VIDEO_SERVICE_COMMAND } from "../../ext/host/shared/video-service"
import { CODEPUPPY_OFFICE_CONNECTORS, codepuppyOfficeInstallCommand } from "../../ext/host/shared/office-advisories"
import { COMPUTER_USE_DECLARATION_ID, COMPUTER_USE_SERVICE_COMMAND, cuaDriverExecutable } from "../../ext/host/shared/computer-use-service"
import { cuaDriverBuildDir } from "./build-cua-runtime"

const OFFICE_MCP_DIR = join(import.meta.dir, "..", "resources", "office-mcp")
export const OFFICE_MCP_SERVER = join(OFFICE_MCP_DIR, "server.py")
/** #1882 R-04: the product instance exists only in the ignored generated inputs; the tracked copy is a test fixture. */
export const OFFICE_MCP_MANIFEST = join(import.meta.dir, "..", GENERATED_INPUTS_DIR, "office-mcp", "tools.json")
export const OFFICE_MCP_TOOLS_FIXTURE = join(import.meta.dir, "..", "src", "main", "fixtures", "office-mcp", "tools.json")

// argv: <server.py> <format>...;server.py 的 FORMATS 与传入的格式集合不同 ⇒ 失败(新增格式必须先进 office-advisories)。
const EXPORT_TOOLS = `
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("codepuppy_office_server", sys.argv[1])
server = importlib.util.module_from_spec(spec)
spec.loader.exec_module(server)
formats = sys.argv[2:]
if set(formats) != set(server.FORMATS):
    raise SystemExit("server.py FORMATS %s != office-advisories %s" % (sorted(server.FORMATS), formats))
print(json.dumps({name: server.tools_for(name) for name in formats}))
`

/** 由 `server` 的 tools_for() 渲染清单全文(不写盘)。 */
export function renderOfficeMcpTools(
  server: string = OFFICE_MCP_SERVER,
  videoRoot = join(OFFICE_MCP_DIR, "../../dist-video"),
  runtimeRoot = join(
    OFFICE_MCP_DIR,
    "../..",
    VIDEO_RUNTIME_BUILD_DIR,
    process.platform === "darwin" ? "mac-arm64" : "win-x64",
  ),
  // DESIGN-computer-use §4.3:桥接服务与它的工具清单(build-cua-mcp 节点),以及本平台随包的 cua-driver(cua-runtime 节点)。
  cuaRoot = join(OFFICE_MCP_DIR, "../../dist-cua-mcp"),
  cuaDriverRoot = cuaDriverBuildDir(process.platform === "win32" ? "win32-x64" : "darwin-arm64"),
): string {
  const formats = CODEPUPPY_OFFICE_CONNECTORS.map((connector) => connector.format)
  // tools_for() imports codepuppy_office (openpyxl / pydantic / excel_mcp): only the built office-runtime can load it, so there is
  // no PATH fallback. Missing interpreter = the office-runtime build node has not run (#1882 R-04).
  const python = officePythonPath(officeRuntimeDir(process.arch === "arm64" ? "arm64" : "x64"), process.platform)
  if (!existsSync(python)) throw new Error(`gen-office-mcp-tools: the office-runtime interpreter is not built (${python}); run the office-runtime build first`)
  const run = Bun.spawnSync([python, "-I", "-B", "-c", EXPORT_TOOLS, server, ...formats], { stderr: "pipe" })
  if (run.exitCode !== 0)
    throw new Error(`gen-office-mcp-tools: ${python} exited ${run.exitCode}: ${run.stderr.toString()}`)
  const tools = JSON.parse(run.stdout.toString()) as Record<string, unknown[]>
  const manifest = {
    formats: Object.fromEntries([
      ...formats.map((format) => [format, { command: codepuppyOfficeInstallCommand(format), environment: {}, cwd: null, codeSha256: { "office-mcp/server.py": createHash("sha256").update(readFileSync(server)).digest("hex") }, tools: tools[format] }]),
      [
        VIDEO_DECLARATION_ID,
        {
          command: VIDEO_SERVICE_COMMAND,
          environment: {},
          cwd: null,
          codeSha256: Object.fromEntries([
            ...["server.js", "speech-worker.js"].map((name) => [
              `video-mcp/${name}`,
              createHash("sha256")
                .update(readFileSync(join(videoRoot, name)))
                .digest("hex"),
            ]),
            ...[
              "runtime.json",
              ...Object.keys(JSON.parse(readFileSync(join(runtimeRoot, "runtime.json"), "utf8")).files),
            ].map((name) => [
              `video-mcp/${name}`,
              createHash("sha256")
                .update(readFileSync(join(runtimeRoot, name)))
                .digest("hex"),
            ]),
          ]),
          tools: videoToolDefinitions(),
          recipe: videoRecipes,
        },
      ],
      [COMPUTER_USE_DECLARATION_ID, computerUseDeclaration(cuaRoot, cuaDriverRoot)],
    ]),
  }
  return `${JSON.stringify(manifest, null, 2)}\n`
}

/**
 * 桌面操控的第一方声明:固定三段命令、无环境变量、无 cwd;受保护的是桥接服务、它返回的工具清单与随包 cua-driver
 * (签名后的摘要由 finalizeCuaSignatures 在封口前重写)。工具定义就是 tools-schema.json 里那一份。
 */
export function computerUseDeclaration(cuaRoot: string, cuaDriverRoot: string) {
  const platform = process.platform === "win32" ? "win32" : "darwin"
  const sha256 = (file: string) => createHash("sha256").update(readFileSync(file)).digest("hex")
  const executable = cuaDriverExecutable(platform)
  return {
    command: COMPUTER_USE_SERVICE_COMMAND,
    environment: {},
    cwd: null,
    codeSha256: {
      "cua-mcp/server.js": sha256(join(cuaRoot, "server.js")),
      "cua-mcp/tools-schema.json": sha256(join(cuaRoot, "tools-schema.json")),
      [`cua-driver/${executable}`]: sha256(join(cuaDriverRoot, executable)),
    },
    tools: (JSON.parse(readFileSync(join(cuaRoot, "tools-schema.json"), "utf8")) as { tools: unknown[] }).tools,
  }
}

if (import.meta.main) {
  mkdirSync(dirname(OFFICE_MCP_MANIFEST), { recursive: true })
  writeFileSync(OFFICE_MCP_MANIFEST, renderOfficeMcpTools())
  console.log(`gen-office-mcp-tools: ${OFFICE_MCP_MANIFEST}`)
}
