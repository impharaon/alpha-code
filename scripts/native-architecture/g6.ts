// G6 Part A (ADR-060#boundaries HC-05, design §6.6): the application is composed in one place, and in the Production
// profile every capability of capability-wiring.json stands on a real adapter of one of its declared crates.
//
// The gate does not look for suspicious names. It evaluates `bootstrap.rs::production_host` through the composition
// (rust-flow.ts) up to `DesktopHost::assemble` and asks of each wired port what it was built from. A port that ends in
// `None`, in an implementation that only refuses, in a type reaching no declared adapter, or in something the gate
// cannot follow fails with its place and capability. Other profiles are composed by other arms and are not asked.
// An engine that starts on demand counts as provided: dormant is its normal state (ADR-059#runtime). What starts it has
// to be the engine adapter: an activator that reaches no type of codepuppy-engine, or one that can only answer that it
// did not start, provides nothing.
// Part B, the behaviour behind the wiring, is tests/integration/production_composition_g6.rs.
import assert from "node:assert/strict"
import { type CapabilityWiring, type ModuleStandards, portDefiner } from "./foundation"
import { loadCrates, rustIdent } from "./g5"
import { readGateTests } from "./gate-tests"
import { type checkPolicy, lexRust } from "./rules"
import { fieldTypes, type Built, type Definition, type Implementation, type Place, type Value, ValueFlow } from "./rust-flow"
import { findImpls, implHeader, lineOf } from "./rust-items"

export type G6Rule = "assembly-site" | "production-entry" | "port-provider" | "stand-in" | "gate-test"
export type G6Violation = { rule: G6Rule; capability?: string; location: string; message: string }

/** Where the Production route carries each port: the struct it passes through and the field that holds it. The last
 *  one is what the host receives. A port of the baseline without a row here fails, so a new one cannot go unasked. */
const CARRIERS: Record<string, Array<[struct: string, field: string]>> = {
  AccountGateway: [["ProductionPorts", "account_gateway"], ["HostEnvironment", "gateway"], ["HostParts", "gateway"]],
  CredentialSealer: [["ProductionPorts", "credential_sealer"], ["HostParts", "credentials"]],
  RegistrationSource: [["ProductionPorts", "registration"], ["HostEnvironment", "registration"], ["HostParts", "registration"]],
  PromptTransportPort: [["ProductionPorts", "prompts"], ["HostEnvironment", "prompts"], ["HostParts", "prompts"]],
  PromptReconcilePort: [["ProductionPorts", "prompts"], ["HostEnvironment", "prompts"], ["HostParts", "prompts"]],
  EngineControlPort: [["ProductionPorts", "engine_control"], ["HostEnvironment", "engine_control"], ["HostParts", "engine_control"]],
  ApprovalReplyPort: [["ProductionPorts", "approvals"], ["HostEnvironment", "approvals"], ["HostParts", "approvals"]],
  "Ports::persist_policy": [["HostParts", "policy"]],
  "Ports::record_decision_state": [["HostParts", "approval_journal"]],
  AutomationEnginePort: [["ProductionPorts", "automation_engine"], ["HostEnvironment", "automation_engine"], ["HostParts", "automation_engine"]],
  WorkspaceFsPorts: [["ProductionPorts", "workspace_fs"], ["HostEnvironment", "workspace_fs"], ["HostParts", "workspace_fs"]],
  PreviewReadPort: [["ProductionPorts", "preview_reader"], ["HostEnvironment", "preview_reader"], ["HostParts", "preview_reader"]],
  "Ports::commit_enabled": [["HostParts", "packages"]],
  "Ports::commit_document": [["ProductionPorts", "settings"], ["HostEnvironment", "settings"], ["HostParts", "settings"]],
  CloudTransportPort: [["ProductionPorts", "cloud_transport"], ["HostEnvironment", "cloud_transport"], ["HostParts", "cloud_transport"]],
}
const ENGINE = "codepuppy-engine"
const ACTIVATOR = "EngineActivatorPort"
/** The traits of the application that start an engine, each with the method that does it. */
const STARTERS: Record<string, string> = { [ACTIVATOR]: "activate_engine", EngineLauncher: "connect_engine" }
const TARGET = "production_composition_g6"
const TEST_FILE = "tests/integration/production_composition_g6.rs"

