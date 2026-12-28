// G11 over small checkouts and over single lines. Most lines here cite a decision that is not in force, on purpose, which is why G11
// does not read this file and `g11-checkout.cases.ts`. `scripts/native-architecture/gates.fast.test.ts` runs it.
import { expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { checkG11Native, collectG11Violations, g11FilesOf, readDecisionRegistry } from "./g11"
import { holderOf, receiptOf } from "./records"
import older from "./records-before-native.json"

const root = resolve(import.meta.dir, "../..")
const decisionRegistry = readDecisionRegistry(root)
const CITING_FILES = [
  "codepuppy-desktop/crates/codepuppy-cloud/src/tools.rs",
  "codepuppy-desktop/Cargo.toml",
  "scripts/native-architecture/rules.ts",
  "scripts/native-architecture/README.md",
  ...["probe-manifest.json", "g10-evidence.json", "t12-evidence.json", "t08-evidence.json", "t09-evidence.json"]
    .flatMap(name => [receiptOf(name), join(dirname(receiptOf(name)), "README.md")]),
  "scripts/native-package/verify-candidate.ts",
  "scripts/native-sdk-probe/verify-t12.ts",
]

test("G11: native sources, gate scripts and probe evidence cite only decisions in force", () => {
  const files = new Map(CITING_FILES.map(file => [file, readFileSync(join(root, file), "utf8")]))
  expect(checkG11Native(files, decisionRegistry).cited).toBeGreaterThan(0)

  for (const [citation, problem] of [
    ["ADR-003", "ADR-003: superseded"],
    ["ADR-020", "ADR-020: superseded"],
    ["ADR-031", "ADR-031: proposed"],
    ["ADR-004", "ADR-004: trial"],
    ["ADR-048", "ADR-048: partially_superseded"],
    ["ADR-025", "ADR-025: partially_superseded"],
    ["ADR-040#all-host-code", "ADR-040#all-host-code: retired, check SPEC-opencode-js-runtime-plugins"],
    ["ADR-019#global-root", "ADR-019#global-root: retired, check ADR-052"],
    ["ADR-012#channels", "ADR-012#channels: no active clause for native"],
    ["ADR-045#memory", "ADR-045#memory: no active clause for native"],
    ["ADR-045", "ADR-045: no active clause for native"],
    ["engine:ADR-045#memory", "ADR-045#memory: no active clause for engine"],
    ["ADR-059#boundaries", "ADR-059#boundaries: no active clause for native"],
    ["ADR-999", "ADR-999: unknown decision"],
    ["alpha-work:ADR-005", "unverified external reference alpha-work:ADR-005"],
    // Numbers after the first one are citations too, and so is everything between the ends of a range.
    ["ADR-059/031", "ADR-031: proposed"],
    ["ADR-056、020", "ADR-020: superseded"],
    ["ADR-033～035", "ADR-034: superseded"],
    ["ADR-058-056", "invalid ADR range ending in 056"],
    // A link counts once only when its label and target agree.
    ["[ADR-048#sovereignty](adrs/ADR-020-frontend-freeze.md)", "ADR-020: superseded"],
  ] as const) {
    for (const file of CITING_FILES) {
      const cited = new Map([[file, files.get(file) + "\nRequired by " + citation + ".\n"]])
      const line = files.get(file)!.split("\n").length + 1
      expect(() => checkG11Native(cited, decisionRegistry), citation).toThrow(`${file}:${line}: ${problem}`)
    }
  }
})

/** What G11 says of a checkout with nothing in it but `files`. That it finds them in a real one is shown in the integration layer. */
const g11Of = (files: Record<string, string>) =>
  checkG11Native(g11FilesOf(new Map(Object.entries(files)), decisionRegistry), decisionRegistry)
const record = (scope: string, text: string) => `---\nkind: verification\nstatus: active\n${scope}---\n\n${text}\n`

// By whose it is, on whatever day it was written: no day is named in the gate.
const NATIVE_PLACES: Record<string, (citation: string) => Record<string, string>> = {
  "docs/verification/2026-12-22-native-a/README.md": text => ({ "docs/verification/2026-12-22-native-a/README.md": record("scope: native\n", text) }),
  "docs/verification/2027-03-04-windows/evidence.json": text => ({
    "docs/verification/2027-03-04-windows/README.md": record("scope: native\n", "On a device."),
    "docs/verification/2027-03-04-windows/evidence.json": JSON.stringify({ rule: text }),
  }),
  "docs/verification/native-without-a-date.md": text => ({ "docs/verification/native-without-a-date.md": record("scope: shared\n", text) }),
  // Beside what was there before the native desktop, a new file is its own.
  "docs/verification/assets/native-proof.md": text => ({ "docs/verification/assets/native-proof.md": record("scope: native\n", text) }),
  // What the engine loads is of the desktop, in whatever language: `managed.rs` embeds this one.
  "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs": text => ({
    "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs": "// " + text,
  }),
  "codepuppy-desktop/crates/x/testdata/generate.ts": text => ({ "codepuppy-desktop/crates/x/testdata/generate.ts": "// " + text }),
  "codepuppy-desktop/Info.plist": text => ({ "codepuppy-desktop/Info.plist": `<!-- ${text} -->` }),
  "scripts/native-package/sbom.ts": text => ({ "scripts/native-package/sbom.ts": "// " + text }),
  "scripts/native-sdk-probe/t12-client.rs": text => ({ "scripts/native-sdk-probe/t12-client.rs": "// " + text }),
  "scripts/native-tomorrow/run.ts": text => ({ "scripts/native-tomorrow/run.ts": "// " + text }),
  "scripts/native-prepare.sh": text => ({ "scripts/native-prepare.sh": "# " + text }),
}
const REFUSED_CITATIONS = {
  unknown: ["ADR-999#runtime", "ADR-999#runtime: unknown decision"],
  retired: ["ADR-040#all-host-code", "ADR-040#all-host-code: retired"],
  "out of scope": ["ADR-045#memory", "ADR-045#memory: no active clause for native"],
  "without its clause": ["ADR-048", "ADR-048: partially_superseded, use an active clause"],
} as const

test.each(Object.keys(NATIVE_PLACES))("G11: %s is read, whatever its date", file => {
  const place = NATIVE_PLACES[file]!
  for (const [why, [citation, problem]] of Object.entries(REFUSED_CITATIONS))
    expect(() => g11Of(place("Required by " + citation)), why).toThrow(new RegExp(file.replaceAll(".", "\\.") + ":\\d+: " + problem))
  for (const citation of ["ADR-059#runtime", "ADR-060", "legacy:ADR-012#channels"])
    expect(g11Of(place("Required by " + citation)).cited, citation).toBe(1)
})

test("G11: a record that does not say whose it is fails by its name, and another line's history stays as it was written", () => {
  const named = /docs\/verification\/2027-07-08-somebody does not say whose it is/
  for (const header of ["", "scope:\n", "scope: nativ\n"])
    expect(() => g11Of({ "docs/verification/2027-07-08-somebody/README.md": record(header, "It works.") }), header).toThrow(named)
  expect(() => g11Of({ "docs/verification/2027-07-08-somebody/shot.txt": "It works." })).toThrow("2027-07-08-somebody/shot.txt does not say whose it is")

  // What it speaks of is no mark: it says it itself, whatever its date and its form, and also beside older files.
  for (const [file, text] of Object.entries({
    "2026-12-23-native-b/README.md": record("", "Run `codepuppy-desktop/tests/scenarios/x.rs`. ADR-059#runtime"),
    "2026-12-24-engine-seam/README.md": record("", "The plan is codepuppy-native-upgrade. ADR-059#runtime"),
    "native-without-a-date.md": "Built by scripts/native-package/build-candidate.ts.",
    "2027-05-06-without-a-readme/facts.json": JSON.stringify({ by: "scripts/native-package/verify-candidate.ts" }),
    "2026-07-17-req103-l2/facts.json": JSON.stringify({ by: "scripts/native-package/verify-candidate.ts" }),
  }))
    expect(() => g11Of({ ["docs/verification/" + file]: text }), file).toThrow(
      `docs/verification/${file.replace(/\/README\.md$/, "")} is of the native desktop and does not say so: write \`scope: native\``)

  // Another line's record, a record from before the native desktop, and a native record that another one replaced.
  const retired = "Required by ADR-040#all-host-code"
  expect(g11Of({ "docs/verification/2027-07-08-engine/README.md": record("scope: engine\n", retired) })).toEqual({ files: 0, cited: 0 })
  expect(g11Of({ "docs/verification/2026-08-20-721-cloud-mcp-capability/README.md": retired })).toEqual({ files: 0, cited: 0 })
  const replaced = record("scope: native\n", retired).replace("status: active", "status: superseded")
  expect(g11Of({ "docs/verification/2027-07-08-native/README.md": replaced })).toEqual({ files: 0, cited: 0 })
  // What another line says of itself does not hide what is native in it.
  const both = record("scope: engine\n", "codepuppy-desktop/Cargo.toml\n" + retired)
  expect(() => g11Of({ "docs/verification/2027-07-08-engine/README.md": both })).toThrow("retired")
})

test("G11: a file from before the native desktop is excused from saying whose it is, and nobody joins that list", () => {
  const read = (files: Record<string, string>, listed?: string[]) => () => g11FilesOf(new Map(Object.entries(files)), decisionRegistry, listed)
  // It is read as soon as it says that it is native.
  const listed = "docs/verification/2026-07-06-realmachine-vnext3-plan.md"
  expect(read({ [listed]: "It works. ADR-999#runtime" })().size).toBe(0)
  expect(() => g11Of({ [listed]: record("scope: native\n", "ADR-999#runtime") })).toThrow(listed + ":7: ADR-999#runtime: unknown decision")
  // Whatever is put beside them says it itself, or fails by its name.
  for (const file of ["docs/verification/assets/later.md", "docs/verification/2026-07-17-req103-l2/later.txt"])
    expect(read({ [file]: "It works. ADR-999#runtime" }), file).toThrow(`${file} does not say whose it is`)
  // The list has no room: not for one more, and not for another one in the place of one.
  const windows = "2026-12-25-windows/README.md"
  for (const other of [[...older.files, windows], [windows, ...older.files.slice(1)], older.files.slice(1)])
    expect(read({ ["docs/verification/" + windows]: "CodePuppyNative.app on Windows. ADR-040#all-host-code" }, other)).toThrow("was closed with 652 files")
  expect(() => g11Of({ ["docs/verification/" + windows]: "CodePuppyNative.app on Windows. ADR-040#all-host-code" })).toThrow("2026-12-25-windows is of the native desktop and does not say so")
})

// The gates of T08, T12, T09/T23 and T22/T24/T25 judge receipts. Which record keeps one now is said by the records.
const receipts = (records: Record<string, string>) => holderOf("t12-evidence.json", new Map(Object.entries(records)))
test("a receipt is that of the one native record in force, whatever its date or the name of its folder", () => {
  const [stands, replaced] = [record("scope: native\n", "T12."), record("scope: native\n", "T12.").replace("status: active", "status: superseded")]
  expect(receipts({ "2026-12-22-t12": stands })).toBe("2026-12-22-t12")
  expect(receipts({ "2026-12-22-t12": replaced, "2027-01-02-engine": stands })).toBe("2027-01-02-engine")
  expect(receipts({ "zz-without-a-date": stands, "2027-01-02-engine": replaced })).toBe("zz-without-a-date")
  // A newer one that is not looked at, or an older one that is judged in its place, is what a fixed folder led to.
  expect(() => receipts({ "2026-12-22-t12": stands, "2027-01-02-engine": stands })).toThrow(
    "2026-12-22-t12 and 2027-01-02-engine both keep t12-evidence.json as records in force: the one that was replaced says `status: superseded`")
  expect(() => receipts({ "2026-12-22-t12": replaced, "2027-01-02-engine": record("", "T12.") })).toThrow(
    "2027-01-02-engine keeps t12-evidence.json and does not say that it is native: write `scope: native`")
  expect(() => receipts({ "2026-12-22-t12": replaced })).toThrow("no native record in force keeps t12-evidence.json")
  expect(() => receipts({})).toThrow("no native record in force keeps t12-evidence.json")
})
test("no gate and no script of the native desktop names a record by its folder", () => {
  const named = [...new Bun.Glob("scripts/native-*/**/*.{ts,mjs,sh}").scanSync({ cwd: root })]
    .filter(file => !/\.(?:cases|test)\.ts$/.test(file))
    .flatMap(file => readFileSync(join(root, file), "utf8").split("\n").flatMap((line, at) => (/\b20[0-9]{2}-[0-9]{2}-[0-9]{2}-[a-z]/.test(line) ? [`${file}:${at + 1}`] : [])))
  expect(named).toEqual([])
})

test("G11: citations of clauses in force pass, whatever scope they name", () => {
  for (const citation of [
    "ADR-059#runtime",
    "ADR-059",
    "ADR-048#sovereignty",
    "ADR-055#cloud",
    "engine:ADR-045#injection",
    "v1:ADR-045#memory",
    "legacy:ADR-012#channels",
    "alpha-code:ADR-060",
    "alpha-work:ADR-003",
    "ADR-056～058",
    "ADR-059/060、061",
    "[ADR-019#project](../docs/decisions/ADR-019-alpha-workdir.md)",
    "no decision at all",
  ]) {
    expect(collectG11Violations(new Map([["probe.rs", "//! " + citation]]), decisionRegistry).violations, citation).toEqual([])
  }
})

test("G11: every gate, script and case is read but its own cases, the samples taken from others and the signed catalog", () => {
  const folder = "scripts/native-architecture/"
  const others = ["codepuppy-desktop/tests/samples/catalog-v2/snapshot.json", "codepuppy-desktop/apps/desktop/assets/catalog.json"]
  const read = "codepuppy-desktop/apps/desktop/assets/other.json"
  const files = Object.fromEntries([...others, read, ...["g11.cases.ts", "g11-checkout.cases.ts", "g11.ts", "g10.cases.ts", "gates.fast.test.ts", "more/g11.cases.ts"].map((name) => folder + name)].map((file) => [file, ""]))
  expect([...g11FilesOf(new Map(Object.entries(files)), decisionRegistry).keys()]).toEqual([read, ...["g11.ts", "g10.cases.ts", "gates.fast.test.ts", "more/g11.cases.ts"].map((name) => folder + name)])
})
