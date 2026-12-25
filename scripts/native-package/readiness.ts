// What the readiness report and its page repeat of the T24 list, of the registry of decisions and of the records of a candidate. Every
// number and row that has a source is written from it here, by `prove-candidates.ts --records`. What the report concludes for a criterion
// or a capability is somebody's judgement and stays in the report; the page takes it from there.
import { readFileSync } from "node:fs"
import { join } from "node:path"
import architecture from "../native-architecture/baseline/architecture.json"
import { REGISTRY, type T24Manifest } from "../native-architecture/verify-t24-parity"
import { repository } from "./engine-runtime"

export const table = (head: string[], rows: (string | number)[][]) =>
  [head, head.map(() => "---"), ...rows].map((row) => `| ${row.join(" | ")} |`).join("\n")
const LEVELS = ["⑦", "⑥", "⑤", "④", "③", "②"]

/** Who carries out a decision, by where its mechanism is: the first that fits. */
const CARRIED: [RegExp, string][] = [
  [/^scripts\//, "构建与测试脚本"],
  [/^packages\/ui-mac\//, "旧端代码，不在候选包里，由属主 crate 承担"],
  [/^packages\/ext\/host\//, "随包引擎（打进 `sidecar.js`）"],
  [/^packages\//, "随包引擎"],
]

export interface Decision {
  id: string
  decision: string
  ownerCrate: string
  binding: string
  mechanism: string
  carriedBy: string
  proofs: { files: string[]; result: string }
  level: string
  nativeEvidence?: string[]
  gaps: string[]
}
/** Every decision in force, in the order of the T24 list. `cases` is what became of the cases on the sources of the candidate. */
export function decisionsOf(manifest: T24Manifest, cases: Record<string, string>): Decision[] {
  const writers: Record<string, string> = architecture.writers
  const { codepuppyBindings, engineExtensionBindings } = architecture.authority
  const roles = new Map(
    Object.entries({ desktop: codepuppyBindings, "engine-extension": engineExtensionBindings }).flatMap(([binding, roles]) =>
      Object.entries<string[]>(roles).flatMap(([decision, ids]) => ids.map((id) => [id, { decision, binding }] as const))),
  )
  const { entries } = JSON.parse(readFileSync(join(repository, REGISTRY), "utf8")) as { entries: { id: string; mechanism: { file: string }; tests: { file: string; name: string }[] }[] }
  return manifest.authorities.map(({ id, evidenceLevel, verificationTests, gap }) => {
    const { mechanism, tests } = entries.find((entry) => entry.id === id)!
    const { decision, binding } = roles.get(id)!
    return {
      id, decision, ownerCrate: writers[decision]!, binding,
      mechanism: mechanism.file,
      carriedBy: CARRIED.find(([where]) => where.test(mechanism.file))![1],
      proofs: { files: [...new Set(tests.map(({ file }) => file))].sort(), result: tests.every(({ file, name }) => cases[`${file}::${name}`] === "ok") ? "passed" : "failed" },
      level: evidenceLevel,
      ...(verificationTests ? { nativeEvidence: verificationTests } : {}),
      gaps: gap ? [gap] : [],
    }
  })
}
export const DECISIONS_NOTE =
  "级别、原生证据与缺口取自 `scripts/native-architecture/t24-parity-manifest.json`，由 `verify-t24-parity.ts` 核对。没有 `nativeEvidence` 的②指只有 `proofs` 里引擎一侧的用例，有 `nativeEvidence` 的②指原生用例只核对内存里的规则。证明文件都在本候选包的源码上跑过，逐条结果见 `t24-cases.json`"

/** What the record of the cited cases (`verify-cases.ts`) says beside them. */
export interface BesideCases {
  /** The cases of OpenCode that are red because a decision of ours takes the place of what they expect, by their file. */
  byDesign?: Record<string, { decision: string; cases: string[] }[]>
  /** How each run of a file ended whose first one a signal ended. */
  repeated?: Record<string, string[]>
}
/** What takes the place of what those cases expect. Both decisions are carried out in `packages/core/src/permission.ts`. */
const INSTEAD: Record<string, string> = {
  "engine-db-records-not-honoured": "引擎判定权限时不采用库里已存的批准；这些用例先存一条批准，再期待它放行",
  "permission-session-grant": "「始终允许」不写成项目级的已存批准；这条用例期待它写进去",
}
function besideCases({ byDesign = {}, repeated = {} }: BesideCases) {
  const red = Object.entries(byDesign).flatMap(([file, groups]) => groups.map((one) => ({ file, ...one })))
  const cell = (text: string) => text.replaceAll("|", "\\|")
  return [
    ...(red.length === 0 ? [] : [
      `这些证明文件里另有 ${red.flatMap(({ cases }) => cases).length} 条 OpenCode 自带的用例不通过。这是既定决定的结果，不是缺陷：我们在 \`packages/core/src/permission.ts\` 里的改动取代了它们期待的行为。它们不计入上面的条数，也不证明任何决定：`,
      table(["文件", "取代它的决定", "为什么", "用例"], red.map(({ file, decision, cases }) => [`\`${file}\``, `\`${decision}\``, INSTEAD[decision] ?? "见登记册", cases.map(cell).join("；")])),
    ]),
    ...Object.entries(repeated).map(([file, [first, second]]) =>
      `\`${file}\` 跑了两次：第一次 bun 自己被 ${first} 结束，那不是任何用例的结果；第二次${second === "exit 0" ? "跑完并通过" : `以 ${second} 结束`}，上面计的是第二次。`),
  ]
}

/** What the page says of the decisions: how often their proofs ran, who carries them out, and what is open where a native case stands. */
export function decisionsText(decisions: Decision[], cases: Record<string, string>, beside: BesideCases = {}) {
  const files = new Set(decisions.flatMap(({ proofs }) => proofs.files))
  const proofs = Object.keys(cases).filter((test) => files.has(test.slice(0, test.indexOf("::"))))
  const by = (part: string) => decisions.filter(({ carriedBy }) => carriedBy.startsWith(part)).length
  const [engine, sidecar, client, scripts] = ["随包引擎", "随包引擎（", "旧端代码", "构建与测试脚本"].map(by)
  const native = decisions.filter((one) => one.nativeEvidence)
  const levels = LEVELS.map((level) => [level, native.filter((one) => one.level === level).length] as const).filter(([, many]) => many > 0)
  const open = native.filter((one) => one.gaps.length > 0)
  return [
    `登记的 ${decisions.length} 项决定共 ${files.size} 个证明文件、${proofs.length} 条用例，都在本候选包的源码上跑过，${proofs.filter((test) => cases[test] === "ok").length} 条通过。逐条结果见 [t24-cases.json](t24-cases.json)。`,
    ...besideCases(beside),
    `${decisions.length} 项里，${engine} 项由随包引擎执行（其中 ${sidecar} 项打包在 \`sidecar.js\` 里），${client} 项的原有代码属于旧端、不在候选包里，${scripts} 项是构建与测试脚本。`,
    `${native.length} 项有原生用例，其中${levels.map(([level, many]) => `${level} ${many} 项`).join("、")}（②只在内存里核对规则）。其余 ${decisions.length - native.length} 项也在②：证明用例运行在 TypeScript 一侧，说明引擎仍守着这些决定，没有原生用例断言它。有原生用例但仍有缺口的 ${open.length} 项：`,
    table(["决定", "属主", "级别", "缺口"], open.map((one) => [`\`${one.id}\``, `\`${one.ownerCrate}\``, one.level, one.gaps.join("；")])),
  ].join("\n\n")
}

/** What the page says of the T24 list: how its entries stand, and which of them nothing native stands for. */
export function parityText(manifest: T24Manifest, mutations: number) {
  const sections = { 界面: manifest.surfaces, "IPC 能力": manifest.ipc, 菜单与快捷键: manifest.commands, 系统回调: manifest.systemCallbacks, 上游组件: manifest.upstreamGroups }
  const rows = Object.entries(sections).map(([name, entries]) => {
    const standing = (status: string) => entries.filter((entry) => entry.status === status).length
    const packaged = entries.filter(({ evidenceLevel }) => ["⑥", "⑦"].includes(evidenceLevel)).length
    return [name, entries.length, standing("verified"), standing("partial-with-gap"), standing("justified-not-applicable"), packaged]
  })
  const none = Object.values(sections).flat().filter((entry) => entry.nativeCounterpart === "none").map(({ id }) => `\`${id}\``)
  return [
    `${mutations} 条删项或改坏的反例全部被查出。`,
    table(["旧端清单", "条目", "已核对", "有缺口", "说明了不需要", "其中到⑥或⑦"], rows),
    `在原生完全没有对应的条目：${none.join("、") || "无"}。`,
  ].join("\n\n")
}

interface Judged { id: string; level: string; gaps: string[] }
const VERDICTS = { met: "满足", partial: "部分", open: "未通过" } as const
/** What the page says of the criteria. The report has the verdicts. */
export function criteriaText(acceptance: (Judged & { "macOS-arm64": keyof typeof VERDICTS })[]) {
  const of = (verdict: keyof typeof VERDICTS) => acceptance.filter((one) => one["macOS-arm64"] === verdict)
  const named = (verdict: keyof typeof VERDICTS) => (of(verdict).length ? `（AC-${of(verdict).map(({ id }) => id.slice(3)).join("、")}）` : "")
  return [
    `「满足」只指 macOS：满足 ${of("met").length} 项${named("met")}，部分 ${of("partial").length} 项，未通过 ${of("open").length} 项${named("open")}。Windows 全部没有验证，所以没有一项 AC 完整通过。每项的用例见 JSON。`,
    table(["AC", "macOS", "级别", "缺口"], acceptance.map((one) => [one.id, VERDICTS[one["macOS-arm64"]], one.level, one.gaps.join("；") || "—"])),
  ].join("\n\n")
}
/** What the page says of the capabilities, out of the report as well. */
export const capabilitiesText = (capabilities: (Judged & { criteria: string[] })[]) =>
  table(["能力", "级别", "缺口"], capabilities.map((one) => [`\`${one.id}\`（${one.criteria.join("、")}）`, one.level, one.gaps.join("；") || "—"]))

/** What the page says of the journey, out of its record. */
export const journeyText = ({ status, reopen, journey, trace }: { status: string; reopen: { desktopProcesses: number; engineProcesses: number }; journey: { ownedChildrenAfterExit: number; seconds: number }; trace: { ids: { approval?: unknown } }[] }) =>
  `\`t22-evidence.json\`：\`status\` 为 \`${status}\`，桌面进程（\`desktopProcesses\`）${reopen.desktopProcesses} 个，引擎进程（\`engineProcesses\`）${reopen.engineProcesses} 个，退出后残留子进程 ${journey.ownedChildrenAfterExit}，用时 ${journey.seconds} 秒，其中 ${trace.filter(({ ids }) => ids.approval).length} 步有审批。`