function short(path: string) {
  return path.split("::").at(-1)!
}

/** Every place that names `DesktopHost::assemble`, whether it calls it or passes it on. */
function assemblySites(files: Map<string, string>, dir: string, flow: ValueFlow, host: string) {
  const sites: Place[] = []
  for (const [file, raw] of [...files].sort(([a], [b]) => (a < b ? -1 : 1))) {
    // Tests count too: a host built past the composition is not the host the application runs.
    if (!file.startsWith(dir + "/src/") || !file.endsWith(".rs")) continue
    const tokens = lexRust(raw, file)
    const node = [...flow.definitions.values()].find(found => found.node.file === file)?.node
    const impls = findImpls(tokens, file).map(item => ({ item, self: implHeader(tokens, item).selfType }))
    for (const [idx, tok] of tokens.entries()) {
      if (tok.kind !== "ident" || tok.value !== "assemble" || tokens[idx - 1]?.value !== "::") continue
      const chain: string[] = []
      let at = idx - 2
      if (tokens[at]?.value === ">") {
        for (; at >= 0 && tokens[at]!.value !== "<"; at -= 1) if (tokens[at]!.kind === "ident") chain.unshift(tokens[at]!.value)
      } else {
        for (; tokens[at]?.kind === "ident"; at -= 2) {
          chain.unshift(tokens[at]!.value)
          if (tokens[at - 1]?.value !== "::") break
        }
      }
      const enclosing = impls.findLast(({ item }) => idx > item.body![0] && idx < item.body![1])?.self
      const path = chain[0] === "Self" && enclosing ? enclosing : chain
      const offset = tokens[at]?.offset ?? tok.offset ?? 0
      const type = node ? flow.resolve(node, offset, path) : path.join("::")
      if (type === host || path.at(-1) === short(host)) sites.push({ file, offset: tok.offset ?? 0 })
    }
  }
  return sites
}

/** The functions and methods of the application that hand out a host of their own, not a borrowed one. */
function hostBuilders(flow: ValueFlow, own: string, host: string) {
  const functions = [...flow.definitions.values()].filter(found => found.item.kind === "fn")
  const methods = flow.implementations.flatMap(found => [...found.methods.values()].map(method => ({ ...method, path: found.type + "::" + method.name })))
  return [...functions, ...methods].filter(({ crate, node, item }) => {
    if (crate !== own) return false
    const signature = node.tokens.slice(item.head, item.body?.[0] ?? item.end)
    const arrow = signature.findLastIndex((tok, idx) => tok.value === ">" && signature[idx - 1]?.value === "-")
    return arrow !== -1 && signature.some((tok, idx) => idx > arrow && tok.value === short(host) && signature[idx - 1]!.value !== "&")
  }).map(found => found.path)
}

/** Runs `launch` for `LaunchMode::Window` and tells why the window it shows is not one of the host `entry` built. */
function windowOffProduction(crates: ConstructorParameters<typeof ValueFlow>[0], own: string, host: string, builders: string[], launch: Definition, entry: string) {
  const [opened, app] = [host + "::window", host + "::window::app"]
  const flow = new ValueFlow(crates, own, new Map([
    ...builders.map((path): [string, string] => [path, host]),
    [host + "::open_window", opened], [host + "::open_window_with", opened], [opened + "::app", app], [app + "::run", "()"],
  ]))
  const start = { file: launch.node.file, offset: launch.node.tokens[launch.item.head]?.offset ?? 0 }
  const mode: Value = { kind: "constant", path: flow.resolve(launch.node, start.offset, ["LaunchMode", "Window"]), at: start }
  flow.enter(launch.path, [{ kind: "built", type: "the options", at: start, parts: [], fields: new Map([["mode", mode]]) }], start)
  const second = flow.sunk.find(call => call.path !== entry && builders.includes(call.path))
  if (second) return { at: second.at, why: short(second.path) + " builds another host for it" }
  const unknown = flow.unfollowed.find(call => call.name.startsWith("open_window") && call.at.file === launch.node.file)
  if (unknown) return { at: unknown.at, why: "what it is opened on cannot be followed" }
  const shown = flow.sunk.some(call => call.path === app + "::run" && flow.reach(call.args[0]!).some(value => value.type === host))
  return shown ? undefined : { at: start, why: "no window of that host is opened and run" }
}

