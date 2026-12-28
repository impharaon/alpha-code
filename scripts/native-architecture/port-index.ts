// Lazy workspace type, impl, macro and storage-layout index shared by `port-analysis.ts`.
// Reuses the production `ModuleNode`s already loaded by `WorkspaceModel` so mutated test trees avoid re-lexing.
import { findMatchingClose, lexRust, type RustToken, stripCfgTestTokens } from "./rules"
import { type Expr, type Pattern, readBody, RustReader } from "./rust-expr"
import {
  implHeader,
  lineOf,
  type ModuleNode,
  parseItems,
  type PathResolver,
  pathResolver,
  type RustItem,
  walkModules,
} from "./rust-items"
import type { PackageModel, WorkspaceModel } from "./impact"

export type Location = { file: string; line: number }

export type SimpleType =
  | { kind: "named"; path: string; args: SimpleType[] }
  | { kind: "maybe"; of: SimpleType }
  | { kind: "many"; of: SimpleType }
  | { kind: "map"; key: SimpleType; of: SimpleType }
  | { kind: "tuple"; items: SimpleType[] }
  /** `isRead`: a closure written in this very function, whose body is read where it is written. */
  | { kind: "fn"; params: SimpleType[]; ret?: SimpleType; dynamic?: boolean; isRead?: boolean }
  | { kind: "open"; name?: string; bound?: SimpleType }
  | { kind: "never" }

export type DeclInfo = { path: string; package: string; ident: string; node: ModuleNode; item: RustItem }
export type ParamDecl = { pattern: Pattern; type: SimpleType }
export type MethodSig = {
  path: string
  name: string
  hasSelf: boolean
  params: ParamDecl[]
  ret?: SimpleType
  generics: Map<string, SimpleType>
}

export type CallableDecl = {
  path: string
  name: string
  package: string
  ident: string
  node: ModuleNode
  item: RustItem
  selfType?: SimpleType
  implRecord?: ImplRecord
  sig?: MethodSig
  bodyLoaded?: boolean
  body?: Expr
  unread?: string
}

export type ImplRecord = {
  package: string
  layer?: string
  ident: string
  node: ModuleNode
  item: RustItem
  at: Location
  traitPath?: string
  traitCrate?: string
  traitName?: string
  typePath: string
  typeName: string
  selfTypeArgs: SimpleType[]
  methods: Map<string, CallableDecl>
}

export type LayoutTarget = { layoutKey?: string; subPath?: string }

export type WorkspaceFileWriter = {
  package: string
  type: string
  method: string
  storageKind: "file" | "sqlite"
  layoutKey?: string
  path?: string
  at: Location
}

export type LayoutMeta = {
  variant: string
  archKey: string
  relativePath: string
  layoutKind?: string
  writer?: string
  owner?: string
}

export type PortWorkspaceIndex = {
  model: WorkspaceModel
  pkgByIdent: Map<string, PackageModel>
  pkgByFile: (file: string) => PackageModel | undefined
  rootsByIdent: Map<string, ModuleNode[]>
  resolve: PathResolver
  decls: Map<string, DeclInfo>
  callables: CallableDecl[]
  callableByPath: Map<string, CallableDecl>
  impls: ImplRecord[]
  traitImplsByTrait: Map<string, ImplRecord[]>
  traitImplsByType: Map<string, ImplRecord[]>
  methodsByType: Map<string, Map<string, CallableDecl[]>>
  derefTargets: Map<string, SimpleType>
  structGenericNames: Map<string, string[]>
  fieldsCache: Map<string, Map<string, SimpleType>>
  macros: Map<string, Array<{ package: string; file: string; line: number; tokens: RustToken[] }>>
  constStrings: Map<string, string>
  layoutByVariant: Map<string, LayoutMeta>
  policyDocToVariant: Map<string, string>
  structPathsCache: Map<string, Map<string, LayoutTarget[]>>
  fileWritersCache?: WorkspaceFileWriter[]
}

export const UNIT: SimpleType = { kind: "tuple", items: [] }
export const SCALARS = /^(?:bool|char|str|[iuf](?:8|16|32|64|128)|[iu]size)$/
const WRAPPERS = new Set([
  "Arc", "Rc", "Box", "Cow", "Mutex", "RwLock", "RefCell", "Cell",
  "OnceLock", "OnceCell", "LazyLock", "LazyCell", "MutexGuard", "RwLockReadGuard",
  "RwLockWriteGuard", "Ref", "RefMut", "Pin", "Weak", "Wired", "Own",
])
const LISTS = new Set([
  "Vec", "VecDeque", "LinkedList", "HashSet", "BTreeSet", "BinaryHeap",
  "Iterator", "IntoIterator", "Iter", "IterMut", "Drain",
])
const MAPS = new Set(["HashMap", "BTreeMap"])
const FN_TRAITS = new Set(["Fn", "FnMut", "FnOnce"])

export const STD_NON_PORT_TYPES = new Set([
  "File", "OpenOptions", "Connection", "Command", "Builder", "TcpStream", "TcpListener", "UdpSocket",
  "Path", "PathBuf", "String", "str", "Vec", "HashMap", "BTreeMap", "HashSet", "BTreeSet",
  "Option", "Result", "Mutex", "RwLock", "OnceLock", "Instant", "Duration", "Value", "Map",
  "OsString", "OsStr", "Metadata", "DirEntry", "ReadDir", "Formatter", "Error", "ErrorKind",
  "bool", "char", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64",
])

const STD_BUILDER_METHODS = new Set([
  "read", "write", "append", "truncate", "create", "create_new", "mode", "custom_flags", "access_mode",
  "args", "arg", "stdin", "stdout", "stderr", "current_dir", "env", "env_clear", "envs", "name",
])

const indexCache = new WeakMap<WorkspaceModel, PortWorkspaceIndex>()

export const shortName = (path: string) => path.split("::").at(-1) ?? path
export const crateIdentOf = (path: string) => path.split("::")[0] ?? ""
export const camelOf = (pascal: string) => (pascal ? pascal[0]!.toLowerCase() + pascal.slice(1) : pascal)
export const locateOffset = (model: WorkspaceModel, file: string, offset: number): Location => ({
  file,
  line: lineOf(model.files.get(file) ?? "", offset),
})
export const bareType = (type: SimpleType | undefined): SimpleType | undefined =>
  type?.kind === "maybe" ? bareType(type.of) : type

