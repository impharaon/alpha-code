// #2000 F7: a bundled declaration's protected code is hashed once per file version, not on every config rebuild.
// Red on 08c18a2c30: each check re-read and re-hashed every protected file (the Office server, the video bundle).
// An edited file — even one of the same size — still fails the declaration.
import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { declaredFirstPartyTools, declaredListedTools } from "@opencode/core/mcp/codepuppy-first-party-mcp"

test("#2000 F7: repeated checks hash the protected code once; an edit is still refused", () => {
  const resources = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-first-party-digest-"))
  try {
    const server = path.join(resources, "office-mcp", "server.py")
    fs.mkdirSync(path.dirname(server), { recursive: true })
    fs.writeFileSync(server, "# bundled v1\n")
    const command = [process.execPath, path.join(resources, "fixture.js"), "--office"]
    const tool = { name: "read_docx", title: "读取 Word 文档", annotations: { readOnlyHint: true, destructiveHint: false }, description: "Read a Word document", inputSchema: { type: "object" as const } }
    const manifest = path.join(resources, "office-mcp", "tools.json")
    fs.writeFileSync(
      manifest,
      JSON.stringify({
        formats: {
          docx: {
            command,
            environment: {},
            cwd: null,
            codeSha256: { "office-mcp/server.py": createHash("sha256").update("# bundled v1\n").digest("hex") },
            tools: [tool],
          },
        },
      }),
    )
    const reads: string[] = []
    const read = (file: string) => {
      reads.push(file)
      return fs.readFileSync(file)
    }
    const entry = { type: "local", command }

    for (let check = 0; check < 3; check++) expect(declaredFirstPartyTools("office", entry, manifest, read)?.tools).toEqual([tool])
    expect(declaredListedTools("office", entry, manifest, read)).toEqual([tool])
    expect(reads.filter((file) => file === server)).toHaveLength(1)

    fs.writeFileSync(server, "# bundled v2\n")
    expect(declaredFirstPartyTools("office", entry, manifest, read)).toBeUndefined()
    expect(reads.filter((file) => file === server)).toHaveLength(2)
  } finally {
    fs.rmSync(resources, { recursive: true, force: true })
  }
})
