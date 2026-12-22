// Follows values through the functions of one crate, so a gate can say which types a composition really hands on.
// Every `let`, call, `match` arm, struct literal, closure and assignment on the way is evaluated symbolically;
// `Some`, `Ok`, `Arc::new` and the like are transparent, an error path yields nothing, and constructors of other
// crates yield a value of their type over their arguments. Anything else is an "unread" value that keeps its inputs:
// a caller must treat it as unproven, never as fine.
import type { RustToken } from "./rules"
import { type Expr, type Pattern, readBody, readParams, readValue } from "./rust-expr"
import { implHeader, type ModuleNode, parseItems, pathResolver, type RustItem, walkModules } from "./rust-items"

export type Place = { file: string; offset: number }
export type Built = { kind: "built"; type: string; at: Place; parts: Value[]; fields?: Map<string, Value> }
export type Value =
  | Built
  | { kind: "none"; at: Place }
  /** An error or a path that already returned: no value comes out of it. */
  | { kind: "never"; left?: boolean }
  /** An enum variant without data, a constant, `true`, `false` or a string (its JSON). */
  | { kind: "constant"; path: string; at: Place }
  /** A tuple or an array. */
  | { kind: "tuple"; items: Value[]; at: Place }
  | { kind: "function"; at: Place; call: (args: Value[], at: Place) => Value }
  | { kind: "either"; items: Value[]; at: Place }
  | { kind: "unread"; why: string; parts: Value[]; at: Place }

type Fit = "yes" | "no" | "maybe"
export type Definition = { path: string; node: ModuleNode; item: RustItem; crate: string }
export type Method = { name: string; node: ModuleNode; item: RustItem; crate: string; self: string }
export type Implementation = { trait?: string; type: string; methods: Map<string, Method> }
type Frame = { node: ModuleNode; self?: string; crate: string; returns: Value[]; uses: Map<string, string[]> }

const NEVER: Value = { kind: "never" }
const LEFT: Value = { kind: "never", left: true }
/** Wrappers that change nothing about what is inside. */
const TRANSPARENT = /(?:^|::)(?:Some|Ok|(?:Arc|Rc|Box|Mutex|RwLock|RefCell|Cell|Cow|Option|Result)::(?:new|clone|from|Some|Ok|Owned|Borrowed))$/
const SAME = new Set(["clone", "cloned", "copied", "as_ref", "as_mut", "as_deref", "to_owned", "into", "borrow", "ok_or", "ok_or_else", "ok",
  "map_err", "expect", "unwrap", "inspect", "by_ref", "into_inner"])
const MAX_DEPTH = 40

function either(items: Value[], at: Place): Value {
  const flat = new Set<Value>()
  for (const item of items) for (const one of item.kind === "either" ? item.items : [item]) if (one.kind !== "never") flat.add(one)
  if (!flat.size) return items.every(item => item.kind === "never" && item.left) && items.length ? LEFT : NEVER
  return flat.size === 1 ? [...flat][0]! : { kind: "either", items: [...flat], at }
}

/** The variables of a function, innermost scope last. */
class Scopes {
  constructor(private readonly maps: Array<Map<string, Value>>) {}
  find(name: string) {
    for (let idx = this.maps.length - 1; idx >= 0; idx -= 1) if (this.maps[idx]!.has(name)) return this.maps[idx]!.get(name)
    return undefined
  }
  bind(name: string, value: Value) {
    this.maps.at(-1)!.set(name, value)
  }
  write(name: string, value: Value) {
    for (let idx = this.maps.length - 1; idx >= 0; idx -= 1) {
      if (!this.maps[idx]!.has(name)) continue
      this.maps[idx]!.set(name, value)
      return
    }
  }
  inner() {
    return new Scopes([...this.maps, new Map()])
  }
  fork() {
    return new Scopes(this.maps.map(scope => new Map(scope)))
  }
  /** Takes over what the branches that go on left in the shared variables. */
  join(branches: Scopes[], at: Place) {
    if (!branches.length) return
    for (const [idx, scope] of this.maps.entries()) {
      for (const name of scope.keys()) scope.set(name, either(branches.map(branch => branch.maps[idx]!.get(name)!), at))
    }
  }
}

export class ValueFlow {
  readonly definitions = new Map<string, Definition>()
  readonly implementations: Implementation[] = []
  /** Every struct literal evaluated so far, by type. */
  readonly literals = new Map<string, Built[]>()
  /** Calls that were not entered because the path is in `sinks`. */
  readonly sunk: Array<{ path: string; args: Value[]; at: Place }> = []
  /** Methods called on a value whose type has none of that name, or is not known. */
  readonly unfollowed: Array<{ name: string; at: Place }> = []
  private readonly methods = new Map<string, Map<string, Method>>()
  private readonly constants = new Map<string, Method>()
  private readonly resolver
  private readonly bodies = new Map<RustItem, Expr | string>()
  private readonly running: RustItem[] = []

