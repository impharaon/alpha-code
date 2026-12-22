// G7 (ADR-059#runtime, design §4.9): the runtime lifecycle is the listed one and a deterministic test proves each part.
// The four runtime inputs are compared with what the sources really answer: `step_runtime_state` is evaluated for every
// state, event and flag (rust-flow.ts), and so are the names, scopes and axes of the resource registry, the capability
// cache and the per-run invariants. The proof itself is tests/integration/runtime_lifecycle_g7.rs; this gate keeps it
// registered, unskipped and complete, so dropping a transition, an axis, an invariant or a test fails here.
// The races of the lifecycle have no list of inputs. RACES names them, and what a test has to do and to assert to settle
// each one; two of them need a call no window makes, so their proof is a unit test of the registry.
import assert from "node:assert/strict"
import type runtimeBenchmarks from "./baseline/runtime-benchmarks.json"
import type runtimeComponents from "./baseline/runtime-components.json"
import type runtimeResources from "./baseline/runtime-resources.json"
import type runtimeTransitions from "./baseline/runtime-transitions.json"
import { loadCrates, rustIdent } from "./g5"
import { type GateTest, readGateTests, readUnitTests } from "./gate-tests"
import type { checkPolicy } from "./rules"
import type { Expr, Pattern } from "./rust-expr"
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
    subject: "warm-cache-invalidation-scan-bound", settles: "a change costs its own partition, and no send reads every manifest",
    does: ["warm", "invalidate", "snapshot_for_send"],
    asserts: [["ptr_eq", "held", "renewed"], ["manifest_scans"], ["partition_builds"], ["snapshot_hits"], ["full_scans_in_sends"]],
  },
]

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

/** Every match arm below `expr` with its pattern. */
function armsOf(expr: Expr): Array<{ pattern: Pattern; body: Expr }> {
  const found: Array<{ pattern: Pattern; body: Expr }> = []
  const queue: unknown[] = [expr]
  for (const next of queue) {
    if (Array.isArray(next)) queue.push(...next)
    else if (next && typeof next === "object") {
      const node = next as Record<string, unknown>
      if (node.kind === "match") found.push(...(node.arms as Array<{ pattern: Pattern; body: Expr }>))
      queue.push(...Object.values(node))
    }
  }
  return found
}
function namesOf(pattern: Pattern): string[] {
  if (pattern.kind === "or" || pattern.kind === "tuple") return pattern.items.flatMap(namesOf)
  return pattern.kind === "path" || pattern.kind === "variant" || pattern.kind === "struct" ? [pattern.segments.at(-1)!] : []
}
function isEmpty(expr: Expr) {
  return (expr.kind === "block" && !expr.statements.length && !expr.tail) || (expr.kind === "tuple" && !expr.items.length)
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

  // ── resources, axes and invariants ──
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

  const reasonType = own + "::capability_cache::InvalidateReason"
  const axes = named("invalidation-axis", reasonType, "axis", inputs.components.invalidateOn, "runtime-components.json invalidateOn")
  complete("invalidation-axis", reasonType + "::AXES", inputs.components.invalidateOn, textOf, axes.at)
  const handler = flow.source(own + "::capability_cache::CapabilityCache::invalidate")
  const handled = new Set((handler ? armsOf(handler.body) : []).filter(arm => !isEmpty(arm.body)).flatMap(arm => namesOf(arm.pattern)))
  for (const [name, variant] of axes.byName) {
    if (!handled.has(variant.name)) report("invalidation-axis", name, axes.at, "CapabilityCache::invalidate has no arm that acts on " + name)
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
  need("invalidation-axis", "runtime-components.json", proven(one => reads(one, "runtime-components.json") && one.words.has("invalidate")),
    "no test invalidates the listed axes of runtime-components.json")
  for (const [name, variant] of axes.byName) {
    need("invalidation-axis", name, proven(one => one.words.has("invalidate") && one.words.has("snapshot_for_send") && one.paths.has("InvalidateReason::" + variant.name)),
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
