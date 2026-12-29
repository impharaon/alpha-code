// Code Puppy catalog gate on OpenCode 2 (#725 group A, baseline S1 / ruling F6): the model never sees a tool the
// policy denies — neither as a direct tool nor inside the Code Mode catalog. Replaces the v1 identity hard-deny in
// permission/index.ts (`disabled()`) and the code-mode.ts / registry.ts takeovers.
//
// Mechanism (F6, first of the two options): deny rules injected into the ruleset OpenCode builds the tool snapshot
// from. `Tool.snapshot(permissions)` drops every tool whose whole-tool permission action is denied before splitting
// direct and Code Mode tools (packages/core/src/tool.ts `whollyDisabled`), and `SessionContext.select` passes the
// agent's rules merged with the session's (packages/core/src/session/context.ts). So Code Puppy appends, per agent:
//   · `{ action: <tool permission>, resource: "*", effect: "deny" }` for each policy-denied tool (catalog, Code Mode),
//     except one of the builtin edit family, whose action its siblings share (`EDIT_FAMILY`);
//   · `{ action: <canonical>, resource: "*", effect: "deny" }` and, for a document-axis ask the agent's
//     `tool-policy-default` does not waive, `{ action: <canonical>, resource: "*", effect: "ask" }` — the rules the
//     identity-axis `permission.assert` is judged by (gate.ts).
// The rules must come after every configured rule (OpenCode appends config `permissions` in an internal plugin that
// activates after configured plugins, packages/core/src/config/plugin/agent.ts), so the transform is registered once
// plugin activation has settled (`settle`), which also puts it after the extension's own transforms. A later activation loads
// that internal plugin again, behind these rules, when a plugin before it changed (an extension with plugin code is switched
// off). So they are placed anew after every activation (plugin.ts), and since its event may come later than the next call,
// every judgement first makes sure that they stand last (`settle`).
// `session.hook.context` (and `compaction` / `generate`, which carry the same tools) is the second layer for the request
// in flight: it removes denied direct tools, and while the tail rules are not in place yet it removes the Code Mode runner
// for that request (fail-closed).
import { canonicalToolIdentity } from "../../../schema/src/tool-identity"
import type { PermissionRule } from "./managed"
import { effectiveFor, evaluate } from "./gate"
import { CODE_MODE_TOOL, type ToolFacts } from "./identity"
import type { ToolPolicySnapshot } from "./resolver"
import type { PermissionCache } from "../../../util/src/codepuppy-permission-timing"
import { isComputerUseSpoof, isTierReadOnlyTool, namesBundledComputerUse } from "../hub-tools"
import { packageToolRule } from "./identity"
import { placedLast } from "../post-activation-tail"
import type { Invocation } from "@codepuppy/kernel"

export type PackageAgentPolicy = { invocation: Pick<Invocation, "availableTools" | "deniedTools">; bindings: Readonly<Record<string, string>> }

/**
 * I9: the tier pseudo-action the injected tier-carrier agents carry (`codepuppy-config-injection.ts`, L5). Its resource is
 * the tool's canonical identity, so a tier can waive the class-default ask for named tools only (BR-01: the helper's
 * read-only tools in 请求审批); `*` covers every tool.
 */
export const TOOL_POLICY_DEFAULT = "tool-policy-default"

/**
 * AC-12 (#2022; tool-identity baseline §5): OpenCode 2 registers write, edit and patch as direct tools under one
 * whole-tool permission action, `edit` (core tool/plugin write.ts, edit.ts, patch.ts: `codemode: false, permission: "edit"`),
 * and each one's own file permission check asks for `edit` too. A deny on that action would hide and refuse all three, so
 * one of them denied by identity is denied on its canonical identity only: `session.hook.context` / `compaction` /
 * `generate` remove it from each request (`prune`) and the gate refuses its calls. Rules on `edit` itself still cover all
 * three. Other tools that share an action keep the action deny: a Code Mode tool (worktree_remove under `edit`) has no
 * per-request removal from the Code Mode catalog, so its deny still hides its siblings (known limitation).
 */
const EDIT_FAMILY: ReadonlySet<string> = new Set(["write", "edit", "patch"])
const deniedByIdentityOnly = (facts: ToolFacts) => facts.identity.source === "builtin" && EDIT_FAMILY.has(facts.identity.name)

