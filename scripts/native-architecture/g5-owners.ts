// The part of G5 that keeps two capabilities with their one owner (ADR-060#boundaries, HC-01), by what is used and not by
// what it is called.
//   model-choice: `codepuppy-models` alone decides which model runs. Everybody else passes on a model the user picked,
//     a session has or the resolver answered. Three ways to come by one without it are reported wherever they stand:
//     writing its identity out, reading the saved default, and taking one of a list that nobody asked for. Showing the
//     saved default, listing every model and finding the row of a given model or of a place the user pointed at are not.
//   event-stream-owner: a connection reads the events of its engine from one stream, opened by `EngineSubscription`, and
//     the desktop joins it where it starts an engine. Any other use of what opens or joins it is a second subscription.
import { lineOf, type ModuleNode, type PathResolver, type ReferenceOptions, walkModules } from "./rust-items"
import { bare, Declarations, heldIn, type Type, ValueReader } from "./rust-types"

export type OwnerRule = "model-choice" | "event-stream-owner"
type Crate = { name: string; dir: string; layer: string; root: ModuleNode; roots: ModuleNode[] }
type Report = (rule: OwnerRule, crate: string, location: string, message: string) => void

const MODELS = "codepuppy-models"
const CONTRACT = "codepuppy_contracts"
/** What names one model, as `crate::Type`: in which module of its crate a type stands is no matter here. */
const IDENTITIES = ["ModelKey", "EngineModelRef", "ResolvedModel"].map(name => `${CONTRACT}::${name}`)
const MODEL_ID = `${CONTRACT}::ModelId`
/** What only the resolver answers with. */
const RESOLVED = ["DefaultResolution", "ResolvedModel"].map(name => `${CONTRACT}::${name}`)
/** The model of new chats as the user saved it, and the one place that hears of it: the resolver. */
const SAVED = { type: `${CONTRACT}::ModelSettings`, member: "new_chat" }
const PREFERENCE = "codepuppy_models::Command::PreferenceChanged"
/** The text that stands for a model in the settings page's list of them. */
const REFERENCE = { type: "feature_settings::ModelOption", member: "reference" }

const ENGINE = "codepuppy-engine"
/** What opens or joins the event stream and what takes the events out of it, each used in one place: `by`, or whichever
 *  that is. Another method of the same name is told apart by its type; `isRare` where the name says enough. */
const STREAM: Array<{ of?: string; name: string; by?: string; isRare?: boolean; does: string }> = [
  { of: "codepuppy_engine::EngineHttpClient", name: "open_events", by: "codepuppy_engine::Shared::read_until_ended", isRare: true, does: "opens" },
  { of: "codepuppy_engine::EngineSubscription", name: "new", by: "codepuppy_engine::EngineConnectionHandle::open", does: "sets up" },
  { of: "codepuppy_engine::EngineSubscription", name: "subscribe", by: "codepuppy_engine::EngineConnectionHandle::subscribe", isRare: true, does: "joins" },
  { of: "codepuppy_engine::EngineConnectionHandle", name: "subscribe", by: "codepuppy_engine::Running::bring_up", isRare: true, does: "joins" },
  { of: "codepuppy_engine::EngineEventStream", name: "recv_timeout", does: "reads" },
  { name: "next_notification", isRare: true, does: "reads" },
]
/** What holds the stream: whoever gives one of these away by value is another way to it. */
const STREAMS = ["codepuppy_engine::EventByteStream", "codepuppy_engine::EngineSubscription", "codepuppy_engine::EngineEventStream"]
/** Where the engine serves its events. */
const EVENTS = /(?:^|\/)api\/event(?![\w-])/

const rustIdent = (name: string) => name.replace(/-/g, "_")
const lastOf = (path: string) => path.split("::").at(-1)!
/** `crate::module::Type` as `crate::Type`. */
const typeOf = (path: string) => path.split("::")[0] + "::" + lastOf(path)
/** `crate::module::Type::name` as `crate::Type::name`. */
const methodOf = (path: string) => typeOf(path.split("::").slice(0, -1).join("::")) + "::" + lastOf(path)

