// G8 (ADR-057#ui, ADR-063#entry, plan.md G8): every action a product page offers does something, and a test takes each
// product entry, the input method, the keyboard, the screen reader tree, a second window and a fault through the real
// window. Three parts:
// - feature-action: each variant of the seven `FeatureAction` enums has an arm that acts on it, and no arm answers an
//   action, or a choice inside one, with `HostError::NotConnected`. An answer that depends on the state (an adapter that
//   is not there) stays allowed; one that only depends on what the user pressed does not.
// - accessible-view, input-route: the pages are built of keyed `Node`s, and the window hands keys and input method
//   events to the page in front without touching a file or the network itself.
// - gate-test, proof: the test target is registered, runs by default, skips nothing, and each part of PROOFS has a test
//   of its own in it.
// It reads tokens and small syntax trees, not types: a call is followed by its name. What it cannot read is reported.
import assert from "node:assert/strict"
import { loadCrates, rustIdent } from "./g5"
import { type GateTest, readGateTests } from "./gate-tests"
import {
  type checkPolicy,
  collectUseAliases,
  expandUseBindings,
  isDirectIoModule,
  lexRust,
  resolveAliases,
  type RustToken,
} from "./rules"
import { type Expr, type Pattern, readBody } from "./rust-expr"
import { implHeader, lineOf, type ModuleNode, parseItems, pathResolver, type RustItem, walkModules } from "./rust-items"

export type G8Rule = "feature-action" | "accessible-view" | "input-route" | "gate-test" | "proof"
export type G8Violation = { rule: G8Rule; subject: string; location: string; message: string }
/** The test target that proves the entries, and its file below the native workspace. */
export type G8Gate = { target: string; file: string }

export const G8_GATE: G8Gate = {
  target: "c5_product_entrypoints_g8",
  file: "tests/integration/c5_product_entrypoints_g8.rs",
}
/** The product entries: the feature crate `feature-<area>` and the `Surface` its page is opened on. */
export const PRODUCT_ENTRIES = {
  account: "Account",
  models: "Models",
  conversation: "Conversation",
  workspace: "Workspace",
  customization: "Customization",
  automation: "Automations",
  settings: "Settings",
} as const

const ACTION = "FeatureAction"
/** The parts of the application crate a press, a key or an input method event runs through on the UI thread. */
const FRAME_PATH = /\/src\/(?:shell|windows|commands|navigation)\.rs$|\/src\/(?:application|bindings)(?:\/|\.rs$)/

/** What one proof has to show. `words` lists groups of names, one of each group; `asserts` the same for the test's own
 *  assertions, each group in an assertion of its own. */
type Proof = {
  subject: string
  settles: string
  words: string[][]
  asserts: string[][]
  text?: RegExp
  windows?: number
}
/** A real window: `WindowShell::headless`, or the helper of the test support that calls it. */
const WINDOW = ["headless", "runtime"]
const INPUT = ["press", "press_only", "pointer_down", "tab_to", "key", "type_text", "ime"]
/** The narrow ones first: what is left over names the page that lost its test. */
const PROOFS: Proof[] = [
  {
    subject: "chinese-input-method", settles: "a Chinese composition is shown, committed and withdrawn in a real window",
    words: [WINDOW, ["Ime::Preedit"], ["Ime::Commit"]], asserts: [[], [], []], text: /[\u4e00-\u9fff]/,
  },
  {
    subject: "keyboard-and-screen-reader", settles: "the keyboard reaches the controls and the published tree names them",
    words: [WINDOW, ["tab_to", "Key::Tab"], ["accessibility_tree", "a11y_node"]], asserts: [["role"], ["label"]],
  },
  {
    subject: "window-isolation", settles: "what one window does leaves the other as it was",
    words: [WINDOW, INPUT], asserts: [[], []], windows: 2,
  },
  {
    subject: "fault-feedback", settles: "a fault is said in the window it happened in",
    words: [WINDOW], asserts: [["Alert", "job_error", "WINDOW_ERROR_KEY"]],
  },
  ...Object.entries(PRODUCT_ENTRIES).map(([area, surface]): Proof => ({
    subject: area + "-entry", settles: "the " + area + " page is opened in a real window and used from it",
    words: [WINDOW, INPUT, ["Surface::" + surface]], asserts: [[]],
  })),
]

type Func = { name: string; node: ModuleNode; item: RustItem; body?: Expr; unread?: string; owner?: string }
type Arm = { pattern: Pattern; guard?: Expr; body: Expr }
type Variant = { name: string; offset: number }

