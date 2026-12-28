// Deep port analysis for `impact.ts --port <crate>::<Trait>[::<method>]`:
// classifies impl modes, traces multi-hop delegation branches and final writers (or proven absence of writes),
// detects second final writers, separates production/journal-only/no-op/dev/test wiring, and flags unfollowable
// paths (boxed closures, macros, unresolved receivers, unreadable bodies) as `unknown` with file:line.
import type { RustToken } from "./rules"
import type { Expr, Pattern, Statement } from "./rust-expr"
import { parseItems, type Reference, walkModules } from "./rust-items"
import type { PackageModel, WorkspaceModel } from "./impact"
import {
  bareType, bindPatternTypes, buildPortIndex, type CallableDecl, crateIdentOf, formatLayoutTarget,
  getBody, getSignature, getStructPaths, type ImplRecord, inferExprType, isDynamicFn, isFnLike,
  type LayoutTarget, locateOffset, type Location, parseTypeRange, type PortWorkspaceIndex,
  resolveAlias, resolveInNode, resolvePathExprLayout, SCALARS, shortName, type SimpleType,
  STD_NON_PORT_TYPES, typeMentionsPath, type WorkspaceFileWriter,
} from "./port-index"

export type AnswerStatus = "known" | "unknown" | "proven-wrong"
export type ImplMode = "real" | "journal-only" | "no-op" | "unknown"
export type WiringMode = "real" | "journal-only" | "no-op" | "dev-or-fallback" | "built-not-handed-on" | "test-only"
export type UsageKind = "real" | "journal-only" | "built-not-handed-on" | "wired-in-tests-only" | "unwired" | "test-only" | "none" | "unknown"
export type UnknownKind = "boxed-closure" | "macro" | "unresolved-receiver" | "unreadable-body" | "opaque-delegation" | "untracked-io" | "runtime-dispatch"
export type UnknownFinding = { kind: UnknownKind; scope: "consumer" | "delegation"; package: string; at: Location; detail: string }
export type ConsumerCall = { method: string; caller: string; via: "trait" | "concrete"; receiverType: string; at: Location }
export type WiringSite = { mode: WiringMode; handedOn: boolean; package: string; enclosing: string; implType: string; target?: string; at: Location }
export type DelegationHop = { from: string; to: string; package: string; kind: "call" | "forwards-trait" | "trait-dispatch"; at: Location }
export type DelegationGuard = { outcome: "refuses" | "no-write" | "in-memory-fallback"; at: Location; detail: string }
export type FinalWriteTarget = {
  package: string; type: string; method: string; storageKind: "file" | "sqlite" | "os-keystore"
  binding: "direct" | "declared"
  layoutKey?: string; path?: string; writer?: string; owner?: string; at: Location; via: string[]
}
export type SecondWriterConflict = { target: string; layoutKey?: string; writers: Array<{ package: string; type: string; method: string; at: Location }> }
export type ImplDelegation = {
  package: string; type: string; role: string; mode: ImplMode; method: string
  forMethod: "delegates" | "forwards-trait" | "refuses" | "no-op" | "unknown"
  at: Location; hops: DelegationHop[]; guards: DelegationGuard[]; writes: FinalWriteTarget[]; unknowns: UnknownFinding[]
}
export type DelegatedProvider = { package: string; layer?: string; type: string; via: string[]; at: Location }

const SAFE_PURE_MACROS = new Set([
  "format!", "vec!", "json!", "matches!", "write!", "writeln!", "concat!", "stringify!",
  "include_str!", "include_bytes!", "env!", "option_env!", "cfg!", "file!", "line!", "column!",
  "module_path!", "assert!", "assert_eq!", "assert_ne!", "debug_assert!", "debug_assert_eq!",
  "debug_assert_ne!", "panic!", "unreachable!", "todo!", "unimplemented!", "eprintln!", "println!",
  "eprint!", "print!", "dbg!", "trace!", "debug!", "info!", "warn!", "error!",
])

const FS_READ_ONLY = new Set(["read", "read_to_string", "metadata", "symlink_metadata", "exists", "canonicalize", "read_dir", "read_link"])
const DIRECT_FILE_WRITE_FNS = new Set(["write_durable", "write_owner_only", "own_file"])

/** Whether `expr` says a path by a field of the one it is in, also by way of a method that is handed it. */
function isOfOwnField(expr: Expr): boolean {
  if (expr.kind === "lend" || expr.kind === "try") return isOfOwnField(expr.value)
  if (expr.kind === "method") return isOfOwnField(expr.receiver) || expr.args.some(isOfOwnField)
  return expr.kind === "field" && expr.name === "path" && expr.receiver.kind === "path" && expr.receiver.segments.join() === "self"
}
const PURE_MACRO_CTORS = new Set(["from", "new", "as_str", "as_os_str", "to_string", "display", "len", "is_empty", "clone", "as_ref", "service", "account", "to_os_string"])

const STD_SKIP_METHODS = new Set([
  "clone", "cloned", "copied", "as_ref", "as_mut", "as_deref", "as_deref_mut", "to_owned", "to_string",
  "to_path_buf", "to_vec", "to_os_string", "into", "into_inner", "into_iter", "iter", "iter_mut", "keys", "values",
  "unwrap", "unwrap_or", "unwrap_or_else", "unwrap_or_default", "expect", "ok", "err", "ok_or", "ok_or_else",
  "map", "map_err", "and_then", "or_else", "or", "filter", "filter_map", "flat_map", "flatten", "collect",
  "find", "any", "all", "position", "count", "len", "is_empty", "is_some", "is_none", "is_ok", "is_err",
  "is_some_and", "is_ok_and", "is_none_or", "contains", "contains_key", "get", "get_mut", "insert", "remove",
  "push", "pop", "extend", "extend_from_slice", "copy_from_slice", "retain", "clear", "take", "replace", "swap",
  "sort", "dedup", "join", "split", "split_once", "splitn", "split_at", "starts_with", "ends_with",
  "strip_prefix", "strip_suffix", "trim", "chars", "bytes", "to_ascii_lowercase", "to_ascii_uppercase",
  "is_ascii_alphanumeric", "as_str", "as_bytes", "as_path", "as_os_str", "display", "parent", "file_name",
  "with_extension", "exists", "is_dir", "is_file", "lock", "try_lock", "read_lock", "write_lock",
  "notify_all", "notify_one", "wait", "expose_secret", "epoch_millis", "to_hex", "from_utc", "parse",
  "encode", "decode", "serialize", "fmt", "debug_struct", "field", "finish", "finish_non_exhaustive",
  "write_str", "deref", "deref_mut", "borrow", "borrow_mut", "downgrade", "upgrade", "by_ref", "then",
  "then_some", "zip", "enumerate", "chain", "rev", "take_while", "skip", "first", "last", "min", "max",
  "rotate_right", "rotate_left", "wrapping_add", "saturating_sub", "saturating_duration_since", "checked_add",
  "checked_sub", "to_be_bytes", "to_le_bytes", "as_chunks", "as_chunks_mut", "is_multiple_of", "as_f64",
  "as_u64", "as_i64", "as_bool", "as_array", "as_object", "kind", "id", "take_if", "get_or_init",
  "get_or_insert", "get_or_insert_with", "as_millis", "as_secs", "entry", "or_insert", "or_default",
  "as_slice", "is_ascii", "capacity", "with_capacity", "to_lowercase", "to_uppercase",
  "into_bytes", "push_str", "to_str", "code", "success",
])

const GENERIC_METHOD_NAMES = new Set(["open", "send", "read", "write", "get", "load", "save", "close", "call", "ask", "remove", "keep"])

const isDirectFileWrite = (segs: string[]) => {
  const last = segs.at(-1) ?? ""
  return DIRECT_FILE_WRITE_FNS.has(last) || (segs.length >= 2 && segs.at(-2) === "fs" && last === "write") || (segs.length >= 2 && segs.at(-2) === "File" && last === "create")
}

const macroHasNonPureCall = (tokens: RustToken[]) => tokens.some((tok, idx) =>
  tok.kind === "ident" && (tokens[idx - 1]?.value === "." || tokens[idx - 1]?.value === "::") &&
  tokens[idx + 1]?.value === "(" && !PURE_MACRO_CTORS.has(tok.value) && !STD_SKIP_METHODS.has(tok.value),
)

