// Whether the Rust half of G3 proves anything: each section of the golden vectors is run by a test that every build
// compiles and runs, and that compares what the vectors say with what the desktop's own code makes of them. A test that
// is skipped, that only touches the section, or that compares it with a stand-in counts for nothing.
import { attributesOf, readModuleTests } from "./gate-tests"
import { lexRust } from "./rules"
import { type Expr, readValue } from "./rust-expr"
import { fileReferences, lineOf, parseItems } from "./rust-items"
import { below, type Func, functionsOf, type Use, usesOf } from "./rust-walk"

/** One side of an `assert_eq!` reaches all of `stated` and nothing of `made`, the other all of `made`. A string is in
 *  quotes, a method or member behind a dot, and an imported name under its full path. */
type Proof = { section: string; stated: string[]; made: string[] }
const RULES = "codepuppy_permissions::rules::CapabilityRulesDocument::decode"
const PROOFS: Proof[] = [
  { section: "documents", stated: ['"accepted"'], made: [RULES, "codepuppy_models::decode_byok_catalog_v2", "codepuppy_models::decode_model_catalog_v4", "codepuppy_cloud::JobStatus::decode"] },
  // The declared shape refuses the same, and what the desktop writes again is the document it read.
  { section: "documents", stated: ['"accepted"'], made: ["serde_json::from_value"] },
  { section: "documents", stated: ["document_of"], made: [RULES, ".encode"] },
  { section: "frames", stated: ['"outcome"'], made: ["codepuppy_contracts::pipe_frame::PipeFrame::decode_prefix", ".accept"] },
  { section: "revisions", stated: ['"taken"'], made: [".accept_ack"] },
  { section: "byokRetention", stated: ['"selection"', '"send"'], made: ["codepuppy_models::check_selected_model", "codepuppy_models::preflight_block_reason"] },
  { section: "ambiguousSend", stated: ['"result"'], made: ["codepuppy_session::send_prepared"] },
  { section: "ambiguousSend", stated: ['"probed"'], made: [".probed"] },
]
/** What keeps a test from running, or from failing. */
const FORBIDDEN = new Set(["ignore", "cfg", "cfg_attr", "should_panic"])

/** A function being called: its parameters stand for what this call hands in. */
type Call = { one: Func; args: Array<{ expr: Expr; by: Call }> }
type Pair = { sides: [Expr, Expr]; by: Call }