export function substituteType(type: SimpleType, map: Map<string, SimpleType>): SimpleType {
  if (!map.size) return type
  if (type.kind === "open") {
    if (type.name && map.has(type.name)) return map.get(type.name)!
    return type.bound ? { ...type, bound: substituteType(type.bound, map) } : type
  }
  if (type.kind === "named") return type.args.length ? { ...type, args: type.args.map(a => substituteType(a, map)) } : type
  if (type.kind === "maybe" || type.kind === "many") return { ...type, of: substituteType(type.of, map) }
  if (type.kind === "map") return { ...type, key: substituteType(type.key, map), of: substituteType(type.of, map) }
  if (type.kind === "tuple") return { ...type, items: type.items.map(i => substituteType(i, map)) }
  if (type.kind === "fn") {
    return { ...type, params: type.params.map(p => substituteType(p, map)), ret: type.ret ? substituteType(type.ret, map) : undefined }
  }
  return type
}

function unifyGenericArgs(declared: SimpleType, given: SimpleType | undefined, out: Map<string, SimpleType>): void {
  if (!given) return
  if (declared.kind === "open") {
    if (declared.name && !out.has(declared.name)) out.set(declared.name, given)
    return
  }
  if ((declared.kind === "maybe" || declared.kind === "many") && given.kind === declared.kind) {
    unifyGenericArgs(declared.of, given.of, out)
  } else if (declared.kind === "named" && given.kind === "named") {
    declared.args.forEach((arg, idx) => unifyGenericArgs(arg, given.args[idx], out))
  } else if (declared.kind === "tuple" && given.kind === "tuple") {
    declared.items.forEach((item, idx) => unifyGenericArgs(item, given.items[idx], out))
  }
}

export function isFnLike(type: SimpleType | undefined): boolean {
  const b = bareType(type)
  if (!b) return false
  if (b.kind === "fn") return true
  if (b.kind === "open" && b.bound) return isFnLike(b.bound)
  return b.kind === "named" && FN_TRAITS.has(shortName(b.path))
}

export function isDynamicFn(type: SimpleType | undefined): boolean {
  const b = bareType(type)
  if (!b) return false
  if (b.kind === "fn") return !!b.dynamic
  return b.kind === "named" && FN_TRAITS.has(shortName(b.path))
}

export function typeMentionsPath(type: SimpleType | undefined, targetPaths: Set<string>): boolean {
  if (!type) return false
  if (type.kind === "named") return targetPaths.has(type.path) || type.args.some(arg => typeMentionsPath(arg, targetPaths))
  if (type.kind === "maybe" || type.kind === "many") return typeMentionsPath(type.of, targetPaths)
  if (type.kind === "map") return typeMentionsPath(type.key, targetPaths) || typeMentionsPath(type.of, targetPaths)
  if (type.kind === "tuple") return type.items.some(item => typeMentionsPath(item, targetPaths))
  if (type.kind === "fn") return type.params.some(p => typeMentionsPath(p, targetPaths)) || typeMentionsPath(type.ret, targetPaths)
  if (type.kind === "open") return typeMentionsPath(type.bound, targetPaths)
  return false
}

function closingAngle(tokens: RustToken[], open: number) {
  let depth = 0
  for (let at = open; at < tokens.length; at += 1) {
    if (tokens[at]!.value === "<") depth += 1
    if (tokens[at]!.value === ">" && tokens[at - 1]?.value !== "-" && (depth -= 1) === 0) return at
  }
  return open
}

function genericParamNames(node: ModuleNode, item: RustItem): string[] {
  const { tokens } = node
  const open = item.kind === "impl" ? item.head + 1 : item.head + 2
  if (tokens[open]?.value !== "<") return []
  const close = closingAngle(tokens, open)
  const names: string[] = []
  let start = open + 1
  for (let at = open + 1, depth = 0; at <= close; at += 1) {
    const { value } = tokens[at]!
    if (at === close || (depth === 0 && value === ",")) {
      const tok = tokens[start]
      if (tok?.kind === "ident" && tok.value !== "const") names.push(tok.value)
      start = at + 1
    }
    if (["<", "(", "["].includes(value)) depth += 1
    if ([")", "]"].includes(value) || (value === ">" && tokens[at - 1]?.value !== "-")) depth -= 1
  }
  return names
}

export function resolveInNode(index: PortWorkspaceIndex, node: ModuleNode, offset: number, segments: string[], selfPath?: string): string {
  if (!segments.length) return ""
  if (segments[0] === "Self" && selfPath) return [selfPath, ...segments.slice(1)].join("::")
  const resolved = index.resolve(node.file, offset, segments)
  if (resolved) return resolved.join("::")
  const ident = index.pkgByFile(node.file)?.ident
  if (ident) {
    const localPath = [ident, ...node.path, ...segments].join("::")
    if (index.decls.has(localPath) || index.decls.has(localPath.split("::").slice(0, -1).join("::"))) return localPath
    const cratePath = [ident, ...segments].join("::")
    if (index.decls.has(cratePath)) return cratePath
  }
  return segments.join("::")
}

export function resolveAlias(index: PortWorkspaceIndex, path: string, depth = 0): string {
  if (depth > 6) return path
  const decl = index.decls.get(path)
  if (!decl || decl.item.kind !== "type") return path
  const { tokens } = decl.node
  const eq = tokens.findIndex((tok, idx) => idx > decl.item.head && idx < decl.item.end && tok.value === "=")
  if (eq < 0) return path
  const parsed = parseTypeRange(index, decl.node, eq + 1, decl.item.end, undefined, new Map(), depth + 1)
  return parsed.kind === "named" ? parsed.path : path
}

function parseGenerics(index: PortWorkspaceIndex, node: ModuleNode, item: RustItem, selfPath?: string): Map<string, SimpleType> {
  const { tokens } = node
  const found = new Map<string, SimpleType>()
  const open = item.kind === "impl" ? item.head + 1 : item.head + 2
  if (tokens[open]?.value !== "<") return found
  const close = closingAngle(tokens, open)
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
    if ([")", "]"].includes(value) || (value === ">" && tokens[at - 1]?.value !== "-")) depth -= 1
  }
  const stop = item.body?.[0] ?? item.end
  let where = close + 1
  while (where < stop && tokens[where]!.value !== "where") where += 1
  for (let at = where + 1; at < stop; at += 1) {
    const name = tokens[at]!.value
    const known = bounds.find(bound => bound[0] === name)
    if (!known || tokens[at + 1]?.value !== ":" || ![",", "where"].includes(tokens[at - 1]?.value ?? "")) continue
    let to = at + 2
    for (let depth = 0; to < stop && (depth > 0 || tokens[to]!.value !== ","); to += 1) {
      if (["<", "(", "["].includes(tokens[to]!.value)) depth += 1
      if ([")", "]"].includes(tokens[to]!.value) || (tokens[to]!.value === ">" && tokens[to - 1]?.value !== "-")) depth -= 1
    }
    if (known[1] === known[2]) known.splice(1, 2, at + 2, to)
  }
  for (const [name] of bounds) found.set(name, { kind: "open", name })
  for (const [name, from, to] of bounds) {
    if (from < to) {
      const bound = parseTypeRange(index, node, from, to, selfPath, found)
      found.set(name, bound.kind === "fn" ? bound : { kind: "open", name, bound })
    }
  }
  return found
}