function dedupeUnknowns(items: UnknownFinding[]): UnknownFinding[] {
  const seen = new Set<string>()
  return items.filter(u => {
    const key = `${u.kind}|${u.scope}|${u.at.file}:${u.at.line}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

function forEachChildExpr(expr: Expr, fn: (child: Expr) => void) {
  switch (expr.kind) {
    case "block": expr.statements.forEach(st => { if (st.kind === "let") { if (st.value) fn(st.value); if (st.otherwise) fn(st.otherwise) } else if (st.kind === "expr") fn(st.value) }); if (expr.tail) fn(expr.tail); return
    case "if": fn(expr.condition); fn(expr.then); if (expr.otherwise) fn(expr.otherwise); return
    case "match": fn(expr.scrutinee); expr.arms.forEach(a => { if (a.guard) fn(a.guard); fn(a.body) }); return
    case "call": fn(expr.callee); expr.args.forEach(fn); return
    case "method": fn(expr.receiver); expr.args.forEach(fn); return
    case "struct": expr.fields.forEach(f => fn(f.value)); if (expr.base) fn(expr.base); return
    case "tuple": case "array": expr.items.forEach(fn); return
    case "loop": expr.parts.forEach(fn); fn(expr.body); return
    case "assign": fn(expr.target); fn(expr.value); return
    case "return": if (expr.value) fn(expr.value); return
    case "try": case "lend": case "test": fn(expr.value); return
    case "field": fn(expr.receiver); return
    case "closure": fn(expr.body); return
    case "opaque": expr.parts.forEach(fn); return
  }
}

function buildEnv(index: PortWorkspaceIndex, fn: CallableDecl, selfPath: string | undefined) {
  const sig = getSignature(index, fn)
  const env = new Map<string, SimpleType>()
  if (fn.selfType) env.set("self", fn.selfType)
  for (const p of sig.params) bindPatternTypes(index, fn.node, selfPath, p.pattern, p.type, env)
  return { sig, env }
}

/** `else { return Ok(()) }` */
function leavesWithOk(otherwise: Expr | undefined): boolean {
  const last = otherwise?.kind === "block" ? otherwise.tail ?? otherwise.statements.flatMap(st => (st.kind === "expr" ? [st.value] : [])).at(-1) : otherwise
  return last?.kind === "return" && last.value?.kind === "call" && last.value.callee.kind === "path" && last.value.callee.segments.at(-1) === "Ok"
}
/** The names a pattern gives. */
function namesOf(pattern: Pattern): string[] {
  if (pattern.kind === "bind") return [pattern.name, ...(pattern.inner ? namesOf(pattern.inner) : [])]
  if (pattern.kind === "struct") return pattern.fields.flatMap(field => namesOf(field.pattern))
  return pattern.kind === "tuple" || pattern.kind === "or" || pattern.kind === "variant" ? pattern.items.flatMap(namesOf) : []
}
/** Whether all that `closure` does is to be read in its body: not if it calls what it is handed, or gives a name of `scope`
 *  another meaning. */
function isPlainClosure(closure: Expr & { kind: "closure" }, scope: Map<string, SimpleType>): boolean {
  const names = new Set(closure.params.flatMap(namesOf))
  const callsParam = (expr: Expr): boolean => {
    if (expr.kind === "call" && expr.callee.kind === "path" && expr.callee.segments.length === 1 && names.has(expr.callee.segments[0]!)) return true
    let found = false
    forEachChildExpr(expr, child => { found ||= callsParam(child) })
    return found
  }
  return ![...names].some(name => scope.has(name)) && !callsParam(closure.body)
}
/** Gives the names of `pattern` their types. A name given anew is no longer the closure it was before. */
function bindNames(index: PortWorkspaceIndex, node: CallableDecl["node"], selfPath: string | undefined, pattern: Pattern, type: SimpleType | undefined, scope: Map<string, SimpleType>) {
  for (const name of namesOf(pattern)) {
    const before = scope.get(name)
    if (before?.kind === "fn" && before.isRead) scope.set(name, { ...before, isRead: false })
  }
  bindPatternTypes(index, node, selfPath, pattern, type, scope)
}
/** Binds what a `let` gives. `let of = |rules| Delta { rules }` can be followed: its body is read right there, so a call of
 *  `of` hides nothing. */
function bindLet(index: PortWorkspaceIndex, node: CallableDecl["node"], selfPath: string | undefined, st: Statement & { kind: "let" }, type: SimpleType | undefined, scope: Map<string, SimpleType>) {
  const isRead = st.pattern.kind === "bind" && !st.type && st.value?.kind === "closure" && isPlainClosure(st.value, scope)
  bindNames(index, node, selfPath, st.pattern, type, scope)
  if (isRead && type?.kind === "fn" && st.pattern.kind === "bind") scope.set(st.pattern.name, { ...type, isRead })
}
const isHiddenFn = (type: SimpleType | undefined) => isFnLike(type) && !(type?.kind === "fn" && type.isRead)

function walkSubExprs(expr: Expr, visit: (child: Expr, scope: Map<string, SimpleType>) => void, index: PortWorkspaceIndex, fn: CallableDecl, selfPath: string | undefined, scope: Map<string, SimpleType>, generics: Map<string, SimpleType>) {
  switch (expr.kind) {
    case "block": {
      const inner = new Map(scope)
      for (const st of expr.statements) {
        if (st.kind === "let") {
          const written = st.type ? parseTypeRange(index, fn.node, st.type[0], st.type[1], selfPath, generics) : undefined
          if (st.value) visit(st.value, inner)
          if (st.otherwise) visit(st.otherwise, inner)
          bindLet(index, fn.node, selfPath, st, (st.value ? inferExprType(index, fn.node, selfPath, st.value, inner, generics) : undefined) ?? written, inner)
        } else if (st.kind === "expr") visit(st.value, inner)
      }
      if (expr.tail) visit(expr.tail, inner)
      return
    }
    case "if": { const inner = new Map(scope); visit(expr.condition, inner); visit(expr.then, inner); if (expr.otherwise) visit(expr.otherwise, scope); return }
    case "test": visit(expr.value, scope); bindNames(index, fn.node, selfPath, expr.pattern, inferExprType(index, fn.node, selfPath, expr.value, scope, generics), scope); return
    case "match": {
      visit(expr.scrutinee, scope)
      const valType = inferExprType(index, fn.node, selfPath, expr.scrutinee, scope, generics)
      for (const arm of expr.arms) { const inner = new Map(scope); bindNames(index, fn.node, selfPath, arm.pattern, valType, inner); if (arm.guard) visit(arm.guard, inner); visit(arm.body, inner) }
      return
    }
    case "closure": visit(expr.body, new Map(scope)); return
    case "loop": { const inner = new Map(scope); expr.parts.forEach(p => visit(p, inner)); visit(expr.body, inner); return }
    default: forEachChildExpr(expr, child => visit(child, scope))
  }
}

function classifyMethodBody(index: PortWorkspaceIndex, callable: CallableDecl, traitPath: string, methodName: string): ImplDelegation["forMethod"] {
  const body = getBody(callable)
  if (!body) return callable.unread ? "unknown" : "no-op"
  const selfPath = callable.selfType?.kind === "named" ? callable.selfType.path : undefined
  const { sig, env } = buildEnv(index, callable, selfPath)

  let sawErr = false, sawOkEmpty = false, sawForward = false, sawDelegate = false, sawUnknown = false

  const visit = (expr: Expr, scope: Map<string, SimpleType>): void => {
    if (expr.kind === "block" && expr.statements.length === 0 && !expr.tail) { sawOkEmpty = true; return }
    if (expr.kind === "path" && expr.segments.length === 1 && expr.segments[0] === "None") { sawErr = true; return }
    if (expr.kind === "opaque") {
      if (expr.inside && (!SAFE_PURE_MACROS.has(expr.text) || macroHasNonPureCall(callable.node.tokens.slice(expr.inside[0], expr.inside[1])))) sawUnknown = true
      expr.parts.forEach(p => visit(p, scope))
      return
    }
    if (expr.kind === "call") {
      if (expr.callee.kind !== "path") { sawUnknown = true; return }
      const last = expr.callee.segments.at(-1)!
      if (last === "Err") { sawErr = true; return }
      if (last === "Ok" && expr.args.length === 1 && expr.args[0]!.kind === "tuple" && expr.args[0]!.items.length === 0) { sawOkEmpty = true; return }
      const local = expr.callee.segments.length === 1 ? scope.get(expr.callee.segments[0]!) : undefined
      if (isHiddenFn(local)) { sawUnknown = true; return }
      if (local?.kind === "fn") { expr.args.forEach(a => visit(a, scope)); return }
      const resolved = resolveInNode(index, callable.node, expr.callee.offset, expr.callee.segments, selfPath)
      if (resolved === traitPath + "::" + methodName) { sawForward = true; return }
      if (index.callableByPath.has(resolved) || index.methodsByType.has(resolveAlias(index, resolved.split("::").slice(0, -1).join("::")))) sawDelegate = true
      expr.args.forEach(a => visit(a, scope))
      return
    }
    if (expr.kind === "method") {
      const recvType = bareType(inferExprType(index, callable.node, selfPath, expr.receiver, scope, sig.generics))
      if (recvType?.kind === "named" && recvType.path === traitPath && expr.name === methodName) sawForward = true
      else if (!STD_SKIP_METHODS.has(expr.name)) sawDelegate = true
      visit(expr.receiver, scope)
      expr.args.forEach(a => visit(a, scope))
      return
    }
    walkSubExprs(expr, visit, index, callable, selfPath, scope, sig.generics)
  }

  visit(body, env)
  return sawUnknown ? "unknown" : sawDelegate ? "delegates" : sawForward ? "forwards-trait" : sawErr ? "refuses" : sawOkEmpty ? "no-op" : "no-op"
}

function classifyImplMode(index: PortWorkspaceIndex, impl: ImplRecord, traitPath: string, targetMethods: string[]) {
  const methodBehaviors = new Map<string, ImplDelegation["forMethod"]>()
  for (const [name, fn] of impl.methods) methodBehaviors.set(name, classifyMethodBody(index, fn, traitPath, name))
  if (targetMethods.some(m => methodBehaviors.get(m) === "unknown")) return { mode: "unknown" as ImplMode, methodBehaviors }
  const all = [...methodBehaviors.entries()]
  if (all.length > 0 && all.every(([, b]) => b === "refuses" || b === "no-op")) return { mode: "no-op" as ImplMode, methodBehaviors }
  const active = all.filter(([, b]) => b === "delegates" || b === "forwards-trait")
  const inactive = all.filter(([, b]) => b === "refuses" || b === "no-op")
  if (all.length > 1 && inactive.length > 0 && active.length > 0 && active.every(([name]) => /journal|record_decision|decision_state/i.test(name))) {
    return { mode: "journal-only" as ImplMode, methodBehaviors }
  }
  return { mode: "real" as ImplMode, methodBehaviors }
}

/** Ports of the machine and its surroundings, which keep nothing of ours. */
const AMBIENT_PORTS = new Set(["ClockPort", "IdMintPort", "SecretSource", "WriteHardening", "KnownDestinations", "EgressDialer", "HttpExchangePort", "BrowserOpener"])
/** The port `fn` of a domain is handed and somebody else implements: the domain writes nothing itself, but it may through that. */
function handedPort(index: PortWorkspaceIndex, fn: CallableDecl): string | undefined {
  const layer = index.model.packages.get(fn.package)?.layer
  if (layer !== "contract" && layer !== "domain") return undefined
  return getSignature(index, fn).params.flatMap(({ type }) => {
    const held = bareType(type)
    return held?.kind === "named" && index.decls.get(held.path)?.item.kind === "trait" ? [held.path] : []
  }).find(path => !AMBIENT_PORTS.has(shortName(path)) && (index.traitImplsByTrait.get(path) ?? []).some(impl => impl.package !== fn.package))
}

function isNonDelegatingHelper(index: PortWorkspaceIndex, fn: CallableDecl): boolean {
  const pkg = index.model.packages.get(fn.package)
  if (pkg?.layer === "contract" || pkg?.layer === "domain") return true
  if (["lock", "read_raw", "classify", "decode", "read", "rules", "read_sites", "path", "file"].includes(fn.name)) return true
  if (fn.package === "codepuppy-platform" && ["seal_with_key", "open_with_key", "derive", "hmac_sha256", "sha256", "apply_keystream", "constant_time_eq", "encode_hex", "decode_hex", "encode_base64", "decode_base64", "base64_value"].includes(fn.name)) return true
  return fn.package === "codepuppy-desktop" && ["adopt", "note_blocking", "frame"].includes(fn.name)
}

function extractPolicyDocArg(args: Expr[]): string | undefined {
  for (const arg of args) if (arg.kind === "path" && arg.segments.at(-2) === "PolicyDocument") return arg.segments.at(-1)
  return undefined
}

function bindInlineClosureArgs(index: PortWorkspaceIndex, fn: CallableDecl, args: Expr[]): Map<string, Expr> {
  const map = new Map<string, Expr>()
  getSignature(index, fn).params.forEach((param, idx) => {
    if (args[idx]?.kind === "closure" && param.pattern.kind === "bind") map.set(param.pattern.name, args[idx]!.body)
  })
  return map
}

function traceImplMethod(
  index: PortWorkspaceIndex,
  impl: ImplRecord,
  methodDecl: CallableDecl,
  traitPath: string,
  role: string,
  mode: ImplMode,
  forMethod: ImplDelegation["forMethod"],
): ImplDelegation {
  const result: ImplDelegation = {
    package: impl.package, type: impl.typeName, role, mode, method: methodDecl.name, forMethod,
    at: locateOffset(index.model, methodDecl.node.file, methodDecl.node.tokens[methodDecl.item.head]?.offset ?? 0),
    hops: [], guards: [], writes: [], unknowns: [],
  }
  if (forMethod === "refuses" || forMethod === "no-op") return result

  const inStack = new Set<string>()
  const visitingClosures = new Set<Expr>()
  const hopKeys = new Set<string>()
  const addHop = (hop: DelegationHop) => {
    const key = `${hop.from}|${hop.to}|${hop.at.file}:${hop.at.line}`
    if (!hopKeys.has(key)) { hopKeys.add(key); result.hops.push(hop) }
  }

  const traceFn = (
    fn: CallableDecl,
    chain: string[],
    docArg: string | undefined,
    inlineClosures: Map<string, Expr>,
    depth: number,
    binding: "direct" | "declared",
    receiverLayouts?: LayoutTarget[],
  ) => {
    const visitKey = `${fn.path}|${docArg ?? ""}`
    if (inStack.has(visitKey) || depth > 10) return
    inStack.add(visitKey)
    try {

    const body = getBody(fn)
    if (!body) {
      if (fn.unread) result.unknowns.push({ kind: "unreadable-body", scope: "delegation", package: fn.package, at: locateOffset(index.model, fn.node.file, fn.node.tokens[fn.item.head]?.offset ?? 0), detail: `cannot parse body of ${fn.path}: ${fn.unread}` })
      return
    }

    const selfPath = fn.selfType?.kind === "named" ? fn.selfType.path : undefined
    const { sig, env } = buildEnv(index, fn, selfPath)

    const recordWrite = (storageKind: FinalWriteTarget["storageKind"], writerType: string, writerMethod: string, target: LayoutTarget | undefined, at: Location, extraPath?: string) => {
      const formatted = target ? formatLayoutTarget(index, target) : { path: extraPath }
      const viaStr = chain.join(" -> ")
      const dup = result.writes.find(w =>
        w.package === fn.package && w.type === writerType && w.method === writerMethod &&
        w.storageKind === storageKind && w.binding === binding &&
        (w.path ?? w.layoutKey ?? "") === (formatted.path ?? extraPath ?? formatted.layoutKey ?? "") &&
        w.at.file === at.file && w.at.line === at.line,
      )
      if (dup) {
        if (!dup.via.includes(viaStr)) dup.via.push(viaStr)
        return
      }
      result.writes.push({
        package: fn.package, type: writerType, method: writerMethod, storageKind, binding,
        layoutKey: formatted.layoutKey, path: formatted.path ?? extraPath, writer: formatted.writer, owner: formatted.owner,
        at, via: [viaStr],
      })
    }

    /** A store that may be missing: without it nothing is written, and nobody is told. */
    const noteFallback = (tested: Expr, scope: Map<string, SimpleType>, offset = tested.offset) => {
      const type = inferExprType(index, fn.node, selfPath, tested, scope, sig.generics)
      if (type?.kind !== "maybe" || type.of.kind !== "named" || !/Store|Journal/.test(shortName(type.of.path))) return
      result.guards.push({
        outcome: "in-memory-fallback", at: locateOffset(index.model, fn.node.file, offset),
        detail: `writes to ${shortName(type.of.path)} only when present (None stays in memory)`,
      })
    }
    const notePort = (called: CallableDecl, at: Location) => {
      const port = handedPort(index, called)
      if (port && port !== traitPath) result.unknowns.push({ kind: "opaque-delegation", scope: "delegation", package: fn.package, at, detail: `what ${called.path} does through the ${shortName(port)} it is handed in ${fn.path} is not followed` })
    }
    const visit = (expr: Expr, scope: Map<string, SimpleType>, layouts: Map<string, LayoutTarget[]>): void => {
      if (expr.kind === "block") {
        const inner = new Map(scope)
        const innerLayouts = new Map(layouts)
        for (const st of expr.statements) {
          if (st.kind === "let") {
            const written = st.type ? parseTypeRange(index, fn.node, st.type[0], st.type[1], selfPath, sig.generics) : undefined
            if (st.value) {
              visit(st.value, inner, innerLayouts)
              const foundL = resolvePathExprLayout(index, st.value, fn.node, selfPath, innerLayouts, docArg)
              if (foundL.length && st.pattern.kind === "bind") innerLayouts.set(st.pattern.name, foundL)
            }
            if (st.otherwise) visit(st.otherwise, inner, innerLayouts)
            if (st.value && st.pattern.kind === "variant" && st.pattern.segments.at(-1) === "Some" && leavesWithOk(st.otherwise)) noteFallback(st.value, inner)
            const valType = st.value ? inferExprType(index, fn.node, selfPath, st.value, inner, sig.generics) : undefined
            bindLet(index, fn.node, selfPath, st, valType ?? written, inner)
          } else if (st.kind === "expr") visit(st.value, inner, innerLayouts)
        }
        if (expr.tail) visit(expr.tail, inner, innerLayouts)
        return
      }
      if (expr.kind === "if") {
        const inner = new Map(scope)
        visit(expr.condition, inner, layouts)
        if (depth === 0 && !expr.otherwise && expr.then.kind === "block") {
          const retStmt = expr.then.statements.find(s => s.kind === "expr" && s.value.kind === "return")
          const retExpr = retStmt?.kind === "expr" && retStmt.value.kind === "return"
            ? retStmt.value.value
            : expr.then.tail?.kind === "return" ? expr.then.tail.value : undefined
          if (retExpr?.kind === "call" && retExpr.callee.kind === "path") {
            const last = retExpr.callee.segments.at(-1)
            if (last === "Err") result.guards.push({ outcome: "refuses", at: locateOffset(index.model, fn.node.file, expr.offset), detail: "guard refuses before write" })
            else if (last === "Ok") result.guards.push({ outcome: "no-write", at: locateOffset(index.model, fn.node.file, expr.offset), detail: "guard returns Ok without writing" })
          }
        }
        const elseIsNoopOk = !expr.otherwise || (expr.otherwise.kind === "block" && expr.otherwise.statements.length === 0 && expr.otherwise.tail?.kind === "call" && expr.otherwise.tail.callee.kind === "path" && expr.otherwise.tail.callee.segments.at(-1) === "Ok")
        if (expr.condition.kind === "test" && expr.condition.pattern.kind === "variant" && expr.condition.pattern.segments.at(-1) === "Some" && elseIsNoopOk) {
          noteFallback(expr.condition.value, scope, expr.offset)
        }
        visit(expr.then, inner, layouts)
        if (expr.otherwise) visit(expr.otherwise, scope, layouts)
        return
      }
      if (expr.kind === "opaque") {
        if (expr.inside && (!SAFE_PURE_MACROS.has(expr.text) || macroHasNonPureCall(fn.node.tokens.slice(expr.inside[0], expr.inside[1])))) {
          result.unknowns.push({ kind: "macro", scope: "delegation", package: fn.package, at: locateOffset(index.model, fn.node.file, expr.offset), detail: `cannot follow macro ${expr.text} in ${fn.path}` })
        }
        expr.parts.forEach(p => visit(p, scope, layouts))
        return
      }
      if (expr.kind === "call") {
        expr.args.forEach(arg => visit(arg, scope, layouts))
        const at = locateOffset(index.model, fn.node.file, expr.offset)
        if (expr.callee.kind !== "path") {
          visit(expr.callee, scope, layouts)
          result.unknowns.push({ kind: "boxed-closure", scope: "delegation", package: fn.package, at, detail: `cannot follow indirect/boxed closure call in ${fn.path}` })
          return
        }
        if (expr.callee.segments.length === 1) {
          const name = expr.callee.segments[0]!
          const knownInline = inlineClosures.get(name)
          if (knownInline) {
            if (!visitingClosures.has(knownInline)) {
              visitingClosures.add(knownInline)
              try { visit(knownInline, scope, layouts) } finally { visitingClosures.delete(knownInline) }
            }
            return
          }
          if (isHiddenFn(scope.get(name))) {
            result.unknowns.push({ kind: "boxed-closure", scope: "delegation", package: fn.package, at, detail: `cannot follow call through closure/function parameter \`${name}\` in ${fn.path}` })
            return
          }
          if (scope.get(name)?.kind === "fn") return
        }
        const segs = expr.callee.segments
        const last = segs.at(-1)!
        const resolved = resolveInNode(index, fn.node, expr.callee.offset, segs, selfPath)
        const ownerShort = selfPath ? shortName(selfPath) : fn.name
        if (isDirectFileWrite(segs)) {
          const resolvedTargets = expr.args[0] ? resolvePathExprLayout(index, expr.args[0], fn.node, selfPath, layouts, docArg) : []
          const pathTargets = resolvedTargets.length ? resolvedTargets : (receiverLayouts ?? [])
          if (pathTargets.length) pathTargets.forEach(pt => recordWrite("file", ownerShort, fn.name, pt, at))
          else recordWrite("file", ownerShort, fn.name, undefined, at, `${fn.node.file}:${at.line} (${last})`)
          return
        }
        if ((segs.length >= 2 && segs.at(-2) === "fs" && !FS_READ_ONLY.has(last)) || (segs.length >= 2 && segs.at(-2) === "OpenOptions")) {
          result.unknowns.push({ kind: "untracked-io", scope: "delegation", package: fn.package, at, detail: `cannot trace filesystem call ${segs.join("::")} in ${fn.path}` })
          return
        }
        if (resolved === traitPath + "::" + methodDecl.name) {
          addHop({ from: fn.path, to: resolved, package: fn.package, kind: "forwards-trait", at })
          return
        }
        const calleeFn = index.callableByPath.get(resolved) ?? index.methodsByType.get(resolveAlias(index, resolved.split("::").slice(0, -1).join("::")))?.get(last)?.[0]
        if (calleeFn && calleeFn.path !== fn.path && !isNonDelegatingHelper(index, calleeFn)) {
          addHop({ from: fn.path, to: calleeFn.path, package: calleeFn.package, kind: "call", at })
          traceFn(calleeFn, [...chain, shortName(calleeFn.selfType?.kind === "named" ? calleeFn.selfType.path : calleeFn.package) + "::" + calleeFn.name], extractPolicyDocArg(expr.args) ?? docArg, bindInlineClosureArgs(index, calleeFn, expr.args), depth + 1, binding)
        } else if (calleeFn && calleeFn.path !== fn.path) notePort(calleeFn, at)
        return
      }
      if (expr.kind === "method") {
        visit(expr.receiver, scope, layouts)
        expr.args.forEach(arg => { if (arg.kind !== "closure") visit(arg, scope, layouts) })
        const visitClosures = () => expr.args.forEach(arg => { if (arg.kind === "closure") visit(arg, scope, layouts) })
        const at = locateOffset(index.model, fn.node.file, expr.offset)
        const m = expr.name
        const recvType = bareType(inferExprType(index, fn.node, selfPath, expr.receiver, scope, sig.generics))
        const derefPath = recvType?.kind === "named" && index.derefTargets.get(recvType.path)?.kind === "named"
          ? (index.derefTargets.get(recvType.path) as { kind: "named"; path: string }).path : undefined
        const hasWorkspaceMethod = recvType?.kind === "named" && (index.methodsByType.get(recvType.path)?.has(m) || (derefPath !== undefined && index.methodsByType.get(derefPath)?.has(m)))
        if (STD_SKIP_METHODS.has(m) && !hasWorkspaceMethod) { visitClosures(); return }
        if ((m === "execute" || m === "execute_batch") && expr.args[0]?.kind === "text" && /^\s*(?:INSERT|UPDATE|DELETE|REPLACE)\b/i.test(expr.args[0].value)) {
          const paths = selfPath ? getStructPaths(index, selfPath) : new Map<string, LayoutTarget[]>()
          recordWrite("sqlite", selfPath ? shortName(selfPath) : fn.name, fn.name, [...paths.values()].flat().find(t => t.layoutKey === "PackagesDb") ?? [...paths.values()].flat()[0], at)
          return
        }
        if (recvType?.kind === "named") {
          if (recvType.path === traitPath && m === methodDecl.name) { addHop({ from: fn.path, to: traitPath + "::" + m, package: fn.package, kind: "forwards-trait", at }); return }
          const targetFn = index.methodsByType.get(recvType.path)?.get(m)?.[0] ?? (derefPath ? index.methodsByType.get(derefPath)?.get(m)?.[0] : undefined)
          if (targetFn) {
            if (isNonDelegatingHelper(index, targetFn)) { notePort(targetFn, at); visitClosures(); return }
            const passedDoc = extractPolicyDocArg(expr.args) ?? docArg
            const recvTargets = resolvePathExprLayout(index, expr.receiver, fn.node, selfPath, layouts, passedDoc)
            addHop({ from: fn.path, to: targetFn.path, package: targetFn.package, kind: "call", at })
            // A file that is made on the spot out of the place this one was handed is in that place.
            const place = expr.receiver.kind === "call" && expr.receiver.args.some(isOfOwnField) ? receiverLayouts : undefined
            traceFn(targetFn, [...chain, shortName(recvType.path) + "::" + m], passedDoc, bindInlineClosureArgs(index, targetFn, expr.args), depth + 1, binding, recvTargets.length ? recvTargets : place)
            return
          }
          const traitDecl = index.decls.get(recvType.path)
          if (traitDecl?.item.kind === "trait") {
            const implsOfTrait = index.traitImplsByTrait.get(recvType.path) ?? []
            addHop({ from: fn.path, to: recvType.path + "::" + m, package: traitDecl.package, kind: "trait-dispatch", at })
            if (implsOfTrait.length === 0) { result.unknowns.push({ kind: "opaque-delegation", scope: "delegation", package: fn.package, at, detail: `trait dispatch ${shortName(recvType.path)}::${m} has no production implementation` }); return }
            if (AMBIENT_PORTS.has(shortName(recvType.path))) return
            if (implsOfTrait.length > 1) result.unknowns.push({ kind: "runtime-dispatch", scope: "delegation", package: fn.package, at, detail: `which ${shortName(recvType.path)} impl is handed in at run time is not statically read (declared: ${implsOfTrait.map(i => i.typeName).sort().join(", ")})` })
            for (const subImpl of implsOfTrait) {
              const subMethod = subImpl.methods.get(m)
              if (subMethod && !["refuses", "no-op"].includes(classifyMethodBody(index, subMethod, recvType.path, m))) traceFn(subMethod, [...chain, `${subImpl.typeName}::${m}`], docArg, new Map(), depth + 1, "declared")
            }
            return
          }
          if (SCALARS.test(shortName(recvType.path))) { visitClosures(); return }
          if (!index.decls.has(recvType.path)) { result.unknowns.push({ kind: "opaque-delegation", scope: "delegation", package: fn.package, at, detail: `cannot trace external method ${shortName(recvType.path)}::${m}() in ${fn.path}` }); visitClosures(); return }
        }
        if (recvType?.kind === "many" || recvType?.kind === "map" || recvType?.kind === "tuple") { visitClosures(); return }
        if (!recvType || recvType.kind === "open") result.unknowns.push({ kind: "opaque-delegation", scope: "delegation", package: fn.package, at, detail: `cannot resolve receiver of .${m}() in ${fn.path}` })
        visitClosures()
        return
      }
      walkSubExprs(expr, (child, nextScope) => visit(child, nextScope, layouts), index, fn, selfPath, scope, sig.generics)
    }

    visit(body, env, new Map())
    } finally {
      inStack.delete(visitKey)
    }
  }

  traceFn(methodDecl, [`${impl.typeName}::${methodDecl.name}`], undefined, new Map(), 0, "direct")
  result.unknowns = dedupeUnknowns(result.unknowns)
  return result
}

