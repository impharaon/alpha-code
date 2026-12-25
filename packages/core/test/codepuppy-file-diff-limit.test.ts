// A change to a large file must not hold the engine (alpha-work#366; ADR-047, the row of tool/plugin/file-diff.ts).
// Comparing two texts costs about the square of the lines that differ, and the engine's only thread does nothing else
// meanwhile: no other chat goes on and nothing can be stopped. Measured on the packaged engine: writing 1 MB with every
// line changed held it for 54 s, 5 MB for longer than anybody waited.
//
// Red if file-diff.ts is upstream's again: neither of the two large changes ends in time, and one line past the limit is
// still compared.
import { describe, expect, test } from "bun:test"
import fs from "fs/promises"
import path from "path"
import { applyPatch, createTwoFilesPatch } from "diff"
import { fileDiff } from "../src/tool/plugin/file-diff"
import { MAX_COMPARED } from "../src/tool/plugin/codepuppy-whole-change"
import { tmpdir } from "./fixture/tmpdir"

const FILE = "data/rows.txt"
const text = (count: number, line: (index: number) => string) => Array.from({ length: count }, (_, index) => line(index)).join("\n") + "\n"

/** Both files as a patch over the whole of them tells them: what stayed or went, and what stayed or came. */
function rebuilt(patch: string) {
  const [range, ...lines] = patch.slice(patch.indexOf("\n@@ ") + 1).split("\n")
  const before: string[] = []
  const after: string[] = []
  let last: string[][] = []
  for (const line of lines.slice(0, -1)) {
    if (line === "\\ No newline at end of file") {
      for (const side of last) side.push(side.pop()!.slice(0, -1))
      continue
    }
    last = line[0] === "-" ? [before] : line[0] === "+" ? [after] : [before, after]
    for (const side of last) side.push(line.slice(1) + "\n")
  }
  return { range, before: before.join(""), after: after.join(""), away: before.length, added: after.length }
}

// In a process of its own, which is ended when it takes too long: a comparison without an end fails its case and does
// not hold the run of the tests.
async function inTime(before: string, after: string): Promise<ReturnType<typeof fileDiff> | undefined> {
  await using tmp = await tmpdir()
  const file = (name: string) => path.join(tmp.path, name)
  await Promise.all([fs.writeFile(file("before"), before), fs.writeFile(file("after"), after)])
  const child = Bun.spawn(
    [
      process.execPath,
      "-e",
      `const { fileDiff } = await import(${JSON.stringify(path.join(import.meta.dir, "../src/tool/plugin/file-diff.ts"))})
       const [before, after, out] = process.argv.slice(1)
       const read = (name) => Bun.file(name).text()
       await Bun.write(out, JSON.stringify(fileDiff(${JSON.stringify(FILE)}, await read(before), await read(after))))`,
      file("before"),
      file("after"),
      file("out"),
    ],
    { cwd: path.join(import.meta.dir, ".."), stdin: "ignore", stdout: "inherit", stderr: "inherit", timeout: 30_000, killSignal: "SIGKILL" },
  )
  return (await child.exited) === 0 ? JSON.parse(await fs.readFile(file("out"), "utf8")) : undefined
}

describe("a change to a large file", () => {
  for (const [size, count] of [
    ["1 MB", 20_833],
    ["20 MB", 416_660],
  ] as const)
    test(`${size} with every line changed ends in time, and its patch holds both files`, async () => {
      const before = text(count, (index) => `old row ${String(index).padStart(7, "0")} ${"x".repeat(30)}`)
      const after = text(count, (index) => `new row ${String(index).padStart(7, "0")} ${"y".repeat(30)}`)
      const diff = await inTime(before, after)
      if (!diff) throw new Error("the comparison did not end within 30 s")
      expect({ ...diff, patch: diff.patch.slice(0, diff.patch.indexOf("\n@@ ")) }).toEqual({
        file: FILE,
        patch: `Index: ${FILE}\n${"=".repeat(67)}\n--- ${FILE}\n+++ ${FILE}`,
        status: "modified",
        additions: count,
        deletions: count,
      })
      const both = rebuilt(diff.patch)
      expect([both.range, both.away, both.added]).toEqual([`@@ -1,${count} +1,${count} @@`, count, count])
      // Compared as a fact, not as text: a red case must not print two files.
      expect([both.before === before, both.after === after]).toEqual([true, true])
      if (count < 100_000) expect(applyPatch(before, diff.patch) === after).toBe(true)
    }, 120_000)
})

describe("the limit is a number of lines", () => {
  // Two comparisons up to the limit. Each is below a second for the engine, and may take ten times as long where the
  // tests get only the slow cores of a computer that is half asleep.
  const PATIENCE = 60_000
  const lines = 20_000
  const before = text(lines, (index) => `row ${index}`)
  /** The first `changed` of every tenth line are other lines: each is one taken away and one added. */
  const changed = (count: number) => text(lines, (index) => (index % 10 === 5 && index < count * 10 ? `other ${index}` : `row ${index}`))

  test("a change of exactly that many lines has the patch it always had", () => {
    const after = changed(MAX_COMPARED / 2)
    const diff = fileDiff(FILE, before, after)
    expect(diff.patch === createTwoFilesPatch(FILE, FILE, before, after)).toBe(true)
    expect([diff.additions, diff.deletions]).toEqual([MAX_COMPARED / 2, MAX_COMPARED / 2])
  }, PATIENCE)

  test("one more, and the change is given whole: every old line away, every new line added, nothing left out", () => {
    const after = changed(MAX_COMPARED / 2 + 1)
    const diff = fileDiff(FILE, before, after)
    expect([diff.additions, diff.deletions, diff.status]).toEqual([lines, lines, "modified"])
    const both = rebuilt(diff.patch)
    expect([both.range, both.before === before, both.after === after]).toEqual([`@@ -1,${lines} +1,${lines} @@`, true, true])
    expect(fileDiff(FILE, before, after)).toEqual(diff)
  }, PATIENCE)

  // The form of a whole change is the one a comparison gives where nothing is common, also at the end of a file.
  for (const [name, oldEnd, newEnd] of [
    ["both end with a line break", "\n", "\n"],
    ["the old file does not end with a line break", "", "\n"],
    ["the new file does not end with a line break", "\n", ""],
    ["neither ends with a line break", "", ""],
    ["Windows line breaks", "\r\n", "\r\n"],
  ] as const)
    test(`a whole change reads as the comparison writes it: ${name}`, () => {
      const middle = newEnd === "\r\n" ? "\r\n" : "\n"
      const old = Array.from({ length: MAX_COMPARED }, (_, index) => `old ${index}`).join(middle) + oldEnd
      const now = Array.from({ length: 7 }, (_, index) => `new ${index}`).join(middle) + newEnd
      const diff = fileDiff(FILE, old, now)
      expect(diff.patch === createTwoFilesPatch(FILE, FILE, old, now)).toBe(true)
      expect([diff.additions, diff.deletions]).toEqual([7, MAX_COMPARED])
      const both = rebuilt(diff.patch)
      expect([both.before === old, both.after === now]).toEqual([true, true])
    })
})
