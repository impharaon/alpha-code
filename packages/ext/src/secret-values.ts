import { parseEnv } from "node:util"
import { isUtf8 } from "node:buffer"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"

export function envAssignments(text: string) {
  const counts = new Map<string, number>()
  let consumed = 0
  return [...text.matchAll(/^[\t \uFEFF]*(?:export[\t ]+)?([a-zA-Z_][a-zA-Z0-9_]*)[\t ]*=[\t ]*/gm)].flatMap(
    (match) => {
      if (match.index < consumed) return []
      const start = match.index + match[0].length
      const quote = text[start]
      const close = quote === '"' || quote === "'" || quote === "`" ? text.indexOf(quote, start + 1) : -1
      const quoted = close !== -1
      const end = quoted
        ? close + 1
        : (() => {
            const line = text.indexOf("\n", start)
            const stop = line === -1 ? text.length : line
            const comment = text.indexOf("#", start)
            return comment !== -1 && comment < stop ? comment : stop
          })()
      consumed = end
      const value = parseEnv(`${match[1]}=${text.slice(start, end)}`)[match[1]]
      if (value === undefined) return []
      const occurrence = (counts.get(match[1]) ?? 0) + 1
      counts.set(match[1], occurrence)
      const valueEnd = quoted ? end : end - (text.slice(start, end).match(/[\t \r]*$/)?.[0].length ?? 0)
      return [{ name: match[1], value, occurrence, start: match.index, end, valueStart: start, valueEnd, rhs: text.slice(start, valueEnd) }]
    },
  )
}

/**
 * Credential fields embedded in one value, whatever its name (spec v5 BR-06): the userinfo password of every
 * `scheme://user:password@` occurrence (the authority ends at `/ ? #` or whitespace; userinfo runs to its last `@`, so
 * multi-host and unencoded `@` keep the whole password), and the value of each credential-keyed `key=value` segment
 * (`Password=…;`, `?password=`, `&pwd=`). `whole` marks the URL credential shape without an extractable password.
 */
