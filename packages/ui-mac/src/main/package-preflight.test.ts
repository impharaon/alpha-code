import { expect, test } from "bun:test"
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { Entry } from "../shared/host-extension-package-contract/plugin-package"
import { missingPackagePrograms } from "./package-preflight"

const mcp = (...command: string[]) => ({ kind: "mcp", transport: "stdio", command: command.map(part => [part]) }) as unknown as Entry
const lsp = (command: string) => ({ kind: "lsp", server: { command: [command] } }) as unknown as Entry

test("a package's docker, bunx and language-server programs are reported when this computer lacks them, and only those", async () => {
  const directory = mkdtempSync(join(tmpdir(), "preflight-path-"))
  try {
    const environment = { PATH: directory }
    const entries = [mcp("docker", "run", "-i", "ghcr.io/example/server"), mcp("bunx", "example-mcp"), lsp("example-language-server")]
    expect(await missingPackagePrograms(entries, environment)).toEqual(["docker", "bunx", "example-language-server"])
    for (const program of ["docker", "example-language-server"]) {
      writeFileSync(join(directory, program), "#!/bin/sh\n")
      chmodSync(join(directory, program), 0o755)
    }
    expect(await missingPackagePrograms(entries, environment)).toEqual(["bunx"])
  } finally { rmSync(directory, { recursive: true, force: true }) }
})

test("programs the app's own runners supply, remote connectors and unresolved command parts are never reported", async () => {
  const empty = mkdtempSync(join(tmpdir(), "preflight-empty-"))
  try {
    const entries = [mcp("npx", "-y", "example-mcp"), mcp("uvx", "example-mcp"), { kind: "mcp", transport: "http" }, { kind: "mcp", transport: "stdio", command: [[{ option: "launcher" }]] }, { kind: "skill" }] as unknown as Entry[]
    expect(await missingPackagePrograms(entries, { PATH: empty })).toEqual([])
  } finally { rmSync(empty, { recursive: true, force: true }) }
})

test("bundled npx and uvx runners remain available with dynamic plugin, setting and secret arguments", async () => {
  const entries = ["npx", "uvx"].flatMap(program => [
    { binding: "pluginRoot" }, { option: "launcher" }, { secret: "api-key" },
  ].map(binding => ({ kind: "mcp", transport: "stdio", command: [[program], ["example-mcp"], [binding]] }))) as unknown as Entry[]
  expect(await missingPackagePrograms(entries, { PATH: "" })).toEqual([])
})

test("absolute executable paths work without PATH and absent or nonexecutable files are missing", async () => {
  const directory = mkdtempSync(join(tmpdir(), "preflight-absolute-"))
  try {
    const program = join(directory, "python3")
    writeFileSync(program, "#!/bin/sh\n")
    chmodSync(program, 0o755)
    expect(await missingPackagePrograms([mcp(program), lsp(program)], { PATH: "" })).toEqual([])
    chmodSync(program, 0o644)
    expect(await missingPackagePrograms([mcp(program)], { PATH: "" })).toEqual([program])
    expect(await missingPackagePrograms([mcp(join(directory, "absent"))], { PATH: "" })).toEqual([join(directory, "absent")])
  } finally { rmSync(directory, { recursive: true, force: true }) }
})
