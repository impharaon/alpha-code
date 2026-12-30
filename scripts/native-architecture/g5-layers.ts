// The part of G5 that keeps what lies around the domains to its own work (ADR-059#runtime, ADR-060#boundaries).
//   background-work: `runtime/` alone starts threads, and nobody drops that work was refused. Who says whether work was taken is
//     read off what it answers: a refusal of a lane (`TaskSubmitError`, `Refused`), or what a start or another one of these said.
//     It is dropped by `.ok();`, `let _ =`, `drop(…)` or by saying nothing of it: whoever asked cannot ask again, and nobody is told.
//     To turn it into another error before changes nothing of that; to put the work back there, to ask again or to tell somebody does.
//   composition-decision: the composition connects. It goes round and waits for nothing by itself, for a while or for as long as it
//     takes, there or in a function or a closure of its own that it calls there; no plain condition of it refuses, on whichever side of
//     it and however it is written, and it picks no value that a domain, an adapter or a contract defines by two facts or more. What
//     follows an `if` that returns is the other side of it, and so part of the same choice.
//   binding-decision: a binding puts one answer of a domain into words. A state that it picks by two facts or more is the answer
//     itself, and belongs to who has the facts. Words, signs and colours are its own: they are `codepuppy-ui`'s.
// A finding is known by its file, its function and `found`, so it counts as another one once what it goes by changes. ANSWERS has
// those that are right where they stand, each with its reason. UNSETTLED has those nobody judged or moved yet: `check.ts` lists them,
// nothing joins them, and one that is gone leaves. What the files of OBSERVED have is listed as well, and fails nothing.
// Not seen: a refusal that travels in another error, work a library or another crate starts, an answer that is taken and then left
// alone, a choice that comes to a yes or no, a number or a place in a list, one by a single fact, one that somebody writes into a
// name and gives later, state kept behind a lock, and a loop that waits by going through a channel, behind two functions or more, or
// in a closure that it hands to somebody.
import type { Expr, Pattern } from "./rust-expr"
import { fileReferences, lineOf, type ModuleNode, type ReferenceOptions, walkModules } from "./rust-items"
import { below, type Func, functionsOf, paramsOf, partsOf, type Use, usesOf } from "./rust-walk"
import { ANSWERS, OBSERVED, UNSETTLED } from "./g5-layer-answers"

export type LayerRule = "background-work" | "composition-decision" | "binding-decision"
export type LayerFinding = { rule: LayerRule; file: string; line: number; fn: string; found: string; why: string }
export type LayerAnswer = { file: string; fn: string; found: string; reason: string }
/** By file, the function and what was found in it. */
export type LayerList = Readonly<Record<string, readonly string[]>>
export type LayerOptions = { answers?: readonly LayerAnswer[]; unsettled?: LayerList; observed?: readonly string[] }
type Crate = { name: string; dir: string; layer: string; root: ModuleNode; roots: ModuleNode[] }

/** What a lane says of work it did not take. */
const REFUSALS = ["TaskSubmitError", "Refused"]
/** Is given what happens when it was refused. */
const ON_REFUSAL = new Set(["map_err", "inspect_err", "or_else", "unwrap_or_else", "map_or_else", "is_err_and"])
/** Leaves an answer as it is, or keeps less of it. */
const PASSES = new Set([...ON_REFUSAL, "ok", "err", "is_ok", "is_err", "is_ok_and", "map", "map_or", "inspect", "and", "and_then", "or", "unwrap_or", "unwrap_or_default"])
/** Goes on once something happened, or a while later. */
const WAITS = new Set(["sleep", "park", "park_timeout", "wait", "wait_while", "wait_timeout", "wait_timeout_while", "recv", "recv_timeout"])
const OF_LANGUAGE = new Set(["push", "send", "insert", "remove"])
/** Says that it cannot be, and does not go on. */
const STOPS = new Set(["panic!", "unreachable!"])
/** Wraps an answer without saying anything itself. */
const WRAPS = new Set(["Some", "Ok", "Err"])

