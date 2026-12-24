import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { UNSANDBOXED_AGENT } from "../../../ext/host/shared/permission-tier"
// codepuppy-governance — 上游能力治理层(REQ-037):原生 agent/skill/command 的隐藏/禁用/重写。
//
// 真源是 state/packages.db 的 builtin_governance。knownAgents 与策略一起提交，恢复时重建
// state/engine/governance-materialized.json；用户 config.jsonc 始终由用户持有。
//
// 保护名单(硬校验,loud 拒绝):
//   - 上游 load-bearing:compaction(禁则自动压缩必崩,compaction.ts:328)/ title / summary → 拒 disable;
//   - alpha 注入 agent(codepuppy-automation 等,S18 X2)→ 拒 disable + hide(禁掉 = 自动化静默失效);
//   - build = 引擎兜底 agent → disable 需 confirm(UI 二次确认)。
//
// 机制依据(REQ-037 档,2026-07-05 代码确证):agent `disable` 删除/`hidden` UI 过滤/同名字段覆盖;
// skill 走全局 `permission.skill` 按名 deny(泄漏:斜杠菜单仍见 → 同名 command 占位模板诚实缓解);
// command 只可同名覆盖不可移除(内置 /init /review)。

import { isExtensionName } from "../shared/extension-name"
import type { BuiltinPolicyEdit } from "./ext-config"
import type { Reader } from "./packages-store"
import { packagesStore } from "./packages-store/service"
// REQ-067 / #1522:上游自带、Code Puppy 出厂即禁的技能(customize-opencode 永久禁用)。`#1698`(design §10 R7):常量住在 ext
// (禁用由 ext 的技能 / 权限钩子执行),main 直接 import 同一份;旧治理里的解禁记录一律不认。
import { FACTORY_DENIED_SKILLS } from "../../../ext/src/factory-deny"

export interface BuiltinPolicy {
  version: 1
  mode: "denylist" | "allowlist"
  agents: {
    hide: string[]
    disable: string[]
    /** allowlist 模式下允许显示的 agent 名(denylist 模式忽略) */
    allow: string[]
    /** 同名字段级覆盖(prompt/model/permission/description/temperature/steps) */
    override: Record<string, Record<string, unknown>>
  }
  skills: {
    deny: string[]
    /** 旧治理字段保留兼容形状;#1522 弃用技能的解禁记录一律清洗。 */
    allowFactory: string[]
  }
  commands: { override: Record<string, { template: string; description?: string }> }
}


export const DEFAULT_BUILTIN_POLICY: BuiltinPolicy = {
  version: 1,
  mode: "denylist",
  agents: { hide: [], disable: [], allow: [], override: {} },
  skills: { deny: [], allowFactory: [] },
  commands: { override: {} },
}

/** 上游 load-bearing agent:disable 直接拒绝(compaction 必崩;title/summary 为引擎内部消费)。 */
export const HARD_PROTECTED_AGENTS = ["compaction", "title", "summary"] as const
/** alpha 注入 agent(S18 X2):disable/hide 都拒绝 —— 治理它们 = 自动化/只读/请求审批档静默失效。 */
export const CODEPUPPY_INJECTED_AGENTS = ["codepuppy-readonly", "codepuppy-ask", UNSANDBOXED_AGENT] as const
/** 引擎兜底 agent:disable 需 confirm(全禁抛错/回退语义见上游 agent.ts:328-340)。 */
export const CONFIRM_AGENTS = ["build"] as const

/** agent 字段级覆盖允许的字段(上游 ConfigAgentV1 已验证面;prompt 即 system prompt)。 */
const AGENT_OVERRIDE_FIELDS = new Set(["prompt", "model", "permission", "description", "temperature", "steps", "variant", "color"])
/** 任意输入 → 合法 BuiltinPolicy(字段级白名单清洗;renderer 传入的 gov 一律过此关)。 */
export function normalizeBuiltinPolicy(raw: unknown): BuiltinPolicy {
  const r = raw as Partial<BuiltinPolicy> | undefined
  if (r && r.version === 1 && (r.mode === "denylist" || r.mode === "allowlist")) {
    return {
      version: 1,
      mode: r.mode,
      agents: {
        hide: asNames(r.agents?.hide),
        disable: asNames(r.agents?.disable),
        allow: asNames(r.agents?.allow),
        override: asOverrides(r.agents?.override),
      },
      skills: {
        // REQ-067:出厂默认禁项从 deny 收敛剔除(它们不靠用户治理记录;历史数据自愈)
        deny: asNames(r.skills?.deny).filter((n) => !(FACTORY_DENIED_SKILLS as readonly string[]).includes(n)),
        allowFactory: [],
      },
      commands: { override: asCommandOverrides(r.commands?.override) },
    }
  }
  return structuredClone(DEFAULT_BUILTIN_POLICY)
}

