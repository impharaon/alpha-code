// Item-level reading of Rust sources for G5 and the impact queries. It resolves modules the way rustc does
// (`mod x;`, `#[path]`, inline modules), the public surface a crate exports from its root (`pub` items,
// `pub use`, globs, `pub mod`) and the references a file makes through `use` bindings. It is a token reader,
// not a compiler: macros and type inference are out of reach, so callers report what they derived and from where.
import assert from "node:assert/strict"
import { posix } from "node:path"
import {
  expandUseBindings,
  findMatchingClose,
  findTopLevelSemicolon,
  lexRust,
  type RustToken,
  stripCfgTestTokens,
} from "./rules"

export type ItemKind =
  | "mod"
  | "use"
  | "fn"
  | "struct"
  | "enum"
  | "union"
  | "trait"
  | "impl"
  | "type"
  | "const"
  | "static"
  | "macro"
  | "extern-crate"
  | "extern-block"
  | "macro-call"
export type Visibility = "pub" | "restricted" | "private"
export type RustItem = {
  kind: ItemKind
  name?: string
  visibility: Visibility
  attrs: RustToken[][]
  /** Index of the item keyword. */
  head: number
  /** Exclusive end index. */
  end: number
  /** Indices of the brace body, when the item has one. */
  body?: [number, number]
}

const ITEM_KINDS = new Set(["fn", "struct", "enum", "union", "trait", "impl", "type", "const", "static"])
const QUALIFIERS = new Set(["default", "async", "unsafe", "auto"])

function punct(tok: RustToken | undefined, value: string) {
  return tok?.kind === "punct" && tok.value === value
}
function ident(tok: RustToken | undefined, value?: string) {
  return tok?.kind === "ident" && (value === undefined || tok.value === value)
}

function itemEnd(tokens: RustToken[], from: number, kind: string, file: string) {
  const state = { depth: 0 }
  for (let idx = from; idx < tokens.length; idx += 1) {
    const tok = tokens[idx]!
    if (tok.kind !== "punct") continue
    if (tok.value === "(" || tok.value === "[") state.depth += 1
    if (tok.value === ")" || tok.value === "]") state.depth -= 1
    if (state.depth !== 0) continue
    if (tok.value === ";") return { end: idx + 1 }
    if (tok.value === "{") {
      const close = findMatchingClose(tokens, idx, "{", "}", file)
      if (kind === "const" || kind === "static" || kind === "type") {
        idx = close
        continue
      }
      return { end: close + 1, body: [idx, close] as [number, number] }
    }
  }
  assert.fail("G5 unterminated " + kind + " item in " + file)
}

/** Top-level items of `tokens[start, end)`. Unknown tokens are skipped, never guessed into an item. What a macro is given
 *  need not be Rust (`sel!(webView:type:)`): with `isGiven` a word that begins no whole item in there is an unknown token too. */
export function parseItems(tokens: RustToken[], file: string, start = 0, end = tokens.length, isGiven = false): RustItem[] {
  if (isGiven) tokens = tokens.slice(0, end)
  const items: RustItem[] = []
  let idx = start
  while (idx < end) {
    if (punct(tokens[idx], "#") && punct(tokens[idx + 1], "!") && punct(tokens[idx + 2], "[")) {
      idx = findMatchingClose(tokens, idx + 2, "[", "]", file) + 1
      continue
    }
    const attrs: RustToken[][] = []
    while (punct(tokens[idx], "#") && punct(tokens[idx + 1], "[")) {
      const close = findMatchingClose(tokens, idx + 1, "[", "]", file)
      attrs.push(tokens.slice(idx + 2, close))
      idx = close + 1
    }
    if (idx >= end) break
    let visibility: Visibility = "private"
    if (ident(tokens[idx], "pub")) {
      visibility = "pub"
      idx += 1
      if (punct(tokens[idx], "(")) {
        visibility = "restricted"
        idx = findMatchingClose(tokens, idx, "(", ")", file) + 1
      }
    }
    for (;;) {
      const tok = tokens[idx]
      const next = tokens[idx + 1]
      if (ident(tok) && QUALIFIERS.has(tok!.value) && ident(next)) idx += 1
      else if (ident(tok, "const") && ["fn", "unsafe", "async", "extern"].some(word => ident(next, word))) idx += 1
      else if (ident(tok, "extern") && next?.kind === "string" && !punct(tokens[idx + 2], "{")) idx += 2
      else break
    }
    const item = isGiven ? wholeItemAt(tokens, idx, file) : itemAt(tokens, idx, file)
    if (item) items.push({ ...item, visibility, attrs })
    idx = item?.end ?? idx + 1
  }
  return items
}