/** What a function answers with, as written. */
function answerOf({ node: { tokens }, item }: Func) {
  let open = item.head + 2
  for (let depth = 0; open < item.body![0] && (depth > 0 || tokens[open]!.value !== "("); open += 1) {
    if (tokens[open]!.value === "<") depth += 1
    if (tokens[open]!.value === ">" && tokens[open - 1]!.value !== "-") depth -= 1
  }
  let at = open
  for (let depth = 0; at < item.body![0]; at += 1) {
    if (tokens[at]!.value === "(") depth += 1
    if (tokens[at]!.value === ")" && (depth -= 1) === 0) break
  }
  const answer = tokens.slice(at + 1, item.body![0]).map(tok => tok.value)
  const end = answer.indexOf("where")
  return answer[0] === "-" ? answer.slice(2, end === -1 ? undefined : end) : []
}

/** What a chain of methods is called on in the end. */
function rootOf(expr: Expr): Expr {
  return expr.kind === "method" ? rootOf(expr.receiver) : expr.kind === "try" || expr.kind === "lend" ? rootOf(expr.value) : expr
}
/** The parts of `expr` that are evaluated with it: what a closure does comes later. */
function* now(expr: Expr): Generator<Expr> {
  yield expr
  if (expr.kind !== "closure") for (const part of partsOf(expr)) yield* now(part)
}
/** What `expr` may end with, and what it returns on the way. */
function* endsOf(expr: Expr): Generator<Expr> {
  for (const part of now(expr)) if (part.kind === "return" && part.value) yield part.value
  if (expr.kind === "block" && expr.tail) yield expr.tail
}
/** What `expr` comes to when nothing in it decides otherwise. */
function endOf(expr: Expr | undefined): Expr | undefined {
  if (expr?.kind === "return" || expr?.kind === "try") return endOf(expr.value)
  if (expr?.kind !== "block") return expr
  const last = expr.statements.at(-1)
  return endOf(expr.tail ?? (last?.kind === "expr" && ["return", "try"].includes(last.value.kind) ? last.value : undefined))
}
/** Whether `expr` returns on every way through it. */
function leaves(expr: Expr | undefined): boolean {
  if (expr?.kind === "return") return true
  if (expr?.kind === "if") return leaves(expr.then) && leaves(expr.otherwise)
  if (expr?.kind === "match") return expr.arms.every(arm => leaves(arm.body))
  return expr?.kind === "block" && (leaves(expr.tail) || expr.statements.some(step => step.kind === "expr" && leaves(step.value)))
}
function namesOf(pattern: Pattern): string[] {
  if (pattern.kind === "bind") return [pattern.name, ...(pattern.inner ? namesOf(pattern.inner) : [])]
  if (pattern.kind === "struct") return pattern.fields.flatMap(field => namesOf(field.pattern))
  return "items" in pattern ? pattern.items.flatMap(namesOf) : []
}