function isExpr(value: unknown): value is Expr {
  return !!value && typeof value === "object" && "kind" in value && "offset" in value
}
/** `expr` and everything below it. */
function* below(expr: Expr): Generator<Expr> {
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
function armsOf(expr: Expr): Arm[] {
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
function pathsOf(pattern: Pattern): string[][] {
  if (pattern.kind === "path") return [pattern.segments]
  if (pattern.kind === "variant") return [pattern.segments, ...pattern.items.flatMap(pathsOf)]
  if (pattern.kind === "struct") return [pattern.segments, ...pattern.fields.flatMap(field => pathsOf(field.pattern))]
  if (pattern.kind === "tuple" || pattern.kind === "or") return pattern.items.flatMap(pathsOf)
  return pattern.kind === "bind" && pattern.inner ? pathsOf(pattern.inner) : []
}

/** Every function of a module, those of its `impl` blocks and traits included. */
function functionsOf(node: ModuleNode): Func[] {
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
        one.body = readBody(node.tokens, ...item.body)
      } catch (error) {
        one.unread = (error as Error).message
      }
      found.push(one)
    }
  }
  visit(node.items)
  return found
}

/** The variants of an enum; attributes and the data of a variant are passed over. */
function variantsOf(tokens: RustToken[], item: RustItem): Variant[] {
  const found: Variant[] = []
  if (!item.body) return found
  let depth = 0
  for (let idx = item.body[0] + 1; idx < item.body[1]; idx += 1) {
    const tok = tokens[idx]!
    if (tok.kind === "punct" && ["(", "[", "{"].includes(tok.value)) depth += 1
    else if (tok.kind === "punct" && [")", "]", "}"].includes(tok.value)) depth -= 1
    else if (depth === 0 && tok.kind === "ident" && (idx === item.body[0] + 1 || [",", "]"].includes(tokens[idx - 1]!.value))) {
      found.push({ name: tok.value, offset: tok.offset ?? 0 })
    }
  }
  return found
}

/** The identifiers of `[from, to)` with everything `::` joins to them, as segments. */
function* chainsIn(tokens: RustToken[], from: number, to: number): Generator<{ path: string[]; at: number; end: number }> {
  for (let idx = from; idx < to; idx += 1) {
    if (tokens[idx]!.kind !== "ident") continue
    const path = [tokens[idx]!.value]
    let end = idx + 1
    for (; tokens[end]?.value === "::" && tokens[end + 1]?.kind === "ident"; end += 2) path.push(tokens[end + 1]!.value)
    yield { path, at: idx, end }
    idx = end - 1
  }
}

/** Whether nothing happens in `expr`: an empty block, or an answer that says neither what was done nor what failed. */
function isInert(expr: Expr | undefined): boolean {
  if (!expr) return true
  if (expr.kind === "return") return isInert(expr.value)
  if (expr.kind === "block") return expr.statements.every(step => step.kind === "expr" && isInert(step.value)) && isInert(expr.tail)
  if (expr.kind === "tuple") return expr.items.length === 0
  if (expr.kind === "path") return expr.segments.length === 1 && ["false", "true", "None"].includes(expr.segments[0]!)
  return expr.kind === "call" && expr.callee.kind === "path" && expr.callee.segments.at(-1) === "Ok" && expr.args.every(isInert)
}

/** The `wants` that stay without one of the `offers` when every offer serves one want at most. */
function unserved<Want, Offer>(wants: Want[], offers: Offer[], fits: (want: Want, offer: Offer) => boolean) {
  const served = new Map<Offer, Want>()
  const serve = (want: Want, tried: Set<Offer>): boolean => offers.some(offer => {
    if (tried.has(offer) || !fits(want, offer)) return false
    tried.add(offer)
    const other = served.get(offer)
    if (other !== undefined && !serve(other, tried)) return false
    served.set(offer, want)
    return true
  })
  return wants.filter(want => !serve(want, new Set()))
}

