// What a value of a Rust function is and how it was come by, read from the types the workspace declares. No compiler:
// a type is followed from parameters, members, results and written types through locals, patterns, closures and the
// containers of the standard library. What cannot be followed has no type, which a rule takes as "not proven".
import { findMatchingClose, type RustToken } from "./rules"
import { type Expr, type Pattern, readArguments, readBody, readValue, RustReader } from "./rust-expr"
import { fileReferences, type ModuleNode, parseItems, type PathResolver, type ReferenceOptions, type RustItem, walkModules } from "./rust-items"

/** A round over the elements of a list: a `for`, or a closure the list calls for each. `isListed` says that the list is
 *  one of what a rule is about, `handed` counts how often an element of it was given to someone. */
export type Loop = { depth: number; handed: number; isListed: boolean; saved?: boolean }
/** What is known of a value besides its type: it is the element of a round, it came out of a list of what a rule is
 *  about, or it was read from what the user saved. A list is `asked` when only what equals a given value is left in it. */
type Flags = { each?: Loop; listed?: boolean; saved?: boolean; asked?: boolean }
export type Type = Flags & (
  | { kind: "named"; path: string; args: Type[] }
  /** An option, or a result as long as it is good. */
  | { kind: "maybe"; of: Type }
  /** Whatever can be gone through: a list, a slice, a set, an iterator. */
  | { kind: "many"; of: Type }
  | { kind: "map"; key: Type; of: Type }
  | { kind: "tuple"; items: Type[] }
  | { kind: "fn"; params: Type[]; ret?: Type }
  /** A type parameter, or something no container holds yet. */
  | { kind: "open"; name?: string; bound?: Type }
  | { kind: "never" }
)
export type Signature = { path: string; name: string; hasSelf: boolean; params: Array<{ pattern: Pattern; type: Type }>; ret?: Type }
/** A function with a body, or a `const` with a value. */
export type Callable = { signature: Signature; node: ModuleNode; item: RustItem; self?: Type; body?: Expr; unread?: string }
type Decl = { path: string; node: ModuleNode; item: RustItem }
type Scope = { node: ModuleNode; self?: Type; generics: Map<string, Type> }
export type Library = { ident: string; roots: ModuleNode[] }

const UNIT: Type = { kind: "tuple", items: [] }
const named = (path: string, args: Type[] = []): Type => ({ kind: "named", path, args })
const maybe = (of: Type): Type => ({ kind: "maybe", of })
const many = (of: Type): Type => ({ kind: "many", of })
const NUMBER = named("usize")
const BOOL = named("bool")
const STRING = "String"
const TEXT = named(STRING)
const SCALARS = /^(?:bool|char|[iuf](?:8|16|32|64|128)|[iu]size)$/
/** A list of its first argument. */
const LISTS = new Set(["Vec", "VecDeque", "LinkedList", "HashSet", "BTreeSet", "BinaryHeap", "Iterator", "IntoIterator", "DoubleEndedIterator", "ExactSizeIterator", "FusedIterator", "IntoIter", "Iter", "IterMut", "Drain"])
const MAPS = new Set(["HashMap", "BTreeMap"])
/** Stands for its first argument. */
const WRAPPERS = new Set(["Arc", "Rc", "Box", "Cow", "Mutex", "RwLock", "RefCell", "Cell", "OnceLock", "OnceCell", "LazyLock", "LazyCell", "MutexGuard", "RwLockReadGuard", "RwLockWriteGuard", "Ref", "RefMut", "Pin", "Weak", "Peekable", "Rev", "Skip", "Take", "Reverse", "ManuallyDrop", "Deref", "DerefMut", "AsRef", "AsMut", "Borrow", "BorrowMut"])

export const pathIn = (ident: string, node: ModuleNode, name: string) => [ident, ...node.path, name].join("::")
/** The type itself, whatever it is wrapped in. */
export function bare(type: Type | undefined): Type | undefined {
  return type?.kind === "maybe" ? bare(type.of) : type
}
/** `type` with `flags` on what it holds. */
function mark(type: Type, flags: Flags): Type {
  if (type.kind === "maybe" || type.kind === "many") return { ...type, of: mark(type.of, flags) }
  if (type.kind === "tuple") return { ...type, items: type.items.map(item => mark(item, flags)) }
  return { ...type, ...flags }
}
/** What `type` holds, itself included, as deep as an option or a tuple goes. */
export function heldIn(type: Type | undefined): Type[] {
  if (type?.kind === "maybe") return heldIn(type.of)
  if (type?.kind === "tuple") return [type, ...type.items.flatMap(heldIn)]
  return type ? [type] : []
}
const flagsOf = (type: Type | undefined): Flags => {
  const held = heldIn(type?.kind === "many" ? type.of : type)
  return { each: held.find(one => one.each)?.each, listed: held.some(one => one.listed) || undefined, saved: held.some(one => one.saved) || undefined }
}
const isOpen = (type: Type): boolean => type.kind === "open" || ((type.kind === "maybe" || type.kind === "many") && isOpen(type.of))
/** The type of a value that is one of several. */
function join(types: Array<Type | undefined>): Type | undefined {
  const given = types.filter(type => type?.kind !== "never")
  if (!given.length) return types[0]
  if (given.some(type => !type)) return undefined
  const known = given as Type[]
  const best = known.find(type => !isOpen(type)) ?? known[0]!
  const saved = known.some(type => flagsOf(type).saved)
  const each = known.map(type => flagsOf(type).each).find(Boolean)
  return saved || each ? mark(best, { ...(saved ? { saved } : {}), ...(each ? { each } : {}) }) : best
}

/** The declarations of the workspace and the types they are written with. */
export class Declarations {
  readonly callables: Callable[] = []
  /** The first of them of each path. */
  private readonly callablePaths = new Map<string, Callable>()
  private readonly decls = new Map<string, Decl>()
  private readonly methods = new Map<string, Map<string, Signature>>()
  private readonly byName = new Map<string, Signature[]>()
  private readonly targets = new Map<string, Type>()
  private readonly holders = new Map<string, Array<{ struct: string; type: Type }>>()
  private readonly references = new Map<string, Map<number, { written: string; chain: string[] }>>()
  private readonly members = new Map<string, Map<string, Type>>()
  private readonly idents = new Map<ModuleNode, string>()

  constructor(libraries: Library[], private readonly options: Omit<ReferenceOptions, "crateIdent">, private readonly resolve: PathResolver) {
    const nodes = libraries.flatMap(({ ident, roots }) => roots.flatMap(walkModules).map(node => ({ ident, node })))
    const found: Array<{ ident: string; node: ModuleNode; item: RustItem }> = []
    for (const { ident, node } of nodes) {
      this.idents.set(node, ident)
      const queue = [...node.items]
      for (const item of queue) {
        found.push({ ident, node, item })
        // What a macro is given to declare.
        if (item.kind === "macro-call") queue.push(...parseItems(node.tokens, node.file, item.head + 3, item.end - 1, true))
        // What a function declares for itself.
        if (item.kind === "fn" && item.body) queue.push(...this.within(node, item))
        if (item.kind === "impl" || item.kind === "trait") {
          for (const inner of item.body ? this.within(node, item) : []) if (inner.kind === "fn" && inner.body) queue.push(...this.within(node, inner))
        }
        if (!item.name || !["struct", "enum", "union", "type", "trait", "fn", "const", "static"].includes(item.kind)) continue
        const path = pathIn(ident, node, item.name)
        if (!this.decls.has(path)) this.decls.set(path, { path, node, item })
      }
    }
    for (const { ident, node, item } of found) this.declare(ident, node, item)
    for (const list of this.methods.values()) for (const one of list.values()) this.byName.set(one.name, [...(this.byName.get(one.name) ?? []), one])
    for (const [path, { item }] of this.decls) {
      if (item.kind !== "struct") continue
      for (const [name, type] of this.fieldsOf(path)) this.holders.set(name, [...(this.holders.get(name) ?? []), { struct: path, type }])
    }
  }