export function findInLayers(files: Map<string, string>, crates: Map<string, Crate>, app: Crate, options: ReferenceOptions): LayerFinding[] {
  const found = new Map<string, LayerFinding>()
  const within = app.dir + "/src/"
  const nodes = app.roots.flatMap(walkModules).filter(node => node.file.startsWith(within))
  const chains = new Map<string, Map<number, string[]>>()
  for (const { file, tokens } of nodes) {
    if (!chains.has(file)) chains.set(file, new Map(fileReferences(file, tokens, options).filter(ref => ref.kind !== "use").map(ref => [ref.offset, ref.chain])))
  }
  const chainOf = (one: Func, expr: Expr) => (expr.kind === "path" ? (chains.get(one.node.file)!.get(expr.offset) ?? expr.segments) : [])
  const functions = nodes.flatMap(functionsOf)
  /** The closed sets a value can be of, but for those of the design system. */
  const closed = new Set([...crates.values()].filter(crate => crate.layer !== "ui").flatMap(crate => crate.roots.flatMap(walkModules).flatMap(node =>
    node.items.filter(item => item.kind === "enum" && item.name).map(item => [crate.name.replace(/-/g, "_"), ...node.path, item.name].join("::")))))
  const tell = (rule: LayerRule, one: Func, offset: number | undefined, what: string, why: string) => {
    const file = one.node.file.slice(within.length)
    const line = lineOf(files.get(one.node.file) ?? "", offset)
    found.set([rule, file, line, what].join("|"), { rule, file, line, fn: one.name, found: what, why })
  }

  /** The scopes of a function: what is started in one is joined where it ends. */
  const scopesOf = (one: Func) => new Set([...below(one.body!)].flatMap(expr => (
    expr.kind === "call" && chainOf(one, expr.callee).slice(-2).join("::") === "thread::scope"
      ? expr.args.flatMap(arg => (arg.kind === "closure" ? arg.params.flatMap(namesOf) : []))
      : []
  )))
  /** Whether `expr` starts a thread that nobody joins where it starts. Whoever is given something to `spawn` is a builder of threads,
   *  made here, handed in or kept by somebody, but for a scope. */
  const isStart = (one: Func, expr: Expr): boolean => {
    if (expr.kind === "call") return ["thread::spawn", "Builder::spawn"].includes(chainOf(one, expr.callee).slice(-2).join("::"))
    if (expr.kind !== "method" || expr.name !== "spawn" || expr.args.length !== 1) return false
    const root = rootOf(expr.receiver)
    return !(root.kind === "path" && root.segments.length === 1 && scopesOf(one).has(root.segments[0]!))
  }
  /** Who says whether work was taken: by name, and the file that knows it by that name alone. */
  const admits = new Map<string, "bool" | "Result">()
  const nameOf = (expr: Expr) => (expr.kind === "method" ? expr.name : expr.kind === "call" && expr.callee.kind === "path" ? expr.callee.segments.at(-1)! : "")
  const answers = (one: Func, expr: Expr) => admits.get(nameOf(expr)) ?? admits.get(one.node.file + "|" + nameOf(expr))
  const isAsked = (one: Func, expr: Expr) => isStart(one, expr) || !!answers(one, expr)
  /** Whether `expr` says what a start or somebody who was asked said. */
  const says = (one: Func, expr: Expr | undefined): boolean => {
    if (!expr || isAsked(one, expr)) return !!expr
    if (expr.kind === "method") return PASSES.has(expr.name) && says(one, expr.receiver)
    if (expr.kind === "try") return says(one, expr.value)
    if (expr.kind === "call") return WRAPS.has(nameOf(expr)) && expr.args.some(arg => says(one, arg))
    if (expr.kind === "opaque") return ["&&", "!"].includes(expr.text) && expr.parts.some(part => says(one, part))
    if (expr.kind === "match") return says(one, expr.scrutinee) || expr.arms.some(arm => says(one, arm.body))
    if (expr.kind === "if") return [expr.condition, expr.then, expr.otherwise].some(part => says(one, part))
    return expr.kind === "block" && [...endsOf(expr)].some(end => says(one, end))
  }
  /** The functions that answer nothing, by a name nobody has who answers: they are called for what they do. */
  const silent = new Set(functions.filter(one => one.name !== "drop" && !answerOf(one).length).map(one => one.name))
  for (const one of functions) if (answerOf(one).length) silent.delete(one.name)
  /** Whether what is done on a refusal does something about it: puts the work back, asks again or tells somebody. What turns it into
   *  another answer does not, and neither does what has nothing at hand but the refusal itself. */
  const acts = (one: Func, handler: Expr | undefined, named = new Set<string>()): boolean => {
    if (handler?.kind === "path" && handler.segments.length === 1) {
      const name = handler.segments[0]!
      if (named.has(name)) return false
      named.add(name)
      const own = [...below(one.body!)].flatMap(part => (part.kind === "block" ? part.statements : [])).find(step => step.kind === "let" && namesOf(step.pattern).includes(name))
      return own?.kind === "let" ? own.value?.kind === "closure" && acts(one, own.value, named) : paramsOf(one).includes(name)
    }
    if (handler?.kind !== "closure") return false
    const parts = [...below(handler.body)]
    const steps = parts.flatMap(part => (part.kind === "block" ? part.statements : []))
    const own = [...handler.params, ...steps.flatMap(step => (step.kind === "let" ? [step.pattern] : []))].flatMap(namesOf)
    const isOfOthers = (part: Expr) => [...below(part)].some(inner => inner.kind === "path" && inner.segments.length === 1 && /^[a-z_]/.test(inner.segments[0]!) && !own.includes(inner.segments[0]!))
    return parts.some(part => {
      if (part.kind === "assign") return isOfOthers(part.target)
      if (part.kind === "opaque") return STOPS.has(part.text)
      if (part.kind !== "method" && part.kind !== "call") return false
      if (part.kind === "call" && acts(one, part.callee, named)) return true
      const isDone = OF_LANGUAGE.has(nameOf(part)) || silent.has(nameOf(part)) || (nameOf(part) !== "drop" && steps.some(step => step.kind === "expr" && step.value === part))
      return isDone && [...(part.kind === "method" ? [part.receiver] : []), ...part.args].some(isOfOthers)
    })
  }
  const isPrivate = (one: Func) => one.item.visibility === "private"
  /** By what `one` is known as one of `those`: a name others have as well says nothing. */
  const knownBy = (one: Func, those: Func[]) => {
    const others = functions.filter(other => other.name === one.name && (isPrivate(one) ? other.node.file === one.node.file : !isPrivate(other)))
    return others.every(other => those.includes(other)) ? (isPrivate(one) ? one.node.file + "|" + one.name : one.name) : undefined
  }
  const usesIn = new Map<Func, Map<Expr, Use>>()
  /** The closure of `one` that `expr` calls, by its name or where it is written: what it does is done there. */
  const calledBy = (one: Func, expr: Expr) => {
    if (expr.kind !== "call") return undefined
    if (!usesIn.has(one)) usesIn.set(one, usesOf(one))
    const callee = usesIn.get(one)!.get(expr.callee)?.binding.value ?? expr.callee
    return callee.kind === "closure" ? callee : undefined
  }
  /** The functions of the composition that wait: whoever calls one waits there. Nobody is known yet while they are looked for. */
  const waiters = new Set<string | undefined>()
  const isWait = (one: Func, expr: Expr): boolean => {
    const called = calledBy(one, expr)
    if (called) return [...now(called.body)].some(part => isWait(one, part))
    const name = nameOf(expr)
    return WAITS.has(name) || waiters.has(name) || waiters.has(one.node.file + "|" + name)
  }
  const waiting = functions.filter(one => one.node.path[0] === "composition" && one.body && [...now(one.body)].some(part => isWait(one, part)))
  for (const one of waiting) waiters.add(knownBy(one, waiting))
  for (const one of functions) {
    if (one.node.path[0] === "runtime" && isPrivate(one)) continue
    if (answerOf(one).some(part => REFUSALS.includes(part))) admits.set(one.name, "Result")
  }
  for (let before = -1; before !== admits.size; ) {
    before = admits.size
    const kindOf = (one: Func) => (["bool", "Result"] as const).find(kind => kind === answerOf(one)[0])
    const saying = functions.filter(one => one.body && one.node.path[0] !== "runtime" && kindOf(one) && says(one, one.body))
    // Nor does one of the collections and channels of the language.
    for (const one of saying) {
      const name = knownBy(one, saying)
      if (name && !OF_LANGUAGE.has(one.name) && !admits.has(name)) admits.set(name, kindOf(one)!)
    }
  }

  for (const one of functions) {
    const layer = one.node.path[0]
    if (layer === "runtime") continue
    if (!one.body) {
      const words = one.node.tokens.slice(...one.item.body!).map(tok => tok.value)
      if (words.includes("spawn") || layer === "composition" || layer === "bindings") {
        tell(layer === "composition" ? "composition-decision" : layer === "bindings" ? "binding-decision" : "background-work", one, one.node.tokens[one.item.head]?.offset, "cannot be read", `cannot be read (${one.unread})`)
      }
      continue
    }
    for (const expr of below(one.body)) if (isStart(one, expr)) tell("background-work", one, expr.offset, "starts a thread", "starts a thread of its own; `runtime/` starts, bounds, cancels and joins what is done in the background")
    dropped(one, one.body, false)
    if (layer === "composition") {
      for (const expr of below(one.body)) {
        if (expr.kind !== "loop") continue
        // A closure that is only built there, or handed to somebody, does later what it does.
        const waits = [expr.body, ...expr.parts].flatMap(part => [...now(part)]).find(part => isWait(one, part))
        if (waits) tell("composition-decision", one, waits.offset, "waits in a loop", "goes round and waits by itself; how often and how long something is tried belongs to who owns it")
      }
      decided(one, "composition-decision")
    }
    if (layer === "bindings") decided(one, "binding-decision")
  }
  const sorted = [...found.values()].sort((a, b) => (a.file < b.file ? -1 : a.file > b.file ? 1 : a.line - b.line))
  // The second of the same in a function is another one.
  const times = new Map<string, number>()
  return sorted.map(one => {
    const name = [one.file, one.fn, one.found].join("|")
    times.set(name, (times.get(name) ?? 0) + 1)
    return times.get(name) === 1 ? one : { ...one, found: `${one.found} (${times.get(name)})` }
  })

  /** Tells of every start and every hand-over in `expr` whose answer nobody takes; `isTaken` says whether somebody takes that of `expr`.
   *  A `Result` that stands for itself (`isBare`) is none: the compiler has it taken, so another method has the same name. */
  function dropped(one: Func, expr: Expr, isTaken: boolean, isBare = false): void {
    if (!isTaken && (isStart(one, expr) || (answers(one, expr) && !(isBare && answers(one, expr) === "Result")))) {
      const of = isStart(one, expr) ? "the start of a thread" : nameOf(expr)
      tell("background-work", one, expr.offset, "drops what " + of + " says", `drops what ${of} says; one that was refused may be asked for again, or the user is told`)
    }
    if (expr.kind === "block") {
      for (const step of expr.statements) {
        if (step.kind === "expr") dropped(one, step.value, false, true)
        if (step.kind === "let" && step.value) dropped(one, step.value, step.pattern.kind !== "any")
        if (step.kind === "let" && step.otherwise) dropped(one, step.otherwise, true)
      }
      if (expr.tail) dropped(one, expr.tail, isTaken || (expr === one.body && answerOf(one).length > 0), true)
      return
    }
    if (expr.kind === "if") {
      dropped(one, expr.condition, true)
      for (const part of [expr.then, expr.otherwise]) if (part) dropped(one, part, isTaken)
      return
    }
    if (expr.kind === "match") {
      dropped(one, expr.scrutinee, true)
      for (const arm of expr.arms) dropped(one, arm.body, isTaken)
      return
    }
    if (expr.kind === "loop") {
      for (const part of expr.parts) dropped(one, part, true)
      return dropped(one, expr.body, false)
    }
    if (expr.kind === "assign") return dropped(one, expr.value, !(expr.target.kind === "path" && expr.target.segments.join() === "_"))
    if (expr.kind === "method") {
      dropped(one, expr.receiver, isTaken || !PASSES.has(expr.name) || (ON_REFUSAL.has(expr.name) && acts(one, expr.args[0])))
      for (const arg of expr.args) dropped(one, arg, true)
      return
    }
    const isDrop = expr.kind === "call" && expr.callee.kind === "path" && expr.callee.segments.at(-1) === "drop"
    for (const part of partsOf(expr)) dropped(one, part, !isDrop)
  }

  /** Tells of every choice of `one` that comes to one of several values of a closed set and goes by two facts or more, and in the
   *  composition of every refusal by a plain condition. A choice inside another one is part of it, but for a refusal that nothing was
   *  told of. A `match` of one answer goes by that answer alone, whatever it took to ask for it. */
  function decided(one: Func, rule: "composition-decision" | "binding-decision") {
    /** What was told of the choice that each of these is part of. */
    const within = new Map<Expr, Set<string>>()
    const makes = (expr: Expr, type: string, names: Iterable<string>, facts: Iterable<string>) => {
      const [name, by] = [type.split("::").at(-1)!, [...new Set(facts)].sort().join(", ")]
      tell(rule, one, expr.offset, `${name} by ${by}`, `makes ${name} (${[...names].sort().join(", ")}) out of ${by}; whoever has the facts gives the answer`)
    }
    for (const expr of below(one.body!)) {
      const refusal = rule === "composition-decision" ? refusalOf(one, expr) : undefined
      if (expr.kind === "method" && refusal) makes(expr, refusal.type, [refusal.name], refusal.facts)
      if (expr.kind !== "match" && expr.kind !== "if") continue
      const told = within.get(expr)
      if (told) {
        if (refusal && !told.has(refusal.type)) makes(expr, refusal.type, [refusal.name], refusal.facts)
        continue
      }
      const [parts, of] = [new Set<Expr>(), new Set<string>()]
      const { facts, values } = chosen(one, expr, [], parts)
      for (const part of parts) within.set(part, of)
      for (const [type, names] of values) {
        if ((facts.size < 2 || names.size < 2) && refusal?.type !== type) continue
        of.add(type)
        makes(expr, type, names, facts)
      }
    }
    for (const block of below(one.body!)) if (block.kind === "block") inSteps(block)

    /** Tells of what the steps of a block come to together: what follows an `if` that returns is the other side of it. */
    function inSteps(block: Expr & { kind: "block" }) {
      const ways: Array<Choice & { expr: Expr; parts: Set<Expr> }> = []
      const bound: string[] = []
      const add = (expr: Expr, end = expr, facts: string[] = []) => {
        const [parts, of]: [Set<Expr>, Choice] = [new Set(), { facts: new Set(facts), values: new Map() }]
        gives(one, end, bound, parts, of)
        ways.push({ ...of, expr, parts })
      }
      const isLeft = (expr: Expr) => [...now(expr)].some(part => part.kind === "return")
      const goThrough = (expr: Expr & { kind: "block" }) => {
        for (const step of expr.statements) {
          if (step.kind === "let" && step.value && step.otherwise) {
            add(step.value, step.otherwise, factsOf(step.value, bound))
            bound.push(...namesOf(step.pattern))
          } else if (step.kind === "let" && step.value && isLeft(step.value)) {
            add(step.value)
            // What the name gets is no answer yet: what is returned on the way is.
            const returned = [...now(step.value)].flatMap(part => (part.kind === "return" ? valuesOf(one, part) : []))
            const { values } = ways.at(-1)!
            for (const [type, names] of values) {
              for (const name of names) if (!returned.some(value => value.type === type && value.name === name)) names.delete(name)
              if (!names.size) values.delete(type)
            }
          }
          if (step.kind !== "expr") continue
          if (step.value.kind === "loop" && step.value.body.kind === "block") goThrough(step.value.body)
          else if (isLeft(step.value)) add(step.value)
        }
      }
      goThrough(block)
      if (!ways.length) return
      const last = endOf(block)
      const [refusal] = rule === "composition-decision" && last?.kind === "call" && nameOf(last) === "Err" ? last.args.flatMap(arg => valuesOf(one, arg)) : []
      // Refused is what none of the conditions before let go; one that refuses with the same was told of.
      const by = block.statements.flatMap(step => (step.kind === "expr" && step.value.kind === "if" && isPlain(step.value) && leaves(step.value.then) ? [step.value] : []))
        .filter(expr => refusalOf(one, expr)?.type !== refusal?.type)
      if (refusal && by.length) makes(by[0]!, refusal.type, [refusal.name], by.flatMap(expr => factsOf(expr.condition, [])))
      if (block.tail) add(block.tail)
      for (const type of new Set(ways.flatMap(way => [...way.values.keys()]))) {
        const those = ways.filter(way => way.values.has(type))
        const [facts, names] = [those.flatMap(way => [...way.facts]), those.flatMap(way => [...way.values.get(type)!])]
        if (those.length < 2 || new Set(facts).size < 2 || new Set(names).size < 2) continue
        if (those.some(way => [...way.parts].some(part => within.get(part)?.has(type)))) continue
        makes(those[0]!.expr, type, new Set(names), facts)
      }
    }
  }
  type Choice = { facts: Set<string>; values: Map<string, Set<string>> }
  /** What the choice `expr` goes by, and what it may come to. `bound` are the names its surroundings took out of what they went by,
   *  `parts` gets the choices it is made of. */
  function chosen(one: Func, expr: Expr & { kind: "match" | "if" }, bound: string[], parts: Set<Expr>): Choice {
    parts.add(expr)
    const of: Choice = { facts: new Set(), values: new Map() }
    if (expr.kind === "match") {
      for (const item of expr.scrutinee.kind === "tuple" ? expr.scrutinee.items : [expr.scrutinee]) {
        const whole = [...new Set(factsOf(item, bound))].join("+")
        if (whole) of.facts.add(whole)
      }
      for (const arm of expr.arms) {
        const own = [...bound, ...namesOf(arm.pattern)]
        if (arm.guard) factsOf(arm.guard, own).forEach(fact => of.facts.add(fact))
        gives(one, arm.body, own, parts, of)
      }
      return of
    }
    factsOf(expr.condition, bound).forEach(fact => of.facts.add(fact))
    gives(one, expr.then, [...bound, ...[...now(expr.condition)].flatMap(part => (part.kind === "test" ? namesOf(part.pattern) : []))], parts, of)
    if (expr.otherwise) gives(one, expr.otherwise, bound, parts, of)
    return of
  }
  /** Adds to `of` what `end` gives, and what the choices in it go by where they give something. */
  function gives(one: Func, end: Expr, own: string[], parts: Set<Expr>, of: Choice): void {
    if (end.kind === "match" || end.kind === "if") {
      const inner = chosen(one, end, own, parts)
      if (inner.values.size) inner.facts.forEach(fact => of.facts.add(fact))
      inner.values.forEach((names, type) => of.values.set(type, new Set([...(of.values.get(type) ?? []), ...names])))
    } else if (end.kind === "block") {
      for (const step of end.statements) if (step.kind === "expr" && [...now(step.value)].some(part => part.kind === "return")) gives(one, step.value, own, parts, of)
      if (end.tail) gives(one, end.tail, own, parts, of)
    } else for (const { type, name } of valuesOf(one, end)) of.values.set(type, (of.values.get(type) ?? new Set()).add(name))
  }
  /** Whether `expr` goes by a plain condition, alone or beside an answer. What `if let` does by itself is to read one. */
  function isPlain(expr: Expr) {
    if (expr.kind === "match") return expr.arms.every(({ pattern }) => pattern.kind === "any" || (pattern.kind === "literal" && ["true", "false"].includes(pattern.text)))
    if (expr.kind !== "if") return false
    const parts = expr.condition.kind === "opaque" && expr.condition.operators ? expr.condition.parts : [expr.condition]
    return parts.some(part => ![...now(part)].some(inner => inner.kind === "test"))
  }
  /** What `expr` refuses with by a plain condition, on whichever side of it, and what that goes by. */
  function refusalOf(one: Func, expr: Expr): { type: string; name: string; facts: string[] } | undefined {
    if (expr.kind === "method" && ["ok_or", "ok_or_else"].includes(expr.name)) {
      const by = askedBy(expr.receiver)
      const [refusal] = expr.args.flatMap(arg => valuesOf(one, arg.kind === "closure" ? arg.body : arg))
      return by && refusal && { ...refusal, facts: factsOf(by, []) }
    }
    if ((expr.kind !== "if" && expr.kind !== "match") || !isPlain(expr)) return undefined
    const sides = expr.kind === "if" ? [expr.then, expr.otherwise] : expr.arms.map(arm => arm.body)
    const ends = [...(expr.kind === "if" ? [...endsOf(expr.then), expr.then] : []), ...sides.flatMap(side => endOf(side) ?? [])]
    const [refusal] = ends.flatMap(end => (end.kind === "call" && nameOf(end) === "Err" ? end.args : [])).flatMap(value => valuesOf(one, value))
    return refusal && { ...refusal, facts: factsOf(expr.kind === "if" ? expr.condition : expr.scrutinee, []) }
  }
  /** The condition that `expr` is there by: `c.then_some(…)`, `c.then(…)` and `….filter(c)`. */
  function askedBy(expr: Expr): Expr | undefined {
    if (expr.kind !== "method") return undefined
    return ["then", "then_some"].includes(expr.name) ? expr.receiver : expr.name === "filter" ? expr.args[0] : askedBy(expr.receiver)
  }
  /** What a condition looks at: names and members, without what is asked of them. `own` are names for what is one of the facts already;
   *  a member of one is a fact of its own, but for what a closure is `given`. Constants are none. */
  function factsOf(expr: Expr, own: string[], given: string[] = []): string[] {
    const place = placeOf(expr)
    if (place) return own.includes(place) || given.includes(place.split(".")[0]!) || ["true", "false"].includes(place) ? [] : [place]
    if (expr.kind === "closure") return factsOf(expr.body, own, [...given, ...expr.params.flatMap(namesOf)])
    if (expr.kind === "call" && expr.callee.kind === "path") {
      const facts = expr.args.flatMap(arg => factsOf(arg, own, given))
      return facts.length || /^[A-Z]/.test(expr.callee.segments.at(-1)!) ? facts : [expr.callee.segments.at(-1)! + "()"]
    }
    return partsOf(expr).flatMap(part => factsOf(part, own, given))
  }
  function placeOf(expr: Expr): string | undefined {
    if (expr.kind === "path") return expr.segments.length === 1 && /^[a-z_]/.test(expr.segments[0]!) ? expr.segments[0]! : undefined
    if (expr.kind !== "field") return undefined
    const of = placeOf(expr.receiver)
    return of && of + "." + expr.name
  }
  /** The values of closed sets that `expr` is, but for the words and signs of the design system. */
  function valuesOf(one: Func, expr: Expr): Array<{ type: string; name: string }> {
    if (expr.kind === "return") return expr.value ? valuesOf(one, expr.value) : []
    if (expr.kind === "tuple") return expr.items.flatMap(item => valuesOf(one, item))
    if (expr.kind === "call" && expr.callee.kind === "path") {
      return WRAPS.has(expr.callee.segments.join("::")) ? expr.args.flatMap(arg => valuesOf(one, arg)) : valueOf(one, chainOf(one, expr.callee))
    }
    if (expr.kind === "struct") return valueOf(one, chains.get(one.node.file)!.get(expr.offset) ?? expr.segments)
    return expr.kind === "path" ? valueOf(one, chainOf(one, expr)) : []
  }
  function valueOf(one: Func, chain: string[]) {
    const [type, name] = [chain.slice(0, -1).join("::"), chain.at(-1)!]
    // What the composition calls its own is how it connects, and no answer of a domain.
    const isOwn = one.node.path[0] === "composition" && chain[0] === options.crateIdent
    return /^[A-Z]/.test(name) && closed.has(type) && !isOwn ? [{ type, name }] : []
  }
}

