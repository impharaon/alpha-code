import { expect, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import ts from "typescript"

// Integration: generated upstream SQL is the real schema input, not a stand-in table format.
test("Electron SQLite backup preserves WAL tails, source boundaries and marker-last recovery", async () => {
  const root = mkdtempSync(join(tmpdir(), "engine-data-migration-"))
  try {
    const schema = ts.createSourceFile("schema.gen.ts", await Bun.file("../core/src/database/schema.gen.ts").text(), ts.ScriptTarget.Latest, true)
    const statements: string[] = []
    const visit = (node: ts.Node) => {
      if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression) && node.expression.name.text === "run" && node.arguments[0] && ts.isNoSubstitutionTemplateLiteral(node.arguments[0])) statements.push(node.arguments[0].text)
      ts.forEachChild(node, visit)
    }
    visit(schema)
    expect(statements.length).toBeGreaterThan(20)
    writeFileSync(join(root, "schema.json"), JSON.stringify(statements))
    const build = await Bun.build({ entrypoints: ["./src/main/engine-data-migration.cases.ts"], target: "node", outdir: root, packages: "bundle", external: ["electron"] })
    expect(build.success).toBe(true)
    const child = Bun.spawn(["./node_modules/.bin/electron", join(root, "engine-data-migration.cases.js"), root, join(root, "schema.json")], { env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" }, stdout: "pipe", stderr: "pipe" })
    const [stdout, stderr, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    console.log(stdout)
    expect({ exit, stderr }).toEqual({ exit: 0, stderr: "" })
    expect(stdout).toContain("PASS Case B active writer")
    expect(stdout).toContain("PASS Case A WAL remnant")
  } finally { rmSync(root, { recursive: true, force: true }) }
}, 20_000)
