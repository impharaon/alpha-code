// SPEC-computer-use BR-06 / AC-03:纯文本模型默认不请求截图。
import { describe, expect, test } from "bun:test"
import { createComputerUseHooks } from "./computer-use-hooks"
import { COMPUTER_USE_TOOLS } from "../../ui-mac/src/shared/computer-use-service"

const bundled = { kind: "codepuppy-bundled", bindingId: "computer-use", evidenceDigest: `sha256:${"b".repeat(64)}` }
const screenshotTool = Object.entries(COMPUTER_USE_TOOLS).find(([, spec]) => spec.screenshot)![0]
const plainTool = Object.entries(COMPUTER_USE_TOOLS).find(([, spec]) => !spec.screenshot)![0]
const facts = (name: string, authority: { kind: string } = bundled) => async () =>
  ({ technicalId: `codepuppy-computer-use_${name}`, permission: `codepuppy-computer-use_${name}`, identity: { source: "mcp", origin: "codepuppy-computer-use", name }, authority }) as never

async function run(name: string, input: unknown, sees: boolean | undefined, authority?: { kind: string }) {
  const event = { tool: `codepuppy-computer-use_${name}`, sessionID: "ses_1", input }
  await createComputerUseHooks({ facts: facts(name, authority), seesImages: async () => sees }).beforeExecute(event)
  return event.input
}

describe("include_screenshot default", () => {
  test("a model that cannot see images gets include_screenshot:false on tools that take it", async () => {
    expect(await run(screenshotTool, { window_id: 3 }, false)).toEqual({ window_id: 3, include_screenshot: false })
  })

  test("left alone: an image model, an unknown model, an explicit value, a tool without the option, another server", async () => {
    expect(await run(screenshotTool, { window_id: 3 }, true)).toEqual({ window_id: 3 })
    expect(await run(screenshotTool, { window_id: 3 }, undefined)).toEqual({ window_id: 3 })
    expect(await run(screenshotTool, { window_id: 3, include_screenshot: true }, false)).toEqual({ window_id: 3, include_screenshot: true })
    expect(await run(plainTool, { a: 1 }, false)).toEqual({ a: 1 })
    expect(await run(screenshotTool, { window_id: 3 }, false, { kind: "not-asserted" })).toEqual({ window_id: 3 })
    const other = { tool: "other_get_window_state", sessionID: "s", input: { x: 1 } }
    let asked = false
    await createComputerUseHooks({ facts: async () => { asked = true; return undefined }, seesImages: async () => false }).beforeExecute(other)
    expect(asked).toBe(false)
    expect(other.input).toEqual({ x: 1 })
  })
})
