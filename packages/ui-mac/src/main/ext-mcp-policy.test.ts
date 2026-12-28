import { installCustomMcp } from "./packages-store/custom"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
// REQ-133 + REQ-135:MCP 写盘策略闸口 —— Alpha Office 固定命令与社区 Excel 退役。

import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { WORKSPACE_MARKER, codepuppyOfficeInstallCommand } from "../../../ext/host/shared/office-advisories"
import { aggregateFilesDigest } from "./ext-manifest-v2"
import { BUNDLED_OFFICE_SERVER_PATH, applyMcpWritePolicy, bundledOfficeServerDigest, officeRuntimeReadiness } from "./ext-mcp-policy"

let ledger: ReturnType<typeof packageStoreFixture>
let tmp: string
let prevWorkspace: string | undefined
let prevGlobal: string | undefined

beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-mcp-policy-"))
  prevWorkspace = process.env.CODEPUPPY_USER_WORKSPACE_DIR
  prevGlobal = process.env.CODEPUPPY_GLOBAL_DIR
  process.env.CODEPUPPY_USER_WORKSPACE_DIR = path.join(tmp, "Alpha")
  ledger = packageStoreFixture(tmp)
})

afterEach(async () => {
  await ledger.close()
  if (prevWorkspace === undefined) delete process.env.CODEPUPPY_USER_WORKSPACE_DIR
  else process.env.CODEPUPPY_USER_WORKSPACE_DIR = prevWorkspace
  if (prevGlobal === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
  else process.env.CODEPUPPY_GLOBAL_DIR = prevGlobal
  fs.rmSync(tmp, { recursive: true, force: true })
})

describe("persistMcpWithPolicy — REQ-135 community Excel retirement", () => {
  test.each([
    ["excel-mcp-server", ["uvx", "excel-mcp-server@0.1.8", "stdio"]],
    ["renamed-sheets", ["uvx", "excel-mcp-server@0.1.8", "stdio"]],
    ["renamed-sheets", ["uv", "run", "--with=excel-mcp-server==0.1.8", "server.py"]],
    ["renamed-sheets", ["uv", "run", "-wexcel-mcp-server==0.1.8", "server.py"]],
    ["renamed-sheets", ["uv", "run", "-qwexcel-mcp-server==0.1.8", "server.py"]],
    ["renamed-sheets", ["uv", "run", "--with", " excel-mcp-server==0.1.8 ", "server.py"]],
  ])("retired community Excel is denied by direct or renamed package identity (%s)", async (name, command) => {
    expect((await installCustomMcp(tmp, name, { type: "local", command }, [])).ok).toBe(false)
    expect(fs.existsSync(path.join(tmp, "dot-codepuppy", "codepuppy.jsonc"))).toBe(false)
    expect(fs.existsSync(path.join(tmp, "Alpha", "excel-workspace"))).toBe(false)
  })

  test("ordinary MCP passthrough does not mutate its environment or provision the retired workspace", () => {
    const environment = { KEEP_ME: "yes" }
    const server = {
      type: "local",
      command: ["uvx", "markitdown-mcp@0.0.1a4"],
      environment,
    } as Record<string, unknown>

    expect(applyMcpWritePolicy("markitdown", server)).toEqual({ ok: true })
    expect(server.environment).toBe(environment)
    expect(environment).toEqual({ KEEP_ME: "yes" })
    expect(fs.existsSync(path.join(tmp, "Alpha", "excel-workspace"))).toBe(false)
  })
})

describe("persistMcpWithPolicy — REQ-133 Alpha Office workspace sandbox", () => {
  test("main preserves the workspace marker and canonicalizes the bundled server path", () => {
    const server = {
      type: "local",
      command: codepuppyOfficeInstallCommand("word"),
    } as Record<string, unknown>
    const result = applyMcpWritePolicy("codepuppy-word", server)
    expect(result.ok).toBe(true)
    const command = server.command as string[]
    expect(command.at(-1)).toBe(WORKSPACE_MARKER)
    expect(command.at(-3)).toBe(fs.realpathSync(path.resolve(import.meta.dir, "../../../ext/resources/office-mcp/server.py")))
  })

  test("remote configs fail closed; a concrete or missing workspace argument is replaced by the marker (card tokens are not consumed, #1564)", () => {
    expect(applyMcpWritePolicy("codepuppy-word", { type: "remote", url: "http://127.0.0.1/mcp" }).ok).toBe(false)
    const workspace = path.join(tmp, "project")
    fs.mkdirSync(workspace)
    const concrete = {
      type: "local",
      command: codepuppyOfficeInstallCommand("word").map((argument) => argument.replace("{workspace}", workspace)),
    } as Record<string, unknown>
    expect(applyMcpWritePolicy("codepuppy-word", concrete).ok).toBe(true)
    expect((concrete.command as string[]).at(-1)).toBe(WORKSPACE_MARKER)
    const missing = path.join(tmp, "missing")
    const server = {
      type: "local",
      command: codepuppyOfficeInstallCommand("pdf").map((argument) => argument.replace("{workspace}", missing)),
    } as Record<string, unknown>
    expect(applyMcpWritePolicy("codepuppy-pdf", server).ok).toBe(true)
    expect(JSON.stringify(server.command)).not.toContain(missing)
  })

  // #1564 AC1:alpha-web 签名目录里的四张卡片今天仍是 uv 命令(样本 = test-fixtures/catalog-v2/producer.json 的
  // installSpec.command,经 planner 把 {codepuppyResources} 解成资源根之后交给本闸)。落盘的只能是 main 模板。
  test("a catalog card that still carries the uv command persists main's bundled-runtime template", () => {
    const resources = fs.realpathSync(path.resolve(import.meta.dir, "../../../ext/resources"))
    const cards = {
      word: ["uv", "run", "--no-project", "--with", "python-docx==1.2.0", `${resources}/office-mcp/server.py`, "word", "{workspace}"],
      excel: ["uv", "run", "--no-project", "--with", "openpyxl==3.1.5", `${resources}/office-mcp/server.py`, "excel", "{workspace}"],
      powerpoint: ["uv", "run", "--no-project", "--with", "python-pptx==1.0.2", `${resources}/office-mcp/server.py`, "powerpoint", "{workspace}"],
      pdf: ["uv", "run", "--no-project", "--with", "pypdf==6.16.1", "--with", "reportlab==5.0.0", `${resources}/office-mcp/server.py`, "pdf", "{workspace}"],
    }
    for (const [format, command] of Object.entries(cards)) {
      const server = { type: "local", command } as Record<string, unknown>
      expect(applyMcpWritePolicy(`alpha-${format}`, server).ok).toBe(true)
      expect(server.command).toEqual([
        path.join(resources, "office-runtime", "bin", "python3"), "-I", "-B", path.join(resources, "office-mcp", "server.py"), format, WORKSPACE_MARKER,
      ])
    }
  })
})

// INT-mcp-and-plugin-platform I-04:Windows 的随包解释器是 office-runtime/python.exe(build-office-runtime.ts 的布局),
// 没有 bin/python3。写进命令的、就绪判断查的,都是这台机器上真有的那一个。
describe("Office runtime interpreter per platform", () => {
  test("on Windows the written command runs office-runtime/python.exe and passes the safety check", () => {
    const resources = fs.realpathSync(path.resolve(import.meta.dir, "../../../ext/resources"))
    const server = { type: "local", command: codepuppyOfficeInstallCommand("word") } as Record<string, unknown>
    expect(applyMcpWritePolicy("codepuppy-word", server, "win32").ok).toBe(true)
    expect((server.command as string[])[0]).toBe(path.join(resources, "office-runtime", "python.exe"))
    const mac = { type: "local", command: codepuppyOfficeInstallCommand("word") } as Record<string, unknown>
    expect(applyMcpWritePolicy("codepuppy-word", mac, "darwin").ok).toBe(true)
    expect((mac.command as string[])[0]).toBe(path.join(resources, "office-runtime", "bin", "python3"))
  })

  test("readiness looks for the platform's interpreter", () => {
    const windows = path.join(tmp, "windows-resources")
    const mac = path.join(tmp, "mac-resources")
    for (const [root, python] of [[windows, ["python.exe"]], [mac, ["bin", "python3"]]] as const) {
      fs.mkdirSync(path.join(root, "office-mcp"), { recursive: true })
      fs.writeFileSync(path.join(root, "office-mcp", "server.py"), "")
      fs.mkdirSync(path.join(root, "office-runtime", ...python.slice(0, -1)), { recursive: true })
      fs.writeFileSync(path.join(root, "office-runtime", ...python), "", { mode: 0o755 })
    }
    expect(officeRuntimeReadiness(windows, "win32")).toEqual({ ok: true })
    expect(officeRuntimeReadiness(mac, "win32")).toEqual({ ok: false, reason: "office-runtime-missing" })
    expect(officeRuntimeReadiness(mac, "darwin")).toEqual({ ok: true })
    expect(officeRuntimeReadiness(windows, "darwin")).toEqual({ ok: false, reason: "office-runtime-missing" })
  })
})

// ── REQ-105(#319):策略闸口交出的「执行物 digest」──────────────────────────────────────────
//
// 审计原文(2026-07-14 逐需求审计 · REQ-105):「receipt 记录条目版 1.0.0 而实际执行 0.1.8 且无包
// digest 字段」。今天条目已换成随包的 `mcp:codepuppy-excel`(卡片版本仍是 1.0.0),形态没变:卡片版本
// 命名连接器,**不命名它执行的字节**。这一组判据钉的就是「那份字节有没有一个可核对的名字」。
//
// 落点选在这里而不是 planner,是因为随包 server.py 的 realpath 本来就只有这道闸口在解 ——
// digest 必须与命令里那个被解出来的路径**同一次**取得,否则中间还留着一个「解的是 A、哈的是 B」
// 的缝。
describe("REQ-105 #319 — bundled Office artifact digest", () => {
  const bundledServer = path.resolve(import.meta.dir, `../../../ext/resources/${BUNDLED_OFFICE_SERVER_PATH}`)

  test("a passing Alpha Office verdict carries the content address of the bytes it just canonicalized", () => {
    const server = { type: "local", command: codepuppyOfficeInstallCommand("excel") } as Record<string, unknown>
    const verdict = applyMcpWritePolicy("codepuppy-excel", server)
    expect(verdict.ok).toBe(true)
    if (!verdict.ok) return
    // 期望值的锚点是**文件字节**,独立于被测代码:sha256 由 node:crypto 现算,不 import 生产的
    // 哈希助手结果、也不抄一个字面量常量。
    const independentFileHash = createHash("sha256").update(fs.readFileSync(bundledServer)).digest("hex")
    expect(verdict.artifactDigest).toBe(
      aggregateFilesDigest([{ path: BUNDLED_OFFICE_SERVER_PATH, sha256: independentFileHash }]),
    )
    // 且它真的**含着**那份字节:换成一个不可能的文件哈希,聚合值必须不同(否则实现可能压根
    // 没读文件,只是返回了一个常量/路径的哈希)。
    expect(verdict.artifactDigest).not.toBe(
      aggregateFilesDigest([{ path: BUNDLED_OFFICE_SERVER_PATH, sha256: "0".repeat(64) }]),
    )
  })

  test("the digest tracks content, not the path — different bytes at the same path differ", () => {
    const a = path.join(tmp, "server-a.py")
    const b = path.join(tmp, "server-b.py")
    fs.writeFileSync(a, "print('a')\n")
    fs.writeFileSync(b, "print('b')\n")
    expect(bundledOfficeServerDigest(a)).not.toBe(bundledOfficeServerDigest(b))
    // 同字节 = 同值(可复现,机器无关):内容地址,不是安装时间戳或随机数。
    const copy = path.join(tmp, "server-a-copy.py")
    fs.copyFileSync(a, copy)
    expect(bundledOfficeServerDigest(copy)).toBe(bundledOfficeServerDigest(a))
    expect(bundledOfficeServerDigest(a)).toMatch(/^sha256:[0-9a-f]{64}$/)
  })

  test("every other MCP reports no artifact digest — absent is 'not recorded', never 'audited'", () => {
    const verdict = applyMcpWritePolicy("markitdown", { type: "local", command: ["uvx", "markitdown-mcp@0.0.1a4"] })
    expect(verdict).toEqual({ ok: true })
    expect("artifactDigest" in verdict).toBe(false)
  })

  test("all four Alpha Office connectors report the same bundled artifact (one file, four entry modes)", () => {
    const digests = (["word", "excel", "powerpoint", "pdf"] as const).map((format) => {
      const verdict = applyMcpWritePolicy(`alpha-${format}`, { type: "local", command: codepuppyOfficeInstallCommand(format) })
      if (!verdict.ok) throw new Error(`${format}: ${verdict.reason}`)
      return verdict.artifactDigest
    })
    expect(new Set(digests).size).toBe(1)
    expect(digests[0]).toBe(bundledOfficeServerDigest(fs.realpathSync(bundledServer)))
  })
})