  private within(node: ModuleNode, item: RustItem) {
    return parseItems(node.tokens, node.file, item.body![0] + 1, item.body![1])
  }
  /** Reads what `item` calls by itself: a function, the methods of a type and the value of a constant. */
  private declare(ident: string, node: ModuleNode, item: RustItem) {
    if (item.kind === "fn") this.callable(node, item, pathIn(ident, node, item.name!), { node, generics: new Map() })
    if ((item.kind === "const" || item.kind === "static") && item.name) this.constant(node, item, pathIn(ident, node, item.name))
    if (!item.body || (item.kind !== "impl" && item.kind !== "trait")) return
    const { tokens } = node
    const scope: Scope = { node, generics: this.genericsOf(node, item) }
    let from = item.head + 1
    if (item.kind === "impl") {
      if (tokens[from]?.value === "<") from = this.closing(tokens, from) + 1
      let to = item.body[0]
      let of: [number, number] | undefined
      for (let at = from, depth = 0; at < item.body[0]; at += 1) {
        if (tokens[at]!.value === "<") depth += 1
        if (tokens[at]!.value === ">" && tokens[at - 1]!.value !== "-") depth -= 1
        if (depth === 0 && tokens[at]!.kind === "ident" && tokens[at]!.value === "for") {
          of = [from, at]
          from = at + 1
        }
        if (depth === 0 && tokens[at]!.kind === "ident" && tokens[at]!.value === "where") to = Math.min(to, at)
      }
      scope.self = this.typeAt(scope, from, to)
      const trait = of && this.typeAt(scope, of[0], of[1])
      if (trait?.kind === "named" && trait.path.split("::").at(-1) === "Deref" && scope.self.kind === "named") {
        const at = tokens.findIndex((tok, idx) => idx > item.body![0] && tok.value === "Target" && tokens[idx + 1]?.value === "=")
        if (at > 0 && at < item.body[1]) this.targets.set(scope.self.path, this.typeAt(scope, at + 2, item.body[1]))
      }
    } else scope.self = named(pathIn(ident, node, item.name!))
    const owner = scope.self.kind === "named" ? scope.self.path : ""
    const methods = this.methods.get(owner) ?? new Map<string, Signature>()
    if (owner) this.methods.set(owner, methods)
    for (const inner of this.within(node, item)) {
      if (inner.kind !== "fn" || !inner.name) continue
      const signature = this.callable(node, inner, (owner || pathIn(ident, node, "impl")) + "::" + inner.name, scope)
      if (!methods.has(inner.name)) methods.set(inner.name, signature)
    }
  }
  private closing(tokens: RustToken[], open: number) {
    let depth = 0
    for (let at = open; at < tokens.length; at += 1) {
      if (tokens[at]!.value === "<") depth += 1
      if (tokens[at]!.value === ">" && tokens[at - 1]!.value !== "-" && (depth -= 1) === 0) return at
    }
    return open
  }
  /** The type parameters of an item, each with what bounds it, or with `args` in their places. */
  private genericsOf(node: ModuleNode, item: RustItem, args: Type[] = []) {
    const { tokens } = node
    const found = new Map<string, Type>()
    const open = item.kind === "impl" ? item.head + 1 : item.head + 2
    if (tokens[open]?.value !== "<") return found
    const close = this.closing(tokens, open)
    const bounds: Array<[string, number, number]> = []
    let start = open + 1
    for (let at = open + 1, depth = 0; at <= close; at += 1) {
      const { value } = tokens[at]!
      if (at === close || (depth === 0 && value === ",")) {
        const name = tokens[start]?.kind === "ident" && tokens[start]!.value !== "const" ? tokens[start]!.value : undefined
        if (name && start < at) bounds.push([name, tokens[start + 1]?.value === ":" ? start + 2 : at, at])
        start = at + 1
      }
      if (["<", "(", "["].includes(value)) depth += 1
      if ([")", "]"].includes(value) || (value === ">" && tokens[at - 1]!.value !== "-")) depth -= 1
    }
    const stop = item.body?.[0] ?? item.end
    let where = close + 1
    while (where < stop && tokens[where]!.value !== "where") where += 1
    for (let at = where + 1; at < stop; at += 1) {
      const name = tokens[at]!.value
      const known = bounds.find(bound => bound[0] === name)
      if (!known || tokens[at + 1]?.value !== ":" || ![",", "where"].includes(tokens[at - 1]!.value)) continue
      let to = at + 2
      for (let depth = 0; to < stop && (depth > 0 || tokens[to]!.value !== ","); to += 1) {
        if (["<", "(", "["].includes(tokens[to]!.value)) depth += 1
        if ([")", "]"].includes(tokens[to]!.value) || (tokens[to]!.value === ">" && tokens[to - 1]!.value !== "-")) depth -= 1
      }
      if (known[1] === known[2]) known.splice(1, 2, at + 2, to)
    }
    for (const [name] of bounds) found.set(name, { kind: "open", name })
    for (const [idx, [name, from, to]] of bounds.entries()) {
      if (args[idx]) found.set(name, args[idx])
      else if (from < to) {
        const bound = this.typeAt({ node, generics: found }, from, to)
        found.set(name, bound.kind === "fn" || bound.kind === "many" ? bound : { kind: "open", name, bound })
      }
    }
    return found
  }
  private callable(node: ModuleNode, item: RustItem, path: string, outer: Scope): Signature {
    const { tokens } = node
    const scope: Scope = { ...outer, generics: new Map([...outer.generics, ...this.genericsOf(node, item)]) }
    const stop = item.body?.[0] ?? item.end
    const signature: Signature = { path, name: item.name!, hasSelf: false, params: [] }
    let open = item.head + 2
    if (tokens[open]?.value === "<") open = this.closing(tokens, open) + 1
    if (tokens[open]?.value !== "(") return signature
    const close = findMatchingClose(tokens, open, "(", ")", node.file)
    let start = open + 1
    for (let at = open + 1, depth = 0; at <= close; at += 1) {
      const { value } = tokens[at]!
      if (at === close || (depth === 0 && value === ",")) {
        while (tokens[start]?.value === "#" && start < at) start = findMatchingClose(tokens, start + 1, "[", "]", node.file) + 1
        let colon = start
        for (let inner = 0; colon < at && (inner > 0 || tokens[colon]!.value !== ":"); colon += 1) {
          if (["(", "[", "{"].includes(tokens[colon]!.value)) inner += 1
          if ([")", "]", "}"].includes(tokens[colon]!.value)) inner -= 1
        }
        if (tokens.slice(start, colon).some(tok => tok.value === "self")) signature.hasSelf = true
        else if (start < colon) {
          let pattern: Pattern = { kind: "any" }
          try {
            pattern = new RustReader(tokens, start, colon).pattern()
          } catch { /* Nobody reads a parameter without a name. */ }
          signature.params.push({ pattern, type: this.typeAt(scope, colon + 1, at) })
        }
        start = at + 1
      }
      if (["<", "(", "[", "{"].includes(value)) depth += 1
      if ([")", "]", "}"].includes(value) || (value === ">" && tokens[at - 1]!.value !== "-")) depth -= 1
    }
    if (tokens[close + 1]?.value === "-") {
      let to = close + 3
      while (to < stop && !(tokens[to]!.kind === "ident" && tokens[to]!.value === "where") && tokens[to]!.value !== ";") to += 1
      signature.ret = this.typeAt(scope, close + 3, to)
    } else signature.ret = UNIT
    if (!item.body) return signature
    const one: Callable = { signature, node, item, self: outer.self }
    try {
      one.body = readBody(tokens, ...item.body)
    } catch (error) {
      one.unread = (error as Error).message
    }
    this.keep(one)
    return signature
  }
  private constant(node: ModuleNode, item: RustItem, path: string) {
    const { tokens } = node
    const type = this.constantType(node, item)
    const equals = tokens.findIndex((tok, idx) => idx > type.to - 1 && tok.value === "=")
    if (equals < 0 || equals > item.end) return
    const one: Callable = { signature: { path, name: item.name!, hasSelf: false, params: [], ret: type.type }, node, item: { ...item, body: [equals, item.end - 1] } }
    try {
      one.body = readValue(tokens, equals + 1, item.end - 1)
    } catch (error) {
      one.unread = (error as Error).message
    }
    this.keep(one)
  }
  private keep(one: Callable) {
    this.callables.push(one)
    if (!this.callablePaths.has(one.signature.path)) this.callablePaths.set(one.signature.path, one)
  }
  /** What is called or read by `path`. */
  callableAt(path: string): Callable | undefined {
    return this.callablePaths.get(path)
  }
  private constantType(node: ModuleNode, item: RustItem) {
    let to = item.head + 2
    while (to < item.end && node.tokens[to]!.value !== "=") to += 1
    const from = node.tokens.findIndex((tok, idx) => idx > item.head && tok.value === ":") + 1
    return { type: from > 0 && from < to ? this.typeAt({ node, generics: new Map() }, from, to) : { kind: "open" } as Type, to }
  }