export function readBuiltinPolicy(): BuiltinPolicy {
  try {
    return packagesStore().read(db => policyRecord(db).policy)
  } catch {
    /* missing/corrupt → default(诚实:空治理,不猜) */
  }
  return structuredClone(DEFAULT_BUILTIN_POLICY)
}

const asNames = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x) => typeof x === "string" && isExtensionName(x)) : []
// codex M3:字段值按类型校验 —— 坏值(temperature:"hot")进 home jsonc 会让引擎整份 config 解码失败
const OVERRIDE_FIELD_OK: Record<string, (v: unknown) => boolean> = {
  prompt: (v) => typeof v === "string",
  model: (v) => typeof v === "string",
  description: (v) => typeof v === "string",
  variant: (v) => typeof v === "string",
  color: (v) => typeof v === "string",
  temperature: (v) => typeof v === "number" && Number.isFinite(v),
  steps: (v) => typeof v === "number" && Number.isInteger(v) && v > 0,
  permission: (v) => !!v && typeof v === "object" && !Array.isArray(v),
}
const asOverrides = (v: unknown): Record<string, Record<string, unknown>> => {
  if (!v || typeof v !== "object") return {}
  const out: Record<string, Record<string, unknown>> = {}
  for (const [name, fields] of Object.entries(v as Record<string, unknown>)) {
    if (!isExtensionName(name) || !fields || typeof fields !== "object") continue
    const picked: Record<string, unknown> = {}
    for (const [f, val] of Object.entries(fields as Record<string, unknown>))
      if (AGENT_OVERRIDE_FIELDS.has(f) && OVERRIDE_FIELD_OK[f]?.(val)) picked[f] = val
    if (Object.keys(picked).length) out[name] = picked
  }
  return out
}
const asCommandOverrides = (v: unknown): Record<string, { template: string; description?: string }> => {
  if (!v || typeof v !== "object") return {}
  const out: Record<string, { template: string; description?: string }> = {}
  for (const [name, o] of Object.entries(v as Record<string, any>)) {
    if (!isExtensionName(name) || typeof o?.template !== "string" || !o.template.trim()) continue
    out[name] = { template: o.template, ...(typeof o.description === "string" ? { description: o.description } : {}) }
  }
  return out
}

export type Violation = { kind: "agent" | "skill" | "command"; name: string; reason: string }

/** 保护名单硬校验(apply 前;confirmBuildDisable 由 UI 二次确认后传入)。 */
export function validateBuiltinPolicy(gov: BuiltinPolicy, confirmBuildDisable: boolean): Violation[] {
  const v: Violation[] = []
  for (const n of gov.agents.disable) {
    if ((HARD_PROTECTED_AGENTS as readonly string[]).includes(n))
      v.push({ kind: "agent", name: n, reason: `受保护:禁用 ${n} 会破坏引擎(compaction 自动压缩必崩 / title·summary 为内部消费),已拒绝` })
    if ((CODEPUPPY_INJECTED_AGENTS as readonly string[]).includes(n))
      v.push({ kind: "agent", name: n, reason: `受保护:${n} 是 Code Puppy 注入的功能载体(自动化等),禁用会使其静默失效,已拒绝` })
    if ((CONFIRM_AGENTS as readonly string[]).includes(n) && !confirmBuildDisable)
      v.push({ kind: "agent", name: n, reason: `build 是引擎兜底 agent,禁用需在确认框中确认(未确认,已拒绝)` })
  }
  for (const n of gov.agents.hide) {
    if ((CODEPUPPY_INJECTED_AGENTS as readonly string[]).includes(n))
      v.push({ kind: "agent", name: n, reason: `受保护:${n} 是 Code Puppy 注入的功能载体,隐藏会使其入口消失,已拒绝` })
  }
  return v
}