function collectWorkspaceFileWriters(index: PortWorkspaceIndex): WorkspaceFileWriter[] {
  if (index.fileWritersCache) return index.fileWritersCache
  const writers: WorkspaceFileWriter[] = []
  const hasFileWritePrimitive = (tokens: RustToken[]) => tokens.some((tok, i) =>
    tok.kind === "ident" && (DIRECT_FILE_WRITE_FNS.has(tok.value) || ((tok.value === "fs" && tokens[i + 2]?.value === "write") || (tok.value === "File" && tokens[i + 2]?.value === "create")) && tokens[i + 1]?.value === "::"),
  )
  // 1-step workspace wrappers whose own body directly invokes a file write primitive (e.g. DocumentFile::commit).
  const wrapperMethods = new Map<string, Set<string>>()
  const wrapperMethodNames = new Set<string>()
  for (const fn of index.callables) {
    if (!fn.item.body || fn.selfType?.kind !== "named" || DIRECT_FILE_WRITE_FNS.has(fn.name)) continue
    if (!hasFileWritePrimitive(fn.node.tokens.slice(fn.item.body[0], fn.item.body[1]))) continue
    const body = getBody(fn)
    if (!body) continue
    let directlyWrites = false
    const check = (e: Expr): void => {
      if (directlyWrites) return
      if (e.kind === "call" && e.callee.kind === "path" && isDirectFileWrite(e.callee.segments)) { directlyWrites = true; return }
      forEachChildExpr(e, check)
    }
    check(body)
    if (directlyWrites) {
      const set = wrapperMethods.get(fn.selfType.path) ?? new Set<string>()
      set.add(fn.name)
      wrapperMethods.set(fn.selfType.path, set)
      wrapperMethodNames.add(fn.name)
    }
  }

  for (const fn of index.callables) {
    if (!fn.item.body) continue
    const ownerShort = fn.selfType?.kind === "named" ? shortName(fn.selfType.path) : undefined
    if (ownerShort === "DocumentFile" || ownerShort === "Quarantine" || DIRECT_FILE_WRITE_FNS.has(fn.name)) continue
    const slice = fn.node.tokens.slice(fn.item.body[0], fn.item.body[1])
    if (!hasFileWritePrimitive(slice) && !slice.some((tok, idx) => tok.kind === "ident" && wrapperMethodNames.has(tok.value) && slice[idx - 1]?.value === ".")) continue
    const selfPath = fn.selfType?.kind === "named" ? fn.selfType.path : undefined
    if (!slice.some(tok => tok.value === "LayoutKey" || tok.value === "PolicyDocument") && (!selfPath || getStructPaths(index, selfPath).size === 0)) continue
    const body = getBody(fn)
    if (!body) continue
    const { sig, env } = buildEnv(index, fn, selfPath)
    const locals = new Map<string, LayoutTarget[]>()
    const pushTargets = (targets: LayoutTarget[], offset: number) => {
      for (const fmt of targets.map(t => formatLayoutTarget(index, t))) {
        if (fmt.layoutKey || fmt.path) writers.push({ package: fn.package, type: ownerShort ?? fn.name, method: fn.name, storageKind: "file", layoutKey: fmt.layoutKey, path: fmt.path, at: locateOffset(index.model, fn.node.file, offset) })
      }
    }
    const walk = (expr: Expr): void => {
      if (expr.kind === "block") {
        for (const st of expr.statements) {
          if (st.kind === "let" && st.value) {
            const found = resolvePathExprLayout(index, st.value, fn.node, selfPath, locals, undefined)
            if (found.length && st.pattern.kind === "bind") locals.set(st.pattern.name, found)
            walk(st.value)
          } else if (st.kind === "expr") walk(st.value)
        }
        if (expr.tail) walk(expr.tail)
        return
      }
      if (expr.kind === "call" && expr.callee.kind === "path" && isDirectFileWrite(expr.callee.segments) && expr.args[0]) {
        pushTargets(resolvePathExprLayout(index, expr.args[0], fn.node, selfPath, locals, undefined), expr.offset)
      } else if (expr.kind === "method" && wrapperMethodNames.has(expr.name)) {
        const recvType = bareType(inferExprType(index, fn.node, selfPath, expr.receiver, env, sig.generics))
        if (recvType?.kind === "named" && wrapperMethods.get(recvType.path)?.has(expr.name)) {
          const direct = resolvePathExprLayout(index, expr.receiver, fn.node, selfPath, locals, undefined)
          pushTargets(direct.length ? direct : (selfPath ? [...getStructPaths(index, selfPath).values()].flat() : []), expr.offset)
        }
      }
      forEachChildExpr(expr, walk)
    }
    walk(body)
  }
  return (index.fileWritersCache = writers)
}