  constructor(
    crates: Iterable<{ ident: string; roots: ModuleNode[] }>,
    /** The crate whose functions are entered. */
    private readonly own: string,
    /** Functions and methods that are recorded instead of entered, each with the type it answers. The type may be a
     *  name of the caller's own, whose methods are then found here only. */
    private readonly sinks: Map<string, string> = new Map(),
  ) {
    const all = [...crates]
    this.resolver = pathResolver(all)
    const impls: Array<{ node: ModuleNode; item: RustItem; crate: string }> = []
    for (const { ident, roots } of all) {
      for (const root of roots) {
        for (const node of walkModules(root)) {
          for (const item of node.items) {
            if (item.kind === "impl" && item.body) impls.push({ node, item, crate: ident })
            else if (item.name && !["mod", "use", "macro", "macro-call", "extern-crate"].includes(item.kind)) {
              const path = [ident, ...node.path, item.name].join("::")
              if (!this.definitions.has(path)) this.definitions.set(path, { path, node, item, crate: ident })
            }
          }
        }
      }
    }
    for (const { node, item, crate } of impls) {
      const header = implHeader(node.tokens, item)
      const offset = node.tokens[item.head]?.offset ?? 0
      const type = this.alias(this.resolve(node, offset, header.selfType))
      const methods = new Map<string, Method>()
      for (const member of parseItems(node.tokens, node.file, item.body![0] + 1, item.body![1])) {
        if (!member.name) continue
        const own = { name: member.name, node, item: member, crate, self: type }
        if (member.kind === "fn") methods.set(member.name, own)
        if (member.kind === "const") this.constants.set(type + "::" + member.name, own)
      }
      this.implementations.push({ trait: header.trait && this.resolve(node, offset, header.trait), type, methods })
      const known = this.methods.get(type) ?? new Map<string, Method>()
      // An inherent function wins over one a trait provides under the same name.
      for (const [name, method] of methods) if (!header.trait || !known.has(name)) known.set(name, method)
      this.methods.set(type, known)
    }
  }

  resolve(node: ModuleNode, offset: number, path: string[], self?: string): string {
    if (path[0] === "Self" && self) return [self, ...path.slice(1)].join("::")
    return (this.resolver(node.file, offset, path) ?? path).join("::")
  }
  /** The type a `type A = B<…>` names. */
  private alias(path: string, depth = 0): string {
    const found = this.definitions.get(path)
    if (found?.item.kind !== "type" || depth > 5) return path
    const { node, item } = found
    const from = node.tokens.findIndex((tok, idx) => idx > item.head && tok.kind === "punct" && tok.value === "=")
    const segments: string[] = []
    for (let idx = from + 1; idx < item.end; idx += 1) {
      const tok = node.tokens[idx]!
      if (tok.kind === "ident") segments.push(tok.value)
      else if (tok.value !== "::") break
    }
    return segments.length ? this.alias(this.resolve(node, node.tokens[from]!.offset ?? 0, segments), depth + 1) : path
  }

  /** Calls the function or method at `path` with `args`. */
  enter(path: string, args: Value[], at: Place): Value {
    const found = this.definitions.get(path)
    if (found?.item.kind === "fn") return this.run({ ...found, self: undefined }, args, at)
    const method = this.methodAt(path)
    return method ? this.run(method, args, at) : { kind: "unread", why: path + " is not a function of the workspace", parts: args, at }
  }

  /** The value of the associated constant at `path`. */
  constant(path: string): Value {
    const cut = path.lastIndexOf("::")
    const found = this.constants.get(this.alias(path.slice(0, cut)) + path.slice(cut))
    const at = { file: found?.node.file ?? "", offset: found?.node.tokens[found.item.head]?.offset ?? 0 }
    if (!found) return { kind: "unread", why: path + " is not defined", parts: [], at }
    const { tokens } = found.node
    // The `=` of the value; the type before it has none.
    const from = tokens.findIndex((tok, idx) => idx > found.item.head && tok.kind === "punct" && tok.value === "=") + 1
    try {
      const frame: Frame = { node: found.node, self: found.self, crate: found.crate, returns: [], uses: new Map() }
      return this.eval(readValue(tokens, from, found.item.end - 1), new Scopes([new Map()]), frame)
    } catch (error) {
      return { kind: "unread", why: path + " cannot be read: " + (error as Error).message, parts: [], at }
    }
  }
  /** The body of the method at `path` as a syntax tree, and where it stands. */
  source(path: string): { body: Expr; method: Method } | undefined {
    const method = this.methodAt(path)
    if (!method?.item.body) return undefined
    try {
      return { body: readBody(method.node.tokens, method.item.body[0], method.item.body[1]), method }
    } catch {
      return undefined
    }
  }

