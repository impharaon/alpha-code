import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { loadCodePuppySecrets } from "./codepuppy-secrets"

// #1850:codepuppy.env 只能补普通键(ADR-009 的用户自有密钥);会让进程加载别的代码、关掉 TLS 校验或打开开发开关的名字一律不收。
const ordinary = { DEEPSEEK_API_KEY: "sk-user", EXA_API_KEY: "exa-user", OPENCODE_WEBSEARCH_PROVIDER: "exa" }
const injection = {
  NODE_OPTIONS: "--require=/tmp/p.js",
  node_options: "--require=/tmp/lower.js",
  NODE_TLS_REJECT_UNAUTHORIZED: "0",
  ELECTRON_RENDERER_URL: "http://127.0.0.1:9999",
  ELECTRON_RUN_AS_NODE: "1",
  DYLD_INSERT_LIBRARIES: "/tmp/x.dylib",
  LD_PRELOAD: "/tmp/x.so",
  CODEPUPPY_OPEN_DIR: "/tmp/x",
  CODEPUPPY_SHOT: "/tmp/shot.png",
}
const names = [...Object.keys(ordinary), ...Object.keys(injection), "CODEPUPPY_SECRETS_DISABLE", "CODEPUPPY_ENV_FILE", "ZHIPU_API_KEY"]

describe("loadCodePuppySecrets — runtime injection keys (#1850)", () => {
  let userData = ""
  const saved: Record<string, string | undefined> = {}
  beforeEach(() => {
    userData = mkdtempSync(join(tmpdir(), "codepuppy-secrets-"))
    for (const name of names) {
      saved[name] = process.env[name]
      delete process.env[name]
    }
  })
  afterEach(() => {
    for (const name of names) {
      if (saved[name] === undefined) delete process.env[name]
      else process.env[name] = saved[name]
    }
    rmSync(userData, { recursive: true, force: true })
  })

  test("codepuppy.env fills the user's own keys and refuses every injection key, naming them in the log", () => {
    const lines = [...Object.entries(ordinary), ...Object.entries(injection)].map(([key, value], index) => (index % 2 ? `export ${key}="${value}"` : `${key}=${value}`))
    writeLayerFile(layoutPaths(userData).envFile, lines.join("\n") + "\n")
    const log: string[] = []
    loadCodePuppySecrets(userData, { log: (line) => log.push(line) })
    for (const [key, value] of Object.entries(ordinary)) expect(process.env[key]).toBe(value)
    for (const key of Object.keys(injection)) expect(process.env[key]).toBeUndefined()
    expect(log.some((line) => line.includes(`Loaded ${Object.keys(ordinary).length} secret(s)`))).toBe(true)
    const refusal = log.find((line) => line.includes("runtime injection keys"))!
    for (const key of Object.keys(injection)) expect(refusal).toContain(key)
    // names only — no value reaches the log
    for (const value of ["p.js", "lower.js", "x.dylib", "x.so", "shot.png", ":9999", "--require"]) expect(refusal).not.toContain(value)
  })

  test("a $CODEPUPPY_ENV_FILE is read under the same rule", () => {
    const file = join(userData, "custom.env")
    writeFileSync(file, "NODE_OPTIONS=--inspect\nZHIPU_API_KEY=zp-user\n")
    process.env.CODEPUPPY_ENV_FILE = file
    loadCodePuppySecrets(join(userData, "no-user-data"))
    expect(process.env.ZHIPU_API_KEY).toBe("zp-user")
    expect(process.env.NODE_OPTIONS).toBeUndefined()
  })
})
