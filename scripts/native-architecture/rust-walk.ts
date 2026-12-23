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

/** `body` with what its `vec![…]` hold, which the reader leaves unread: most of a page is drawn in them. */
function withLists(tokens: RustToken[], body: Expr) {
  for (const expr of below(body)) {
    if (expr.kind !== "opaque" || expr.text !== "vec!" || expr.parts.length) continue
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