function wholeItemAt(tokens: RustToken[], head: number, file: string) {
  try {
    return itemAt(tokens, head, file)
  } catch {
    return undefined
  }
}

function itemAt(tokens: RustToken[], head: number, file: string): Omit<RustItem, "visibility" | "attrs"> | undefined {
  const tok = tokens[head]
  if (!ident(tok)) return undefined
  const word = tok!.value
  // `&raw const PLACE` is an address.
  if (word === "const" && ident(tokens[head - 1], "raw") && punct(tokens[head - 2], "&")) return undefined
  if (word === "mod" && ident(tokens[head + 1])) {
    const name = tokens[head + 1]!.value
    if (punct(tokens[head + 2], ";")) return { kind: "mod", name, head, end: head + 3 }
    const close = findMatchingClose(tokens, head + 2, "{", "}", file)
    return { kind: "mod", name, head, end: close + 1, body: [head + 2, close] }
  }
  if (word === "use") return { kind: "use", head, end: findTopLevelSemicolon(tokens, head + 1, file) + 1 }
  if (word === "extern" && ident(tokens[head + 1], "crate")) {
    return { kind: "extern-crate", name: tokens[head + 2]?.value, head, end: findTopLevelSemicolon(tokens, head + 1, file) + 1 }
  }
  if (word === "extern") return { kind: "extern-block", head, ...itemEnd(tokens, head + 1, "extern", file) }
  /** Behind the brackets that open at `open`, and the semicolon that may follow them. */
  const behind = (open: number) => {
    const opening = tokens[open]?.value ?? ""
    const close = findMatchingClose(tokens, open, opening, opening === "(" ? ")" : opening === "[" ? "]" : "}", file)
    return punct(tokens[close + 1], ";") ? close + 2 : close + 1
  }
  if (word === "macro_rules" && punct(tokens[head + 1], "!")) return { kind: "macro", name: tokens[head + 2]?.value, head, end: behind(head + 3) }
  // `fn(u8)`, `const { … }` and `r#type:` are no items: an item has a name.
  if (word === "impl" || (ITEM_KINDS.has(word) && ident(tokens[head + 1]))) {
    return { kind: word as ItemKind, name: word === "impl" ? undefined : tokens[head + 1]!.value, head, ...itemEnd(tokens, head + 1, word, file) }
  }
  if (punct(tokens[head + 1], "!") && ["(", "[", "{"].includes(tokens[head + 2]?.value ?? "")) return { kind: "macro-call", name: word, head, end: behind(head + 2) }
  return undefined
}

export type ModuleNode = {
  /** Module path below the crate root. */
  path: string[]
  file: string
  tokens: RustToken[]
  items: RustItem[]
  children: Map<string, ModuleNode>
  parent?: ModuleNode
  /** Directory where `mod x;` inside this module resolves its file. */
  childDir: string
  /** Source offsets of the body of an inline `mod x { … }`; absent for a module that owns its whole file. */
  span?: [number, number]
}

function attrString(attrs: RustToken[][], name: string) {
  for (const attr of attrs) {
    if (ident(attr[0], name) && punct(attr[1], "=") && attr[2]?.kind === "string") return attr[2].value
  }
  return undefined
}

/** `#[cfg_attr(windows, path = "…")]`. */
function pathsOnCondition(attrs: RustToken[][]) {
  return attrs.filter(attr => ident(attr[0], "cfg_attr")).flatMap(attr => {
    const at = attr.findIndex((tok, idx) => ident(tok, "path") && punct(attr[idx + 1], "=") && attr[idx + 2]?.kind === "string")
    return at < 0 ? [] : [attr[at + 2]!.value]
  })
}
const at = (file: string, path: string) => posix.normalize(posix.join(posix.dirname(file), path))

export function hasAttr(attrs: RustToken[][], name: string) {
  return attrs.some(attr => ident(attr[0], name))
}

export function isTestOnlyFile(file: string) {
  return /(?:^|\/)tests\.rs$|_test\.rs$|(?:^|\/)tests\//.test(file)
}