  /** The path written at `offset`, as its definition has it. A pattern does not say where it stands: `isNear` then
   *  takes the same path written closest to there, which has the same imports. */
  chainAt(node: ModuleNode, offset: number, segments: string[], isNear = false): string[] {
    const ident = this.idents.get(node)!
    if (!this.references.has(node.file)) {
      const at = new Map(node.tokens.map((tok, idx) => [tok.offset ?? -1, idx]))
      const found = new Map<number, { written: string; chain: string[] }>()
      for (const ref of fileReferences(node.file, node.tokens, { ...this.options, crateIdent: ident })) {
        if (ref.kind !== "path" && ref.kind !== "name") continue
        let written = ""
        for (let idx = at.get(ref.offset)!; node.tokens[idx]?.kind === "ident"; idx += 2) {
          written += "::" + node.tokens[idx]!.value
          if (node.tokens[idx + 1]?.value !== "::") break
        }
        found.set(ref.offset, { written: written.slice(2), chain: ref.chain })
      }
      this.references.set(node.file, found)
    }
    const places = this.references.get(node.file)!
    const written = segments.join("::")
    let near: { away: number; chain: string[] } | undefined
    if (isNear) for (const [at, ref] of places) if (ref.written === written && (!near || Math.abs(at - offset) < near.away)) near = { away: Math.abs(at - offset), chain: ref.chain }
    // `<Type>::name` stands behind its bracket.
    const here = isNear ? near?.chain : places.get(offset)?.chain
    const chain = here ?? this.resolve(node.file, offset, segments) ?? segments
    const known = [chain, [...node.path.length ? [ident, ...node.path] : [ident], ...chain]].find(path => this.decls.has(path.join("::")) || this.decls.has(path.slice(0, -1).join("::")))
    return known ?? chain
  }
  /** Every path `node` writes, with the definition it names. */
  pathsOf(node: ModuleNode) {
    this.chainAt(node, -1, ["Self"])
    return [...this.references.get(node.file)!].map(([offset, { chain }]) => ({ offset, chain }))
  }
  declared(path: string) {
    return this.decls.get(path)
  }
  /** The paths of every struct and enum. */
  types() {
    return [...this.decls].filter(([, { item }]) => ["struct", "enum"].includes(item.kind)).map(([path]) => path)
  }
  /** The item a path names, through any `type` between. */
  typeOf(chain: string[], args: Type[] = [], seen = 0): Type | undefined {
    const decl = this.decls.get(chain.join("::"))
    if (!decl) return undefined
    if (decl.item.kind !== "type") return named(decl.path, args)
    const { tokens } = decl.node
    const equals = tokens.findIndex((tok, idx) => idx > decl.item.head && tok.value === "=")
    return seen > 8 || equals < 0 || equals >= decl.item.end ? undefined : this.typeAt({ node: decl.node, generics: this.genericsOf(decl.node, decl.item, args) }, equals + 1, decl.item.end, seen + 1)
  }
  /** The type written in `[from, to)`. */
  typeAt(scope: Scope, from: number, to: number, seen = 0): Type {
    const { tokens } = scope.node
    let idx = from
    const value = () => (idx < to ? tokens[idx]!.value : "")
    const list = (close: string) => {
      const items: Type[] = []
      while (idx < to && value() !== close) {
        // `Item = T` names the element of an iterator.
        if (tokens[idx + 1]?.value === "=" && tokens[idx]!.kind === "ident") idx += 2
        const at = idx
        items.push(one())
        while (idx < to && value() !== "," && value() !== close) idx += 1
        if (value() === ",") idx += 1
        if (idx === at) idx += 1
      }
      idx += 1
      return items
    }
    const one = (): Type => {
      while (["&", "*", "mut", "const", "dyn", "impl", "?", "::", "ref", "+", ","].includes(value())) idx += 1
      if (value() === "for" && tokens[idx + 1]?.value === "<") {
        idx = this.closing(tokens, idx + 1) + 1
        return one()
      }
      if (value() === "!") return (idx += 1, { kind: "never" })
      if (value() === "(") {
        idx += 1
        const items = list(")")
        return items.length === 1 && tokens[idx - 2]?.value !== "," ? items[0]! : { kind: "tuple", items }
      }
      if (value() === "[") {
        idx += 1
        return many(list("]")[0] ?? { kind: "open" })
      }
      if (value() === "<") {
        idx = this.closing(tokens, idx) + 1
        while (value() === "::") idx += 2
        return { kind: "open" }
      }
      if (idx >= to || tokens[idx]!.kind !== "ident") return (idx += 1, { kind: "open" })
      const offset = tokens[idx]!.offset ?? 0
      const segments: string[] = []
      let args: Type[] = []
      let result: Type | undefined
      for (;;) {
        segments.push(value())
        idx += 1
        if (value() === "::" && tokens[idx + 1]?.value !== "<" && tokens[idx + 1]?.kind === "ident") {
          idx += 1
          continue
        }
        if (value() === "::" && tokens[idx + 1]?.value === "<") idx += 1
        if (value() === "<") {
          idx += 1
          args = list(">")
        } else if (value() === "(") {
          idx += 1
          const params = list(")")
          if (value() === "-" && tokens[idx + 1]?.value === ">") {
            idx += 2
            result = one()
          }
          return { kind: "fn", params, ret: result ?? UNIT }
        }
        if (value() === "::" && tokens[idx + 1]?.kind === "ident" && segments.length < 12) {
          idx += 1
          continue
        }
        break
      }
      // Whatever a bound adds with `+` says nothing about the value.
      while (value() === "+") {
        idx += 1
        one()
      }
      if (segments.length === 1 && scope.generics.has(segments[0]!)) return scope.generics.get(segments[0]!)!
      if (segments[0] === "Self") return segments.length === 1 ? scope.self ?? { kind: "open" } : { kind: "open" }
      const chain = this.chainAt(scope.node, offset, segments)
      const known = this.typeOf(chain, args, seen)
      if (known) return known
      const last = segments.at(-1)!
      const [first = { kind: "open" } as Type] = args
      if (last === "Option" || last === "Result") return maybe(first)
      if (LISTS.has(last)) return first.kind === "many" ? first : many(first)
      if (MAPS.has(last)) return { kind: "map", key: first, of: args[1] ?? { kind: "open" } }
      if (WRAPPERS.has(last) && args.length) return first
      return last === "str" ? TEXT : named(chain.join("::") === last ? last : chain.join("::"), args)
    }
    return one()
  }
  /** The members of a struct by name, those of a tuple struct by number. */
  fieldsOf(path: string, args: Type[] = []): Map<string, Type> {
    const known = args.length ? undefined : this.members.get(path)
    if (known) return known
    const found = new Map<string, Type>()
    if (!args.length) this.members.set(path, found)
    const decl = this.decls.get(path)
    if (!decl || (decl.item.kind !== "struct" && decl.item.kind !== "union")) return found
    const scope: Scope = { node: decl.node, self: named(path, args), generics: this.genericsOf(decl.node, decl.item, args) }
    this.readMembers(scope, decl.item.body ?? this.roundOf(decl), found)
    return found
  }
  /** The brackets of `struct Name(A, B);`. */
  private roundOf({ node, item }: Decl): [number, number] | undefined {
    let open = item.head + 2
    if (node.tokens[open]?.value === "<") open = this.closing(node.tokens, open) + 1
    return node.tokens[open]?.value === "(" ? [open, findMatchingClose(node.tokens, open, "(", ")", node.file)] : undefined
  }
  private readMembers(scope: Scope, span: [number, number] | undefined, found: Map<string, Type>) {
    if (!span) return
    const { tokens, file } = scope.node
    const isRound = tokens[span[0]]!.value === "("
    let start = span[0] + 1
    for (let at = start, depth = 0; at <= span[1]; at += 1) {
      const { value } = tokens[at]!
      if (at === span[1] || (depth === 0 && value === ",")) {
        while (tokens[start]?.value === "#" && start < at) start = findMatchingClose(tokens, start + 1, "[", "]", file) + 1
        if (tokens[start]?.value === "pub") start += tokens[start + 1]?.value === "(" ? findMatchingClose(tokens, start + 1, "(", ")", file) - start + 1 : 1
        if (start < at) found.set(isRound ? String(found.size) : tokens[start]!.value, this.typeAt(scope, isRound ? start : start + 2, at))
        start = at + 1
      }
      if (["<", "(", "[", "{"].includes(value)) depth += 1
      if ([")", "]", "}"].includes(value) || (value === ">" && tokens[at - 1]!.value !== "-")) depth -= 1
    }
  }
  /** What a variant of an enum holds, by name or by number; undefined for a variant the enum does not have. */
  variantOf(path: string, name: string, args: Type[] = []): Map<string, Type> | undefined {
    const decl = this.decls.get(path)
    if (decl?.item.kind !== "enum" || !decl.item.body) return undefined
    const { tokens, file } = decl.node
    for (let at = decl.item.body[0] + 1; at < decl.item.body[1]; at += 1) {
      while (tokens[at]!.value === "#") at = findMatchingClose(tokens, at + 1, "[", "]", file) + 1
      const word = tokens[at]!.value
      const open = tokens[at + 1]!
      const span: [number, number] | undefined = open.value === "(" || open.value === "{" ? [at + 1, findMatchingClose(tokens, at + 1, open.value, open.value === "(" ? ")" : "}", file)] : undefined
      if (word === name) {
        const found = new Map<string, Type>()
        this.readMembers({ node: decl.node, self: named(path, args), generics: this.genericsOf(decl.node, decl.item, args) }, span, found)
        return found
      }
      at = span ? span[1] + 1 : at + 1
      while (at < decl.item.body[1] && tokens[at]!.value !== ",") at += 1
    }
    return undefined
  }
  methodOf(type: Type, name: string): Signature | undefined {
    if (type.kind !== "named") return type.kind === "open" && type.bound ? this.methodOf(type.bound, name) : undefined
    const target = this.targets.get(type.path)
    return this.methods.get(type.path)?.get(name) ?? (target && this.methodOf(target, name))
  }
  targetOf(type: Type) {
    return type.kind === "named" ? this.targets.get(type.path) : undefined
  }
  /** What every method of this name gives back, when all agree: the answer for a receiver nobody could follow. */
  resultByName(name: string, count: number): Signature | undefined {
    const all = (this.byName.get(name) ?? []).filter(one => one.params.length === count)
    return all.length && new Set(all.map(one => JSON.stringify(one.ret ?? null))).size === 1 ? all[0] : undefined
  }
  memberByName(name: string): { struct: string; type: Type } | undefined {
    const all = this.holders.get(name) ?? []
    return all.length && new Set(all.map(one => JSON.stringify(one.type))).size === 1 ? all[0] : undefined
  }
  /** The function a path names, a method by its type included. */
  signatureOf(chain: string[]): Signature | undefined {
    const decl = this.decls.get(chain.join("::"))
    if (decl?.item.kind === "fn") return this.callableAt(decl.path)?.signature
    const type = this.typeOf(chain.slice(0, -1))
    return type && this.methodOf(type, chain.at(-1)!)
  }
}

/** A value as far as it is known. `isGiven` is false for a literal, a length and what a list answers unasked: a place in
 *  a list that such a value names was chosen here. `param` is the parameter it still is. `asks` are the rounds whose
 *  element this condition compares with a given value, `asksNot` those it does so for when it fails. */
export type Value = { type?: Type; isGiven: boolean; param?: string; asks?: Loop[]; asksNot?: Loop[] }
type Slot = Value & { depth: number; isSet: boolean }
type Names = Map<string, Slot>
type Frame = { rets: Value[]; loops: Loop[]; isClosure: boolean }

/** What a rule wants to hear of. Offsets are places in the file of the callable. */
export type Watch = {
  /** Whether a value of this type is one of what the rule is about. */
  isSubject(type: Type): boolean
  /** Whether comparing an element with a given value of this type says which element is meant. */
  isIdentity(type: Type): boolean
  /** One was taken out of a list of them, and nobody said which. */
  taken(offset: number, how: string): void
  /** `value` becomes the parameter, member, variant or result `slot`. */
  arrives(slot: string, declared: Type, value: Value, offset: number): void
  /** A struct is written out, or a member of one is replaced. */
  built(path: string, offset: number): void
  /** `mapped` stands for one of a list of them. */
  derived(mapped: Type): void
  /** The type of `member` as the rule sees it. */
  member(struct: string, member: string, type: Type): Type
  /** The function `name` is called or handed on; without a `path` it is none of the workspace's, or nobody knows whose. */
  uses(name: string, path: string | undefined, offset: number): void
  /** Something here cannot be read. */
  unread(offset: number, why: string, tokens: RustToken[]): void
  /** Parameters that name a place in a list, by the path of the function and their number. */
  places: Set<string>
}

