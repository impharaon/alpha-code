// What the pages of the records repeat of a run. The run itself builds both candidates and goes with `prove-candidates.ts`.
// `scripts/native-architecture/gates.fast.test.ts` runs this.
import { expect, test } from "bun:test"
import { T24_MANIFEST, citedCases } from "../native-architecture/verify-t24-parity"
import { elapsed, selectedBuilds, journeyFolder, candidatesTable, filled, numbersTables } from "./prove-candidates"
import { criteriaText, decisionsOf, decisionsText, parityText } from "./readiness"

const candidate = (build: string) => ({ build, bundleBytes: 240_937_712, desktopBytes: 49_350_528, files: 56, zipBytes: 81_555_955, dmgBytes: 81_058_528 })
const step = (step: string, seconds: number, held = true) => ({ build: "native267", step, held, seconds })

test("a page says of every step how often it held, and a failed one is among them", () => {
  const steps = [step("build", 31), step("journey-1", 44), step("journey-2", 49, false), step("journey-10", 47)]
  const other = { ...step("build", 23), build: "native267RustAi" }
  const lines = candidatesTable({ candidates: [candidate("native267"), candidate("native267RustAi")], steps: [...steps, other] }).split("\n")
  expect(lines).toContain("| 应用 | 240.9 MB，56 个文件 | 240.9 MB，56 个文件 |")
  expect(lines).toContain("| zip / dmg | 81.6 MB / 81.1 MB | 81.6 MB / 81.1 MB |")
  expect(lines).toContain("| `build` | 1/1 通过，31 秒 | 1/1 通过，23 秒 |")
  expect(lines).toContain("| `journey` | 2/3 通过，44–49 秒 | — |")
})

test("a page has the medians of the report, and none where a start has none", () => {
  const observed = { sendToModelServerObservedMs: 75.3, firstModelRequestToToolProcessObservedMs: 65.7, firstToolProcessToNextModelObservedMs: 25.8, repeatModelRequestToToolProcessObservedMs: 60.5, repeatToolProcessToNextModelObservedMs: 20 }
  const cell = { population: { plugins: 100, connectors: 30, providers: 20 }, start: "warm", runs: 3, failures: 0, timeouts: 0, invariantsAllZero: true, loopbackObservedP50Ms: observed }
  const [milestones, seen] = numbersTables([{ ...cell, p50Ms: { coldFrame: "notApplicable", warmFrame: 15.2, interactive: 17.6, admission: 68, permissionContext: 0.1 } }])
  expect(milestones!.split("\n").at(-1)).toBe("| 100 + 30 连接器 + 20 供应商 | 热 | — | 15.2 | 17.6 | 68 | 0.1 |")
  const [now] = numbersTables([{ ...cell, p50Ms: { coldFrame: "notApplicable", warmFrame: 15.2, interactive: 17.6, admission: 68, permissionContext: "notOccurred" } }])
  expect(now!.split("\n").at(-1)).toBe("| 100 + 30 连接器 + 20 供应商 | 热 | — | 15.2 | 17.6 | 68 | — |")
  expect(seen!.split("\n").at(-1)).toBe("| 100 + 30 连接器 + 20 供应商 | 热 | 75.3 | 65.7 | 25.8 | 60.5 | 20 |")
})

test("a page is filled where it says so, and again without a trace of the first time", () => {
  const page = "before\n<!-- one: prove-candidates.ts --records -->\n<!-- /one -->\nafter\n"
  const once = filled(page, "one", "| a |")
  expect(once).toBe("before\n<!-- one: prove-candidates.ts --records -->\n\n| a |\n\n<!-- /one -->\nafter\n")
  expect(filled(filled(page, "one", "| older |"), "one", "| a |")).toBe(once)
  expect(() => filled(page, "two", "| a |")).toThrow("the page has no place for two")
})