  /** What a method answers when nothing is known about its receiver and arguments. */
  answer(method: Method): Value {
    const at = { file: method.node.file, offset: method.node.tokens[method.item.head]?.offset ?? 0 }
    const unknown = (): Value => ({ kind: "unread", why: "an argument", parts: [], at })
    return this.run(method, this.params(method).map(unknown), at, true)
  }
  isEmpty(method: Method) {
    return !!method.item.body && method.item.body[1] === method.item.body[0] + 1
  }

  /** Everything `value` was made from, itself included; closures are read as if called once. */
  reach(value: Value): Built[] {
    const seen = new Set<Value>()
    const found: Built[] = []
    const queue: Value[] = [value]
    for (const next of queue) {
      if (seen.has(next)) continue
      seen.add(next)
      if (next.kind === "built") {
        found.push(next)
        queue.push(...next.parts, ...(next.fields?.values() ?? []))
      } else if (next.kind === "either" || next.kind === "tuple") queue.push(...next.items)
      else if (next.kind === "unread") queue.push(...next.parts)
      else if (next.kind === "function" && seen.size < 5000) queue.push(next.call([], next.at))
    }
    return found
  }

  private methodAt(path: string) {
    const cut = path.lastIndexOf("::")
    return cut === -1 ? undefined : this.methods.get(this.alias(path.slice(0, cut)))?.get(path.slice(cut + 2))
  }
  private params(fn: { node: ModuleNode; item: RustItem }) {
    const { tokens, file } = fn.node
    let open = fn.item.head + 2
    // Generic parameters come first; their bounds may hold parentheses of their own.
    for (let depth = 0; !(depth === 0 && tokens[open]?.value === "("); open += 1) {
      if (tokens[open]?.value === "<") depth += 1
      if (tokens[open]?.value === ">" && tokens[open - 1]?.value !== "-") depth -= 1
      if (open > fn.item.end) throw new Error("no parameter list in " + file)
    }
    let close = open
    for (let depth = 0; ; close += 1) {
      if (tokens[close]?.value === "(") depth += 1
      if (tokens[close]?.value === ")") depth -= 1
      if (depth === 0) break
    }
    return readParams(tokens, open, close)
  }
  /** Whether the declared result of `fn` mentions its own type. */
  private returnsSelf(fn: Method) {
    const { tokens } = fn.node
    const name = fn.self.split("::").at(-1)
    const stop = fn.item.body?.[0] ?? fn.item.end
    const arrow = tokens.findLastIndex((tok, idx) => idx > fn.item.head && idx < stop && tok.value === ">" && tokens[idx - 1]?.value === "-")
    return arrow !== -1 && tokens.slice(arrow, stop).some(tok => tok.kind === "ident" && (tok.value === "Self" || tok.value === name))
  }
  private takesMutably(fn: Method) {
    const { tokens } = fn.node
    const open = tokens.findIndex((tok, idx) => idx > fn.item.head && tok.value === "(")
    return tokens[open + 1]?.value === "&" && tokens[open + 2]?.value === "mut" && tokens[open + 3]?.value === "self"
  }

  private run(fn: { node: ModuleNode; item: RustItem; crate: string; self?: string }, args: Value[], at: Place, foreign = false): Value {
    const { node, item } = fn
    const unread = (why: string): Value => ({ kind: "unread", why, parts: args, at })
    if (!item.body) return unread((item.name ?? "a function") + " has no body")
    if (fn.crate !== this.own && !foreign) return unread((item.name ?? "a function") + " of " + fn.crate)
    if (this.running.length > MAX_DEPTH || this.running.filter(one => one === item).length > 1) return unread((item.name ?? "a function") + " calls itself")
    let body = this.bodies.get(item)
    if (body === undefined) {
      try {
        body = readBody(node.tokens, item.body[0], item.body[1])
      } catch (error) {
        body = (error as Error).message
      }
      this.bodies.set(item, body)
    }
    if (typeof body === "string") return unread((item.name ?? "a function") + " cannot be read: " + body)
    const scopes = new Scopes([new Map()])
    for (const [idx, name] of this.params(fn).entries()) scopes.bind(name, args[idx] ?? unread("a missing argument"))
    const frame: Frame = { node, self: fn.self, crate: fn.crate, returns: [], uses: new Map() }
    this.running.push(item)
    try {
      const value = this.eval(body, scopes, frame)
      return either([...frame.returns, value], at)
    } finally {
      this.running.pop()
    }
  }

