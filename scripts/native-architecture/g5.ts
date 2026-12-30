// G5 (plan §运行时与宿主收敛, ADR-060 HC-01/HC-02): public module APIs and responsibility boundaries.
// Each domain exports the four core roles and imports no other domain; each port target of module-standards.json is
// defined by its consumer domain and nowhere else; the desktop bindings only translate, so they hold no store handle
// and write no port; each feature exposes one ViewProps / FeatureAction / view entry, public submodules included; the
// application carries no delivery-wave organization in production. `g5-policy.ts` adds that a page shows by the committed
// settings and that the application decides no verdict of a domain, `g5-host.ts` that the use cases of the host stay apart,
// `g5-owners.ts` that one crate decides which model runs and that one place joins the engine's event stream, `g5-layers.ts` that
// work in the background has a supervisor and that no decision of a domain stays in the composition or the bindings.
import assert from "node:assert/strict"
import { posix } from "node:path"
import { type ModuleStandards, portConsumers, portDefiner, type PortTarget } from "./foundation"
import { collectHostViolations, type HostCheckOptions, type HostRule } from "./g5-host"
import { collectLayerViolations, type LayerRule } from "./g5-layers"
import { collectOwnerViolations, type OwnerRule } from "./g5-owners"
import { collectPolicyViolations, type PolicyRule } from "./g5-policy"
import { type checkPolicy, isDirectIoModule, lexRust, stripCfgTestTokens } from "./rules"
import {
  crateSurface,
  type Decl,
  fileReferences,
  implHeader,
  isTestOnlyFile,
  lineOf,
  loadCrate,
  type ModuleNode,
  parseItems,
  pathResolver,
  walkModules,
} from "./rust-items"

export type G5Rule =
  | "domain-core-role"
  | "domain-import"
  | "port-target"
  | "port-competing"
  | "application-direct-io"
  | "binding-direct-io-or-ledger"
  | "feature-entry"
  | "feature-competing-view"
  | "wave-organization"
  | PolicyRule
  | HostRule
  | OwnerRule
  | LayerRule
export type LayersSorted = ReturnType<typeof collectLayerViolations>
export type G5Violation = { rule: G5Rule; crate: string; location: string; message: string }

const TYPE_KINDS = new Set(["struct", "enum", "union", "type", "reexport"])
const STORAGE_CRATE = "codepuppy-storage"
/** The one page entry of a feature, as `crateSurface` normalizes it: `fn view(props: &ViewProps) -> Node`. */
const VIEW_ENTRY = /^fn view (?:< > )?\( (?:mut )?\w+ : & ViewProps (?:, )?\) - > Node$/
/** Any other public function rendering a page: named `view_*`, or turning the feature's ViewProps into a Node. */
const COMPETING_VIEW = /^fn view_|^fn .*\bViewProps\b.*\) - > Node$/
/** A delivery wave name in an identifier: `Wave1`, `WindowWave2`, `wave2`, `wave1_scope`; not `microwave1`. */
const WAVE_NAME = /(?:^|_|[a-z0-9])Wave_?\d|(?:^|_)wave_?\d/

type Crate = { name: string; dir: string; layer: string; root: ModuleNode; surface: Map<string, Decl>; roots: ModuleNode[] }

export function rustIdent(pkg: string) {
  return pkg.replace(/-/g, "_")
}

/** Packages of the workspace keyed by name, with their directory, from the manifests the gate already reads. */
export function workspacePackages(files: Map<string, string>) {
  const packages = new Map<string, { dir: string; manifest: Record<string, unknown> }>()
  // Sorted by path so every derived listing is independent of how the file map was read (disk or git tree).
  for (const [file, raw] of [...files].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
    if (file === "Cargo.toml" || !file.endsWith("/Cargo.toml")) continue
    const manifest = Bun.TOML.parse(raw) as { package?: { name?: string } }
    if (manifest.package?.name) packages.set(manifest.package.name, { dir: posix.dirname(file), manifest })
  }
  return packages
}