test("a page has the decisions as the list and the registry have them, and what became of their proofs", () => {
  const cases = Object.fromEntries(citedCases().map((test) => [test, "ok"]))
  const decisions = decisionsOf(T24_MANIFEST, cases)
  expect(decisions.map(({ id }) => id)).toEqual(T24_MANIFEST.authorities.map(({ id }) => id))
  for (const one of decisions) for (const known of [one.decision, one.ownerCrate, one.binding, one.carriedBy, one.level]) expect(known).toBeString()
  // `toMatchObject` writes its matchers into what it is given.
  expect(structuredClone(decisions.find(({ id }) => id === "secrets-output-capture"))).toMatchObject({
    decision: expect.any(String), mechanism: "packages/ext/src/secret-mask.ts", carriedBy: "随包引擎", level: "②",
    proofs: { files: expect.arrayContaining(["packages/core/test/tool-shell.test.ts", "packages/ext/src/secret-mask.test.ts"]), result: "passed" },
  })
  const text = decisionsText(decisions, cases)
  const proofs = Object.keys(cases).filter((test) => !test.includes(".rs::")).length
  expect(text).toStartWith(`登记的 ${decisions.length} 项决定共 ${new Set(decisions.flatMap((one) => one.proofs.files)).size} 个证明文件、${proofs} 条用例，都在本候选包的源码上跑过，${proofs} 条通过。`)
  const open = T24_MANIFEST.authorities.filter((row) => row.verificationTests && row.gap)
  expect(text.split("\n").filter((line) => line.startsWith("| `"))).toHaveLength(open.length)
  for (const { id, gap } of open) expect(text).toMatch(new RegExp(`^\\| \`${id}\` \\| .* \\| ${RegExp.escape(gap!)} \\|$`, "m"))

  const failed = { ...cases, "packages/core/test/tool-shell.test.ts::capture publishes live bytes and replaces terminal output": "FAILED" }
  expect(decisionsOf(T24_MANIFEST, failed).filter((one) => one.proofs.result !== "passed").map(({ id }) => id)).toEqual(["secrets-output-capture"])
  expect(decisionsText(decisions, failed)).toContain(`${proofs - 1} 条通过`)
})

test("a page names what is red by design with its reason, and says of a file that ran twice why", () => {
  const byDesign = { "a.test.ts": [{ decision: "permission-session-grant", cases: ["one | two", "three"] }] }
  const lines = decisionsText([], {}, { byDesign, repeated: { "b.test.ts": ["SIGTRAP", "exit 0"] } }).split("\n")
  expect(lines.find((line) => line.includes("不是缺陷"))).toStartWith("这些证明文件里另有 2 条 OpenCode 自带的用例不通过。")
  expect(lines.find((line) => line.startsWith("| `a.test.ts`"))).toBe("| `a.test.ts` | `permission-session-grant` | 「始终允许」不写成项目级的已存批准；这条用例期待它写进去 | one \\| two；three |")
  expect(lines.find((line) => line.startsWith("`b.test.ts`"))).toContain("第一次 bun 自己被 SIGTRAP 结束，那不是任何用例的结果；第二次跑完并通过")
  expect(decisionsText([], {})).not.toMatch(/不是缺陷|跑了两次/)
})

test("a page counts the list and the criteria itself", () => {
  const entry = (id: string, status: string, evidenceLevel: string, more = {}) => ({ id, status, evidenceLevel, ...more })
  const surfaces = [entry("a", "verified", "⑥"), entry("b", "partial-with-gap", "②", { nativeCounterpart: "none" }), entry("c", "justified-not-applicable", "③")]
  const lines = parityText({ ...T24_MANIFEST, surfaces, ipc: [], commands: [], systemCallbacks: [], upstreamGroups: [] } as never, 7).split("\n")
  expect(lines).toContain("| 界面 | 3 | 1 | 1 | 1 | 1 |")
  expect(lines).toContain("7 条删项或改坏的反例全部被查出。")
  expect(lines.at(-1)).toBe("在原生完全没有对应的条目：`b`。")

  const criteria = criteriaText([
    { id: "AC-01", "macOS-arm64": "met", level: "⑥", gaps: [] },
    { id: "AC-02", "macOS-arm64": "open", level: "②", gaps: ["one", "two"] },
  ]).split("\n")
  expect(criteria[0]).toStartWith("「满足」只指 macOS：满足 1 项（AC-01），部分 0 项，未通过 1 项（AC-02）。")
  expect(criteria.slice(-2)).toEqual(["| AC-01 | 满足 | ⑥ | — |", "| AC-02 | 未通过 | ② | one；two |"])
})

test("an absent start marker cannot produce a duration, or erase a failed summary", () => {
  expect(elapsed("lock failed", 5000)).toBeUndefined()
  expect(elapsed("began 1", 5000)).toBe(4)
  for (const invalid of [[],["unknown"],["native267","native267"]]) expect(()=>selectedBuilds(invalid)).toThrow()
  expect(selectedBuilds(["native267"])).toEqual(["native267"])
  expect(journeyFolder("same",1)).not.toBe(journeyFolder("same",2))
})
