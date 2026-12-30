// The part of G5 that keeps the use cases of the desktop host apart (design §6.10 ①, HC-01, HC-02).
//   host-core-reach: nobody is given the whole host. `HostCore` is what `DesktopHost` lends itself for the length of one call;
//     its name stands where it is defined, made and implemented and nowhere else. An alias, a helper function, a re-export, a
//     closure or a trait of it each has to write the name (or `Self` in one of its `impl` blocks) first, so none of them passes.
//   use-case-state: the state of a use case is written in its own module only. The use cases are those of `use_cases!`; the
//     module of one is where its state is defined, submodules included. Elsewhere the state may be read through a shared
//     reference and changed through the methods its module offers, and is not named in any other way. A method offered on
//     `Own<Scope>` is called as `own::<Scope>().method(…)`; what `Own` has for every use case is for the module alone.
//   host-core-method: `g5-methods.ts`.
import { basename } from "node:path"
import {
  coversFile,
  enforcedScopesOf,
  evaluateHintAnswer,
  type HostMethod,
  LOOKED_THROUGH,
  misplaced,
  reachDetailOf,
  REVIEWED_HINTS,
  type ReviewedHint,
} from "./g5-methods"
import type { LayerOptions } from "./g5-layers"
import { isTestOnlyFile, implHeader, parseItems, type RustItem, lineOf } from "./rust-items"
import { lexRust, type RustToken, stripCfgTestTokens } from "./rules"

export type HostRule = "host-core-reach" | "use-case-state" | "host-core-method"
export type HostCheckOptions = {
  lookedThrough?: readonly string[]
  reviewed?: readonly ReviewedHint[]
  /** Methods present in enforced `LOOKED_THROUGH` files at a prior revision/tree (`methodName -> relFile`). */
  priorEnforced?: Map<string, string>
  layers?: LayerOptions
}
type Report = (rule: HostRule, crate: string, location: string, message: string) => void
type Source = { file: string; tokens: RustToken[]; items: Placed[] }
/** An item with the type whose `impl` block it is in. */
type Placed = { item: RustItem; owner?: string; trait?: string; of?: RustItem }
export type HostUseCase = { name: string; state: string; window?: string; field: string; module?: string; line: number }
type UseCase = HostUseCase

const HOST = "DesktopHost"
const KERNEL = "Kernel"
/** What the host keeps for all of them: clock, ids and lanes, the staged start, waiting links and the windows. */
const KERNEL_FIELDS = ["kernel", "start", "links", "windows"]

const is = (tok: RustToken | undefined, ...values: string[]) => !!tok && tok.kind !== "string" && values.includes(tok.value)

/** Every item of a file: those of its inline modules and `impl` blocks too. */
function itemsOf(tokens: RustToken[], file: string) {
  const found: Placed[] = []
  const visit = (items: RustItem[], owner?: string, trait?: string, of?: RustItem) => {
    for (const item of items) {
      found.push({ item, owner, trait, of })
      if (!item.body) continue
      if (item.kind === "mod") visit(parseItems(tokens, file, item.body[0] + 1, item.body[1]))
      if (item.kind !== "impl") continue
      const header = implHeader(tokens, item)
      visit(parseItems(tokens, file, item.body[0] + 1, item.body[1]), header.selfType.at(-1), header.trait?.at(-1), item)
    }
  }
  visit(parseItems(tokens, file))
  return found
}

/** The names between a `from` and its `to`, with the text in between left out. */
function namesIn(tokens: RustToken[], from: number, to: number) {
  return tokens.slice(from, to).filter(tok => tok.kind === "ident").map(tok => tok.value)
}