export function loadCrates(files: Map<string, string>, layers: Map<string, string>) {
  const crates = new Map<string, Crate>()
  for (const [name, { dir }] of workspacePackages(files)) {
    const layer = layers.get(name)
    if (!layer) continue
    const entries = [dir + "/src/lib.rs", dir + "/src/main.rs"].filter(file => files.has(file))
    if (!entries.length) continue
    const roots = entries.map(entry => loadCrate(files, entry, { stripTests: true }))
    const root = roots[0]!
    crates.set(name, { name, dir, layer, root, roots, surface: crateSurface(root) })
  }
  return crates
}

function sortedFiles(files: Map<string, string>) {
  return [...files].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
}

function at(files: Map<string, string>, file: string, offset?: number) {
  return file + ":" + lineOf(files.get(file) ?? "", offset)
}

function traitDefinitions(crate: Crate) {
  const found: Array<{ name: string; file: string; offset: number; signature: string; node: ModuleNode }> = []
  for (const root of crate.roots) {
    for (const node of walkModules(root)) {
      const stack = [...node.items]
      while (stack.length) {
        const item = stack.pop()!
        if (item.kind === "trait" && item.name && item.body) {
          const members = parseItems(node.tokens, node.file, item.body[0] + 1, item.body[1])
          const signature = members.filter(member => member.kind === "fn").map(member => member.name).join(" ")
          found.push({ name: item.name, file: node.file, offset: node.tokens[item.head]?.offset ?? 0, signature, node })
        }
        if ((item.kind === "fn" || item.kind === "const") && item.body) {
          stack.push(...parseItems(node.tokens, node.file, item.body[0] + 1, item.body[1]))
        }
      }
    }
  }
  return found
}

/** A plain record of a crate: an enum, or a struct whose fields are all public. A store handle keeps private state, so
 *  handles, functions, traits, constants and names that cannot be placed are not records. A module path alone is
 *  neutral: whatever is reached through it is judged where it is named. */
function isRecordPath(root: ModuleNode, path: string[]) {
  let node = root
  let idx = 0
  for (; idx < path.length && node.children.has(path[idx]!); idx += 1) node = node.children.get(path[idx]!)!
  if (idx === path.length) return true
  const item = node.items.find(candidate => candidate.name === path[idx] && (candidate.kind === "enum" || candidate.kind === "struct"))
  if (!item?.body) return false
  if (item.kind === "enum") return true
  let depth = 0
  for (let at = item.body[0] + 1; at < item.body[1]; at += 1) {
    const tok = node.tokens[at]!
    if (tok.kind === "punct" && ["(", "[", "{", "<"].includes(tok.value)) depth += 1
    else if (tok.kind === "punct" && [")", "]", "}", ">"].includes(tok.value) && node.tokens[at - 1]?.value !== "-") depth -= 1
    else if (depth === 0 && tok.kind === "punct" && tok.value === ":" && node.tokens[at - 2]?.value !== "pub") return false
  }
  return true
}

function splitPort(symbol: string) {
  const [trait, method] = symbol.split("::") as [string, string | undefined]
  return { trait, method }
}