const KEEPS = new Set(["iter", "iter_mut", "into_iter", "cloned", "copied", "rev", "by_ref", "as_slice", "as_mut_slice", "as_ref", "as_mut", "as_deref", "to_vec", "into_vec", "collect", "clone", "chain", "peekable", "inspect", "filter", "skip", "skip_while", "take_while", "step_by", "drain", "split_off", "to_owned", "into_boxed_slice", "fuse", "cycle", "union", "difference", "intersection", "borrow", "deref", "lock", "read", "write", "unwrap", "expect", "unwrap_or_else", "unwrap_or_default", "values", "keys", "into", "extract_if", "into_sorted_vec", "rsplit", "sorted", "unique"])
/** Asks a list about itself, or changes it: no element leaves it. */
const QUIET = new Set(["len", "count", "is_empty", "any", "all", "contains", "for_each", "try_for_each", "push", "push_back", "push_front", "extend", "extend_from_slice", "insert", "append", "clear", "retain", "truncate", "reserve", "sort", "sort_by", "sort_by_key", "sort_unstable", "sort_unstable_by", "sort_unstable_by_key", "dedup", "dedup_by", "dedup_by_key", "eq", "ne", "cmp", "partial_cmp", "starts_with", "ends_with", "swap", "reverse", "resize", "sum", "product", "is_sorted", "join", "concat", "size_hint", "capacity", "shrink_to_fit", "is_subset", "is_superset", "is_disjoint", "hash", "fmt", "fill"])
const PLACES = new Set(["position", "rposition", "binary_search", "binary_search_by", "binary_search_by_key", "partition_point"])
/** Gives back what it is called on, or what that guards. */
const SAME = new Set(["clone", "to_owned", "borrow", "borrow_mut", "as_ref", "as_mut", "as_deref", "as_deref_mut", "deref", "deref_mut", "lock", "read", "write", "try_lock", "try_read", "get", "get_mut", "get_or_init", "into_inner", "unwrap", "unwrap_or_else", "unwrap_or_default", "expect", "ok", "by_ref", "into", "load", "upgrade", "downgrade", "take", "replace", "as_inner"])
/** A place in a list worked out from another one. */
const DIVERGES = /^(?:panic|unreachable|todo|unimplemented|bail)!$/
/** The first argument, wrapped. */
const PASSES = /(?:^|::)(?:Arc|Rc|Box|Mutex|RwLock|RefCell|Cell|Cow|Reverse|OnceLock|Pin)::(?:new|clone|from|Borrowed|Owned|pin)$|(?:^|::)(?:mem::take|mem::replace|convert::identity|Reverse|Some|Ok|Clone::clone|From::from|Into::into)$/

/** Follows the values of one function and tells `watch` what happens to them. */
export class ValueReader {
  private frame: Frame = { rets: [], loops: [], isClosure: false }
  private depth = 0
  private guards: Loop[] = []

  constructor(private readonly all: Declarations, private readonly one: Callable, private watch: Watch) {}

  read() {
    const { signature, body, node, item } = this.one
    if (!body) return this.watch.unread(node.tokens[item.head]?.offset ?? 0, this.one.unread ?? "no body", node.tokens.slice(item.body![0], item.body![1]))
    const names: Names = new Map()
    if (this.one.self) names.set("self", { type: this.one.self, isGiven: true, depth: 0, isSet: true })
    for (const [idx, param] of signature.params.entries()) this.bind(names, param.pattern, { type: param.type, isGiven: true, param: signature.path + "#" + idx })
    const value = this.visit(body, names)
    if (signature.ret) this.arrive(signature.path + "()", signature.ret, value, this.lastOf(body).offset)
  }

  private lastOf(expr: Expr): Expr {
    return expr.kind === "block" && expr.tail ? this.lastOf(expr.tail) : expr
  }
  private isListed(type: Type): boolean {
    return heldIn(type).some(one => (one.kind === "named" && SCALARS.test(one.path) ? false : one.listed || this.watch.isSubject(one)))
  }
  private arrive(slot: string, declared: Type, value: Value, offset: number) {
    if (this.isListed(declared) || (value.type && this.isListed(value.type))) for (const { each } of heldIn(value.type)) if (each && !this.guards.includes(each)) each.handed += 1
    this.watch.arrives(slot, declared, value, offset)
  }
  /** An element of a round that is still going on leaves it, and no condition said which. */
  private escape(type: Type | undefined, offset: number, loops: Loop[]) {
    // A record that goes with its own model, like a prompt that waits, is not a list of models: only the model counts.
    const held = heldIn(type).filter(one => one.kind !== "tuple" && one.each && loops.includes(one.each) && !this.guards.includes(one.each) && this.isListed(one))
    if (held.some(one => one.each!.isListed || one === bare(type))) this.watch.taken(offset, "the first that fits, by leaving the loop")
  }

  private bind(names: Names, pattern: Pattern, value: Value) {
    const type = value.type
    switch (pattern.kind) {
      case "bind":
        names.set(pattern.name, { ...value, depth: this.depth, isSet: true })
        if (pattern.inner) this.bind(names, pattern.inner, value)
        return
      case "or":
        for (const item of pattern.items) this.bind(names, item, value)
        return
      case "tuple": {
        const held = type?.kind === "maybe" ? type.of : type
        // `[first, ..]` takes an element by its place.
        if (held?.kind === "many") {
          const takes = pattern.items.find(item => item.kind !== "any" && !(item.kind === "bind" && item.inner?.kind === "any"))
          if (takes && !held.asked && this.isListed(held.of)) this.watch.taken(this.at, "one by its place in a pattern")
          for (const item of pattern.items) this.bind(names, item, item.kind === "bind" && item.inner?.kind === "any" ? value : { ...value, type: held.of })
          return
        }
        for (const [idx, item] of pattern.items.entries()) this.bind(names, item, { type: held?.kind === "tuple" ? held.items[idx] : undefined, isGiven: value.isGiven })
        return
      }
      case "variant":
      case "struct": {
        const last = pattern.segments.at(-1)!
        const flags = flagsOf(type)
        const parts = pattern.kind === "variant"
          ? pattern.items.map((item, idx) => ({ name: String(idx), item }))
          : pattern.fields.map(field => ({ name: field.name, item: field.pattern }))
        if (pattern.segments.length === 1 && ["Some", "Ok", "Err"].includes(last)) {
          const of: Type | undefined = last === "Err" ? { kind: "open" } : type?.kind === "maybe" ? type.of : type
          for (const { item } of parts) this.bind(names, item, { ...value, type: of })
          return
        }
        const held = bare(type)
        const chain = this.all.chainAt(this.one.node, this.at, pattern.segments, true)
        const owner = this.all.typeOf(chain) ?? (pattern.segments[0] === "Self" && pattern.segments.length === 1 ? this.one.self : undefined)
        const parent = owner ? undefined : pattern.segments[0] === "Self" ? this.one.self : this.all.typeOf(chain.slice(0, -1))
        const args = held?.kind === "named" ? held.args : []
        const fields = owner?.kind === "named" ? this.all.fieldsOf(owner.path, args) : parent?.kind === "named" ? this.all.variantOf(parent.path, last, args) : undefined
        const struct = owner?.kind === "named" ? owner.path : undefined
        for (const { name, item } of parts) {
          const field = fields?.get(name)
          const seen = field && struct ? this.watch.member(struct, name, field) : field
          this.bind(names, item, { type: seen && this.carry(flags, seen), isGiven: value.isGiven })
        }
      }
    }
  }
  /** Where the statement or arm that is being read stands: patterns have no place of their own. */
  private at = 0
  private chain(offset: number, segments: string[]) {
    return this.all.chainAt(this.one.node, offset, segments)
  }
  /** `type` as a part of something with `flags`. */
  private carry(flags: Flags, type: Type): Type {
    const { each, listed, saved } = flags
    return each || saved ? mark(type, { ...(each ? { each } : {}), ...(listed ? { listed } : {}), ...(saved ? { saved } : {}) }) : type
  }

  private visit(expr: Expr, names: Names): Value {
    switch (expr.kind) {
      case "text": return { type: TEXT, isGiven: false }
      case "path": return this.path(expr, names)
      case "field": return this.field(expr, names)
      case "call": return this.call(expr, names)
      case "method": return this.method(expr, names)
      case "struct": return this.struct(expr, names)
      case "closure": return { type: { kind: "fn", params: [], ret: this.closure(expr, names, []).type }, isGiven: true }
      case "block": return this.block(expr, names)
      case "match": return this.match(expr, names)
      case "if": {
        const inner: Names = new Map(names)
        const condition = this.condition(expr.condition, inner)
        const then = this.guarded(condition.asks, () => this.visit(expr.then, inner))
        const otherwise = expr.otherwise ? this.guarded(condition.asksNot, () => this.visit(expr.otherwise!, names)) : { type: UNIT, isGiven: false }
        return { type: join([then.type, otherwise.type]), isGiven: (then.isGiven || then.type?.kind === "never") && (otherwise.isGiven || otherwise.type?.kind === "never") }
      }
      case "test": return this.condition(expr, new Map(names))
      case "loop": return this.loop(expr, names)
      case "tuple": {
        const items = expr.items.map(item => this.visit(item, names))
        return { type: { kind: "tuple", items: items.map(item => item.type ?? named("?")) }, isGiven: items.some(item => item.isGiven) }
      }
      case "array": {
        const items = expr.items.map(item => this.visit(item, names))
        return { type: many(join(items.map(item => item.type)) ?? { kind: "open" }), isGiven: items.some(item => item.isGiven) }
      }
      case "try": {
        const value = this.visit(expr.value, names)
        return { ...value, type: value.type?.kind === "maybe" ? value.type.of : value.type }
      }
      case "lend": return this.visit(expr.value, names)
      case "return": {
        const value = expr.value ? this.visit(expr.value, names) : { type: UNIT, isGiven: false }
        this.escape(value.type, expr.offset, this.frame.loops)
        this.frame.rets.push(value)
        if (!this.frame.isClosure && expr.value && this.one.signature.ret) this.arrive(this.one.signature.path + "()", this.one.signature.ret, value, expr.offset)
        return { type: { kind: "never" }, isGiven: false }
      }
      case "assign": return this.assign(expr, names)
      case "opaque": return this.opaque(expr, names)
    }
  }