export function collectG8Violations(
  files: Map<string, string>,
  rules: Pick<ReturnType<typeof checkPolicy>, "layers">,
  gate: G8Gate = G8_GATE,
): { violations: G8Violation[]; actions: number; tests: number } {
  const violations: G8Violation[] = []
  const crates = loadCrates(files, rules.layers)
  const app = [...crates.values()].find(crate => crate.layer === "application")
  assert(app, "G8 the workspace has no application crate")
  const at = (file: string, offset?: number) => file + ":" + lineOf(files.get(file) ?? "", offset)
  const report = (rule: G8Rule, subject: string, location: string, message: string) =>
    violations.push({ rule, subject, location, message: "G8 " + location + ": " + rule + ": " + message })

  const resolve = pathResolver([...crates.values()].map(crate => ({ ident: rustIdent(crate.name), roots: crate.roots })))
  /** `path` as the last two names of its definition, with the crate it is defined in. */
  const placed = (file: string, offset: number, path: string[]) => {
    const found = resolve(file, offset, path)
    return found && found.length > 1 ? { crate: found[0]!, type: found.at(-2)!, name: found.at(-1)!, path: found } : undefined
  }
  const appFunctions = walkModules(app.root).flatMap(functionsOf)
  const place = (one: Func) => at(one.node.file, one.node.tokens[one.item.head]?.offset)

  // ── what answers NotConnected whatever the state is ──
  const isNotConnected = (file: string, expr: Expr): boolean => {
    if (expr.kind !== "call" || expr.callee.kind !== "path" || expr.callee.segments.at(-1) !== "NotConnected") return false
    const found = placed(file, expr.offset, expr.callee.segments)
    return (found?.type ?? expr.callee.segments.at(-2)) === "HostError" || expr.callee.segments[0] === "Self"
  }
  /** The functions of the application that always answer it: calling one is answering it. */
  const refusers = new Set<string>()
  const refuses = (file: string, expr: Expr | undefined): boolean => {
    if (!expr) return false
    if (isNotConnected(file, expr)) return true
    if (expr.kind === "return" || expr.kind === "try") return refuses(file, expr.value)
    if (expr.kind === "method") return refusers.has(expr.name) || refuses(file, expr.receiver)
    if (expr.kind === "call") {
      const name = expr.callee.kind === "path" ? expr.callee.segments.at(-1)! : ""
      return refusers.has(name) || (["Err", "Some"].includes(name) && expr.args.some(arg => refuses(file, arg)))
    }
    if (expr.kind === "if") return refuses(file, expr.then) && refuses(file, expr.otherwise)
    if (expr.kind === "match") return expr.arms.length > 0 && expr.arms.every(arm => refuses(file, arm.body))
    if (expr.kind !== "block") return false
    const leaves = (step: Expr) => (step.kind === "return" || step.kind === "try" || step.kind === "if" || step.kind === "match") && refuses(file, step)
    return refuses(file, expr.tail) || expr.statements.some(step => step.kind !== "use" && !!step.value && leaves(step.value))
  }
  const byName = Map.groupBy(appFunctions, one => one.name)
  for (let before = -1; before !== refusers.size;) {
    before = refusers.size
    for (const [name, all] of byName) if (all.every(one => one.body && refuses(one.node.file, one.body))) refusers.add(name)
  }

  // ── the actions of the seven pages ──
  const inApplication = (one: Func) => one.node.path[0] === "application"
  let actions = 0
  for (const area of Object.keys(PRODUCT_ENTRIES)) {
    const crate = crates.get("feature-" + area)
    const ident = rustIdent("feature-" + area)
    if (!crate) {
      report("feature-action", area, "Cargo.toml", "the workspace has no feature-" + area)
      continue
    }
    const modules = walkModules(crate.root)
    const owner = modules.find(node => node.items.some(item => item.kind === "enum" && item.name === ACTION))
    const item = owner?.items.find(item => item.kind === "enum" && item.name === ACTION)
    if (!owner || !item) {
      report("feature-action", area, crate.root.file, "feature-" + area + " declares no " + ACTION)
      continue
    }
    const isAction = (file: string, offset: number, path: string[]) => {
      const found = resolve(file, offset, path)
      return found?.[0] === ident && found.at(-1) === ACTION
    }
    /** The functions that are handed an action of this page, with the name each knows it by. */
    const taking = appFunctions.flatMap(one => {
      const { tokens, file } = one.node
      for (const { path, at: idx } of chainsIn(tokens, one.item.head, one.item.body![0])) {
        if (!isAction(file, tokens[idx]!.offset ?? 0, path)) continue
        let colon = idx - 1
        while (tokens[colon]?.value === "&" || tokens[colon]?.value === "mut") colon -= 1
        if (tokens[colon]?.value === ":" && tokens[colon - 1]?.kind === "ident") return [{ one, name: tokens[colon - 1]!.value }]
      }
      return []
    })
    const dispatchers = taking.filter(({ one }) => inApplication(one))
    const home = dispatchers[0] ? place(dispatchers[0].one) : app.root.file
    if (!dispatchers.length) report("feature-action", area, home, "no use case of the application takes the actions of feature-" + area)

    // An unread body proves nothing about the actions it takes.
    for (const { one } of taking) if (one.unread) report("feature-action", area, place(one), one.name + " cannot be read (" + one.unread + ")")

    /** Whether the action is handed on whole after the arms had their pick: as an argument or a field. */
    const isHandedOn = dispatchers.some(({ one, name }) => one.body && [...below(one.body)].some(expr => {
      const is = (value: Expr): boolean => (value.kind === "path" && value.segments.length === 1 && value.segments[0] === name) || (value.kind === "lend" && is(value.value))
      return (expr.kind === "struct" && expr.fields.some(field => is(field.value))) || ((expr.kind === "call" || expr.kind === "method") && expr.args.some(is))
    }))
    const handled = new Set<string>()
    const look = (one: Func, self: boolean) => {
      if (!one.body) return
      const { file } = one.node
      for (const arm of armsOf(one.body)) {
        for (const segments of pathsOf(arm.pattern)) {
          const own = self && segments[0] === "Self" ? { crate: ident, type: ACTION, name: segments.at(-1)! } : undefined
          const found = own ?? placed(file, arm.body.offset, segments)
          if (found?.crate !== ident) continue
          const isPage = found.type === ACTION
          if (refuses(file, arm.body)) {
            report("feature-action", area + "/" + found.type + "::" + found.name, at(file, arm.body.offset),
              found.type + "::" + found.name + " of feature-" + area + " is answered with NotConnected")
          } else if (isPage && !isInert(arm.body)) handled.add(found.name)
          if (!isPage) continue
          // Which of its choices the action carries decides, not the state of the desktop.
          for (const expr of below(arm.body)) {
            if (expr.kind !== "if" || ![expr.then, expr.otherwise].some(branch => refuses(file, branch))) continue
            const choice = [...below(expr.condition)].flatMap(part => part.kind === "path" ? [placed(file, part.offset, part.segments)] : [])
              .find(path => path?.crate === ident && path.type !== ACTION && /^[A-Z]/.test(path.type))
            if (choice) {
              report("feature-action", area + "/" + ACTION + "::" + found.name, at(file, expr.offset),
                ACTION + "::" + found.name + " of feature-" + area + " is answered with NotConnected unless it is " + choice.type + "::" + choice.name)
            }
          }
        }
      }
    }
    for (const one of appFunctions) if (inApplication(one)) look(one, false)
    if (isHandedOn) {
      for (const one of appFunctions) if (one.node.path[0] === "bindings") look(one, false)
      for (const one of modules.flatMap(functionsOf)) if (one.owner === ACTION) look(one, true)
    }
    const variants = variantsOf(owner.tokens, item)
    actions += variants.length
    const answered = new Set(violations.map(found => found.subject))
    for (const variant of variants) {
      const subject = area + "/" + ACTION + "::" + variant.name
      if (handled.has(variant.name) || answered.has(subject)) continue
      report("feature-action", subject, home, "no arm acts on " + ACTION + "::" + variant.name + " of feature-" + area + " (" + at(owner.file, variant.offset) + ")")
    }

    // ── its page ──
    // The crate root offers `view`; the module it re-exports it from may be another one.
    const offered = resolve(crate.root.file, 0, ["view"])?.slice(1, -1).join("::")
    const views = modules.filter(node => node.path.join("::") === offered).flatMap(functionsOf).filter(one => one.name === "view" && !one.owner)
    const isNode = (file: string, offset: number, path: string[]) => {
      const found = resolve(file, offset, path)
      return found?.[0] === "codepuppy_ui" && found.at(-1) === "Node"
    }
    const returnsNode = views.some(({ node, item }) => {
      const arrow = node.tokens.findIndex((tok, idx) => idx > item.head && idx < item.body![0] && tok.value === ">" && node.tokens[idx - 1]?.value === "-")
      return arrow !== -1 && [...chainsIn(node.tokens, arrow, item.body![0])].some(({ path, at: idx }) => isNode(node.file, node.tokens[idx]!.offset ?? 0, path))
    })
    if (!returnsNode) {
      report("accessible-view", area, views[0] ? place(views[0]) : crate.root.file, "feature-" + area + " has no view that answers a codepuppy-ui Node")
      continue
    }
    const pageFunctions = Map.groupBy(modules.flatMap(functionsOf), one => one.name)
    const reached = [...views]
    let keyed = 0
    for (const one of reached) {
      const { tokens, file } = one.node
      for (const { path, at: idx, end } of chainsIn(tokens, one.item.body![0], one.item.body![1])) {
        for (const next of pageFunctions.get(path.at(-1)!) ?? []) if (!reached.includes(next)) reached.push(next)
        if (path.length < 2 || tokens[end]?.value !== "{" || !isNode(file, tokens[idx]!.offset ?? 0, path.slice(0, -1))) continue
        const key = keyOf(tokens, end)
        if (key === undefined) continue
        if (key === false || key.trim() === "") {
          report("accessible-view", area, at(file, tokens[idx]!.offset), path.join("::") + " of feature-" + area + " has no key a screen reader or a test can name it by")
        } else keyed += 1
      }
    }
    if (!keyed) report("accessible-view", area, place(views[0]!), "the view of feature-" + area + " builds no keyed Node")
  }

  // ── keys and the input method ──
  const shell = appFunctions.filter(one => one.node.path[0] === "shell")
  const shellFile = shell[0]?.node.file ?? app.root.file
  const routed = (hook: string, target: string) => {
    /** Whether `value` is, or names, a function or closure that hands the event to the application. */
    const reaches = (value: Expr): boolean => [...below(value)].some(expr => (expr.kind === "method" && expr.name === target)
      || (expr.kind === "path" && expr.segments.length === 1 && shell.some(one => one.name === expr.segments[0] && !!one.body
        && [...below(one.body)].some(inner => inner.kind === "method" && inner.name === target))))
    const hooks = shell.flatMap(one => one.body ? [...below(one.body)] : []).flatMap(expr => {
      if (expr.kind === "method" && expr.name === hook) return expr.args
      return expr.kind === "assign" && expr.target.kind === "field" && expr.target.name === hook ? [expr.value] : []
    })
    if (!hooks.length) report("input-route", hook, shellFile, "the window registers no " + hook)
    for (const value of hooks) {
      if (!reaches(value)) report("input-route", hook, at(shellFile, value.offset), "the " + hook + " of the window does not hand the event to " + target)
    }
    const entries = appFunctions.filter(one => inApplication(one) && one.name === target)
    if (!entries.length) report("input-route", target, shellFile, "the application has no " + target)
    for (const one of entries) if (one.unread) report("input-route", target, place(one), target + " cannot be read (" + one.unread + ")")
    return entries
  }
  /** The names a function reads itself or through the functions of its own module. */
  const wordsOf = (from: Func) => {
    const words = new Set<string>()
    const reached = [from]
    for (const one of reached) {
      for (const { path } of chainsIn(one.node.tokens, one.item.body![0], one.item.body![1])) {
        for (const word of path) {
          words.add(word)
          for (const next of byName.get(word) ?? []) if (next.node === from.node && !reached.includes(next)) reached.push(next)
        }
      }
    }
    return words
  }
  for (const [hook, target] of [["on_key", "handle_key"], ["on_ime", "handle_ime"]] as const) {
    for (const one of routed(hook, target)) {
      const words = wordsOf(one)
      if (!words.has("surface") || !words.has("focused")) {
        report("input-route", target, place(one), target + " does not ask which page is in front and what has focus there")
      }
      if (target !== "handle_ime" || !one.body) continue
      for (const event of ["Preedit", "Commit"]) {
        const taken = armsOf(one.body).some(arm => !isInert(arm.body) && pathsOf(arm.pattern).some(path => path.at(-2) === "Ime" && path.at(-1) === event))
        if (!taken) report("input-route", "Ime::" + event, place(one), "handle_ime does nothing with Ime::" + event)
      }
    }
  }
  for (const node of walkModules(app.root)) {
    if (!FRAME_PATH.test("/" + node.file)) continue
    const aliases = collectUseAliases(node.tokens, node.file)
    const named = [...chainsIn(node.tokens, 0, node.tokens.length)].map(({ path, at: idx }) => ({ path, offset: node.tokens[idx]!.offset ?? 0 }))
    // `use std::{fs, net}` joins its names by braces.
    for (const item of node.items) {
      if (item.kind !== "use") continue
      const offset = node.tokens[item.head]?.offset ?? 0
      for (const { path } of expandUseBindings(node.tokens.slice(item.head, item.end), node.file)) named.push({ path, offset })
    }
    const seen = new Set<string>()
    for (const { path, offset } of named) {
      // The file of an inline module is read with the module that holds it.
      if (node.span && (offset < node.span[0] || offset > node.span[1])) continue
      const full = resolveAliases(path, aliases)
      if (!["std", "tokio"].includes(full[0]!) || !isDirectIoModule(full[1])) continue
      const module = full.slice(0, 2).join("::")
      const location = at(node.file, offset)
      if (seen.has(module + location)) continue
      seen.add(module + location)
      report("input-route", module, location, module + " would hold up the window; files and the network belong to the adapters and the background lanes")
    }
  }

  // ── the tests that prove it ──
  const { tests, problems } = readGateTests(files, app.dir, gate.target, gate.file)
  for (const problem of problems) report("gate-test", gate.target, problem.location, problem.message)
  if (files.has(gate.file)) {
    const opened = windowsOpened(files.get(gate.file)!, gate.file)
    const proves = (proof: Proof, one: GateTest) => !one.skipped
      && proof.words.every(group => group.some(word => one.words.has(word) || one.paths.has(word)))
      && !unserved(proof.asserts, one.assertions, (group, assertion) => !group.length || group.some(word => namesIt(assertion, word))).length
      && (!proof.text || [...one.strings].some(text => proof.text!.test(text)))
      && (opened.get(one.name) ?? 0) >= (proof.windows ?? 0)
    for (const proof of unserved(PROOFS, tests, proves)) {
      const wants = proof.words.map(group => group.join(" or ")).concat(proof.windows ? ["open_window twice"] : [])
      report("proof", proof.subject, gate.file + ":1", "no test of its own proves that " + proof.settles + " (it takes " + wants.join(", ") + " and " + proof.asserts.length + " assertion(s)"
        + proof.asserts.filter(group => group.length).map(group => ", one on " + group.join(" or ")).join("") + ")")
    }
  }
  return { violations, actions, tests: tests.length }
}

