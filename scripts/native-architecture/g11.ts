// G11 (ADR-062#governance): a decision cited by the native sources, their gates and scripts or a current record of the native
// upgrade must be in force for the native scope. A record is found by whose it is and never by its date. scripts/adr.py applies the
// same reading to the rule documents and owns the registry; g11-checkout.cases.ts runs both over every clause of the registry,
// so the two cannot drift apart.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { fieldOf, isNative, isReplaced, RECORDS } from "./records"
import before from "./records-before-native.json"

type Decision = {
  status: string
  active_clauses: Record<string, { scope: string; rule: string }>
  retired_clauses: Record<string, string>
}
export type DecisionRegistry = { scopes: string[]; external: Record<string, string>; decisions: Record<string, Decision> }
/** One cited decision. `broken` says why the text around it cannot be read as citations at all. */
type Citation = { owner?: string; ref: string; broken?: string }

const REGISTRY = "docs/decisions/adr-registry.json"
const INDEX = "docs/decisions/DECISIONS.md"
/** What belongs to the native desktop: its workspace, its gates and its scripts. Each text file there is read, of any kind. */
const SOURCE = /^codepuppy-desktop\/|^scripts\/(?:native-[^/]+\/|[^/]*native[^/]*$)/
/** Not read: G11's own cases, which cite what is not in force to see it refused, samples of others, which `samples.ts` holds to their bytes, and the published catalog, which its signatures hold to them. */
const NOT_OURS_TO_CITE = /^scripts\/native-architecture\/g11(?:-checkout)?\.cases\.ts$|^codepuppy-desktop\/(?:tests\/samples\/|apps\/desktop\/assets\/catalog\.json$)/
/** What only a record of the native desktop speaks of: its sources, its scripts and its specification. */
const NATIVE_MATERIAL = /\bcodepuppy-desktop\b|\bCodePuppyNative\b|\bscripts\/native-|\bcodepuppy-native-(?:architecture|integration|upgrade)\b/
/** The files that need not say whose they are. The list was closed when the native desktop began: one more is another list. */
const CLOSED = { files: 652, sha256: "e4ea0806411ca5b1b2b0831f33e1b1aaced97b0da13b07730da2aa7c5cac241a" }

const CLAUSE = "[a-z][a-z0-9-]*"
const CITATION = new RegExp(`(?:(?<owner>${CLAUSE}):)?ADR-(?<number>[0-9]+)(?<clause>#${CLAUSE})?`, "gi")
/** A further number after a citation: a list (`、`, `/`, `,`) or the end of a range (`～`, `-`). */
const TAIL = /\s*([～~–—、/,，-])\s*([0-9]{3,})(?![0-9])/y
const RANGE = "～~–—-"
/** A link whose label and target name the same decision is one citation. */
const CLAUSE_LINK = new RegExp(
  String.raw`\[(ADR-([0-9]+)#${CLAUSE})\]\((?:[./a-z0-9_-]+/)?ADR-\2-[a-z0-9-]+\.md(?:#[^()\s]+)?\)`, "g")

export function readDecisionRegistry(root: string): DecisionRegistry {
  const read = (file: string) => JSON.parse(readFileSync(join(root, file), "utf8"))
  const { external, decisions } = read(REGISTRY)
  return { external, decisions, scopes: read(REGISTRY.replace(/\.json$/, ".schema.json")).$defs.scope.enum }
}

/** The text files G11 may have to read, tracked or new, by repository path. A picture or a document in bytes cites nothing. */
function textsOf(root: string) {
  const listed = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "codepuppy-desktop", "scripts", RECORDS],
    { cwd: root, encoding: "utf8", maxBuffer: 1 << 26 })
  const files = new Map<string, string>()
  for (const file of new Set(listed.split("\0"))) {
    if (!file || !existsSync(join(root, file))) continue
    const text = readFileSync(join(root, file), "utf8")
    if (!text.includes("\0")) files.set(file, text)
  }
  return files
}

/**
 * Whether the record `name` states what is true of the native desktop now, or `undefined` when it does not say whose it is. It says so
 * by `scope:` in the front matter of its Markdown file or README.md, in the scopes of the registry. What it speaks of is no such mark:
 * it only shows that one of another scope is of the native desktop as well. One that another record replaced keeps the citations of
 * its day, and is no authority for anything after it.
 */
function isCurrentNative(name: string, files: Map<string, string>, scopes: string[], isOlder: boolean) {
  const page = files.get(`${RECORDS}/${name}/README.md`) ?? files.get(`${RECORDS}/${name}`) ?? ""
  if (!isOlder && !scopes.includes(fieldOf(page, "scope"))) return undefined
  return (isNative(page) || speaksOfNative(files)) && !isReplaced(page)
}
const speaksOfNative = (files: Map<string, string>) => [...files.values()].some(text => NATIVE_MATERIAL.test(text))