  private bind(pattern: Pattern, value: Value, scopes: Scopes, frame: Frame, at: Place) {
    if (pattern.kind === "bind") {
      scopes.bind(pattern.name, value)
      if (pattern.inner) this.bind(pattern.inner, value, scopes, frame, at)
    } else if (pattern.kind === "tuple") {
      for (const [idx, item] of pattern.items.entries()) {
        const part = value.kind === "tuple" ? value.items[idx] : undefined
        this.bind(item, part ?? { kind: "unread", why: "a part of a tuple", parts: [value], at }, scopes, frame, at)
      }
    } else if (pattern.kind === "struct") {
      for (const field of pattern.fields) this.bind(field.pattern, this.field(value, field.name, at), scopes, frame, at)
    } else if (pattern.kind === "variant") {
      const through = ["Some", "Ok"].includes(pattern.segments.at(-1)!)
      for (const [idx, item] of pattern.items.entries()) {
        const inner = through ? value : value.kind === "built" && value.parts[idx] ? value.parts[idx]! : undefined
        this.bind(item, inner ?? { kind: "unread", why: "the content of a variant", parts: [value], at }, scopes, frame, at)
      }
    } else if (pattern.kind === "or" && pattern.items[0]) this.bind(pattern.items[0], value, scopes, frame, at)
  }

  /** A path as this function sees it: its own `use`s come before those of the module. */
  private seen(segments: string[], offset: number, frame: Frame) {
    const used = frame.uses.get(segments[0]!)
    return this.alias(this.resolve(frame.node, offset, used ? [...used, ...segments.slice(1)] : segments, frame.self))
  }
  private isEnum(path: string) {
    return this.definitions.get(path)?.item.kind === "enum"
  }

  /** Whether `value` fits `pattern`; a value or a pattern that is not known fits perhaps. */
  matches(pattern: Pattern, value: Value, frame: Frame, at: Place): Fit {
    if (pattern.kind === "any") return "yes"
    if (pattern.kind === "bind") return pattern.inner ? this.matches(pattern.inner, value, frame, at) : "yes"
    if (value.kind === "either" || value.kind === "unread" || value.kind === "function") return "maybe"
    const all = (fits: Fit[]): Fit => (fits.includes("no") ? "no" : fits.every(one => one === "yes") ? "yes" : "maybe")
    if (pattern.kind === "or") {
      const fits = pattern.items.map(item => this.matches(item, value, frame, at))
      return fits.includes("yes") ? "yes" : fits.includes("maybe") ? "maybe" : "no"
    }
    if (pattern.kind === "literal") {
      const known = value.kind === "constant" && (value.path.startsWith('"') || value.path === "true" || value.path === "false")
      return !known ? "maybe" : value.path === pattern.text ? "yes" : "no"
    }
    if (pattern.kind === "tuple") {
      if (value.kind !== "tuple") return "maybe"
      return all(pattern.items.map((item, idx) => (value.items[idx] ? this.matches(item, value.items[idx]!, frame, at) : "maybe")))
    }
    const name = pattern.segments.at(-1)
    if (pattern.kind === "path" && name === "None") return value.kind === "none" ? "yes" : "no"
    if (pattern.kind === "variant" && pattern.items.length === 1) {
      if (name === "Some") return value.kind === "none" ? "no" : this.matches(pattern.items[0]!, value, frame, at)
      if (name === "Ok") return value.kind === "never" ? "no" : this.matches(pattern.items[0]!, value, frame, at)
      if (name === "Err") return value.kind === "never" ? "yes" : "no"
    }
    if (value.kind === "none" || value.kind === "never") return "no"
    if (value.kind === "tuple") return "maybe"
    const wanted = this.seen(pattern.segments, at.offset, frame)
    const held = value.kind === "constant" ? value.path : value.type
    if (wanted !== held) return this.isEnum(wanted.slice(0, wanted.lastIndexOf("::"))) && this.isEnum(held.slice(0, held.lastIndexOf("::"))) ? "no" : "maybe"
    if (pattern.kind === "path" || value.kind === "constant") return "yes"
    if (pattern.kind === "struct") return all(pattern.fields.map(field => this.matches(field.pattern, this.field(value, field.name, at), frame, at)))
    return all(pattern.items.map((item, idx) => (value.parts[idx] ? this.matches(item, value.parts[idx]!, frame, at) : "maybe")))
  }

