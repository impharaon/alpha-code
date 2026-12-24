// T08: what each of the three consumers of a plugin package was shown to do, kept apart (AC-14, AC-17).
//
// The kernel and the native desktop judge one whole corpus, and differ in the cases that name it. The snapshot reader of the engine
// extension is another thing: it reads what was admitted at install and judges none of it again, so it was given a part of the corpus
// and takes in definitions both others refuse. A receipt that calls the three equal says what nobody has shown.
//
// Everything here is read again from the corpus: its digests, how many cases it has, which of them differ and which the reader got.
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { isDeepStrictEqual } from "node:util"

export const T08_FOLDER = "docs/verification/2026-12-23-t08-shared-package-parity"
const CORPUS = `${T08_FOLDER}/corpus`
/** Who judges the whole corpus, and the tests that read it to do so. */
const WHOLE: Record<string, { definitions: string; conversions: string }> = {
  "@codepuppy/kernel": {
    definitions: "packages/codepuppy-kernel/src/decoder.test.ts",
    conversions: "packages/codepuppy-kernel/src/plugin-conversion.test.ts",
  },
  "codepuppy-extensions": {
    definitions: "codepuppy-desktop/crates/codepuppy-extensions/src/tests/corpus.rs",
    conversions: "codepuppy-desktop/crates/codepuppy-extensions/src/tests/corpus.rs",
  },
}
export const READER = "ext runtime snapshot reader"
/** What the reader was given: the valid definitions there were on that day, in the order of the corpus, and six that are not valid. */
const READ = { valid: 22, malformed: 6, leftOut: 3, loaded: 3 }
const NAMED_DIFFERENCES = 10

/** One definition of the corpus. `kernel` is its answer, `native` that of the desktop where it is another one. */
export type CorpusCase = {
  name: string
  base?: string
  remove?: string[]
  change?: Record<string, unknown>
  text?: string
  kernel: "ok" | [string, string][]
  native?: string
  why?: string
}
type Definitions = { bases: Record<string, unknown>; cases: CorpusCase[]; callbackAddresses: unknown[]; catalogs: unknown[] }

export function readT08(root: string): Map<string, string> {
  const files = [
    ...["README.md", "t08-evidence.json"].map((name) => `${T08_FOLDER}/${name}`),
    ...["definitions.json", "conversions.json", "record-conversions.ts"].map((name) => `${CORPUS}/${name}`),
    ...Object.values(WHOLE).flatMap((tests) => Object.values(tests)),
  ]
  return new Map([...new Set(files)].map((file) => [file, readFileSync(join(root, file), "utf8")]))
}

export const definitionsOf = (files: Map<string, string>): Definitions => JSON.parse(files.get(`${CORPUS}/definitions.json`)!)

/** The names of the definitions the reader was given, by what they are. */
export function readerCases(definitions: Definitions, receipt: any) {
  const valid = definitions.cases.filter((one) => one.kernel === "ok").slice(0, READ.valid)
  const { leftOutAsPackageInvalid = [], loaded = [] } = receipt.engineReader?.formerlyAdmittedMalformed ?? {}
  return { valid: valid.map((one) => one.name), leftOut: leftOutAsPackageInvalid as string[], loaded: loaded as string[] }
}

/** The definition a case stands for: its base with what it takes away and changes, or a text of its own. */
export function definitionOf(definitions: Definitions, one: CorpusCase): any {
  if (one.text !== undefined) return JSON.parse(one.text)
  const value = structuredClone(definitions.bases[one.base!]) as any
  const locate = (pointer: string): [any, string] => {
    const path = pointer.split("/").slice(1).map((part) => part.replaceAll("~1", "/").replaceAll("~0", "~"))
    return [path.slice(0, -1).reduce((part, key) => part[key], value), path.at(-1)!]
  }
  for (const pointer of one.remove ?? []) {
    const [parent, key] = locate(pointer)
    delete parent[key]
  }
  for (const [pointer, next] of Object.entries(one.change ?? {})) {
    const [parent, key] = locate(pointer)
    parent[key] = next
  }
  return value
}