/** 计算需要物化到 home jsonc 的叶子编辑集(声明式:desired 全量,diff 由 apply 层做)。 */
export function materializeEdits(gov: BuiltinPolicy, visibleAgents: string[]): BuiltinPolicyEdit[] {
  const edits: BuiltinPolicyEdit[] = []
  const hideSet = new Set(gov.agents.hide)

  // allowlist 模式:可见 agent 中未列名者一律 hidden(保护名单 + alpha 注入豁免)
  if (gov.mode === "allowlist") {
    const allow = new Set(gov.agents.allow)
    for (const n of visibleAgents) {
      if (!isExtensionName(n)) continue
      if (allow.has(n)) continue
      if ((HARD_PROTECTED_AGENTS as readonly string[]).includes(n)) continue
      if ((CODEPUPPY_INJECTED_AGENTS as readonly string[]).includes(n)) continue
      hideSet.add(n)
    }
  }
  for (const n of hideSet) edits.push({ path: ["agent", n, "hidden"], value: true })
  for (const n of gov.agents.disable) edits.push({ path: ["agent", n, "disable"], value: true })
  for (const [n, fields] of Object.entries(gov.agents.override))
    for (const [f, val] of Object.entries(fields)) edits.push({ path: ["agent", n, f], value: val })

  // skills deny:叶子写 permission.skill.<n>(append 在既有键之后 → 引擎 findLast 命中 deny);
  // 若用户完全没有 permission.skill,补一个 "*"="allow" 打底(不带它引擎默认仍 allow,但显式化防歧义)。
  if (gov.skills.deny.length) {
    edits.push({ path: ["permission", "skill", "*"], value: "allow", onlyIfAbsent: true })
    for (const n of gov.skills.deny) {
      edits.push({ path: ["permission", "skill", n], value: "deny" })
      // 键入兜底占位(REQ-066 后菜单已隐藏,此模板只服务手动键入全名):诚实说明,非误导执行。
      // REQ-062 T4:customize-opencode 的占位额外指路接替者 customize-codepuppy。
      const successor = n === "customize-opencode" ? `定制 Code Puppy 请改用 /customize-codepuppy(Code Puppy 自带的定制指南技能)。` : ""
      edits.push({ path: ["command", n, "description"], value: `(已禁用)该技能已在 Code Puppy 治理中禁用` })
      edits.push({ path: ["command", n, "template"], value: `该技能(${n})已在 Code Puppy 的治理设置中被禁用。请告知用户:此技能不可用;如需恢复,到 定制中心 → 已安装 → 内置(上游) 解除禁用。${successor}不要尝试其它方式执行该技能。` })
    }
  }
  for (const [n, o] of Object.entries(gov.commands.override)) {
    edits.push({ path: ["command", n, "template"], value: o.template })
    if (o.description) edits.push({ path: ["command", n, "description"], value: o.description })
  }
  return edits
}

export type ApplyResult = { ok: boolean; reason?: string; violations: Violation[]; written: number; removedStale: number }

export async function applyBuiltinPolicy(gov: BuiltinPolicy, visibleAgents: string[], confirmBuildDisable = false): Promise<ApplyResult> {
  const policy = normalizeBuiltinPolicy(gov)
  const violations = validateBuiltinPolicy(policy, confirmBuildDisable)
  if (violations.length) return { ok: false, reason: violations.map(item => item.reason).join("; "), violations, written: 0, removedStale: 0 }
  try {
    return await packagesStore().mutate("save-config", async () => {}, db => {
      const previous = policyRecord(db)
      const knownAgents = [...new Set([...previous.knownAgents, ...visibleAgents.filter(isExtensionName)])]
      const edits = materializeEdits(policy, knownAgents)
      const desired = new Set(edits.map(edit => edit.path.join("\0")))
      const stale = materializeEdits(previous.policy, previous.knownAgents).filter(edit => !desired.has(edit.path.join("\0")))
      db.prepare("INSERT INTO builtin_governance (id,policy_json,updated_at) VALUES (1,?,?) ON CONFLICT(id) DO UPDATE SET policy_json=excluded.policy_json,updated_at=excluded.updated_at").run(JSON.stringify({ ...policy, knownAgents }), new Date().toISOString())
      return { value: { ok: true, violations: [], written: edits.length, removedStale: stale.length }, afterCommit: [{ kind: "runtime-snapshot" }, { kind: "engine-projection" }, { kind: "engine-reload", scope: "global" }] }
    })
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : String(cause), violations: [], written: 0, removedStale: 0 } }
}

export function resetBuiltinPolicy() { return applyBuiltinPolicy(DEFAULT_BUILTIN_POLICY, [], true) }

function policyRecord(db: Reader) {
  const row = db.prepare("SELECT policy_json FROM builtin_governance WHERE id = 1").get()
  const raw = row ? JSON.parse(String(row.policy_json)) : undefined
  return { policy: normalizeBuiltinPolicy(raw), knownAgents: asNames(raw?.knownAgents) }
}

/** A disposable projection: replay needs only the committed policy and known agent names. */
export function projectBuiltinPolicy(db: Reader, userDataPath: string) {
  const record = policyRecord(db)
  const edits = materializeEdits(record.policy, record.knownAgents)
  const document: Record<string, unknown> = {}
  for (const edit of edits) {
    let parent = document
    for (const key of edit.path.slice(0, -1)) {
      parent[key] ??= {}
      parent = parent[key] as Record<string, unknown>
    }
    parent[edit.path.at(-1)!] = edit.value
  }
  writeLayerFile(layoutPaths(userDataPath).governanceMaterialized, JSON.stringify({ keys: edits.map(edit => edit.path), document }))
}

export function protectionInfo() {
  return {
    hard: [...HARD_PROTECTED_AGENTS],
    codepuppyInjected: [...CODEPUPPY_INJECTED_AGENTS],
    confirm: [...CONFIRM_AGENTS],
  }
}