/** Loads a crate (or test target) from its root file, following `mod` declarations through `files`. */
export function loadCrate(files: Map<string, string>, rootFile: string, options: { stripTests: boolean }) {
  const lexed = new Map<string, RustToken[]>()
  const tokensOf = (file: string) => {
    const cached = lexed.get(file)
    if (cached) return cached
    const all = lexRust(files.get(file) ?? "", file)
    const tokens = options.stripTests && !isTestOnlyFile(file) ? stripCfgTestTokens(all, file) : all
    lexed.set(file, tokens)
    return tokens
  }
  const visited = new Set<string>()
  function build(file: string, path: string[], tokens: RustToken[], items: RustItem[], childDir: string, parent?: ModuleNode) {
    const node: ModuleNode = { path, file, tokens, items, children: new Map(), parent, childDir }
    for (const item of items) {
      if (item.kind !== "mod" || !item.name) continue
      if (options.stripTests && hasAttr(item.attrs, "cfg") && isCfgTestOnly(item.attrs)) continue
      if (item.body) {
        const inner = parseItems(tokens, file, item.body[0] + 1, item.body[1])
        const child = build(file, [...path, item.name], tokens, inner, posix.join(childDir, item.name), node)
        child.span = [tokens[item.body[0]]?.offset ?? 0, tokens[item.body[1]]?.offset ?? 0]
        node.children.set(item.name, child)
        continue
      }
      const explicit = attrString(item.attrs, "path")
      const own = [posix.join(childDir, item.name + ".rs"), posix.join(childDir, item.name, "mod.rs")].find(candidate => files.has(candidate))
      const targets = explicit ? [at(file, explicit)] : [...(own ? [own] : []), ...pathsOnCondition(item.attrs).map(path => at(file, path))]
      for (const target of targets) {
        if (!files.has(target) || visited.has(target)) continue
        visited.add(target)
        const childTokens = tokensOf(target)
        const base = posix.basename(target)
        const dir = base === "mod.rs" ? posix.dirname(target) : posix.join(posix.dirname(target), base.replace(/\.rs$/, ""))
        // One name may lead to a file for each system: every one of them ships.
        let name = item.name
        while (node.children.has(name)) name += "'"
        node.children.set(name, build(target, [...path, item.name], childTokens, parseItems(childTokens, target), dir, node))
      }
    }
    return node
  }
  visited.add(rootFile)
  const rootTokens = tokensOf(rootFile)
  return build(rootFile, [], rootTokens, parseItems(rootTokens, rootFile), posix.dirname(rootFile))
}

function isCfgTestOnly(attrs: RustToken[][]) {
  return attrs.some(attr => attr.length === 4 && ident(attr[0], "cfg") && ident(attr[2], "test"))
}

export function walkModules(root: ModuleNode): ModuleNode[] {
  const out: ModuleNode[] = []
  const queue = [root]
  for (const node of queue) {
    out.push(node)
    queue.push(...node.children.values())
  }
  return out
}

/**
 * The files that only tests are compiled from: each way `mod` leads to them from the library or the program of their
 * package passes a `#[cfg(test)]`. A file that nothing declares is not among them, whatever its name says.
 */
export function testOnlyFiles(files: Map<string, string>) {
  const roots = [...files.keys()].filter(file => /^[^/]+\/[^/]+\/src\/(?:lib|main)\.rs$/.test(file))
  const compiled = (stripTests: boolean) => new Set(roots.flatMap(root => walkModules(loadCrate(files, root, { stripTests })).map(node => node.file)))
  const shipped = compiled(true)
  return new Set([...compiled(false)].filter(file => !shipped.has(file)))
}

export function lineOf(source: string, offset = 0) {
  let line = 1
  for (let idx = 0; idx < offset && idx < source.length; idx += 1) if (source.charCodeAt(idx) === 10) line += 1
  return line
}

export type Decl = {
  /** Exported path from the crate root, `::`-joined. */
  key: string
  kind: ItemKind | "reexport"
  signature: string
  file: string
  offset: number
}

/** Token text with every qualified path collapsed to its last segment, so moving an item between modules or
 *  importing it differently leaves the signature unchanged while a changed type, argument or return shows. */
export function normalizeTokens(tokens: RustToken[]) {
  const out: string[] = []
  for (let idx = 0; idx < tokens.length; idx += 1) {
    const tok = tokens[idx]!
    if (tok.kind === "ident" && punct(tokens[idx + 1], "::") && ident(tokens[idx + 2])) continue
    if (punct(tok, "::") && ident(tokens[idx + 1]) && (ident(tokens[idx - 1]) || out.length === 0)) continue
    out.push(tok.kind === "string" ? JSON.stringify(tok.value) : tok.value)
  }
  return out.join(" ")
}