/** The members of a struct by name, with the index of each and whether it has a visibility of its own. */
function fieldsOf(tokens: RustToken[], item: RustItem) {
  const fields: Array<{ name: string; index: number; visible: boolean }> = []
  if (!item.body) return fields
  let depth = 0
  let visible = false
  for (let idx = item.body[0] + 1; idx < item.body[1]; idx += 1) {
    const tok = tokens[idx]!
    if (depth === 0 && is(tok, "pub")) visible = true
    if (depth === 0 && tok.kind === "ident" && is(tokens[idx + 1], ":")) fields.push({ name: tok.value, index: idx, visible })
    if (depth === 0 && is(tok, ",")) visible = false
    if (is(tok, "(", "[", "{", "<")) depth += 1
    if (is(tok, ")", "]", "}") || (is(tok, ">") && !is(tokens[idx - 1], "-"))) depth -= 1
  }
  return fields
}

/** The use cases of `use_cases! { Case(State, Window, Effect): field, carry; … }`. */
function listed(tokens: RustToken[], body: [number, number], raw: string) {
  const cases: UseCase[] = []
  for (let idx = body[0] + 1; idx < body[1]; idx += 1) {
    if (tokens[idx]!.kind !== "ident" || !is(tokens[idx + 1], "(")) continue
    const name = tokens[idx]!.value
    const line = lineOf(raw, tokens[idx]!.offset)
    let depth = 0
    const parts: string[][] = [[]]
    for (idx += 1; idx < body[1]; idx += 1) {
      const tok = tokens[idx]!
      if (is(tok, "(", "<")) depth += 1
      if (is(tok, ")", ">") && (depth -= 1) === 0) break
      if (depth === 1 && is(tok, ",")) parts.push([])
      else if (tok.kind === "ident") parts.at(-1)!.push(tok.value)
    }
    if (is(tokens[idx + 1], ":")) cases.push({ name, state: parts[0]!.at(-1) ?? "", window: parts[1]?.at(-1), field: tokens[idx + 2]?.value ?? "", line })
    while (idx < body[1] && !is(tokens[idx], ";")) idx += 1
  }
  return cases
}

/** The macro call `name! { … }` of a file. */
function callOf(tokens: RustToken[], name: string): [number, number] | undefined {
  const at = tokens.findIndex((tok, idx) => is(tok, name) && is(tokens[idx + 1], "!") && is(tokens[idx + 2], "{", "("))
  if (at === -1) return undefined
  let depth = 0
  for (let idx = at + 2; idx < tokens.length; idx += 1) {
    if (is(tokens[idx], "{", "(")) depth += 1
    if (is(tokens[idx], "}", ")") && (depth -= 1) === 0) return [at + 2, idx]
  }
  return undefined
}

/** Every `use …;`, in functions too, and whether it hands on what it names. */
function usesIn(tokens: RustToken[]) {
  return tokens.flatMap((tok, idx) => {
    if (tok.kind !== "ident" || tok.value !== "use" || is(tokens[idx + 1], "<") || is(tokens[idx - 1], ".")) return []
    const end = tokens.findIndex((other, at) => at > idx && is(other, ";"))
    return [{ from: idx, to: end === -1 ? tokens.length : end, handsOn: is(tokens[idx - 1], "pub", ")") }]
  })
}

/** Whether a function answers with something its caller can write through. */
function lendsOut(tokens: RustToken[], item: RustItem) {
  const end = item.body?.[0] ?? item.end
  const from = tokens.findLastIndex((tok, idx) => idx > item.head && idx < end && is(tok, "-") && is(tokens[idx + 1], ">"))
  return from !== -1 && tokens.slice(from, end).some((tok, idx, rest) => is(tok, "RefMut") || (is(tok, "&") && is(rest[idx + 1], "mut")))
}

/** Whether the path that ends at `idx` is written as the shared reference `&T`. A lifetime is no token. */
function isShared(tokens: RustToken[], idx: number) {
  let at = idx
  while (is(tokens[at - 1], "::")) at -= 2
  return is(tokens[at - 1], "&")
}

/** Fast single-file reader of registered `use_cases!` entries (for B4 scope comparison without re-lexing all files). */
export function readHostUseCases(files: Map<string, string>, app = { name: "codepuppy-desktop", dir: "apps/desktop" }): HostUseCase[] {
  const file = app.dir + "/src/application/use_cases.rs"
  const raw = files.get(file)
  if (raw) {
    const tokens = stripCfgTestTokens(lexRust(raw, file), file)
    const body = callOf(tokens, "use_cases")
    if (body) return listed(tokens, body, raw)
  }
  return extractHostCore(files, app).cases
}