/** Rules Code Puppy appends to one agent's configured rules. */
export function catalogRules(
  configured: readonly PermissionRule[],
  tools: readonly ToolFacts[],
  snapshot: ToolPolicySnapshot,
  source?: PackageAgentPolicy,
): PermissionRule[] {
  const rules: PermissionRule[] = []
  const available = source?.invocation.availableTools
  const deniedBySource = (facts: ToolFacts) => source?.invocation.deniedTools.some(rule => (rule.pattern === undefined || rule.pattern === "*") && packageToolRule(rule, facts, source.bindings))
  const availableBySource = (facts: ToolFacts) => !available || available.some(rule => packageToolRule(rule, facts, source!.bindings))
  const actions = source && new Set(tools.filter(facts => availableBySource(facts) && !deniedBySource(facts)).map(facts => facts.permission))
  for (const facts of tools) {
    let canonical: string
    try {
      canonical = canonicalToolIdentity(facts.identity)
    } catch {
      rules.push({ action: facts.permission, resource: "*", effect: "deny" })
      continue
    }
    // SPEC-computer-use BR-04:一个只借用随包桌面操控服务名、却不是随包第一方权威的 MCP 工具是普通第三方 MCP —— 档位为随包工具写的
    // 规则(免问、只读放行、只读档整组 deny)都不归它;它的结论只由通用规则(`*`、`mcp:*`、档位 `*`)与文档判,并钉在规则尾部,
    // 压过那几条按名字写、它恰好也命中的规则。
    const spoof = isComputerUseSpoof(facts.identity, facts.authority)
    const own = spoof ? configured.filter((rule) => !namesBundledComputerUse(rule, TOOL_POLICY_DEFAULT)) : configured
    const effective = effectiveFor(facts, snapshot, own)
    if (effective.action === "deny") {
      if (!deniedByIdentityOnly(facts)) rules.push({ action: facts.permission, resource: "*", effect: "deny" })
      rules.push({ action: canonical, resource: "*", effect: "deny" })
      continue
    }
    if (deniedBySource(facts) || !availableBySource(facts)) {
      if (!actions?.has(facts.permission)) rules.push({ action: facts.permission, resource: "*", effect: "deny" })
      rules.push({ action: canonical, resource: "*", effect: "deny" })
      continue
    }
    // The tier's waiver is read per tool: its resource is the canonical identity (`*` = every tool).
    const tier = evaluate(TOOL_POLICY_DEFAULT, canonical, own)
    // BR-01 / BR-10: the helper's read-only lookup and status tools, which Code Puppy's own tier rules exempt, never ask in
    // an interactive tier — a user's earlier enable whose binding has since changed (every release re-digests the bundled
    // extension) cannot make them stricter. Every other tool keeps the rebind guard, whatever tier rule matched.
    // #1897: the same holds for `codepuppy_access` and the free cloud status queries (one list, hub-tools.ts).
    const hubRead = isTierReadOnlyTool(facts.identity, facts.authority)
    const waived =
      tier.effect === "allow" &&
      (effective.reason.kind === "default" || (effective.reason.kind === "binding-changed" && hubRead))
    if (spoof) {
      const identity = evaluate(canonical, "*", own).effect
      const verdict = identity === "deny" ? "deny" : identity === "ask" || (effective.action === "ask" && !waived) ? "ask" : "allow"
      rules.push({ action: canonical, resource: "*", effect: verdict })
      continue
    }
    if (effective.action === "ask" && !waived) rules.push({ action: canonical, resource: "*", effect: "ask" })
  }
  return rules
}

/**
 * Keeps `names` out of one request's tools after every later hook (#2022). Request hooks run in registration order on one
 * shared event (packages/core/src/plugin/hooks.ts), and the request builder takes a key back to the snapshot tool by its
 * name (packages/core/src/session/model-request.ts `byName`), so a plugin ordered after the policy could write a removed
 * name back, in place or by replacing the map. As `holdAsk` does for an ask (gate.ts), `tools` becomes an accessor fixed
 * on the event: each read drops the held names first; any other change a hook makes stands.
 */
function holdOut(event: { tools: Record<string, unknown> }, names: ReadonlySet<string>) {
  if (names.size === 0) return
  let tools = event.tools
  const read = () => {
    if (tools) for (const name of names) delete tools[name]
    return tools
  }
  read()
  Object.defineProperty(event, "tools", {
    get: read,
    set: (next: Record<string, unknown>) => {
      tools = next
    },
    enumerable: true,
    configurable: false,
  })
}

export interface CatalogDeps {
  readonly packageAgent?: (agent: string) => PackageAgentPolicy | undefined
  /** Facts for every registered tool (current registry). */
  readonly tools: () => Promise<readonly ToolFacts[]>
  readonly snapshot: () => Promise<ToolPolicySnapshot>
  /** Registers an agent transform on the plugin scope. */
  readonly transform: (callback: (editor: AgentEditor) => void) => Promise<{ dispose(): Promise<void> }>
  /** The rules the engine judges each agent by now, or only `agent`'s. */
  readonly agents: (
    agent?: string,
  ) => Promise<readonly { readonly id: string; readonly permissions: readonly PermissionRule[] }[]>
  readonly reload: () => Promise<void>
  readonly log: (message: string, extra?: Record<string, unknown>) => void
}