function headerEnd(item: RustItem) {
  return item.body ? item.body[0] : item.end
}

function signatureOf(tokens: RustToken[], item: RustItem, file: string): string {
  const derive = item.attrs.filter(attr => ident(attr[0], "derive")).map(attr => "#[" + normalizeTokens(attr) + "]")
  if (item.kind === "fn") return normalizeTokens(tokens.slice(item.head, headerEnd(item)))
  if ((item.kind === "trait" || item.kind === "impl") && item.body) {
    const members = parseItems(tokens, file, item.body[0] + 1, item.body[1]).map(member =>
      member.kind === "fn"
        ? normalizeTokens(tokens.slice(member.head, headerEnd(member)))
        : normalizeTokens(tokens.slice(member.head, member.end)),
    )
    return [normalizeTokens(tokens.slice(item.head, item.body[0])), "{", ...members, "}"].join(" ")
  }
  return [...derive, normalizeTokens(tokens.slice(item.head, item.end))].join(" ")
}

type Export = { decl?: Decl; module?: ModuleNode }

/** The public surface a crate exports from its root, plus inherent `pub fn`s and trait impls of exported types. */
export function crateSurface(root: ModuleNode): Map<string, Decl> {
  const memo = new Map<ModuleNode, Map<string, Export>>()
  const visiting = new Set<ModuleNode>()

  function findInModule(node: ModuleNode, name: string): Export | undefined {
    if (node.children.has(name)) return { module: node.children.get(name) }
    for (const item of node.items) {
      if (item.name === name && item.kind !== "use" && item.kind !== "mod" && item.kind !== "impl" && item.kind !== "macro-call") {
        return { decl: { key: name, kind: item.kind, signature: signatureOf(node.tokens, item, node.file), file: node.file, offset: node.tokens[item.head]?.offset ?? 0 } }
      }
    }
    return exportsOf(node).get(name)
  }

  function resolve(node: ModuleNode, path: string[]): Export | undefined {
    let current: ModuleNode | undefined = node
    let rest = [...path]
    if (rest[0] === "crate") {
      current = root
      rest = rest.slice(1)
    }
    while (rest[0] === "super") {
      current = current?.parent
      rest = rest.slice(1)
    }
    if (!current || !rest.length) return current ? { module: current } : undefined
    if (path[0] !== "crate" && path[0] !== "super" && !findInModule(current, rest[0]!)) return undefined
    for (const [idx, seg] of rest.entries()) {
      if (!current) return undefined
      const found = findInModule(current, seg)
      if (idx === rest.length - 1) return found
      current = found?.module
    }
    return undefined
  }

  function exportsOf(node: ModuleNode): Map<string, Export> {
    const cached = memo.get(node)
    if (cached) return cached
    const out = new Map<string, Export>()
    if (visiting.has(node)) return out
    visiting.add(node)
    for (const item of node.items) {
      if (item.visibility !== "pub" && !(item.kind === "macro" && hasAttr(item.attrs, "macro_export"))) continue
      if (item.kind === "mod" && item.name && node.children.has(item.name)) {
        out.set(item.name, { module: node.children.get(item.name) })
      } else if (item.kind === "use") {
        for (const binding of expandUseBindings(node.tokens.slice(item.head, item.end), node.file)) {
          const last = binding.path.at(-1)
          if (!last) continue
          if (last === "*") {
            const target = resolve(node, binding.path.slice(0, -1))?.module
            if (target) for (const [name, entry] of exportsOf(target)) if (!out.has(name)) out.set(name, entry)
            continue
          }
          const name = binding.alias && binding.alias !== "_" ? binding.alias : last
          const offset = node.tokens[item.head]?.offset ?? 0
          const found = resolve(node, binding.path)
          out.set(name, found ?? {
            decl: { key: name, kind: "reexport", signature: "reexport " + binding.path.join("::"), file: node.file, offset },
          })
        }
      } else if (item.name && item.kind !== "impl" && item.kind !== "macro-call" && item.kind !== "extern-crate") {
        out.set(item.name, {
          decl: { key: item.name, kind: item.kind, signature: signatureOf(node.tokens, item, node.file), file: node.file, offset: node.tokens[item.head]?.offset ?? 0 },
        })
      }
    }
    visiting.delete(node)
    memo.set(node, out)
    return out
  }

  const surface = new Map<string, Decl>()
  const seenModules = new Set<ModuleNode>()
  function flatten(node: ModuleNode, prefix: string) {
    if (seenModules.has(node)) return
    seenModules.add(node)
    for (const [name, entry] of exportsOf(node)) {
      const key = prefix + name
      if (entry.decl) surface.set(key, { ...entry.decl, key })
      else if (entry.module) flatten(entry.module, key + "::")
    }
  }
  flatten(root, "")
  const exportedTypes = new Set(
    [...surface.values()].filter(decl => ["struct", "enum", "union", "type", "trait"].includes(decl.kind)).map(decl => decl.key.split("::").at(-1)!),
  )
  for (const node of walkModules(root)) {
    for (const item of node.items) {
      if (item.kind !== "impl" || !item.body) continue
      const header = implHeader(node.tokens, item)
      const selfName = header.selfType.at(-1)
      if (!selfName || !exportedTypes.has(selfName)) continue
      const offset = node.tokens[item.head]?.offset ?? 0
      if (header.trait) {
        const key = normalizeTokens(node.tokens.slice(item.head, item.body[0]))
        surface.set(key, { key, kind: "impl", signature: key, file: node.file, offset })
        continue
      }
      for (const member of parseItems(node.tokens, node.file, item.body[0] + 1, item.body[1])) {
        if (member.kind !== "fn" || member.visibility !== "pub" || !member.name) continue
        const key = selfName + "::" + member.name
        surface.set(key, { key, kind: "fn", signature: normalizeTokens(node.tokens.slice(member.head, headerEnd(member))), file: node.file, offset: node.tokens[member.head]?.offset ?? offset })
      }
    }
  }
  return surface
}