/** Shared parser for `HostCore`, `use_cases!`, and every `HostCore` method across `app.dir/src/`. */
export function extractHostCore(files: Map<string, string>, app: { name: string; dir: string }) {
  const within = app.dir + "/src/application"
  const sources: Source[] = [...files].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .filter(([file]) => file.startsWith(app.dir + "/src/") && file.endsWith(".rs") && !isTestOnlyFile(file))
    .map(([file, raw]) => {
      const tokens = stripCfgTestTokens(lexRust(raw, file), file)
      return { file, tokens, items: itemsOf(tokens, file) }
    })
  const moduleOf = (file: string) => (file.startsWith(within + "/") ? file.slice(within.length + 1).split("/")[0]!.replace(/\.rs$/, "") : undefined)
  const structOf = (name: string | undefined) => {
    for (const one of sources) for (const { item } of one.items) if (item.kind === "struct" && item.name === name) return { one, item }
    return undefined
  }
  const host = structOf(HOST)
  const cell = host?.one.tokens.findIndex((tok, idx) => idx > host.item.head && idx < host.item.end && is(tok, "RefCell")) ?? -1
  const core = cell === -1 ? undefined : host!.one.tokens.slice(cell + 1, host!.item.end).find(tok => tok.kind === "ident")?.value
  const kept = structOf(core)
  const list = sources.map(one => ({ one, body: callOf(one.tokens, "use_cases") })).find(({ body }) => body)
  const cases = list ? listed(list.one.tokens, list.body!, files.get(list.one.file) ?? "") : []
  for (const one of cases) {
    const state = structOf(one.state)
    one.module = state && moduleOf(state.one.file)
  }
  const methods: HostMethod[] = core
    ? sources.flatMap(({ file, tokens, items }) => items
        .filter(({ item, owner }) => item.kind === "fn" && owner === core).map(({ item, trait }) => ({ file, tokens, item, trait })))
    : []
  const fields = kept ? fieldsOf(kept.one.tokens, kept.item).map(field => field.name) : []
  const appFiles = sources.filter(s => s.file.startsWith(within + "/")).map(s => s.file.slice(within.length + 1))
  return { within, sources, moduleOf, structOf, host, core, kept, list, cases, methods, fields, appFiles }
}