  private guarded<T>(asked: Loop[] | undefined, run: () => T): T {
    const before = this.guards
    if (asked?.length) this.guards = [...before, ...asked]
    const result = run()
    this.guards = before
    return result
  }
  /** `let P = value && …`: what a condition binds holds in the rest of it and in the body. */
  private condition(expr: Expr, names: Names): Value {
    this.at = expr.offset
    if (expr.kind === "test") {
      const value = this.visit(expr.value, names)
      this.at = expr.offset
      this.bind(names, expr.pattern, value)
      return { type: BOOL, isGiven: value.isGiven }
    }
    return expr.kind === "opaque" && expr.parts.length > 1 ? this.operators(expr, names) : this.visit(expr, names)
  }
  private operators(expr: Expr & { kind: "opaque" }, names: Names): Value {
    const values = expr.parts.map(part => this.condition(part, names))
    const operators = expr.operators ?? expr.parts.slice(1).map(() => expr.text)
    if (!operators.some(operator => ["==", "!=", "<", ">", "<=", ">=", "&&", "||"].includes(operator))) {
      const isRange = expr.text.startsWith("..")
      return { type: isRange ? many(NUMBER) : values[0]!.type, isGiven: !isRange && values.some(value => value.isGiven) }
    }
    const asks: Loop[] = values.flatMap(value => value.asks ?? [])
    const asksNot: Loop[] = values.flatMap(value => value.asksNot ?? [])
    for (const [idx, operator] of operators.entries()) {
      if (operator !== "==" && operator !== "!=") continue
      const found = this.asked(values[idx]!, values[idx + 1]!)
      if (found) (operator === "==" ? asks : asksNot).push(found)
    }
    return { type: BOOL, isGiven: false, asks: operators.includes("||") ? [] : asks, asksNot: operators.includes("&&") ? [] : asksNot }
  }
  /** The round whose element `a == b` compares with something given: the two together name the one that is meant. */
  private asked(a: Value, b: Value): Loop | undefined {
    for (const [one, other] of [[a, b], [b, a]] as const) {
      const part = heldIn(one.type).find(held => held.each && (!held.each.isListed || this.watch.isIdentity(held)))
      if (!part || !other.isGiven || heldIn(other.type).some(held => held.each === part.each)) continue
      if (flagsOf(other.type).saved) part.each!.saved = true
      return part.each
    }
    return undefined
  }

  private path(expr: Expr & { kind: "path" }, names: Names): Value {
    const [first] = expr.segments
    const slot = expr.segments.length === 1 ? names.get(first!) : undefined
    if (slot) return slot
    if (expr.segments.length === 1 && (first === "true" || first === "false")) return { type: BOOL, isGiven: false }
    if (expr.segments.length === 1 && first === "None") return { type: maybe({ kind: "open" }), isGiven: false }
    const target = this.target(expr)
    if (target.signature) this.watch.uses(target.signature.name, target.signature.path, expr.offset)
    if (target.signature) return { type: { kind: "fn", params: target.signature.params.map(param => param.type), ret: target.signature.ret }, isGiven: true }
    if (target.fields) return { type: target.type, isGiven: false }
    const decl = this.all.declared(target.chain.join("::"))
    if (decl?.item.kind === "const" || decl?.item.kind === "static") {
      const type = this.all.callableAt(decl.path)?.signature.ret
      return { type, isGiven: false }
    }
    return { type: this.all.typeOf(target.chain), isGiven: false }
  }
  /** What a path in a value names: a function, or a variant or struct with its members. */
  private target(expr: Expr & { segments: string[] }): { chain: string[]; signature?: Signature; type?: Type; fields?: Map<string, Type>; slot: string } {
    const chain = this.chain(expr.offset, expr.segments)
    const last = chain.at(-1)!
    const isOwn = expr.segments[0] === "Self"
    const own = isOwn ? this.one.self : undefined
    const type = isOwn && expr.segments.length === 1 ? own : this.all.typeOf(chain)
    if (type?.kind === "named" && this.all.declared(type.path)?.item.kind === "struct") return { chain, type, fields: this.all.fieldsOf(type.path), slot: type.path }
    const parent = isOwn && expr.segments.length === 2 ? own : this.all.typeOf(chain.slice(0, -1))
    if (parent) {
      const fields = parent.kind === "named" ? this.all.variantOf(parent.path, last) : undefined
      if (fields && parent.kind === "named") return { chain, type: parent, fields, slot: parent.path + "::" + last }
      const signature = this.all.methodOf(parent, last)
      if (signature) return { chain: [...signature.path.split("::")], signature, type: parent, slot: signature.path }
    }
    return { chain, signature: this.all.signatureOf(chain), slot: chain.join("::") }
  }
  private field(expr: Expr & { kind: "field" }, names: Names): Value {
    const receiver = this.visit(expr.receiver, names)
    return { type: this.memberOf(receiver.type, expr.name), isGiven: receiver.isGiven }
  }
  private memberOf(type: Type | undefined, name: string): Type | undefined {
    const held = bare(type)
    const flags = flagsOf(type)
    if (held?.kind === "tuple") return held.items[Number(name)]
    if (held?.kind === "named" && this.all.declared(held.path)) {
      const own = this.all.fieldsOf(held.path, held.args).get(name)
      const target = own ? undefined : this.all.targetOf(held)
      if (!own) return target && this.memberOf(this.carry(flags, target), name)
      return this.carry(flags, this.watch.member(held.path, name, own))
    }
    const found = held && held.kind !== "open" ? undefined : this.all.memberByName(name)
    return found && this.carry(flags, this.watch.member(found.struct, name, found.type))
  }
  private struct(expr: Expr & { kind: "struct" }, names: Names): Value {
    const { type, fields, slot } = this.target(expr)
    if (type?.kind === "named") this.watch.built(slot, expr.offset)
    let isGiven = false
    for (const { name, value } of expr.fields) {
      const declared = fields?.get(name)
      const got = this.argument(value, names, declared)
      isGiven ||= got.isGiven
      if (declared) this.arrive(slot + "." + name, declared, got, value.offset)
    }
    const base = expr.base && this.visit(expr.base, names)
    return { type: type ?? base?.type, isGiven: isGiven || !!base?.isGiven }
  }

  /** A closure called with `params`. */
  private closure(expr: Expr & { kind: "closure" }, names: Names, params: Array<Type | undefined>, loops: Loop[] = []): Value {
    const outer = this.frame
    this.frame = { rets: [], loops, isClosure: true }
    const inner: Names = new Map(names)
    this.depth += 1
    this.at = expr.offset
    for (const [idx, param] of expr.params.entries()) {
      const written = expr.types?.[idx]
      const type = written ? this.all.typeAt({ node: this.one.node, self: this.one.self, generics: new Map() }, ...written) : undefined
      const given = params[idx]
      this.bind(inner, param, { type: given && (!type || !isOpen(given)) ? given : type, isGiven: true })
    }
    const body = this.visit(expr.body, inner)
    const values = [body, ...this.frame.rets]
    this.depth -= 1
    this.frame = outer
    const kept = values.filter(value => value.type?.kind !== "never")
    return { type: join(values.map(value => value.type)), isGiven: kept.every(value => value.isGiven), asks: kept.length === 1 ? kept[0]!.asks : [], asksNot: kept.length === 1 ? kept[0]!.asksNot : [] }
  }
  /** What a function handed over as `expr` answers to `params`. */
  private apply(expr: Expr | undefined, names: Names, params: Array<Type | undefined>, loops: Loop[] = []): Value {
    if (!expr) return { isGiven: false }
    if (expr.kind === "closure") return this.closure(expr, names, params, loops)
    if (expr.kind === "path" && !(expr.segments.length === 1 && names.has(expr.segments[0]!))) {
      return this.named(expr, params.map(type => ({ type, isGiven: true })), expr.offset)
    }
    const { type } = this.visit(expr, names)
    return { type: type?.kind === "fn" ? type.ret : undefined, isGiven: true }
  }
  /** An argument, read with the type it is declared with. */
  private argument(expr: Expr, names: Names, declared: Type | undefined): Value {
    if (expr.kind !== "closure") return this.visit(expr, names)
    const held = bare(declared)
    const params = held?.kind === "fn" ? held.params : []
    return { type: { kind: "fn", params, ret: this.closure(expr, names, params).type }, isGiven: true }
  }

