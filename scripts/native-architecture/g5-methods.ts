// The part of G5 that keeps the desktop host narrow (design §6.10 ①, HC-01).
//   host-core-method: a method of `HostCore` connects use cases with each other or with the kernel. One that touches a single use
//     case belongs to that (`Own<Scope>` or its state), one that touches the kernel alone to the kernel, and one that touches
//     neither to nobody.
// What a method touches is what it names of the host by itself and through the methods it calls. The windows are everybody's, so
// they say nothing about whose it is; only the kernel does not know them.
import type { RustItem } from "./rust-items"
import type { RustToken } from "./rules"

/** The files whose methods were looked through, below `src/application/`. It goes with the last one: then every file counts. */
export const LOOKED_THROUGH = [
  "background.rs", "data_clear/host.rs", "receipts.rs", "settings.rs", "settings/editors.rs", "settings/language.rs", "settings/rows.rs",
  "settings/shortcuts.rs", "settings/sounds.rs", "settings_writer.rs", "startup.rs",
]

const EVERYTHING = "everything"
const OWN = ["own", "with_own"]

/** A function of an `impl` block of the host in one file. */
export type HostMethod = { file: string; tokens: RustToken[]; item: RustItem; trait?: string }
type Reach = { touches: Set<string>; calls: Set<string> }

const is = (tok: RustToken | undefined, value: string) => !!tok && tok.kind !== "string" && tok.value === value

/** What the body of a method names of the host. `states` are the fields of the use cases by the type of their state. */
function namedIn({ tokens, item }: HostMethod, fields: Set<string>, states: Map<string, string>): Reach {
  const reach: Reach = { touches: new Set(), calls: new Set() }
  if (!item.body) return reach
  for (let idx = item.body[0] + 1; idx < item.body[1]; idx += 1) {
    if (!is(tokens[idx], "self") || is(tokens[idx - 1], ".")) continue
    const name = tokens[idx + 2]
    if (!is(tokens[idx + 1], ".") || name?.kind !== "ident") {
      // It is handed on as a whole, or under another name.
      reach.touches.add(EVERYTHING)
      continue
    }
    const isCall = is(tokens[idx + 3], "(") || is(tokens[idx + 3], "::")
    if (!isCall) reach.touches.add(fields.has(name.value) ? name.value : EVERYTHING)
    else if (!OWN.includes(name.value)) reach.calls.add(name.value)
    else {
      const state = is(tokens[idx + 3], "::") && is(tokens[idx + 4], "<") ? states.get(tokens[idx + 5]?.value ?? "") : undefined
      reach.touches.add(state ?? EVERYTHING)
    }
  }
  return reach
}

/** Every method of the host with what it touches, by itself and through the others. */
export function reachOf(methods: HostMethod[], fields: string[], states: Map<string, string>) {
  const named = new Map(methods.map(method => [method, namedIn(method, new Set(fields), states)]))
  const byName = Map.groupBy(methods, method => method.item.name ?? "")
  return methods.map(method => {
    const touches = new Set<string>()
    const seen = new Set([method])
    for (const one of seen) {
      const { touches: direct, calls } = named.get(one)!
      direct.forEach(field => touches.add(field))
      for (const call of calls) {
        // One that is no function of a file is made by the macro that lists the use cases, for any of them.
        if (!byName.has(call)) touches.add(EVERYTHING)
        byName.get(call)?.forEach(called => seen.add(called))
      }
    }
    return { method, touches }
  })
}

/** Why `touches` makes no method of the host, if it does not. */
export function misplaced(touches: Set<string>) {
  const others = [...touches].filter(field => field !== "windows")
  if (others.includes(EVERYTHING) || others.length > 1 || (touches.has("kernel") && touches.has("windows"))) return undefined
  return others.length ? "touches " + others[0] + " alone and belongs there" : "touches no use case and belongs to no host"
}
