// The functions of a module as syntax trees, and what lies below an expression: what G5 and G8 look through.
import type { RustToken } from "./rules"
import { type Expr, type Pattern, readBody, readParams, readValue } from "./rust-expr"
import { implHeader, type ModuleNode, parseItems, type RustItem } from "./rust-items"

export type Func = { name: string; node: ModuleNode; item: RustItem; body?: Expr; unread?: string; owner?: string }
export type Arm = { pattern: Pattern; guard?: Expr; body: Expr }

function isExpr(value: unknown): value is Expr {
  return !!value && typeof value === "object" && "kind" in value && "offset" in value
}
/** `expr` and everything below it. */
export function* below(expr: Expr): Generator<Expr> {
  const queue: unknown[] = [expr]
  for (const next of queue) {
    if (Array.isArray(next)) queue.push(...next)
    else if (next && typeof next === "object") {
      if (isExpr(next)) yield next
      queue.push(...Object.values(next))
    }
  }
}
/** Every arm at or below `expr`: of a `match`, an `if let`, a `let … else` and a `matches!`. */
export function armsOf(expr: Expr): Arm[] {
  const found: Arm[] = []
  for (const node of below(expr)) {
    if (node.kind === "match") found.push(...node.arms)
    if (node.kind === "if") {
      for (const part of below(node.condition)) if (part.kind === "test") found.push({ pattern: part.pattern, body: node.then })
    }
    if (node.kind === "block") {
      for (const [idx, step] of node.statements.entries()) {
        if (step.kind !== "let" || !step.otherwise) continue
        // What follows `let P = value else { … };` runs for `P` only.
        const rest: Expr = { kind: "block", offset: step.value?.offset ?? node.offset, statements: node.statements.slice(idx + 1), tail: node.tail }
        found.push({ pattern: step.pattern, body: rest })
      }
    }
  }
  return found
}
export function pathsOf(pattern: Pattern): string[][] {
  if (pattern.kind === "path") return [pattern.segments]
  if (pattern.kind === "variant") return [pattern.segments, ...pattern.items.flatMap(pathsOf)]
  if (pattern.kind === "struct") return [pattern.segments, ...pattern.fields.flatMap(field => pathsOf(field.pattern))]
  if (pattern.kind === "tuple" || pattern.kind === "or") return pattern.items.flatMap(pathsOf)
  return pattern.kind === "bind" && pattern.inner ? pathsOf(pattern.inner) : []
}

/** `body` with what its `vec![…]` and `nodes![…]` hold, which the reader leaves unread: most of a page is drawn in them. */
function withLists(tokens: RustToken[], body: Expr) {
  for (const expr of below(body)) {
    if (expr.kind !== "opaque" || !["vec!", "nodes!"].includes(expr.text) || expr.parts.length) continue
    const open = tokens.findIndex(tok => tok.offset === expr.offset) + 2
    let end = open
    for (let depth = 0; end < tokens.length; end += 1) {
      if (tokens[end]!.kind !== "punct") continue
      if (tokens[end]!.value === "[") depth += 1
      if (tokens[end]!.value === "]" && (depth -= 1) === 0) break
    }
    expr.parts = [readValue(tokens, open, end + 1)]
  }
  return body
}

/** Every function of a module, those of its `impl` blocks and traits included. */
export function functionsOf(node: ModuleNode): Func[] {
  const found: Func[] = []
  const visit = (items: RustItem[], owner?: string) => {
    for (const item of items) {
      if ((item.kind === "impl" || item.kind === "trait") && item.body) {
        const type = item.kind === "impl" ? implHeader(node.tokens, item).selfType.at(-1) : item.name
        visit(parseItems(node.tokens, node.file, item.body[0] + 1, item.body[1]), type)
      }
      if (item.kind !== "fn" || !item.name || !item.body) continue
      const one: Func = { name: item.name, node, item, owner }
      try {
        one.body = withLists(node.tokens, readBody(node.tokens, ...item.body))
      } catch (error) {
        one.unread = (error as Error).message
      }
      found.push(one)
    }
  }
  visit(node.items)
  return found
}

/** The expressions directly below `expr`; patterns and the names of fields are passed over. */
export function partsOf(expr: Expr): Expr[] {
  const found: Expr[] = []
  const queue: unknown[] = Object.values(expr)
  for (const next of queue) {
    if (Array.isArray(next)) queue.push(...next)
    else if (isExpr(next)) found.push(next)
    else if (next && typeof next === "object") queue.push(...Object.values(next))
  }
  return found
}

/** The parameters of a function by name; the last one of an input handler is the focused key. */
export function paramsOf(one: Func) {
  const { tokens } = one.node
  let open = one.item.head + 2
  // `fn f<F: Fn(u8)>(done: F)`: the first bracket behind the generics.
  for (let depth = 0; open < one.item.body![0] && (depth > 0 || tokens[open]!.value !== "("); open += 1) {
    if (tokens[open]!.value === "<") depth += 1
    if (tokens[open]!.value === ">" && tokens[open - 1]!.value !== "-") depth -= 1
  }
  let depth = 0
  for (let idx = open; idx < one.item.body![0]; idx += 1) {
    if (tokens[idx]!.value === "(") depth += 1
    if (tokens[idx]!.value === ")" && (depth -= 1) === 0) return readParams(tokens, open, idx)
  }
  return []
}

