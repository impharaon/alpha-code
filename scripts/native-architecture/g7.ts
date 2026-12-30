// G7 (ADR-059#runtime, design §4.9): the runtime lifecycle is the listed one and a deterministic test proves each part.
// The four runtime inputs are compared with what the sources really answer: `step_runtime_state` is evaluated for every
// state, event and flag (rust-flow.ts), and so are the names and scopes of the resource registry and the per-run
// invariants. The proof itself is tests/integration/runtime_lifecycle_g7.rs; this gate keeps it registered, unskipped
// and complete, so dropping a transition, a change, an invariant or a test fails here.
// What a send rests on is changed in the application or in the engine. That test makes the changes of the application and
// looks at what the next send goes out on. The others are made here, and the engine's own list of tools is asked.
// The races of the lifecycle have no list of inputs. RACES names them, and what a test has to do and to assert to settle
// each one; two of them need a call no window makes, so their proof is a unit test of the registry.
import assert from "node:assert/strict"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { type AgentEditor, type CatalogDeps, createCatalog } from "../../packages/ext/src/policy/catalog"
import type { ToolFacts } from "../../packages/ext/src/policy/identity"
import { createToolPolicyStore, type ToolPolicyStore } from "../../packages/ext/src/policy/resolver"
import { canonicalToolIdentity } from "../../packages/schema/src/tool-identity"
import type runtimeBenchmarks from "./baseline/runtime-benchmarks.json"
import type runtimeComponents from "./baseline/runtime-components.json"
import type runtimeResources from "./baseline/runtime-resources.json"
import type runtimeTransitions from "./baseline/runtime-transitions.json"
import { loadCrates, rustIdent } from "./g5"
import { type GateTest, readGateTests, readUnitTests } from "./gate-tests"
import type { checkPolicy } from "./rules"
import { type Place, type Value, ValueFlow } from "./rust-flow"
import { lineOf } from "./rust-items"

export type G7Rule = "transition" | "resource-kind" | "invalidation-axis" | "zero-per-run" | "gate-test" | "race"
export type G7Violation = { rule: G7Rule; subject: string; location: string; message: string }
export type RuntimeInputs = {
  transitions: typeof runtimeTransitions
  resources: typeof runtimeResources
  components: typeof runtimeComponents
  benchmarks: typeof runtimeBenchmarks
}
type Variant = { name: string; fields: Array<{ name: string; type: string }>; data: boolean }

const TARGET = "runtime_lifecycle_g7"
const TEST_FILE = "tests/integration/runtime_lifecycle_g7.rs"
const REGISTRY = "/src/runtime/resource_registry"
const CATALOG = "packages/ext/src/policy/catalog.ts"

/** A race of ADR-059#runtime: what its test calls or names itself, and the words each of its assertions has to hold.
 *  Neither the name of the test nor anything a helper does counts. */
type Race = { subject: string; unit?: true; settles: string; does: string[]; asserts: string[][] }
const RACES: Race[] = [
  {
    subject: "single-flight-shared-acquire", unit: true, settles: "threads that ask for one key at once share one start",
    does: ["spawn", "acquire_blocking"],
    asserts: [["handles"], ["stopped", "owned_children_remaining"]],
  },
  {
    subject: "waiter-cancel-partial", settles: "a request that is withdrawn leaves the start, and a lease each, to the others",
    does: ["cancel_waiter", "waits", "release"],
    asserts: [["RuntimeState::Starting"], ["poll", "AcquireError::Cancelled"], ["waiting"], ["handle"], ["lease_id"], ["started"]],
  },
  {
    subject: "waiter-cancel-last", settles: "the last request that is withdrawn ends the start, and its late instance is disposed of",
    does: ["cancel_waiter"],
    asserts: [["RuntimeState::Stopping"], ["told_to_give_up"], ["owned_children"], ["leases"], ["releases", "RuntimeState::Dormant"], ["poll", "AcquireError::Cancelled"]],
  },
  {
    subject: "idle-expiry-atomic-recheck", unit: true, settles: "an idle limit checks the generation and the leases again before it reclaims",
    does: ["expire_idle", "release", "acquire"],
    asserts: [["expire_idle", "TransitionError::StaleGeneration"], ["expire_idle", "TransitionError::StaleGeneration"], ["RuntimeState::Ready"]],
  },
  {
    subject: "stop-timeout-quarantine-no-dual-start", settles: "a stop out of time is quarantined, and nothing starts beside it",
    does: ["advance_millis", "stop_within_ms"],
    asserts: [["AcquireError::StopTimedOut"], ["RuntimeState::Degraded", "quarantined"], ["ask", "AcquireError::Quarantined"], ["started", "owned_children"], ["RuntimeState::Dormant"]],
  },
  {
    subject: "account-fence-revokes-late-and-unclaimed", settles: "an account change refuses who still waits, and a late result touches nothing of the new account",
    does: ["FenceChange::Account"],
    asserts: [["invalidate"], ["poll", "AcquireError::Fenced"], ["ask", "AcquireError::Fenced"], ["view", "before"], ["view", "is_none"], ["releases", "owned_children"]],
  },
  {
    subject: "window-close-scoped-lease-release", unit: true, settles: "a window that closes gives up its own leases and requests and no other",
    does: ["release_owned_by"],
    asserts: [["poll", "AcquireError::Cancelled"], ["RuntimeState::Ready", "leases"]],
  },
  {
    subject: "external-server-disconnect-only", settles: "quitting stops what is ours and only leaves what someone else runs",
    does: ["ServerOwner::External", "shutdown_and_drain"],
    asserts: [["stopped", "disconnected"], ["owned_children_remaining"], ["releases"], ["disconnects"], ["alive"]],
  },
  {
    subject: "changed-send-scan-bound", settles: "a change is what the next send goes out on, and no send reads every manifest",
    does: ["press_send", "make"],
    asserts: [["submitted", "number"], ["manifest_scans", "scans"], ["since", "before", "changed"], ["send", "before"], ["send", "after"]],
  },
]

