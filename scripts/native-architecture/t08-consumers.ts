// T08: what each of the three consumers of a plugin package was shown to do, kept apart (AC-14, AC-17).
//
// The kernel and the native desktop judge one whole corpus, and differ in the cases that name it. The snapshot reader of the engine
// extension is another thing: it reads what was admitted at install and judges none of it again, so it was given a part of the corpus
// and takes in definitions both others refuse. Nobody has shown the three to be equal.
//
// The conclusion is data: `consumers` of the receipt, which is worked out here from the corpus and compared, and the part of the page
// that is written from it. What else the page and the receipt say is prose that nothing here can judge, so it is held as it was read.
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { receiptOf } from "./records"

export const T08_FOLDER = dirname(receiptOf("t08-evidence.json"))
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
/** How many of the valid definitions the reader was given: those there were on that day, in the order of the corpus. */
const VALID = 22
/** The six malformed definitions the desktop used to admit, each by its name and its content, and whether the reader skips it. */
const MALFORMED: Record<string, { sha256: string; skipped: boolean }> = {
  "an unknown field of a file": { sha256: "6b8dcc2d99940c61a3bebf7ef3073b5e74c40c95ef60fe3e7690e914ae52a675", skipped: false },
  "a session grant written into the definition": { sha256: "6d32a966348526d7d8138eb707e6e38aab0702ee3ebec33948dc03e6398848c8", skipped: false },
  "implicit invocation as text": { sha256: "fb2660ded21ce4728f9e1e84c4ef3c08aea307d8fc10a773c2bccb4ed54c3058", skipped: true },
  "a skill without its instruction": { sha256: "b74d6f0588e6bd085d641336cb04c3c7e8d1e31786c50ccf15f6dc4947507261", skipped: true },
  "an engine plugin file that is not in the package": { sha256: "6ba1d575982f6d6d45f4772b88e60a30b82afd4a0a70aa2aacae17f869d8baba", skipped: false },
  "an engine plugin on a floating npm version": { sha256: "02beab025bceeb6987351567d0a6319c7e6ff69622a7d7e4321b625b0cc1ef15", skipped: true },
}
const named = (skipped: boolean) => Object.keys(MALFORMED).filter((name) => MALFORMED[name]!.skipped === skipped)
const NAMED_DIFFERENCES = 10
/** What the page says outside its conclusion, and the receipt beside what is compared here, as it was last read. A new text is read again. */
const READ_AS = {
  "README.md": "37cabc626ed746d0e1ff5a376e9015797bc2f9e75709c6ad3aab25662d66e781",
  "t08-evidence.json": "26390008b9ad1e87015c19bf20285ad1f2b1a650526e9e426bf6312f5edac4d0",
}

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

/** The names of the definitions the reader was given, by what they are and what became of them. */
export const readerCases = (definitions: Definitions) => ({
  valid: definitions.cases.filter((one) => one.kernel === "ok").slice(0, VALID).map((one) => one.name),
  leftOut: named(true),
  loaded: named(false),
})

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

const sha256 = (text: string) => createHash("sha256").update(text).digest("hex")

/** What each consumer was given and did, from the corpus. The receipt says exactly this. */
const consumersOf = (counts: Record<string, number>) => {
  const { definitions, catalogs, callbackAddresses, conversions, staging } = counts
  const whole = { given: "the whole corpus", definitions, catalogs, callbackAddresses, conversions, staging }
  return {
    "@codepuppy/kernel": { ...whole, role: "the rules themselves" },
    "codepuppy-extensions": {
      ...whole,
      namedDifferences: NAMED_DIFFERENCES,
      role: "a decoder of its own: cross-verified, not compiled from one source and not a Wasm artifact. It converts nothing and checks what the converter recorded",
    },
    [READER]: {
      given: "a part of the definitions",
      valid: VALID,
      malformed: Object.keys(MALFORMED).length,
      skipped: named(true).length,
      loaded: VALID + named(false).length,
      role: "it relies on the ledger checked at install and judges nothing again",
    },
  }
}
type Consumers = ReturnType<typeof consumersOf>

const [BEGIN, END] = ["<!-- 结论开始：由 t08-evidence.json 的 consumers 生成，t08-consumers.ts 逐字核对 -->", "<!-- 结论结束 -->"]
/** The conclusion of the page. */
export function conclusionOf(consumers: Consumers) {
  const { "@codepuppy/kernel": kernel, "codepuppy-extensions": desktop, [READER]: reader } = consumers as Consumers & Record<string, any>
  return [
    BEGIN,
    `**对语料里的每一例，\`@codepuppy/kernel\` 与 Rust 桌面的 \`codepuppy-extensions\` 给出同一个摘要、同一个准入结果和同一组拒绝原因，${desktop.namedDifferences} 处具名差异除外。** 这是这两者在语料范围内的等价。引擎 \`ext\` 的快照读取器只核对了其中 ${reader.valid + reader.malformed} 份定义，与前两者不等价。`,
    "",
    "| 消费者 | 跑过什么 | 没跑什么 |",
    "| --- | --- | --- |",
    `| \`@codepuppy/kernel\` | 整份语料：${kernel.definitions} 份定义、${kernel.catalogs} 份目录、${kernel.callbackAddresses} 个登录回调地址、${kernel.conversions} 个转换、${kernel.staging} 个暂存后被改动的情形 | — |`,
    "| Rust 桌面 `codepuppy-extensions` | 同一份语料，由另一套原生代码判断 | 不转换，只核对转换器记录下来的结果 |",
    `| 引擎 \`ext\` 的快照读取器 | 最初的 ${reader.valid} 份有效定义（全部读入）和 ${reader.malformed} 份曾被桌面装上的畸形定义（跳过 ${reader.skipped} 份，读入 ${reader.malformed - reader.skipped} 份） | 后来增加的定义、目录、转换和暂存。它信任安装时账本里的校验结果，自己不重做这些检查，所以会读入那 ${reader.malformed - reader.skipped} 份畸形定义 |`,
    END,
  ].join("\n")
}