export interface AgentEditor {
  list(): readonly { id: string; permissions: PermissionRule[] }[]
  update(id: string, update: (agent: { permissions: PermissionRule[] }) => void): void
}

const rulesText = (rules: readonly PermissionRule[]) =>
  JSON.stringify(rules.map((rule) => [rule.action, rule.resource, rule.effect]))

export function createCatalog(deps: CatalogDeps) {
  /** Each agent's configured rules as the tail transform last saw them (before Code Puppy's own). */
  const configured = new Map<string, readonly PermissionRule[]>()
  /** Each agent's rules as the tail transform last left them, its own at the end. */
  const left = new Map<string, string>()
  let tools: readonly ToolFacts[] = []
  let snapshot: ToolPolicySnapshot | undefined
  let tail: "none" | "active" = "none"
  let signature = ""

  const apply = (editor: AgentEditor) => {
    for (const agent of editor.list()) {
      const before = [...agent.permissions]
      configured.set(agent.id, before)
      const extra = snapshot ? catalogRules(before, tools, snapshot, deps.packageAgent?.(agent.id)) : []
      left.set(agent.id, rulesText([...before, ...extra]))
      if (extra.length > 0) editor.update(agent.id, (draft) => draft.permissions.push(...extra))
    }
  }
  const placeLast = placedLast({ transform: deps.transform, apply })

  /** Recomputes the inputs; reloads agents when they changed so the next snapshot carries the new rules. */
  const refresh = async () => {
    const [nextTools, nextSnapshot] = await Promise.all([deps.tools(), deps.snapshot()])
    const nextSignature = JSON.stringify([nextSnapshot.revision, nextSnapshot.managed, nextTools.map((t) => [t.technicalId, t.permission, t.identity, t.authority, t.bindingDigest])])
    tools = nextTools
    snapshot = nextSnapshot
    if (nextSignature === signature) return false
    signature = nextSignature
    if (tail === "active") await deps.reload()
    return true
  }

  /** Puts the tail transform behind every other one, for the first time or again. */
  const place = async () => {
    await refresh()
    await placeLast()
    if (tail === "active") return
    tail = "active"
    deps.log("tool policy catalog rules active")
  }

  /**
   * Makes sure that the rules of `agent` (of every agent without one) end with Code Puppy's: placed when they never were, or
   * when something came behind them; otherwise this only compares. Returns true when this call placed them.
   */
  const settle = async (agent?: string) => {
    if (
      tail === "active" &&
      (await deps.agents(agent)).every((item) => left.get(item.id) === rulesText(item.permissions))
    )
      return false
    await place()
    return true
  }

  return {
    refresh,
    place,
    settle,
    tailActive: () => tail === "active",
    /** The agent's rules before Code Puppy's; undefined until the tail transform has seen the agent. */
    configured: (agent: string) => configured.get(agent),
    /**
     * Request hook body (`context`, `compaction`, `generate`): what it removes stays out of the request (`holdOut`). `denied`
     * judges each name against facts derived for the registry once for this request, by technical ID (#233: one derivation
     * per request, not one per tool). Says whether the rules the agents had still held (design §4.3 ⑥).
     */
    async prune(event: { agent: string; tools: Record<string, unknown> }, denied: (name: string, facts: ReadonlyMap<string, ToolFacts>) => Promise<boolean>): Promise<PermissionCache> {
      const first = tail !== "active"
      // Tools registered after the first prompt (an MCP server that connected later) get their rules now (review R1 #1).
      const changed = (await settle(event.agent)) || (await refresh())
      // A registration or reload runs every plugin's agent transform, which may change what facts read (an MCP entry a plugin
      // holds): the judge reads facts derived after them, as it did deriving per tool.
      const judged = changed ? await deps.tools() : tools
      const byId = new Map(judged.map((facts) => [facts.technicalId, facts]))
      const held = new Set<string>()
      for (const name of Object.keys(event.tools)) {
        if (name === CODE_MODE_TOOL) continue
        if (await denied(name, byId)) held.add(name)
      }
      // A disabled edit-family tool stays in the snapshot (`EDIT_FAMILY`), also when an earlier hook already took it out of
      // this request (the patch tool's per-model choice), so a later hook could name it again.
      for (const facts of tools)
        if (deniedByIdentityOnly(facts) && !held.has(facts.technicalId) && (await denied(facts.technicalId, byId))) held.add(facts.technicalId)
      // The first time, this request's Code Mode catalog was built without any of the rules.
      if (first) held.add(CODE_MODE_TOOL)
      holdOut(event, held)
      return first ? "bypass" : changed ? "miss" : "hit"
    },
  }
}