  private call(expr: Expr & { kind: "call" }, names: Names): Value {
    const { callee } = expr
    if (callee.kind === "path" && !(callee.segments.length === 1 && names.has(callee.segments[0]!))) {
      const target = this.target(callee)
      const declared = target.signature ? [...(target.signature.hasSelf ? [undefined] : []), ...target.signature.params.map(param => param.type)] : [...(target.fields?.values() ?? [])]
      if (!target.signature && !target.fields && /(?:^|::)from_fn$/.test(target.chain.join("::"))) return { type: many(bare(this.apply(expr.args[0], names, []).type) ?? named("?")), isGiven: true }
      return this.named(callee, expr.args.map((arg, idx) => this.argument(arg, names, declared[idx])), expr.offset, expr.args, names)
    }
    const { type } = this.visit(callee, names)
    for (const arg of expr.args) this.visit(arg, names)
    return { type: type?.kind === "fn" ? type.ret : undefined, isGiven: true }
  }
  /** The function, variant or struct `path` called with `args`; `written` are they as they stand there. */
  private named(path: Expr & { kind: "path" }, args: Value[], offset: number, written: Expr[] = [], names: Names = new Map()): Value {
    const target = this.target(path)
    const at = (idx: number) => written[idx]?.offset ?? offset
    if (target.fields) {
      this.watch.built(target.slot, offset)
      for (const [idx, declared] of [...target.fields.values()].entries()) if (args[idx]) this.arrive(target.slot, declared, args[idx], at(idx))
      return { type: target.type, isGiven: args.some(arg => arg.isGiven) }
    }
    if (target.signature) {
      const { signature } = target
      this.watch.uses(signature.name, signature.path, path.offset)
      return signature.hasSelf ? this.invoke(signature, args[0], args.slice(1), idx => at(idx + 1)) : this.invoke(signature, undefined, args, at)
    }
    const chain = target.chain.join("::")
    const last = path.segments.at(-1)!
    if (path.segments.length > 1) this.watch.uses(last, undefined, path.offset)
    if (last === "Err") return { type: maybe({ kind: "open" }), isGiven: false }
    if (last === "Some" || last === "Ok") return { ...args[0]!, type: args[0]?.type && maybe(args[0].type) }
    if (/(?:^|::)Default::default$|::default$/.test(chain)) return { type: this.all.typeOf(target.chain.slice(0, -1)) ?? { kind: "open" }, isGiven: false }
    if (PASSES.test(chain) || PASSES.test(path.segments.join("::"))) return args[0] ?? { isGiven: false }
    if (/(?:^|::)(?:Vec|VecDeque|HashSet|BTreeSet)::(?:new|with_capacity|default)$/.test(chain)) return { type: many({ kind: "open" }), isGiven: false }
    if (/(?:^|::)(?:HashMap|BTreeMap)::(?:new|with_capacity|default)$/.test(chain)) return { type: { kind: "map", key: { kind: "open" }, of: { kind: "open" } }, isGiven: false }
    if (/(?:^|::)(?:iter::)?empty$/.test(chain)) return { type: many({ kind: "open" }), isGiven: false }
    if (/(?:^|::)iter::once$/.test(chain) && args[0]?.type) return { ...args[0], type: many(args[0].type) }
    // `Iterator::next(&mut rows)`, `<[Row]>::first(&rows)`: a method called by its path.
    if (args[0]?.type && path.segments.length > 1) {
      const receiver = args[0]
      if (receiver.type?.kind === "many" || receiver.type?.kind === "maybe" || receiver.type?.kind === "map") return this.on(last, receiver, written.slice(1), names, offset, args.slice(1))
    }
    if (/(?:^|::)(?:String|str)::/.test(chain)) return { type: this.carry(flagsOf(args[0]?.type), TEXT), isGiven: args.some(arg => arg.isGiven) }
    return { isGiven: args.length > 0 && args.some(arg => arg.isGiven) && !args.some(arg => arg.type?.kind === "many") }
  }
  /** A function of the workspace called with these values. */
  private invoke(signature: Signature, receiver: Value | undefined, args: Value[], at: (idx: number) => number): Value {
    const types = new Map<string, Type>()
    for (const [idx, param] of signature.params.entries()) {
      const arg = args[idx]
      if (!arg) continue
      this.unify(param.type, arg.type, types)
      this.arrive(signature.path + "." + (param.pattern.kind === "bind" ? param.pattern.name : idx), param.type, arg, at(idx))
      const place = signature.path + "#" + idx
      if (!this.watch.places.has(place)) continue
      if (arg.param) this.watch.places.add(arg.param)
      else if (!arg.isGiven) this.watch.taken(at(idx), "one by the place it hands to " + signature.name)
    }
    const values = [receiver, ...args].filter(value => value !== undefined)
    const ret = signature.ret && this.fill(signature.ret, types)
    // A helper of no particular type that is given the list and gives back one of it.
    if (ret && signature.ret && isOpen(signature.ret) && ret.kind !== "many") {
      const list = args.find(arg => arg.type?.kind === "many" && this.isListed(arg.type.of) && !arg.type.asked)
      const isAsked = args.some(arg => arg !== list && arg.isGiven && heldIn(arg.type).some(held => held.kind === "named" && (SCALARS.test(held.path) || this.watch.isIdentity(held))))
      if (list && !isAsked && this.isListed(ret)) this.watch.taken(at(args.indexOf(list)), "one by a helper that is given the list")
    }
    const flags = flagsOf(receiver?.type)
    const saved = values.some(value => heldIn(value.type).some(held => held.saved)) || undefined
    const isGiven = values.some(value => value.isGiven) && !args.some(arg => arg.type?.kind === "many" && this.isListed(arg.type.of))
    return { type: ret && this.carry({ ...flags, saved }, ret), isGiven }
  }
  private unify(declared: Type, given: Type | undefined, types: Map<string, Type>): void {
    if (!given) return
    if (declared.kind === "open") {
      if (declared.name && !types.has(declared.name)) types.set(declared.name, given)
    } else if ((declared.kind === "maybe" || declared.kind === "many") && given.kind === declared.kind) this.unify(declared.of, given.of, types)
    else if (declared.kind === "fn" && given.kind === "fn" && declared.ret) this.unify(declared.ret, given.ret, types)
    else if (declared.kind === "tuple" && given.kind === "tuple") declared.items.forEach((item, idx) => this.unify(item, given.items[idx], types))
    else if (declared.kind === "named" && given.kind === "named") declared.args.forEach((arg, idx) => this.unify(arg, given.args[idx], types))
  }
  private fill(type: Type, types: Map<string, Type>): Type | undefined {
    if (type.kind === "open") return type.name ? types.get(type.name) ?? type : type
    if (type.kind === "maybe" || type.kind === "many") {
      const of = this.fill(type.of, types)
      return of && { ...type, of }
    }
    return type.kind === "tuple" ? { ...type, items: type.items.map(item => this.fill(item, types) ?? item) } : type
  }

  private method(expr: Expr & { kind: "method" }, names: Names): Value {
    const receiver = this.visit(expr.receiver, names)
    const result = this.on(expr.name, receiver, expr.args, names, expr.offset)
    // `list.push(x)` says what an empty list is for.
    if (["push", "push_back", "push_front", "insert", "extend"].includes(expr.name) && expr.receiver.kind === "path" && receiver.type && isOpen(receiver.type) && receiver.type.kind === "many") {
      const slot = names.get(expr.receiver.segments.join("::"))
      const last = result.type?.kind === "fn" ? result.type.ret : undefined
      if (slot && last) slot.type = many(last)
    }
    return result.type?.kind === "fn" && QUIET.has(expr.name) ? { type: UNIT, isGiven: false } : result
  }
  /** `receiver.name(args)`; `values` when the arguments were read already. */
  private on(name: string, receiver: Value, args: Expr[], names: Names, offset: number, values?: Value[]): Value {
    const { type } = receiver
    const held = bare(type)
    this.watch.uses(name, held && this.all.methodOf(held, name)?.path, offset)
    const read = (idx: number) => values?.[idx] ?? (args[idx] ? this.visit(args[idx]!, names) : undefined)
    const rest = () => args.map((arg, idx) => values?.[idx] ?? (arg.kind === "closure" ? this.argument(arg, names, undefined) : this.visit(arg, names)))
    if (type?.kind === "many") return this.onMany(name, receiver, type, args, names, offset, values)
    if (type?.kind === "map") return this.onMap(name, receiver, type, args, names, offset, values)
    if (type?.kind === "maybe") {
      const { of } = type
      const answer = (value: Value, wrapped: Type | undefined): Value => ({ type: wrapped, isGiven: receiver.isGiven && value.isGiven, asks: value.asks })
      switch (name) {
        case "map": {
          const value = this.apply(args[0], names, [of])
          return answer(value, value.type && maybe(value.type))
        }
        case "and_then": {
          const value = this.apply(args[0], names, [of])
          return answer(value, value.type?.kind === "maybe" || value.type === undefined ? value.type : maybe(value.type))
        }
        case "filter": case "inspect": {
          this.apply(args[0], names, [of])
          return receiver
        }
        case "is_some_and": case "is_ok_and": case "is_none_or": {
          const value = this.apply(args[0], names, [of])
          return { type: BOOL, isGiven: false, asks: name === "is_none_or" ? [] : value.asks }
        }
        case "map_or": case "map_or_else": {
          const other = name === "map_or" ? read(0)! : this.apply(args[0], names, [{ kind: "open" }])
          const value = this.apply(args[1], names, [of])
          return answer({ ...value, isGiven: value.isGiven && other.isGiven }, join([value.type, other.type]))
        }
        case "or": case "xor": {
          const other = read(0)!
          return { type: join([type, other.type]), isGiven: receiver.isGiven && other.isGiven }
        }
        case "or_else": {
          const other = this.apply(args[0], names, [{ kind: "open" }])
          return { type: join([type, other.type]), isGiven: receiver.isGiven && other.isGiven }
        }
        case "unwrap_or": case "get_or_insert": case "insert": {
          const other = read(0)!
          return { type: join([of, other.type]), isGiven: receiver.isGiven && other.isGiven }
        }
        case "unwrap_or_else": case "get_or_insert_with": {
          const other = this.apply(args[0], names, [{ kind: "open" }])
          return { type: join([of, other.type]), isGiven: receiver.isGiven && other.isGiven }
        }
        case "unwrap": case "expect": return { ...receiver, type: of }
        case "unwrap_or_default": return { type: of, isGiven: false }
        case "map_err": case "inspect_err": case "ok_or": case "ok_or_else": case "with_context": case "context":
          rest()
          return receiver
        case "zip": return { type: maybe({ kind: "tuple", items: [of, bare(read(0)?.type) ?? named("?")] }), isGiven: receiver.isGiven }
        case "flatten": case "transpose": return { ...receiver, type: of.kind === "maybe" ? of : type }
        case "iter": case "into_iter": return { ...receiver, type: many(of) }
        case "is_some": case "is_none": case "is_ok": case "is_err":
          return { type: BOOL, isGiven: false }
        case "and": return read(0)!
        case "err": return { type: maybe({ kind: "open" }), isGiven: false }
        case "take": case "replace": case "ok": case "cloned": case "copied": case "clone": case "as_ref": case "as_mut": case "as_deref": case "as_deref_mut": case "as_slice": case "to_owned": case "into": case "borrow":
          rest()
          return receiver
        case "eq": return { type: BOOL, isGiven: false, asks: [this.asked(receiver, read(0)!)].filter(loop => loop !== undefined) }
        case "take_if": case "contains": case "ne": case "cmp":
          rest()
          return { type: BOOL, isGiven: false }
      }
      // Something behind a lock that gives an option of itself: `cell.get().name()`.
      return this.on(name, { ...receiver, type: of }, args, names, offset, values)
    }
    if (type?.kind === "named" || type?.kind === "open") {
      const signature = this.all.methodOf(type, name)
      if (signature) return this.sent(signature, receiver, args, names, offset, values)
      const target = this.all.targetOf(type)
      if (target) return this.on(name, { ...receiver, type: this.carry(flagsOf(type), target) }, args, names, offset, values)
    }
    if (type?.kind === "named") {
      if (type.path === "bool" && (name === "then" || name === "then_some")) {
        const value = name === "then" ? this.guarded(receiver.asks, () => this.apply(args[0], names, [])) : this.guarded(receiver.asks, () => read(0)!)
        return { type: value.type && maybe(value.type), isGiven: value.isGiven, asks: receiver.asks }
      }
      if (name === "eq") return { type: BOOL, isGiven: false, asks: [this.asked(receiver, read(0)!)].filter(loop => loop !== undefined) }
      const { path } = type
      const others = rest()
      if (SAME.has(name)) return receiver
      if (name === "cmp" || name === "partial_cmp" || name === "ne") return { type: named("Ordering"), isGiven: false }
      if (SCALARS.test(path)) return /^(?:checked|saturating|wrapping|overflowing)_|^(?:min|max|clamp|rem_euclid|abs|pow)$/.test(name) ? { ...receiver, type } : { type: undefined, isGiven: receiver.isGiven }
      const isText = path === STRING || !this.all.declared(path) || /^(?:as_str|to_string|to_lowercase|to_uppercase)$/.test(name)
      return { type: isText ? this.carry(flagsOf(type), named(path === STRING || /str/.test(name) ? STRING : "?")) : undefined, isGiven: receiver.isGiven || others.some(value => value.isGiven) }
    }
    if (type?.kind === "tuple" || type?.kind === "never" || type?.kind === "fn") {
      rest()
      return SAME.has(name) ? receiver : { isGiven: receiver.isGiven }
    }
    const byName = this.all.resultByName(name, args.length)
    if (byName) return this.sent(byName, receiver, args, names, offset, values)
    rest()
    return { type: type?.kind === "open" && SAME.has(name) ? type : undefined, isGiven: receiver.isGiven }
  }
  private sent(signature: Signature, receiver: Value, args: Expr[], names: Names, offset: number, values?: Value[]): Value {
    const read = args.map((arg, idx) => values?.[idx] ?? this.argument(arg, names, signature.params[idx]?.type))
    return this.invoke(signature, receiver, read, idx => args[idx]?.offset ?? offset)
  }

