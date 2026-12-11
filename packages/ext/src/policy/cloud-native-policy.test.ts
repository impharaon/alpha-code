// #1897(AC-09,plan P3 与只读档核对):原生云工具的类默认与无人值守判定。无人值守判定读的是解析器的类默认,
// 不读档位伪动作上的豁免 —— 自动化只读档对付费工具与只读查询都拒,标准档直接执行(与今天同类的云 MCP 工具一致)。
import { describe, expect, test } from "bun:test"
import { CLOUD_NATIVE_TOOLS, CLOUD_READ_ONLY_TOOLS } from "../../../schema/src/codepuppy-cloud-tools"
import { toolFacts, type IdentityInput } from "./identity"
import { resolveToolPolicy } from "./resolver"
import { unattendedGateVerdict } from "./gate"
import { TIER_READ_ONLY_RESOURCES, isTierReadOnlyTool } from "../hub-tools"
import { canonicalToolIdentity } from "../../../schema/src/tool-identity"

const digest = `sha256:${"d".repeat(64)}`
const input: IdentityInput = {
  early: new Set(),
  earlyAmbiguous: false,
  mcp: new Map(),
  bundled: {
    authority: { kind: "codepuppy-bundled", bindingId: "plugin:ext", evidenceDigest: digest },
    tools: new Set(CLOUD_NATIVE_TOOLS),
    readable: new Map(),
  },
  extOrigin: "/Applications/Code Puppy.app/Contents/Resources/codepuppy-ext/plugin.js",
}
const facts = (name: string) => toolFacts({ id: name, name } as never, input)
const effective = (name: string) =>
  resolveToolPolicy({ subject: facts(name), caps: { managed: { status: "ok", ruleset: [], sources: [] } }, user: { status: "ok", records: [] } })

describe("#1897 原生云工具的类默认", () => {
  test("每个原生云工具默认询问(codepuppy-cloud 类)", () => {
    for (const name of CLOUD_NATIVE_TOOLS) expect(effective(name)).toMatchObject({ state: "ask", action: "ask", reason: { kind: "default" } })
  })
  test("只读名单只含免费的状态查询,按原生云服务来源精确匹配", () => {
    const listed = CLOUD_NATIVE_TOOLS.filter((name) => isTierReadOnlyTool(facts(name).identity))
    expect(listed).toEqual([...CLOUD_READ_ONLY_TOOLS])
    for (const name of CLOUD_READ_ONLY_TOOLS) expect(TIER_READ_ONLY_RESOURCES).toContain(canonicalToolIdentity(facts(name).identity))
    for (const paid of ["cloud_dispatch", "cloud_image_generate", "cloud_cancel", "cloud_video_understand"])
      expect(TIER_READ_ONLY_RESOURCES).not.toContain(canonicalToolIdentity(facts(paid).identity))
  })
})

describe("P3 无人值守判定不读档位豁免", () => {
  for (const name of ["cloud_dispatch", "cloud_image_generate", "cloud_status", "cloud_account_status"])
    test(name, () => {
      const subject = { effective: effective(name), rulesetAsks: false, tool: name }
      expect(unattendedGateVerdict("readonly", subject)).toMatchObject({ kind: "deny", denial: { reason: "readonly" } })
      expect(unattendedGateVerdict("standard", subject)).toEqual({ kind: "unchanged" })
    })
})
