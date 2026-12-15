// SPEC-computer-use BR-06(DESIGN §4.3 第 3 条):看不了图的模型调随包桌面操控里带可选 `include_screenshot` 的工具、且没有显式传值时,
// 在 `tool.execute.before` 里默认关掉截图,省去无意义的截屏;残余的图片块仍由引擎 model-request.ts 的 unsupportedParts 换成文字占位,
// 这里不另造剥图协议。只认随包第一方的那个服务(codepuppy-bundled 权威),同名的别的服务不改。
import type { ToolFacts } from "./policy/identity"
import { COMPUTER_USE_MCP_NAME, screenshotOffInput } from "../../ui-mac/src/shared/computer-use-service"

const PREFIX = `${COMPUTER_USE_MCP_NAME}_`

export function createComputerUseHooks(deps: {
  /** 已铸好的工具身份与权威(policy.factsFor)。 */
  facts: (tool: string) => Promise<ToolFacts | undefined>
  /** 本会话所选模型能不能看图(引擎模型目录;查不到 ⇒ undefined,不改入参)。 */
  seesImages: (sessionID: string) => Promise<boolean | undefined>
}) {
  return {
    async beforeExecute(event: { tool: string; sessionID: string; input: unknown }) {
      if (!event.tool.startsWith(PREFIX)) return
      const facts = await deps.facts(event.tool)
      if (facts?.identity.source !== "mcp" || facts.identity.origin !== COMPUTER_USE_MCP_NAME || facts.authority.kind !== "codepuppy-bundled") return
      const input = screenshotOffInput(facts.identity.name, event.input, await deps.seesImages(event.sessionID))
      if (input) event.input = input
    },
  }
}
