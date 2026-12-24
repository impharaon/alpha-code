import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { configureMainEngineStorage } from "../../test-component/codepuppy-bootstrap-fixture"
import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { parse } from "jsonc-parser"
import { runBootDanglingSweep } from "./boot-dangling-sweep"

const ENV_KEYS = [
  "CODEPUPPY_GLOBAL_DIR",
  "CODEPUPPY_OPENCODE_HOME",
  "OPENCODE_CONFIG_DIR",
  "OPENCODE_TEST_ONBOARDING",
] as const

let temporary = ""
let userData = ""
let codepuppyGlobal = ""
let engineData = ""
const saved: Record<string, string | undefined> = {}

beforeEach(() => {
  ENV_KEYS.forEach((key) => (saved[key] = process.env[key]))
  temporary = realpathSync(mkdtempSync(join(tmpdir(), "codepuppy-boot-sweep-")))
  userData = join(temporary, "user-data")
  codepuppyGlobal = join(temporary, "codepuppy-global")
  engineData = join(temporary, "engine-data")
  ;[userData, codepuppyGlobal, engineData, join(temporary, "opencode-home"), join(temporary, "xdg")].forEach((directory) =>
    mkdirSync(directory, { recursive: true }),
  )
  process.env.CODEPUPPY_GLOBAL_DIR = codepuppyGlobal
  process.env.CODEPUPPY_OPENCODE_HOME = join(temporary, "opencode-home")
  process.env.OPENCODE_CONFIG_DIR = join(temporary, "xdg")
  configureMainEngineStorage(userData, join(temporary, "xdg"))
})

afterEach(() => {
  ENV_KEYS.forEach((key) => {
    if (saved[key] === undefined) delete process.env[key]
    else process.env[key] = saved[key]
  })
  rmSync(temporary, { recursive: true, force: true })
})

test("OPENCODE_TEST_ONBOARDING=1 still strips confirmed-absent guarded {file:} refs at boot", () => {
  process.env.OPENCODE_TEST_ONBOARDING = "1"
  const gone = join(layoutPaths(userData).mcpSecrets, "demo", "GONE")
  const target = layoutPaths(userData).config
  mkdirSync(dirname(gone), { recursive: true })
  writeFileSync(
    target,
    `{
  "mcp": {
    "demo": {
      "type": "local",
      "environment": {
        "TOKEN": ${JSON.stringify(`{file:${gone}}`)}
      }
    }
  }
}\n`,
  )

  const result = runBootDanglingSweep({
    userDataPath: userData,
    engineDataPath: engineData,
    homeDir: temporary,
  })

  const parsed = parse(readFileSync(target, "utf8")) as {
    mcp: { demo: { environment: Record<string, unknown> } }
  }
  expect(parsed.mcp.demo.environment).toEqual({})
  expect(result.outcome.stripped).toHaveLength(1)
  expect(result.enforcementGap).toEqual([])
})

test("boot enforcement gap from an unparseable dangling-shaped config still surfaces", () => {
  process.env.OPENCODE_TEST_ONBOARDING = "1"
  const target = layoutPaths(userData).config
  writeFileSync(target, `{ "plugin": ["/abs/gone.js"], `)

  const errors: string[] = []
  const result = runBootDanglingSweep({
    userDataPath: userData,
    engineDataPath: engineData,
    homeDir: temporary,
    log: { error: (message) => errors.push(message) },
  })

  expect(result.outcome.stripped).toEqual([])
  expect(result.enforcementGap).toHaveLength(1)
  expect(errors.some((line) => line.includes("boot enforcement gap"))).toBe(true)
})