export function collectT08Violations(files: Map<string, string>): string[] {
  const problems: string[] = []
  const expect = (holds: unknown, problem: string) => void (holds || problems.push(`T08 ${problem}`))
  const page = files.get(`${T08_FOLDER}/README.md`)!
  const receipt = JSON.parse(files.get(`${T08_FOLDER}/t08-evidence.json`)!)
  const definitions = definitionsOf(files)
  const conversions = JSON.parse(files.get(`${CORPUS}/conversions.json`)!)

  // The receipt is of these very files, and counts what is in them.
  for (const name of ["definitions.json", "conversions.json", "record-conversions.ts"]) {
    const digest = sha256(files.get(`${CORPUS}/${name}`)!)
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

  // What each consumer was given and did, one by one, and the conclusion of the page from it.
  const consumers = consumersOf(counts)
  for (const name of new Set([...Object.keys(consumers), ...Object.keys(receipt.consumers ?? {})])) {
    const [said, shown] = [receipt.consumers?.[name], (consumers as Record<string, unknown>)[name]]
    expect(isDeepStrictEqual(said, shown), `the receipt says of ${name} ${JSON.stringify(said)}, and shown is ${JSON.stringify(shown)}`)
  }
  const conclusion = conclusionOf(consumers)
  const parts = page.split(conclusion)
  expect(parts.length === 2, `${T08_FOLDER}/README.md does not hold the conclusion that follows from the receipt:\n${conclusion}`)
  const { consumers: _, corpus: __, counts: ___, ...rest } = receipt
  for (const [name, digest] of Object.entries({ "README.md": sha256(parts.join("")), "t08-evidence.json": sha256(JSON.stringify(rest)) }))
    expect(digest === READ_AS[name as keyof typeof READ_AS],
      `${name} says something new outside its conclusion, which nothing here can judge. Once it is read and claims no more of a consumer than the receipt, note ${digest} in READ_AS`)

  // The kernel and the desktop: each by tests that read the whole corpus, and every difference by its name.
  for (const [consumer, tests] of Object.entries(WHOLE))
    for (const [part, test] of Object.entries(tests))
      expect(files.get(test)!.includes(`${CORPUS}/${part}.json`), `${test} does not read ${part}.json, which ${consumer} is said to have been held to`)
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

  // The reader: its own part, and what became of it. Which definitions those are is said here and not by the receipt.
  const { acceptedDefinitionsLoaded, formerlyAdmittedMalformed: malformed = {} } = receipt.engineReader ?? {}
  const { valid, leftOut, loaded } = readerCases(definitions)
  expect(acceptedDefinitionsLoaded === VALID && valid.length === VALID, `the ${READER} read ${VALID} valid definitions, and the receipt says ${acceptedDefinitionsLoaded}`)
  for (const [what, said, wanted] of [
    ["the desktop used to admit", receipt.before?.malformedDefinitionsAdmitted, [...leftOut, ...loaded]],
    [`the ${READER} skips`, malformed.leftOutAsPackageInvalid, leftOut],
    [`the ${READER} reads`, malformed.loaded, loaded],
  ] as [string, string[] | undefined, string[]][]) {
    const names = said ?? []
    for (const name of wanted) expect(names.includes(name), `the receipt does not name "${name}" among the malformed definitions ${what}`)
    for (const name of new Set(names)) {
      const times = names.filter((other) => other === name).length
      expect(times === 1, `the receipt names "${name}" ${times} times among the malformed definitions ${what}`)
      expect(wanted.includes(name), `the receipt names "${name}" among the malformed definitions ${what}, and it is none of them`)
    }
  }
  const contents = new Map<string, string>()
  for (const name of [...valid, ...leftOut, ...loaded]) {
    const found = definitions.cases.filter((one) => one.name === name)
    if (found.length !== 1) {
      expect(false, `the corpus has ${found.length} definitions named "${name}"`)
      continue
    }
    const digest = sha256(JSON.stringify(definitionOf(definitions, found[0]!)))
    expect(!contents.has(digest), `"${name}" is the same definition as "${contents.get(digest)}"`)
    contents.set(digest, name)
    const fixed = MALFORMED[name]
    if (fixed) expect(digest === fixed.sha256 && found[0]!.kernel !== "ok", `"${name}" is not the malformed definition the ${READER} was given`)
  }
  return problems
}

export function checkT08(files: Map<string, string> = readT08(resolve(import.meta.dirname, "../.."))) {
  const problems = collectT08Violations(files)
  if (problems.length > 0) throw new Error(`${problems.length} claim(s) of T08 do not hold:\n` + problems.map((problem) => `  ${problem}`).join("\n"))
  const { counts } = JSON.parse(files.get(`${T08_FOLDER}/t08-evidence.json`)!)
  return {
    definitions: counts.definitions as number,
    differences: NAMED_DIFFERENCES,
    reader: { valid: VALID, malformed: Object.keys(MALFORMED).length, leftOut: named(true).length, loaded: named(false).length },
  }
}