export function collectOwnerViolations(files: Map<string, string>, crates: Map<string, Crate>, resolve: PathResolver, options: ReferenceOptions, report: Report) {
  const all = new Declarations([...crates.values()].map(({ name, roots }) => ({ ident: rustIdent(name), roots })), options, resolve)
  const at = (file: string, offset?: number) => file + ":" + lineOf(files.get(file) ?? "", offset)
  const crateOf = (file: string) => [...crates.values()].find(crate => file.startsWith(crate.dir + "/"))!
  const nodes = [...crates.values()].flatMap(crate => crate.roots.flatMap(walkModules).map(node => ({ crate, node })))
  const macros = new Set(nodes.flatMap(({ node }) => node.items.filter(item => item.kind === "macro" && item.name).map(item => item.name!)))
  collectModelChoices()
  collectSubscriptions()

  function collectModelChoices() {
    const types = all.types()
    const saved = new Set(types.filter(path => typeOf(path) === SAVED.type && all.fieldsOf(path).has(SAVED.member)).map(path => path + "." + SAVED.member))
    if (!saved.size || !IDENTITIES.every(name => types.some(path => typeOf(path) === name))) {
      report("model-choice", CONTRACT, crates.get(rustIdent(CONTRACT).replace(/_/g, "-"))?.root.file ?? CONTRACT, "what names a model, or the saved default of new chats, cannot be read")
      return
    }
    // A contract says what a model is, and the adapter of the engine reads the ones it registered.
    const others = [...crates.values()].filter(crate => crate.name !== MODELS && crate.name !== ENGINE && crate.layer !== "contract")
    const idents = new Set(others.map(crate => rustIdent(crate.name)))
    const callables = all.callables.filter(one => idents.has(one.signature.path.split("::")[0]!))
    const isIdentity = (type: Type) => type.kind === "named" && IDENTITIES.includes(typeOf(type.path))
    const isId = (type: Type) => type.kind === "named" && typeOf(type.path) === MODEL_ID
    const isReference = (path: string, member: string) => typeOf(path) === REFERENCE.type && member === REFERENCE.member
    /** A list of these is a list of models: what the resolver lists, and every record made of one of them. */
    const rows = new Set(types.filter(path => path.startsWith(rustIdent(MODELS) + "::") && [...all.fieldsOf(path).values()].some(type => isIdentity(type) || isId(type))))
    const isSubject = (type: Type): boolean => (type.kind === "named" ? isIdentity(type) || rows.has(type.path) : type.kind === "tuple" && type.items.some(isSubject))
    const places = new Set<string>()
    const found = new Map<string, () => void>()
    const known = () => rows.size + saved.size + places.size
    // What one function makes of a list, or keeps of the settings, tells how to read the others.
    for (let before = -1; before !== known(); ) {
      before = known()
      found.clear()
      for (const one of callables) {
        const { file } = one.node
        const tell = (offset: number, message: string) => found.set(file + ":" + offset, () => report("model-choice", crateOf(file).name, at(file, offset), `${one.signature.name} ${message}`))
        const reader = new ValueReader(all, one, {
          places,
          isSubject,
          isIdentity: type => isIdentity(type) || isId(type) || (type.kind === "named" && type.path === REFERENCE.member),
          taken: (offset, how) => tell(offset, `takes ${how} out of the models; ${MODELS} decides which one runs`),
          built(path, offset) {
            const type = IDENTITIES.find(name => typeOf(path.split(".")[0]!) === name)
            if (type) tell(offset, `writes out a ${lastOf(type)} of its own; ${MODELS} decides which model runs`)
          },
          derived(mapped) {
            // A line of a list on the screen is no model; a record that stands for one is.
            const type = bare(mapped)
            if (type?.kind === "named" && [...all.fieldsOf(type.path)].some(([name, field]) => isIdentity(field) || isReference(type.path, name))) rows.add(type.path)
          },
          member(struct, member, type) {
            if (isReference(struct, member)) return { kind: "named", path: REFERENCE.member, args: [] }
            return saved.has(struct + "." + member) ? asSaved(type) : type
          },
          arrives(slot, declared, value, offset) {
            if (!heldIn(declared).some(isIdentity)) return
            const held = heldIn(value.type)
            if (held.some(type => type.saved)) {
              // Its own copy of what was saved is as good as the setting itself, and no better.
              if (slot.includes(".") && all.declared(slot.split(".")[0]!)?.item.kind === "struct") saved.add(slot)
              else if (slot !== PREFERENCE) tell(offset, `gives the model saved for new chats to ${lastOf(slot)}; ${MODELS} decides when it counts`)
            } else if (!held.some(type => isIdentity(type) || type.kind === "open" || type.kind === "never")) {
              tell(offset, `gives ${lastOf(slot)} a model whose origin cannot be followed; it is the user's, a session's or an answer of ${MODELS}`)
            }
          },
          uses() {},
          unread(offset, why, tokens) {
            const name = tokens.find(tok => tok.kind === "ident" && (IDENTITIES.some(path => lastOf(path) === tok.value) || tok.value === SAVED.member))
            if (name) tell(offset, `uses ${name.value} and cannot be read (${why})`)
          },
        })
        reader.macros = macros
        reader.read()
      }
    }
    for (const tell of found.values()) tell()
    // The function that settles the default answers the service, which knows what it has to be asked with.
    const resolvers = new Set(all.callables.map(one => one.signature).filter(one => one.path.startsWith(rustIdent(MODELS) + "::") && !one.hasSelf && heldIn(one.ret).some(type => type.kind === "named" && RESOLVED.includes(typeOf(type.path)))).map(one => one.path))
    const read = new Set<string>()
    for (const { crate, node } of nodes) {
      if (!others.includes(crate) || read.has(node.file)) continue
      read.add(node.file)
      const { tokens } = node
      const chains = new Map(all.pathsOf(node).map(({ offset, chain }) => [offset, chain.join("::")]))
      for (const [offset, path] of chains) {
        if (resolvers.has(path)) report("model-choice", crate.name, at(node.file, offset), `settles the default model with ${lastOf(path)} itself; ${MODELS} answers that in its snapshot`)
      }
      // The body of a macro is no function: what it writes out or reads there it does wherever it is used.
      for (const item of node.items.filter(item => item.kind === "macro")) {
        for (let idx = item.head; idx < item.end; idx += 1) {
          const tok = tokens[idx]!
          let end = idx
          while (tokens[end + 1]?.value === "::") end += 2
          const type = IDENTITIES.find(name => name === typeOf(chains.get(tok.offset!) ?? ""))
          const isRead = tok.value === SAVED.member && tokens[idx - 1]?.value === "."
          if (isRead || (type && tokens[end + 1]?.value === "{" && tokens[idx - 1]?.value !== ">")) {
            report("model-choice", crate.name, at(node.file, tok.offset), `the macro ${item.name} ${isRead ? "reads the model saved for new chats" : "writes out a " + lastOf(type!)}; ${MODELS} decides which model runs`)
          }
        }
      }
    }
  }
  function asSaved(type: Type): Type {
    return type.kind === "maybe" ? { ...type, of: asSaved(type.of) } : { ...type, saved: true }
  }

  function collectSubscriptions() {
    const tell = (file: string, offset: number | undefined, message: string) => report("event-stream-owner", crateOf(file).name, at(file, offset), message)
    const types = new Set(all.types().map(typeOf))
    const signatures = new Set(all.callables.map(one => methodOf(one.signature.path)))
    const lost = STREAM.filter(one => one.of && !signatures.has(one.of + "::" + one.name)).map(one => one.of + "::" + one.name)
    if (lost.length || !STREAMS.every(name => types.has(name))) {
      const root = crates.get(ENGINE)?.root.file ?? ENGINE
      report("event-stream-owner", ENGINE, at(root), "the owner of the event stream cannot be read" + (lost.length ? ": no " + lost.join(", ") : ""))
      return
    }
    const names = new Set(STREAM.map(one => one.name))
    const isRare = (name: string) => STREAM.some(one => one.name === name && one.isRare)
    const uses = new Map<(typeof STREAM)[number], Array<{ by: string; file: string; offset: number }>>(STREAM.map(one => [one, []]))
    /** Places a rare name was seen at, whoever it turned out to belong to. */
    const seen = new Map<string, Set<number>>()
    for (const one of all.callables) {
      const { file, tokens } = one.node
      const by = methodOf(one.signature.path)
      if (one.signature.ret && !STREAM.some(known => known.of + "::" + known.name === by) && !returnsLoan(tokens, one.item.head, one.item.body?.[0] ?? one.item.end)) {
        const given = heldIn(one.signature.ret.kind === "many" || one.signature.ret.kind === "map" ? one.signature.ret.of : one.signature.ret).find(type => type.kind === "named" && STREAMS.includes(typeOf(type.path)))
        if (given?.kind === "named") tell(file, tokens[one.item.head]?.offset, `${one.signature.name} is another way to the engine's events; they come from the one stream of ${ENGINE}`)
      }
      if (!one.body || !tokens.slice(...one.item.body!).some(tok => names.has(tok.value))) continue
      const told = new Set<number>()
      const reader = new ValueReader(all, one, {
        places: new Set(), isSubject: () => false, isIdentity: () => false, taken() {}, built() {}, derived() {}, member: (_, __, type) => type, arrives() {}, unread() {},
        uses(name, path, offset) {
          if (!names.has(name)) return
          const placed = [...tokens.entries()].find(([idx, tok]) => (tok.offset ?? 0) >= offset && tok.value === name && tokens[idx - 1]?.value !== "fn")?.[1].offset ?? offset
          if (isRare(name)) seen.set(file, (seen.get(file) ?? new Set()).add(placed))
          if (told.has(placed)) return
          told.add(placed)
          const owner = path && typeOf(path.split("::").slice(0, -1).join("::"))
          for (const known of STREAM) if (known.name === name && (!known.of || known.of === owner)) uses.get(known)!.push({ by, file, offset: placed })
          if (!path && isRare(name)) tell(file, placed, `${one.signature.name} calls ${name} on something whose type cannot be followed; it may be a second subscription to the engine's events`)
        },
      })
      reader.macros = macros
      reader.read()
    }
    for (const [known, places] of uses) {
      const allowed = places.find(place => !known.by || place.by === known.by)
      for (const place of places) {
        if (known.by && place !== allowed) tell(place.file, place.offset, `${lastOf(place.by)} ${known.does} the engine's event stream a second time; ${known.by.split("::").slice(1).join("::")} is the one that does`)
        const other = places.find(one => one !== place)
        if (!known.by && other) tell(place.file, place.offset, `${lastOf(place.by)} ${known.does} the engine's event stream, and so does ${lastOf(other.by)}; what one of them takes the other never hears`)
      }
      if (!allowed) report("event-stream-owner", ENGINE, at(crates.get(ENGINE)!.root.file), `${known.by ?? "nobody"} no longer uses ${known.name}: the one owner of the event stream cannot be named`)
    }
    const paths = new Set<string>()
    for (const { node } of nodes) {
      if (paths.has(node.file)) continue
      paths.add(node.file)
      const { tokens, file } = node
      for (const [idx, tok] of tokens.entries()) {
        // In a macro, or in code that cannot be read, the name alone has to do.
        if (tok.kind === "ident" && isRare(tok.value) && tokens[idx - 1]?.value !== "fn" && !seen.get(file)?.has(tok.offset!)) {
          tell(file, tok.offset, `${tok.value} stands where it cannot be read; it may be a second subscription to the engine's events`)
        }
      }
      let isOwn = false
      for (const run of textsOf(node)) {
        if (!EVENTS.test(run.text)) continue
        const owner = all.callables.find(one => one.node.file === file && one.item.body && run.idx > one.item.body[0] && run.idx < one.item.body[1])
        if (!isOwn && owner && methodOf(owner.signature.path) === STREAM[0]!.of + "::" + STREAM[0]!.name) isOwn = true
        else tell(file, tokens[run.idx]?.offset, `asks the engine for its events a second time; ${STREAM[0]!.of!.split("::")[1]}::${STREAM[0]!.name} is the one that does`)
      }
    }
  }
  /** `-> &T`: the stream stays where it is. */
  function returnsLoan(tokens: ModuleNode["tokens"], from: number, to: number) {
    const arrow = tokens.findIndex((tok, idx) => idx > from && idx < to && tok.value === "-" && tokens[idx + 1]?.value === ">")
    return arrow > 0 && tokens.slice(arrow, to).some(tok => tok.value === "&")
  }
  /** The texts written one after the other, as `["api", "event"]` or `format!("{}/api/{}", …)`, put together to a path.
   *  A constant counts as what it says. */
  function* textsOf(node: ModuleNode): Generator<{ idx: number; text: string }> {
    const { tokens } = node
    const chains = new Map(all.pathsOf(node).map(({ offset, chain }) => [offset, chain]))
    let run: { idx: number; parts: string[] } | undefined
    for (let idx = 0; idx <= tokens.length; idx += 1) {
      const tok = tokens[idx]
      const decl = tok?.kind === "ident" ? all.declared(chains.get(tok.offset ?? -1)?.join("::") ?? "") : undefined
      const constant = decl?.item.kind === "const" ? decl.node.tokens.slice(decl.item.head, decl.item.end).filter(part => part.kind === "string").map(part => part.value) : undefined
      if (tok?.kind === "string" || constant?.length) {
        run ??= { idx, parts: [] }
        run.parts.push(...(constant ?? [tok!.value]))
      } else if (run && tok?.value !== "," && tok?.value !== "&" && tok?.value !== "::" && !(tok?.kind === "ident" && tokens[idx + 1]?.value === "::")) {
        yield { idx: run.idx, text: run.parts.join("/").replace(/\{[^}]*\}/g, "").replace(/\/+/g, "/") }
        run = undefined
      }
    }
  }
}
