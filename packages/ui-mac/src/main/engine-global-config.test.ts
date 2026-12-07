import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { afterEach, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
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

// #1994 (DESIGN-desktop-sole-authority-and-ux §4.1.1): Code Puppy never imports a standalone OpenCode configuration.
// Known-bad: the former importer copied its commands, instructions and command files into the engine root.
test("#1994 a standalone OpenCode configuration is not imported: the imported layer is empty and nothing is copied", () => {
  const input = fixture()
  put(join(input.standalone, "opencode.jsonc"), JSON.stringify({ commands: { safe: { template: "{file:./prompt.txt}" } }, instructions: [join(input.standalone, "included.md")] }))
  put(join(input.standalone, "prompt.txt"), "source prompt")
  put(join(input.standalone, "included.md"), "source instruction")
  put(join(input.standalone, "commands/custom.md"), "custom command")
  const before = readFileSync(join(input.standalone, "opencode.jsonc"), "utf8")
  const record = migrateEngineGlobalConfig(input, normalizeEngineConfigDocument)
  expect(record).toMatchObject({ outcome: "empty", source: null })
  expect(JSON.parse(readFileSync(join(input.config, "opencode.json"), "utf8"))).toEqual({})
  for (const name of ["prompt.txt", "included.md", "commands", "codepuppy-import.json"]) expect(existsSync(join(input.config, name))).toBe(false)
  expect(readFileSync(join(input.standalone, "opencode.jsonc"), "utf8")).toBe(before)
})

/** The image a Code Puppy release before ADR-053 left in its global root: an import record and the imported layer. */
function adoptedHistory(input: ReturnType<typeof fixture>, layer: unknown) {
  const adopted = join(input.globalRoot, "engine-global")
  put(join(adopted, "codepuppy-import.json"), JSON.stringify({ version: 1, importedAt: "2026-11-01T00:00:00.000Z", source: input.standalone, imported: ["opencode.json#commands"], skipped: [], rewritten: [] }))
  put(join(adopted, "opencode.json"), JSON.stringify(layer))
}

test("G4 completion and publication recovery never reimport a changed source", () => {
  const input = fixture()
  adoptedHistory(input, { commands: { sample: { template: "original" } } })
  migrateEngineGlobalConfig(input, normalizeEngineConfigDocument)
  put(join(input.globalRoot, "engine-global", "opencode.json"), JSON.stringify({ commands: { sample: { template: "source fork" } } }))
  // Crash after the atomic directory publication, immediately before its final marker.
  rmSync(migrationMarker(input.userData, "engine-config"))
  expect(migrateEngineGlobalConfig(input, normalizeEngineConfigDocument).outcome).toBe("copied")
  expect(JSON.parse(readFileSync(join(input.config, "opencode.json"), "utf8")).commands.sample.template).toBe("original")
  put(join(input.config, "user-write.md"), "new generation")
  expect(migrateEngineGlobalConfig(input, normalizeEngineConfigDocument).outcome).toBe("copied")
  expect(readFileSync(join(input.config, "user-write.md"), "utf8")).toBe("new generation")
})

test("G4 absent history publishes an empty receipt; a valid prior Code Puppy import is adopted", () => {
  const input = fixture()
  expect(migrateEngineGlobalConfig(input, normalizeEngineConfigDocument).outcome).toBe("empty")
  expect(existsSync(input.standalone)).toBe(false)
  const next = fixture()
  adoptedHistory(next, { commands: { sample: { template: "adopted" } } })
  put(join(next.standalone, "opencode.json"), "broken source must not be read")
  expect(migrateEngineGlobalConfig(next, normalizeEngineConfigDocument).outcome).toBe("copied")
  expect(JSON.parse(readFileSync(join(next.config, "opencode.json"), "utf8")).commands.sample.template).toBe("adopted")
})

// Integration: reconstruct the actual journal/staging boundary from the published image.
test("G4 resumes staged and renamed publication boundaries without rereading its source", () => {
  for (const boundary of ["staged", "renamed"] as const) {
    const input = fixture()
    adoptedHistory(input, { commands: { before: { template: "original" } } })
    migrateEngineGlobalConfig(input, normalizeEngineConfigDocument)
    rmSync(migrationMarker(input.userData, "engine-config"))
    const staging = join(input.userData, "state/migrations/engine-config/staging")
    renameSync(input.config, staging)
    if (boundary === "staged") put(join(input.config, "retained.txt"), "previous target")
    put(join(input.globalRoot, "engine-global", "opencode.json"), JSON.stringify({ commands: { after: { template: "new source" } } }))
    migrateEngineGlobalConfig(input, normalizeEngineConfigDocument)
    expect(JSON.parse(readFileSync(join(input.config, "opencode.json"), "utf8")).commands).toEqual({ before: { template: "original" } })
    expect(existsSync(migrationMarker(input.userData, "engine-config"))).toBe(true)
  }
})