export function collectHostViolations(
  files: Map<string, string>,
  app: { name: string; dir: string },
  report: Report,
  options: HostCheckOptions = {},
) {
  const { within, sources, moduleOf, structOf, host, core, kept, list, cases, methods, fields, appFiles } = extractHostCore(files, app)
  const flag = (rule: HostRule, one: Source, index: number, message: string) =>
    report(rule, app.name, one.file + ":" + lineOf(files.get(one.file) ?? "", one.tokens[index]?.offset), message)

  if (!core || !kept || !list) {
    const missing = !core ? HOST + " keeps no RefCell of its state" : !kept ? core + " is not defined" : "no use_cases! lists the use cases of the host"
    report("host-core-reach", app.name, (host?.one.file ?? within) + ":1", missing + ", so who writes what cannot be read")
    return
  }

  for (const one of cases) {
    if (!one.module) flag("use-case-state", list.one, list.body![0], "the state " + one.state + " of a use case has no module of its own")
  }
  const keepers = new Map<string, { one: HostUseCase; isState: boolean }>(cases.flatMap(one => [[one.state, { one, isState: true }] as const, ...(one.window ? [[one.window, { one, isState: false }] as const] : [])]))
  for (const { name, index } of fieldsOf(kept.one.tokens, kept.item)) {
    if (KERNEL_FIELDS.includes(name) || cases.some(one => one.field === name)) continue
    flag("use-case-state", kept.one, index, core + " keeps " + name + " for everybody; state belongs to the use case that writes it")
  }
  for (const [name, { one }] of keepers) {
    const state = structOf(name)
    if (!state) continue
    const { tokens } = state.one
    const open = state.item.body ? fieldsOf(tokens, state.item).filter(field => field.visible) : []
    for (const field of open) flag("use-case-state", state.one, field.index, "everybody can write " + name + "." + field.name + "; it is the state of " + one.module)
    if (!state.item.body && namesIn(tokens, state.item.head, state.item.end).includes("pub")) {
      flag("use-case-state", state.one, state.item.head, "everybody can write into " + name + "; it is the state of " + one.module)
    }
  }

  const lookedThrough = options.lookedThrough ?? LOOKED_THROUGH
  const reviewed = options.reviewed ?? REVIEWED_HINTS
  const priorEnforced = options.priorEnforced
  const fullScopes = enforcedScopesOf(appFiles, cases, lookedThrough)
  const isEnforcedRel = (rel: string) => coversFile(lookedThrough, rel)
  const currentEnforcedNames = new Set(
    methods.filter(m => !m.trait && m.file.startsWith(within + "/") && isEnforcedRel(m.file.slice(within.length + 1)) && m.item.name)
      .map(m => m.item.name!),
  )
  // C: refuse macros that define `impl HostCore` or hide methods inside `impl HostCore { ... }`.
  for (const one of sources) {
    for (const { item, owner } of one.items) {
      if (item.kind === "macro" && one !== list.one) {
        if (one.tokens.slice(item.head, item.end).some(t => t.kind === "ident" && t.value === core)) {
          flag("host-core-method", one, item.head, `macro ${item.name ?? "macro_rules!"} mentions ${core}; macros may not generate ${core} methods`)
        }
      }
      if (item.kind === "impl" && item.body && implHeader(one.tokens, item).selfType.at(-1) === core) {
        let depth = 0
        for (let i = item.body[0] + 1; i < item.body[1]; i += 1) {
          const v = one.tokens[i]!.value
          if (v === "{" || v === "(" || v === "[") depth += 1
          else if (v === "}" || v === ")" || v === "]") depth -= 1
          else if (depth === 0 && v === "!" && one.tokens[i - 1]?.kind === "ident") {
            flag("host-core-method", one, i - 1, `macro ${one.tokens[i - 1]!.value}! inside impl ${core} hides host methods`)
          }
        }
      }
    }
  }
  for (const { method: { file, item, trait }, touches, touchDigest } of reachDetailOf(methods, fields, new Map(cases.map(one => [one.state, one.field])))) {
    if (trait || !item.name || !file.startsWith(within + "/")) continue
    const rel = file.slice(within.length + 1)
    const one = sources.find(source => source.file === file)!
    const why = misplaced(touches)
    const movedFrom = !isEnforcedRel(rel) ? priorEnforced?.get(item.name) : undefined
    if (movedFrom && !currentEnforcedNames.has(item.name)) {
      flag("host-core-method", one, item.head, `${item.name} moved from enforced ${movedFrom} into unlisted ${rel}; it may not vanish`)
      continue
    }
    if (isEnforcedRel(rel)) {
      if (!why) continue
      const ev = evaluateHintAnswer(rel, item.name, touchDigest, reviewed)
      if (ev.status === "void") {
        flag("host-core-method", one, item.head, `${item.name} is a method of ${core} and ${why}; reviewed answer "${ev.entry!.answer}" is void because what it touches changed`)
      } else if (!ev.exempt) {
        const suffix = ev.entry ? ` (reviewed as "${ev.entry.answer}")` : ""
        flag("host-core-method", one, item.head, `${item.name} is a method of ${core} and ${why}${suffix}`)
      }
      continue
    }
    if (why) {
      const nonWindow = [...touches].filter(f => f !== "windows")
      if (nonWindow.length === 1 && fullScopes.has(nonWindow[0]!)) {
        flag("host-core-method", one, item.head, `${item.name} is a method of ${core} and ${why} (enforced scope ${nonWindow[0]} in unlisted ${rel}; it may not vanish)`)
      }
    }
  }

  const isUseCase = (module: string) => cases.some(one => one.module === module)
  /** The functions of a file that let their caller write state of the host. */
  const lentBy = ({ tokens, items }: Source) => items.filter(({ item, owner, trait }) => item.kind === "fn" && item.visibility !== "private" && !trait
    && (owner === undefined || owner === core || owner === HOST || owner === KERNEL || owner === "Own" || keepers.has(owner)) && lendsOut(tokens, item))
  /** The methods a module offers on what its use case has of the host. */
  const offered = new Set(sources.flatMap(one => one.items.flatMap(({ item, owner, trait, of }) => {
    if (owner !== "Own" || trait || !of?.body || item.kind !== "fn" || item.visibility === "private") return []
    const states = namesIn(one.tokens, of.head, of.body[0]).filter(name => keepers.get(name)?.isState && keepers.get(name)!.one.module === moduleOf(one.file))
    return states.map(state => state + "." + item.name)
  })))
  /** What the files of the kernel lend each other. */
  const lent = new Set(sources.filter(one => one !== list.one && !isUseCase(moduleOf(one.file) ?? "")).flatMap(one => lentBy(one).map(({ item }) => item.name!)))

  for (const one of sources) {
    const { tokens } = one
    const uses = usesIn(tokens)
    const blocks = one.items.filter(({ item }) => item.kind === "impl" && item.body)
    const inCore = (idx: number) => blocks.some(({ item }) => idx > item.body![0] && idx < item.body![1] && implHeader(tokens, item).selfType.at(-1) === core)
    const inside = (idx: number, item: RustItem) => idx >= item.head && idx < item.end
    const own = moduleOf(one.file)

    /** The names a local has for the host. */
    const locals = new Set<string>()
    tokens.forEach((tok, idx) => {
      if (!is(tok, "let")) return
      const name = is(tokens[idx + 1], "mut") ? idx + 2 : idx + 1
      if (!is(tokens[name + 1], "=")) return
      const end = tokens.findIndex((other, at) => at > name && is(other, ";"))
      const value = tokens.slice(name + 2, end).map(part => part.value)
      const lent = value.join(" ").match(/^& mut \* (\w+)$/)?.[1]
      if (/ \. core \. borrow_mut \( \)$/.test(value.join(" ")) || (lent && locals.has(lent))) locals.add(tokens[name]!.value)
    })

    for (const [idx, tok] of tokens.entries()) {
      if (tok.kind !== "ident") continue
      if (tok.value === core && !isPlace(idx)) {
        flag("host-core-reach", one, idx, "the whole host is handed on as " + core + "; a receipt gets the state of its use case, its standing and its effects")
      }
      if (tok.value === "Self" && !is(tokens[idx + 1], "::") && inCore(idx)) {
        flag("host-core-reach", one, idx, "the whole host is handed on as Self of " + core + "; a receipt gets the state of its use case, its standing and its effects")
      }
      if (own !== undefined && tok.value === "core" && is(tokens[idx - 1], ".") && !(is(tokens[idx + 1], ".") && is(tokens[idx + 2], "borrow", "borrow_mut"))) {
        flag("host-core-reach", one, idx, "the state of " + HOST + " is kept or handed on; it is borrowed for one call where it is used")
      }

      const keeper = keepers.get(tok.value)
      if (keeper && keeper.one.module !== own && !isRead(idx, keeper.isState)) {
        flag("use-case-state", one, idx, tok.value + " is the state of " + keeper.one.module + ", which alone writes it; read it by reference or ask " + keeper.one.module + " with an effect")
      }

      const isOfKernel = is(tokens[idx - 2], "kernel") && is(tokens[idx - 3], ".") && isHost(idx - 4)
      if (own !== undefined && isUseCase(own) && lent.has(tok.value) && is(tokens[idx - 1], ".") && is(tokens[idx + 1], "(") && (isHost(idx - 2) || isOfKernel)) {
        flag("host-core-reach", one, idx, tok.value + " of the kernel is what the kernel alone changes; " + own + " asks for what it needs of it")
      }

      const field = cases.find(other => other.field === tok.value)
      if (field && field.module !== own && is(tokens[idx - 1], ".") && isHost(idx - 2) && isWritten(idx)) {
        flag("use-case-state", one, idx, core + "." + field.field + " is written here; it is the state of " + field.module)
      }
    }

    if (own !== undefined && isUseCase(own)) {
      for (const { item } of lentBy(one)) flag("use-case-state", one, item.head, item.name + " of " + basename(one.file) + " lends out state to be written by its caller")
    }

    /** Where the name of the host stands by right: its definition, its cell, the one place that makes it, its `impl` blocks
     *  (of `Drop` only, as a trait would be another name for it) and what [`Own`] is taken from. */
    function isPlace(idx: number) {
      if (one === kept!.one && idx === kept!.item.head + 1) return true
      if (one === host!.one && inside(idx, host!.item) && is(tokens[idx - 1], "<") && is(tokens[idx - 2], "RefCell")) return true
      if (one === kept!.one && is(tokens[idx - 1], "=") && is(tokens[idx + 1], "{")) return true
      if (is(tokens[idx + 1], "{") && (is(tokens[idx - 1], "impl") || (is(tokens[idx - 1], "for") && is(tokens[idx - 2], "Drop") && is(tokens[idx - 3], "impl")))) return true
      return one === list!.one && is(tokens[idx - 1], "mut") && is(tokens[idx - 2], "&") && is(tokens[idx - 4], "core") && is(tokens[idx - 5], "(") && is(tokens[idx - 6], "own")
    }
    /** Whether the state of a use case is only named to be read, imported, listed or made. */
    function isRead(idx: number, isState: boolean) {
      const use = uses.find(({ from, to }) => idx > from && idx < to)
      if (use) return !is(tokens[idx + 1], "as") && !(use.handsOn && isState)
      if (one === list!.one && idx > list!.body![0] && idx < list!.body![1]) return true
      if (one === kept!.one && inside(idx, kept!.item)) return true
      if (one === kept!.one && is(tokens[idx + 1], "::") && is(tokens[idx + 3], "(")) return true
      return isShared(tokens, idx) || (isState && isAsked(idx))
    }
    /** Whether the state is named to call a method its module offers: `own::<Scope>().method(`. */
    function isAsked(idx: number) {
      const isOwn = is(tokens[idx - 1], "<") && is(tokens[idx - 2], "::") && is(tokens[idx - 3], "own") && is(tokens[idx - 4], ".")
      const isCall = [">", "(", ")", "."].every((part, at) => is(tokens[idx + 1 + at], part)) && is(tokens[idx + 6], "(")
      return isOwn && isCall && offered.has(tokens[idx]!.value + "." + tokens[idx + 5]!.value)
    }
    /** Whether the value that ends at `idx` is the host: `self` in one of its `impl` blocks, a local for it or its cell. */
    function isHost(idx: number) {
      const tok = tokens[idx]
      if (is(tok, "self")) return !is(tokens[idx - 1], ".") && inCore(idx)
      if (tok?.kind === "ident") return !is(tokens[idx - 1], ".") && locals.has(tok.value)
      return is(tok, ")") && is(tokens[idx - 1], "(") && is(tokens[idx - 2], "borrow_mut") && is(tokens[idx - 4], "core")
    }
    /** Whether `….field` is given another value or lent to be changed as a whole. */
    function isWritten(idx: number) {
      const next = tokens[idx + 1]
      if (is(next, "=") && !is(tokens[idx + 2], "=", ">")) return true
      if (is(next, ".", "(")) return false
      let from = idx
      for (; from > 0; from -= 1) {
        const [before, here] = [tokens[from - 1]!, tokens[from]!]
        const isName = before.kind === "ident" && !is(before, "mut")
        if (here.kind === "ident" ? !is(before, ".") : is(here, ")") ? !is(before, "(") : !(isName || is(before, ")"))) break
      }
      return is(tokens[from - 1], "mut") && is(tokens[from - 2], "&")
    }
  }
}
