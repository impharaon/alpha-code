// G8 (ADR-057#ui, ADR-063#entry, plan.md G8): every action a product page offers does something, and a test takes each
// product entry, the input method, the keyboard, the screen reader tree, a second window, a fault and the whole journey
// (HC-05) through the real window. Four parts:
// - feature-action: a press is followed from the page to its effect. Each command a `view` draws is taken by the
//   `intent_action` of that page, each variant of the seven `FeatureAction` enums is asked for there, by a row of the
//   sidebar or by a key, and the application has an arm that acts on it. A module of the page with a `view` and an
//   `intent_action` of its own is another place of it, such as the menu at the picture of the account, and is held to
//   the same. No arm answers an action, or a choice inside one, with `HostError::NotConnected`; an answer that depends
//   on the state (an adapter that is not there) stays allowed.
// - surface-route: each `Surface` is drawn by the `view` of its own page and pressed into the use case of its own page.
// - accessible-view, input-route: the pages are built of keyed `Node`s and components, a text box reaches a screen reader
//   as a text input, and every place that takes typing takes keys, compositions and commits, without a file or the
//   network.
// - gate-test, proof: the test target is registered, runs by default, skips nothing and leaves no test early, and each
//   part of PROOFS has a test of its own in it.
// It reads tokens and small syntax trees, not types: a call is followed by its name, and what a called domain service
// does is that service's own test. What it cannot read is reported.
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
import { type Expr, type Pattern, readBody, readValue } from "./rust-expr"
import { implHeader, lineOf, type ModuleNode, parseItems, pathResolver, type RustItem, walkModules } from "./rust-items"
import { type Arm, armsOf, below, type Func, functionsOf, paramsOf, partsOf, pathsOf } from "./rust-walk"

export type G8Rule = "feature-action" | "surface-route" | "accessible-view" | "input-route" | "gate-test" | "proof"
export type G8Violation = { rule: G8Rule; subject: string; location: string; message: string }
/** The test target that proves the entries, and its file below the native workspace. */
export type G8Gate = { target: string; file: string }

export const G8_GATE: G8Gate = {
  target: "c5_product_entrypoints_g8",
  file: "tests/integration/c5_product_entrypoints_g8.rs",
}
/** Where the journey of HC-05 may live instead, as a scenario of its own. */
const HC05_GATE: G8Gate = { target: "hc05_full_journey", file: "tests/scenarios/hc05_full_journey.rs" }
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

type Area = keyof typeof PRODUCT_ENTRIES
const AREAS = Object.keys(PRODUCT_ENTRIES) as Area[]
const ACTION = "FeatureAction"
/** The actions no control and no key asks for: they are left of an older page and only tests send them. One that is
 *  asked for again has to go from this list. */
const UNOFFERED: Partial<Record<Area, string[]>> = {
  // The composer edits the draft both pages share, through the actions of the models page. A file is picked in the
  // dialog of the system instead of being named, and the past chats are listed in the side bar.
  conversation: ["EditDraft", "Attach", "ToggleChats"],
}
/** The parts of the application crate a press, a key or an input method event runs through on the UI thread. */
const FRAME_PATH = /\/src\/(?:shell|windows|commands|navigation)\.rs$|\/src\/(?:application|bindings)(?:\/|\.rs$)/

/** What one proof has to show. `words` lists groups of names, one of each group; `asserts` the same for the test's own
 *  assertions, each group in an assertion of its own. `entry` is the page whose controls the test has to use. */
type Proof = {
  subject: string
  settles: string
  words: string[][]
  asserts: string[][]
  text?: RegExp
  windows?: number
  entry?: Area
}
/** A real window: `WindowShell::headless`, or the helper of the test support that calls it. */
const WINDOW = ["headless", "runtime"]
const INPUT = ["press", "press_only", "pointer_down", "tab_to", "key", "type_text", "ime"]
const HC05: Proof = {
  subject: "HC-05",
  settles: "one user goes from an own model and a package through a project, a prompt and a restart to a scheduled run",
  // A scenario takes its window from the shared support, whose body is not in its file.
  words: [[...WINDOW, "window"], INPUT, ...["Models", "Customization", "Workspace", "Conversation", "Automations"].map(name => ["Surface::" + name]), ["shutdown"]],
  asserts: [[], []],
}
/** The narrow ones first: what is left over names the proof that lost its test. */
const PROOFS: Proof[] = [
  HC05,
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
  ...AREAS.map((area): Proof => ({
    subject: area + "-entry", settles: "the " + area + " page is opened in a real window and used from it",
    words: [WINDOW, INPUT], asserts: [[]], entry: area,
  })),
]
/** The pages `name` says its test is the entry of: `the_models_entry_…`. Such a test proves that entry and nothing else,
 *  and a test that only passes by a page proves no entry. */
const entriesOf = (name: string) => AREAS.filter(area => ("_" + name + "_").includes("_" + area + "_entry_"))

type Variant = { name: string; offset: number }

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

const isName = (expr: Expr, name: string) => expr.kind === "path" && expr.segments.length === 1 && expr.segments[0] === name
/** Calls that only wrap, copy or drop a value. */
const PLAIN = new Set(["Ok", "Some", "drop", "clone", "to_owned", "into", "as_ref", "ok", "default"])
/** Whether something happens in `expr`: a field is written, something is called, or the answer is a value of another
 *  type than the action itself (`isSame`), which is then what goes on. A refusal does nothing. */