function macroMayInvokeMethods(tokens: RustToken[], targetMethodSet: Set<string>): boolean {
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i]!
    if (tok.kind === "ident" && targetMethodSet.has(tok.value)) return true
    if (tok.value === "." && tokens[i + 1]?.kind === "ident" && tokens[i + 2]?.value === "(") return true
    if (tok.value === "." && tokens[i + 1]?.value === "$" && tokens[i + 2]?.kind === "ident" && tokens[i + 3]?.value === "(") return true
  }
  return false
}

export function analyzePortDetails(
  model: WorkspaceModel,
  definer: PackageModel,
  trait: string,
  method: string | undefined,
  reach: Set<string>,
  namesTrait: (ref: Reference) => boolean,
) {
  const index = buildPortIndex(model)
  const traitDecl = [...index.decls.values()].find(d => d.package === definer.name && d.item.kind === "trait" && d.item.name === trait)
  const traitPath = traitDecl?.path ?? `${definer.ident}::${trait}`
  const traitMethodArities = new Map<string, number>()
  if (traitDecl?.item.body) {
    for (const member of parseItems(traitDecl.node.tokens, traitDecl.node.file, traitDecl.item.body[0] + 1, traitDecl.item.body[1])) {
      if (member.kind !== "fn" || !member.name) continue
      const dummy: CallableDecl = { path: traitPath + "::" + member.name, name: member.name, package: definer.name, ident: definer.ident, node: traitDecl.node, item: member }
      traitMethodArities.set(member.name, getSignature(index, dummy).params.length)
    }
  }
  const targetMethods = method ? [method] : [...traitMethodArities.keys()]
  const targetMethodSet = new Set(targetMethods)

  const prodImpls = index.impls.filter(impl => impl.traitPath === traitPath || (impl.traitCrate === definer.ident && impl.traitName === trait))
  const concreteImplTypes = new Map(prodImpls.map(impl => [impl.typePath, impl]))
  const concreteImplNames = new Set(prodImpls.map(impl => impl.typeName))

  const implMeta = new Map<ImplRecord, { role: string; mode: ImplMode }>()
  const delegations: ImplDelegation[] = []
  const delegationUnknowns: UnknownFinding[] = []
  for (const impl of prodImpls) {
    const role = impl.layer === "application" ? "composition" : impl.layer === "adapter" ? "provider" : impl.package === definer.name ? "definer" : "layer-violation"
    const { mode, methodBehaviors } = classifyImplMode(index, impl, traitPath, targetMethods)
    implMeta.set(impl, { role, mode })
    for (const m of targetMethods) {
      const mDecl = impl.methods.get(m)
      if (!mDecl) continue
      const trace = traceImplMethod(index, impl, mDecl, traitPath, role, mode, methodBehaviors.get(m) ?? "no-op")
      delegations.push(trace)
      delegationUnknowns.push(...trace.unknowns)
    }
  }

  const portMacros = new Set<string>()
  for (const [mName, defs] of index.macros) {
    for (const def of defs) {
      const mentionsTarget = def.tokens.some(tok => tok.kind === "ident" && targetMethodSet.has(tok.value))
      const mentionsTraitAndCalls = def.tokens.some(tok => tok.kind === "ident" && tok.value === trait) && macroMayInvokeMethods(def.tokens, targetMethodSet)
      if (mentionsTarget || mentionsTraitAndCalls) portMacros.add(mName + "!")
    }
  }

  const portTypePaths = new Set<string>([traitPath, ...concreteImplTypes.keys()])
  const callsByPackage = new Map<string, ConsumerCall[]>()
  const unresolvedByPackage = new Map<string, Location[]>()
  const consumerUnknowns: UnknownFinding[] = []
  const wiring: WiringSite[] = []
  const wiringKeys = new Set<string>()
  const addWiring = (site: WiringSite) => {
    const key = `${site.mode}|${site.package}|${site.implType}|${site.at.file}:${site.at.line}`
    if (!wiringKeys.has(key)) { wiringKeys.add(key); wiring.push(site) }
  }
  const addUnresolved = (pkg: string, at: Location, detail: string) => {
    const list = unresolvedByPackage.get(pkg) ?? []
    if (!list.some(loc => loc.file === at.file && loc.line === at.line)) {
      list.push(at)
      unresolvedByPackage.set(pkg, list)
    }
    consumerUnknowns.push({ kind: "unresolved-receiver", scope: "consumer", package: pkg, at, detail })
  }

  const fileNamesPortCache = new Map<string, boolean>()
  const fileNamesPort = (file: string, pkgName: string) => {
    const cached = fileNamesPortCache.get(file)
    if (cached !== undefined) return cached
    const yes = pkgName === definer.name || model.refs(file).refs.some(ref => namesTrait(ref) || (ref.chain.length > 0 && concreteImplNames.has(ref.chain.at(-1)!)))
    fileNamesPortCache.set(file, yes)
    return yes
  }

  for (const fn of index.callables) {
    if (!reach.has(fn.package) || !fn.item.body) continue
    if (fn.implRecord && prodImpls.includes(fn.implRecord)) continue
    const relevant = (tokens: RustToken[]) => tokens.some(tok => tok.kind === "ident" && (tok.value === trait || targetMethodSet.has(tok.value) || concreteImplNames.has(tok.value) || portMacros.has(tok.value + "!")))
    if (!relevant(fn.node.tokens.slice(fn.item.body[0], fn.item.body[1])) && !relevant(fn.node.tokens.slice(fn.item.head, fn.item.body[0]))) continue

    const body = getBody(fn)
    if (!body) {
      if (fn.unread) consumerUnknowns.push({ kind: "unreadable-body", scope: "consumer", package: fn.package, at: locateOffset(model, fn.node.file, fn.node.tokens[fn.item.head]?.offset ?? 0), detail: `cannot parse body of ${fn.path}: ${fn.unread}` })
      continue
    }

    const selfPath = fn.selfType?.kind === "named" ? fn.selfType.path : undefined
    const { sig, env } = buildEnv(index, fn, selfPath)
    const mentionsPortInFile = fileNamesPort(fn.node.file, fn.package)
    const enclosing = fn.selfType?.kind === "named" ? `${shortName(fn.selfType.path)}::${fn.name}` : fn.name

    const recordCall = (call: ConsumerCall) => {
      const list = callsByPackage.get(fn.package) ?? []
      if (!list.some(c => c.at.file === call.at.file && c.at.line === call.at.line && c.method === call.method)) callsByPackage.set(fn.package, [...list, call])
    }
    const wiringModeFor = (impl: ImplRecord, handed: boolean): WiringMode => {
      if (["compose_test", "compose_development", "compose"].includes(fn.name)) return "dev-or-fallback"
      if (!handed) return "built-not-handed-on"
      const mode = implMeta.get(impl)?.mode
      return mode === "no-op" ? (impl.package === definer.name ? "dev-or-fallback" : "no-op") : mode === "journal-only" ? "journal-only" : "real"
    }

    const exprUsesIdent = (e: Expr | undefined, name: string): boolean => {
      if (!e) return false
      let hit = false
      const scan = (node: Expr): void => {
        if (hit) return
        if (node.kind === "path" && node.segments.length === 1 && node.segments[0] === name) { hit = true; return }
        if (node.kind === "opaque" && node.inside && fn.node.tokens.slice(node.inside[0], node.inside[1]).some(t => t.kind === "ident" && t.value === name)) { hit = true; return }
        forEachChildExpr(node, scan)
      }
      scan(e)
      return hit
    }

    const walk = (expr: Expr, scope: Map<string, SimpleType>, handed = true): void => {
      if (expr.kind === "block") {
        const inner = new Map(scope)
        for (let i = 0; i < expr.statements.length; i += 1) {
          const st = expr.statements[i]!
          if (st.kind === "let") {
            const boundName = st.pattern.kind === "bind" ? st.pattern.name : undefined
            const usedLater = boundName !== undefined && (
              expr.statements.slice(i + 1).some(s => s.kind === "let" ? (exprUsesIdent(s.value, boundName) || exprUsesIdent(s.otherwise, boundName)) : exprUsesIdent(s.value, boundName)) ||
              exprUsesIdent(expr.tail, boundName)
            )
            const written = st.type ? parseTypeRange(index, fn.node, st.type[0], st.type[1], selfPath, sig.generics) : undefined
            if (st.value) walk(st.value, inner, boundName ? usedLater : true)
            if (st.otherwise) walk(st.otherwise, inner, true)
            const valType = st.value ? inferExprType(index, fn.node, selfPath, st.value, inner, sig.generics) : undefined
            bindPatternTypes(index, fn.node, selfPath, st.pattern, valType ?? written, inner)
          } else if (st.kind === "expr") {
            walk(st.value, inner, true)
          }
        }
        if (expr.tail) walk(expr.tail, inner, handed)
        return
      }
      if (expr.kind === "struct") {
        const impl = concreteImplTypes.get(resolveAlias(index, resolveInNode(index, fn.node, expr.offset, expr.segments, selfPath)))
        if (impl) addWiring({ mode: wiringModeFor(impl, handed), handedOn: handed, package: fn.package, enclosing, implType: impl.typeName, at: locateOffset(model, fn.node.file, expr.offset) })
        expr.fields.forEach(f => walk(f.value, scope, true))
        if (expr.base) walk(expr.base, scope, true)
        return
      }
      if (expr.kind === "path") {
        const resolved = resolveAlias(index, resolveInNode(index, fn.node, expr.offset, expr.segments, selfPath))
        const impl = concreteImplTypes.get(resolved)
        if (impl && index.decls.get(resolved)?.item.kind === "struct") {
          addWiring({ mode: wiringModeFor(impl, handed), handedOn: handed, package: fn.package, enclosing, implType: impl.typeName, at: locateOffset(model, fn.node.file, expr.offset) })
        }
        if (expr.segments.length >= 2 && targetMethodSet.has(expr.segments.at(-1)!)) {
          const ownerPath = resolveAlias(index, resolveInNode(index, fn.node, expr.offset, expr.segments.slice(0, -1), selfPath))
          if (ownerPath === traitPath || concreteImplTypes.has(ownerPath)) {
            consumerUnknowns.push({ kind: "boxed-closure", scope: "consumer", package: fn.package, at: locateOffset(model, fn.node.file, expr.offset), detail: `cannot follow method value ${expr.segments.join("::")} in ${fn.path}` })
          }
        }
        return
      }
      if (expr.kind === "opaque") {
        if (expr.inside) {
          const insideTokens = fn.node.tokens.slice(expr.inside[0], expr.inside[1])
          const mentionsPortMethod = insideTokens.some((tok, idx) =>
            tok.kind === "ident" && targetMethodSet.has(tok.value) &&
            (insideTokens[idx - 1]?.value === "." || insideTokens[idx - 1]?.value === "::" || insideTokens[idx + 1]?.value === "("),
          )
          const touches = mentionsPortMethod || insideTokens.some(tok =>
            tok.kind === "ident" && (tok.value === trait || concreteImplNames.has(tok.value) || typeMentionsPath(scope.get(tok.value), portTypePaths)),
          )
          if (portMacros.has(expr.text) || mentionsPortMethod || (!SAFE_PURE_MACROS.has(expr.text) && touches)) {
            consumerUnknowns.push({ kind: "macro", scope: "consumer", package: fn.package, at: locateOffset(model, fn.node.file, expr.offset), detail: `cannot follow macro ${expr.text} touching ${trait} in ${fn.path}` })
          }
        }
        expr.parts.forEach(p => walk(p, scope, true))
        return
      }
      if (expr.kind === "call") {
        expr.args.forEach(a => walk(a, scope, handed))
        const at = locateOffset(model, fn.node.file, expr.offset)
        const argHasPort = () => expr.args.some(arg => typeMentionsPath(inferExprType(index, fn.node, selfPath, arg, scope, sig.generics), portTypePaths))
        if (expr.callee.kind !== "path") {
          walk(expr.callee, scope, true)
          const ct = inferExprType(index, fn.node, selfPath, expr.callee, scope, sig.generics)
          if ((isDynamicFn(ct) && (argHasPort() || typeMentionsPath(ct, portTypePaths))) || argHasPort()) {
            consumerUnknowns.push({ kind: "boxed-closure", scope: "consumer", package: fn.package, at, detail: `cannot follow indirect/boxed closure call involving ${trait} in ${fn.path}` })
          }
          return
        }
        if (expr.callee.segments.length === 1 && scope.has(expr.callee.segments[0]!)) {
          const ct = scope.get(expr.callee.segments[0]!)
          if ((isDynamicFn(ct) && (argHasPort() || typeMentionsPath(ct, portTypePaths))) || ((isFnLike(ct) || !ct || ct.kind === "open") && argHasPort())) {
            consumerUnknowns.push({ kind: "boxed-closure", scope: "consumer", package: fn.package, at, detail: `cannot follow call through closure/value \`${expr.callee.segments[0]!}\` involving ${trait} in ${fn.path}` })
          }
          return
        }
        const segs = expr.callee.segments
        const last = segs.at(-1)!
        const resolved = resolveAlias(index, resolveInNode(index, fn.node, expr.callee.offset, segs, selfPath))
        const tupleImpl = concreteImplTypes.get(resolved)
        if (tupleImpl && index.decls.get(resolved)?.item.kind === "struct") {
          const allNone = handed && expr.args.length > 0 && expr.args.every(a => a.kind === "path" && a.segments.at(-1) === "None")
          const mode: WiringMode = allNone ? (tupleImpl.package === definer.name ? "dev-or-fallback" : "no-op") : wiringModeFor(tupleImpl, handed)
          addWiring({ mode, handedOn: handed, package: fn.package, enclosing, implType: tupleImpl.typeName, at })
          return
        }
        const ownerPath = resolveAlias(index, resolved.split("::").slice(0, -1).join("::"))
        const implCtor = concreteImplTypes.get(ownerPath)
        if (implCtor && (last === "new" || last === "open" || !targetMethodSet.has(last))) {
          addWiring({ mode: wiringModeFor(implCtor, handed), handedOn: handed, package: fn.package, enclosing, implType: implCtor.typeName, at })
          return
        }
        if (targetMethodSet.has(last)) {
          if (ownerPath === traitPath) recordCall({ method: last, caller: fn.path, via: "trait", receiverType: trait, at })
          else if (implCtor && !(index.methodsByType.get(ownerPath)?.get(last) ?? []).some(x => !x.implRecord?.traitPath)) {
            recordCall({ method: last, caller: fn.path, via: "concrete", receiverType: implCtor.typeName, at })
          }
        }
        return
      }
      if (expr.kind === "method") {
        walk(expr.receiver, scope, true)
        expr.args.forEach(a => walk(a, scope, handed))
        const m = expr.name
        if (!targetMethodSet.has(m)) return
        const at = locateOffset(model, fn.node.file, expr.offset)
        const expectedArity = traitMethodArities.get(m)
        const unwrapOpen = (t: SimpleType | undefined): SimpleType | undefined => (t?.kind === "open" && t.bound ? unwrapOpen(bareType(t.bound)) : t)
        const effective = unwrapOpen(bareType(inferExprType(index, fn.node, selfPath, expr.receiver, scope, sig.generics)))
        if (effective?.kind === "named") {
          if (effective.path === traitPath) {
            if (mentionsPortInFile) recordCall({ method: m, caller: fn.path, via: "trait", receiverType: trait, at })
            else addUnresolved(fn.package, at, `${fn.package} calls ${m} without naming ${trait} in ${at.file}:${at.line}`)
            return
          }
          const implTarget = concreteImplTypes.get(effective.path)
          if (implTarget) {
            if (!(index.methodsByType.get(effective.path)?.get(m) ?? []).some(x => !x.implRecord?.traitPath)) {
              if (mentionsPortInFile) recordCall({ method: m, caller: fn.path, via: "concrete", receiverType: implTarget.typeName, at })
              else addUnresolved(fn.package, at, `${fn.package} calls ${m} on ${implTarget.typeName} without naming ${trait} in ${at.file}:${at.line}`)
            }
            return
          }
          if (STD_NON_PORT_TYPES.has(shortName(effective.path)) || SCALARS.test(shortName(effective.path)) || index.decls.has(effective.path)) return
        }
        if (expectedArity !== undefined && expr.args.length !== expectedArity) return
        if (GENERIC_METHOD_NAMES.has(m) && !mentionsPortInFile) {
          const argType = expr.args[0] ? bareType(inferExprType(index, fn.node, selfPath, expr.args[0], scope, sig.generics)) : undefined
          if ((argType?.kind === "named" && index.decls.has(argType.path)) || expr.args[0]?.kind === "struct") return
          if (expr.args[0]?.kind === "path" && expr.args[0].segments.length >= 2 && expr.args[0].segments[0] !== definer.ident) return
          if (expr.receiver.kind === "path" && expr.receiver.segments.length === 1 && ["page", "view", "options"].includes(expr.receiver.segments[0]!)) return
        }
        addUnresolved(fn.package, at, `${fn.package} calls ${m} on unresolved receiver in ${fn.path}`)
        return
      }
      walkSubExprs(expr, walk, index, fn, selfPath, scope, sig.generics)
    }

    walk(body, env)
  }

  for (const [ident, roots] of index.rootsByIdent) {
    const pkg = index.pkgByIdent.get(ident)!
    if (!reach.has(pkg.name)) continue
    for (const root of roots) {
      for (const node of walkModules(root)) {
        for (const item of node.items) {
          if (item.kind !== "macro-call" || !item.name || SAFE_PURE_MACROS.has(item.name + "!") || item.name === "use_cases" || item.name === "bitflags") continue
          const mTokens = node.tokens.slice(item.head, item.end)
          const defs = index.macros.get(item.name)
          if (defs?.length && !defs.some(d => macroMayInvokeMethods(d.tokens, targetMethodSet))) continue
          const mentionsMethod = mTokens.some(t => t.kind === "ident" && targetMethodSet.has(t.value))
          const mentionsThisTrait = mTokens.some((t, idx) => {
            if (t.kind !== "ident" || t.value !== trait) return false
            const segs = [t.value]
            for (let back = idx - 2; back >= 0 && mTokens[back + 1]?.value === "::" && mTokens[back]?.kind === "ident"; back -= 2) segs.unshift(mTokens[back]!.value)
            const resolved = resolveInNode(index, node, t.offset ?? 0, segs)
            return resolved === traitPath || (crateIdentOf(resolved) === definer.ident && shortName(resolved) === trait)
          })
          if (portMacros.has(item.name + "!") || mentionsMethod || mentionsThisTrait) {
            consumerUnknowns.push({ kind: "macro", scope: "consumer", package: pkg.name, at: locateOffset(model, node.file, node.tokens[item.head]?.offset ?? 0), detail: `cannot follow top-level macro ${item.name}! touching ${trait} in ${node.file}` })
          }
        }
      }
    }
  }

  const builtNotHandedOnly = new Set(wiring.filter(w => !w.handedOn).map(w => w.implType).filter(t => !wiring.some(w => w.implType === t && w.handedOn && w.mode !== "no-op")))
  const dedupedWriters = new Map<string, FinalWriteTarget>()
  for (const d of delegations) {
    if (builtNotHandedOnly.has(d.type)) continue
    for (const w of d.writes) {
      const key = `${w.package}|${w.type}|${w.storageKind}|${w.binding}|${w.path ?? w.layoutKey ?? ""}`
      const existing = dedupedWriters.get(key)
      if (!existing) dedupedWriters.set(key, { ...w, via: [...w.via] })
      else for (const v of w.via) if (!existing.via.includes(v)) existing.via.push(v)
    }
  }
  const finalWriteTargets = [...dedupedWriters.values()]

  const conflicts: SecondWriterConflict[] = []
  const allFileWriters = finalWriteTargets.some(w => w.storageKind === "file") ? collectWorkspaceFileWriters(index) : []
  const targetsByPath = new Map<string, { layoutKey?: string; writers: Map<string, { package: string; type: string; method: string; at: Location }> }>()
  const addTargetWriter = (targetKey: string, layoutKey: string | undefined, w: { package: string; type: string; method: string; at: Location }) => {
    const entry = targetsByPath.get(targetKey) ?? { layoutKey, writers: new Map() }
    targetsByPath.set(targetKey, entry)
    const ownerKey = `${w.package}::${w.type}`
    if (!entry.writers.has(ownerKey)) entry.writers.set(ownerKey, w)
  }
  for (const w of finalWriteTargets) {
    if (w.storageKind === "file" && (w.path ?? w.layoutKey)) {
      const logicalType = w.type === "DocumentFile"
        ? (w.via[0]?.split(" -> ").slice(-2, -1)[0]?.split("::")[0] ?? w.type)
        : w.type
      addTargetWriter((w.path ?? w.layoutKey)!, w.layoutKey, { package: w.package, type: logicalType, method: w.method, at: w.at })
    }
  }
  for (const fw of allFileWriters) {
    const targetKey = fw.path ?? fw.layoutKey
    if (targetKey && targetsByPath.has(targetKey)) addTargetWriter(targetKey, fw.layoutKey, { package: fw.package, type: fw.type, method: fw.method, at: fw.at })
  }
  for (const [target, info] of targetsByPath) if (info.writers.size > 1) conflicts.push({ target, layoutKey: info.layoutKey, writers: [...info.writers.values()] })

  const delegatedProviderMap = new Map<string, DelegatedProvider>()
  for (const d of delegations) {
    if (d.role !== "composition" || (d.mode !== "real" && d.mode !== "journal-only")) continue
    for (const w of d.writes) {
      const pkg = model.packages.get(w.package)
      if (pkg?.layer !== "adapter" || ["DocumentFile", "PolicyDocument", "io", "layout"].includes(w.type)) continue
      const key = `${w.package}::${w.type}`
      const existing = delegatedProviderMap.get(key)
      if (!existing) delegatedProviderMap.set(key, { package: w.package, layer: pkg.layer, type: w.type, via: [...w.via], at: w.at })
      else for (const v of w.via) if (!existing.via.includes(v)) existing.via.push(v)
    }
    for (const hop of d.hops) {
      const pkg = model.packages.get(hop.package)
      if (pkg?.layer !== "adapter") continue
      const hopOwner = hop.to.split("::").slice(0, -1).join("::")
      const hopFn = index.callableByPath.get(hop.to) ?? index.methodsByType.get(hopOwner)?.get(hop.to.split("::").at(-1)!)?.[0]
      if (hop.kind === "call" && hopFn && !getSignature(index, hopFn).hasSelf) continue
      const hopType = shortName(hopOwner)
      if (["DocumentFile", "PolicyDocument", "io", "layout"].includes(hopType)) continue
      const key = `${hop.package}::${hopType}`
      if (!delegatedProviderMap.has(key)) delegatedProviderMap.set(key, { package: hop.package, layer: pkg.layer, type: hopType, via: [`${d.type}::${d.method} -> ${hop.to}`], at: hop.at })
    }
  }

  const uniqueConsumerUnknowns = dedupeUnknowns(consumerUnknowns)
  const uniqueDelegationUnknowns = dedupeUnknowns(delegationUnknowns)
  return {
    traitPath, targetMethods, callsByPackage, unresolvedByPackage, wiring, delegations,
    prodImpls: prodImpls.map(impl => ({ package: impl.package, layer: impl.layer, type: impl.typeName, ...implMeta.get(impl)!, at: impl.at })),
    delegatedProviders: [...delegatedProviderMap.values()],
    finalWriters: {
      kind: (uniqueDelegationUnknowns.length > 0 ? "unknown" : finalWriteTargets.length > 0 ? "writes" : "none") as "writes" | "none" | "unknown",
      targets: finalWriteTargets, conflicts, compared: { file: true, sqlite: "not-compared" as const },
    },
    unknowns: dedupeUnknowns([...uniqueConsumerUnknowns, ...uniqueDelegationUnknowns]),
    consumerUnknowns: uniqueConsumerUnknowns, delegationUnknowns: uniqueDelegationUnknowns,
  }
}
