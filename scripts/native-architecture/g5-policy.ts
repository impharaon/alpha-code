// The part of G5 that keeps the user's settings and the domains' verdicts in one place (ADR-060#boundaries, HC-01, HC-02).
//   preference-bypass: a switch a page shows by (`ViewProps.show_reasoning_summaries`) comes from the committed
//     `UserSettingsV1`. Whoever sets it is followed back through locals and callers to a read of that very member of the
//     settings. `true`, `false`, a default or anything this cannot follow is reported, and so is a switch nobody sets.
//   application-policy: the application reacts to a verdict but neither makes one nor keeps a recovery table of its own.
//     Comparing with a verdict, or asking for one with `if let` and `matches!`, is a reaction. Writing a verdict as a
//     value, or a `match` with a verdict in an arm, is the decision of the domain in VERDICTS.
import { fileReferences, lineOf, type ModuleNode, parseItems, type PathResolver, type ReferenceOptions, type RustItem, walkModules } from "./rust-items"
import type { RustToken } from "./rules"
import type { Expr } from "./rust-expr"
import { below, type Func, functionsOf, paramsOf, partsOf, pathsOf } from "./rust-walk"

export type PolicyRule = "preference-bypass" | "application-policy"
type Crate = { name: string; dir: string; layer: string; root: ModuleNode; roots: ModuleNode[] }
type Report = (rule: PolicyRule, crate: string, location: string, message: string) => void

const SETTINGS_ROOT = "CodePuppySettings"
/** Who makes each verdict. The two listed members of `SettingsWriteError` are decisions; the others say that a read or a
 *  write did not work, which its caller finds out first. */
const VERDICTS: Record<string, { owner: string; members?: string[] }> = {
  PreflightBlockReason: { owner: "codepuppy-models" },
  SelectedInvalidReason: { owner: "codepuppy-models" },
  ModelRecoveryAction: { owner: "codepuppy-models" },
  DefiniteSendError: { owner: "codepuppy-session" },
  PromptRecoveryAction: { owner: "codepuppy-session" },
  SettingsWriteError: { owner: "codepuppy-settings", members: ["RevisionConflict", "InvalidInput"] },
}

/** The public members of a struct with their types as written. */
function membersOf(tokens: RustToken[], item: RustItem) {
  const members = new Map<string, string>()
  if (!item.body) return members
  let depth = 0
  for (let idx = item.body[0] + 1; idx < item.body[1]; idx += 1) {
    const { kind, value } = tokens[idx]!
    if (kind === "punct" && ["(", "[", "{", "<"].includes(value)) depth += 1
    if (kind === "punct" && [")", "]", "}", ">"].includes(value)) depth -= 1
    if (depth !== 0 || kind !== "ident" || value !== "pub" || tokens[idx + 2]?.value !== ":") continue
    const type: string[] = []
    for (let at = idx + 3, inner = 0; at < item.body[1]; at += 1) {
      const part = tokens[at]!.value
      if (inner === 0 && part === ",") break
      if (["<", "(", "["].includes(part)) inner += 1
      if ([">", ")", "]"].includes(part)) inner -= 1
      type.push(part)
    }
    members.set(tokens[idx + 1]!.value, type.join(""))
  }
  return members
}
function structs(crate: Crate) {
  return new Map(walkModules(crate.root).flatMap(node =>
    node.items.filter(item => item.kind === "struct" && item.name).map(item => [item.name!, membersOf(node.tokens, item)] as const)))
}

/** Every on/off member of the settings, however deep. */
function switchesOf(contracts: Crate) {
  const known = structs(contracts)
  const found = new Set<string>()
  const visited = new Set<string>()
  const visit = (name: string) => {
    if (visited.has(name)) return
    visited.add(name)
    for (const [member, type] of known.get(name) ?? []) type === "bool" ? found.add(member) : visit(type)
  }
  visit(SETTINGS_ROOT)
  return found
}

type Read = "settings" | "fixed" | "unknown"