/** Whether an assertion names `word`, alone, as a part of a path or in a longer name such as `A11yRole::Alert`. */
function namesIt(assertion: Set<string>, word: string) {
  return [...assertion].some(name => name === word || name.split("::").includes(word))
}

/** The key of the node literal whose brace is at `open`: its text, a word for one that is computed, `false` for none,
 *  and nothing at all when the braces are a pattern (`Node::Button { enabled, .. }`). */
function keyOf(tokens: RustToken[], open: number): string | false | undefined {
  let key: string | false = false
  let depth = 0
  for (let idx = open; idx < tokens.length; idx += 1) {
    const tok = tokens[idx]!
    if (tok.kind === "punct" && ["(", "[", "{"].includes(tok.value)) depth += 1
    if (tok.kind === "punct" && [")", "]", "}"].includes(tok.value) && (depth -= 1) === 0) return key
    if (depth !== 1 || tok.kind !== "ident" || tok.value !== "key" || !["{", ","].includes(tokens[idx - 1]!.value)) {
      if (depth === 1 && tok.value.startsWith(".") && ["}", "."].includes(tokens[idx + 1]?.value ?? "") && tokens[idx - 1]!.value !== ".") {
        if (tokens[idx + (tok.value === "." ? 2 : 1)]?.value === "}") return undefined
      }
      continue
    }
    const value = tokens[idx + 1]?.value === ":" ? tokens[idx + 2] : tok
    key = value?.kind === "string" ? value.value : "computed"
  }
  return key
}

/** How often each test of the gate file opens a window itself. */
function windowsOpened(raw: string, file: string) {
  const tokens = lexRust(raw, file)
  const found = new Map<string, number>()
  const visit = (from: number, to: number) => {
    for (const item of parseItems(tokens, file, from, to)) {
      if (item.kind === "mod" && item.body) visit(item.body[0] + 1, item.body[1])
      if (item.kind !== "fn" || !item.name || !item.body) continue
      found.set(item.name, tokens.slice(...item.body).filter(tok => tok.kind === "ident" && tok.value === "open_window").length)
    }
  }
  visit(0, tokens.length)
  return found
}

/** Throws with every violation listed; returns what was checked otherwise. */
export function checkG8(files: Map<string, string>, rules: Pick<ReturnType<typeof checkPolicy>, "layers">, gate: G8Gate = G8_GATE) {
  const { violations, actions, tests } = collectG8Violations(files, rules, gate)
  assert(violations.length === 0,
    "G8 " + violations.length + " product entry violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return { entries: Object.keys(PRODUCT_ENTRIES).length, actions, proofs: PROOFS.length, tests }
}