/** One agent of the engine, the tools it has and what the user decided about them. */
type Desk = { tools: ToolFacts[]; store: ToolPolicyStore }
const notes = (origin: string): ToolFacts => ({
  technicalId: origin + "_echo", permission: origin + "_echo", identity: { source: "mcp", origin, name: "echo" }, authority: { kind: "not-asserted" },
})
const disable = ({ store }: Desk, tool: ToolFacts) =>
  store.setRecord({ selector: { level: "tool", canonical: canonicalToolIdentity(tool.identity) }, state: "disabled" })
/** The user has always had one tool switched off, and each change of `invalidateOn` made in the engine is one after which
 *  the agent has a tool that is off: the user switches it off, one it has turns out to be that one, or that one comes. */
const OFF = notes("off")
const IN_THE_ENGINE: Record<string, { makes: (desk: Desk) => unknown; off: ToolFacts }> = {
  policyRevision: { makes: desk => disable(desk, notes("mine")), off: notes("mine") },
  toolIdentity: { makes: desk => (desk.tools = [{ ...notes("mine"), identity: OFF.identity }]), off: OFF },
  registration: { makes: desk => (desk.tools = [notes("mine"), OFF]), off: OFF },
}

/** Why the tools `create` puts together do not follow a change that is made in the engine. */
export async function collectEngineChanges(create: (deps: CatalogDeps) => Pick<ReturnType<typeof createCatalog>, "prune"> = createCatalog) {
  const violations: G7Violation[] = []
  for (const [axis, { makes, off }] of Object.entries(IN_THE_ENGINE)) {
    const folder = mkdtempSync(join(tmpdir(), "g7-"))
    try {
      const store = createToolPolicyStore({ baseDir: folder, account: () => "one", workspace: () => "here", managed: async () => ({ status: "ok", ruleset: [], sources: [] }) })
      const desk: Desk = { tools: [notes("mine")], store }
      await disable(desk, OFF)
      const agent: ReturnType<AgentEditor["list"]>[number] = { id: "build", permissions: [] }
      const editor: AgentEditor = { list: () => [agent], update: (_, change) => change(agent) }
      let appends: (editor: AgentEditor) => void = () => {}
      // The engine puts the rules of its agents together anew, and whoever appends to them is asked again.
      const reload = async () => {
        agent.permissions = []
        appends(editor)
      }
      const { prune } = create({ tools: async () => desk.tools, snapshot: () => store.snapshot(), reload, log: () => {}, agents: async () => [agent],
        transform: async callback => {
          appends = callback
          await reload()
          return { dispose: async () => {} }
        } })
      const step = async () => {
        const cache = await prune({ agent: agent.id, tools: {} }, async () => false)
        const isOff = agent.permissions.some(rule => rule.action === canonicalToolIdentity(off.identity) && rule.effect === "deny")
        return cache + (isOff ? ", and it is off" : ", and it is on")
      }
      await step()
      const steps = [await step()]
      await makes(desk)
      steps.push(await step(), await step())
      const wanted = ["hit, and it is on", "miss, and it is off", "hit, and it is off"]
      if (steps.join() !== wanted.join()) {
        const message = "before, after and once more after a change of " + axis + " a step finds [" + steps.join("; ") + "], and not [" + wanted.join("; ") + "]"
        violations.push({ rule: "invalidation-axis", subject: axis, location: CATALOG, message: "G7 " + CATALOG + ": " + message })
      }
    } finally {
      rmSync(folder, { recursive: true, force: true })
    }
  }
  return violations
}

