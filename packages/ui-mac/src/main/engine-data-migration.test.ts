import { expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import ts from "typescript"
import { migrateEngineData } from "./engine-data-migration"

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
}, 120_000)

// Integration: OPENCODE_DB changes only the database destination, not the independent history root.
test("explicit database preserves non-DB history without importing either SQLite database", async () => {
  const root = mkdtempSync(join(tmpdir(), "engine-data-explicit-"))
  const sourceData = join(root, "source")
  const targetData = join(root, "target")
  const directories = ["artifacts", "plan", "snapshot", "tool-output", "shell", "codepuppy-tool-policy", "plugin-data"]
  try {
    for (const name of directories) {
      mkdirSync(join(sourceData, name), { recursive: true })
      writeFileSync(join(sourceData, name, "sentinel"), name)
    }
    // Opaque sentinels deliberately cannot open as SQLite: explicit mode must never inspect them.
    writeFileSync(join(sourceData, "opencode.db"), "source database sentinel")
    writeFileSync(join(sourceData, "opencode-next.db"), "source next database sentinel")
    const targetDatabase = join(root, "explicit.db")
    writeFileSync(targetDatabase, "user-selected database sentinel")
    let preflights = 0
    const input = { userData: join(root, "user"), environment: "dev" as const, sourceDatabase: join(sourceData, "opencode.db"), sourceData, targetDatabase, targetData, eligible: true, explicitDatabase: true }
    const record = await migrateEngineData(input, async () => { preflights++ })
    expect(record.outcome).toBe("explicit-database")
    expect(preflights).toBe(1)
    for (const name of directories) {
      expect(readFileSync(join(targetData, name, "sentinel"), "utf8")).toBe(name)
      expect(readFileSync(join(sourceData, name, "sentinel"), "utf8")).toBe(name)
    }
    expect(readFileSync(targetDatabase, "utf8")).toBe("user-selected database sentinel")
    expect(existsSync(join(targetData, "opencode.db"))).toBe(false)
    expect(existsSync(join(targetData, "opencode-next.db"))).toBe(false)
    writeFileSync(join(targetData, "plan", "sentinel"), "new plan")
    await migrateEngineData(input, async () => { preflights++ })
    expect(readFileSync(join(targetData, "plan", "sentinel"), "utf8")).toBe("new plan")
    expect(preflights).toBe(2)
  } finally { rmSync(root, { recursive: true, force: true }) }
})