  private onMany(name: string, receiver: Value, type: Type & { kind: "many" }, args: Expr[], names: Names, offset: number, values?: Value[]): Value {
    const loop: Loop = { depth: this.depth + 1, handed: 0, isListed: this.isListed(type.of) }
    const element = mark(type.of, { each: loop })
    const read = (idx: number) => values?.[idx] ?? (args[idx] ? this.visit(args[idx]!, names) : undefined)
    const isRound = (arg: Expr) => arg.kind === "closure" || (arg.kind === "path" && !(arg.segments.length === 1 && names.has(arg.segments[0]!)))
    /** Without the round it was an element of. */
    const kept = (one: Type | undefined): Type | undefined => {
      if (!one) return undefined
      const { each: _, ...rest } = one
      const left = (one.each === loop ? rest : one) as Type
      if (left.kind === "maybe" || left.kind === "many") return { ...left, of: kept(left.of)! }
      return left.kind === "tuple" ? { ...left, items: left.items.map(item => kept(item)!) } : left
    }
    const round = (arg: Expr | undefined, params: Array<Type | undefined> = [element]) => this.apply(arg, names, params, [loop])
    const listed = (of: Type | undefined): Type => {
      const one = kept(of) ?? named("?")
      if (!this.isListed(type.of)) return many(one)
      this.watch.derived(one)
      return many(mark(one, { listed: true }))
    }
    if (name === "map" || name === "filter_map" || name === "flat_map" || name === "map_while" || name === "flatten") {
      const value = name === "flatten" ? { type: type.of, isGiven: true, asks: undefined } : round(args[0])
      const of = name === "map" ? value.type : value.type?.kind === "maybe" || value.type?.kind === "many" ? value.type.of : value.type
      const asked = type.asked || value.asks?.includes(loop)
      return { ...receiver, type: { ...listed(of), ...(asked ? { asked } : {}) } }
    }
    if (name === "enumerate") return { ...receiver, type: { ...type, of: { kind: "tuple", items: [NUMBER, type.of] } } }
    if (name === "zip") {
      const other = read(0)?.type
      return { ...receiver, type: { ...type, of: { kind: "tuple", items: [type.of, other?.kind === "many" ? other.of : named("?")] } } }
    }
    if (["chunks", "windows", "chunks_exact", "chunk_by", "split"].includes(name)) return { ...receiver, type: many(type) }
    if (name === "partition") {
      round(args[0])
      return { type: { kind: "tuple", items: [type, type] }, isGiven: receiver.isGiven }
    }
    if (name === "unzip" && type.of.kind === "tuple") return { type: { kind: "tuple", items: type.of.items.map(many) }, isGiven: receiver.isGiven }
    if (PLACES.has(name)) {
      const asks = args.map(arg => (isRound(arg) ? round(arg) : read(args.indexOf(arg))!)).some(value => value.asks?.includes(loop))
      return { type: maybe(NUMBER), isGiven: asks || !!type.asked }
    }
    const isOne = (arg: Expr | undefined) => arg?.kind === "opaque" && /^1(?:usize)?$/.test(arg.digits ?? "")
    if ((name === "take" || name === "truncate") && isOne(args[0])) return this.take(name, receiver, type, [], type.of, offset)
    if (KEEPS.has(name) || name === "take") {
      let { asked } = type
      const others: Array<Type | undefined> = []
      for (const [idx, arg] of args.entries()) {
        if (isRound(arg)) asked = round(arg).asks?.includes(loop) || asked
        else others.push(read(idx)?.type)
      }
      const other = name === "chain" ? others[0] : undefined
      const of = isOpen(type.of) && other?.kind === "many" ? other.of : type.of
      return { ...receiver, type: { ...type, of: loop.saved ? mark(of, { saved: true }) : of, ...(asked ? { asked } : {}) } }
    }
    if (QUIET.has(name)) {
      const got = args.map((arg, idx) => (isRound(arg) ? round(arg, [element, element]) : read(idx)!))
      const last = got.at(-1)?.type
      const said = name === "extend" && last?.kind === "many" ? last.of : last
      // Told to `method` as what an empty list is for.
      if (said) return { type: { kind: "fn", params: [], ret: this.unlooped(said) }, isGiven: false }
      return { type: name === "len" || name === "count" ? NUMBER : BOOL, isGiven: false }
    }
    if (name === "fold" || name === "try_fold") {
      const start = read(0)
      const value = round(args[1], [start?.type, element])
      const result = join([start?.type && kept(start.type), kept(value.type)])
      return !result || this.isListed(result) ? this.take(name, receiver, type, [], result ?? type.of, offset) : { type: result, isGiven: false }
    }
    // A part of the list is a list.
    if (args.length === 1 && args[0]!.kind === "opaque" && args[0]!.text.startsWith("..")) return receiver
    const answers = args.map((arg, idx) => (isRound(arg) ? round(arg, name === "reduce" ? [element, element] : [element]) : read(idx)!))
    const found = name === "find_map" ? bare(answers[0]?.type) : type.of
    const asked = answers.some((value, idx) => isRound(args[idx]!) && value.asks?.includes(loop))
    const others = answers.filter((_, idx) => !isRound(args[idx]!))
    const result = this.take(name, receiver, asked ? { ...type, asked } : type, others, kept(found), offset)
    return loop.saved && result.type ? { ...result, type: mark(result.type, { saved: true }) } : result
  }
  private unlooped(type: Type): Type {
    const { each: _, ...rest } = type
    const one = rest as Type
    if (one.kind === "maybe" || one.kind === "many") return { ...one, of: this.unlooped(one.of) }
    return one.kind === "tuple" ? { ...one, items: one.items.map(item => this.unlooped(item)) } : one
  }
  /** One out of a list: fine when it was asked for, or by a place somebody gave. */
  private take(name: string, receiver: Value, type: Type & { kind: "many" }, places: Value[], found: Type | undefined, offset: number): Value {
    const place = places.find(value => value.isGiven)
    if (place?.param && this.isListed(type.of)) this.watch.places.add(place.param)
    const each = places.flatMap(value => heldIn(value.type)).find(held => held.each)?.each
    const of = found && each ? mark(found, { each }) : found
    if (each && this.isListed(type.of)) each.isListed = true
    if (!type.asked && !place && (this.isListed(type.of) || (found && found.kind !== "tuple" && this.isListed(found)))) this.watch.taken(offset, "one by " + name)
    return { type: of && maybe(of), isGiven: !!type.asked || (!!place && receiver.isGiven) }
  }
  private onMap(name: string, receiver: Value, type: Type & { kind: "map" }, args: Expr[], names: Names, offset: number, values?: Value[]): Value {
    const pairs = many({ kind: "tuple", items: [type.key, type.of] })
    if (name === "keys" || name === "into_keys") return { ...receiver, type: many(type.key) }
    if (name === "values" || name === "values_mut" || name === "into_values") return { ...receiver, type: many(type.of) }
    if (["get", "get_mut", "remove", "entry", "get_key_value"].includes(name)) {
      const key = values?.[0] ?? this.visit(args[0]!, names)
      const text = args[0]?.kind === "text"
      if (text && this.isListed(type.of)) this.watch.taken(offset, "one by a name written here")
      return { type: maybe(type.of), isGiven: receiver.isGiven && key.isGiven }
    }
    if (["insert", "contains_key", "len", "is_empty", "clear", "extend"].includes(name)) {
      for (const [idx, arg] of args.entries()) values?.[idx] ?? this.visit(arg, names)
      return { type: name === "insert" ? maybe(type.of) : name === "len" ? NUMBER : BOOL, isGiven: false }
    }
    if (name === "retain") {
      this.apply(args[0], names, [type.key, type.of])
      return { type: UNIT, isGiven: false }
    }
    if (["clone", "as_ref", "as_mut", "to_owned", "borrow", "lock", "unwrap", "unwrap_or_else", "expect", "read", "write"].includes(name)) {
      for (const arg of args) if (arg.kind === "closure") this.closure(arg, names, [])
      return receiver
    }
    return this.onMany(name, { ...receiver, type: pairs }, pairs as Type & { kind: "many" }, args, names, offset, values)
  }