export function collectG6Violations(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers">,
  wiring: CapabilityWiring,
  moduleStandards: ModuleStandards,
): { violations: G6Violation[]; ports: number } {
  const violations: G6Violation[] = []
  const crates = loadCrates(files, rules.layers)
  const app = [...crates.values()].find(crate => crate.layer === "application")
  assert(app, "G6 the workspace has no application crate")
  const own = rustIdent(app.name)
  const composition = app.dir + "/src/composition/"
  const host = [own, "application", "DesktopHost"].join("::")
  const modules = [...crates.values()].map(crate => ({ ident: rustIdent(crate.name), roots: crate.roots }))
  const flow = new ValueFlow(modules, own, new Map([[host + "::assemble", host]]))
  const where = (at: Place) => at.file + ":" + lineOf(files.get(at.file) ?? "", at.offset)
  const reported = new Set<string>()
  const report = (rule: G6Rule, at: Place, message: string, capability?: string) => {
    const location = where(at)
    const text = "G6 " + location + ": " + (capability ? "[" + capability + "] " : "") + message
    if (reported.has(text)) return
    reported.add(text)
    violations.push({ rule, capability, location, message: text })
  }
  const bootstrap = app.dir + "/src/bootstrap.rs"

  // (0) Part B runs, and takes every capability through the Production profile.
  const { tests, problems } = readGateTests(files, app.dir, TARGET, TEST_FILE)
  for (const problem of problems) violations.push({ rule: "gate-test", location: problem.location, message: "G6 " + problem.location + ": " + problem.message })
  const onProduction = tests.filter(one => one.paths.has("CompositionProfile::Production") && one.words.has("assert_eq"))
  if (!onProduction.some(one => [...one.strings].some(text => text.endsWith("/baseline/capability-wiring.json")))) {
    report("gate-test", { file: TEST_FILE, offset: 0 }, "no test compares the capabilities it takes through Production with capability-wiring.json")
  }
  for (const { id } of wiring.capabilities) {
    if (!onProduction.some(one => one.strings.has(id))) report("gate-test", { file: TEST_FILE, offset: 0 }, "no test takes the capability through Production", id)
  }

  // (1) One place assembles a host, and it belongs to the composition.
  if (!flow.definitions.has(host)) report("assembly-site", { file: app.root.file, offset: 0 }, "DesktopHost is not defined in the application module")
  const sites = assemblySites(files, app.dir, flow, host)
  for (const site of sites) {
    if (!site.file.startsWith(composition)) report("assembly-site", site, "DesktopHost::assemble is used outside composition/; every host is built by Composition::desktop_host")
  }
  const inside = sites.filter(site => site.file.startsWith(composition))
  if (!inside.length) report("assembly-site", { file: composition + "mod.rs", offset: 0 }, "the composition never calls DesktopHost::assemble")
  for (const extra of inside.slice(1)) report("assembly-site", extra, "a second DesktopHost::assemble; the first is at " + where(inside[0]!))

  // (2) The window of the application stands on the Production profile.
  const launch = flow.definitions.get(own + "::bootstrap::launch")
  const entry = flow.definitions.get(own + "::bootstrap::production_host")
  if (!launch?.item.body || !entry?.item.body) {
    report("production-entry", { file: bootstrap, offset: 0 }, "bootstrap must define launch and production_host")
    return { violations, ports: 0 }
  }
  const entryAt = { file: entry.node.file, offset: entry.node.tokens[entry.item.head]?.offset ?? 0 }
  const off = windowOffProduction(modules, own, host, hostBuilders(flow, own, host), launch, entry.path)
  if (off) report("production-entry", off.at, "the window of the application is not opened on production_host: " + off.why)
  const argument = (why: string): Value => ({ kind: "unread", why, parts: [], at: entryAt })
  const produced = flow.enter(entry.path, [argument("the data root"), argument("the workspace")], entryAt)
  if (flow.sunk.length !== 1 || !flow.reach(produced).some(value => value.type === host)) {
    report("production-entry", entryAt, flow.sunk.length
      ? "production_host builds " + flow.sunk.length + " hosts; it must return the one it assembles"
      : "production_host cannot be followed to DesktopHost::assemble" + (produced.kind === "unread" ? " (" + produced.why + ")" : ""))
    if (!flow.sunk.length) return { violations, ports: 0 }
  }
  const wanted = own + "::composition::profiles::CompositionProfile::Production"
  const composed = flow.literals.get(own + "::composition::profiles::ComposedHost") ?? []
  for (const built of composed) {
    const profile = built.fields?.get("profile")
    if (!(profile?.kind === "constant" && profile.path === wanted)) report("production-entry", built.at, "production_host composes a profile other than Production")
  }
  if (!composed.length) report("production-entry", entryAt, "production_host composes no profile")

  // (3) Every required port of every capability, along the whole route.
  const domains = new Map([...crates.values()].filter(crate => crate.layer === "domain").map(crate => [rustIdent(crate.name), crate.name]))
  const consumers = new Map(moduleStandards.portTargets.map(port => [port.symbol, portDefiner(port)]))
  const byType = new Map<string, Implementation[]>()
  for (const found of flow.implementations) byType.set(found.type, [...(byType.get(found.type) ?? []), found])
  const traitOf = (symbol: string) => {
    const name = symbol.split("::")[0]!
    const consumer = crates.get(consumers.get(symbol) ?? "")
    const trait = [...flow.definitions.values()].find(found =>
      consumer && found.crate === rustIdent(consumer.name) && found.item.kind === "trait" && found.item.name === name)
    return trait?.path
  }
  /** An implementation that answers every call with a refusal and does nothing else. */
  const refuses = new Map<Implementation, boolean>()
  const isStandIn = (found: Implementation) => {
    const known = refuses.get(found)
    if (known !== undefined) return known
    const answers = [...found.methods.values()].filter(method => !flow.isEmpty(method)).map(method => flow.answer(method))
    const only = answers.length > 0 && answers.every(value => value.kind === "never" || value.kind === "none")
    refuses.set(found, only)
    return only
  }
  const implementing = (type: string, trait: string) => (byType.get(type) ?? []).filter(found => found.trait === trait)
  const crateOf = (type: string) => [...crates.values()].find(crate => rustIdent(crate.name) === type.split("::")[0])?.name
  /** Stores an application type implements the port over, like the approval desk over the policy files. */
  const heldBy = (trait: string) => {
    const held = new Set<string>()
    const queue = flow.implementations.filter(found => found.trait === trait && crateOf(found.type) === app.name && !isStandIn(found)).map(found => found.type)
    for (const type of queue) {
      for (const part of fieldTypes(flow, type)) {
        if (held.has(part)) continue
        held.add(part)
        if (crateOf(part) === app.name) queue.push(part)
      }
    }
    return held
  }
  const starters = new Map([...flow.definitions.values()]
    .filter(found => found.crate === own && found.item.kind === "trait" && found.item.name! in STARTERS)
    .map(found => [found.path, STARTERS[found.item.name!]!]))
  const activator = [...starters.keys()].find(path => short(path) === ACTIVATOR)
  /** An implementation that never starts an engine, whatever else it answers. */
  const neverStarts = (found: Implementation) => {
    const starts = found.methods.get(starters.get(found.trait ?? "") ?? "")
    return !!starts && (isStandIn(found) || ["never", "none"].includes(flow.answer(starts).kind))
  }
  const refusingStarter = (one: Built) => (byType.get(one.type) ?? []).find(neverStarts)

  type Finding = { at: Place; message: string }
  const judge = (value: Value, trait: string, adapters: string[], held: Set<string>): Finding | undefined => {
    if (value.kind === "either") return value.items.map(item => judge(item, trait, adapters, held)).find(Boolean)
    if (value.kind === "none") return { at: value.at, message: "is None" }
    if (value.kind !== "built") {
      return { at: value.kind === "never" ? entryAt : value.at, message: "cannot be followed to an adapter" + (value.kind === "unread" ? " (" + value.why + ")" : "") }
    }
    const reached = flow.reach(value)
    const standIn = reached.find(one => implementing(one.type, trait).some(isStandIn))
    if (standIn) return { at: standIn.at, message: "stands on " + short(standIn.type) + ", which only refuses" }
    const engine = adapters.includes(ENGINE) ? reached.find(refusingStarter) : undefined
    if (engine) return { at: engine.at, message: "starts its engine through " + short(engine.type) + ", which only refuses" }
    // What a port of the application holds of the engine's crate is what it goes by, not the engine: that comes through
    // the activator, which is judged below.
    const serves = (one: Built) => {
      const crate = crateOf(one.type) ?? ""
      return adapters.includes(crate) && (implementing(one.type, trait).length > 0 || (crate !== ENGINE && held.has(one.type)))
    }
    if (reached.some(serves)) return undefined
    const lazy = adapters.includes(ENGINE) && !!activator && reached.some(one => crateOf(one.type) === app.name && implementing(one.type, trait).length > 0)
    const activators = lazy ? reached.filter(one => implementing(one.type, activator).length > 0) : []
    const without = activators.find(one => !flow.reach(one).some(part => crateOf(part.type) === ENGINE))
    if (without) return { at: without.at, message: "starts its engine through " + short(without.type) + ", which reaches no type of " + ENGINE }
    if (activators.length) return undefined
    const named = reached.find(one => implementing(one.type, trait).length > 0) ?? value
    return { at: named.at, message: "stands on " + short(named.type) + " (" + crateOf(named.type) + "), which reaches no adapter of " + adapters.join(", ") }
  }

  const records = new Map<string, Value[]>()
  for (const name of ["ProductionPorts", "HostEnvironment"]) {
    records.set(name, [...flow.literals].filter(([type]) => crateOf(type) === app.name && short(type) === name).flatMap(([, built]) => built))
  }
  records.set("HostParts", flow.sunk.map(call => call.args[0]!).filter(Boolean))
  let ports = 0
  for (const capability of wiring.capabilities) {
    for (const symbol of capability.ports) {
      ports += 1
      const carriers = CARRIERS[symbol]
      const trait = traitOf(symbol)
      if (!carriers || !trait) {
        report("port-provider", entryAt, (carriers ? "no trait of the workspace is " : "G6 does not know which part of the host carries ") + symbol, capability.id)
        continue
      }
      const held = heldBy(trait)
      for (const [struct, field] of carriers) {
        const found = records.get(struct) ?? []
        if (!found.length) report("port-provider", entryAt, symbol + ": the Production route builds no " + struct, capability.id)
        const finding = found.map((record): Finding | undefined => {
          const value = record.kind === "built" ? record.fields?.get(field) : undefined
          return value ? judge(value, trait, capability.adapters, held)
            : { at: record.kind === "never" ? entryAt : record.at, message: "has no field in " + struct + " (expected " + field + ")" }
        }).find(Boolean)
        if (!finding) continue
        report("port-provider", finding.at, "in Production the required port " + symbol + " " + finding.message, capability.id)
        // The later carriers repeat what the first one that lost the port says.
        break
      }
    }
  }

  // (4) Nothing else the Production route builds may only pretend to serve a domain, or to start the engine.
  const everything = new Map<string, Built>()
  for (const root of [...records.values()].flat()) for (const one of flow.reach(root)) if (!everything.has(one.type)) everything.set(one.type, one)
  for (const [type, one] of everything) {
    const starter = refusingStarter(one)
    const started = starter ? wiring.capabilities.filter(capability => capability.adapters.includes(ENGINE)) : []
    for (const capability of started) {
      report("stand-in", one.at, short(type) + " only refuses what " + starter!.trait + " asks; Production needs the engine of " + ENGINE, capability.id)
    }
    for (const found of byType.get(type) ?? []) {
      const domain = domains.get(found.trait?.split("::")[0] ?? "")
      if (!domain || !isStandIn(found)) continue
      const served = wiring.capabilities.filter(capability => capability.domain === domain)
      for (const capability of served) report("stand-in", one.at, short(type) + " only refuses what " + found.trait + " asks; Production needs a real provider", capability.id)
    }
  }
  return { violations, ports }
}

/** Throws with every violation listed; returns what was checked otherwise. */
export function checkG6(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers">,
  wiring: CapabilityWiring,
  moduleStandards: ModuleStandards,
) {
  const { violations, ports } = collectG6Violations(files, rules, wiring, moduleStandards)
  assert(violations.length === 0,
    "G6 " + violations.length + " production composition violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return { capabilities: wiring.capabilities.length, ports }
}