type Report = (rule: LayerRule, crate: string, location: string, message: string) => void

/** What of `found` fails, what is known and not settled, what lies in files another change works on and what is answered; and by name
 *  what the lists have that was not found. */
export function sortLayers(found: readonly LayerFinding[], { answers = ANSWERS, unsettled = UNSETTLED, observed = OBSERVED }: LayerOptions = {}) {
  const nameOf = (one: { file: string; fn: string; found: string }) => `${one.file} ${one.fn}: ${one.found}`
  const [answered, known] = [new Set(answers.map(nameOf)), new Set(Object.entries(unsettled).flatMap(([file, those]) => those.map(one => file + " " + one)))]
  const names = new Set(found.map(nameOf))
  const open = found.filter(one => !answered.has(nameOf(one)))
  const elsewhere = open.filter(one => observed.includes(one.file))
  const own = open.filter(one => !observed.includes(one.file))
  return {
    enforced: own.filter(one => !known.has(nameOf(one))),
    unsettled: own.filter(one => known.has(nameOf(one))),
    observed: elsewhere,
    answered: found.filter(one => answered.has(nameOf(one))),
    void: [...answered, ...known].filter(name => !names.has(name)),
  }
}

export function collectLayerViolations(files: Map<string, string>, crates: Map<string, Crate>, app: Crate, options: ReferenceOptions, report: Report, layers?: LayerOptions) {
  const sorted = sortLayers(findInLayers(files, crates, app, options), layers)
  for (const { rule, file, line, fn, why } of sorted.enforced) report(rule, app.name, `${app.dir}/src/${file}:${line}`, `${fn} ${why}`)
  return sorted
}