export function parseTypeRange(
  index: PortWorkspaceIndex,
  node: ModuleNode,
  from: number,
  to: number,
  selfPath: string | undefined,
  generics: Map<string, SimpleType>,
  seen = 0,
): SimpleType {
  const { tokens } = node
  let idx = from
  const val = () => (idx < to ? tokens[idx]!.value : "")
  const list = (close: string): SimpleType[] => {
    const items: SimpleType[] = []
    while (idx < to && val() !== close) {
      if (tokens[idx + 1]?.value === "=" && tokens[idx]!.kind === "ident") idx += 2
      const at = idx
      items.push(one(false))
      while (idx < to && val() !== "," && val() !== close) idx += 1
      if (val() === ",") idx += 1
      if (idx === at) idx += 1
    }
    idx += 1
    return items
  }
  const one = (sawDyn: boolean): SimpleType => {
    let isDyn = sawDyn
    while (idx < to) {
      const v = val()
      if (v === "'" && tokens[idx + 1]?.kind === "ident") {
        idx += 2
        continue
      }
      if (v.startsWith("'") && tokens[idx]?.kind === "ident") {
        idx += 1
        continue
      }
      if (!["&", "*", "mut", "const", "dyn", "impl", "?", "::", "ref", "+", ","].includes(v)) break
      if (v === "dyn") isDyn = true
      idx += 1
    }
    if (val() === "for" && tokens[idx + 1]?.value === "<") {
      idx = closingAngle(tokens, idx + 1) + 1
      return one(isDyn)
    }
    if (val() === "!") return (idx += 1, { kind: "never" })
    if (val() === "fn" && tokens[idx + 1]?.value === "(") {
      idx += 2
      const params = list(")")
      let ret: SimpleType = UNIT
      if (val() === "-" && tokens[idx + 1]?.value === ">") {
        idx += 2
        ret = one(false)
      }
      return { kind: "fn", params, ret, dynamic: true }
    }
    if (val() === "(") {
      idx += 1
      const items = list(")")
      return items.length === 1 && tokens[idx - 2]?.value !== "," ? items[0]! : { kind: "tuple", items }
    }
    if (val() === "[") return (idx += 1, { kind: "many", of: list("]")[0] ?? { kind: "open" } })
    if (val() === "<") {
      idx = closingAngle(tokens, idx) + 1
      while (val() === "::") idx += 2
      return { kind: "open" }
    }
    if (idx >= to || tokens[idx]!.kind !== "ident") return (idx += 1, { kind: "open" })
    const offset = tokens[idx]!.offset ?? 0
    const segments: string[] = []
    let args: SimpleType[] = []
    let fnResult: SimpleType | undefined
    let isFn = false
    for (;;) {
      segments.push(val())
      idx += 1
      if (val() === "::" && tokens[idx + 1]?.value !== "<" && tokens[idx + 1]?.kind === "ident") {
        idx += 1
        continue
      }
      if (val() === "::" && tokens[idx + 1]?.value === "<") idx += 1
      if (val() === "<") {
        idx += 1
        args = list(">")
      } else if (val() === "(") {
        idx += 1
        const params = list(")")
        if (val() === "-" && tokens[idx + 1]?.value === ">") {
          idx += 2
          fnResult = one(false)
        }
        isFn = true
        args = params
      }
      if (val() === "::" && tokens[idx + 1]?.kind === "ident" && segments.length < 12) {
        idx += 1
        continue
      }
      break
    }
    while (val() === "+") {
      idx += 1
      one(false)
    }
    const last = segments.at(-1)!
    if (isFn || FN_TRAITS.has(last)) return { kind: "fn", params: args, ret: fnResult ?? UNIT, dynamic: isDyn }
    if (segments.length === 1 && generics.has(last)) return generics.get(last)!
    if (segments[0] === "Self") {
      return segments.length === 1 && selfPath ? { kind: "named", path: selfPath, args: [] } : { kind: "open" }
    }
    const resolved = resolveInNode(index, node, offset, segments, selfPath)
    const decl = index.decls.get(resolved)
    if (decl?.item.kind === "type" && seen < 6) {
      const { tokens: dTokens } = decl.node
      const eq = dTokens.findIndex((tok, i) => i > decl.item.head && i < decl.item.end && tok.value === "=")
      if (eq >= 0) return parseTypeRange(index, decl.node, eq + 1, decl.item.end, undefined, new Map(), seen + 1)
    }
    const [first = { kind: "open" } as SimpleType] = args
    if (last === "Option" || last === "Result") return { kind: "maybe", of: first }
    if (LISTS.has(last)) return first.kind === "many" ? first : { kind: "many", of: first }
    if (MAPS.has(last)) return { kind: "map", key: first, of: args[1] ?? { kind: "open" } }
    if (WRAPPERS.has(last) && args.length) {
      return first.kind === "fn" && ["Box", "Arc", "Rc"].includes(last) ? { ...first, dynamic: true } : first
    }
    return { kind: "named", path: decl ? decl.path : resolved, args }
  }
  return one(false)
}