  private field(value: Value, name: string, at: Place): Value {
    if (value.kind === "either") return either(value.items.map(item => this.field(item, name, at)), at)
    if (value.kind === "never") return value
    if (value.kind === "tuple" && value.items[Number(name)]) return value.items[Number(name)]!
    if (value.kind === "built") {
      const known = value.fields?.get(name)
      if (known) return known
      // What a constructor that was not read keeps is among what went into it.
      if (!value.fields && value.parts.length) return either(value.parts, at)
    }
    return { kind: "unread", why: "field " + name, parts: [value], at }
  }

  /** Writes `value` to the variable or field `target` names. */
  private write(target: Expr, value: Value, scopes: Scopes, frame: Frame) {
    if (target.kind === "path" && target.segments.length === 1) scopes.write(target.segments[0]!, value)
    else if (target.kind === "field") {
      const at = this.at(target, frame)
      const holder = this.eval(target.receiver, scopes, frame)
      const items = (holder.kind === "either" ? holder.items : [holder]).map((item): Value =>
        item.kind === "built" && item.fields
          ? { ...item, fields: new Map([...item.fields, [target.name, value]]) }
          : { kind: "unread", why: "a value changed at " + target.name, parts: [item, value], at })
      this.write(target.receiver, either(items, at), scopes, frame)
    } else if (target.kind === "method" || target.kind === "opaque" || target.kind === "try") {
      const inner = target.kind === "method" ? target.receiver : target.kind === "try" ? target.value : target.parts[0]
      if (inner) this.write(inner, { kind: "unread", why: "a value changed through a borrow", parts: [value], at: this.at(target, frame) }, scopes, frame)
    }
  }
  private lent(expr: Expr, scopes: Scopes, frame: Frame, before: Value) {
    this.write(expr, { kind: "unread", why: "a value lent out to be changed", parts: [before], at: this.at(expr, frame) }, scopes, frame)
  }
  private at(expr: Expr, frame: Frame): Place {
    return { file: frame.node.file, offset: expr.offset }
  }

  private path(expr: Expr & { kind: "path" }, scopes: Scopes, frame: Frame): Value {
    const at = this.at(expr, frame)
    const { segments } = expr
    if (segments.length === 1) {
      const local = scopes.find(segments[0]!)
      if (local) return local
      if (segments[0] === "None") return { kind: "none", at }
      if (segments[0] === "true" || segments[0] === "false") return { kind: "constant", path: segments[0]!, at }
    }
    const path = this.seen(segments, expr.offset, frame)
    if (TRANSPARENT.test(path)) return { kind: "function", at, call: args => args[0] ?? { kind: "unread", why: path, parts: [], at } }
    if (/(?:^|::)Err$/.test(path)) return { kind: "function", at, call: () => NEVER }
    const found = this.definitions.get(path)
    if (found?.item.kind === "fn") return { kind: "function", at, call: (args, from) => this.call(path, args, from) }
    if (found?.item.kind === "struct") {
      const { node, item } = found
      // `struct A(…);` is a constructor function, `struct A;` a value.
      if (node.tokens.slice(item.head, item.end).some(tok => tok.value === "(") && !item.body) {
        return { kind: "function", at, call: args => ({ kind: "built", type: path, at, parts: args, fields: new Map(args.map((arg, idx) => [String(idx), arg])) }) }
      }
      return { kind: "built", type: path, at, parts: [] }
    }
    if (found) return { kind: "constant", path, at }
    const owner = this.alias(path.slice(0, Math.max(0, path.lastIndexOf("::"))))
    if (this.constants.has(owner + path.slice(path.lastIndexOf("::")))) return this.constant(path)
    const holder = this.definitions.get(owner)
    if (holder?.item.kind === "enum" && !this.methods.get(owner)?.has(path.slice(path.lastIndexOf("::") + 2))) {
      const { node, item } = holder
      const name = segments.at(-1)
      const variant = node.tokens.findIndex((tok, idx) => idx > item.body![0] && idx < item.body![1] && tok.value === name &&
        ["{", ",", "]"].includes(node.tokens[idx - 1]!.value))
      return node.tokens[variant + 1]?.value === "("
        ? { kind: "function", at, call: args => ({ kind: "built", type: path, at, parts: args }) }
        : { kind: "constant", path, at }
    }
    return { kind: "function", at, call: (args, from) => this.call(path, args, from) }
  }