export function collectProofViolations(files: Map<string, string>, target: { name: string; file: string }, module: { name: string; file: string }) {
  const problems: Array<{ location: string; message: string }> = []
  const raw = files.get(module.file) ?? ""
  const tokens = lexRust(raw, module.file)
  for (const { from, words } of attributesOf(tokens)) {
    const word = words.find(word => FORBIDDEN.has(word))
    if (word) problems.push({ location: module.file + ":" + lineOf(raw, tokens[from]!.offset), message: `a vector test may not be #[${word}]` })
  }

  const functions = functionsOf({ path: [], file: module.file, tokens, items: parseItems(tokens, module.file), children: new Map(), childDir: "" })
  for (const one of functions) for (const expr of one.body ? below(one.body) : []) if (expr.kind === "opaque" && expr.text === "assert_eq!") expr.parts = operands(expr)
  /** What stands between the brackets of an `assert_eq!`, which the reader leaves unread. */
  function operands(expr: Expr) {
    const open = tokens.findIndex(tok => tok.offset === expr.offset) + 2
    let end = open
    for (let depth = 0; end < tokens.length; end += 1) {
      if (tokens[end]!.kind !== "punct") continue
      if (tokens[end]!.value === "(") depth += 1
      if (tokens[end]!.value === ")" && (depth -= 1) === 0) break
    }
    const read = readValue(tokens, open, end + 1)
    return read.kind === "tuple" ? read.items : [read]
  }
  const helpers = new Map(functions.filter(one => !one.owner).map(one => [one.name, one]))
  const uses = new Map<Func, Map<Expr, Use>>()
  const useOf = (one: Func, expr: Expr) => {
    if (!uses.has(one)) uses.set(one, usesOf(one))
    return uses.get(one)!.get(expr)
  }
  const imported = new Map(fileReferences(module.file, tokens).map(ref => [ref.offset, ref.chain]))
  /** The path as its `use` completes it. A reference ends at type arguments, `Vec::<String>`, and the path goes on. */
  const fullPath = ({ offset, segments }: Expr & { kind: "path" }) => {
    const chain = imported.get(offset) ?? segments
    const read = segments.lastIndexOf(chain.at(-1)!)
    return [...chain, ...(read < 0 ? [] : segments.slice(read + 1))].join("::")
  }

  /** What `expr` comes from: through locals, parameters and the functions of the file, with the comparisons on the way. */
  const reach = (expr: Expr, by: Call) => {
    const words = new Set<string>()
    const pairs: Pair[] = []
    const visit = (from: Expr, by: Call, open: Expr[]) => {
      if (open.includes(from)) return
      const within = [...open, from]
      const calls = new Map<Expr, Expr[]>()
      for (const part of below(from)) {
        if (part.kind === "text") words.add(JSON.stringify(part.value))
        if (part.kind === "method" || part.kind === "field") words.add("." + part.name)
        if (part.kind === "call") calls.set(part.callee, part.args)
        if (part.kind === "opaque") for (const [idx, operator] of (part.operators ?? []).entries()) if (operator === "==" || operator === "!=") pairs.push({ sides: [part.parts[idx]!, part.parts[idx + 1]!], by })
        if (part.kind !== "path") continue
        const use = useOf(by.one, part)
        const helper = part.segments.length === 1 && !use ? helpers.get(part.segments[0]!) : undefined
        words.add(helper || use ? part.segments[0]! : fullPath(part))
        if (helper?.body) visit(helper.body, { one: helper, args: (calls.get(part) ?? []).map(expr => ({ expr, by })) }, within)
        const handed = use?.binding.param === undefined ? undefined : by.args[use.binding.param]
        if (handed) visit(handed.expr, handed.by, within)
        for (const value of [use?.binding.value, ...(use?.writes ?? []).map(write => write.value)]) if (value) visit(value, by, within)
      }
    }
    visit(expr, by, [])
    return { words, pairs }
  }
  const proves = ({ stated, made }: Proof, { sides, by }: Pair) => {
    const [left, right] = sides.map(side => reach(side, by).words) as [Set<string>, Set<string>]
    return ([[left, right], [right, left]] as const).some(([says, does]) =>
      stated.every(word => says.has(word)) && !made.some(word => says.has(word)) && made.every(word => does.has(word)))
  }

  const running = new Set(readModuleTests(files, target.file, module.name, module.file).map(test => test.name))
  const tests = functions.filter(one => running.has(one.name) && one.body && ![...below(one.body)].some(expr => expr.kind === "return")).map(one => {
    const by: Call = { one, args: [] }
    const compared = [...below(one.body!)].flatMap((expr): Pair[] => {
      if (expr.kind !== "opaque" || expr.text !== "assert_eq!" || expr.parts.length < 2) return []
      const sides = expr.parts.slice(0, 2) as [Expr, Expr]
      // A helper lists the vectors that do not come to what they say: comparing that list with an empty one counts what
      // the helper compares.
      const [listed, expected] = sides.map(side => reach(side, by)) as [ReturnType<typeof reach>, ReturnType<typeof reach>]
      const isEmpty = [...expected.words].join() === "Vec::new"
      return [{ sides, by }, ...(isEmpty ? listed.pairs : [])]
    })
    return { sections: reach(one.body!, by).words, compared }
  })
  for (const proof of PROOFS) {
    if (tests.some(test => test.sections.has(JSON.stringify(proof.section)) && test.compared.some(pair => proves(proof, pair)))) continue
    problems.push({ location: module.file, message: `no Rust test of ${target.name} compares ${proof.stated.join(", ")} of the ${proof.section} vectors with ${proof.made.join(", ")}` })
  }
  return problems
}