type Target = { module: ModuleNode } | { path: string[] }
type Imported = { path: string[]; visibility: Visibility }
type ModuleScope = { items: Map<string, RustItem>; uses: Map<string, Imported[]>; globs: Imported[] }

/** Resolves a path written at `offset` of `file` to the crate, module path and name of its definition. */
export type PathResolver = (file: string, offset: number, path: string[]) => string[] | undefined

/** Follows `use`, `pub use` and glob imports through the modules of all given crates, so a name re-imported from a
 *  parent module (`use super::Ports;` below `use codepuppy_settings::Ports;`) or re-exported by another crate
 *  resolves to the crate that defines it. Test targets have no `ident`. The result is undefined for modules and for
 *  what the sources do not place: locals, the standard library, names generated by macros. */
export function pathResolver(crates: Iterable<{ ident?: string; roots: ModuleNode[] }>): PathResolver {
  const owners = new Map<ModuleNode, { ident?: string; root: ModuleNode; id: number }>()
  const byFile = new Map<string, ModuleNode[]>()
  const libraries = new Map<string, ModuleNode>()
  for (const { ident: name, roots } of crates) {
    if (name && roots[0]) libraries.set(name, roots[0])
    for (const root of roots) {
      for (const node of walkModules(root)) {
        owners.set(node, { ident: name, root, id: owners.size })
        byFile.set(node.file, [...(byFile.get(node.file) ?? []), node])
      }
    }
  }
  const scopes = new Map<ModuleNode, ModuleScope>()
  function scopeOf(node: ModuleNode) {
    const cached = scopes.get(node)
    if (cached) return cached
    const scope: ModuleScope = { items: new Map(), uses: new Map(), globs: [] }
    for (const item of node.items) {
      if (item.kind === "use") {
        for (const { path, alias } of expandUseBindings(node.tokens.slice(item.head, item.end), node.file)) {
          const name = alias ?? path.at(-1)
          if (path.at(-1) === "*") scope.globs.push({ path: path.slice(0, -1), visibility: item.visibility })
          else if (name && name !== "_") scope.uses.set(name, [...(scope.uses.get(name) ?? []), { path, visibility: item.visibility }])
        }
      } else if (item.name && !["mod", "impl", "macro-call", "extern-crate"].includes(item.kind) && !scope.items.has(item.name)) {
        scope.items.set(item.name, item)
      }
    }
    scopes.set(node, scope)
    return scope
  }
  const within = (node: ModuleNode | undefined, owner: ModuleNode): boolean => !!node && (node === owner || within(node.parent, owner))
  const visible = (visibility: Visibility, owner: ModuleNode, from: ModuleNode) =>
    visibility === "pub" || (owners.get(owner)!.root === owners.get(from)!.root && (visibility === "restricted" || within(from, owner)))
  const defined = (node: ModuleNode, rest: string[]): Target => ({ path: [owners.get(node)!.ident ?? "crate", ...node.path, ...rest] })

  /** `name` as seen inside `node` by code in `from`; `last` prefers an item over a module of the same name. */
  function lookup(node: ModuleNode, name: string, last: boolean, from: ModuleNode, seen: Set<string>): Target | undefined {
    const key = owners.get(node)!.id + " " + name + " " + last
    if (seen.has(key)) return undefined
    seen.add(key)
    const scope = scopeOf(node)
    const declared = node.items.find(item => item.kind === "mod" && item.name === name)
    const child = declared && visible(declared.visibility, node, from) ? node.children.get(name) : undefined
    if (child && !last) return { module: child }
    const item = scope.items.get(name)
    if (item && visible(item.visibility, node, from)) return defined(node, [name])
    for (const used of scope.uses.get(name) ?? []) {
      const found = visible(used.visibility, node, from) ? follow(node, used.path, true, seen) : undefined
      if (found) return found
    }
    if (child) return { module: child }
    for (const glob of scope.globs) {
      const target = visible(glob.visibility, node, from) ? follow(node, glob.path, true, seen) : undefined
      const found = target && "module" in target ? lookup(target.module, name, last, node, seen) : undefined
      if (found) return found
    }
    return undefined
  }

  /** `imported` paths name an outside crate when their head is not local; other paths may just be locals. */
  function follow(from: ModuleNode, path: string[], imported: boolean, seen: Set<string>): Target | undefined {
    let current: Target | undefined
    let idx = 0
    if (path[0] === "crate" || path[0] === "self" || path[0] === "super") {
      let node: ModuleNode | undefined = path[0] === "crate" ? owners.get(from)!.root : from
      for (; ["crate", "self", "super"].includes(path[idx] ?? ""); idx += 1) if (path[idx] === "super") node = node?.parent
      current = node && { module: node }
    } else {
      const library = libraries.get(path[0] ?? "")
      current = path.length ? lookup(from, path[0]!, path.length === 1, from, seen) : undefined
      current ??= library ? { module: library } : imported ? { path: path.slice(0, 1) } : undefined
      idx = 1
    }
    for (; current && idx < path.length; idx += 1) {
      if ("path" in current) return { path: [...current.path, ...path.slice(idx)] }
      current = lookup(current.module, path[idx]!, idx === path.length - 1, from, seen) ?? defined(current.module, path.slice(idx, idx + 1))
    }
    return current
  }

  const cache = new Map<ModuleNode, Map<string, string[] | undefined>>()
  return (file, offset, path) => {
    let node: ModuleNode | undefined
    for (const candidate of byFile.get(file) ?? []) {
      const span = candidate.span
      if (span && (offset < span[0] || offset > span[1])) continue
      if (!node || (span && (!node.span || span[0] > node.span[0]))) node = candidate
    }
    if (!node) return undefined
    const known = cache.get(node) ?? new Map<string, string[] | undefined>()
    cache.set(node, known)
    const key = path.join("::")
    if (!known.has(key)) {
      const found = follow(node, path, false, new Set())
      known.set(key, found && "path" in found && found.path[0] !== "crate" ? found.path : undefined)
    }
    return known.get(key)
  }
}