export function getFields(index: PortWorkspaceIndex, typePath: string, typeArgs: SimpleType[] = []): Map<string, SimpleType> {
  const canonical = resolveAlias(index, typePath)
  let base = index.fieldsCache.get(canonical)
  if (!base) {
    base = new Map<string, SimpleType>()
    index.fieldsCache.set(canonical, base)
    const decl = index.decls.get(canonical)
    if (decl && (decl.item.kind === "struct" || decl.item.kind === "union")) {
      const { node, item } = decl
      const { tokens, file } = node
      const generics = parseGenerics(index, node, item, decl.path)
      let span = item.body
      if (!span) {
        let open = item.head + 2
        if (tokens[open]?.value === "<") open = closingAngle(tokens, open) + 1
        if (tokens[open]?.value === "(") span = [open, findMatchingClose(tokens, open, "(", ")", file)]
      }
      if (span) {
        const isTuple = tokens[span[0]]!.value === "("
        let start = span[0] + 1
        for (let at = start, depth = 0; at <= span[1]; at += 1) {
          const { value } = tokens[at]!
          if (at === span[1] || (depth === 0 && value === ",")) {
            while (tokens[start]?.value === "#" && start < at) start = findMatchingClose(tokens, start + 1, "[", "]", file) + 1
            if (tokens[start]?.value === "pub") {
              start += tokens[start + 1]?.value === "(" ? findMatchingClose(tokens, start + 1, "(", ")", file) - start + 1 : 1
            }
            if (start < at) {
              const name = isTuple ? String(base.size) : tokens[start]!.value
              const typeStart = isTuple ? start : start + 2
              if (typeStart < at) base.set(name, parseTypeRange(index, node, typeStart, at, decl.path, generics))
            }
            start = at + 1
          }
          if (["<", "(", "[", "{"].includes(value)) depth += 1
          if ([")", "]", "}"].includes(value) || (value === ">" && tokens[at - 1]?.value !== "-")) depth -= 1
        }
      }
    }
  }
  if (!typeArgs.length) return base
  const paramNames = index.structGenericNames.get(canonical) ?? []
  const sub = new Map<string, SimpleType>()
  paramNames.forEach((name, idx) => {
    if (typeArgs[idx]) sub.set(name, typeArgs[idx]!)
  })
  if (!sub.size) return base
  const substituted = new Map<string, SimpleType>()
  for (const [k, v] of base) substituted.set(k, substituteType(v, sub))
  return substituted
}

export function getSignature(index: PortWorkspaceIndex, callable: CallableDecl): MethodSig {
  if (callable.sig) return callable.sig
  const { node, item } = callable
  const { tokens, file } = node
  const selfPath = callable.selfType?.kind === "named" ? callable.selfType.path : undefined
  const outerGenerics = callable.implRecord ? parseGenerics(index, callable.implRecord.node, callable.implRecord.item, selfPath) : new Map<string, SimpleType>()
  if (callable.implRecord && selfPath && callable.implRecord.selfTypeArgs.length) {
    const structNames = index.structGenericNames.get(selfPath) ?? []
    structNames.forEach((name, idx) => {
      const arg = callable.implRecord!.selfTypeArgs[idx]
      if (arg && !(arg.kind === "open" && arg.name === name && !arg.bound)) outerGenerics.set(name, arg)
    })
  }
  const generics = new Map([...outerGenerics, ...parseGenerics(index, node, item, selfPath)])
  const sig: MethodSig = { path: callable.path, name: callable.name, hasSelf: false, params: [], generics }
  const stop = item.body?.[0] ?? item.end
  let open = item.head + 2
  if (tokens[open]?.value === "<") open = closingAngle(tokens, open) + 1
  if (tokens[open]?.value !== "(") return (callable.sig = sig)
  const close = findMatchingClose(tokens, open, "(", ")", file)
  let start = open + 1
  for (let at = open + 1, depth = 0; at <= close; at += 1) {
    const { value } = tokens[at]!
    if (at === close || (depth === 0 && value === ",")) {
      while (tokens[start]?.value === "#" && start < at) start = findMatchingClose(tokens, start + 1, "[", "]", file) + 1
      let colon = start
      for (let inner = 0; colon < at && (inner > 0 || tokens[colon]!.value !== ":"); colon += 1) {
        if (["(", "[", "{"].includes(tokens[colon]!.value)) inner += 1
        if ([")", "]", "}"].includes(tokens[colon]!.value)) inner -= 1
      }
      if (tokens.slice(start, colon).some(tok => tok.value === "self")) sig.hasSelf = true
      else if (start < colon) {
        let pattern: Pattern = { kind: "any" }
        try {
          pattern = new RustReader(tokens, start, colon).pattern()
        } catch { /* ignore */ }
        sig.params.push({ pattern, type: parseTypeRange(index, node, colon + 1, at, selfPath, generics) })
      }
      start = at + 1
    }
    if (["<", "(", "[", "{"].includes(value)) depth += 1
    if ([")", "]", "}"].includes(value) || (value === ">" && tokens[at - 1]?.value !== "-")) depth -= 1
  }
  if (tokens[close + 1]?.value === "-" && tokens[close + 2]?.value === ">") {
    let to = close + 3
    while (to < stop && !(tokens[to]!.kind === "ident" && tokens[to]!.value === "where") && tokens[to]!.value !== ";") to += 1
    sig.ret = parseTypeRange(index, node, close + 3, to, selfPath, generics)
  } else {
    sig.ret = UNIT
  }
  return (callable.sig = sig)
}

export function getBody(callable: CallableDecl): Expr | undefined {
  if (callable.bodyLoaded) return callable.body
  callable.bodyLoaded = true
  if (!callable.item.body) return undefined
  try {
    callable.body = readBody(callable.node.tokens, callable.item.body[0], callable.item.body[1])
  } catch (error) {
    callable.unread = (error as Error).message
  }
  return callable.body
}

function deriveLayoutTables(model: WorkspaceModel) {
  const layoutByVariant = new Map<string, LayoutMeta>()
  const policyDocToVariant = new Map<string, string>()
  const storage = model.packages.get("codepuppy-storage")
  if (!storage) return { layoutByVariant, policyDocToVariant }
  const layoutOwners = (model.inputs.policy.configuration?.layoutOwners ?? {}) as Record<string, { kind?: string; writer?: string; path?: string; nativeOnly?: boolean }>
  const writers = (model.inputs.policy.writers ?? {}) as Record<string, string>
  for (const [archKey, entry] of Object.entries(layoutOwners)) {
    if (!entry.nativeOnly || !entry.path) continue
    layoutByVariant.set(archKey, { variant: archKey, archKey, relativePath: entry.path, layoutKind: entry.kind, writer: entry.writer, owner: entry.writer ? writers[entry.writer] : undefined })
  }

  const layoutFile = storage.dir + "/src/layout.rs"
  const layoutRaw = model.files.get(layoutFile)
  if (layoutRaw) {
    const tokens = stripCfgTestTokens(lexRust(layoutRaw, layoutFile), layoutFile)
    for (let i = 0; i < tokens.length - 5; i += 1) {
      if (tokens[i]!.value === "LayoutKey" && tokens[i + 1]!.value === "::" && tokens[i + 2]!.kind === "ident" &&
        tokens[i + 3]!.value === "=" && tokens[i + 4]!.value === ">" && tokens[i + 5]?.kind === "string") {
        const variant = tokens[i + 2]!.value
        const archKey = camelOf(variant)
        const entry = layoutOwners[archKey]
        const writer = entry?.writer
        layoutByVariant.set(variant, {
          variant,
          archKey,
          relativePath: tokens[i + 5]!.value,
          layoutKind: entry?.kind,
          writer,
          owner: writer ? writers[writer] : undefined,
        })
      }
    }
  }
  const domainStoresFile = storage.dir + "/src/domain_stores.rs"
  const domainStoresRaw = model.files.get(domainStoresFile)
  if (domainStoresRaw) {
    const tokens = stripCfgTestTokens(lexRust(domainStoresRaw, domainStoresFile), domainStoresFile)
    for (let i = 0; i < tokens.length - 7; i += 1) {
      if ((tokens[i]!.value === "Self" || tokens[i]!.value === "PolicyDocument") &&
        tokens[i + 1]!.value === "::" && tokens[i + 2]!.kind === "ident" &&
        tokens[i + 3]!.value === "=" && tokens[i + 4]!.value === ">" &&
        tokens[i + 5]!.value === "LayoutKey" && tokens[i + 6]!.value === "::" && tokens[i + 7]?.kind === "ident") {
        policyDocToVariant.set(tokens[i + 2]!.value, tokens[i + 7]!.value)
      }
    }
  }
  return { layoutByVariant, policyDocToVariant }
}