export function collectPolicyViolations(files: Map<string, string>, crates: Map<string, Crate>, app: Crate, resolve: PathResolver, options: ReferenceOptions, report: Report) {
  const contracts = [...crates.values()].find(crate => crate.layer === "contract")
  const at = (file: string, offset?: number) => file + ":" + lineOf(files.get(file) ?? "", offset)
  const inside = (node: ModuleNode, part: string) => node.path[0] === part
  const modules = app.roots.flatMap(walkModules).filter(node => inside(node, "application") || inside(node, "bindings"))
  const functions = modules.flatMap(functionsOf)

  const switches = contracts ? switchesOf(contracts) : new Set<string>()
  if (!switches.size) report("preference-bypass", app.name, contracts?.root.file ?? app.dir, `the switches of ${SETTINGS_ROOT} cannot be read`)
  const shown = [...crates.values()].filter(crate => crate.layer === "feature").flatMap(crate =>
    [...(structs(crate).get("ViewProps") ?? [])].filter(([member, type]) => type === "bool" && switches.has(member)).map(([member]) => ({ feature: crate, member })))

  const pathOf = (one: Func, expr: Expr & { kind: "path" }) => (resolve(one.node.file, expr.offset, expr.segments) ?? expr.segments).join("::")
  const definedAs = (one: Func) => [app.name.replace(/-/g, "_"), ...one.node.path, ...(one.owner ? [one.owner] : []), one.name].join("::")
  /** The calls that hand something to `one`: by its resolved path, or by its name for a method. */
  const callsOf = (one: Func) => functions.flatMap(caller => (caller.body ? [...below(caller.body)] : []).flatMap(expr => {
    if (expr.kind === "call" && expr.callee.kind === "path" && !one.owner && pathOf(caller, expr.callee) === definedAs(one)) return [{ caller, args: expr.args, offset: expr.offset }]
    if (one.owner && expr.kind === "method" && expr.name === one.name) return [{ caller, args: [expr.receiver, ...expr.args], offset: expr.offset }]
    return one.owner && expr.kind === "call" && expr.callee.kind === "path" && expr.callee.segments.at(-1) === one.name ? [{ caller, args: expr.args, offset: expr.offset }] : []
  }))
  /** The last value a local of this name was given in `one`. */
  const localIn = (one: Func, name: string, before: number) => {
    let value: Expr | undefined
    for (const expr of below(one.body!)) {
      if (expr.kind !== "block") continue
      for (const step of expr.statements) {
        if (step.kind === "let" && step.pattern.kind === "bind" && step.pattern.name === name && step.value && step.value.offset < before && step.value.offset > (value?.offset ?? -1)) value = step.value
      }
    }
    return value
  }

  /** Whether the settings `expr` holds are the host's, through the locals and parameters they are handed on in. */
  const origin = (one: Func, expr: Expr, seen: Set<string>): Read => {
    const parts = [...below(expr)]
    const names = parts.flatMap(part => (part.kind === "field" || part.kind === "method" ? [part.name] : part.kind === "path" ? part.segments : []))
    if (names.includes("default")) return "fixed"
    if (names.includes("settings")) return "settings"
    for (const part of parts) {
      if (part.kind !== "path" || part.segments.length !== 1) continue
      const name = part.segments[0]!
      const local = localIn(one, name, part.offset)
      const index = paramsOf(one).indexOf(name)
      const key = `${one.node.file}:${one.item.head}:${name} origin`
      if (local) return origin(one, local, seen)
      if (index < 0 || name === "self" || seen.has(key)) continue
      seen.add(key)
      const reads = callsOf(one).map(call => (call.args[index] ? origin(call.caller, call.args[index]!, seen) : "unknown"))
      return reads.length ? reads.find(read => read !== "settings") ?? "settings" : "unknown"
    }
    return "unknown"
  }
  /** Where the value of `expr` in `one` comes from, and the place that settles it. */
  const trace = (one: Func, expr: Expr, member: string, seen: Set<string>): Array<{ read: Read; at: string }> => {
    const here = (read: Read) => [{ read, at: at(one.node.file, expr.offset) }]
    if (expr.kind === "path" && expr.segments.length === 1) {
      const name = expr.segments[0]!
      if (name === "true" || name === "false") return here("fixed")
      const local = localIn(one, name, expr.offset)
      if (local) return trace(one, local, member, seen)
      const index = paramsOf(one).indexOf(name)
      const key = `${one.node.file}:${one.item.head}:${name}`
      if (index < 0 || seen.has(key)) return here("unknown")
      seen.add(key)
      const calls = callsOf(one)
      return calls.length ? calls.flatMap(call => (call.args[index] ? trace(call.caller, call.args[index]!, member, seen) : [{ read: "unknown" as const, at: at(call.caller.node.file, call.offset) }])) : here("unknown")
    }
    if (expr.kind === "field" && expr.name === member) return here(origin(one, expr.receiver, seen))
    if (expr.kind === "block" && expr.tail && !expr.statements.length) return trace(one, expr.tail, member, seen)
    // Whatever else is mixed in, a fixed value among it decides for someone.
    return here([...below(expr)].some(part => part.kind === "path" && ["true", "false"].includes(part.segments.join())) ? "fixed" : "unknown")
  }

  for (const { feature, member } of shown) {
    let isSet = false
    for (const one of functions) {
      if (one.unread) {
        const { node: { tokens }, item } = one
        if (tokens.slice(...item.body!).some(tok => tok.value === member)) report("preference-bypass", app.name, at(one.node.file, tokens[item.head]?.offset), `${one.name} sets or reads ${member} and cannot be read (${one.unread})`)
        continue
      }
      const given = [...below(one.body!)].flatMap(expr => {
        if (expr.kind === "assign" && expr.target.kind === "field" && expr.target.name === member) return [expr.value]
        return expr.kind === "struct" && expr.segments.at(-1) === "ViewProps" ? expr.fields.filter(field => field.name === member).map(field => field.value) : []
      })
      for (const value of given) {
        isSet = true
        for (const found of trace(one, value, member, new Set())) {
          if (found.read === "settings") continue
          report("preference-bypass", app.name, found.at, `${member} of ${feature.name} is ${found.read === "fixed" ? "a fixed value" : "not read from the committed settings"}; it is the user's preference in UserSettingsV1`)
        }
      }
    }
    if (!isSet) report("preference-bypass", app.name, at(app.root.file), `nothing sets ${member} of ${feature.name}, so the user's preference in UserSettingsV1 has no effect`)
  }

  for (const node of modules.filter(node => inside(node, "application"))) {
    const verdictsIn = new Map<string, string[]>()
    const references = fileReferences(node.file, node.tokens, options).filter(ref => {
      const verdict = VERDICTS[ref.chain.at(-2) ?? ""]
      return ref.kind !== "use" && verdict && /^[A-Z]/.test(ref.chain.at(-1)!) && (!node.span || (ref.offset >= node.span[0] && ref.offset <= node.span[1]))
    })
    if (!references.length) continue
    for (const ref of references) {
      const from = node.tokens.findIndex(tok => tok.offset === ref.offset)
      let written = node.tokens[from]!.value
      for (let idx = from + 1; node.tokens[idx]?.value === "::"; idx += 2) written += "::" + node.tokens[idx + 1]!.value
      verdictsIn.set(written, ref.chain.slice(-2))
    }
    const verdict = (segments: string[]) => verdictsIn.get(segments.join("::"))
    const own = functionsOf(node)
    /** Offsets of verdicts that are compared with or asked for. */
    const reactions = new Set<number>()
    const patterns = new Set<string>()
    for (const one of own) {
      if (!one.body) {
        const span = [one.item.body![0], one.item.body![1]].map(idx => node.tokens[idx]?.offset ?? 0) as [number, number]
        const hidden = references.find(ref => ref.offset > span[0] && ref.offset < span[1])
        if (hidden) report("application-policy", app.name, at(node.file, hidden.offset), `${one.name} uses ${hidden.chain.slice(-2).join("::")} and cannot be read (${one.unread})`)
        continue
      }
      for (const expr of below(one.body)) {
        // `a == Some(Blocked(X))`: an operand and what is wrapped in it. Verdicts have no other operators.
        if (expr.kind === "opaque" && /^(?:==|!=|&&|\|\|)$/.test(expr.text)) {
          for (const part of expr.parts) {
            const queue: Expr[] = [part]
            for (const next of queue) {
              if (next.kind === "path") reactions.add(next.offset)
              if (next.kind === "call" && next.callee.kind === "path" && /^[A-Z]/.test(next.callee.segments.at(-1)!)) queue.push(...next.args)
            }
          }
        }
        if (expr.kind === "test") for (const path of pathsOf(expr.pattern)) if (verdict(path)) patterns.add(path.join("::"))
        if (expr.kind !== "match") continue
        const answered = expr.arms.flatMap(arm => pathsOf(arm.pattern).flatMap(path => verdict(path)?.slice(0, 1) ?? []))
        for (const type of new Set(answered)) {
          report("application-policy", app.name, at(node.file, expr.offset), `the application decides what follows from ${type}; that is ${VERDICTS[type]!.owner}'s recovery`)
        }
        for (const arm of expr.arms) for (const path of pathsOf(arm.pattern)) patterns.add(path.join("::"))
      }
    }
    const values = new Set(own.flatMap(one => (one.body ? [...below(one.body)] : []).flatMap(expr => (expr.kind === "path" ? [expr.offset] : []))))
    for (const ref of references) {
      const [type, name] = ref.chain.slice(-2) as [string, string]
      const { owner, members } = VERDICTS[type]!
      if (reactions.has(ref.offset) || (members && !members.includes(name))) continue
      const written = [...verdictsIn].filter(([, chain]) => chain.join() === [type, name].join()).map(([text]) => text)
      if (!values.has(ref.offset) && written.some(text => patterns.has(text))) continue
      const unread = own.some(one => !one.body && ref.offset > (node.tokens[one.item.body![0]]?.offset ?? 0) && ref.offset < (node.tokens[one.item.body![1]]?.offset ?? 0))
      if (!unread) report("application-policy", app.name, at(node.file, ref.offset), `the application makes the verdict ${type}::${name} itself; ${owner} decides it`)
    }
  }
}