/** The variants of the enum at `path` with the names and types of their fields. */
function variantsOf(flow: ValueFlow, path: string): Variant[] {
  const found = flow.definitions.get(path)
  if (found?.item.kind !== "enum" || !found.item.body) return []
  const { tokens } = found.node
  const variants: Variant[] = []
  for (let idx = found.item.body[0] + 1; idx < found.item.body[1]; idx += 1) {
    if (tokens[idx]!.value === "#") {
      for (let depth = 0; ; idx += 1) {
        if (tokens[idx]!.value === "[") depth += 1
        if (tokens[idx]!.value === "]" && (depth -= 1) === 0) break
      }
      continue
    }
    if (tokens[idx]!.kind !== "ident") continue
    const variant: Variant = { name: tokens[idx]!.value, fields: [], data: ["{", "("].includes(tokens[idx + 1]?.value ?? "") }
    variants.push(variant)
    if (!variant.data) continue
    let depth = 0
    for (idx += 1; ; idx += 1) {
      if (["{", "(", "<", "["].includes(tokens[idx]!.value)) depth += 1
      if (["}", ")", ">", "]"].includes(tokens[idx]!.value) && (depth -= 1) === 0) break
      if (depth === 1 && tokens[idx]!.value === ":" && tokens[idx - 1]!.kind === "ident") {
        variant.fields.push({ name: tokens[idx - 1]!.value, type: tokens[idx + 1]?.value ?? "" })
      }
    }
  }
  return variants
}

/** The text a constant string holds. */
function textOf(value: Value) {
  return value.kind === "constant" && value.path.startsWith('"') ? (JSON.parse(value.path) as string) : undefined
}
function lastOf(value: Value | undefined) {
  return value?.kind === "constant" ? value.path.split("::").at(-1)! : undefined
}
function camel(name: string) {
  return name[0]!.toLowerCase() + name.slice(1)
}

/** The `wants` that stay without one of the `offers` when every offer serves one want at most. */
function unserved<Want, Offer>(wants: Want[], offers: Offer[], fits: (want: Want, offer: Offer) => boolean) {
  const served = new Map<Offer, Want>()
  const serve = (want: Want, tried: Set<Offer>): boolean => offers.some(offer => {
    if (tried.has(offer) || !fits(want, offer)) return false
    tried.add(offer)
    const other = served.get(offer)
    if (other !== undefined && !serve(other, tried)) return false
    served.set(offer, want)
    return true
  })
  return wants.filter(want => !serve(want, new Set()))
}
function proves(one: GateTest, race: Race) {
  return race.does.every(word => one.own.has(word))
    && !unserved(race.asserts, one.assertions, (words, assertion) => words.every(word => assertion.has(word))).length
}