function embeddedFields(text: string) {
  const spans: [number, number][] = []
  let whole = false
  for (const scheme of text.matchAll(/[a-z][a-z0-9+.-]*:\/\//gi)) {
    const start = scheme.index + scheme[0].length
    const authority = text.slice(start).match(/^[^\s/?#]*/)![0]
    const at = authority.lastIndexOf("@")
    const colon = at === -1 ? -1 : authority.slice(0, at).indexOf(":")
    if (colon === -1) continue
    if (colon + 1 === at) whole = true
    else spans.push([start + colon + 1, start + at])
  }
  for (const segment of text.matchAll(/(?:^|[;&?\s])([A-Za-z][\w.-]*)[\t ]*=[\t ]*("[^"]*"|'[^']*'|\{[^}]*\}|[^;&\s#]*)/g)) {
    if (!ProtectedFiles.isCredentialName(segment[1])) continue
    const delimited = /^["'{]/.test(segment[2]) ? 1 : 0
    const end = segment.index + segment[0].length - delimited
    const start = end - segment[2].length + 2 * delimited
    if (start < end) spans.push([start, end])
  }
  const merged = spans
    .toSorted((left, right) => left[0] - right[0])
    .reduce<[number, number][]>((result, span) => {
      const last = result.at(-1)
      if (last && span[0] <= last[1]) last[1] = Math.max(last[1], span[1])
      else result.push([...span])
      return result
    }, [])
  return { whole, spans: merged }
}

/** Each embedded field as written and percent-decoded; an invalid escape keeps only the written form. */
function embeddedStrings(text: string) {
  return [
    ...new Set(
      embeddedFields(text).spans.flatMap(([start, end]) => {
        const written = text.slice(start, end)
        try {
          return [written, decodeURIComponent(written)]
        } catch {
          return [written]
        }
      }),
    ),
  ]
}

/** Structured leaves and assignment lines: embedded fields, or the whole value for a credential shape without one. */
function embedded(value: unknown): Uint8Array[] {
  if (typeof value !== "string") return []
  if (embeddedFields(value).whole) return secretScalar("password", value)
  return embeddedStrings(value).flatMap((text) => secretScalar("password", text))
}

/** `text[from, to)` with every span that reaches into it shown as one placeholder. */
export function maskSpans(text: string, spans: readonly (readonly [number, number])[], from = 0, to = text.length) {
  let cursor = from
  let result = ""
  for (const [start, end] of spans) {
    if (end <= cursor || start >= to) continue
    result += text.slice(cursor, Math.max(cursor, start)) + ProtectedFiles.REDACTED
    cursor = Math.min(end, to)
  }
  return result + text.slice(cursor, to)
}

/**
 * How one env value is shown (spec v5 BR-06, the same credential-field rule as structured files): a credential name hides
 * the value; otherwise only embedded fields are masked in place. A source whose quoting/escapes change those fields, or a
 * credential shape without an extractable password, keeps the whole value hidden.
 */
export function envView(record: { name: string; value: string; rhs: string }) {
  if (ProtectedFiles.isCredentialName(record.name)) return { kind: "secret" as const }
  const parsed = embeddedFields(record.value)
  if (parsed.whole) return { kind: "secret" as const }
  if (!parsed.spans.length) return { kind: "public" as const }
  const quote = /^(["'`])[\s\S]*\1$/.test(record.rhs) ? 1 : 0
  const inner = record.rhs.slice(quote, record.rhs.length - quote)
  const written = embeddedFields(inner)
  const texts = (text: string, spans: readonly [number, number][]) => JSON.stringify(spans.map(([start, end]) => text.slice(start, end)))
  if (written.whole || texts(inner, written.spans) !== texts(record.value, parsed.spans)) return { kind: "secret" as const }
  const spans = written.spans.map(([start, end]): [number, number] => [start + quote, end + quote])
  return { kind: "embedded" as const, spans, value: maskSpans(record.value, parsed.spans), rhs: maskSpans(record.rhs, spans) }
}

export function envSecret(record: { name: string; value: string; rhs: string }) {
  return envView(record).kind === "secret"
}

/**
 * What one protected file contributes (DESIGN-desktop-sole-authority-and-ux §4.4.1): read exactly, or — for a YAML/TOML
 * document the static reader cannot follow — by the token-superset scan, which still covers the whole text.
 */
export type CredentialExtraction =
  | { kind: "complete"; values: Uint8Array[] }
  | { kind: "fallback"; values: Uint8Array[]; coverage: "complete"; errorCode: "PARSE" }

/** Collect only published credential fields; callers own IO and failure handling. */
export function credentialValues(file: ProtectedFiles.ProtectedFile, bytes: Uint8Array): Uint8Array[] {
  return credentialExtraction(file, bytes).values
}

export function credentialExtraction(file: ProtectedFiles.ProtectedFile, bytes: Uint8Array): CredentialExtraction {
  if (file.profile === "kube" || file.profile === "credential-document") {
    const selection = ProtectedFiles.CredentialFields[file.profile]
    if (file.format !== "json" && !("raw" in selection)) {
      const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes)
      let document: unknown
      try {
        document = staticDocument(text)
      } catch {
        return { kind: "fallback", values: supersetValues(text), coverage: "complete", errorCode: "PARSE" }
      }
      return { kind: "complete", values: documentValues(file.profile, document) }
    }
  }
  return { kind: "complete", values: exactValues(file, bytes) }
}

function exactValues(file: ProtectedFiles.ProtectedFile, bytes: Uint8Array): Uint8Array[] {
  const selection = ProtectedFiles.CredentialFields[file.profile]
  if ("raw" in selection) {
    if (selection.raw === "bytes") return bytes.length ? [bytes] : []
    // A DER or other binary key has no text lines; its bytes are the value (§4.4.2 point 2).
    if (!isUtf8(bytes)) return bytes.length ? [bytes] : []
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes)
    return [
      bytes,
      ...text
        .split(/\r?\n/)
        .filter((line) => line && !/^-----.*-----$/.test(line))
        .map((line) => Buffer.from(line)),
    ].filter((value) => value.length > 0)
  }
  const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes)
  if (file.profile === "env")
    return envAssignments(text).flatMap((item) => (envSecret(item) ? credentialUnits(item.name, item.value) : embedded(item.value)))
  if (file.format === "json") return documentValues(file.profile, JSON.parse(text))
  if (file.format === "credential-url")
    return text
      .split(/\r?\n/)
      .filter((line) => line.trim() && !/^\s*#/.test(line))
      .flatMap((line) => {
        // A line that is no URL still has its credential fields read (§4.4.2 point 4).
        if (!URL.canParse(line.trim())) return embedded(line)
        const value = new URL(line.trim()).password
        return [...secretScalar("password", value), ...secretScalar("password", decodeURIComponent(value))]
      })
  if (file.format === "netrc") {
    const withoutMacros = text.replace(/(^|\n)[\t ]*macdef[^\n]*\n(?:[^\n]+\n)*(?:\n|$)/g, "\n")
    const tokens = (withoutMacros.match(/"(?:\\.|[^"\\])*"|'[^']*'|#[^\n]*|[^\s#]+/g) ?? []).filter(
      (token) => !token.startsWith("#"),
    )
    const values: Uint8Array[] = []
    for (let index = 0; index < tokens.length; index++) {
      const token = tokens[index]
      if (token === "default") continue
      // Keywords some clients add (`port 443`, `protocol https`, `force yes`) carry no secret; skip them with their value.
      if (NETRC_NON_SECRET.has(token)) {
        index++
        continue
      }
      // A word outside the grammar is skipped alone, so the rest of the file is still read.
      if (!["machine", "login", "account", "password"].includes(token) || index + 1 === tokens.length) continue
      const name = tokens[index++]
      if (name === "password") values.push(...secretScalar(name, scalar(tokens[index])))
    }
    return values
  }
  if (file.profile === "kube" || file.profile === "credential-document")
    return documentValues(file.profile, staticDocument(text))
  if (!("assignments" in selection)) throw new Error("Invalid protected profile")
  const values: Uint8Array[] = []
  const lines = text.split(/\r?\n/)
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index]
    if (/^\s*(?:[;#]|\[|$)/.test(line)) continue
    // An assignment first (`//registry/:_authToken=…` is one); a line with no `=` is a bare flag or a `//` comment.
    const match = line.match(/^\s*([^=]+?)\s*=\s*(.*)$/)
    if (!match) continue
    const parts = [match[2].trim()]
    const indent = line.match(/^\s*/)![0].length
    while (index + 1 < lines.length && lines[index + 1].trim() && lines[index + 1].match(/^\s*/)![0].length > indent)
      parts.push(lines[++index].trim())
    values.push(...embedded(parts.join("\n").replace(/^(["'])(.*)\1$/s, "$2")))
    if (!selection.assignments.some((pattern) => fieldMatch(match[1], pattern))) continue
    values.push(...secretScalar(match[1], file.profile === "npm" ? scalar(parts.join("\n")) : parts.join("\n")))
  }
  return values
}

const NETRC_NON_SECRET = new Set(["port", "protocol", "force"])
/** The shortest value the superset scan keeps when its key is no credential name: shorter words would garble output. */
const SUPERSET_MIN_LENGTH = 8

type SupersetCandidate = { name: string; value: string; anchored?: boolean }
type SupersetAlias = { name: string; anchor: string }

/**
 * §4.4.2 point 4 token-superset scan for a YAML/TOML document the static reader cannot follow (anchors with tags, dialects):
 * every quoted string, every scalar after `:` or `=`, every indented block, every scalar of a flow collection under its own
 * key, every aliased scalar under the key that uses it, and every embedded credential field. It masks more than the exact
 * reader — never less: a credential-named key or an anchored scalar keeps any non-public value, any other key a long one.
 */
function supersetValues(text: string): Uint8Array[] {
  const candidates: SupersetCandidate[] = []
  // An anchor names every form of its value: the decoded scalar and, for a quoted one, the text as written.
  const anchors = new Map<string, string[]>()
  const aliases: SupersetAlias[] = []
  for (const quoted of text.matchAll(/"((?:\\.|[^"\\\n])*)"|'((?:''|[^'\n])*)'/g)) {
    if (quoted[2] !== undefined) candidates.push({ name: "", value: quoted[2].replaceAll("''", "'") })
    else candidates.push({ name: "", value: quoted[1] }, { name: "", value: decodeDoubleQuoted(quoted[1]) })
  }
  const lines = text.split(/\r?\n/)
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index]
    if (/^\s*(?:#|$)/.test(line)) continue
    // A quoted key takes `:` or `=` with no space after it (`"token":"v"`, JSON is YAML 1.2); a plain key needs one after `:`.
    const entry = line.match(/^(\s*)(?:-\s+)?(?:("(?:\\.|[^"\\])*"|'(?:''|[^'])*')\s*[:=]\s*|([^:=#\s{[][^:=]*?)\s*(?::(?:\s+|$)|=)\s*)?(.*)$/)!
    const name = entry[2] !== undefined ? quotedScalar(entry[2], 0)!.value : (entry[3] ?? "").replace(/^["']|["']$/g, "")
    // Anchors, tags and aliases are structure, not values; an anchor names the value, an alias uses one.
    let rest = entry[4]
    let anchor: string | undefined
    let alias: string | undefined
    for (let property = rest.match(PROPERTY); property; property = rest.match(PROPERTY)) {
      if (property[1] === "&") anchor = property[2]
      else if (property[1] === "*") alias = property[2]
      rest = rest.slice(property[0].length)
    }
    if (alias !== undefined) {
      aliases.push({ name, anchor: alias })
      continue
    }
    if (/^[{[]/.test(rest)) {
      const from = index
      let flow = rest
      while (!flowClosed(flow) && index + 1 < lines.length) flow += "\n" + lines[++index]
      const inner = flowScalars(flow, name, anchors, aliases)
      if (inner) {
        candidates.push(...inner)
        continue
      }
      // Not one well-formed collection: its lines are read one by one, as any other.
      index = from
    }
    const value = rest.trim()
    // A quoted scalar is decoded, and a `#` inside its quotes is part of it; only a plain scalar ends at ` #`. An unclosed
    // quote (its scalar goes on to the next lines) keeps the written line.
    const quote = /^["']/.test(value)
    const quoted = quote ? quotedScalar(value, 0) : undefined
    const forms = quoted ? [...new Set([quoted.value, quoted.raw])] : quote ? [value.slice(1)] : [value.replace(/\s+#.*$/, "").trim()]
    if (!quote && /^[|>][-+]?\d*$/.test(forms[0])) {
      const indent = entry[1].length
      const block: string[] = []
      while (index + 1 < lines.length && (!lines[index + 1].trim() || lines[index + 1].match(/^\s*/)![0].length > indent))
        block.push(lines[++index].trim())
      const joined = block.filter(Boolean).join("\n")
      candidates.push({ name, value: joined, anchored: anchor !== undefined })
      if (anchor !== undefined) anchors.set(anchor, [joined])
      continue
    }
    const written = forms.filter(Boolean)
    if (!written.length) continue
    for (const form of written) candidates.push({ name, value: form, anchored: anchor !== undefined })
    if (anchor !== undefined) anchors.set(anchor, written)
  }
  // An alias is the anchored scalar under the key that uses it (a mapping's own keys were read where it is written).
  for (const { name, anchor } of aliases) for (const value of anchors.get(anchor) ?? []) candidates.push({ name, value, anchored: true })
  const units = candidates.flatMap(({ name, value, anchored }) => {
    if (ProtectedFiles.isPublicValue({ name, value })) return []
    const credential = ProtectedFiles.isCredentialName(name)
    return credentialUnits(credential ? name : "token", value).filter((unit) => credential || anchored || unit.length >= SUPERSET_MIN_LENGTH)
  })
  const embeddedUnits = embeddedStrings(text).flatMap((field) => secretScalar("password", field))
  const seen = new Set<string>()
  return [...units, ...embeddedUnits].filter((unit) => {
    const key = Buffer.from(unit).toString("base64")
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

/** A YAML node property at the start of a value: `&anchor`, `*alias` or a `!tag`. */
const PROPERTY = /^([&!*])([^\s,[\]{}]*)\s*/

/**
 * The quoted YAML scalar that starts at `text[at]` (a `"` or `'`): its decoded value, its inner text as written (line
 * breaks folded to one space) and the index after its closing quote. Undefined when the quote does not close in `text`.
 */
function quotedScalar(text: string, at: number): { value: string; raw: string; end: number } | undefined {
  const quote = text[at]
  let end = at + 1
  for (; end < text.length; end++) {
    if (quote === '"' && text[end] === "\\") end++
    else if (text[end] === quote) {
      if (quote === "'" && text[end + 1] === "'") end++
      else break
    }
  }
  if (end >= text.length) return
  const raw = text.slice(at + 1, end).replace(/\s*\n\s*/g, " ")
  return { value: quote === "'" ? raw.replaceAll("''", "'") : decodeDoubleQuoted(raw), raw, end: end + 1 }
}

/** YAML 1.2 double-quoted escapes (a superset of JSON's); an escape YAML does not define is kept as written. */
const YAML_ESCAPES: Record<string, string> = {
  "0": "\0", a: "\x07", b: "\b", t: "\t", "\t": "\t", n: "\n", v: "\v", f: "\f", r: "\r", e: "\x1b", " ": " ",
  '"': '"', "/": "/", "\\": "\\", N: "\x85", _: "\xa0", L: "\u2028", P: "\u2029",
}
function decodeDoubleQuoted(raw: string) {
  return raw.replace(/\\(x[0-9a-fA-F]{2}|u[0-9a-fA-F]{4}|U[0-9a-fA-F]{8}|[\s\S])/g, (written, escape: string) => {
    if (escape.length === 1) return YAML_ESCAPES[escape] ?? written
    const point = Number.parseInt(escape.slice(1), 16)
    return point <= 0x10ffff ? String.fromCodePoint(point) : written
  })
}

/** Whether a flow collection's brackets close within `text` (quoted and commented brackets do not count). */
function flowClosed(text: string) {
  let depth = 0
  for (let at = 0; at < text.length; at++) {
    const char = text[at]
    if (char === '"' || char === "'") {
      for (at++; at < text.length && text[at] !== char; at++) if (char === '"' && text[at] === "\\") at++
    } else if (char === "#" && /\s/.test(text[at - 1] ?? "")) while (at + 1 < text.length && text[at + 1] !== "\n") at++
    else if (char === "{" || char === "[") depth++
    else if (char === "}" || char === "]") depth--
  }
  return depth <= 0
}

/** A sequence item takes its key's singular when that is a credential name (`tokens: [...]` holds tokens). */
const itemName = (name: string) => (ProtectedFiles.isCredentialName(name.replace(/s$/i, "")) ? name.replace(/s$/i, "") : name)

/**
 * The scalars of one YAML/TOML flow collection (`{k: v}`, `[a, b]`, `{ k = "v" }`), each under its own key — a sequence
 * item under the key that holds the sequence — recording the anchors it defines and the aliases it uses. Undefined when it
 * is not one well-formed collection; the caller then keeps the written text.
 */
function flowScalars(text: string, outer: string, anchors: Map<string, string[]>, aliases: SupersetAlias[]): SupersetCandidate[] | undefined {
  const found: SupersetCandidate[] = []
  let at = 0
  const space = () => {
    for (;;) {
      while (at < text.length && /\s/.test(text[at])) at++
      if (text[at] !== "#") return
      while (at < text.length && text[at] !== "\n") at++
    }
  }
  // After a quoted key `:` and `=` separate with no space (`{"token":"v"}`, `{"token"="v"}`); after a plain key `:` needs a
  // space or flow indicator (YAML), and `=` a space — unless the item is being read as a TOML `key=value`.
  const separator = (quotedKey: boolean, equals = false) =>
    (text[at] === ":" && (quotedKey || at + 1 >= text.length || /[\s,[\]{}]/.test(text[at + 1]))) ||
    (text[at] === "=" && (quotedKey || equals || /\s/.test(text[at + 1] ?? "")))
  const properties = () => {
    let anchor: string | undefined
    for (space(); /^[&!]/.test(text[at] ?? ""); space()) {
      const property = text.slice(at).match(PROPERTY)!
      if (property[1] === "&") anchor = property[2]
      at += property[0].length
    }
    return anchor
  }
  type Read = { value: string; raw?: string; quoted?: boolean } | { alias: string }
  // A scalar or an alias; in a key position a plain scalar ends at its separator.
  const scalar = (key: boolean, equals = false): Read | undefined => {
    if (text[at] === "*") {
      const alias = text.slice(at).match(PROPERTY)!
      at += alias[0].length
      return { alias: alias[2] }
    }
    if (text[at] === '"' || text[at] === "'") {
      const quoted = quotedScalar(text, at)
      if (!quoted) return
      at = quoted.end
      return { value: quoted.value, raw: quoted.raw, quoted: true }
    }
    const start = at
    while (at < text.length && !/[,[\]{}]/.test(text[at]) && !(key && separator(false, equals)) && !(text[at] === "#" && /\s/.test(text[at - 1] ?? ""))) at++
    return { value: text.slice(start, at).trim() }
  }
  const record = (name: string, read: Read, anchor: string | undefined) => {
    if ("alias" in read) return void aliases.push({ name, anchor: read.alias })
    const forms = [...new Set([read.value, read.raw ?? ""])].filter(Boolean)
    if (!forms.length) return
    for (const value of forms) found.push({ name, value, anchored: anchor !== undefined })
    if (anchor !== undefined) anchors.set(anchor, forms)
  }
  const collection = (name: string): boolean => {
    const close = text[at] === "{" ? "}" : "]"
    const item = close === "]" ? itemName(name) : name
    at++
    for (;;) {
      const anchor = properties()
      if (text[at] === close) {
        at++
        return true
      }
      if (at >= text.length) return false
      if (text[at] === "{" || text[at] === "[") {
        if (!collection(item)) return false
      } else {
        const start = at
        let read = scalar(true)
        if (!read) return false
        space()
        // A plain item with `=` and no YAML separator is also read as a TOML `key=value` (`{token="v"}`); the item as
        // written stays a candidate too, so a value that only looks like one (`Zm9v==`) is never lost.
        const equals = !("alias" in read) && !read.quoted && !separator(false) && read.value.includes("=")
        if (equals) {
          record(item, read, anchor)
          at = start
          read = scalar(true, true)!
          space()
        }
        if (!separator("value" in read && read.quoted === true, equals)) {
          if (!equals) record(item, read, anchor)
        } else {
          at++
          const key = "value" in read ? read.value.replace(/^["']|["']$/g, "") : ""
          const valueAnchor = properties()
          if (text[at] === "{" || text[at] === "[") {
            if (!collection(key)) return false
          } else if (text[at] !== "," && text[at] !== close) {
            const value = scalar(false)
            if (!value) return false
            record(key, value, valueAnchor)
          }
        }
      }
      space()
      if (text[at] === ",") at++
      else if (text[at] !== close) return false
    }
  }
  space()
  if (!/^[{[]/.test(text[at] ?? "") || !collection(outer)) return
  space()
  return at === text.length ? found : undefined
}

/**
 * The units one credential value contributes (spec v5 BR-06 env rule): the whole value, each non-empty line, and every
 * embedded field as written and decoded. A credential name never takes the public-value exemption.
 */
function credentialUnits(name: string, value: string): Uint8Array[] {
  return [...secretScalar(name, value), ...embeddedStrings(value).flatMap((field) => secretScalar("password", field))]
}

/** A value the app registered (spec v7 BR-03): the same units as a credential-named env variable, with no length threshold. */
export function registeredCredentialUnits(value: string): Uint8Array[] {
  return credentialUnits("token", value)
}

export function documentValues(profile: ProtectedFiles.CredentialProfile, document: unknown): Uint8Array[] {
  const selection = ProtectedFiles.CredentialFields[profile]
  if ("names" in selection)
    return leaves(document).flatMap((item) => [
      ...(ProtectedFiles.isCredentialName(item.path.at(-1) ?? "") ? secretScalar(item.path.at(-1)!, item.value) : []),
      ...embedded(item.value),
    ])
  if (!("json" in selection)) return []
  return leaves(document).flatMap((item) => [
    ...(selection.json.some((selector) => selected(item.path, selector)) ? secretScalar(item.path.at(-1) ?? "", item.value) : []),
    ...embedded(item.value),
  ])
}

export function secretScalar(name: string, value: unknown): Uint8Array[] {
  if (value instanceof Uint8Array) return value.length ? [value] : []
  if (value !== null && typeof value !== "string" && typeof value !== "number" && typeof value !== "boolean")
    throw new Error("Invalid credential scalar")
  if (value === null || value === "" || ProtectedFiles.isPublicValue({ name, value })) return []
  const text = String(value)
  return [...new Set([text, ...text.split(/\r?\n/)])].filter((part) => part.length > 0).map((part) => Buffer.from(part))
}

function leaves(value: unknown, prefix: readonly string[] = [], ancestors = new Set<object>()): { path: readonly string[]; value: unknown }[] {
  if (typeof value !== "object" || value === null) return [{ path: prefix, value }]
  if (ancestors.has(value)) return []
  return Object.entries(value).flatMap(([key, child]) => leaves(child, [...prefix, key], new Set([...ancestors, value])))
}

function selected(path: readonly string[], selector: readonly string[]): boolean {
  if (!selector.length) return !path.length
  if (selector[0] === "**")
    return selected(path, selector.slice(1)) || (path.length > 0 && selected(path.slice(1), selector))
  return (
    path.length > 0 && (selector[0] === "*" || selector[0] === path[0]) && selected(path.slice(1), selector.slice(1))
  )
}

function fieldMatch(name: string, pattern: string) {
  return new RegExp(
    `^${pattern
      .split("*")
      .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
      .join(".*")}$`,
    "i",
  ).test(name)
}

function scalar(value: string, anchors = new Map<string, unknown>()): unknown {
  const text = value.trim()
  if (text.startsWith('"')) return JSON.parse(text)
  if (text.startsWith("'")) {
    if (!text.endsWith("'")) throw new Error("Invalid protected string")
    return text.slice(1, -1).replaceAll("''", "'")
  }
  if (/^(?:true|false)$/i.test(text)) return text.toLowerCase() === "true"
  if (/^(?:null|~)$/i.test(text)) return null
  if (/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(text)) return Number(text)
  if (text.startsWith("*")) {
    const name = text.slice(1).replace(/\s+#.*$/, "").trim()
    if (!anchors.has(name)) throw new Error("Unknown protected document alias")
    return anchors.get(name)
  }
  if (text.startsWith("[")) {
    if (!text.endsWith("]")) throw new Error("Invalid protected sequence")
    const items: string[] = []
    let start = 1, depth = 0, quote = ""
    for (let index = 1; index < text.length - 1; index++) {
      const char = text[index]
      if (quote) { if (char === quote && text[index - 1] !== "\\") quote = ""; continue }
      if (char === '"' || char === "'") { quote = char; continue }
      if (char === "[" || char === "{") depth++
      if (char === "]" || char === "}") depth--
      if (char === "," && depth === 0) { items.push(text.slice(start, index)); start = index + 1 }
    }
    if (quote || depth) throw new Error("Invalid protected sequence")
    if (text.slice(start, -1).trim()) items.push(text.slice(start, -1))
    return items.map((item) => scalar(item, anchors))
  }
  if (/^[!&]|^\{/.test(text)) {
    if (text.startsWith("{")) return JSON.parse(text)
    throw new Error("Unsupported protected document syntax")
  }
  return text.replace(/\s+#.*$/, "")
}

// Static YAML/TOML values; aliases share data, without executing tags, shell or interpolation.
function staticDocument(text: string): unknown {
  if (/^\s*[\[{]/.test(text) && !/^\s*\[\[?[a-zA-Z_][\w.-]*\]\]?/.test(text)) return JSON.parse(text)
  const root: Record<string, unknown> = Object.create(null)
  const stack: { indent: number; path: string[]; sequence?: boolean }[] = [{ indent: -1, path: [] }]
  const arrays = new Map<string, number>()
  const anchors = new Map<string, unknown>()
  const lines = text.split(/\r?\n/)
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index]
    if (/^\s*(?:#|---\s*$|$)/.test(line)) continue
    const table = line.match(/^\s*(\[\[?)([^\]]+)(\]\]?)\s*(?:#.*)?$/)
    if (table) {
      const path = table[2].split(".").map((part) => String(scalar(part)))
      if (table[1] === "[[") {
        const key = JSON.stringify(path)
        const position = (arrays.get(key) ?? -1) + 1
        arrays.set(key, position)
        path.push(String(position))
      }
      stack.splice(1, stack.length, { indent: -0.5, path })
      continue
    }
    const indent = line.match(/^ */)![0].length
    const list = line.slice(indent).startsWith("- ")
    while (
      stack.length > 1 &&
      (stack.at(-1)!.indent > indent || (stack.at(-1)!.indent === indent && (!list || stack.at(-1)!.sequence)))
    )
      stack.pop()
    const parent = [...stack.at(-1)!.path]
    if (list) {
      const key = JSON.stringify(parent)
      const position = (arrays.get(key) ?? -1) + 1
      arrays.set(key, position)
      parent.push(String(position))
      stack.push({ indent, path: parent, sequence: true })
    }
    const body = line.slice(indent + (list ? 2 : 0))
    const entry = body.match(/^([^:=]+?)(?::(?:\s+|$)|\s*=\s*)(.*)$/)
    if (!entry && !list) throw new Error("Invalid protected document")
    const path = entry ? [...parent, String(scalar(entry[1]))] : parent
    const raw = entry ? entry[2] : body
    const anchor = raw.match(/^&([\w-]+)(?:\s+(.*))?$/)
    const source = anchor ? anchor[2] ?? "" : raw
    if (!source) {
      if (anchor) {
        const value = Object.create(null)
        const target = path.slice(0, -1).reduce<Record<string, unknown>>((node, key) => (node[key] ??= Object.create(null)) as Record<string, unknown>, root)
        target[path.at(-1)!] = value
        anchors.set(anchor[1], value)
      }
      stack.push({ indent: indent + (list ? 1 : 0), path })
      continue
    }
    let value: unknown = scalar(source, anchors)
    if (/^[|>][-+]?\s*$/.test(source)) {
      const parts: string[] = []
      while (
        index + 1 < lines.length &&
        (/^\s*$/.test(lines[index + 1]) || lines[index + 1].match(/^ */)![0].length > indent)
      )
        parts.push(lines[++index])
      const padding = parts
        .filter((part) => part.trim())
        .reduce((min, part) => Math.min(min, part.match(/^ */)![0].length), Infinity)
      value =
        parts.map((part) => part.slice(padding)).join(source[0] === ">" ? " " : "\n") +
        (source.includes("-") ? "" : "\n")
    }
    const target = path.slice(0, -1).reduce<Record<string, unknown>>((node, key) => {
      const child = (node[key] ??= Object.create(null))
      if (!child || typeof child !== "object" || Array.isArray(child)) throw new Error("Invalid protected document")
      return child as Record<string, unknown>
    }, root)
    if (anchor) anchors.set(anchor[1], value)
    if (path.at(-1) === "<<") {
      for (const mapping of Array.isArray(value) ? value : [value]) {
        if (!mapping || typeof mapping !== "object" || Array.isArray(mapping)) throw new Error("Invalid protected merge")
        for (const [key, child] of Object.entries(mapping))
          if (!Object.hasOwn(target, key)) Object.defineProperty(target, key, { value: child, enumerable: true, configurable: true, writable: true })
      }
      continue
    }
    Object.defineProperty(target, path.at(-1)!, { value, enumerable: true, configurable: true, writable: true })
  }
  return root
}
