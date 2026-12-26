// #1565 AC1(REQ-236 §2.3):tools.json 是 server.py 的 tools_for() 在构建期导出的清单;#1882 起产品实例只在忽略输出,
// 这里比对的是带 PROVENANCE 的测试样本 packages/ext/test-fixtures/office-mcp/tools.json。
// 引擎在文档工具连上之前把它当作这四个工具的声明定义(packages/opencode/src/mcp/codepuppy-first-party-mcp.ts);它与 server.py
// 一旦不同步,模型拿到的就是错的用法。判据:
//   · 由生产生成脚本重新生成,与入库内容逐字节相等,且生成前后 server.py 的字节不变;
//   · 只改 server.py 里一个 schema 字段,重新生成的工具定义就与入库内容不同(证明比的是 schema,不只是摘要)。
// #1882 R-04:tools_for() 要 import codepuppy_office(openpyxl / pydantic / excel_mcp),只有已构建的 office-runtime 载得动 ——
// 这两条真 Python 渲染属于显式 build-output 边界,只在 CODEPUPPY_TEST_BUILD_OUTPUTS=1 跑(此时 runtime 缺席即红);
// 普通测试跑第三条:不起 Python,样本与当前 server.py 摘要 / 安装命令 / 格式集合逐项一致(样本过期即红)。
import { afterAll, beforeAll, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { OFFICE_MCP_TOOLS_FIXTURE, OFFICE_MCP_SERVER, renderOfficeMcpTools } from "../../../ext/scripts/gen-office-mcp-tools"
import { CODEPUPPY_OFFICE_CONNECTORS, codepuppyOfficeInstallCommand } from "../../../ext/host/shared/office-advisories"
import { VIDEO_DECLARATION_ID } from "../../../ext/host/shared/video-service"
import { COMPUTER_USE_DECLARATION_ID, COMPUTER_USE_SERVICE_COMMAND, classifyComputerUseTools, type RawCuaTool } from "../../../ext/host/shared/computer-use-service"
import { buildVideoMcp } from "../../../ext/scripts/build-video-mcp"

const scratch = mkdtempSync(join(tmpdir(), "codepuppy-1565-snapshot-"))
const videoRoot = join(scratch, "video-mcp")
const runtimeRoot = join(scratch, "runtime")
mkdirSync(runtimeRoot)
// Our inventory format; the native format/target checks live in the artifact
// module tests. Snapshot generation must remain a light PR integration test.
writeFileSync(join(runtimeRoot, "helper.js"), "export const helper = 1\n")
writeFileSync(join(runtimeRoot, "runtime.json"), JSON.stringify({ files: { "helper.js": "digest-is-recomputed" } }))
const buildOutputs = process.env.CODEPUPPY_TEST_BUILD_OUTPUTS === "1"
beforeAll(() => { if (buildOutputs) buildVideoMcp(videoRoot) })
afterAll(() => rmSync(scratch, { recursive: true, force: true }))

const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")

test("the server.py beside the sample, which packages/ext reads, is the one that ships", () => {
  expect(readFileSync(join(import.meta.dir, "../../../ext/test-fixtures/office-mcp/server.py")).equals(readFileSync(OFFICE_MCP_SERVER))).toBe(true)
})

test.skipIf(!buildOutputs)("regeneration preserves Office definitions and video source declaration without rebuilding native code", () => {
  const before = sha256(readFileSync(OFFICE_MCP_SERVER))
  const committed = JSON.parse(readFileSync(OFFICE_MCP_TOOLS_FIXTURE, "utf8"))
  const generated = JSON.parse(renderOfficeMcpTools(OFFICE_MCP_SERVER, videoRoot, runtimeRoot))
  const sourceHashes = (manifest: typeof generated) =>
    Object.fromEntries(
      ["video-mcp/server.js", "video-mcp/speech-worker.js"].map((file) => [
        file,
        manifest.formats.video.codeSha256[file],
      ]),
    )
  expect(sourceHashes(generated)).toEqual(sourceHashes(committed))
  expect(generated.formats.video.codeSha256["video-mcp/helper.js"]).toBe(
    sha256(readFileSync(join(runtimeRoot, "helper.js"))),
  )
  expect(generated.formats.video.codeSha256["video-mcp/runtime.json"]).toBe(
    sha256(readFileSync(join(runtimeRoot, "runtime.json"))),
  )
  // Platform binaries are built once by the producer and independently checked
  // before/after packaging; their bytes are neither faked nor rebuilt here.
  generated.formats.video.codeSha256 = {}
  committed.formats.video.codeSha256 = {}
  expect(generated).toEqual(committed)
  expect(sha256(readFileSync(OFFICE_MCP_SERVER))).toBe(before)
})

test.skipIf(!buildOutputs)("AC1: changing one schema field in server.py changes the exported tool definitions", () => {
  const source = readFileSync(OFFICE_MCP_SERVER, "utf8")
  // The preserved Excel reader's rows schema; changing it must affect the real generated definition.
  const field = `"rows":{"type":"integer","minimum":1}`
  expect(source.split(field)).toHaveLength(2)
  const edited = join(scratch, "server.py")
  writeFileSync(edited, source.replace(field, `"rows":{"type":"integer","minimum":2}`))
  type Manifest = { formats: Record<string, { tools: unknown[] }> }
  const committed = JSON.parse(readFileSync(OFFICE_MCP_TOOLS_FIXTURE, "utf8")) as Manifest
  const regenerated = JSON.parse(renderOfficeMcpTools(edited, videoRoot, runtimeRoot)) as Manifest
  expect(regenerated.formats.excel!.tools).not.toEqual(committed.formats.excel!.tools)
  expect(regenerated.formats.word!.tools).toEqual(committed.formats.word!.tools)
})

test("the tools.json sample matches today's server.py, install commands and format set (no Python needed)", () => {
  type Declaration = { command: unknown; codeSha256: Record<string, string>; tools: unknown[] }
  const sample = JSON.parse(readFileSync(OFFICE_MCP_TOOLS_FIXTURE, "utf8")) as { formats: Record<string, Declaration> }
  const formats = CODEPUPPY_OFFICE_CONNECTORS.map((connector) => connector.format)
  expect(Object.keys(sample.formats).sort()).toEqual([...formats, VIDEO_DECLARATION_ID, COMPUTER_USE_DECLARATION_ID].sort())
  const serverDigest = sha256(readFileSync(OFFICE_MCP_SERVER))
  for (const format of formats) {
    expect(sample.formats[format]!.command).toEqual(codepuppyOfficeInstallCommand(format))
    expect(sample.formats[format]!.codeSha256).toEqual({ "office-mcp/server.py": serverDigest })
    expect(sample.formats[format]!.tools.length).toBeGreaterThan(0)
  }
})

// DESIGN-computer-use §4.3:桌面操控的声明 —— 固定三段命令、无环境与 cwd、三份受保护文件;工具就是对一次真实导出跑生产分类的结果
// (样本过期或分类表改了而声明没重生,这里就红)。
test("the computer-use declaration in the sample is the classified real export with the fixed command and three protected files", () => {
  const sample = JSON.parse(readFileSync(OFFICE_MCP_TOOLS_FIXTURE, "utf8")).formats[COMPUTER_USE_DECLARATION_ID]
  const raw = JSON.parse(readFileSync(join(import.meta.dir, "fixtures", "cua-mcp", "describe-darwin.json"), "utf8")).tools as RawCuaTool[]
  expect(sample.command).toEqual([...COMPUTER_USE_SERVICE_COMMAND])
  expect(sample.environment).toEqual({})
  expect(sample.cwd).toBeNull()
  expect(Object.keys(sample.codeSha256).sort()).toEqual(["cua-driver/cua-driver", "cua-mcp/server.js", "cua-mcp/tools-schema.json"])
  expect(sample.tools).toEqual(JSON.parse(JSON.stringify(classifyComputerUseTools(raw))))
})