export function buildPortIndex(model: WorkspaceModel): PortWorkspaceIndex {
  const cached = indexCache.get(model)
  if (cached) return cached

  const pkgByIdent = new Map<string, PackageModel>()
  const rootsByIdent = new Map<string, ModuleNode[]>()
  const allLibs: Array<{ ident: string; roots: ModuleNode[] }> = []

  for (const pkg of model.packages.values()) {
    pkgByIdent.set(pkg.ident, pkg)
    rootsByIdent.set(pkg.ident, pkg.prodRoots)
    allLibs.push({ ident: pkg.ident, roots: pkg.prodRoots })
  }

  const resolve = pathResolver(allLibs)
  const pkgs = [...model.packages.values()]
  const pkgByFile = (file: string) => pkgs.find(pkg => file.startsWith(pkg.dir + "/src/"))
  const decls = new Map<string, DeclInfo>()
  const callables: CallableDecl[] = []
  const callableByPath = new Map<string, CallableDecl>()
  const impls: ImplRecord[] = []
  const traitImplsByTrait = new Map<string, ImplRecord[]>()
  const traitImplsByType = new Map<string, ImplRecord[]>()
  const methodsByType = new Map<string, Map<string, CallableDecl[]>>()
  const derefTargets = new Map<string, SimpleType>()
  const structGenericNames = new Map<string, string[]>()
  const macros = new Map<string, Array<{ package: string; file: string; line: number; tokens: RustToken[] }>>()
  const constStrings = new Map<string, string>()
  const { layoutByVariant, policyDocToVariant } = deriveLayoutTables(model)

  const index: PortWorkspaceIndex = {
    model,
    pkgByIdent,
    pkgByFile,
    rootsByIdent,
    resolve,
    decls,
    callables,
    callableByPath,
    impls,
    traitImplsByTrait,
    traitImplsByType,
    methodsByType,
    derefTargets,
    structGenericNames,
    fieldsCache: new Map(),
    macros,
    constStrings,
    layoutByVariant,
    policyDocToVariant,
    structPathsCache: new Map(),
  }

  const rawImpls: Array<{ pkg: PackageModel; node: ModuleNode; item: RustItem }> = []
  const rawFns: Array<{ pkg: PackageModel; node: ModuleNode; item: RustItem }> = []
  for (const { ident, roots } of allLibs) {
    const pkg = pkgByIdent.get(ident)!
    for (const root of roots) {
      for (const node of walkModules(root)) {
        for (const item of node.items) {
          if (item.kind === "macro" && item.name) {
            const at = locateOffset(model, node.file, node.tokens[item.head]?.offset ?? 0)
            macros.set(item.name, [...(macros.get(item.name) ?? []), { package: pkg.name, file: at.file, line: at.line, tokens: node.tokens.slice(item.head, item.end) }])
          } else if (item.kind === "const" && item.name) {
            const slice = node.tokens.slice(item.head, item.end)
            const eq = slice.findIndex(tok => tok.value === "=")
            if (eq >= 0 && slice[eq + 1]?.kind === "string") {
              constStrings.set([ident, ...node.path, item.name].join("::"), slice[eq + 1]!.value)
              constStrings.set(node.file + "::" + item.name, slice[eq + 1]!.value)
            }
          }
          if (item.kind === "impl" && item.body) rawImpls.push({ pkg, node, item })
          else if (item.kind === "fn" && item.name) {
            const path = [ident, ...node.path, item.name].join("::")
            if (!decls.has(path)) decls.set(path, { path, package: pkg.name, ident, node, item })
            rawFns.push({ pkg, node, item })
          } else if (item.name && ["struct", "enum", "union", "type", "trait", "const", "static"].includes(item.kind)) {
            const path = [ident, ...node.path, item.name].join("::")
            if (!decls.has(path)) {
              decls.set(path, { path, package: pkg.name, ident, node, item })
              if (item.kind === "struct" || item.kind === "union") {
                const gNames = genericParamNames(node, item)
                if (gNames.length) structGenericNames.set(path, gNames)
              }
            }
          }
        }
      }
    }
  }

  for (const { pkg, node, item } of rawFns) {
    const path = [pkg.ident, ...node.path, item.name!].join("::")
    const decl: CallableDecl = { path, name: item.name!, package: pkg.name, ident: pkg.ident, node, item }
    callables.push(decl)
    if (!callableByPath.has(path)) callableByPath.set(path, decl)
  }

  for (const { pkg, node, item } of rawImpls) {
    const header = implHeader(node.tokens, item)
    const offset = node.tokens[item.head]?.offset ?? 0
    if (!header.selfType.length) continue
    const typePath = resolveAlias(index, resolveInNode(index, node, offset, header.selfType))
    const typeName = shortName(typePath)
    const traitPath = header.trait?.length ? resolveAlias(index, resolveInNode(index, node, offset, header.trait)) : undefined
    const traitCrate = traitPath ? crateIdentOf(traitPath) : undefined
    const traitName = traitPath ? shortName(traitPath) : undefined

    let selfTypeArgs: SimpleType[] = []
    {
      const { tokens } = node
      let from = item.head + 1
      if (tokens[from]?.value === "<") from = closingAngle(tokens, from) + 1
      let to = item.body![0]
      for (let at = from, depth = 0; at < item.body![0]; at += 1) {
        if (tokens[at]!.value === "<") depth += 1
        if (tokens[at]!.value === ">" && tokens[at - 1]?.value !== "-") depth -= 1
        if (depth === 0 && tokens[at]!.value === "for") from = at + 1
        if (depth === 0 && tokens[at]!.value === "where") {
          to = at
          break
        }
      }
      const parsedSelf = parseTypeRange(index, node, from, to, typePath, parseGenerics(index, node, item, typePath))
      if (parsedSelf.kind === "named") selfTypeArgs = parsedSelf.args
    }

    const record: ImplRecord = {
      package: pkg.name,
      layer: pkg.layer,
      ident: pkg.ident,
      node,
      item,
      at: locateOffset(model, node.file, offset),
      traitPath,
      traitCrate,
      traitName,
      typePath,
      typeName,
      selfTypeArgs,
      methods: new Map(),
    }
    if (traitName === "Deref") {
      const targetIdx = node.tokens.findIndex((tok, i) => i > item.body![0] && i < item.body![1] && tok.value === "Target" && node.tokens[i + 1]?.value === "=")
      if (targetIdx > 0) {
        const semi = node.tokens.findIndex((tok, i) => i > targetIdx && i < item.body![1] && tok.value === ";")
        if (semi > targetIdx + 2) derefTargets.set(typePath, parseTypeRange(index, node, targetIdx + 2, semi, typePath, new Map()))
      }
    }
    const selfType: SimpleType = { kind: "named", path: typePath, args: selfTypeArgs }
    for (const member of parseItems(node.tokens, node.file, item.body![0] + 1, item.body![1])) {
      if (member.kind !== "fn" || !member.name) continue
      const methodPath = typePath + "::" + member.name
      const decl: CallableDecl = { path: methodPath, name: member.name, package: pkg.name, ident: pkg.ident, node, item: member, selfType, implRecord: record }
      record.methods.set(member.name, decl)
      callables.push(decl)
      if (!callableByPath.has(methodPath) || !traitPath) callableByPath.set(methodPath, decl)
      const byName = methodsByType.get(typePath) ?? new Map<string, CallableDecl[]>()
      methodsByType.set(typePath, byName)
      const list = byName.get(member.name) ?? []
      if (!traitPath) list.unshift(decl)
      else list.push(decl)
      byName.set(member.name, list)
    }
    impls.push(record)
    if (traitPath) {
      traitImplsByTrait.set(traitPath, [...(traitImplsByTrait.get(traitPath) ?? []), record])
      traitImplsByType.set(typePath, [...(traitImplsByType.get(typePath) ?? []), record])
    }
  }

  indexCache.set(model, index)
  return index
}

