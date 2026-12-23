// The part of G5 that keeps the user's settings and the domains' verdicts in one place (ADR-060#boundaries, HC-01, HC-02).
//   preference-bypass: a switch a page shows by (`ViewProps.show_reasoning_summaries`) comes from the committed
//     `UserSettingsV1`. Whoever sets it is followed back through locals and callers to a read of that very member of a
//     snapshot the settings service gave out; what a variable is called says nothing. Every value a name may have been
//     given by then counts, in branches and loops too. `true`, `false`, a default or anything this cannot follow is
//     reported, and so is a switch nobody sets.
//   application-policy: the application and the bindings react to a verdict but neither make one nor keep a recovery
//     table of their own.
//     Comparing with a verdict, or asking for one with `if let` and `matches!`, is a reaction. Writing a verdict as a
//     value, or a `match` with a verdict in an arm, is the decision of the domain in VERDICTS, also under a type alias.
import { fileReferences, lineOf, type ModuleNode, parseItems, type PathResolver, type ReferenceOptions, type RustItem, walkModules } from "./rust-items"
import type { RustToken } from "./rules"
import type { Expr } from "./rust-expr"
import { below, type Func, functionsOf, pathsOf, type Use, usesOf } from "./rust-walk"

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
  const usesIn = new Map<Func, Map<Expr, Use>>()
  /** Everything the name `expr` of `one` may hold, by the function that says so: its first value and the later ones, or
   *  what each caller hands in. `fields` are the members read below it, unknown behind a call; what a value leaves of
   *  them goes with it. */
  const valuesOf = (one: Func, expr: Expr, fields?: string[]): Array<{ by: Func; value?: Expr; fields?: string[]; offset: number }> => {
    if (!usesIn.has(one)) usesIn.set(one, usesOf(one))
    const use = usesIn.get(one)!.get(expr)
    if (!use || use.binding.kind === "part") return [{ by: one, fields, offset: expr.offset }]
    const written = use.writes.filter(write => !fields || write.fields.every((field, idx) => fields[idx] === field)).map(write =>
      ({ by: one, value: write.value, fields: fields?.slice(write.fields.length), offset: write.value?.offset ?? expr.offset }))
    const { kind, value, param } = use.binding
    const first = kind === "param"
      ? callsOf(one).map(call => ({ by: call.caller, value: call.args[param!], fields, offset: call.offset }))
      : value ? [{ by: one, value, fields, offset: value.offset }] : []
    return first.length || (kind === "let" && written.length) ? [...first, ...written] : [{ by: one, fields, offset: expr.offset }, ...written]
  }
  /** One fixed value among several decides for someone; short of that, one that is not known leaves all open. */
  const worst = (reads: Array<Read | undefined>) => (["fixed", "unknown", "settings"] as const).find(read => reads.includes(read))
  const holdsDefault = (expr: Expr) => [...below(expr)].some(part => (part.kind === "path" ? part.segments.at(-1) : part.kind === "method" ? part.name : "") === "default")

  /** Whether `expr` is the service that owns the committed settings: the member `settings` of the host, or a name for it. */
  const authority = (one: Func, expr: Expr, seen: Set<string>): Read | undefined => {
    if (expr.kind === "field") return expr.name === "settings" ? "settings" : "unknown"
    if (expr.kind !== "path" || expr.segments.length !== 1) return "unknown"
    const key = `${one.node.file}:${expr.offset}: authority`
    if (seen.has(key)) return undefined
    seen.add(key)
    return worst(valuesOf(one, expr, []).map(from => (from.value ? authority(from.by, from.value, seen) : "unknown")))
  }
  /** Whose settings `expr` holds, of which `fields` are read. Undefined for a name that is being looked at already. A
   *  function is taken to pass on what it is given: which settings it falls back to without a file is its own affair. */
  const origin = (one: Func, expr: Expr, fields: string[] | undefined, seen: Set<string>): Read | undefined => {
    const each = (parts: Expr[], fields?: string[]) => worst(parts.map(part => origin(one, part, fields, seen)))
    const all = (...parts: Expr[]) => each(parts, fields)
    if (expr.kind === "method" && (expr.name === "settings_snapshot" || expr.name === "shared_snapshot" || expr.name === "snapshot")) {
      return expr.name === "settings_snapshot" ? "settings" : authority(one, expr.receiver, seen)
    }
    if (expr.kind === "field") return origin(one, expr.receiver, fields && [expr.name, ...fields], seen)
    if (expr.kind === "method") {
      if (!expr.args.length) return all(expr.receiver)
      // A closure gets a part of the receiver, so only what it puts in its place matters.
      return expr.args.some(holdsDefault) ? "fixed" : each([expr.receiver, ...expr.args.filter(arg => arg.kind !== "closure")])
    }
    if (expr.kind === "call") return holdsDefault(expr.callee) ? "fixed" : expr.args.length ? each(expr.args) : "unknown"
    if (expr.kind === "try" || expr.kind === "lend") return all(expr.value)
    if (expr.kind === "block" && expr.tail) return all(expr.tail)
    if (expr.kind === "if" && expr.otherwise) return all(expr.then, expr.otherwise)
    if (expr.kind === "match") return all(...expr.arms.map(arm => arm.body))
    if (expr.kind !== "path" || expr.segments.length !== 1) return holdsDefault(expr) ? "fixed" : "unknown"
    const key = `${one.node.file}:${expr.offset}:${fields?.join(".")}`
    if (seen.has(key)) return undefined
    seen.add(key)
    return worst(valuesOf(one, expr, fields).map(from => {
      if (!from.value) return "unknown"
      return from.fields?.length === 0 ? worst(trace(from.by, from.value, fields!.at(-1)!, seen).map(found => found.read)) : origin(from.by, from.value, from.fields, seen)
    }))
  }
  /** Where the value of `expr` in `one` comes from, and the places that settle it: none for a name that is being looked at already. */
  const trace = (one: Func, expr: Expr, member: string, seen: Set<string>): Array<{ read: Read; at: string }> => {
    const here = (read: Read) => [{ read, at: at(one.node.file, expr.offset) }]
    const all = (...parts: Expr[]) => parts.flatMap(part => trace(one, part, member, seen))
    if (expr.kind === "path" && expr.segments.length === 1) {
      if (["true", "false"].includes(expr.segments[0]!)) return here("fixed")
      const key = `${one.node.file}:${expr.offset}`
      if (seen.has(key)) return []
      seen.add(key)
      return valuesOf(one, expr, []).flatMap(from =>
        (from.value ? trace(from.by, from.value, member, seen) : [{ read: "unknown" as const, at: at(from.by.node.file, from.offset) }]))
    }
    if (expr.kind === "field" && expr.name === member) {
      const read = origin(one, expr.receiver, [member], seen)
      return read ? here(read) : []
    }
    if (expr.kind === "block" && expr.tail) return all(expr.tail)
    if (expr.kind === "if" && expr.otherwise) return all(expr.then, expr.otherwise)
    if (expr.kind === "match") return all(...expr.arms.map(arm => arm.body))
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
        const reads = trace(one, value, member, new Set())
        // A value that only comes from itself comes from nowhere.
        if (!reads.length) reads.push({ read: "unknown", at: at(one.node.file, value.offset) })
        for (const found of reads) {
          if (found.read === "settings") continue
          report("preference-bypass", app.name, found.at, `${member} of ${feature.name} is ${found.read === "fixed" ? "a fixed value" : "not read from the committed settings"}; it is the user's preference in UserSettingsV1`)
        }
      }
    }
    if (!isSet) report("preference-bypass", app.name, at(app.root.file), `nothing sets ${member} of ${feature.name}, so the user's preference in UserSettingsV1 has no effect`)
  }

  /** The two layers between a page and its domains, by what a report calls them. */
  const HOSTS = { application: "the application", bindings: "the binding" } as const
  const hosts = (Object.keys(HOSTS) as Array<keyof typeof HOSTS>).flatMap(layer =>
    modules.filter(node => inside(node, layer)).map(node => ({ node, host: HOSTS[layer], named: fileReferences(node.file, node.tokens, options) })))
  /** `type Why = PreflightBlockReason;`, in a module or in a function of it, by the path of the new name. */
  const aliases = new Map<string, string[]>()
  const pathIn = (node: ModuleNode, name: string) => [options.crateIdent, ...node.path, name].join("::")
  for (const { node, named } of hosts) {
    for (const [idx, tok] of node.tokens.entries()) {
      const [name, equals, target] = node.tokens.slice(idx + 1, idx + 4)
      if (tok.kind !== "ident" || tok.value !== "type" || name?.kind !== "ident" || equals?.value !== "=") continue
      const chain = named.find(ref => ref.offset === target?.offset)?.chain
      if (chain) aliases.set(pathIn(node, name.value), chain)
    }
  }
  /** The path of a verdict under the name of its own type. */
  const unaliased = (node: ModuleNode, chain: string[]) => {
    const seen = new Set<string>()
    for (let type = chain.slice(0, -1); ; ) {
      const key = type.length === 1 ? pathIn(node, type[0]!) : type.join("::")
      const target = aliases.get(key)
      if (!target || seen.has(key)) return [...type, chain.at(-1)!]
      seen.add(key)
      type = target
    }
  }
  for (const { node, host, named } of hosts) {
    const verdictsIn = new Map<string, string[]>()
    const references = named.map(ref => ({ ...ref, chain: unaliased(node, ref.chain) })).filter(ref => {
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
          report("application-policy", app.name, at(node.file, expr.offset), `${host} decides what follows from ${type}; that is ${VERDICTS[type]!.owner}'s recovery`)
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
      if (!unread) report("application-policy", app.name, at(node.file, ref.offset), `${host} makes the verdict ${type}::${name} itself; ${owner} decides it`)
    }
  }
}
