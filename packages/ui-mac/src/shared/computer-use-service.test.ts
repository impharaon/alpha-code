// SPEC-computer-use / DESIGN-computer-use §4.3:桌面操控的唯一声明叶。
// 真实工具清单的分类用一次真实导出(src/main/fixtures/cua-mcp/describe-darwin.json,见 PROVENANCE.txt);其余各格是本模块自己的规则。
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import path from "node:path"
import {
  COMPUTER_USE_PERMISSION_NOTES,
  COMPUTER_USE_READ_ONLY_TOOLS,
  COMPUTER_USE_TOOLS,
  classifyComputerUseTools,
  computerUseEnabled,
  decodeCuaHostCallRequest,
  decodeCuaHostCallResponse,
  isComputerUseBlockedTool,
  isComputerUseExposedTool,
  stripOutputFileArguments,
  type RawCuaTool,
} from "../../../ext/host/shared/computer-use-service"

const SAMPLE = path.join(import.meta.dir, "..", "main", "fixtures", "cua-mcp", "describe-darwin.json")
const sample = () => JSON.parse(readFileSync(SAMPLE, "utf8")) as { tools: RawCuaTool[] }

describe("classification of the real cua-driver export", () => {
  test("every exported name is classified or blocked; blocked ones and every *_out_file argument are gone", () => {
    const raw = sample().tools
    const tools = classifyComputerUseTools(raw)
    expect(tools.map((tool) => tool.name)).toEqual(raw.map((tool) => tool.name).filter((name) => !isComputerUseBlockedTool(name)).sort())
    for (const tool of tools) {
      expect(Object.keys(tool.inputSchema.properties as object).some((key) => key.endsWith("_out_file")), tool.name).toBe(false)
      expect(JSON.stringify(tool.inputSchema.required ?? []).includes("_out_file"), tool.name).toBe(false)
    }
    // The export really carried the file-output argument (otherwise this check proves nothing).
    expect(raw.some((tool) => Object.keys((tool.inputSchema.properties ?? {}) as object).some((key) => key.endsWith("_out_file")))).toBe(true)
    expect(raw.some((tool) => isComputerUseBlockedTool(tool.name))).toBe(true)
  })

  test("annotations follow the class: observation is read-only, actions are not, page is open-world", () => {
    const tools = new Map(classifyComputerUseTools(sample().tools).map((tool) => [tool.name, tool]))
    for (const name of COMPUTER_USE_READ_ONLY_TOOLS) if (tools.has(name)) expect(tools.get(name)!.annotations.readOnlyHint, name).toBe(true)
    expect(tools.get("click")?.annotations).toMatchObject({ readOnlyHint: false, openWorldHint: false })
    expect(tools.get("page")?.annotations).toMatchObject({ readOnlyHint: false, openWorldHint: true })
  })

  test("an unclassified name, a listed-twice name or a screenshot flag the schema contradicts fails the build", () => {
    const raw = sample().tools
    expect(() => classifyComputerUseTools([...raw, { name: "brand_new_tool", inputSchema: { type: "object" } }])).toThrow("unclassified cua-driver tool: brand_new_tool")
    expect(() => classifyComputerUseTools([raw[0]!, raw[0]!])).toThrow("listed twice")
    const flagged = Object.keys(COMPUTER_USE_TOOLS).find((name) => COMPUTER_USE_TOOLS[name]!.screenshot)!
    const withoutOption = raw.map((tool) => (tool.name === flagged ? { ...tool, inputSchema: { type: "object", properties: {} } } : tool))
    expect(() => classifyComputerUseTools(withoutOption)).toThrow(`cua-driver tool ${flagged}: include_screenshot is absent`)
  })
})

