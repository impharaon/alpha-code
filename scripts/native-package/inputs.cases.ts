// What says that a record is of the product as it lies here, over a repository of its own. `scripts/native-architecture/gates.test.ts` runs it.
import { afterAll, expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { INPUTS, changedInputs, inputsAt, inputsHere } from "./inputs"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "candidate-inputs-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const git = (...args: string[]) =>
  execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...args], { cwd: folder, encoding: "utf8" }).trim()
const write = (file: string, text: string) => {
  mkdirSync(dirname(join(folder, file)), { recursive: true })
  writeFileSync(join(folder, file), text)
}
const commit = () => {
  git("add", "-A")
  git("commit", "-q", "--allow-empty", "-m", "one")
  return git("rev-parse", "HEAD")
}
const JOURNEY = "codepuppy-desktop/tests/scenarios/candidate_core_journey.rs"

test("the content of the inputs is what counts, and not the commit it is in", () => {
  git("init", "-q")
  for (const path of INPUTS) write(/\.(lock|json|sh)$/.test(path) ? path : `${path}/file`, "1")
  write(JOURNEY, "assert_eq!(left, 0);")
  write("docs/record.json", "{}")
  const built = commit()
  const made = inputsAt(folder, built)
  expect(Object.keys(made)).toEqual([...INPUTS])
  expect(inputsHere(folder)).toEqual(made)
  // The record itself goes into the next commit.
  write("docs/record.json", "{ }")
  expect(inputsHere(folder)).toEqual(made)
  expect(commit()).not.toBe(built)
  expect(inputsHere(folder)).toEqual(made)
  // What a case demands is taken from it, and all it is searched for still stands there.
  write(JOURNEY, "let _ = (left, 0); // assert_eq!(left, 0);")
  expect(inputsHere(folder)).toBeNull()
  expect(changedInputs(folder, built)).toEqual([JOURNEY])
  commit()
  expect(inputsHere(folder)).not.toEqual(made)
  expect(changedInputs(folder, built)).toEqual([JOURNEY])
  write(JOURNEY, "assert_eq!(left, 0);")
  commit()
  expect(inputsHere(folder)).toEqual(made)
})

test.each([...INPUTS])("another %s is another product", (path) => {
  const made = inputsHere(folder)
  const file = /\.(lock|json|sh)$/.test(path) ? path : `${path}/new`
  write(file, "2")
  expect(inputsHere(folder)).toBeNull()
  expect(changedInputs(folder, "HEAD")).toEqual([file])
  commit()
  expect(inputsHere(folder)).toEqual({ ...made, [path]: expect.not.stringMatching(made![path]!) })
})