export function collectG7Violations(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers">,
  inputs: RuntimeInputs,
): { violations: G7Violation[]; tests: number } {
  const violations: G7Violation[] = []
  const crates = loadCrates(files, rules.layers)
  const app = [...crates.values()].find(crate => crate.layer === "application")
  const contracts = [...crates.values()].find(crate => crate.layer === "contract")
  assert(app && contracts, "G7 the workspace has no application or contract crate")
  const all = [...crates.values()].map(crate => ({ ident: rustIdent(crate.name), roots: crate.roots }))
  const report = (rule: G7Rule, subject: string, location: string, message: string) =>
    violations.push({ rule, subject, location, message: "G7 " + location + ": " + message })

  const place = (flow: ValueFlow, path: string, fallback: string) => {
    const found = flow.definitions.get(path)
    return found ? found.node.file + ":" + lineOf(files.get(found.node.file) ?? "", found.node.tokens[found.item.head]?.offset) : fallback
  }
  const nowhere: Place = { file: "", offset: 0 }
  const constant = (path: string): Value => ({ kind: "constant", path, at: nowhere })
  /** What the method `method` of an enum answers for one of its variants. */
  const ask = (flow: ValueFlow, type: string, variant: Variant, method: string) =>
    flow.enter(type + "::" + method, [variant.data ? { kind: "built", type: type + "::" + variant.name, at: nowhere, parts: [] } : constant(type + "::" + variant.name)], nowhere)

  // ── the state machine ──
  const runtime = rustIdent(contracts.name) + "::runtime"
  const machine = new ValueFlow(all, rustIdent(contracts.name))
  const step = runtime + "::step_runtime_state"
  const stepAt = place(machine, step, contracts.root.file)
  const row = (from: string, event: string, to: string, guard: string) => from + " --" + event + "--> " + to + " [" + guard + "]"
  const listed = new Set(inputs.transitions.transitions.map(item => row(item.from, item.event, item.to, item.guard)))
  const states = variantsOf(machine, runtime + "::RuntimeState")
  const events = variantsOf(machine, runtime + "::RuntimeEvent")
  const taken = new Set<string>()
  for (const state of states) {
    for (const event of events) {
      // Each flag of the event both ways: a guard decides on it, so either answer belongs to the table.
      let cases: Array<Map<string, Value>> = [new Map()]
      for (const field of event.fields) {
        const values: Value[] = field.type === "bool" ? [constant("true"), constant("false")] : [{ kind: "unread", why: field.name, parts: [], at: nowhere }]
        cases = cases.flatMap(known => values.map(value => new Map([...known, [field.name, value]])))
      }
      const type = runtime + "::RuntimeEvent::" + event.name
      for (const fields of cases) {
        const given: Value = event.data ? { kind: "built", type, at: nowhere, parts: [], fields } : constant(type)
        const answer = machine.enter(step, [constant(runtime + "::RuntimeState::" + state.name), given], nowhere)
        for (const one of answer.kind === "either" ? answer.items : [answer]) {
          if (one.kind === "never") continue
          const [to, guard] = one.kind === "tuple" ? [lastOf(one.items[0]), lastOf(one.items[1])] : []
          if (to && guard) taken.add(row(state.name, event.name, to, guard))
          else {
            report("transition", state.name + "/" + event.name, stepAt,
              "what step_runtime_state answers to " + event.name + " in " + state.name + " cannot be followed" + (one.kind === "unread" ? " (" + one.why + ")" : ""))
          }
        }
      }
    }
  }
  for (const name of inputs.transitions.states) {
    if (!states.some(state => state.name === name)) report("transition", name, stepAt, "RuntimeState has no " + name)
  }
  for (const item of listed) if (!taken.has(item)) report("transition", item, stepAt, "the listed transition " + item + " is not taken by step_runtime_state")
  for (const item of taken) if (!listed.has(item)) report("transition", item, stepAt, "step_runtime_state takes " + item + ", which runtime-transitions.json does not list")

  // ── resources and invariants ──
  const flow = new ValueFlow(all, rustIdent(app.name))
  const own = rustIdent(app.name) + "::runtime"
  /** Compares the variants of an enum, by the name each one answers, with the listed names and with its `ALL`. */
  const named = (rule: G7Rule, type: string, method: string, listedNames: string[], source: string) => {
    const at = place(flow, type, app.root.file)
    const byName = new Map<string, Variant>()
    for (const variant of variantsOf(flow, type)) {
      const name = textOf(ask(flow, type, variant, method))
      if (name === undefined) report(rule, variant.name, at, type.split("::").at(-1) + "::" + variant.name + " answers no name")
      else if (byName.has(name) || !listedNames.includes(name)) report(rule, name, at, type.split("::").at(-1) + "::" + variant.name + " is named " + name + ", which " + source + " does not list once")
      else byName.set(name, variant)
    }
    for (const name of listedNames) if (!byName.has(name)) report(rule, name, at, name + " of " + source + " is missing in " + type.split("::").at(-1))
    return { at, byName }
  }
  const complete = (rule: G7Rule, path: string, wanted: string[], read: (value: Value) => string | undefined, at: string) => {
    const value = flow.constant(path)
    const held = value.kind === "tuple" ? value.items.map(read) : []
    for (const name of wanted) if (!held.includes(name)) report(rule, name, at, path.split("::").slice(-2).join("::") + " does not hold " + name)
  }

  const kindType = own + "::resource_registry::ResourceKind"
  const resources = inputs.resources.resources as Record<string, { shared: boolean; scope: string[] }>
  const kinds = named("resource-kind", kindType, "name", Object.keys(resources), "runtime-resources.json")
  complete("resource-kind", kindType + "::ALL", [...kinds.byName.values()].map(variant => variant.name), lastOf, kinds.at)
  for (const [name, variant] of kinds.byName) {
    const shared = ask(flow, kindType, variant, "is_shared")
    if (!(shared.kind === "constant" && shared.path === String(resources[name]!.shared))) {
      report("resource-kind", name, kinds.at, "is_shared of " + name + " must be " + resources[name]!.shared)
    }
    const scope = ask(flow, kindType, variant, "scope")
    const fields = scope.kind === "tuple" ? scope.items.map(item => camel(lastOf(item) ?? "?")) : ["?"]
    if (fields.join() !== resources[name]!.scope.join()) {
      report("resource-kind", name, kinds.at, "the scope of " + name + " must be [" + resources[name]!.scope.join(", ") + "], found [" + fields.join(", ") + "]")
    }
  }

  const zeroType = own + "::diagnostics::ZeroPerRun"
  const zeros = named("zero-per-run", zeroType, "name", inputs.benchmarks.zeroPerRun, "runtime-benchmarks.json zeroPerRun")
  complete("zero-per-run", zeroType + "::ALL", [...zeros.byName.values()].map(variant => variant.name), lastOf, zeros.at)

  // ── the tests that prove it ──
  const { tests, problems } = readGateTests(files, app.dir, TARGET, TEST_FILE)
  for (const problem of problems) report("gate-test", TARGET, problem.location, problem.message)
  const proven = (test: (one: GateTest) => boolean) => tests.some(test)
  const reads = (one: GateTest, file: string) => one.words.has("assert_eq") && [...one.strings].some(text => text.endsWith("/baseline/" + file))
  const need = (rule: G7Rule, subject: string, ok: boolean, message: string) => {
    if (!ok) report(rule, subject, TEST_FILE, message)
  }
  need("transition", "runtime-transitions.json", proven(one => reads(one, "runtime-transitions.json") && one.words.has("transitions") && one.words.has("step")),
    "no test compares the transitions a run took with runtime-transitions.json")
  need("resource-kind", "runtime-resources.json", proven(one => reads(one, "runtime-resources.json") && one.paths.has("ResourceKind::ALL")),
    "no test takes every resource kind through its life against runtime-resources.json")
  // What the test names as made in the engine is none of its own: that is asked in `collectEngineChanges`.
  for (const name of inputs.components.invalidateOn) {
    if (name in IN_THE_ENGINE) continue
    need("invalidation-axis", name, proven(one => reads(one, "runtime-components.json") && one.own.has("press_send") && one.strings.has(name)),
      "no test sends after a change of " + name)
  }
  need("zero-per-run", "runtime-benchmarks.json", proven(one => reads(one, "runtime-benchmarks.json") && one.words.has("verify")),
    "no test compares the invariants of a run with runtime-benchmarks.json")
  for (const [name, variant] of zeros.byName) {
    need("zero-per-run", name, proven(one => one.words.has("verify") && one.paths.has("count(ZeroPerRun::" + variant.name)), "no test counts " + name + " in a run")
    // In the test that reads the list: another one may name the same invariant for a run of its own.
    need("zero-per-run", name, proven(one => reads(one, "runtime-benchmarks.json") && one.words.has("unwrap_err") && one.strings.has(name) && one.paths.has("ZeroPerRun::" + variant.name)),
      "no test proves that a run breaking " + name + " is refused by that name")
  }

  const unitFile = app.dir + REGISTRY + "/tests.rs"
  const units = readUnitTests(files, app.dir, app.dir + REGISTRY + ".rs", unitFile)
  for (const [file, known, races] of [[unitFile, units, RACES.filter(race => race.unit)], [TEST_FILE, tests, RACES.filter(race => !race.unit)]] as const) {
    for (const race of unserved(races, known, (race, one) => proves(one, race))) {
      report("race", race.subject, file, "no test of its own proves " + race.subject + ": " + race.settles)
    }
  }
  return { violations, tests: tests.length }
}

/** Throws with every change the engine does not follow. */
export async function checkEngineChanges() {
  const violations = await collectEngineChanges()
  assert(violations.length === 0, violations.map(item => item.message).join("\n"))
}

/** Throws with every violation listed; returns what was checked otherwise. */
export function checkG7(files: Map<string, string>, rules: Pick<ReturnType<typeof checkPolicy>, "layers">, inputs: RuntimeInputs) {
  const { violations, tests } = collectG7Violations(files, rules, inputs)
  assert(violations.length === 0,
    "G7 " + violations.length + " runtime lifecycle violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return {
    transitions: inputs.transitions.transitions.length,
    kinds: Object.keys(inputs.resources.resources).length,
    axes: inputs.components.invalidateOn.length,
    invariants: inputs.benchmarks.zeroPerRun.length,
    races: RACES.length,
    tests,
  }
}