function acts(expr: Expr | undefined, isSame: (path: string[], offset: number) => boolean, isIdle: (name: string) => boolean): boolean {
  if (!expr) return false
  const some = (...parts: Array<Expr | undefined>) => parts.some(part => acts(part, isSame, isIdle))
  switch (expr.kind) {
    case "assign": return true
    case "path": return expr.segments.length > 1 && /^[A-Z]/.test(expr.segments.at(-1)!) && !isSame(expr.segments, expr.offset)
    case "struct": return !isSame(expr.segments, expr.offset)
    case "method": return some(expr.receiver, ...expr.args) || (!PLAIN.has(expr.name) && !isIdle(expr.name))
    case "call": {
      if (expr.callee.kind !== "path") return some(expr.callee, ...expr.args)
      const name = expr.callee.segments.at(-1)!
      if (name === "Err" || isSame(expr.callee.segments, expr.offset)) return false
      return some(...expr.args) || (!PLAIN.has(name) && !isIdle(name))
    }
    case "block": return expr.statements.some(step => step.kind !== "use" && some(step.value)) || some(expr.tail)
    case "match": return some(expr.scrutinee, ...expr.arms.map(arm => arm.body))
    case "if": return some(expr.condition, expr.then, expr.otherwise)
    case "closure": return some(expr.body)
    case "loop": return some(...expr.parts, expr.body)
    case "tuple": case "array": return some(...expr.items)
    case "opaque": return some(...expr.parts)
    case "field": return some(expr.receiver)
    case "test": case "try": case "lend": case "return": return some(expr.value)
    default: return false
  }
}
/** Whether the answer of `expr` is one of `names`: what an action carries (`SendWith(delivery) => delivery`) goes on. */
function carries(expr: Expr | undefined, names: string[]): boolean {
  if (!expr) return false
  if (expr.kind === "block") return carries(expr.tail, names)
  if (expr.kind === "return" || expr.kind === "try" || expr.kind === "lend") return carries(expr.value, names)
  return names.some(name => isName(expr, name))
}
/** The names a pattern binds. */
function bindsOf(pattern: Pattern): string[] {
  if (pattern.kind === "bind") return [pattern.name, ...(pattern.inner ? bindsOf(pattern.inner) : [])]
  if (pattern.kind === "struct") return pattern.fields.flatMap(field => bindsOf(field.pattern))
  return pattern.kind === "tuple" || pattern.kind === "or" || pattern.kind === "variant" ? pattern.items.flatMap(bindsOf) : []
}
function hasLiteral(pattern: Pattern): boolean {
  if (pattern.kind === "literal") return true
  if (pattern.kind === "struct") return pattern.fields.some(field => hasLiteral(field.pattern))
  if (pattern.kind === "bind") return !!pattern.inner && hasLiteral(pattern.inner)
  return (pattern.kind === "tuple" || pattern.kind === "or" || pattern.kind === "variant") && pattern.items.some(hasLiteral)
}
function literalsOf(pattern: Pattern): string[] {
  if (pattern.kind === "literal") return pattern.text.startsWith('"') ? [JSON.parse(pattern.text) as string] : []
  if (pattern.kind === "struct") return pattern.fields.flatMap(field => literalsOf(field.pattern))
  if (pattern.kind === "bind") return pattern.inner ? literalsOf(pattern.inner) : []
  return pattern.kind === "tuple" || pattern.kind === "or" || pattern.kind === "variant" ? pattern.items.flatMap(literalsOf) : []
}
/** `from` and what it names among `known`, directly or through one another. */
function reachOf(from: Func[], known: Map<string, Func[]>, isElsewhere: (one: Func) => boolean = () => false): Func[] {
  const reached = [...from]
  for (const one of reached) {
    for (const { path, at } of chainsIn(one.node.tokens, one.item.body![0], one.item.body![1])) {
      // A name alone is of a function, or behind a dot of a method, and never of what is elsewhere: `.notice()` does not say
      // whose it is.
      const isMethod = one.node.tokens[at - 1]?.value === "."
      const isMeant = (next: Func) => path.length > 1 || (!!next.owner === isMethod && !isElsewhere(next))
      for (const next of known.get(path.at(-1)!) ?? []) if (!reached.includes(next) && isMeant(next)) reached.push(next)
    }
  }
  return reached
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

  /** The functions of the application that do nothing at all: calling one is doing nothing. A name another crate gives
   *  to a function of its own may be that one. */
  const idle = new Set<string>()
  const inApplication = (one: Func) => one.node.path[0] === "application"
  const elsewhere = (name: string) => [...files].some(([file, raw]) => !file.startsWith(app.dir + "/") && raw.includes("fn " + name + "("))
  for (let before = -1; before !== idle.size;) {
    before = idle.size
    for (const [name, all] of byName) {
      if (idle.has(name) || !all.every(one => inApplication(one) && one.body && !acts(one.body, () => false, called => idle.has(called)))) continue
      if (!elsewhere(name)) idle.add(name)
    }
  }

  /** The functions of the application called `names`, with those of its own module each runs through. */
  const running = (...names: string[]) => appFunctions.filter(one => inApplication(one) && names.includes(one.name))
    .flatMap(one => reachOf([one], Map.groupBy(appFunctions.filter(other => other.node === one.node), other => other.name)))
  /** The functions of the application's input module that a key or an input method event runs through. */
  const typing = running("handle_key", "handle_ime")
  /** Those a press on the sidebar runs through: it stands left of every page and asks for what is in it. */
  const beside = running("sidebar_intent")
  /** Every place that takes typing: what each asks the focused key, by function. */
  const probed = focusProbes(typing, byName)

  const ui = crates.get("codepuppy-ui")
  const uiModules = ui ? walkModules(ui.root) : []
  const drawers = uiModules.flatMap(functionsOf)
  const inUi = (node: ModuleNode, name: string) => [rustIdent("codepuppy-ui"), ...node.path, name].join("::")
  /** The components of codepuppy-ui that are text boxes. */
  const boxes = new Set(uiModules.flatMap(node => node.items.flatMap(item => {
    const { trait, selfType } = item.kind === "impl" && item.body ? implHeader(node.tokens, item) : {}
    const isBox = trait?.at(-1) === "Part" && [...chainsIn(node.tokens, ...item.body!)].some(({ path }) => path.join("::") === "Role::Textbox")
    return isBox && selfType ? [inUi(node, selfType.at(-1)!)] : []
  })))
  /** What makes a component of codepuppy-ui, by its full name, and whether that is a text box. It takes the key the component is
   *  drawn under first: `Stack::column("account/root")`. */
  const makers = new Map(drawers.filter(one => one.owner && one.item.visibility === "pub" && paramsOf(one)[0] === "key")
    .map(one => [inUi(one.node, one.owner!) + "::" + one.name, boxes.has(inUi(one.node, one.owner!))]))

  // ── the actions of the seven pages ──
  let actions = 0
  for (const area of AREAS) {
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
    const own = modules.flatMap(functionsOf)
    const ownByName = Map.groupBy(own, one => one.name)
    /** The module the crate root offers `name` from: its own, or the one it re-exports it from. */
    const homeOf = (name: string) => resolve(crate.root.file, 0, [name])?.slice(1, -1).join("::")
    const inModule = (name: string, module: string | undefined) => own.filter(one => one.name === name && !one.owner && one.node.path.join("::") === module)
    const offeredAs = (name: string) => inModule(name, homeOf(name))
    /** The other places of the page: the modules that draw and take presses themselves. One that is not offered to the
     *  application is a part of the page, which asks it. */
    const places = modules.map(node => node.path.join("::")).filter(module => module !== homeOf("view") && inModule("view", module).length
      && inModule("intent_action", module).some(one => one.item.visibility === "pub"))
    const answersWith = (name: string) => places.flatMap(module => inModule("intent_action", module))
      .some(one => one.node.tokens.slice(one.item.head, one.item.body![0]).some(tok => tok.kind === "ident" && tok.value === name))
    /** The actions the page nests in its own (`Picker(PickerAction)`) and those of its other places are held to the same. */
    const inner = modules.flatMap(node => node.items.flatMap(nested => nested.kind === "enum" && nested.name !== ACTION && nested.name?.endsWith("Action")
      && (answersWith(nested.name) || owner.tokens.slice(...item.body!).some(tok => tok.kind === "ident" && tok.value === nested.name)) ? [{ node, item: nested }] : []))
    const kinds = new Set([ACTION, ...inner.map(({ item }) => item.name!)])
    const variants = [{ node: owner, item }, ...inner].flatMap(({ node, item }) => variantsOf(node.tokens, item)
      .map(({ name, offset }) => ({ kind: item.name!, name, file: node.file, offset, subject: area + "/" + item.name + "::" + name })))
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
    const isSame = (file: string, self: boolean) => (path: string[], offset: number) => {
      if (path.length < 2) return false
      const found = placed(file, offset, path)
      return (found?.crate === ident && kinds.has(found.type)) || (self && path[0] === "Self")
    }
    const handled = new Set<string>()
    const look = (one: Func, self: boolean) => {
      if (!one.body) return
      const { file } = one.node
      /** What this function already acted on, and may leave out further down. */
      const done = new Set<string>()
      for (const arm of armsOf(one.body).sort((a, b) => a.body.offset - b.body.offset)) {
        for (const segments of pathsOf(arm.pattern)) {
          const own = self && segments[0] === "Self" ? { crate: ident, type: ACTION, name: segments.at(-1)! } : undefined
          const found = own ?? placed(file, arm.body.offset, segments)
          // The arm of a command says what a press means, which the page itself decides.
          if (found?.crate !== ident || !/^[A-Z]/.test(found.type)) continue
          const isPage = kinds.has(found.type)
          const name = found.type + "::" + found.name
          if (refuses(file, arm.body)) {
            report("feature-action", area + "/" + found.type + "::" + found.name, at(file, arm.body.offset),
              found.type + "::" + found.name + " of feature-" + area + " is answered with NotConnected")
          } else if (isPage && (acts(arm.body, isSame(file, self), name => idle.has(name)) || carries(arm.body, payloadOf(arm.pattern, found.name)))) {
            handled.add(name)
            // One that asks for a value of the action (`expand: true`) leaves the others.
            if (!hasLiteral(arm.pattern)) done.add(name)
          } else if (isPage && !self && !arm.guard && isAnswered(arm.body) && !done.has(name)) {
            report("feature-action", area + "/" + name, at(file, arm.body.offset), name + " of feature-" + area + " is answered with Ok and nothing is done")
          }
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
    actions += variants.length
    const answered = new Set(violations.map(found => found.subject))
    for (const { kind, name, file, offset, subject } of variants) {
      if (handled.has(kind + "::" + name) || answered.has(subject)) continue
      report("feature-action", subject, home, "no arm acts on " + kind + "::" + name + " of feature-" + area + " (" + at(file, offset) + ")")
    }

    // ── what the page asks for ──
    /** What `one` names of this page. */
    const namesOf = (one: Func) => [...chainsIn(one.node.tokens, one.item.body![0], one.item.body![1])].flatMap(({ path, at: idx }) => {
      const found = placed(one.node.file, one.node.tokens[idx]!.offset ?? 0, path)
      return found?.crate === ident ? [found.path] : []
    })
    /** The surface of the page, then its other places: what draws each, what says what a press there means, and the use
     *  case that takes the presses. One is not reached from another because the functions have the same name. */
    const sites = [undefined, ...places].map(module => {
      const entry = (name: string) => module === undefined ? offeredAs(name) : inModule(name, module)
      const foreign = new Set(["view", "intent_action"].flatMap(name => [undefined, ...places].filter(other => other !== module)
        .flatMap(other => other === undefined ? offeredAs(name) : inModule(name, other))))
      const known = Map.groupBy(own.filter(one => !foreign.has(one)), one => one.name)
      const others = places.filter(other => other !== module)
      const isElsewhere = (one: Func) => others.some(other => (one.node.path.join("::") + "::").startsWith(other + "::"))
      const uses = appFunctions.filter(one => inApplication(one) && (module === undefined ? one.name === area + "_intent"
        : namesOf(one).some(path => path.at(-1) === "intent_action" && path.slice(1, -1).join("::") === module)))
      /** What else the use case asks the page about a press, such as a move of its own window. */
      const moving = uses.flatMap(one => namesOf(one).flatMap(path => entry(path.at(-1)!)))
      const [asking, moves, drawing] = [entry("intent_action"), moving, entry("view")].map(from => reachOf(from, known, isElsewhere))
      return { module, uses, asking: asking!, moves: moves!, drawing: drawing! }
    })
    const uses = sites.flatMap(site => site.uses), asking = sites.flatMap(site => site.asking)
    for (const site of sites) {
      if (!site.asking.length) report("feature-action", area, crate.root.file, "feature-" + area + " has no intent_action that says what a press means")
      if (!site.uses.length) report("feature-action", area, home, "the application has no " + (site.module === undefined
        ? area + "_intent that takes the presses of feature-" + area : "use case that takes the presses of " + site.module + " of feature-" + area))
    }
    for (const one of uses) {
      const calls = [...chainsIn(one.node.tokens, one.item.body![0], one.item.body![1])]
      const asks = calls.some(({ path, at: idx }) => {
        const found = placed(one.node.file, one.node.tokens[idx]!.offset ?? 0, path)
        return found?.crate === ident && found.name === "intent_action"
      })
      if (!asks || !calls.some(({ path }) => dispatchers.some(({ one }) => one.name === path.at(-1)))) {
        report("feature-action", area, place(one), one.name + " does not hand what intent_action of feature-" + area + " answers to the use case that acts on it")
      }
    }
    for (const one of [...asking, ...uses]) if (one.unread) report("feature-action", area, place(one), one.name + " cannot be read (" + one.unread + ")")

    /** The actions asked for by a press here or on the sidebar, or by a key through what the input module calls of this
     *  page. */
    const byKey = reachOf(typing, ownByName).filter(one => typing.includes(one) || own.includes(one))
    const asked = new Set([...asking, ...beside, ...byKey].flatMap(one => one.body ? [...below(one.body)].flatMap(expr => {
      if (expr.kind !== "path" && expr.kind !== "struct") return []
      const name = expr.segments.at(-1)!
      const type = one.owner === ACTION && expr.segments[0] === "Self" ? ACTION : placed(one.node.file, expr.offset, expr.segments)?.type ?? ""
      return isSame(one.node.file, one.owner === ACTION)(expr.segments, expr.offset) ? [type + "::" + name] : []
    }) : []))
    for (const { kind, name, file, offset, subject } of variants) {
      const known = kind === ACTION && UNOFFERED[area]?.includes(name)
      // `ChangeAction::ALL` offers each of them.
      if ((asked.has(kind + "::" + name) || asked.has(kind + "::ALL")) === !known || violations.some(found => found.subject === subject)) continue
      report("feature-action", subject, at(file, offset), known
        ? kind + "::" + name + " of feature-" + area + " is asked for again: take it from UNOFFERED"
        : "no control and no key asks for " + kind + "::" + name + " of feature-" + area)
    }

    // ── the commands it draws ──
    /** The text constants of the page, and whether each holds a command (`domain.action`; a key is `domain/control`). */
    const constants = new Map(modules.flatMap(node => node.items.flatMap((item): Array<[string, boolean]> => {
      if (item.kind !== "const" || !item.name) return []
      const value = node.tokens.slice(item.head, item.end)
      const texts = value.filter(tok => tok.kind === "string")
      if (texts.length !== 1 && !value.some(tok => tok.value === "id_str")) return []
      return [[[ident, ...node.path, item.name].join("::"), !texts.length || COMMAND_ID.test(texts[0]!.value)]]
    })))
    const commandOf = (file: string, offset: number, path: string[]) => {
      const found = placed(file, offset, path)
      if (!found) return undefined
      if (found.crate === "codepuppy_ui" && found.type === "Command" && /^[A-Z].*[a-z]/.test(found.name)) return "Command::" + found.name
      return constants.get(found.path.join("::")) ? found.name : undefined
    }
    const constantOf = (file: string, offset: number, path: string[]) => {
      const found = placed(file, offset, path)
      return found && constants.has(found.path.join("::")) ? found.name : undefined
    }
    /** A command that is not named here but read from a row or a choice: `slot.report_command`, `toggle.command()`. */
    const readCommand = (expr: Expr) => (expr.kind === "field" && expr.name.endsWith("_command"))
      || (expr.kind === "method" && !expr.args.length && /(?:^|_)command$/.test(expr.name) && ownByName.has(expr.name)) ? "." + expr.name : undefined
    const namedIn = (file: string, expr: Expr) => [...below(expr)].flatMap(part => {
      const name = part.kind === "path" ? commandOf(file, part.offset, part.segments) ?? constantOf(file, part.offset, part.segments) : part.kind === "text" ? part.value : readCommand(part)
      return name ? [name] : []
    })
    const taken = new Set<string>()
    /** The commands and lists `expr` compares a press with before it does something about it. */
    const take = (file: string, expr: Expr | undefined): void => {
      if (!expr) return
      const picks = (pattern: Pattern) => {
        for (const path of pathsOf(pattern)) taken.add(commandOf(file, expr.offset, path) ?? constantOf(file, expr.offset, path) ?? "")
        for (const text of literalsOf(pattern)) taken.add(text)
      }
      if (expr.kind === "match") {
        take(file, expr.scrutinee)
        for (const arm of expr.arms) {
          if (isInert(arm.body) || refuses(file, arm.body)) continue
          picks(arm.pattern)
          if (arm.guard) for (const name of namedIn(file, arm.guard)) taken.add(name)
          take(file, arm.body)
        }
        return
      }
      if (expr.kind === "if") {
        if (!isInert(expr.then) && !refuses(file, expr.then)) {
          for (const name of namedIn(file, expr.condition)) taken.add(name)
          for (const part of below(expr.condition)) if (part.kind === "test") picks(part.pattern)
          take(file, expr.then)
        }
        return take(file, expr.otherwise)
      }
      if (expr.kind === "opaque" && expr.parts.length > 1) for (const name of namedIn(file, expr)) taken.add(name)
      for (const part of partsOf(expr)) take(file, part)
    }
    /** The key of a list whose entries are pressed, or of the helper that draws one under a key it is given. */
    const listKeys = (one: Func) => (one.body ? [...below(one.body)] : []).flatMap(expr => {
      if (expr.kind !== "struct" || !["Listbox", "Tabs", "ActionList"].includes(expr.segments.at(-1)!) || expr.segments.at(-2) !== "Node") return []
      // Lines that are only read (`enabled: false`) ask for nothing.
      if (expr.fields.some(field => field.name === "enabled" && isName(field.value, "false"))) return []
      return expr.fields.flatMap(field => field.name === "key" && field.value.kind === "path" ? [field.value] : [])
    })
    for (const site of sites) {
      taken.clear()
      for (const one of new Set([...site.asking, ...site.moves, ...site.uses])) take(one.node.file, one.body)
      const listHelpers = new Map(site.drawing.flatMap((one): Array<[string, number]> => {
        const at = listKeys(one).map(key => paramsOf(one).indexOf(key.segments.join("::"))).find(at => at !== -1)
        return at === undefined ? [] : [[one.name, at]]
      }))
      const missed = new Set<string>()
      for (const one of site.drawing) {
        if (one.unread) report("accessible-view", area, place(one), one.name + " cannot be read (" + one.unread + ")")
        // The function a choice answers its command with is read where it is called.
        if (!one.body || /(?:^|_)command$/.test(one.name)) continue
        const { file } = one.node
        const keys = new Set<Expr>(listKeys(one))
        for (const expr of below(one.body)) {
          const helper = expr.kind === "call" && expr.callee.kind === "path" ? listHelpers.get(expr.callee.segments.at(-1)!) : undefined
          if (helper !== undefined && expr.kind === "call" && expr.args[helper]) keys.add(expr.args[helper])
          const given = expr.kind === "struct" ? expr.fields.filter(field => /^command$|_cmd$/.test(field.name)).map(field => field.value)
            : expr.kind === "method" && expr.name === "press" ? expr.args : []
          const names = expr.kind === "path" ? [keys.has(expr) ? constantOf(file, expr.offset, expr.segments) : commandOf(file, expr.offset, expr.segments)]
            : [readCommand(expr), ...given.map(value => value.kind === "text" ? value.value : undefined)]
          for (const name of names) {
            if (!name || taken.has(name) || missed.has(name)) continue
            missed.add(name)
            report("feature-action", area + "/" + name, at(file, expr.offset), "the page of feature-" + area + " draws a control for " + name + ", which its intent_action answers with nothing")
          }
        }
      }
    }

    // ── its page ──
    const views = offeredAs("view")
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
    let keyed = 0
    const drawing = new Set(sites.flatMap(site => site.drawing))
    const unnamed = (file: string, offset: number | undefined, path: string[]) => report("accessible-view", area, at(file, offset),
      path.join("::") + " of feature-" + area + " has no key a screen reader or a test can name it by")
    for (const one of drawing) {
      const { tokens, file } = one.node
      for (const { path, at: idx, end } of chainsIn(tokens, one.item.body![0], one.item.body![1])) {
        if (path.length < 2 || tokens[end]?.value !== "{" || !isNode(file, tokens[idx]!.offset ?? 0, path.slice(0, -1))) continue
        const key = keyOf(tokens, end)
        if (key === undefined) continue
        if (key === false || key.trim() === "") unnamed(file, tokens[idx]!.offset, path)
        else keyed += 1
      }
    }
    /** The components the page makes, each with the key it is handed. */
    const made = [...drawing].flatMap(one => [...one.body ? below(one.body) : []].flatMap(expr => {
      if (expr.kind !== "call" || expr.callee.kind !== "path") return []
      const maker = resolve(one.node.file, expr.offset, expr.callee.segments) ?? []
      const isBox = makers.get(maker.join("::"))
      return isBox === undefined ? [] : [{ file: one.node.file, path: expr.callee.segments, name: maker.at(-2)!, isBox, offset: expr.offset, key: expr.args[0] }]
    }))
    for (const { file, path, offset, key } of made) {
      if (key?.kind === "text" && !key.value.trim()) unnamed(file, offset, path)
      else keyed += 1
    }
    if (!keyed) report("accessible-view", area, place(views[0]!), "the view of feature-" + area + " builds no keyed Node")

    // ── its text boxes ──
    /** What the places that take typing know of this page: the full names of its items. */
    const taught = new Set([...probed.values()].flat().flatMap(one => [...chainsIn(one.node.tokens, one.item.head, one.item.end)].flatMap(({ path, at: idx }) => {
      const found = resolve(one.node.file, one.node.tokens[idx]!.offset ?? 0, path)
      return found?.[0] === ident ? [found.join("::"), "any"] : []
    })))
    const typesIn = (kind: string, file: string, offset: number, key: Expr | undefined) => {
      const known = key?.kind === "path" ? resolve(file, key.offset, key.segments) : undefined
      // A key that is worked out is matched by the type that works it out, which is not followed here.
      if (taught.has(known ? known.join("::") : "any")) return
      report("input-route", area + "/" + (known?.at(-1) ?? kind), at(file, offset),
        "the text box " + (known?.at(-1) ?? "with a computed key") + " of feature-" + area + " takes no typing: neither handle_key nor handle_ime asks for it")
    }
    for (const { file, name, isBox, offset, key } of made) if (isBox) typesIn(name, file, offset, key)
    for (const one of drawing) {
      for (const expr of one.body ? below(one.body) : []) {
        if (expr.kind !== "struct" || !isNode(one.node.file, expr.offset, expr.segments.slice(0, -1))) continue
        const kind = expr.segments.at(-1)!
        const field = (name: string) => expr.fields.find(field => field.name === name)?.value
        const editable = field("editable")
        if (kind !== "Textbox" && (kind !== "TextInput" || !editable || isName(editable, "false"))) continue
        typesIn(kind, one.node.file, expr.offset, field("key"))
      }
    }
  }

  // ── each page on its own surface ──
  const drawn = new Map<Area, "own" | "other">()
  const pressed = new Map<Area, "own" | "other">()
  const areaOf = (surface: string) => AREAS.find(area => PRODUCT_ENTRIES[area] === surface)
  const featureOf = (file: string, offset: number, path: string[]) => {
    const found = resolve(file, offset, path)
    const area = AREAS.find(area => rustIdent("feature-" + area) === found?.[0])
    return area && { area, name: found!.at(-1)! }
  }
  for (const one of appFunctions) {
    const { file } = one.node
    if (!FRAME_PATH.test("/" + file)) continue
    if (one.unread && one.item.body && [...chainsIn(one.node.tokens, ...one.item.body)].some(({ path }) => path.at(-2) === "Surface")) {
      report("surface-route", one.name, place(one), one.name + " cannot be read (" + one.unread + ")")
    }
    if (!one.body) continue
    const misplaced = (areas: Area[], other: Area, offset: number, what: string) => report("surface-route", areas.join(" or ") + "/" + what, at(file, offset),
      areas.map(area => "Surface::" + PRODUCT_ENTRIES[area]).join(" or ") + " is answered with " + what + " of feature-" + other)
    for (const arm of armsOf(one.body)) {
      const areas = pathsOf(arm.pattern).flatMap(path => path.at(-2) === "Surface" ? [areaOf(path.at(-1)!)] : []).filter(area => area !== undefined)
      if (!areas.length) continue
      const mark = (known: Map<Area, "own" | "other">, other: Area) => {
        for (const area of areas) if (known.get(area) !== "other") known.set(area, areas.length === 1 && area === other ? "own" : "other")
      }
      for (const expr of below(arm.body)) {
        const found = expr.kind === "path" ? featureOf(file, expr.offset, expr.segments) : undefined
        const pressing = expr.kind === "method" ? AREAS.find(area => expr.name === area + "_intent") : undefined
        if (found?.name === "view") mark(drawn, found.area)
        if (pressing) mark(pressed, pressing)
        const other = found?.area ?? pressing
        if (other && !areas.includes(other)) misplaced(areas, other, expr.offset, found?.name ?? pressing + "_intent")
      }
    }
    // A question about one surface (`surface == Surface::Models`) is about the text of that page.
    if (!typing.includes(one)) continue
    const compared = [...below(one.body)].flatMap(expr => expr.kind === "path" && expr.segments.at(-2) === "Surface" ? [areaOf(expr.segments.at(-1)!)] : [])
      .filter(area => area !== undefined)
    if (!compared.length) continue
    for (const { path, at: idx } of chainsIn(one.node.tokens, one.item.head, one.item.end)) {
      const offset = one.node.tokens[idx]!.offset ?? 0
      const found = featureOf(file, offset, path)
      if (found && !compared.includes(found.area)) {
        misplaced(compared, found.area, offset, found.name)
        break
      }
    }
  }
  for (const area of AREAS) {
    const surface = "Surface::" + PRODUCT_ENTRIES[area]
    if (!drawn.has(area)) report("surface-route", area + "/view", app.root.file, "no window draws " + surface + " with the view of feature-" + area)
    if (!pressed.has(area)) report("surface-route", area + "/" + area + "_intent", app.root.file, "no window hands the presses of " + surface + " to " + area + "_intent")
  }

  // ── a text box to a screen reader ──
  const uiFile = ui?.root.file ?? "Cargo.toml"
  const { gaps: textGaps, visits: textInputVisits } = textInputGaps(drawers, resolve)
  for (const [kind, why] of textGaps) {
    const { offset, one, message } = why
    report("accessible-view", "codepuppy-ui/" + kind, one ? at(one.node.file, offset) : uiFile, message)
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
  /** The texts each of the two edits, by the function that asks whether one has the focus. */
  const places = new Map<string, Set<string>>()
  // What Rune hears first, whatever has the focus and also in a dialog over the page; what is left runs a command.
  routed("on_key", "run_key")
  for (const [hook, target] of [["on_key_capture", "handle_key"], ["on_ime", "handle_ime"]] as const) {
    for (const one of routed(hook, target)) {
      const words = wordsOf(one)
      if (!words.has("surface") || !words.has("focused")) {
        report("input-route", target, place(one), target + " does not ask which page is in front and what has focus there")
      }
      if (!one.body) continue
      const events = target === "handle_ime" ? [["Ime", "Preedit"], ["Ime", "Commit"]] : [["Key", "Text"]]
      const { routes, unfollowed } = typingRoutes(one, appFunctions)
      for (const probe of unfollowed) report("input-route", target, place(one), "what " + target + " does with the text " + probe + " finds cannot be followed")
      for (const [probe, bodies] of routes) {
        for (const [type, event] of events) {
          if (!takesText(bodies, type!, event!, appFunctions)) report("input-route", type + "::" + event, place(one), target + " does nothing with " + type + "::" + event + " in the text " + probe + " finds")
        }
      }
      places.set(target, new Set(routes.keys()))
    }
  }
  for (const [target, other] of [["handle_key", "handle_ime"], ["handle_ime", "handle_key"]] as const) {
    const missing = [...places.get(other) ?? []].filter(probe => places.has(target) && !places.get(target)!.has(probe))
    for (const probe of missing) report("input-route", target, typing[0] ? place(typing.find(one => one.name === target)!) : shellFile, target + " passes over the text " + probe + " finds, which " + other + " edits")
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
  // HC-05 is a scenario of its own once there is one; until then it is in the target of the entries.
  const scenario = files.has(HC05_GATE.file) || (files.get(app.dir + "/Cargo.toml") ?? "").includes('"' + HC05_GATE.target + '"')
  const read = (scenario ? [gate, HC05_GATE] : [gate]).map(target => ({ target, ...readGateTests(files, app.dir, target.target, target.file) }))
  for (const { target, problems } of read) for (const problem of problems) report("gate-test", target.target, problem.location, problem.message)
  const journeys = read.flatMap(({ target, tests }) => tests.length ? readJourneys(files.get(target.file)!, target.file, tests) : [])
  for (const one of journeys) {
    if (one.unread) report("gate-test", one.name, at(one.file, one.offset), one.name + " cannot be read (" + one.unread + ")")
    if (one.leaves !== undefined) report("gate-test", one.name, at(one.file, one.leaves), one.name + " may return early, and what follows proves nothing then")
  }
  if (files.has(gate.file)) {
    const proves = (proof: Proof, one: Journey) => {
      const entries = entriesOf(one.name)
      if (one.skipped || (proof.entry ? !entries.includes(proof.entry) : entries.length > 0)) return false
      if (proof === HC05 && scenario && one.file !== HC05_GATE.file) return false
      // Only what is asserted after the page was used says something about using it.
      const used = proof.entry ? one.used.get(proof.entry) : 0
      if (used === undefined || (proof.entry && !one.opens.has(PRODUCT_ENTRIES[proof.entry]))) return false
      const assertions = one.reached.filter(assertion => assertion.offset > used).map(assertion => assertion.names)
      return proof.words.every(group => group.some(word => one.words.has(word) || one.paths.has(word)))
        && !unserved(proof.asserts, assertions, (group, assertion) => !group.length || group.some(word => namesIt(assertion, word))).length
        && (!proof.text || [...one.strings].some(text => proof.text!.test(text)))
        && one.windows >= (proof.windows ?? 0)
    }
    for (const proof of unserved(PROOFS, journeys, proves)) {
      const wants = proof.words.map(group => group.join(" or ")).concat(proof.windows ? ["open_window twice"] : [])
      if (proof.entry) wants.push("the name the_" + proof.entry + "_entry_…, a window on Surface::" + PRODUCT_ENTRIES[proof.entry] + ", a control " + proof.entry + "/… and after it")
      const where = proof === HC05 && scenario ? HC05_GATE.file : gate.file
      report("proof", proof.subject, where + ":1", "no test of its own proves that " + proof.settles + " (it takes " + wants.join(", ") + " and " + proof.asserts.length + " assertion(s)"
        + proof.asserts.filter(group => group.length).map(group => ", one on " + group.join(" or ")).join("") + ")")
    }
  }
  return { violations, actions, tests: journeys.length, textInputVisits }
}

/** Whether an assertion names `word`, alone, as a part of a path or in a longer name such as `A11yRole::Alert`. */
function namesIt(assertion: Set<string>, word: string) {
  return [...assertion].some(name => name === word || name.split("::").includes(word))
}

const COMMAND_ID = /^[a-z][a-z0-9_-]*(?:\.[a-z0-9_-]+)+$/

/** Whether `expr` says `Ok` to its caller, not merely nothing. */
const isAnswered = (expr: Expr) => isInert(expr) && [...below(expr)].some(part => part.kind === "call")

/** The methods `expr` hands the focused key to, each with what it answers held under the names in `held`. */
function probesIn(expr: Expr, focus: string, held = new Map<string, string>()) {
  return new Set([...below(expr)].flatMap(part => {
    if (part.kind === "method" && part.args.some(arg => isName(arg, focus))) return [part.name]
    const known = part.kind === "path" && part.segments.length === 1 ? held.get(part.segments[0]!) : undefined
    return known ? [known] : []
  }))
}
/** Each function that is asked whether the focused key is a text of its own, with those it hands the key on to. */
function focusProbes(typing: Func[], byName: Map<string, Func[]>) {
  const found = new Map<string, Func[]>()
  for (const one of typing.filter(one => one.name === "handle_key" || one.name === "handle_ime")) {
    for (const probe of one.body ? probesIn(one.body, paramsOf(one).at(-1) ?? "") : []) {
      const reached = [...byName.get(probe) ?? []]
      for (const next of reached) {
        const names = new Set(paramsOf(next))
        for (const part of next.body ? below(next.body) : []) {
          if (part.kind !== "method" || !part.args.some(arg => [...below(arg)].some(inner => inner.kind === "path" && inner.segments.length === 1 && names.has(inner.segments[0]!) && inner.segments[0] === paramsOf(next).at(-1)))) continue
          for (const further of byName.get(part.name) ?? []) if (!reached.includes(further)) reached.push(further)
        }
      }
      found.set(probe, reached)
    }
  }
  return found
}

/** What `handler` does for each text it can edit, by the function that asks for its focus: the code of that branch and of
 *  the functions of its module the event is handed to. A probe that is asked in another shape stays `unfollowed`. */
function typingRoutes(handler: Func, known: Func[]) {
  const params = paramsOf(handler)
  const [event, focus] = [params.at(-2) ?? "", params.at(-1) ?? ""]
  const body = handler.body!
  const steps = body.kind === "block" ? [...body.statements.filter(step => step.kind !== "use"), ...(body.tail ? [{ kind: "expr" as const, value: body.tail }] : [])] : []
  const held = new Map<string, string>()
  const routes = new Map<string, Expr[]>()
  for (const [idx, step] of steps.entries()) {
    if (step.kind === "let") {
      const asked = step.value ? [...probesIn(step.value, focus)] : []
      if (asked.length === 1) for (const name of bindsOf(step.pattern)) held.set(name, asked[0]!)
      if (step.otherwise && asked.length === 1) routes.set(asked[0]!, steps.slice(idx + 1).flatMap(next => next.value ?? []))
      continue
    }
    const value = step.value
    if (value.kind !== "if") continue
    for (const probe of probesIn(value.condition, focus, held)) {
      const refused = [...below(value.condition)].some(part => part.kind === "opaque" && part.text === "!" && probesIn(part, focus, held).has(probe))
      // `if !self.draft_focused(…) { return false }` leaves the rest of the function to the draft.
      const rest = steps.slice(idx + 1).flatMap(next => next.value ?? []).filter(next => ![...probesIn(next, focus, held)].some(other => other !== probe))
      routes.set(probe, refused ? (isInert(value.then) ? rest : []) : [value.condition, value.then])
    }
  }
  const siblings = Map.groupBy(known.filter(one => one.node === handler.node), one => one.name)
  for (const bodies of routes.values()) {
    for (const part of bodies) {
      for (const call of below(part)) {
        if (call.kind !== "method" || !call.args.some(arg => [...below(arg)].some(inner => isName(inner, event)))) continue
        for (const next of siblings.get(call.name) ?? []) if (next.body && !bodies.includes(next.body)) bodies.push(next.body)
      }
    }
  }
  return { routes, unfollowed: [...probesIn(body, focus)].filter(probe => !routes.has(probe)) }
}
/** Whether `part` is a call that hands a value to a method which writes that parameter to a field: the use case that keeps
 *  the text does so in its own file. Every method of the name has to. */
function isKept(part: Expr, known: Func[]) {
  if (part.kind !== "method") return false
  const owners = known.filter(one => one.name === part.name && one.owner)
  return owners.length > 0 && owners.every(one => {
    const params = paramsOf(one).filter(name => name !== "self")
    return !!one.body && [...below(one.body)].some(inner => {
      if (inner.kind !== "assign" || inner.target.kind !== "field") return false
      const from = params.findIndex(name => isName(inner.value, name))
      const handed = part.args[from]
      return handed?.kind === "path" && handed.segments.length === 1 && /^[a-z]/.test(handed.segments[0]!)
    })
  })
}
/** Whether an arm for the event binds its text and does something with it, and the text is kept: written to a field or
 *  handed to a method of the host. */
function takesText(bodies: Expr[], type: string, event: string, known: Func[]) {
  const uses = (expr: Expr, names: string[]) => [...below(expr)].some(part => names.some(name => isName(part, name)))
  const arms = bodies.flatMap(armsOf).flatMap(arm => variantsIn(arm.pattern)
    .flatMap(({ segments, items }) => segments.at(-2) === type && segments.at(-1) === event && items[0] ? [{ body: arm.body, names: bindsOf(items[0]) }] : []))
  const taken = arms.some(({ body, names }) => uses(body, names) && !isInert(body))
  const direct = arms.some(({ body, names }) => [...below(body)].some(part => part.kind === "method" && isName(part.receiver, "self") && part.args.some(arg => uses(arg, names))))
  // An open composition is state of the window until it ends; text that is meant is handed on to be edited in.
  const isWritten = (part: Expr) => part.kind === "assign" && part.target.kind === "field" && !(part.value.kind === "opaque" && part.value.text === "+=")
  const isHanded = (part: Expr) => part.kind === "method" && isName(part.receiver, "self") && part.args.length > 1
  return taken && (bodies.some(body => [...below(body)].some(part => isWritten(part) || isKept(part, known) || (event !== "Preedit" && isHanded(part)))) || direct)
}
function variantsIn(pattern: Pattern): Array<{ segments: string[]; items: Pattern[] }> {
  if (pattern.kind === "variant") return [pattern, ...pattern.items.flatMap(variantsIn)]
  if (pattern.kind === "struct") return pattern.fields.flatMap(field => variantsIn(field.pattern))
  if (pattern.kind === "bind") return pattern.inner ? variantsIn(pattern.inner) : []
  return pattern.kind === "tuple" || pattern.kind === "or" ? pattern.items.flatMap(variantsIn) : []
}

/** The names a pattern binds inside the variant `name`; one for the whole value (`other @ …`) is not among them. */
function payloadOf(pattern: Pattern, name: string): string[] {
  if (pattern.kind === "bind") return pattern.inner ? payloadOf(pattern.inner, name) : []
  if (pattern.kind === "variant" || pattern.kind === "struct") {
    if (pattern.segments.at(-1) === name) return bindsOf(pattern)
    return pattern.kind === "variant" ? pattern.items.flatMap(item => payloadOf(item, name)) : pattern.fields.flatMap(field => payloadOf(field.pattern, name))
  }
  return pattern.kind === "or" || pattern.kind === "tuple" ? pattern.items.flatMap(item => payloadOf(item, name)) : []
}

type Gap = { one?: Func; offset?: number; message: string }
/** Where a text box of codepuppy-ui is not a text input for a screen reader. Rune publishes `Role::TextInput` for its own
 *  `text_input` only; any other element is a group, whatever its `role` says. */
function textInputGaps(drawers: Func[], resolve: ReturnType<typeof pathResolver>): { gaps: Array<[string, Gap]>; visits: number } {
  const gaps: Array<[string, Gap]> = []
  let visits = 0
  const byName = Map.groupBy(drawers, one => one.name)
  const isTextbox = (expr: Expr | undefined): boolean => !!expr && [...below(expr)].some(part => (part.kind === "path" && part.segments.at(-1) === "Textbox") || (part.kind === "text" && part.value === "textbox"))
  /** The calls made on the element `expr` starts from, with that start. */
  const chainOf = (expr: Expr) => {
    const steps: Array<{ name: string; args: Expr[] }> = []
    let root = expr
    for (; root.kind === "method"; root = root.receiver) steps.push(root)
    return { root, steps }
  }
  /** The functions whose element is such a text box, found outwards from `text_input`: dozens share a name (`new`, `draw`),
   *  and the paths of calls between them have no end. */
  const published = new Set<Func>()
  const publishes = (one: Func, expr: Expr | undefined): boolean => {
    visits += 1
    if (!expr) return false
    if (expr.kind === "if") return publishes(one, expr.then) && publishes(one, expr.otherwise)
    if (expr.kind === "match") return expr.arms.length > 0 && expr.arms.every(arm => publishes(one, arm.body))
    if (expr.kind === "block" && (expr.tail?.kind === "if" || expr.tail?.kind === "match")) return publishes(one, expr.tail)
    const inner = new Set([...below(expr)].flatMap(part => part.kind === "method" ? [part.receiver] : []))
    return [...below(expr)].some(part => {
      if ((part.kind !== "method" && part.kind !== "call") || inner.has(part)) return false
      const { root, steps } = chainOf(part)
      if (root.kind !== "call" || root.callee.kind !== "path") return false
      if (steps.some(step => step.name === "a11y_hidden" || step.name === "disabled" || (step.name === "role" && !isTextbox(step.args[0])))) return false
      const path = root.callee.segments
      if (resolve(one.node.file, root.offset, path)?.join("::") === "rune::text_input") return steps.some(step => step.name === "key")
      return (byName.get(path.at(-1)!) ?? []).some(next => published.has(next))
    })
  }
  for (let known = -1; known < published.size;) {
    known = published.size
    for (const one of drawers) if (!published.has(one) && publishes(one, one.body)) published.add(one)
  }
  const answers = (one: Func, type: string) => {
    const head = one.node.tokens.slice(one.item.head, one.item.body![0])
    const arrow = head.findIndex((tok, idx) => tok.value === ">" && head[idx - 1]?.value === "-")
    return arrow !== -1 && head.slice(arrow).some(tok => tok.value === type)
  }
  // `matches!(node, Node::Textbox { .. })` asks what a node is and draws nothing.
  const armsFor = (one: Func, kind: string) => (one.body ? [...below(one.body)].flatMap(expr => expr.kind === "match" ? expr.arms : []) : []).filter(arm => pathsOf(arm.pattern).some(path => path.at(-1) === kind && ["Node", "Role", "Self"].includes(path.at(-2) ?? "")))
  for (const kind of ["Textbox", "TextInput"]) {
    const drawing = drawers.filter(one => answers(one, "El")).flatMap(one => armsFor(one, kind).map(arm => ({ one, arm })))
    if (!drawing.length) gaps.push([kind, { message: "codepuppy-ui draws no Node::" + kind }])
    for (const { one, arm } of drawing) {
      if (publishes(one, arm.body)) continue
      gaps.push([kind, { one, offset: arm.body.offset, message: "Node::" + kind + " is drawn without a keyed text_input of Rune, so a screen reader finds a group and no text input" }])
    }
  }
  for (const [name, owner, kinds] of [["role", "Node", ["Textbox", "TextInput"]], ["aria", "Role", ["Textbox"]]] as const) {
    for (const one of drawers.filter(one => one.name === name && one.owner === owner)) {
      for (const kind of kinds) {
        const arms = armsFor(one, kind)
        if (arms.length && arms.every(arm => isTextbox(arm.body))) continue
        gaps.push([kind, { one, offset: arms[0]?.body.offset ?? one.node.tokens[one.item.head]?.offset, message: owner + "::" + kind + " is not a textbox by " + owner + "::" + name }])
      }
    }
  }
  return { gaps, visits }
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

/** One gate test with what its own body does for certain. */
type Journey = GateTest & {
  file: string
  offset: number
  unread?: string
  /** Where the test may return before its end. */
  leaves?: number
  /** The assertions its own body comes to, in order; not those behind a return, a panic or `if false`. */
  reached: Array<{ offset: number; names: Set<string> }>
  /** Where it first uses a control of each page. */
  used: Map<Area, number>
  /** The surfaces it opens a window on itself. */
  opens: Set<string>
  windows: number
}
/** What `body` runs by itself, in order. A closure runs when somebody calls it, which is not followed. */
function runOf(body: Expr) {
  const seen: Expr[] = []
  let leaves: number | undefined
  /** Whether what follows `expr` still runs. */
  const run = (expr: Expr): boolean => {
    switch (expr.kind) {
      case "closure": return true
      case "return":
        if (expr.value) run(expr.value)
        leaves ??= expr.offset
        return false
      case "block":
        for (const step of expr.statements) {
          if (step.kind === "use") continue
          if (step.value && !run(step.value)) return false
          if (step.kind === "let" && step.otherwise) run(step.otherwise)
        }
        return !expr.tail || run(expr.tail)
      case "if": {
        if (!run(expr.condition)) return false
        const then = isName(expr.condition, "false") || run(expr.then)
        return (!expr.otherwise || run(expr.otherwise)) || then
      }
      case "match": return run(expr.scrutinee) && (expr.arms.map(arm => (!arm.guard || run(arm.guard)) && run(arm.body)).some(Boolean) || !expr.arms.length)
      case "loop":
        if (expr.parts.every(run)) run(expr.body)
        return true
      default: {
        if (!partsOf(expr).every(run)) return false
        seen.push(expr)
        if (expr.kind === "opaque") return !/^(?:break|continue|(?:panic|todo|unimplemented|unreachable)!)$/.test(expr.text)
        return !(expr.kind === "call" && expr.callee.kind === "path" && /^process::(?:exit|abort)$/.test(expr.callee.segments.slice(-2).join("::")))
      }
    }
  }
  run(body)
  return { seen, leaves }
}
/** The tests of a gate file, read statement by statement. */
function readJourneys(raw: string, file: string, tests: GateTest[]): Journey[] {
  const tokens = lexRust(raw, file)
  const aliases = collectUseAliases(tokens, file)
  for (const { path } of expandUseBindings(tokens, file)) if (path.length > 1 && !aliases.has(path.at(-1)!)) aliases.set(path.at(-1)!, path)
  const functions = new Map<string, RustItem>()
  const visit = (from: number, to: number) => {
    for (const item of parseItems(tokens, file, from, to)) {
      if (item.kind === "mod" && item.body) visit(item.body[0] + 1, item.body[1])
      if (item.kind === "fn" && item.name && item.body && !functions.has(item.name)) functions.set(item.name, item)
    }
  }
  visit(0, tokens.length)
  /** The helpers of the file that end in one of `names`, those included. */
  const helpersOf = (names: string[]) => {
    const known = new Set(names)
    for (let before = -1; before !== known.size;) {
      before = known.size
      for (const [name, item] of functions) {
        if (!tests.some(one => one.name === name) && tokens.slice(...item.body!).some(tok => tok.kind === "ident" && known.has(tok.value))) known.add(name)
      }
    }
    return known
  }
  const inputs = helpersOf(INPUT)
  const openers = helpersOf([...WINDOW, "open_window", "window"])
  const byOffset = new Map(tokens.map((tok, idx) => [tok.offset ?? -1, idx]))
  /** The names of the macro call at `idx`, written the way `GateTest.assertions` has them. */
  const namesAt = (idx: number) => {
    let to = idx + 2
    for (let depth = 0; to < tokens.length; to += 1) {
      if (tokens[to]!.kind !== "punct") continue
      if (["(", "[", "{"].includes(tokens[to]!.value)) depth += 1
      if ([")", "]", "}"].includes(tokens[to]!.value) && (depth -= 1) === 0) break
    }
    const names = new Set<string>()
    for (let step = idx; step < to; step += 1) if (tokens[step]!.kind === "ident") names.add(tokens[step]!.value)
    for (const { path } of chainsIn(tokens, idx, to)) names.add(path.join("::"))
    return names
  }
  const spelled = (names: Set<string>) => [...names].sort().join(" ")
  /** The page whose control `expr` names: by its key (`models/send`) or a constant of its crate. */
  const pageOf = (expr: Expr) => AREAS.find(area => [...below(expr)].some(part => (part.kind === "text" && part.value.startsWith(area + "/"))
    || (part.kind === "path" && resolveAliases(part.segments, aliases)[0] === rustIdent("feature-" + area))))

  return tests.map((test): Journey => {
    const item = functions.get(test.name)
    const one: Journey = { ...test, file, offset: tokens[item?.head ?? 0]?.offset ?? 0, reached: [], used: new Map(), opens: new Set(), windows: 0 }
    if (!item) return one
    one.windows = tokens.slice(...item.body!).filter(tok => tok.kind === "ident" && tok.value === "open_window").length
    let body: Expr
    try {
      body = readBody(tokens, ...item.body!)
    } catch (error) {
      one.unread = (error as Error).message
      return one
    }
    const { seen, leaves } = runOf(body)
    one.leaves = leaves
    // An assertion some builds leave out is not among those of the test.
    const always = new Set(test.assertions.map(spelled))
    for (const expr of seen) {
      if (expr.kind === "opaque" && /^assert(?:_eq|_ne)?!$/.test(expr.text)) {
        const names = namesAt(byOffset.get(expr.offset)!)
        if (always.has(spelled(names))) one.reached.push({ offset: expr.offset, names })
        continue
      }
      const name = expr.kind === "method" ? expr.name : expr.kind === "call" && expr.callee.kind === "path" ? expr.callee.segments.at(-1)! : undefined
      if (!name || (expr.kind !== "method" && expr.kind !== "call")) continue
      if (openers.has(name)) {
        for (const arg of expr.args) if (arg.kind === "path" && arg.segments.at(-2) === "Surface") one.opens.add(arg.segments.at(-1)!)
      }
      const page = inputs.has(name) ? expr.args.map(pageOf).find(area => area !== undefined) : undefined
      if (page && !one.used.has(page)) one.used.set(page, expr.offset)
    }
    return one
  })
}

/** Throws with every violation listed; returns what was checked otherwise. */
export function checkG8(files: Map<string, string>, rules: Pick<ReturnType<typeof checkPolicy>, "layers">, gate: G8Gate = G8_GATE) {
  const { violations, actions, tests } = collectG8Violations(files, rules, gate)
  assert(violations.length === 0,
    "G8 " + violations.length + " product entry violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return { entries: Object.keys(PRODUCT_ENTRIES).length, actions, proofs: PROOFS.length, tests }
}