function resolveStringExpr(index: PortWorkspaceIndex, expr: Expr, node: ModuleNode): string | undefined {
  if (expr.kind === "text") return expr.value
  if (expr.kind === "path") {
    const name = expr.segments.at(-1)!
    return index.constStrings.get(node.file + "::" + name) ?? index.constStrings.get(resolveInNode(index, node, expr.offset, expr.segments))
  }
  return undefined
}

export function resolvePathExprLayout(
  index: PortWorkspaceIndex,
  expr: Expr,
  node: ModuleNode,
  selfPath: string | undefined,
  localLayouts: Map<string, LayoutTarget[]>,
  docArg: string | undefined,
): LayoutTarget[] {
  if (expr.kind === "lend" || expr.kind === "try") return resolvePathExprLayout(index, expr.value, node, selfPath, localLayouts, docArg)
  if (expr.kind === "path") {
    if (expr.segments.length === 1) {
      const local = localLayouts.get(expr.segments[0]!)
      if (local?.length) return local
    }
    if (expr.segments.at(-2) === "LayoutKey") return [{ layoutKey: expr.segments.at(-1)! }]
    if (expr.segments.at(-2) === "PolicyDocument") {
      const variant = index.policyDocToVariant.get(expr.segments.at(-1)!)
      return variant ? [{ layoutKey: variant }] : []
    }
    return []
  }
  if (expr.kind === "field") {
    if (expr.receiver.kind === "path" && expr.receiver.segments.length === 1 && expr.receiver.segments[0] === "self" && selfPath) {
      return getStructPaths(index, selfPath).get(expr.name) ?? []
    }
    return resolvePathExprLayout(index, expr.receiver, node, selfPath, localLayouts, docArg)
  }
  if (expr.kind === "method") {
    if ((expr.name === "path" || expr.name === "file") && expr.args[0]) {
      const arg = expr.args[0]
      if (arg.kind === "path" && arg.segments.at(-2) === "LayoutKey") return [{ layoutKey: arg.segments.at(-1)! }]
      if (arg.kind === "path" && arg.segments.at(-2) === "PolicyDocument") {
        const variant = index.policyDocToVariant.get(arg.segments.at(-1)!)
        return variant ? [{ layoutKey: variant }] : []
      }
      if (arg.kind === "path" && arg.segments.length === 1 && docArg) {
        const variant = index.policyDocToVariant.get(docArg)
        return variant ? [{ layoutKey: variant }] : []
      }
    }
    if (expr.name === "join" && expr.args[0]) {
      const base = resolvePathExprLayout(index, expr.receiver, node, selfPath, localLayouts, docArg)
      const sub = resolveStringExpr(index, expr.args[0], node)
      if (base.length) return base.map(e => ({ layoutKey: e.layoutKey, subPath: sub ? (e.subPath ? e.subPath + "/" + sub : sub) : e.subPath }))
    }
    if (["to_path_buf", "as_path", "clone", "as_ref"].includes(expr.name)) {
      return resolvePathExprLayout(index, expr.receiver, node, selfPath, localLayouts, docArg)
    }
    if (expr.name === "path" && expr.args.length === 0 && selfPath) return getStructPaths(index, selfPath).get("path") ?? []
  }
  if (expr.kind === "call") {
    for (const arg of expr.args) {
      const found = resolvePathExprLayout(index, arg, node, selfPath, localLayouts, docArg)
      if (found.length) return found
    }
  }
  return []
}