/** `impl<G> Trait for Type where …` split into the trait path (when present) and the self type path. */
export function implHeader(tokens: RustToken[], item: RustItem) {
  const stop = headerEnd(item)
  let idx = item.head + 1
  if (punct(tokens[idx], "<")) {
    let depth = 0
    for (; idx < stop; idx += 1) {
      if (punct(tokens[idx], "<")) depth += 1
      if (punct(tokens[idx], ">") && !punct(tokens[idx - 1], "-")) depth -= 1
      if (depth === 0) {
        idx += 1
        break
      }
    }
  }
  const segments: string[][] = [[]]
  let angle = 0
  for (; idx < stop; idx += 1) {
    const tok = tokens[idx]!
    if (punct(tok, "<")) angle += 1
    if (punct(tok, ">") && !punct(tokens[idx - 1], "-")) angle -= 1
    if (angle === 0 && ident(tok, "for")) {
      segments.push([])
      continue
    }
    if (angle === 0 && ident(tok, "where")) break
    if (angle === 0 && tok.kind === "ident" && !["dyn", "mut", "const", "unsafe"].includes(tok.value)) segments.at(-1)!.push(tok.value)
    if (angle === 0 && punct(tok, "!")) segments.at(-1)!.push("!")
  }
  if (segments.length === 2) return { trait: segments[0]!.filter(seg => seg !== "!"), negative: segments[0]!.includes("!"), selfType: segments[1]! }
  return { trait: undefined, negative: false, selfType: segments[0]! }
}