  private call(path: string, args: Value[], at: Place): Value {
    const cut = path.lastIndexOf("::")
    const type = cut === -1 ? "" : this.alias(path.slice(0, cut))
    const name = path.slice(cut + 2)
    const answers = this.sinks.get(type + "::" + name)
    if (answers !== undefined) {
      this.sunk.push({ path: type + "::" + name, args, at })
      return { kind: "built", type: answers, at, parts: args }
    }
    if (this.definitions.get(path)?.item.kind === "fn") return this.enter(path, args, at)
    const holder = this.definitions.get(type)
    if (!holder || !["struct", "enum", "union"].includes(holder.item.kind)) return { kind: "unread", why: path + " is outside the workspace", parts: args, at }
    const method = this.methods.get(type)?.get(name)
    // A function a macro or a derive writes is not in the source; what it makes is still made from its arguments.
    if (!method) return args[0]?.kind === "built" && args[0].type === type ? { kind: "unread", why: path, parts: args, at } : { kind: "built", type, at, parts: args }
    if (method.crate === this.own) {
      const value = this.run(method, args, at)
      const made = (one: Value): Value => (one.kind === "built" && one.type === type && this.returnsSelf(method) ? { ...one, at, parts: [...one.parts, ...args] } : one)
      if (value.kind === "either") return either(value.items.map(made), at)
      if (value.kind !== "unread" || !this.returnsSelf(method)) return made(value)
    }
    return this.returnsSelf(method) ? { kind: "built", type, at, parts: args } : { kind: "unread", why: path, parts: args, at }
  }

  private apply(fn: Value, args: Value[], at: Place): Value {
    if (fn.kind === "function") return fn.call(args, at)
    if (fn.kind === "either") return either(fn.items.map(item => this.apply(item, args, at)), at)
    if (fn.kind === "never") return fn
    return { kind: "unread", why: "a call of an unknown function", parts: [fn, ...args], at }
  }

  private method(expr: Expr & { kind: "method" }, scopes: Scopes, frame: Frame): Value {
    const at = this.at(expr, frame)
    const receiver = this.eval(expr.receiver, scopes, frame)
    const args = expr.args.map(arg => this.eval(arg, scopes, frame))
    if (receiver.kind === "never") return receiver
    if (args.some(arg => arg.kind === "never" && arg.left)) return LEFT
    const { name } = expr
    if (name === "take" || name === "replace" || name === "insert") {
      if (!(receiver.kind === "built" && this.methods.get(receiver.type)?.has(name))) {
        this.write(expr.receiver, name === "take" ? { kind: "none", at } : args.at(-1) ?? { kind: "unread", why: name, parts: [receiver], at }, scopes, frame)
        return receiver
      }
    }
    const one = (value: Value): Value => {
      if (value.kind === "never") return value
      const method = value.kind === "built" ? this.methods.get(value.type)?.get(name) : undefined
      if (value.kind === "built" && (method || this.sinks.has(value.type + "::" + name))) {
        if (method && this.takesMutably(method)) this.lent(expr.receiver, scopes, frame, value)
        return this.call(value.type + "::" + name, [value, ...args], at)
      }
      const absent = value.kind === "none"
      if (name === "unwrap_or_else" || name === "or_else") return absent ? this.apply(args[0]!, [], at) : value.kind === "unread" ? either([value, this.apply(args[0]!, [], at)], at) : value
      if (name === "unwrap_or" || name === "or") return absent ? args[0]! : value.kind === "unread" ? either([value, args[0]!], at) : value
      if (name === "map_or" || name === "map_or_else") {
        const fallback = () => (name === "map_or" ? args[0]! : this.apply(args[0]!, [], at))
        return absent ? fallback() : value.kind === "unread" ? either([fallback(), this.apply(args[1]!, [value], at)], at) : this.apply(args[1]!, [value], at)
      }
      if (name === "then" || name === "then_some") return either([{ kind: "none", at }, name === "then" ? this.apply(args[0]!, [], at) : args[0]!], at)
      if (name === "ok_or" || name === "ok_or_else" || name === "expect" || name === "unwrap") return absent ? NEVER : value
      if (name === "map" || name === "and_then") {
        if (absent) return value
        const mapped = this.apply(args[0]!, [value], at)
        return value.kind === "unread" ? { kind: "unread", why: value.why, parts: [mapped], at } : mapped
      }
      if (name === "filter" || name === "take_if") return either([value, { kind: "none", at }], at)
      if (SAME.has(name)) return value
      this.unfollowed.push({ name, at })
      return { kind: "unread", why: "." + name + "()", parts: [value, ...args], at }
    }
    return receiver.kind === "either" ? either(receiver.items.map(one), at) : one(receiver)
  }