export function getStructPaths(index: PortWorkspaceIndex, typePath: string): Map<string, LayoutTarget[]> {
  const cached = index.structPathsCache.get(typePath)
  if (cached) return cached
  const map = new Map<string, LayoutTarget[]>()
  index.structPathsCache.set(typePath, map)
  const methods = index.methodsByType.get(typePath)
  if (!methods) return map
  for (const ctorName of ["new", "open", "with_path"]) {
    for (const ctor of methods.get(ctorName) ?? []) {
      const body = getBody(ctor)
      if (!body) continue
      const locals = new Map<string, LayoutTarget[]>()
      const walk = (expr: Expr): void => {
        if (expr.kind === "block") {
          for (const st of expr.statements) {
            if (st.kind === "let" && st.value) {
              const found = resolvePathExprLayout(index, st.value, ctor.node, typePath, locals, undefined)
              if (found.length && st.pattern.kind === "bind") locals.set(st.pattern.name, found)
              walk(st.value)
            } else if (st.kind === "expr") walk(st.value)
          }
          if (expr.tail) walk(expr.tail)
        } else if (expr.kind === "struct") {
          for (const f of expr.fields) {
            const found = resolvePathExprLayout(index, f.value, ctor.node, typePath, locals, undefined)
            if (found.length) map.set(f.name, [...(map.get(f.name) ?? []), ...found])
            walk(f.value)
          }
        } else if (expr.kind === "call") expr.args.forEach(walk)
        else if (expr.kind === "method") {
          walk(expr.receiver)
          expr.args.forEach(walk)
        } else if (expr.kind === "if") {
          walk(expr.condition)
          walk(expr.then)
          if (expr.otherwise) walk(expr.otherwise)
        } else if (expr.kind === "match") {
          walk(expr.scrutinee)
          expr.arms.forEach(arm => walk(arm.body))
        } else if (expr.kind === "return" && expr.value) walk(expr.value)
        else if (expr.kind === "try" || expr.kind === "lend") walk(expr.value)
      }
      walk(body)
    }
  }
  return map
}

export function formatLayoutTarget(index: PortWorkspaceIndex, target: LayoutTarget) {
  if (!target.layoutKey) return { path: target.subPath }
  const meta = index.layoutByVariant.get(target.layoutKey)
  if (!meta) return { layoutKey: camelOf(target.layoutKey), path: target.subPath }
  return {
    layoutKey: meta.archKey,
    path: target.subPath ? meta.relativePath + "/" + target.subPath : meta.relativePath,
    writer: meta.writer,
    owner: meta.owner,
  }
}

export function bindPatternTypes(
  index: PortWorkspaceIndex,
  node: ModuleNode,
  selfPath: string | undefined,
  pattern: Pattern,
  type: SimpleType | undefined,
  env: Map<string, SimpleType>,
) {
  if (!type) return
  if (pattern.kind === "bind") {
    env.set(pattern.name, type)
    if (pattern.inner) bindPatternTypes(index, node, selfPath, pattern.inner, type, env)
  } else if (pattern.kind === "or") {
    pattern.items.forEach(item => bindPatternTypes(index, node, selfPath, item, type, env))
  } else if (pattern.kind === "tuple") {
    const held = bareType(type)
    if (held?.kind === "tuple") pattern.items.forEach((item, i) => bindPatternTypes(index, node, selfPath, item, held.items[i], env))
    else if (held?.kind === "many") pattern.items.forEach(item => bindPatternTypes(index, node, selfPath, item, held.of, env))
  } else if (pattern.kind === "variant") {
    const last = pattern.segments.at(-1)
    if (last === "Some" || last === "Ok") {
      const inner = type.kind === "maybe" ? type.of : type
      pattern.items.forEach(item => bindPatternTypes(index, node, selfPath, item, inner, env))
    }
  } else if (pattern.kind === "struct") {
    const held = bareType(type)
    if (held?.kind === "named") {
      const fields = getFields(index, held.path, held.args)
      pattern.fields.forEach(f => bindPatternTypes(index, node, selfPath, f.pattern, fields.get(f.name), env))
    }
  }
}