export type Reference = {
  chain: string[]
  offset: number
  kind: "use" | "path" | "name" | "impl" | "call"
  /** For impl references: the self type; for calls: the method. */
  detail?: string
  /** Set when the reference sits inside the body of an `impl` of a trait (the resolved trait path). */
  insideImplOf?: string[]
}

export type ReferenceOptions = {
  /** Rust identifier of the crate that owns the file: `crate::`, `self::` and `super::` resolve into it. */
  crateIdent?: string
  /** Names the owning crate exports, for unqualified names reached through `use super::*` and the like. */
  ownExports?: Set<string>
  /** Exports of other crates, so `use other::*` only binds names that crate really exports. */
  exportsOf?: (crateIdent: string) => Set<string> | undefined
  /** Follows re-imports across modules and crates; without it a path resolves only through this file's `use`s. */
  resolve?: PathResolver
}

const IMPL_BOUNDARY = new Set(["}", ";", "{", "]"])

/** Impl items at any depth (modules, function bodies, tests), excluding `impl Trait` in type position. */
export function findImpls(tokens: RustToken[], file: string): RustItem[] {
  const impls: RustItem[] = []
  for (let idx = 0; idx < tokens.length; idx += 1) {
    if (!ident(tokens[idx], "impl")) continue
    let prev = idx - 1
    while (ident(tokens[prev], "unsafe") || ident(tokens[prev], "default")) prev -= 1
    if (ident(tokens[prev], "pub")) prev -= 1
    const before = tokens[prev]
    if (before && !(before.kind === "punct" && IMPL_BOUNDARY.has(before.value))) continue
    const found = itemEnd(tokens, idx + 1, "impl", file)
    if (!found.body) continue
    impls.push({ kind: "impl", visibility: "private", attrs: [], head: idx, ...found })
  }
  return impls
}

function useSpans(tokens: RustToken[], file: string) {
  const spans: Array<[number, number]> = []
  for (let idx = 0; idx < tokens.length; idx += 1) {
    if (!ident(tokens[idx], "use") || punct(tokens[idx - 1], ".") || punct(tokens[idx - 1], "::")) continue
    // `impl Trait + use<'a, T>` names what a return type captures; it imports nothing.
    if (punct(tokens[idx + 1], "<")) continue
    const semi = findTopLevelSemicolon(tokens, idx + 1, file)
    spans.push([idx, semi + 1])
    idx = semi
  }
  return spans
}