  private block(expr: Expr & { kind: "block" }, names: Names): Value {
    const inner: Names = new Map(names)
    const before = this.guards
    const active = [...this.frame.loops]
    const handed = active.map(loop => loop.handed)
    /** What was given away in a round that ends here was the one that counts. */
    const leaves = (value: Expr) => {
      if (value.kind !== "return" && !(value.kind === "opaque" && value.text === "break")) return
      if (active.some((loop, idx) => loop.isListed && loop.handed > handed[idx]! && !this.guards.includes(loop))) this.watch.taken(value.offset, "the first that fits, by leaving the loop")
    }
    for (const step of expr.statements) {
      if (step.kind === "use") continue
      if (step.kind === "expr") {
        const value = this.visit(step.value, inner)
        leaves(step.value)
        // `if row.key != wanted { continue; }`: what follows runs for the wanted one.
        if (step.value.kind === "if" && !step.value.otherwise) {
          const then = this.lastStep(step.value.then)
          if (then && (then.kind === "return" || (then.kind === "opaque" && /^(?:break|continue)$/.test(then.text)))) {
            const { asksNot } = this.quietly(() => this.condition((step.value as Expr & { kind: "if" }).condition, new Map(inner)))
            this.guards = [...this.guards, ...(asksNot ?? [])]
          }
        }
        if (value.type?.kind === "never") return this.closeBlock(before, value)
        continue
      }
      this.at = step.value?.offset ?? expr.offset
      const written = step.type && this.all.typeAt({ node: this.one.node, self: this.one.self, generics: new Map() }, ...step.type)
      const value: Value = step.value ? this.argument(step.value, inner, written) : { type: written ?? { kind: "open" }, isGiven: false }
      if (step.otherwise) this.visit(step.otherwise, inner)
      this.at = step.value?.offset ?? expr.offset
      const type = value.type && !(isOpen(value.type) && written) ? value.type : written && this.carry(flagsOf(value.type), written)
      this.bind(inner, step.pattern, { ...value, type })
      if (!step.value && step.pattern.kind === "bind") inner.get(step.pattern.name)!.isSet = false
    }
    if (!expr.tail) return this.closeBlock(before, { type: UNIT, isGiven: false })
    const value = this.visit(expr.tail, inner)
    leaves(expr.tail)
    return this.closeBlock(before, value)
  }
  private closeBlock(before: Loop[], value: Value) {
    this.guards = before
    return value
  }
  private lastStep(expr: Expr): Expr | undefined {
    if (expr.kind !== "block") return expr
    const last = expr.statements.at(-1)
    return expr.tail ?? (last?.kind === "expr" ? last.value : undefined)
  }
  /** Reads something a second time without telling the rule again. */
  private quietly<T>(run: () => T): T {
    const { watch } = this
    this.watch = { ...watch, taken() {}, arrives() {}, built() {}, derived() {}, uses() {}, unread() {} }
    const result = run()
    this.watch = watch
    return result
  }
  private match(expr: Expr & { kind: "match" }, names: Names): Value {
    const value = this.visit(expr.scrutinee, names)
    const found: Value[] = []
    for (const arm of expr.arms) {
      const inner: Names = new Map(names)
      this.at = arm.body.offset
      this.bind(inner, arm.pattern, value)
      const guard = arm.guard && this.condition(arm.guard, inner)
      found.push(this.guarded(guard?.asks, () => this.visit(arm.body, inner)))
    }
    const kept = found.filter(one => one.type?.kind !== "never")
    return { type: join(found.map(one => one.type)), isGiven: kept.length > 0 && kept.every(one => one.isGiven) }
  }
  private loop(expr: Expr & { kind: "loop" }, names: Names): Value {
    const inner: Names = new Map(names)
    this.depth += 1
    const loop: Loop = { depth: this.depth, handed: 0, isListed: false }
    const [over] = expr.parts
    const rets = this.frame.rets.length
    if (expr.pattern && over) {
      const list = this.visit(over, names)
      const held = list.type?.kind === "map" ? ({ kind: "tuple", items: [list.type.key, list.type.of] } as Type) : list.type?.kind === "many" || list.type?.kind === "maybe" ? list.type.of : undefined
      loop.isListed = !!held && this.isListed(held)
      this.at = over.offset
      this.bind(inner, expr.pattern, { type: held && mark(held, { each: loop }), isGiven: true })
      if (list.type?.kind === "many" && list.type.asked) this.guards = [...this.guards, loop]
    } else if (over?.kind === "test" && over.value.kind === "method" && ["next", "next_back", "pop", "pop_front", "pop_back"].includes(over.value.name)) {
      // `while let Some(row) = rows.next()` goes through all of them, as a `for` does.
      const list = this.visit(over.value.receiver, names)
      this.at = over.offset
      loop.isListed = list.type?.kind === "many" && this.isListed(list.type.of)
      const held = list.type?.kind === "many" ? maybe(mark(list.type.of, { each: loop })) : undefined
      this.bind(inner, over.pattern, { type: held, isGiven: true })
    } else if (over) this.condition(over, inner)
    const guards = this.guards
    this.frame.loops.push(loop)
    this.visit(expr.body, inner)
    this.frame.loops.pop()
    this.guards = guards.filter(one => one !== loop)
    this.depth -= 1
    const broke = this.breaks.splice(0)
    return { type: broke.length ? join(broke.map(value => value.type)) : expr.parts.length ? UNIT : this.frame.rets.length > rets ? { kind: "never" } : UNIT, isGiven: broke.every(value => value.isGiven) && broke.length > 0 }
  }
  private breaks: Value[] = []

  private assign(expr: Expr & { kind: "assign" }, names: Names): Value {
    const value = this.visit(expr.value, names)
    let root = expr.target
    while (root.kind === "field") root = root.receiver
    const slot = root.kind === "path" && root.segments.length === 1 ? names.get(root.segments[0]!) : undefined
    this.escape(value.type, expr.offset, this.frame.loops.filter(loop => loop.depth > (slot?.depth ?? 0)))
    // A closure a list calls for each: what it sets outside of itself stays.
    if (expr.target.kind === "path" && slot) {
      if (!slot.isSet || !slot.type || isOpen(slot.type)) slot.type = value.type ?? slot.type
      else if (flagsOf(value.type).saved) slot.type = mark(slot.type, { saved: true })
      slot.isGiven = slot.isSet ? slot.isGiven && value.isGiven : value.isGiven
      slot.isSet = true
    } else if (expr.target.kind === "field") {
      const receiver = this.visit(expr.target.receiver, names)
      const held = bare(receiver.type)
      const declared = held?.kind === "named" ? this.all.fieldsOf(held.path, held.args).get(expr.target.name) : undefined
      if (held?.kind === "named") {
        this.watch.built(held.path + "." + expr.target.name, expr.offset)
        if (declared) this.arrive(held.path + "." + expr.target.name, declared, value, expr.value.offset)
      }
    } else this.visit(expr.target, names)
    return { type: UNIT, isGiven: false }
  }

  private opaque(expr: Expr & { kind: "opaque" }, names: Names): Value {
    if (expr.text === "number") return { type: NUMBER, isGiven: false }
    if (expr.text === "[]") {
      const [list, place] = expr.parts
      const receiver = this.visit(list!, names)
      if (!place || (place.kind === "opaque" && place.text.startsWith(".."))) return receiver
      const { type } = receiver
      if (type?.kind === "map") return { ...this.onMap("get", receiver, type, [place], names, expr.offset), type: type.of }
      const at = this.visit(place, names)
      if (type?.kind !== "many") return { isGiven: at.isGiven }
      const value = this.take("its place", receiver, type, [at], type.of, expr.offset)
      return { ...value, type: value.type?.kind === "maybe" ? value.type.of : value.type }
    }
    if (expr.text === "break") {
      const value = expr.parts[0] && this.visit(expr.parts[0], names)
      if (value) {
        this.escape(value.type, expr.offset, this.frame.loops)
        this.breaks.push(value)
      }
      return { type: { kind: "never" }, isGiven: false }
    }
    if (expr.text === "continue") return { type: { kind: "never" }, isGiven: false }
    if (expr.inside) return this.macro(expr, expr.inside, names)
    if (expr.parts.length === 1 && expr.text === "!") {
      const value = this.visit(expr.parts[0]!, names)
      return { ...value, asks: value.asksNot, asksNot: value.asks }
    }
    if (expr.parts.length > 1) return this.operators(expr, new Map(names))
    const value = expr.parts[0] && this.visit(expr.parts[0], names)
    return { type: expr.text.startsWith("..") ? many(NUMBER) : value?.type, isGiven: !!value?.isGiven }
  }
  private macro(expr: Expr & { kind: "opaque" }, inside: [number, number], names: Names): Value {
    const { tokens } = this.one.node
    const isOwn = this.macros.has(expr.text.slice(0, -1).split("::").at(-1)!)
    let args: Expr[] | undefined
    try {
      args = readArguments(tokens, inside)
    } catch { /* Read below as it stands. */ }
    const values = args?.map(arg => this.visit(arg, names))
    // What a macro of the workspace does with a list is not to be seen from here.
    const list = isOwn && values?.findIndex(value => value.type?.kind === "many" && this.isListed(value.type.of))
    if (typeof list === "number" && list >= 0) this.watch.taken(args![list]!.offset, "one by the macro " + expr.text)
    if (!args) this.watch.unread(expr.offset, "the macro " + expr.text, tokens.slice(...inside))
    if (DIVERGES.test(expr.text)) return { type: { kind: "never" }, isGiven: false }
    if (expr.text === "vec!") return { type: many(join(values?.map(value => value.type) ?? [undefined]) ?? { kind: "open" }), isGiven: !!values?.some(value => value.isGiven) }
    return { type: /^(?:format|concat|stringify|env)!$/.test(expr.text) ? TEXT : undefined, isGiven: !!values?.some(value => value.isGiven) }
  }
  macros = new Set<string>()
}
