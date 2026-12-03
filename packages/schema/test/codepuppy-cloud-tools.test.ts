// #1897(DESIGN-desktop-cloud-standardization D-11/D-16):原生云工具的分类、识别与退役名单(plan I1、I3、I4)。
import { describe, expect, test } from "bun:test"
import {
  CLOUD_NATIVE_TOOLS,
  CLOUD_READ_ONLY_TOOLS,
  CLOUD_SERVICE_ORIGIN,
  RETIRED_MODEL_IDENTIFIERS,
  RETIRED_PERMISSION_KEYS,
  cloudFacadeOperationName,
  isCloudFacadeTool,
} from "../src/codepuppy-cloud-tools.js"
import { classDefaultState, classifyTool } from "../src/codepuppy-tool-policy.js"
import type { ToolAuthority, ToolIdentity } from "../src/tool-identity.js"

const DIGEST = `sha256:${"b".repeat(64)}`
const cloud: ToolAuthority = { kind: "codepuppy-cloud", bindingId: "native:codepuppy-cloud", evidenceDigest: DIGEST }
const bundled: ToolAuthority = { kind: "codepuppy-bundled", bindingId: "bundled", evidenceDigest: DIGEST }
const none: ToolAuthority = { kind: "not-asserted" }
const native = (name: string): ToolIdentity => ({ source: "plugin", origin: CLOUD_SERVICE_ORIGIN, name })

describe("I1 原生云工具的策略类", () => {
  test("codepuppy-cloud 权威的插件工具归云类,默认询问", () => {
    const cls = classifyTool({ identity: native("cloud_dispatch"), authority: cloud })
    expect(cls).toBe("codepuppy-cloud")
    expect(classDefaultState(cls!)).toBe("ask")
  })
  test("随包扩展的其余插件工具仍是 plugin 类(#1578 AC5)", () => {
    expect(classifyTool({ identity: { source: "plugin", origin: "ext", name: "codepuppy_reload" }, authority: bundled })).toBe("plugin")
    expect(classifyTool({ identity: native("cloud_dispatch"), authority: none })).toBe("plugin")
  })
})

describe("I3 新旧记录的云识别与操作名", () => {
  test("原生 part 与 0.2.8/0.3.0 的 MCP part 得到同一个操作名", () => {
    for (const [nativeName, legacy] of [
      ["cloud_dispatch", "dispatch"],
      ["cloud_web_search", "web_search"],
      ["cloud_image_generate", "image_generate"],
      ["cloud_status", "status"],
    ] as const) {
      const now = { identity: native(nativeName), authority: cloud }
      const old = { identity: { source: "mcp" as const, origin: "codepuppy", name: legacy }, authority: cloud }
      expect(isCloudFacadeTool(now)).toBe(true)
      expect(isCloudFacadeTool(old)).toBe(true)
      expect(cloudFacadeOperationName(now)).toBe(legacy)
      expect(cloudFacadeOperationName(old)).toBe(legacy)
    }
  })
  test("历史 MCP 记录里名单外的短名原样返回", () => {
    expect(cloudFacadeOperationName({ identity: { source: "mcp", origin: "codepuppy", name: "await" }, authority: none })).toBe(
      "await" as never,
    )
  })
  test("冒名的插件工具不被识别", () => {
    expect(isCloudFacadeTool({ identity: native("cloud_dispatch"), authority: none })).toBe(false)
    expect(isCloudFacadeTool({ identity: { source: "plugin", origin: "ext", name: "cloud_dispatch" }, authority: cloud })).toBe(false)
    expect(isCloudFacadeTool({ identity: native("cloud_unknown"), authority: cloud })).toBe(false)
    expect(cloudFacadeOperationName({ identity: native("cloud_dispatch"), authority: bundled })).toBeUndefined()
  })
})

describe("I4 名单与设计逐字一致", () => {
  test("原生工具、只读查询与退役名单", () => {
    expect([...CLOUD_NATIVE_TOOLS]).toEqual([
      "cloud_web_search",
      "cloud_web_fetch",
      "cloud_vision",
      "cloud_image_generate",
      "cloud_decide",
      "cloud_account_status",
      "cloud_dispatch",
      "cloud_status",
      "cloud_cancel",
      "cloud_video_understand",
    ])
    expect([...CLOUD_READ_ONLY_TOOLS]).toEqual(["cloud_account_status", "cloud_status"])
    expect([...RETIRED_MODEL_IDENTIFIERS]).toEqual([
      "codepuppy_register",
      "codepuppy_await",
      "codepuppy_artifacts",
      "codepuppy_dispatch",
      "codepuppy_status",
      "codepuppy_cancel",
      "codepuppy_video_understand",
      "codepuppy_web_search",
      "codepuppy_web_fetch",
      "codepuppy_vision",
      "codepuppy_decide",
      "codepuppy_account_status",
    ])
    expect([...RETIRED_PERMISSION_KEYS]).toEqual(["bash", "task", "list"])
  })
})