/** A sentence that calls all three the same. One that says they are not, or that they cannot be, does not. */
const ALL_EQUAL =
  /(三(?:个)?(?:端|方|边|消费者|者)|\b(?:all )?three (?:ends|sides|consumers|readers)|\ball (?:of the )?three)[^。；;.\n]*?(一致|相同|相等|等价|全等|\bequal|\bidentical|\bsame\b|\bequivalent|\bagree|\bmatch)/i
const DENIED = /不|没有|未|并非|\bnot\b|\bno\b|\bnever\b|\bdiffer/i
const callsAllEqual = (text: string) =>
  text.split(/[。；;\n]|\.\s/).filter((sentence) => ALL_EQUAL.test(sentence) && !DENIED.test(sentence))

export function collectT08Violations(files: Map<string, string>): string[] {
  const problems: string[] = []
  const expect = (holds: unknown, problem: string) => void (holds || problems.push(`T08 ${problem}`))
  const page = files.get(`${T08_FOLDER}/README.md`)!
  const receipt = JSON.parse(files.get(`${T08_FOLDER}/t08-evidence.json`)!)
  const definitions = definitionsOf(files)
  const conversions = JSON.parse(files.get(`${CORPUS}/conversions.json`)!)

  // The receipt is of these very files, and counts what is in them.
  for (const name of ["definitions.json", "conversions.json", "record-conversions.ts"]) {
    const digest = createHash("sha256").update(files.get(`${CORPUS}/${name}`)!).digest("hex")
    expect(receipt.corpus?.[name] === digest, `the receipt is of another ${name}: ${receipt.corpus?.[name]}, and it is ${digest}`)
  }
  const accepted = definitions.cases.filter((one) => one.kernel === "ok")
  const counts = {
    definitions: definitions.cases.length,
    acceptedByKernel: accepted.length,
    refusedByKernel: definitions.cases.length - accepted.length,
    catalogs: definitions.catalogs.length,
    conversions: conversions.cases.length,
    staging: conversions.staging.length,
    callbackAddresses: definitions.callbackAddresses.length,
  }
  expect(isDeepStrictEqual(receipt.counts, counts), `the receipt counts ${JSON.stringify(receipt.counts)}, and the corpus has ${JSON.stringify(counts)}`)

  // The kernel and the desktop: the whole corpus, each by tests that read it, and every difference by its name.
  const consumers: Record<string, string> = receipt.consumers ?? {}
  expect(isDeepStrictEqual(Object.keys(consumers).toSorted(), [...Object.keys(WHOLE), READER].toSorted()), `the receipt speaks of ${Object.keys(consumers).join(", ")}`)
  for (const [consumer, tests] of Object.entries(WHOLE)) {
    expect(/^the whole corpus\b/.test(consumers[consumer] ?? ""), `${consumer} was held to the whole corpus, and the receipt says: ${consumers[consumer]}`)
    for (const [part, test] of Object.entries(tests))
      expect(files.get(test)!.includes(`${CORPUS}/${part}.json`), `${test} does not read ${part}.json, which ${consumer} is said to have been held to`)
  }
  const { undeclaredDifferences, declaredDifferences = [] } = receipt.after ?? {}
  const differences = definitions.cases.filter((one) => one.native !== undefined)
  expect(undeclaredDifferences === 0, `${undeclaredDifferences} differences of the desktop have no name`)
  expect(differences.length === NAMED_DIFFERENCES, `the corpus names ${differences.length} differences of the desktop, and ${NAMED_DIFFERENCES} are known`)
  for (const one of differences) {
    const said = declaredDifferences.filter((other: { case: string }) => other.case === one.name)
    const expected = { kernel: one.kernel === "ok" ? "accepts" : "refuses", desktop: one.native }
    expect(said.length === 1 && said[0].why?.trim() && isDeepStrictEqual({ kernel: said[0].kernel, desktop: said[0].desktop }, expected),
      `the receipt does not say of "${one.name}" that the kernel ${expected.kernel} it and the desktop ${expected.desktop}`)
    expect(one.why?.trim(), `the corpus gives no reason for "${one.name}"`)
  }
  for (const { case: name } of declaredDifferences) expect(differences.some((one) => one.name === name), `the receipt names the difference "${name}", which the corpus does not have`)

  // The reader: its own part, and what became of it.
  const reader = receipt.engineReader ?? {}
  const { valid, leftOut, loaded } = readerCases(definitions, receipt)
  expect(consumers[READER] === "see engineReader.scope", `the ${READER} was given ${READ.valid} valid and ${READ.malformed} malformed definitions, and the receipt says: ${consumers[READER]}`)
  expect(reader.acceptedDefinitionsLoaded === READ.valid && valid.length === READ.valid, `the ${READER} read ${READ.valid} valid definitions, and the receipt says ${reader.acceptedDefinitionsLoaded}`)
  expect(leftOut.length === READ.leftOut && loaded.length === READ.loaded, `the ${READER} skipped ${READ.leftOut} malformed definitions and read ${READ.loaded}, and the receipt says ${leftOut.length} and ${loaded.length}`)
  const malformed = [...leftOut, ...loaded]
  expect(isDeepStrictEqual(malformed.toSorted(), (receipt.before?.malformedDefinitionsAdmitted ?? []).toSorted()), "the malformed definitions of the reader are not those the desktop used to admit")
  for (const name of malformed) expect(definitions.cases.some((one) => one.name === name && one.kernel !== "ok"), `"${name}" is no definition the kernel refuses`)
  for (const [what, words] of Object.entries({ "how much it was given": /first 22 accepted definitions and the 6 malformed/, "what it was not given": /not the definitions added later, and no catalog, conversion or staged file/ }))
    expect(words.test(reader.scope ?? ""), `the scope of the ${READER} does not say ${what}: ${reader.scope}`)

  // The page says the same, row by row, and neither calls the three equal.
  const row = (name: string) => page.split("\n").find((line) => line.startsWith("|") && line.split("|")[1]!.includes(name)) ?? ""
  const numbers: [string, string[]][] = [
    ["`@codepuppy/kernel`", ["整份语料", `${counts.definitions} 份定义`, `${counts.catalogs} 份目录`, `${counts.callbackAddresses} 个登录回调地址`, `${counts.conversions} 个转换`]],
    ["`codepuppy-extensions`", ["同一份语料"]],
    ["`ext`", [`${READ.valid} 份有效定义`, `${READ.malformed} 份曾被桌面装上的畸形定义`, `跳过 ${READ.leftOut} 份，读入 ${READ.loaded} 份`, "后来增加的定义、目录、转换和暂存"]],
  ]
  for (const [name, words] of numbers) for (const word of words) expect(row(name).includes(word), `the row of ${name} in ${T08_FOLDER}/README.md does not say ${word}`)
  expect(!/整份语料|同一份语料/.test(row("`ext`")), `the row of \`ext\` in ${T08_FOLDER}/README.md claims the whole corpus`)
  for (const [name, text] of [["README.md", page], ["t08-evidence.json", files.get(`${T08_FOLDER}/t08-evidence.json`)!]] as const)
    for (const sentence of callsAllEqual(text)) expect(false, `${name} calls the three consumers equal, which was shown of two: ${sentence.trim()}`)
  return problems
}

export function checkT08(files: Map<string, string> = readT08(resolve(import.meta.dirname, "../.."))) {
  const problems = collectT08Violations(files)
  if (problems.length > 0) throw new Error(`${problems.length} claim(s) of T08 do not hold:\n` + problems.map((problem) => `  ${problem}`).join("\n"))
  const { counts } = JSON.parse(files.get(`${T08_FOLDER}/t08-evidence.json`)!)
  return { definitions: counts.definitions as number, differences: NAMED_DIFFERENCES, reader: READ }
}
