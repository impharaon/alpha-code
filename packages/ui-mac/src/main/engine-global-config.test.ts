import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { afterEach, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { migrateEngineGlobalConfig } from "./engine-global-config"
import { migrationMarker } from "./sovereignty-migration"

const roots: string[] = []
afterEach(() => roots.splice(0).forEach(root => rmSync(root, { recursive: true, force: true })))
function fixture() {
  const root = mkdtempSync(join(tmpdir(), "engine-global-"))
  roots.push(root)
  return { userData: join(root, "user"), globalRoot: join(root, "state/env/dev"), config: join(root, "user/state/engine/engine-global"), standalone: join(root, "standalone"), home: root, environment: "dev" as const, factoryCommands: ["init", "review"] }
}
function put(file: string, text: string) { mkdirSync(dirname(file), { recursive: true }); writeFileSync(file, text) }

test("G4 import normalizes before allowlisting and materializes only in-source entities with rebased references", () => {
  const input = fixture()
  // Config samples use the existing core config tests' commands/instructions and legacy enabled_providers forms.
  put(join(input.standalone, "opencode.jsonc"), JSON.stringify({ enabled_providers: ["foreign"], commands: { init: { template: "must not override factory" }, safe: { template: "{file:./prompt.txt}" } }, instructions: [join(input.standalone, "included.md"), "./project.md"], plugins: ["must-not-load"] }))
  put(join(input.standalone, "prompt.txt"), "source prompt")
  put(join(input.standalone, "included.md"), "source instruction")
  put(join(input.standalone, "commands/init.md"), "factory collision")
  put(join(input.standalone, "commands/custom.md"), "custom command")
  put(join(input.home, "outside.md"), "outside sentinel")
  symlinkSync(join(input.home, "outside.md"), join(input.standalone, "commands/outside.md"))
  const before = readFileSync(join(input.standalone, "opencode.jsonc"), "utf8")
  const record = migrateEngineGlobalConfig(input, normalizeEngineConfigDocument)
  const config = JSON.parse(readFileSync(join(input.config, "opencode.json"), "utf8"))
  expect(record.outcome).toBe("copied")
  expect(config).not.toHaveProperty("policies")
  expect(config).not.toHaveProperty("providers")
  expect(config).not.toHaveProperty("plugins")
  expect(config.commands).not.toHaveProperty("init")
  expect(config.commands.safe.template).toBe("{file:./prompt.txt}")
  expect(config.instructions).toEqual([join(input.config, "included.md"), "./project.md"])
  expect(readFileSync(join(input.config, "prompt.txt"), "utf8")).toBe("source prompt")
  expect(existsSync(join(input.config, "commands/init.md"))).toBe(false)
  expect(existsSync(join(input.config, "commands/outside.md"))).toBe(false)
  expect(readFileSync(join(input.config, "commands/custom.md"), "utf8")).toBe("custom command")
  expect(readFileSync(join(input.standalone, "opencode.jsonc"), "utf8")).toBe(before)
  expect(JSON.parse(readFileSync(join(input.config, "codepuppy-import.json"), "utf8")).skipped).toContainEqual({ path: "commands/outside.md", reason: "link-outside-source" })
})

test("G4 completion and publication recovery never reimport a changed standalone source", () => {
  const input = fixture()
  put(join(input.standalone, "opencode.json"), JSON.stringify({ commands: { sample: { template: "original" } } }))
  migrateEngineGlobalConfig(input, normalizeEngineConfigDocument)
  put(join(input.standalone, "opencode.json"), JSON.stringify({ commands: { sample: { template: "source fork" } } }))
  // Crash after the atomic directory publication, immediately before its final marker.
  rmSync(migrationMarker(input.userData, "engine-config"))
  expect(migrateEngineGlobalConfig(input, normalizeEngineConfigDocument).outcome).toBe("copied")
  expect(JSON.parse(readFileSync(join(input.config, "opencode.json"), "utf8")).commands.sample.template).toBe("original")
  put(join(input.config, "user-write.md"), "new generation")
  expect(migrateEngineGlobalConfig(input, normalizeEngineConfigDocument).outcome).toBe("copied")
  expect(readFileSync(join(input.config, "user-write.md"), "utf8")).toBe("new generation")
})

test("G4 absent standalone publishes an empty receipt; a valid prior Code Puppy import is adopted", () => {
  const input = fixture()
  expect(migrateEngineGlobalConfig(input, normalizeEngineConfigDocument).outcome).toBe("empty")
  expect(existsSync(input.standalone)).toBe(false)
  const next = fixture()
  // Produce the historical import image through the same importer rather than hand-writing its record format.
  put(join(next.standalone, "opencode.json"), JSON.stringify({ commands: { sample: { template: "adopted" } } }))
  migrateEngineGlobalConfig({ ...next, config: join(next.globalRoot, "engine-global") }, normalizeEngineConfigDocument)
  rmSync(join(next.userData, "state/migrations/engine-config"), { recursive: true })
  rmSync(migrationMarker(next.userData, "engine-config"))
  put(join(next.standalone, "opencode.json"), "broken source must not be re-read")
  expect(migrateEngineGlobalConfig(next, normalizeEngineConfigDocument).outcome).toBe("copied")
  expect(JSON.parse(readFileSync(join(next.config, "opencode.json"), "utf8")).commands.sample.template).toBe("adopted")
})

// Integration: reconstruct the actual journal/staging boundary from the importer's published image.
test("G4 resumes staged and renamed publication boundaries without rereading standalone", () => {
  for (const boundary of ["staged", "renamed"] as const) {
    const input = fixture()
    put(join(input.standalone,"opencode.json"),JSON.stringify({commands:{before:{template:"original"}}}))
    migrateEngineGlobalConfig(input,normalizeEngineConfigDocument)
    rmSync(migrationMarker(input.userData,"engine-config"))
    const staging=join(input.userData,"state/migrations/engine-config/staging")
    renameSync(input.config,staging)
    if(boundary==="staged") put(join(input.config,"retained.txt"),"previous target")
    put(join(input.standalone,"opencode.json"),JSON.stringify({commands:{after:{template:"new source"}}}))
    migrateEngineGlobalConfig(input,normalizeEngineConfigDocument)
    expect(JSON.parse(readFileSync(join(input.config,"opencode.json"),"utf8")).commands).toEqual({before:{template:"original"}})
    expect(existsSync(migrationMarker(input.userData,"engine-config"))).toBe(true)
  }
})
