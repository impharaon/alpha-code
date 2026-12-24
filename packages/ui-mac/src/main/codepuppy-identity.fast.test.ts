import { describe, expect, test } from "bun:test"
import { buildCodePuppyCapabilities, buildCodePuppyIdentity } from "../../../ext/host/main/codepuppy-identity"

// `#1414`(CODE-2):入参从「env 派生的三个布尔」换成「两条腿各自的**工具表在场性**」——
// 本函数不再自己判「能不能搜网」(那是勘破 §6 点名的第四处各算各的),只把在场性折成提示事实。
// 判据与真闸同源的保证落在调用点 `engine-explicit-config.ts` + 闸门
// `websearch-prompt-tool-parity.test.ts`;本文件只钉这个折叠本身。
// `#1897`(ADR-055,ADR-005 第 0 层):云那一行只看主进程的云能力就绪态,与对话用平台还是自带密钥无关。
describe("sidecar identity capability facts", () => {
  test.each([
    [
      "登录且就绪:两条搜网腿都在",
      { localWebSearch: true, cloudWebSearch: true, cloudAccess: "ready" as const },
      { websearch: true, cloudReady: true, computerUse: false },
    ],
    [
      "续期中:本地腿在,云工具未就绪",
      { localWebSearch: true, cloudWebSearch: false, cloudAccess: "recovering" as const },
      { websearch: true, cloudReady: false, computerUse: false },
    ],
    [
      "登出",
      { localWebSearch: true, cloudWebSearch: false, cloudAccess: "logged-out" as const },
      { websearch: true, cloudReady: false, computerUse: false },
    ],
    [
      "kill-switch:两条搜网腿都不在,云工具仍就绪",
      { localWebSearch: false, cloudWebSearch: false, cloudAccess: "ready" as const },
      { websearch: false, cloudReady: true, computerUse: false },
    ],
  ])("%s snapshot", (_, input, expected) => {
    const caps = buildCodePuppyCapabilities(input)

    expect(caps).toEqual(expected)
    expect(buildCodePuppyIdentity(caps).includes("- Web search is enabled")).toBe(expected.websearch)
  })

  test("就绪:逐个列出调用方给的原生云工具,不列别的;未就绪:说云工具存在、先调 codepuppy_access,不列名单", () => {
    const tools = ["cloud_dispatch", "cloud_status", "cloud_image_generate"]
    const ready = buildCodePuppyIdentity({ cloudReady: true }, tools)
    for (const name of tools) expect(ready).toContain(`\`${name}\``)
    expect(ready).not.toContain("`cloud_web_search`")
    expect(ready).not.toContain("codepuppy_access")

    for (const caps of [{ cloudReady: false }, {}]) {
      const waiting = buildCodePuppyIdentity(caps, tools)
      expect(waiting).toContain("`codepuppy_access`")
      expect(waiting).toContain("`cloud_*`")
      for (const name of tools) expect(waiting).not.toContain(`\`${name}\``)
    }
  })

  // SPEC-computer-use BR-08:桌面操控那一行只在随包包启用时出现,点名工具命名空间与入口工具。
  // #2018:这些工具在 Code Mode 里,所以那一行写的是 `execute` 里 `tools["codepuppy-computer-use"]` 的调用形状与技能。
  test("computer use: the line appears only when the bundled package is enabled", () => {
    const on = buildCodePuppyCapabilities({ localWebSearch: true, cloudWebSearch: false, cloudAccess: "logged-out", computerUse: true })
    expect(on.computerUse).toBe(true)
    const line = buildCodePuppyIdentity(on).split("\n").find((text) => text.startsWith("- Computer use is on"))
    expect(line).toContain("inside `execute`")
    expect(line).toContain('`tools["codepuppy-computer-use"].list_windows({})`')
    expect(line).toContain("`computer-use` skill")
    const off = buildCodePuppyCapabilities({ localWebSearch: true, cloudWebSearch: false, cloudAccess: "logged-out" })
    expect(off.computerUse).toBe(false)
    expect(buildCodePuppyIdentity(off)).not.toContain("codepuppy-computer-use")
  })

  test("提示里没有任何云 MCP 时代的说法(`cloud.*` 网关、codepuppy_ 云短名)", () => {
    for (const caps of [{ cloudReady: true, websearch: true }, { cloudReady: false }])
      for (const text of [buildCodePuppyIdentity(caps, ["cloud_dispatch"])]) {
        expect(text).not.toContain("`cloud.*`")
        expect(text).not.toMatch(/codepuppy_(dispatch|await|status|artifacts|web_search)/)
      }
  })
})