export function collectG5Violations(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers" | "policy">,
  moduleStandards: ModuleStandards,
  hostOptions?: HostCheckOptions,
  onLayers?: (sorted: LayersSorted) => void,
): G5Violation[] {
  const violations: G5Violation[] = []
  const crates = loadCrates(files, rules.layers)
  const report = (rule: G5Rule, crate: string, location: string, message: string) =>
    violations.push({ rule, crate, location, message: "G5 " + location + ": " + message })

  const domains = [...crates.values()].filter(crate => crate.layer === "domain")
  const domainIdents = new Map(domains.map(crate => [rustIdent(crate.name), crate.name]))
  const roles = moduleStandards.publicSurface.domain.coreRoles
  for (const crate of domains) {
    for (const role of roles) {
      const decl = crate.surface.get(role)
      const kindOk = role === "Ports" ? decl?.kind === "trait" : decl && TYPE_KINDS.has(decl.kind)
      if (!kindOk) {
        report("domain-core-role", crate.name, at(files, crate.root.file),
          "domain " + crate.name + " must export core role " + role + (role === "Ports" ? " as a trait" : "") +
            (decl ? " (found " + decl.kind + ")" : ""))
      }
    }
    const own = rustIdent(crate.name)
    for (const [file, raw] of sortedFiles(files)) {
      if (!file.endsWith(".rs") || !file.startsWith(crate.dir + "/")) continue
      const reported = new Set<string>()
      for (const ref of fileReferences(file, lexRust(raw, file), { crateIdent: own })) {
        const target = domainIdents.get(ref.chain[0] ?? "")
        if (!target || target === crate.name || reported.has(target)) continue
        reported.add(target)
        report("domain-import", crate.name, at(files, file, ref.offset),
          "domain " + crate.name + " imports domain " + target + " (" + ref.chain.join("::") + "); pass typed values through the application")
      }
    }
  }

  const ports = moduleStandards.portTargets as PortTarget[]
  const definitions = new Map([...crates.values()].map(crate => [crate.name, traitDefinitions(crate)]))
  const hasTraitImpl = (crate: Crate, trait: string, method?: string) => {
    for (const root of crate.roots) for (const node of walkModules(root)) {
      for (const item of node.items) {
        if (item.kind !== "impl" || !item.body || implHeader(node.tokens, item).trait?.at(-1) !== trait) continue
        if (!method) return true
        if (parseItems(node.tokens, node.file, item.body[0] + 1, item.body[1]).some(m => m.kind === "fn" && m.name === method)) return true
      }
    }
    return false
  }
  const stemOf = (crate: Crate, file: string) => file.slice(crate.dir.length + 5).replace(/\/mod\.rs$|\.rs$/, "")
  const fileUsesTrait = (crate: Crate, defIdent: string, file: string, trait: string, methods: string[]) => {
    const raw = files.get(file)
    if (!raw) return false
    const toks = stripCfgTestTokens(lexRust(raw, file), file)
    const implRanges = parseItems(toks, file).filter(i => i.kind === "impl" && i.body && implHeader(toks, i).trait?.at(-1) === trait).map(i => i.body!)
    const inImpl = (idx: number) => implRanges.some(([a, b]) => idx >= a && idx <= b)
    const names = toks.some((t, i) => t.kind === "ident" && t.value === trait && !inImpl(i) && (crate.name === defIdent.replace(/_/g, "-") || toks.some(x => x.value === defIdent)))
    return names && (!methods.length || toks.some((t, i) => t.kind === "ident" && methods.includes(t.value) && toks[i - 1]?.value === "." && toks[i + 1]?.value === "(" && !inImpl(i)))
  }
  for (const port of ports) {
    const { trait, method } = splitPort(port.symbol)
    const defName = portDefiner(port)
    const consumer = crates.get(defName)
    const label = port.symbol + (port.proposed ? " (proposed)" : "")
    if (!consumer) {
      report("port-target", defName, defName, "consumer crate " + defName + " of port " + label + " is missing")
      continue
    }
    const decl = consumer.surface.get(trait)
    const hasMethod = method ? new RegExp("\\bfn " + method + " [(<]").test(decl?.signature ?? "") : true
    if (decl?.kind !== "trait" || !hasMethod) {
      report("port-target", consumer.name, at(files, consumer.root.file),
        "port " + label + " must be a public trait" + (method ? " method" : "") + " defined by its consumer " +
          consumer.name + (decl ? " (found " + decl.kind + (method && !hasMethod ? " without " + method : "") + ")" : ""))
    }
    for (const [name, defs] of definitions) {
      if (name === defName) continue
      for (const def of defs) {
        const competing = method ? def.signature.split(" ").includes(method) : def.name === trait
        if (!competing) continue
        report("port-competing", name, at(files, def.file, def.offset),
          name + " defines competing trait " + def.name + " for port " + label + "; the port belongs to " + defName +
            " and is provided by " + port.provider)
      }
    }
    if (port.implementedBy) {
      const implCrate = crates.get(port.implementedBy)
      if (!implCrate || !hasTraitImpl(implCrate, trait, method)) {
        report("port-target", port.implementedBy, implCrate ? at(files, implCrate.root.file) : port.implementedBy,
          "port " + label + " declares implementedBy " + port.implementedBy + " without a production impl")
      }
    }
    if (port.consumers || port.consumerUses) {
      const allowedConsumers = new Set(portConsumers(port))
      const traitMethods = method ? [method] : [...(decl?.signature.matchAll(/\bfn ([a-z_][a-z0-9_]*)\b/g) ?? [])].map(m => m[1]!)
      const defIdent = rustIdent(defName)
      for (const cname of allowedConsumers) {
        const c = crates.get(cname)
        if (!c) { report("port-target", cname, cname, "consumer crate " + cname + " of port " + label + " is missing"); continue }
        for (const stem of port.consumerUses?.[cname] ?? []) {
          const candidates = [`${c.dir}/src/${stem}.rs`, `${c.dir}/src/${stem}/mod.rs`]
          if (!candidates.some(f => fileUsesTrait(c, defIdent, f, trait, traitMethods))) {
            report("port-target", cname, at(files, c.root.file), `port ${label} consumerUse ${cname}::${stem} does not use ${trait} in production`)
          }
        }
      }
      for (const c of crates.values()) {
        if (c.name === defName || c.layer === "application") continue
        for (const [file] of sortedFiles(files)) {
          if (!file.startsWith(c.dir + "/src/") || !file.endsWith(".rs") || isTestOnlyFile(file)) continue
          if (!fileUsesTrait(c, defIdent, file, trait, traitMethods)) continue
          const stem = stemOf(c, file)
          if (!allowedConsumers.has(c.name) || (port.consumerUses?.[c.name] && !port.consumerUses[c.name]!.includes(stem))) {
            report("port-target", c.name, at(files, file), `unregistered consumer ${c.name}::${stem} calls ${label}`)
          }
        }
      }
    }
  }

  const app = [...crates.values()].find(crate => crate.layer === "application")
  const storage = crates.get(STORAGE_CRATE)
  if (app) {
    const resolve = pathResolver([...crates.values()].map(crate => ({ ident: rustIdent(crate.name), roots: crate.roots })))
    const crateIdents = new Map([...crates.values()].map(crate => [rustIdent(crate.name), new Set(crate.surface.keys())]))
    const ioCrates = new Set(rules.policy.io_only_external_crates.map(rustIdent))
    const writes = ports.map(port => splitPort(port.symbol)).filter(port => port.method)
    for (const [file, raw] of sortedFiles(files)) {
      const application = file.startsWith(app.dir + "/src/application/") || file === app.dir + "/src/application.rs"
      if (!application && !file.startsWith(app.dir + "/src/bindings/") && file !== app.dir + "/src/bindings.rs") continue
      if (!file.endsWith(".rs") || isTestOnlyFile(file)) continue
      const reported = new Set<string>()
      const flag = (subject: string, offset: number) => {
        if (reported.has(subject)) return
        reported.add(subject)
        report("binding-direct-io-or-ledger", app.name, at(files, file, offset),
          "binding " + subject + "; bindings translate snapshots, records and actions, persistence belongs to composition and application")
      }
      const tokens = stripCfgTestTokens(lexRust(raw, file), file)
      for (const ref of fileReferences(file, tokens, { crateIdent: rustIdent(app.name), exportsOf: ident => crateIdents.get(ident), resolve })) {
        const [crate = "", ...path] = ref.chain
        if (application) {
          const direct = (crate === "std" || crate === "tokio") && isDirectIoModule(path[0])
          // A field or binding named "windows" is not a reference to the windows crate.
          const external = (path.length > 0 || ref.kind === "use") && ioCrates.has(crate)
          if (direct || external) {
            report("application-direct-io", app.name, at(files, file, ref.offset),
              "application bypasses an adapter via " + ref.chain.join("::"))
          }
          continue
        }
        if (storage && crate === rustIdent(STORAGE_CRATE) && !isRecordPath(storage.root, path)) flag("references " + ref.chain.join("::"), ref.offset)
        const write = writes.find(port => ref.kind === "call" ? ref.detail === port.method : ref.chain.at(-1) === port.method && ref.chain.at(-2) === port.trait)
        if (write) flag("calls write port " + write.trait + "::" + write.method, ref.offset)
      }
    }
    collectPolicyViolations(files, crates, app, resolve, { crateIdent: rustIdent(app.name), exportsOf: ident => crateIdents.get(ident), resolve }, report)
    collectHostViolations(files, app, report, hostOptions)
    const layers = collectLayerViolations(files, crates, app, { crateIdent: rustIdent(app.name), exportsOf: ident => crateIdents.get(ident), resolve }, report, hostOptions?.layers)
    onLayers?.(layers)
    collectOwnerViolations(files, crates, resolve, { exportsOf: ident => crateIdents.get(ident), resolve }, report)
  }

  const entry = moduleStandards.publicSurface.feature.entry
  for (const crate of crates.values()) {
    if (crate.layer !== "feature") continue
    for (const name of entry) {
      const decl = crate.surface.get(name)
      if (name !== "view") {
        if (!decl || !TYPE_KINDS.has(decl.kind)) {
          report("feature-entry", crate.name, at(files, crate.root.file), "feature " + crate.name + " must export " + name)
        }
      } else if (decl?.kind !== "fn" || !VIEW_ENTRY.test(decl.signature)) {
        report("feature-entry", crate.name, decl ? at(files, decl.file, decl.offset) : at(files, crate.root.file),
          "feature " + crate.name + " must export view(&ViewProps) -> Node" + (decl ? " (found " + (decl.kind === "fn" ? "" : decl.kind + " ") + decl.signature + ")" : ""))
      }
    }
    // The whole public surface counts: a page function in a `pub mod` is as reachable as one at the root.
    const root = crate.surface.get("view")
    const reported = new Set([root?.file + ":" + root?.offset])
    for (const [key, decl] of crate.surface) {
      const where = decl.file + ":" + decl.offset
      if (decl.kind !== "fn" || !COMPETING_VIEW.test(decl.signature) || reported.has(where)) continue
      reported.add(where)
      report("feature-competing-view", crate.name, at(files, decl.file, decl.offset),
        "feature " + crate.name + " exposes competing view entry " + key + "; compose it behind the single view(&ViewProps)")
    }
  }

  if (app) {
    for (const [file, raw] of sortedFiles(files)) {
      if (!file.startsWith(app.dir + "/src/") || !file.endsWith(".rs") || isTestOnlyFile(file)) continue
      if (file.slice(app.dir.length + 1).split("/").some(segment => WAVE_NAME.test(segment.replace(/\.rs$/, "")))) {
        report("wave-organization", app.name, file, "production module path carries a delivery wave name")
      }
      const seen = new Set<string>()
      for (const tok of stripCfgTestTokens(lexRust(raw, file), file)) {
        if (tok.kind !== "ident" || seen.has(tok.value) || !WAVE_NAME.test(tok.value)) continue
        seen.add(tok.value)
        report("wave-organization", app.name, at(files, file, tok.offset),
          "production identifier " + tok.value + " organizes code by delivery wave; organize by use case instead")
      }
    }
  }
  return violations
}

/** Throws with every violation listed; returns the number of checked crates otherwise. `onLayers` hears what `g5-layers.ts` found. */
export function checkG5(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers" | "policy">,
  moduleStandards: ModuleStandards,
  hostOptions?: HostCheckOptions,
  onLayers?: (sorted: LayersSorted) => void,
) {
  const violations = collectG5Violations(files, rules, moduleStandards, hostOptions, onLayers)
  assert(violations.length === 0,
    "G5 " + violations.length + " public module API violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return { crates: loadCrates(files, rules.layers).size }
}
