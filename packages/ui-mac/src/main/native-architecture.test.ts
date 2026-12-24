// The wiring of the native gates to what is outside this process: git and its history, the programs beside the gates, and folders on
// disk. What each gate decides is tested in memory, in native-architecture.fast.test.ts.
import { expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import lock from "../../../../scripts/native-architecture/baseline/source.lock.json"
import older from "../../../../scripts/native-architecture/records-before-native.json"
import { checkG11Native, collectG11Violations, readDecisionRegistry, readG11Files } from "../../../../scripts/native-architecture/g11"
import { receiptOf } from "../../../../scripts/native-architecture/records"
import { hasCommit } from "../../../../scripts/native-architecture/upstream-inventory"
// T24 compares with the history, T08 replays the engine's reader over a folder, a candidate is unpacked and started, and a program that
// is no Node is asked which one it is.
import "../../../../scripts/native-architecture/t08-reader.cases"
import "../../../../scripts/native-architecture/t24-parity.cases"
import "../../../../scripts/native-package/detached.cases"
import "../../../../scripts/native-package/node-runtime.cases"

const repoRoot = join(import.meta.dir, "../../../..")
const hasRealWorkspace = existsSync(join(repoRoot, "codepuppy-desktop/Cargo.toml"))
const SETTINGS_PORT = "codepuppy-settings::Ports::commit_document"
const decisionRegistry = readDecisionRegistry(repoRoot)

test.if(hasRealWorkspace)("impact: the CLI answers the minimal settings port query with derived, non-empty output", () => {
  const run = spawnSync(process.execPath, [join(repoRoot, "scripts/native-architecture/impact.ts"), "--port", SETTINGS_PORT], { encoding: "utf8" })
  expect(run.status).toBe(0)
  const output = JSON.parse(run.stdout)
  expect(output.symbol).toBe(SETTINGS_PORT)
  expect(output.revision.snapshot).toBe(lock.commit)
  expect(output.tests.length).toBeGreaterThan(0)
  const short = spawnSync(process.execPath, [join(repoRoot, "scripts/native-architecture/impact.ts"), "--port", SETTINGS_PORT, "--compact", "--workspace", join(repoRoot, "codepuppy-desktop")], { encoding: "utf8" })
  expect(short.status).toBe(0)
  const summary = JSON.parse(short.stdout)
  expect(summary.revision).toEqual(output.revision)
  expect(summary.consumer).toEqual(output.consumer)
  expect(summary.implementers).toEqual(output.implementers)
  expect(summary.composition).toEqual(output.composition)
  expect(summary.fullQuery.slice(-2)).toEqual(["--workspace", join(repoRoot, "codepuppy-desktop")])
  expect(summary.definition.at).toEqual(output.definition.at)
  expect(summary.difference).toEqual(output.difference)
  expect(summary.tests).toEqual([...new Set(output.tests.map((t: { command: string }) => t.command))])
  expect(short.stdout.length).toBeLessThan(run.stdout.length)
})

test("G11: every text file of the native desktop and of its records is found in a checkout, committed or not", () => {
  const root = mkdtempSync(join(tmpdir(), "g11-"))
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root, stdio: "ignore" })
  const put = (file: string, text: string) => {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), text)
  }
  const read = [
    "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs",
    "codepuppy-desktop/crates/x/src/lib.rs",
    "docs/verification/2027-03-04-windows/README.md",
    "docs/verification/2027-03-04-windows/facts.json",
    "scripts/native-package/sbom.ts",
    "scripts/prepare-native.sh",
  ]
  const text = (file: string) => (file.endsWith("README.md") ? "---\nscope: native\nstatus: active\n---\n\nADR-999#runtime\n" : "// ADR-999#runtime\n")
  try {
    git("init", "-q")
    put(".gitignore", "target/\n")
    for (const file of read) put(file, text(file))
    // Not of the native desktop, not in the checkout, and no text.
    put("scripts/other.ts", text(""))
    put("codepuppy-desktop/target/built.rs", text(""))
    put("codepuppy-desktop/crates/x/samples/a.png", "\x89PNG\0ADR-999#runtime")
    // Half of them are in the index, and one of those is gone from the folder.
    put("codepuppy-desktop/gone.rs", text(""))
    git("add", "codepuppy-desktop", "docs")
    rmSync(join(root, "codepuppy-desktop/gone.rs"))
    const files = readG11Files(root, decisionRegistry)
    expect([...files.keys()].toSorted()).toEqual(read)
    const { violations } = collectG11Violations(files, decisionRegistry)
    for (const file of read) expect(violations.filter(one => one.startsWith(file + ":") && one.endsWith("unknown decision")), file).toHaveLength(1)
  } finally {
    rmSync(root, { recursive: true })
  }
})

