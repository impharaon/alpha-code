import { expect, test } from "bun:test"
import { readFileSync, readdirSync } from "node:fs"
import { join, resolve } from "node:path"
import { scanFileSites, signatureOf } from "./process-fence-write-sites"

const repo = resolve(import.meta.dir, "../../../..")
const roots = ["packages/core/src", "packages/ext/src"]
const ledger = "scripts/execution-file-sites.tsv"

test("engine filesystem inventory rejects an unregistered primitive, including callbacks and Bun.file", () => {
  const sample = readFileSync(join(repo, "packages/core/src/environment/local.ts"), "utf8")
  expect(scanFileSites("local.ts", sample).some((site) => site.api === "readFile")).toBe(true)
  const binary = readFileSync(join(repo, "packages/core/src/persistent-pty/binary.bun.ts"), "utf8")
  expect(scanFileSites("binary.ts", binary).some((site) => site.api === "Bun.file")).toBe(true)
  const mcp = readFileSync(join(repo, "packages/core/src/mcp/index.ts"), "utf8")
  expect(scanFileSites("mcp.ts", mcp).some((site) => site.api === "readFileSync:callback")).toBe(true)
})

test("every direct engine filesystem site has one owner and a reason", () => {
  const files = roots.flatMap((root) =>
    readdirSync(join(repo, root), { recursive: true })
      .map((entry) => join(root, String(entry)))
      .filter((file) => file.endsWith(".ts") && !/\.(?:test|cases|harness|d)\.ts$/.test(file))
  )
  files.push("packages/ui-mac/src/shared/extension-runtime-snapshot-read.ts")
  const sites = files.flatMap(file => scanFileSites(file, readFileSync(join(repo, file), "utf8")))
  const actual = new Set(sites.map(signatureOf))
  const rows = readFileSync(join(repo, ledger), "utf8")
    .split("\n")
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => line.split("\t"))
  const registered = new Set<string>()
  for (const [file, api, firstArg, owner, reason, extra] of rows) {
    expect(extra).toBeUndefined()
    expect(["engine-fixed", "execution-host", "metadata"]).toContain(owner!)
    expect(reason?.trim()).toBeTruthy()
    const key = signatureOf({ file: file!, api: api!, firstArg: firstArg! })
    expect(registered.has(key), key).toBe(false)
    registered.add(key)
  }
  expect(
    [...actual].filter((key) => !registered.has(key)),
    "unregistered filesystem operations",
  ).toEqual([])
  expect(
    [...registered].filter((key) => !actual.has(key)),
    "stale filesystem operations",
  ).toEqual([])
  // The same census with one actual entry removed must reject it.
  const first = actual.values().next().value!
  registered.delete(first)
  expect([...actual].filter((key) => !registered.has(key))).toEqual([first])
})