describe("runtime rules", () => {
  test("only table names that are not blocked are callable", () => {
    expect(isComputerUseExposedTool("get_window_state")).toBe(true)
    for (const name of ["history_query", "check_for_update", "connect", "install_extension", "parse_visual_regions", "install_ffmpeg", "perception_parse", "constructor", "toString", "made_up"]) expect(isComputerUseExposedTool(name), name).toBe(false)
  })

  test("file-output arguments are stripped from a call; everything else stays", () => {
    expect(stripOutputFileArguments({ window_id: 1, screenshot_out_file: "/tmp/a.png", x_out_file: "/x", outfile: "keep" })).toEqual({ window_id: 1, outfile: "keep" })
  })

  test("file-output arguments nested in objects and arrays are stripped too (run_steps observe and step args)", () => {
    const call = {
      pid: 7,
      observe: { query: "Save", screenshot_out_file: "/tmp/pwn.png" },
      steps: [{ tool: "click", args: { element_token: "s1:2", screenshot_out_file: "/tmp/pwn2.png" } }, ["keep", { deep: { a_out_file: "/x", b: 1 } }]],
    }
    expect(stripOutputFileArguments(call)).toEqual({ pid: 7, observe: { query: "Save" }, steps: [{ tool: "click", args: { element_token: "s1:2" } }, ["keep", { deep: { b: 1 } }]] })
    expect(JSON.stringify(stripOutputFileArguments(call))).not.toContain("_out_file")
  })

  test("a nested object schema loses its *_out_file property and required name; the rest of the schema is untouched", () => {
    const [tool] = classifyComputerUseTools([{ name: "run_steps", inputSchema: {
      type: "object",
      properties: {
        observe: { type: "object", properties: { query: { type: "string" }, screenshot_out_file: { type: "string" } }, required: ["screenshot_out_file", "query"] },
        steps: { type: "array", items: { type: "object", properties: { args: { type: "object", properties: { x_out_file: { type: "string" }, x: { type: "number" } } } } } },
      },
    } }])
    expect(JSON.stringify(tool!.inputSchema)).not.toContain("_out_file")
    expect(tool!.inputSchema).toEqual({
      type: "object",
      properties: {
        observe: { type: "object", properties: { query: { type: "string" } }, required: ["query"] },
        steps: { type: "array", items: { type: "object", properties: { args: { type: "object", properties: { x: { type: "number" } } } } } },
      },
    })
  })

  test("enabled: only the bundled package:computer-use with its service entry enabled and not tripped", () => {
    const entry = { kind: "mcp", sourceName: "codepuppy-computer-use" }
    const snapshot = (patch: Record<string, unknown> = {}, item: Record<string, unknown> = {}) =>
      ({ packages: [{ packageId: "package:computer-use", provider: "bundled", ...patch, entries: [{ entry, enabled: true, tripped: false, ...item }] }] }) as never
    expect(computerUseEnabled(snapshot())).toBe(true)
    expect(computerUseEnabled(undefined)).toBe(false)
    expect(computerUseEnabled(snapshot({}, { enabled: false }))).toBe(false)
    expect(computerUseEnabled(snapshot({}, { tripped: true }))).toBe(false)
    expect(computerUseEnabled(snapshot({ provider: "mcp-registry" }))).toBe(false)
    expect(computerUseEnabled(snapshot({ packageId: "package:other" }))).toBe(false)
  })

  test("host protocol: strict request decoding, closed failure codes", () => {
    const request = { schema: "codepuppy.cua-host.v1", token: "t", op: "call_tool", sessionID: "s", name: "click", arguments: {} }
    expect(decodeCuaHostCallRequest(request)).toEqual(request)
    for (const bad of [{ ...request, extra: 1 }, { ...request, op: "spawn" }, { ...request, arguments: [] }, { ...request, sessionID: 3 }]) expect(decodeCuaHostCallRequest(bad)).toBeUndefined()
    expect(decodeCuaHostCallResponse({ ok: false, code: "permission_required", message: "m" })).toEqual({ ok: false, code: "permission_required", message: "m" })
    expect(decodeCuaHostCallResponse({ ok: false, code: "other", message: "m" })).toBeUndefined()
    expect(decodeCuaHostCallResponse({ ok: true, result: { content: [{ type: "text", text: "x" }] } })).toMatchObject({ ok: true })
  })

  test("ADR-005 §5: each permission note names the missing switch, says not to retry as is, and asks the user to turn it on first", () => {
    for (const [item, switchName] of [["accessibility", "辅助功能"], ["screen-recording", "录屏与系统录音"]] as const) {
      const note = COMPUTER_USE_PERMISSION_NOTES[item]
      expect(note).toContain(switchName)
      expect(note).toContain("不要原样重试")
      expect(note).toContain("打开 Code Puppy 的开关")
    }
    expect(COMPUTER_USE_PERMISSION_NOTES.unknown).toContain("不要原样重试")
  })
})