test.if(hasRealWorkspace)("G11: this checkout cites only decisions in force, and its excused files are those it had before the native desktop", () => {
  const files = readG11Files(repoRoot, decisionRegistry)
  expect(checkG11Native(files, decisionRegistry).cited).toBeGreaterThan(0)
  for (const file of ["codepuppy-desktop/Cargo.toml", "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs", receiptOf("t09-evidence.json")])
    expect(files.has(file), file).toBe(true)
  expect(older.files.filter(file => files.has("docs/verification/" + file))).toEqual([])
  // A shallow clone does not have that commit; there the digest in g11.ts holds the list alone.
  if (!hasCommit(repoRoot, older.at)) return
  const git = (...args: string[]) => execFileSync("git", args, { cwd: repoRoot, encoding: "utf8", maxBuffer: 1 << 28 })
  const before = git("ls-tree", "-r", "-z", "--name-only", older.at, "docs/verification").split("\0").map(file => file.slice("docs/verification/".length))
  expect(older.files.filter(file => !before.includes(file))).toEqual([])
  expect(git("ls-tree", older.at, "codepuppy-desktop")).toBe("")
})

test("G11: the native check and scripts/adr.py give one verdict for every clause of the registry", () => {
  const refs = Object.entries(decisionRegistry.decisions).flatMap(([ident, decision]) =>
    [ident, ...[...Object.keys(decision.active_clauses), ...Object.keys(decision.retired_clauses), "absent"].map(key => ident + "#" + key)])
  const lines = [
    ...refs.flatMap(ref => ["", "alpha-code:", "alpha-work:", ...decisionRegistry.scopes.map(name => name + ":")].map(owner => owner + ref)),
    ...Object.keys(decisionRegistry.external),
    ...["～", "~", "–", "—", "-", "、", "/", ",", "，", " / ", ";", " "].flatMap(separator =>
      ["ADR-056" + separator + "058", "ADR-033" + separator + "035", "ADR-058" + separator + "056", "ADR-059" + separator + "20261222"]),
    "ADR-059, 060、020", "ADR-5", "ADR-010", "adr-059", "ADR-059#Runtime", "ADR-0590", "Engine:ADR-045#injection", "xADR-003",
    "ADR-040#host-code/031", "[ADR-019#project](ADR-019-alpha-workdir.md#x)", "[ADR-019#project](ADR-020-frontend-freeze.md)",
    "[ADR-019](ADR-019-alpha-workdir.md)",
  ]
  const verdicts = spawnSync("python3", ["-B", "-c", `import json, sys
sys.path.insert(0, "scripts")
import adr
items = json.loads(adr.REGISTRY.read_text(encoding="utf-8"))["decisions"]
def accepts(line):
    try:
        adr.check_refs(items, line, "probe", "native")
        return True
    except ValueError:
        return False
print(json.dumps([accepts(line) for line in json.load(sys.stdin)]))`],
    { cwd: repoRoot, encoding: "utf8", input: JSON.stringify(lines) })
  expect(verdicts.status, verdicts.stderr).toBe(0)
  const native = lines.map(line => collectG11Violations(new Map([["probe", line]]), decisionRegistry).violations.length === 0)
  const python = JSON.parse(verdicts.stdout) as boolean[]
  expect(lines.filter((_, index) => native[index] !== python[index])).toEqual([])
  expect(new Set(native).size).toBe(2)
})