/** A value given to a name, or to the member `fields` names below it, after it was bound; without a value it was lent out to be changed. */
type Write = { order: number; loops: Expr[]; fields: string[]; value?: Expr }
/** What a name stands for: a `let` with its value, the parameter `param`, or a part some other pattern took out of `value`. */
export type Binding = { kind: "let" | "param" | "part"; value?: Expr; param?: number; loops: Expr[]; writes: Write[] }
/** A name where it is read, with what it stands for there and what may have been written to it by then. */
export type Use = { binding: Binding; writes: Write[] }

function boundIn(pattern: Pattern): string[] {
  if (pattern.kind === "bind") return [pattern.name, ...(pattern.inner ? boundIn(pattern.inner) : [])]
  if (pattern.kind === "struct") return pattern.fields.flatMap(field => boundIn(field.pattern))
  return pattern.kind === "variant" || pattern.kind === "tuple" || pattern.kind === "or" ? pattern.items.flatMap(boundIn) : []
}
/** `a.b.c` as the name `a` and the members behind it. */
function placeOf(expr: Expr): { name: Expr & { kind: "path" }; fields: string[] } | undefined {
  if (expr.kind === "path") return { name: expr, fields: [] }
  const place = expr.kind === "field" ? placeOf(expr.receiver) : undefined
  return place && expr.kind === "field" ? { name: place.name, fields: [...place.fields, expr.name] } : undefined
}

/** Every name read in the body of `one`. A write counts from where it stands, and in a loop for the next round too. */
export function usesOf(one: Func): Map<Expr, Use> {
  type Scope = Map<string, Binding>
  const found = new Map<Expr, { binding: Binding; order: number; loops: Expr[] }>()
  let order = 0
  const add = (scope: Scope, pattern: Pattern, binding: Omit<Binding, "writes">) => {
    for (const name of boundIn(pattern)) scope.set(name, { ...binding, writes: [] })
  }
  const write = (target: Expr, scope: Scope, loops: Expr[], value?: Expr) => {
    const place = placeOf(target)
    if (place?.name.segments.length === 1) scope.get(place.name.segments[0]!)?.writes.push({ order: order += 1, loops, fields: place.fields, value })
  }
  /** `let P = value && …`: what a condition binds holds in the rest of it and in the body. */
  const condition = (expr: Expr, scope: Scope, loops: Expr[]) => {
    if (expr.kind === "opaque" && expr.text === "&&") return expr.parts.forEach(part => condition(part, scope, loops))
    visit(expr, scope, loops)
    if (expr.kind === "test") add(scope, expr.pattern, { kind: "part", loops })
  }
  const visit = (expr: Expr, scope: Scope, loops: Expr[]): void => {
    if (expr.kind === "block") {
      const inner = new Map(scope)
      for (const step of expr.statements) {
        if (step.kind === "expr") visit(step.value, inner, loops)
        if (step.kind !== "let") continue
        if (step.value) visit(step.value, inner, loops)
        if (step.otherwise) visit(step.otherwise, inner, loops)
        const whole = step.pattern.kind === "bind" && !step.pattern.inner
        add(inner, step.pattern, { kind: whole ? "let" : "part", value: step.value, loops })
      }
      if (expr.tail) visit(expr.tail, inner, loops)
    } else if (expr.kind === "closure") {
      const inner = new Map(scope)
      for (const param of expr.params) add(inner, param, { kind: "part", loops })
      visit(expr.body, inner, loops)
    } else if (expr.kind === "match") {
      visit(expr.scrutinee, scope, loops)
      for (const arm of expr.arms) {
        const inner = new Map(scope)
        add(inner, arm.pattern, { kind: "part", loops })
        if (arm.guard) condition(arm.guard, inner, loops)
        visit(arm.body, inner, loops)
      }
    } else if (expr.kind === "if") {
      const inner = new Map(scope)
      condition(expr.condition, inner, loops)
      visit(expr.then, inner, loops)
      if (expr.otherwise) visit(expr.otherwise, scope, loops)
    } else if (expr.kind === "loop") {
      const inner = new Map(scope)
      const within = [...loops, expr]
      for (const part of expr.parts) condition(part, inner, within)
      if (expr.pattern) add(inner, expr.pattern, { kind: "part", loops: within })
      visit(expr.body, inner, within)
    } else {
      const binding = expr.kind === "path" && expr.segments.length === 1 ? scope.get(expr.segments[0]!) : undefined
      if (binding) found.set(expr, { binding, order: order += 1, loops })
      for (const part of partsOf(expr)) visit(part, scope, loops)
      if (expr.kind === "assign") write(expr.target, scope, loops, expr.value)
      if (expr.kind === "lend") write(expr.value, scope, loops)
    }
  }
  const params: Scope = new Map()
  for (const [param, name] of paramsOf(one).entries()) if (name !== "self") params.set(name, { kind: "param", param, loops: [], writes: [] })
  if (one.body) visit(one.body, params, [])
  return new Map([...found].map(([expr, { binding, order, loops }]) => {
    const again = loops.filter(loop => !binding.loops.includes(loop))
    return [expr, { binding, writes: binding.writes.filter(write => write.order < order || write.loops.some(loop => again.includes(loop))) }]
  }))
}
