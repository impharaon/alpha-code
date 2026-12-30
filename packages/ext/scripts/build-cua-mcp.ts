#!/usr/bin/env bun
// build-cua-mcp — DESIGN-computer-use §4.2 / §4.3:桌面操控桥接服务 dist-cua-mcp/{server.js,tools-schema.json}。
//
// 工具清单取自本平台刚校验过的同版本 cua-driver(native/cua-driver/build/<target>/,由 cua-runtime 节点产出):先 `list-tools` 取名,
// 再对每个名字 `describe <name>` 取说明与 input_schema。这两条走上游的无运行时检查(inspect_tools_without_runtime,
// prepare_desktop_environment: false,cua-driver/src/main.rs:305-319,550-557 @ fb3fb6b9),不准备桌面环境、不碰系统隐私授权;
// `mcp --direct` 的 tools/list 会准备桌面环境,构建机上可能弹授权框,所以不用。导出进程只带系统最小环境 + 零遥测 / 零版本检查
// 变量,状态目录指向一次性临时目录。`describe` 的输出按三段严格解析,任何偏离都使构建失败;分类与剥参数在共享分类函数里。
import { spawnSync } from "node:child_process"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"

import { classifyComputerUseTools, cuaDriverEnvironment, cuaDriverExecutable, type RawCuaTool } from "../host/shared/computer-use-service"
import { cuaDriverBuildDir } from "./build-cua-runtime"
import { packedByBun, writeComponents } from "./packed"

export const CUA_MCP_DIST = path.join(import.meta.dir, "..", "dist-cua-mcp")

/** 系统最小环境(PATH / HOME / 临时目录等),其余宿主变量一概不继承。 */
function baseEnvironment(): Record<string, string> {
  const keys = process.platform === "win32" ? ["PATH", "SystemRoot", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA"] : ["PATH", "HOME", "TMPDIR"]
  return Object.fromEntries(keys.flatMap((key) => (process.env[key] === undefined ? [] : [[key, process.env[key]!]])))
}

/** `cua-driver list-tools` 每行 `<name>` 或 `<name>: <summary>`;名字只许小写字母数字下划线。 */
export function parseListTools(output: string): string[] {
  const names = output.split(/\r?\n/).filter((line) => line.trim() !== "").map((line) => {
    const name = line.split(":", 1)[0]!.trim()
    if (!/^[a-z][a-z0-9_]*$/.test(name)) throw new Error(`cua-driver list-tools: unexpected line ${JSON.stringify(line)}`)
    return name
  })
  if (!names.length) throw new Error("cua-driver list-tools printed no tools")
  return names
}

/**
 * `cua-driver describe <name>`(cli.rs run_describe):`name: <name>`,可选 `\n\ndescription:\n<text>`,然后 `\n\ninput_schema:\n<json>` 到结尾。
 * 名字不符、缺 input_schema 段、标记出现不止一次、schema 不是 JSON 对象 ⇒ 抛。
 */
export function parseDescribe(name: string, output: string): RawCuaTool {
  const text = output.replace(/\r\n/g, "\n")
  const head = `name: ${name}\n`
  if (!text.startsWith(head)) throw new Error(`cua-driver describe ${name}: unexpected header`)
  const schemaMarker = "\ninput_schema:\n"
  if (text.split(schemaMarker).length !== 2) throw new Error(`cua-driver describe ${name}: expected exactly one input_schema section`)
  const [before, schemaText] = text.slice(head.length).split(schemaMarker) as [string, string]
  let description: string | undefined
  if (before.trim() !== "") {
    const marker = "\ndescription:\n"
    if (!before.startsWith(marker) || before.split(marker).length !== 2) throw new Error(`cua-driver describe ${name}: unexpected description section`)
    description = before.slice(marker.length).replace(/\n$/, "")
  }
  let inputSchema: unknown
  try { inputSchema = JSON.parse(schemaText) } catch { throw new Error(`cua-driver describe ${name}: input_schema is not JSON`) }
  if (!inputSchema || typeof inputSchema !== "object" || Array.isArray(inputSchema)) throw new Error(`cua-driver describe ${name}: input_schema is not an object`)
  return { name, ...(description ? { description } : {}), inputSchema: inputSchema as Record<string, unknown> }
}

/** 在本平台运行随包的 cua-driver,导出全部原始工具定义(不分类)。 */
export async function exportCuaTools(binary: string): Promise<RawCuaTool[]> {
  const home = await mkdtemp(path.join(tmpdir(), "codepuppy-cua-export-"))
  try {
    const env = { ...baseEnvironment(), ...cuaDriverEnvironment(home) }
    const run = (args: string[]) => {
      const result = spawnSync(binary, args, { env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 60_000, maxBuffer: 16 * 1024 * 1024 })
      if (result.status !== 0) throw new Error(`${binary} ${args.join(" ")} exited ${result.status ?? result.signal}: ${result.stderr || result.error?.message || ""}`)
      return result.stdout
    }
    return parseListTools(run(["list-tools"])).map((name) => parseDescribe(name, run(["describe", name])))
  } finally {
    await rm(home, { recursive: true, force: true })
  }
}

/** 把桥接服务打成 `<outdir>/server.js`(Node ESM,依赖内联),旁边的 `components.json` 记下打进去的包。 */
export async function bundleCuaMcpServer(outdir = CUA_MCP_DIST) {
  await mkdir(outdir, { recursive: true })
  const result = await Bun.build({
    entrypoints: [path.join(import.meta.dir, "../resources/cua-mcp/server.ts")],
    outdir,
    naming: "[name].js",
    target: "node",
    format: "esm",
    metafile: true,
  })
  if (!result.success) throw new AggregateError(result.logs, "cua-mcp build failed")
  writeComponents(outdir, packedByBun(result.metafile!))
  return path.join(outdir, "server.js")
}

/** 分类后的清单写成 `<outdir>/tools-schema.json`(桥接服务在握手时原样返回的那一份)。 */
export async function writeCuaToolsSchema(outdir: string, raw: readonly RawCuaTool[]) {
  const tools = classifyComputerUseTools(raw)
  await mkdir(outdir, { recursive: true })
  await writeFile(path.join(outdir, "tools-schema.json"), `${JSON.stringify({ tools }, null, 2)}\n`)
  return tools
}

export async function buildCuaMcp(input: { outdir?: string; binary?: string } = {}) {
  const outdir = input.outdir ?? CUA_MCP_DIST
  const server = await bundleCuaMcpServer(outdir)
  const platform = process.platform === "win32" ? "win32" : "darwin"
  const binary = input.binary ?? path.join(cuaDriverBuildDir(platform === "win32" ? "win32-x64" : "darwin-arm64"), cuaDriverExecutable(platform))
  const tools = await writeCuaToolsSchema(outdir, await exportCuaTools(binary))
  return { server, tools: tools.length }
}

if (import.meta.main) {
  if (process.platform !== "darwin" && !(process.platform === "win32" && process.arch === "x64"))
    console.log(`[codepuppy:cua-mcp] skipped on ${process.platform}-${process.arch}`)
  else console.log(`[codepuppy:cua-mcp] ${JSON.stringify(await buildCuaMcp())}`)
}