  private block(expr: Expr & { kind: "block" }, outer: Scopes, frame: Frame): Value {
    const scopes = outer.inner()
    const at = this.at(expr, frame)
    for (const statement of expr.statements) {
      if (statement.kind === "expr") {
        const value = this.eval(statement.value, scopes, frame)
        if (value.kind === "never" && value.left) return LEFT
        continue
      }
      if (statement.kind === "use") {
        for (const { path, alias } of statement.bindings) if (path.at(-1) !== "*") frame.uses.set(alias ?? path.at(-1)!, path)
        continue
      }
      const value: Value = statement.value ? this.eval(statement.value, scopes, frame) : { kind: "unread", why: "a variable set later", parts: [], at }
      if (value.kind === "never" && value.left) return LEFT
      if (statement.otherwise && this.matches(statement.pattern, value, frame, at) !== "yes") {
        const other = this.eval(statement.otherwise, scopes.fork(), frame)
        if (this.matches(statement.pattern, value, frame, at) === "no") return other
      }
      this.bind(statement.pattern, value, scopes, frame, at)
    }
    return expr.tail ? this.eval(expr.tail, scopes, frame) : { kind: "unread", why: "()", parts: [], at }
  }

  /** Runs the branches that may be taken, each on its own copy of the variables, and joins what they leave. */
  private branches(paths: Array<(scopes: Scopes) => Value>, scopes: Scopes, at: Place): Value {
    const values: Value[] = []
    const left: Scopes[] = []
    for (const path of paths) {
      const own = scopes.fork()
      const value = path(own)
      values.push(value)
      if (!(value.kind === "never" && value.left)) left.push(own)
    }
    scopes.join(left, at)
    return either(values, at)
  }

  /** Evaluates a condition and binds what its `let`s name; tells whether it can only go one way. */
  private condition(expr: Expr, scopes: Scopes, frame: Frame): Fit {
    if (expr.kind === "test") {
      const value = this.eval(expr.value, scopes, frame)
      const at = this.at(expr, frame)
      this.bind(expr.pattern, value, scopes, frame, at)
      return this.matches(expr.pattern, value, frame, at)
    }
    if (expr.kind === "opaque" && expr.parts.some(part => part.kind === "test")) {
      const all = expr.parts.map(part => this.condition(part, scopes, frame))
      return all.includes("no") ? "no" : all.every(one => one === "yes") ? "yes" : "maybe"
    }
    const value = this.eval(expr, scopes, frame)
    return value.kind !== "constant" ? "maybe" : value.path === "true" ? "yes" : value.path === "false" ? "no" : "maybe"
  }

