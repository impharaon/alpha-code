// G5 (plan §运行时与宿主收敛, ADR-060 HC-01/HC-02): public module APIs and responsibility boundaries.
// Each domain exports the four core roles and imports no other domain; each port target of module-standards.json is
// defined by its consumer domain and nowhere else (no competing trait in the bindings); each feature exposes one
// ViewProps / FeatureAction / view entry; the application carries no delivery-wave organization in production.
import assert from "node:assert/strict"
import { posix } from "node:path"
import type { ModuleStandards, PortTarget } from "./foundation"
import { type checkPolicy, lexRust, stripCfgTestTokens } from "./rules"
import { crateSurface, type Decl, isTestOnlyFile, lineOf, loadCrate, type ModuleNode, parseItems, walkModules } from "./rust-items"
import { fileReferences } from "./rust-items"

export type G5Rule =
  | "domain-core-role"
  | "domain-import"
  | "port-target"
  | "port-competing"
  | "feature-entry"
  | "feature-competing-view"
  | "wave-organization"
export type G5Violation = { rule: G5Rule; crate: string; location: string; message: string }

const TYPE_KINDS = new Set(["struct", "enum", "union", "type", "reexport"])
const COMPETING_VIEWS = ["view_full", "view_page", "view_with_picker", "view_picker"]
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

function splitPort(symbol: string) {
  const [trait, method] = symbol.split("::") as [string, string | undefined]
  return { trait, method }
}

export function collectG5Violations(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers">,
  moduleStandards: ModuleStandards,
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
  const bindingFiles = new Set([...files.keys()].filter(file => /^apps\/desktop\/src\/bindings(?:\/|\.rs$)/.test(file)))
  const definitions = new Map([...crates.values()].map(crate => [crate.name, traitDefinitions(crate)]))
  for (const port of ports) {
    const { trait, method } = splitPort(port.symbol)
    const consumer = crates.get(port.consumer)
    const label = port.symbol + (port.proposed ? " (proposed)" : "")
    if (!consumer) {
      report("port-target", port.consumer, port.consumer, "consumer crate " + port.consumer + " of port " + label + " is missing")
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
      if (name === port.consumer) continue
      for (const def of defs) {
        const inBindings = bindingFiles.has(def.file)
        const competing = method ? inBindings && def.signature.split(" ").includes(method) : def.name === trait
        if (!competing) continue
        report("port-competing", name, at(files, def.file, def.offset),
          name + " defines competing trait " + def.name + " for port " + label + "; the port belongs to " + port.consumer +
            " and is provided by " + port.provider)
      }
    }
  }

  const entry = moduleStandards.publicSurface.feature.entry
  for (const crate of crates.values()) {
    if (crate.layer !== "feature") continue
    for (const name of entry) {
      const decl = crate.surface.get(name)
      const ok = name === "view" ? decl?.kind === "fn" : decl && TYPE_KINDS.has(decl.kind)
      if (!ok) report("feature-entry", crate.name, at(files, crate.root.file), "feature " + crate.name + " must export " + name)
    }
    for (const [key, decl] of crate.surface) {
      if (key.includes("::") || decl.kind !== "fn" || !(/^view_/.test(key) || COMPETING_VIEWS.includes(key))) continue
      report("feature-competing-view", crate.name, at(files, decl.file, decl.offset),
        "feature " + crate.name + " exposes competing root view entry " + key + "; compose it behind the single view(&ViewProps)")
    }
  }

  const app = [...crates.values()].find(crate => crate.layer === "application")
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

/** Throws with every violation listed; returns the number of checked crates otherwise. */
export function checkG5(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers">,
  moduleStandards: ModuleStandards,
) {
  const violations = collectG5Violations(files, rules, moduleStandards)
  assert(violations.length === 0,
    "G5 " + violations.length + " public module API violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return { crates: loadCrates(files, rules.layers).size }
}
