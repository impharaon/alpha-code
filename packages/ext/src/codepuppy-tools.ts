// codepuppy-tools — ext 自己的工具(codepuppy_document / reload / echo / access / ping),`#1665` 起是 OpenCode 2 的
// promise 工具形状,经 `tool.transform` 的 `editor.add` 注册(清点表 P8)。工具表文字一律取自 context-injection.ts 的
// 登记簿(REQ-157 `#1284`:内联字面量 = 绕过登记簿,咽喉测试当场红)。
//
// 2.x 的工具上下文只有 sessionID / agent / messageID / id(`packages/schema/src/tool.ts` Tool.Context),没有 directory /
// worktree:插件的 `setup` 是按 Location 跑的,所以目录取本 Location(`context.location`),worktree 取它所属项目的根。
// `codemode: false`:与 v1 一样作为一等工具出现在模型工具表里,不进 Code Mode 的目录。

import type { Plugin } from "@opencode/plugin"
import type { Info as ToolInfo } from "@opencode/plugin/promise/tool"
import { documentToolForLocation } from "./document-register"
import { cloudAccessState } from "./cloud-access"
import { TOOL_TEXT } from "./context-injection"
import type { HubBridge } from "./hub-bridge"
import type { ReloadScheduler } from "./reload-scheduler"

export function createCodePuppyTools(input: {
  context: Pick<Plugin.Context, "location" | "mcp">
  reloads: Pick<ReloadScheduler, "request">
  /** #1897:登录态与云工具是否可用,读 main 推来的就绪态(cloud-access.ts)。 */
  bridge: Pick<HubBridge, "available" | "cloudAccess" | "refreshCloudAccess">
}): ToolInfo[] {
  const { context, reloads, bridge } = input
  const directory = context.location.directory
  return [
    documentToolForLocation(context.location),
    {
      name: "codepuppy_reload",
      description: TOOL_TEXT.codepuppy_reload.description,
      input: {
        type: "object",
        properties: { reason: { type: "string", description: TOOL_TEXT.codepuppy_reload.args.reason } },
        additionalProperties: false,
      },
      options: { codemode: false },
      async execute(args: { reason?: string }, ctx) {
        const reason = args.reason ?? ""
        reloads.request({ scope: { directory }, reason: reason ? `codepuppy_reload: ${reason}` : "codepuppy_reload" })
        return {
          content:
            "reload scheduled — it runs as soon as no reply is in progress in this workspace (this one included); newly created skills/agents/commands are available from the NEXT message in this session." +
            (reason ? `\nreason: ${reason}` : ""),
          metadata: { ok: true, scheduled: true, directory, sessionID: ctx.sessionID },
        }
      },
    },
    {
      name: "codepuppy_echo",
      description: TOOL_TEXT.codepuppy_echo.description,
      input: {
        type: "object",
        properties: {
          text: { type: "string", description: TOOL_TEXT.codepuppy_echo.args.text },
          shout: { type: "boolean", description: TOOL_TEXT.codepuppy_echo.args.shout },
        },
        required: ["text"],
        additionalProperties: false,
      },
      options: { codemode: false },
      async execute(args: { text: string; shout?: boolean }, ctx) {
        const shout = args.shout === true
        return {
          content: `codepuppy_echo: ${shout ? args.text.toUpperCase() : args.text}`,
          metadata: { sessionID: ctx.sessionID, directory, shout },
        }
      },
    },
    {
      name: "codepuppy_access",
      description: TOOL_TEXT.codepuppy_access.description,
      input: { type: "object", properties: {}, additionalProperties: false },
      options: { codemode: false },
      async execute() {
        // 先向 main 现取一次(推送是变化时才来),取不到就用最后一次推送。
        if (bridge.available) await bridge.refreshCloudAccess().catch(() => undefined)
        const access = cloudAccessState(bridge)
        return {
          content: JSON.stringify({
            logged_in: access.state !== "logged-out",
            state: access.state,
            cloud_tools_enabled: access.state === "ready",
            login_hint: access.loginHint,
          }),
          metadata: {},
        }
      },
    },
    {
      name: "codepuppy_ping",
      description: TOOL_TEXT.codepuppy_ping.description,
      input: {
        type: "object",
        properties: { note: { type: "string", description: TOOL_TEXT.codepuppy_ping.args.note } },
        additionalProperties: false,
      },
      options: { codemode: false },
      async execute(args: { note?: string }) {
        const worktree = context.location.project.directory
        const suffix = args.note ? ` (${args.note})` : ""
        return { content: `pong${suffix}\ndirectory: ${directory}\nworktree: ${worktree}`, metadata: { directory, worktree } }
      },
    },
  ]
}