  private eval(expr: Expr, scopes: Scopes, frame: Frame): Value {
    const at = this.at(expr, frame)
    switch (expr.kind) {
      case "path":
        return this.path(expr, scopes, frame)
      case "call": {
        const callee = this.eval(expr.callee, scopes, frame)
        const args = expr.args.map(arg => this.eval(arg, scopes, frame))
        return args.some(arg => arg.kind === "never" && arg.left) ? LEFT : this.apply(callee, args, at)
      }
      case "method":
        return this.method(expr, scopes, frame)
      case "field":
        return this.field(this.eval(expr.receiver, scopes, frame), expr.name, at)
      case "struct": {
        const type = this.seen(expr.segments, expr.offset, frame)
        const base = expr.base && this.eval(expr.base, scopes, frame)
        const fields = new Map<string, Value>(base?.kind === "built" ? base.fields : [])
        const written = new Set<string>()
        for (const field of expr.fields) {
          const value = this.eval(field.value, scopes, frame)
          if (value.kind === "never" && value.left) return LEFT
          // A field written twice is one per `#[cfg]`: either may be what is built.
          fields.set(field.name, written.has(field.name) ? either([fields.get(field.name)!, value], at) : value)
          written.add(field.name)
        }
        const built: Built = { kind: "built", type, at, parts: base ? [base] : [], fields }
        this.literals.set(type, [...(this.literals.get(type) ?? []), built])
        return built
      }
      case "closure": {
        const inner = scopes.inner()
        return {
          kind: "function",
          at,
          call: args => {
            const own = inner.inner()
            for (const [idx, param] of expr.params.entries()) this.bind(param, args[idx] ?? { kind: "unread", why: "an argument", parts: [], at }, own, frame, at)
            if (this.running.length > MAX_DEPTH) return { kind: "unread", why: "a closure that calls itself", parts: args, at }
            const nested: Frame = { ...frame, returns: [] }
            return either([this.eval(expr.body, own, nested), ...nested.returns], at)
          },
        }
      }
      case "block":
        return this.block(expr, scopes, frame)
      case "match": {
        const value = this.eval(expr.scrutinee, scopes, frame)
        if (value.kind === "never" && value.left) return LEFT
        const paths: Array<(own: Scopes) => Value> = []
        for (const arm of expr.arms) {
          const fits = this.matches(arm.pattern, value, frame, { ...at, offset: arm.body.offset })
          if (fits === "no") continue
          paths.push(own => {
            const inner = own.inner()
            this.bind(arm.pattern, value, inner, frame, at)
            if (arm.guard) this.condition(arm.guard, inner, frame)
            return this.eval(arm.body, inner, frame)
          })
          if (fits === "yes" && !arm.guard) break
        }
        return this.branches(paths, scopes, at)
      }
      case "if": {
        // The condition may change variables of its own; both branches then start from what it left.
        const known = this.condition(expr.condition, scopes.fork().inner(), frame)
        const paths: Array<(own: Scopes) => Value> = []
        if (known !== "no") {
          paths.push(own => {
            const inner = own.inner()
            this.condition(expr.condition, inner, frame)
            return this.eval(expr.then, inner, frame)
          })
        }
        if (known !== "yes") paths.push(own => (expr.otherwise ? this.eval(expr.otherwise, own, frame) : { kind: "unread", why: "()", parts: [], at }))
        return this.branches(paths, scopes, at)
      }
      case "loop": {
        for (const part of expr.parts) this.condition(part, scopes.inner(), frame)
        this.branches([own => this.eval(expr.body, own, frame), () => ({ kind: "unread", why: "()", parts: [], at })], scopes, at)
        return { kind: "unread", why: "a loop", parts: [], at }
      }
      case "tuple":
      case "array":
        return { kind: "tuple", items: expr.items.map(item => this.eval(item, scopes, frame)), at }
      case "try": {
        const value = this.eval(expr.value, scopes, frame)
        const items = value.kind === "either" ? value.items : [value]
        const missing = items.filter(item => item.kind === "none")
        frame.returns.push(...missing)
        if (value.kind === "never" || missing.length === items.length) return LEFT
        return either(items.filter(item => item.kind !== "none"), at)
      }
      case "lend": {
        const value = this.eval(expr.value, scopes, frame)
        this.lent(expr.value, scopes, frame, value)
        return value
      }
      case "return":
        if (expr.value) frame.returns.push(this.eval(expr.value, scopes, frame))
        return LEFT
      case "assign": {
        const value = this.eval(expr.value, scopes, frame)
        this.write(expr.target, value, scopes, frame)
        return { kind: "unread", why: "()", parts: [], at }
      }
      case "text":
        return { kind: "constant", path: JSON.stringify(expr.value), at }
      case "test": {
        const fits = this.condition(expr, scopes, frame)
        return fits === "maybe" ? { kind: "unread", why: "a condition", parts: [], at } : { kind: "constant", path: String(fits === "yes"), at }
      }
      case "opaque": {
        const only = expr.text === "!" && expr.parts.length === 1 ? this.condition(expr.parts[0]!, scopes, frame) : "maybe"
        if (only !== "maybe") return { kind: "constant", path: String(only === "no"), at }
        return { kind: "unread", why: expr.text, parts: expr.parts.map(part => this.eval(part, scopes, frame)), at }
      }
    }
  }
}

/** Type names a struct's fields mention, resolved to their definitions. */
export function fieldTypes(flow: ValueFlow, path: string): string[] {
  const found = flow.definitions.get(path)
  if (found?.item.kind !== "struct") return []
  const { node, item } = found
  const types = new Set<string>()
  const tokens: RustToken[] = node.tokens
  for (let idx = item.head + 2; idx < item.end; idx += 1) {
    const tok = tokens[idx]!
    if (tok.kind !== "ident" || !/^[A-Z]/.test(tok.value) || tokens[idx - 1]?.value === "::") continue
    types.add(flow.resolve(node, tok.offset ?? 0, [tok.value]))
  }
  // A qualified field type is reached through its whole path.
  for (let idx = item.head + 2; idx < item.end; idx += 1) {
    if (tokens[idx]!.kind !== "ident" || tokens[idx + 1]?.value !== "::" || tokens[idx - 1]?.value === "::") continue
    const segments = [tokens[idx]!.value]
    for (let at = idx + 1; tokens[at]?.value === "::" && tokens[at + 1]?.kind === "ident"; at += 2) segments.push(tokens[at + 1]!.value)
    types.add(flow.resolve(node, tokens[idx]!.offset ?? 0, segments))
  }
  return [...types]
}
