import { expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

function matchingClose(source: string, openBraceIndex: number): number {
  let depth = 0
  let quote: string | null = null
  let escaped = false
  let templateExpr = 0
  for (let i = openBraceIndex; i < source.length; i++) {
    const c = source[i]!
    if (quote) {
      if (escaped) {
        escaped = false
        continue
      }
      if (c === "\\") {
        escaped = true
        continue
      }
      if (quote === "`" && c === "$" && source[i + 1] === "{") {
        templateExpr++
        i++
        continue
      }
      if (templateExpr > 0) {
        if (c === "{") templateExpr++
        else if (c === "}") templateExpr--
        continue
      }
      if (c === quote) quote = null
      continue
    }
    if (c === '"' || c === "'" || c === "`") {
      quote = c
      continue
    }
    if (c === "/" && source[i + 1] === "/") {
      const nl = source.indexOf("\n", i)
      if (nl < 0) break
      i = nl
      continue
    }
    if (c === "/" && source[i + 1] === "*") {
      const end = source.indexOf("*/", i)
      if (end < 0) break
      i = end + 1
      continue
    }
    if (c === "{") depth++
    else if (c === "}") {
      depth--
      if (depth === 0) return i
    }
  }
  return -1
}

function bracedIfBodies(source: string, header: string): Array<{ body: string; close: number }> {
  const bodies: Array<{ body: string; close: number }> = []
  let from = 0
  while (true) {
    const at = source.indexOf(header, from)
    if (at < 0) return bodies
    let j = at + header.length
    while (j < source.length && /\s/.test(source[j]!)) j++
    if (source[j] === "{") {
      const close = matchingClose(source, j)
      if (close > j) bodies.push({ body: source.slice(j + 1, close), close })
    }
    from = at + header.length
  }
}

test("index.ts calls runBootDanglingSweep outside every TEST_ONBOARDING skip", () => {
  const source = readFileSync(join(import.meta.dir, "index.ts"), "utf8")
  const skipBodies = bracedIfBodies(source, "if (!TEST_ONBOARDING)")
  expect(skipBodies.length).toBeGreaterThan(0)

  expect(source).not.toContain("reconcileEngineConfigTruth")
  expect(source).not.toContain("reconcileDesiredStateAtBoot")

  const mustStaySkipped = [
    "reconcilePreinstalledPackages",
  ]
  // #1994:启动导入弹窗退役,不得回到启动路径。
  expect(source).not.toContain("runGlobalEcosystemGate")
  for (const symbol of mustStaySkipped) {
    expect(
      skipBodies.some((block) => block.body.includes(symbol)),
      `${symbol} must remain inside if (!TEST_ONBOARDING)`,
    ).toBe(true)
  }

  for (const block of skipBodies) {
    expect(block.body.includes("initializePackagesStore")).toBe(false)
    expect(block.body.includes("runBootDanglingSweep")).toBe(false)
    expect(block.body.includes('phase: "boot"')).toBe(false)
  }

  const calls = source.match(/runBootDanglingSweep\s*\(/g) ?? []
  expect(calls).toHaveLength(1)
  const bootCall = source.indexOf("runBootDanglingSweep(")
  const firstFork = source.indexOf("spawnLocalServer(")
  expect(bootCall).toBeGreaterThan(-1)
  expect(firstFork).toBeGreaterThan(bootCall)

  const factorySkip = skipBodies.find((block) => block.body.includes("reconcilePreinstalledPackages"))
  expect(factorySkip).toBeDefined()
  expect(bootCall).toBeGreaterThan(factorySkip!.close)
})

test("OPENCODE_TEST_ONBOARDING exits before modal on boot enforcement gap (REQ-053 A2)", () => {
  const source = readFileSync(join(import.meta.dir, "index.ts"), "utf8")
  const gap = source.indexOf("if (bootEnforcementGap)")
  expect(gap).toBeGreaterThan(-1)
  const body = source.slice(source.indexOf("{", gap) + 1, matchingClose(source, source.indexOf("{", gap)))
  expect(body).toContain("if (!TEST_ONBOARDING) dialog.showErrorBox")
  expect(body.indexOf("app.exit(1)")).toBeGreaterThan(body.indexOf("dialog.showErrorBox"))
  expect(body).toContain("return")

})

// Wiring layer: the production boot catch must not terminate unrelated app features.
test("package ledger initialization failure logs degraded mode and continues startup", () => {
  const source = readFileSync(join(import.meta.dir, "index.ts"), "utf8")
  const initialize = source.indexOf('initializePackagesStore(app.getPath("userData")')
  expect(initialize).toBeGreaterThan(0)
  const catchStart = source.indexOf("catch (cause)", initialize)
  const brace = source.indexOf("{", catchStart)
  const body = source.slice(brace + 1, matchingClose(source, brace))
  expect(body).toContain("logger.error")
  expect(body).not.toMatch(/app\.exit\s*\(|\breturn\b|\bthrow\b/)
  expect(source.indexOf("initEndpoints(", brace)).toBeGreaterThan(brace)
})