/** Every path, bare name, impl header and method call a file makes, resolved through its `use` bindings. */
export function fileReferences(file: string, tokens: RustToken[], options: ReferenceOptions = {}) {
  // A `use` binds its name inside the enclosing block only, so a function-local import cannot rename a module import.
  const bindings = new Map<string, Array<{ from: number; to: number; path: string[] }>>()
  const globs: string[][] = []
  const spans = useSpans(tokens, file)
  const open: number[] = []
  let cursor = 0
  for (const [from, to] of spans) {
    for (; cursor < from; cursor += 1) {
      if (punct(tokens[cursor], "{")) open.push(cursor)
      if (punct(tokens[cursor], "}")) open.pop()
    }
    cursor = to
    const block = open.at(-1)
    const scope = block === undefined ? { from: -1, to: tokens.length } : { from: block, to: findMatchingClose(tokens, block, "{", "}", file) }
    for (const binding of expandUseBindings(tokens.slice(from, to), file)) {
      const name = binding.alias ?? binding.path.at(-1)
      if (binding.path.at(-1) === "*") globs.push(binding.path.slice(0, -1))
      else if (name && name !== "_") bindings.set(name, [...(bindings.get(name) ?? []), { ...scope, path: binding.path }])
    }
  }
  const boundAt = (name: string, idx: number) =>
    (bindings.get(name) ?? []).filter(scope => idx > scope.from && idx < scope.to)
      .reduce<{ from: number; path: string[] } | undefined>((best, scope) => (best && best.from > scope.from ? best : scope), undefined)?.path
  const crateRoot = (chain: string[]) => {
    if (!options.crateIdent) return chain
    if (chain[0] === "crate" || chain[0] === "self") return [options.crateIdent, ...chain.slice(1)]
    if (chain[0] === "super") return [options.crateIdent, ...chain.slice(chain.lastIndexOf("super") + 1)]
    return chain
  }
  const resolveChain = (chain: string[], idx: number): string[] => {
    const head = chain[0]!
    const bound = boundAt(head, idx)
    const written = bound && bound[0] !== head ? [...bound, ...chain.slice(1)] : chain
    const definition = options.resolve?.(file, tokens[idx]?.offset ?? 0, written)
    if (definition) return definition
    if (written !== chain) return crateRoot(written)
    const rooted = crateRoot(chain)
    if (rooted !== chain || chain.length > 1) return rooted
    for (const glob of globs) {
      const root = crateRoot(glob)
      const owner = root[0]
      if (!owner) continue
      const exported = owner === options.crateIdent ? options.ownExports : options.exportsOf?.(owner)
      if (exported?.has(head)) return [...(owner === options.crateIdent ? [owner] : root), head]
    }
    if (options.crateIdent && options.ownExports?.has(head)) return [options.crateIdent, head]
    return chain
  }

  const refs: Reference[] = []
  /** Records the defining crate of an imported path and, when a re-export hides it, the crate the source names. */
  const recordUse = (path: string[], offset: number) => {
    const named = crateRoot(path)
    const definition = options.resolve?.(file, offset, path)
    refs.push({ chain: definition ?? named, offset, kind: "use" })
    if (definition && definition[0] !== named[0] && named[0] !== options.crateIdent) refs.push({ chain: named, offset, kind: "use" })
  }
  for (const [from, to] of spans) {
    for (const binding of expandUseBindings(tokens.slice(from, to), file)) {
      const path = binding.path.at(-1) === "*" ? binding.path.slice(0, -1) : binding.path
      recordUse(path, tokens[from]?.offset ?? 0)
    }
  }
  const implSpans: Array<{ from: number; to: number; trait: string[] }> = []
  const implHeaders: Array<[number, number]> = []
  for (const item of findImpls(tokens, file)) {
    const header = implHeader(tokens, item)
    if (!header.trait?.length) continue
    const chain = resolveChain(header.trait, item.head)
    implSpans.push({ from: item.body![0], to: item.body![1], trait: chain })
    implHeaders.push([item.head, item.body![0]])
    refs.push({ chain, offset: tokens[item.head]?.offset ?? 0, kind: "impl", detail: header.selfType.at(-1) })
  }
  const enclosingImpl = (idx: number) => implSpans.find(span => idx > span.from && idx < span.to)?.trait
  // Trait impl headers are already recorded as impl references; do not count their paths again as uses.
  const skip = [...spans, ...implHeaders].sort((a, b) => a[0] - b[0])
  let spanIdx = 0
  for (let idx = 0; idx < tokens.length; idx += 1) {
    while (spanIdx < skip.length && skip[spanIdx]![1] <= idx) spanIdx += 1
    if (spanIdx < skip.length && idx >= skip[spanIdx]![0]) {
      idx = skip[spanIdx]![1] - 1
      continue
    }
    const tok = tokens[idx]!
    if (punct(tok, ".") && ident(tokens[idx + 1]) && (punct(tokens[idx + 2], "(") || punct(tokens[idx + 2], "::"))) {
      const method = tokens[idx + 1]!
      refs.push({ chain: [method.value], offset: method.offset ?? 0, kind: "call", detail: method.value, insideImplOf: enclosingImpl(idx) })
      idx += 1
      continue
    }
    if (tok.kind !== "ident" || punct(tokens[idx - 1], "::") || punct(tokens[idx - 1], ".")) continue
    const chain = [tok.value]
    let walk = idx
    while (punct(tokens[walk + 1], "::") && ident(tokens[walk + 2])) {
      chain.push(tokens[walk + 2]!.value)
      walk += 2
    }
    const resolved = resolveChain(chain, idx)
    refs.push({ chain: resolved, offset: tok.offset ?? 0, kind: chain.length > 1 ? "path" : "name", insideImplOf: enclosingImpl(idx) })
    if (chain.length > 1 && resolved[0] !== tok.value && !boundAt(tok.value, idx) && options.exportsOf?.(tok.value)) {
      refs.push({ chain, offset: tok.offset ?? 0, kind: "use" })
    }
    idx = walk
  }
  return refs
}