export function inferExprType(
  index: PortWorkspaceIndex,
  node: ModuleNode,
  selfPath: string | undefined,
  expr: Expr,
  env: Map<string, SimpleType>,
  generics: Map<string, SimpleType>,
): SimpleType | undefined {
  switch (expr.kind) {
    case "text": return { kind: "named", path: "String", args: [] }
    case "array": return { kind: "many", of: expr.items[0] ? inferExprType(index, node, selfPath, expr.items[0], env, generics) ?? { kind: "open" } : { kind: "open" } }
    case "opaque":
      if (expr.text === "number") return { kind: "named", path: "usize", args: [] }
      if (expr.text === "[]") {
        const base = expr.parts[0] ? inferExprType(index, node, selfPath, expr.parts[0], env, generics) : undefined
        if (base?.kind === "many" || base?.kind === "map") return base.of
      }
      return undefined
    case "lend": return inferExprType(index, node, selfPath, expr.value, env, generics)
    case "try": {
      const inner = inferExprType(index, node, selfPath, expr.value, env, generics)
      return inner?.kind === "maybe" ? inner.of : inner
    }
    case "tuple":
      return { kind: "tuple", items: expr.items.map(item => inferExprType(index, node, selfPath, item, env, generics) ?? { kind: "open" }) }
    case "path": {
      if (expr.segments.length === 1) {
        const local = env.get(expr.segments[0]!)
        if (local) return substituteType(local, generics)
        if (expr.segments[0] === "None") return { kind: "maybe", of: { kind: "open" } }
        if (expr.segments[0] === "true" || expr.segments[0] === "false") return { kind: "named", path: "bool", args: [] }
      }
      const resolved = resolveAlias(index, resolveInNode(index, node, expr.offset, expr.segments, selfPath))
      const decl = index.decls.get(resolved)
      if (decl && ["struct", "enum", "union", "trait"].includes(decl.item.kind)) return { kind: "named", path: decl.path, args: [] }
      const fn = index.callableByPath.get(resolved)
      if (fn) {
        const sig = getSignature(index, fn)
        return { kind: "fn", params: sig.params.map(p => p.type), ret: sig.ret, dynamic: false }
      }
      return undefined
    }
    case "field": {
      const recv = bareType(inferExprType(index, node, selfPath, expr.receiver, env, generics))
      if (!recv) return undefined
      if (recv.kind === "tuple") return recv.items[Number(expr.name)]
      if (recv.kind === "named") {
        const direct = getFields(index, recv.path, recv.args).get(expr.name)
        if (direct) return substituteType(direct, generics)
        const deref = index.derefTargets.get(recv.path)
        if (deref?.kind === "named") {
          const viaDeref = getFields(index, deref.path, deref.args).get(expr.name)
          if (viaDeref) return substituteType(viaDeref, generics)
        }
      }
      return undefined
    }
    case "struct": return { kind: "named", path: resolveAlias(index, resolveInNode(index, node, expr.offset, expr.segments, selfPath)), args: [] }
    case "closure": return { kind: "fn", params: [], ret: inferExprType(index, node, selfPath, expr.body, env, generics), dynamic: false }
    case "call": {
      if (expr.callee.kind === "path") {
        const segs = expr.callee.segments
        const last = segs.at(-1)!
        if (last === "Some" || last === "Ok") {
          const inner = expr.args[0] ? inferExprType(index, node, selfPath, expr.args[0], env, generics) : { kind: "open" as const }
          return { kind: "maybe", of: inner ?? { kind: "open" } }
        }
        if (last === "Err") return { kind: "maybe", of: { kind: "open" } }
        if (segs.length >= 2 && WRAPPERS.has(segs.at(-2)!) && ["new", "clone", "from", "of"].includes(last)) {
          const inner = expr.args[0] ? inferExprType(index, node, selfPath, expr.args[0], env, generics) : undefined
          return inner?.kind === "fn" && ["Box", "Arc", "Rc"].includes(segs.at(-2)!) ? { ...inner, dynamic: true } : inner
        }
        if (segs.length >= 2 && STD_NON_PORT_TYPES.has(segs.at(-2)!) && ["new", "options", "default", "from", "with_capacity"].includes(last)) {
          const owner = segs.at(-2)!
          return { kind: "named", path: owner === "File" && last === "options" ? "OpenOptions" : owner, args: [] }
        }
        const resolved = resolveInNode(index, node, expr.callee.offset, segs, selfPath)
        const fn = index.callableByPath.get(resolved)
        if (fn) {
          const sig = getSignature(index, fn)
          if (!sig.ret) return undefined
          const unified = new Map<string, SimpleType>()
          sig.params.forEach((p, idx) => {
            const arg = expr.args[idx]
            if (arg) unifyGenericArgs(p.type, inferExprType(index, node, selfPath, arg, env, generics), unified)
          })
          return substituteType(sig.ret, unified)
        }
        const ownerPath = resolveAlias(index, resolved.split("::").slice(0, -1).join("::"))
        const method = index.methodsByType.get(ownerPath)?.get(last)?.[0]
        if (method) return getSignature(index, method).ret
        const decl = index.decls.get(resolveAlias(index, resolved))
        if (decl?.item.kind === "struct") return { kind: "named", path: decl.path, args: [] }
      }
      const calleeType = inferExprType(index, node, selfPath, expr.callee, env, generics)
      return calleeType?.kind === "fn" ? calleeType.ret : undefined
    }
    case "method": {
      const recv = inferExprType(index, node, selfPath, expr.receiver, env, generics)
      if (!recv) return undefined
      const m = expr.name
      if ([
        "clone", "cloned", "copied", "as_ref", "as_mut", "as_deref", "as_deref_mut", "to_owned",
        "borrow", "borrow_mut", "lock", "read_lock", "write_lock", "into_inner", "deref", "deref_mut", "by_ref",
        "unwrap", "expect", "unwrap_or", "unwrap_or_else", "unwrap_or_default", "ok_or", "ok_or_else", "ok",
        "map_err", "inspect", "filter", "take", "replace",
      ].includes(m)) {
        return recv.kind === "maybe"
          ? (["ok_or", "ok_or_else", "ok", "map_err", "inspect", "filter", "take", "replace"].includes(m) ? recv : recv.of)
          : recv
      }
      if (recv.kind === "map" && (m === "get" || m === "get_mut" || m === "remove")) return { kind: "maybe", of: recv.of }
      if (recv.kind === "maybe" && m === "zip") {
        const other = expr.args[0] ? inferExprType(index, node, selfPath, expr.args[0], env, generics) : undefined
        return { kind: "maybe", of: { kind: "tuple", items: [recv.of, (other?.kind === "maybe" ? other.of : other) ?? { kind: "open" }] } }
      }
      if (recv.kind === "maybe" && (m === "map" || m === "and_then")) {
        const arg = expr.args[0]
        if (arg?.kind === "closure") {
          const inner = new Map(env)
          if (arg.params[0]) bindPatternTypes(index, node, selfPath, arg.params[0], recv.of, inner)
          const out = inferExprType(index, node, selfPath, arg.body, inner, generics)
          return out ? (m === "and_then" && out.kind === "maybe" ? out : { kind: "maybe", of: out }) : undefined
        }
        return undefined
      }
      const held = bareType(recv)
      if (held?.kind === "named") {
        if (STD_NON_PORT_TYPES.has(shortName(held.path)) && STD_BUILDER_METHODS.has(m)) return held
        const candidates = index.methodsByType.get(held.path)?.get(m)
        if (candidates?.[0]) {
          const sig = getSignature(index, candidates[0])
          if (!sig.ret) return undefined
          const unified = new Map<string, SimpleType>()
          sig.params.forEach((p, idx) => {
            const arg = expr.args[idx]
            if (arg) unifyGenericArgs(p.type, inferExprType(index, node, selfPath, arg, env, generics), unified)
          })
          return substituteType(sig.ret, unified)
        }
        const deref = index.derefTargets.get(held.path)
        if (deref?.kind === "named") {
          const viaDeref = index.methodsByType.get(deref.path)?.get(m)?.[0]
          if (viaDeref) return getSignature(index, viaDeref).ret
        }
        if ((m === "get" || m === "get_mut") && expr.args.length === 0) return { kind: "maybe", of: held }
      }
      return undefined
    }
    case "block": {
      const inner = new Map(env)
      for (const st of expr.statements) {
        if (st.kind === "let") {
          const written = st.type ? parseTypeRange(index, node, st.type[0], st.type[1], selfPath, generics) : undefined
          const valType = st.value ? inferExprType(index, node, selfPath, st.value, inner, generics) : undefined
          bindPatternTypes(index, node, selfPath, st.pattern, valType ?? written, inner)
        }
      }
      return expr.tail ? inferExprType(index, node, selfPath, expr.tail, inner, generics) : UNIT
    }
    case "if":
      return inferExprType(index, node, selfPath, expr.then, env, generics) ?? (expr.otherwise ? inferExprType(index, node, selfPath, expr.otherwise, env, generics) : UNIT)
    case "match":
      for (const arm of expr.arms) {
        const t = inferExprType(index, node, selfPath, arm.body, env, generics)
        if (t && t.kind !== "never") return t
      }
      return undefined
    default: return undefined
  }
}
