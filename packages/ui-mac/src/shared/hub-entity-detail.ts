// 0.3.7 r2(docs/design/2026-12-10-037-ux-frames/frames.html#hub-skill-detail、#hub-agent-detail):定制中心单个技能 / 助手
// 详情的只读安全视图。main 从包账本里的条目或账本绑定过的本机文件算出来;renderer 只按它画,不自己读文件。
// 正文是去掉文件头的 Markdown,包里的密钥引用只留占位(`{secret:名}`),从不解出值。main 与 renderer 共用。

/** 要哪一个条目:包里的(按包、作用域与引擎看到的名字)或账本绑定过的本机文件(按绑定的身份)。 */
export type HubEntityRefV1 =
  | { source: "package"; kind: "skill" | "agent"; packageId: string; scopeKey: string; name: string }
  | { source: "native"; kind: "skill" | "command" | "agent"; file: string; entry: string; projectDir?: string }

/** 这个条目从哪来:某个扩展包、本机全局目录、当前项目、Code Puppy 自带。 */
export type HubEntityProvenanceV1 =
  | { kind: "package"; packageId: string; packageName: string; scopeKey: string; projectPath?: string }
  | { kind: "global" }
  | { kind: "project" }
  | { kind: "builtin" }

/** 写在技能 / 助手文件里的一条工具规则:预先允许、每次询问(只列出能用)、禁止。 */
export type HubEntityToolRuleV1 = { tool: string; pattern?: string; rule: "allow" | "ask" | "deny" }

export type HubEntityDetailV1 = {
  kind: "skill" | "agent"
  /** 引擎里的名字(调用命令、技能 id)。 */
  name: string
  displayName: string
  shortDescription?: string
  provenance: HubEntityProvenanceV1
  enabled: boolean
  /** 去掉文件头后的 Markdown 正文(技能的指令说明 / 助手的角色设定)。 */
  body: string
  /** 技能:能被用户以 `/名` 调用时的命令。 */
  command?: string
  /** 技能依赖的连接器(引擎里的服务名)。 */
  mcpDependencies: string[]
  rules: HubEntityToolRuleV1[]
  /** 技能目录里除 SKILL.md 以外的文件(相对技能目录),有上限。 */
  bundledFiles: { path: string; bytes: number }[]
  /** 助手:模型提示、推理档位、记忆、最大轮数。 */
  model?: string
  effort?: string
  memory?: string
  maxTurns?: number
  /** 助手启动时预载的技能:名字与显示名。 */
  preloadSkills: { name: string; displayName: string }[]
}

export type HubEntityDetailResultV1 = { ok: true; detail: HubEntityDetailV1 } | { ok: false; reason: "not-found" | "unreadable" }
