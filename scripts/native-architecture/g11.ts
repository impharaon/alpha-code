// G11 (ADR-062#governance): a decision cited by the native sources, this gate or the native probe evidence must be in
// force for the native scope. scripts/adr.py applies the same reading to the rule documents and owns the registry;
// native-architecture.fast.test.ts runs both over every clause of the registry, so the two cannot drift apart.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join } from "node:path"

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
/** Git pathspecs of everything that states native architecture. */
const INPUTS = [
  ":(glob)codepuppy-desktop/**/*.rs",
  ":(glob)codepuppy-desktop/**/*.toml",
  ":(glob)codepuppy-desktop/**/*.md",
  "scripts/native-architecture",
  // Every verification record of the native upgrade: the documents and the machine-readable evidence beside them.
  ":(glob)docs/verification/2026-12-22-*/**",
]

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

/** The files G11 reads, tracked or new, keyed by repository path. */
export function readG11Files(root: string) {
  const listed = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...INPUTS],
    { cwd: root, encoding: "utf8" })
  const paths = listed.split("\0").filter(file => file && existsSync(join(root, file)))
  return new Map(paths.map(file => [file, readFileSync(join(root, file), "utf8")]))
}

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
