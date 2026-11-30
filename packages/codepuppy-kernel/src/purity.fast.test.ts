import { expect, test } from "bun:test"

test("kernel sources never import Node, Electron or OpenCode modules", async () => {
  // Include type-only imports and re-exports, which Bun's runtime import scanner removes.
  const forbidden = /\b(?:from\s*|import\s*(?:\(\s*)?|require\s*\(\s*)["'](?:node:[^"']*|electron(?:\/[^"']*)?|@opencode\/[^"']*)["']/g
  for (const source of ['import type { Stats } from "node:fs"', 'import("electron")', 'export { api } from "@opencode/api"'])
    expect(source.match(forbidden)).not.toBeNull()
  const files = [...new Bun.Glob("**/*.ts").scanSync(import.meta.dir)].filter(path => !path.endsWith(".test.ts"))
  expect(files.length).toBeGreaterThan(0)
  for (const path of files) expect((await Bun.file(import.meta.dir + "/" + path).text()).match(forbidden), path).toBeNull()
})