/** The ones of `texts` that G11 reads. Throws the name of every record that does not say whose it is, and when `before` was reopened. */
export function g11FilesOf(texts: Map<string, string>, { scopes }: Pick<DecisionRegistry, "scopes">, listed = before.files) {
  const digest = createHash("sha256").update(listed.join("\n")).digest("hex")
  assert(listed.length === CLOSED.files && digest === CLOSED.sha256,
    `G11 records-before-native.json was closed with ${CLOSED.files} files and is another list now, of ${listed.length}: a file of today says itself whose it is`)
  const files = new Map([...texts].filter(([file]) => SOURCE.test(file) && !NOT_OURS_TO_CITE.test(file)))
  // The README.md of a record speaks for all of it. Where there is none, or one from before the native desktop, every file is its own.
  const older = new Set(listed)
  const written = [...texts].filter(([path]) => path.startsWith(`${RECORDS}/`))
  const records = Map.groupBy(written, ([path]) => {
    const file = path.slice(RECORDS.length + 1)
    const place = file.split("/")[0]!
    const spokenFor = texts.has(`${RECORDS}/${place}/README.md`) && !older.has(`${place}/README.md`) && !older.has(file)
    return spokenFor ? place : file
  })
  const unowned: string[] = []
  for (const [name, texts] of records) {
    const record = new Map(texts)
    const current = isCurrentNative(name, record, scopes, older.has(name))
    if (current === undefined) {
      unowned.push(speaksOfNative(record)
        ? `${RECORDS}/${name} is of the native desktop and does not say so: write \`scope: native\` in its front matter, or keep it in a record that does`
        : `${RECORDS}/${name} does not say whose it is: write \`scope: native\`, or one of ${scopes.join(", ")}, in its front matter, or keep it in a record that does`)
    }
    if (current) for (const [file, text] of record) files.set(file, text)
  }
  assert(unowned.length === 0, "G11 cannot tell which record to read:\n" + unowned.map(problem => "  " + problem).join("\n"))
  return files
}

/** The files of the checkout `root` that G11 reads, keyed by repository path. */
export const readG11Files = (root: string, registry: Pick<DecisionRegistry, "scopes">) => g11FilesOf(textsOf(root), registry)

function* citations(source: string): Generator<Citation> {
  const line = source.replace(CLAUSE_LINK, "$1")
  for (const match of line.matchAll(CITATION)) {
    const { owner, number, clause = "" } = match.groups as { owner?: string; number: string; clause?: string }
    yield { owner, ref: "ADR-" + number + clause }
    let previous = Number(number)
    TAIL.lastIndex = match.index + match[0].length
    for (let tail = TAIL.exec(line); tail; tail = TAIL.exec(line)) {
      const [, separator, end] = tail
      const last = Number(end)
      if (RANGE.includes(separator)) {
        if (last <= previous || last > previous + 1000) {
          yield { owner, ref: "ADR-" + end, broken: "invalid ADR range ending in " + end }
          return
        }
        for (let n = previous + 1; n < last; n++) yield { owner, ref: "ADR-" + String(n).padStart(3, "0") }
      }
      yield { owner, ref: "ADR-" + end }
      previous = last
    }
  }
}

/** Why `citation` binds nothing in `scope`, or `undefined` when it names a clause in force. */
function refusal(registry: DecisionRegistry, { owner, ref, broken }: Citation, scope: string) {
  if (broken) return broken
  const scoped = owner !== undefined && registry.scopes.includes(owner)
  if (owner && !scoped && owner !== "alpha-code") {
    return Object.hasOwn(registry.external, owner + ":" + ref) ? undefined : `unverified external reference ${owner}:${ref}`
  }
  const wanted = scoped ? owner : scope
  const [ident, clause] = ref.split("#")
  if (!Object.hasOwn(registry.decisions, ident)) return ref + ": unknown decision"
  const { status, active_clauses: active, retired_clauses: retired } = registry.decisions[ident]
  if (!clause && status !== "accepted") return `${ref}: ${status}, use an active clause or check ${INDEX}`
  if (clause && Object.hasOwn(retired, clause)) return `${ref}: retired, check ${retired[clause]}`
  const live = Object.entries(active).some(([key, item]) =>
    (!clause || key === clause) && (item.scope === "shared" || item.scope === wanted))
  return live ? undefined : `${ref}: no active clause for ${wanted}`
}

export function collectG11Violations(files: Map<string, string>, registry: DecisionRegistry, scope = "native") {
  const violations: string[] = []
  let cited = 0
  for (const [file, text] of files) {
    for (const [index, line] of text.split(/\r\n|[\n\r\v\f\x1c-\x1e\x85\u2028\u2029]/).entries()) {
      for (const citation of citations(line)) {
        cited++
        const problem = refusal(registry, citation, scope)
        if (problem) violations.push(`${file}:${index + 1}: ${problem}`)
      }
    }
  }
  return { cited, violations }
}

export function checkG11Native(files: Map<string, string>, registry: DecisionRegistry) {
  const { cited, violations } = collectG11Violations(files, registry)
  assert(violations.length === 0,
    `G11 ${violations.length} citation(s) of decisions not in force for native:\n` + violations.map(item => "  " + item).join("\n"))
  return { files: files.size, cited }
}
