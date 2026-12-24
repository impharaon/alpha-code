// Runs `./run.ts` against a provider of this process: every route, the refusal at the limit, and a provider that only fails.
//   bun scripts/native-sdk-probe/live/check.ts [part of the name of a step]
// Nothing leaves the machine and nothing is paid.
import "../isolation"
import assert from "node:assert/strict"
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { spawnSync } from "node:child_process"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { PLATFORM_KEY, sandbox } from "../managed-engine"
import { modelEndpoint, type Answer, type Seen } from "../model-endpoint"
import { PLAYS, type ROUTE_NAMES } from "../turns"
import { live } from "./run"

type Route = (typeof ROUTE_NAMES)[number]
const KEY = "only-this-check-knows-it"
process.env.PROBE_BOX = `live-check-${process.pid}`
const box = sandbox()
const folder = realpathSync(mkdtempSync(join(tmpdir(), "live-check-")))
let runs = 0

/** The wire each route speaks, answered with recordings of real providers. */
const answers = (route: Route) => (request: Seen): Answer => {
  const said = JSON.stringify(request.body.messages)
  if (said.includes("Count from 1")) return PLAYS["cancelled in the answer"](route, { turn: "", at: 0, path: "" })
  const path = /Read the file (\S+)/.exec(said)?.[1]
  return path ? PLAYS["tool and next step"](route, { turn: "tool and next step", at: request.body.messages.length > 2 && /tool_call_id|tool_result/.test(said) ? 1 : 0, path }) : PLAYS.text(route, { turn: "", at: 0, path: "" })
}
async function run(route: Route, rounds: number, { answer = answers(route), args = [], used = 0, ledger = join(folder, `rounds-${runs}.jsonl`), patience }: { answer?: (request: Seen) => Answer; args?: string[]; used?: number; ledger?: string; patience?: number } = {}) {
  const provider = await modelEndpoint(answer)
  const [profile, report, key] = ["profile", "report", "key"].map((name) => join(folder, `${name}-${runs}`)) as [string, string, string]
  runs++
  writeFileSync(key, KEY + "\n")
  if (used) writeFileSync(ledger, Array.from({ length: used }, (_, index) => `{"round":${index + 1}}\n`).join(""))
  const route_ = { platform: ["--model", "m"], byok: ["--provider", "minimax", "--model", "MiniMax-M3"], custom: ["--wire", "messages", "--model", "claude-sonnet-4-5"] }[route]
  try {
    const result = await live(["--route", route, ...route_, "--base-url", `${provider.origin}/${route}/v1`, "--rounds", String(rounds), "--profile", profile, "--ledger", ledger, "--report", report, ...(args.includes("--credential-env") ? [] : ["--credential-file", key]), ...args], { patience })
    return { ...result, seen: provider.requests, lines: existsSync(ledger) ? readFileSync(ledger, "utf8").trim().split("\n").length : 0 }
  } finally {
    provider.close()
    assert(!existsSync(profile), "the profile is gone after the run")
  }
}
const only = process.argv[2] ?? ""
const problems: string[] = []
/** Each step is run, also after one that failed. */
async function step(name: string, check: () => Promise<void>) {
  if (!name.includes(only)) return
  await check().then(() => console.log(`${name}: ok`), (error: Error) => { problems.push(name); console.log(`${name}: ${error.message.slice(0, 1500)}`) })
}

try {
  for (const route of ["platform", "byok", "custom"] as const) await step(`${route}, four rounds`, async () => {
    const { seen, rounds, ...result } = await run(route, 4)
    assert.deepEqual([result.sent, result.refused, result.lines, result.skipped, result.elsewhere, result.sdkMode, result.stepsAskedThroughTheModule], [4, 0, 4, [], [], "rust", 4])
    assert.equal(seen.length, 4)
    const path = route === "custom" ? "/custom/v1/messages" : `/${route}/v1/chat/completions`
    for (const request of seen) {
      assert.equal(request.path, path)
      assert.equal(route === "custom" ? request.headers["x-api-key"] : request.headers.authorization, route === "custom" ? KEY : `Bearer ${KEY}`)
      assert(!JSON.stringify(request).includes(PLATFORM_KEY) && !request.headers["x-live-round"], "the provider sees neither the placeholder nor the mark")
      assert(request.body.max_tokens === 256 || request.body.max_completion_tokens === 256)
    }
    assert.deepEqual(rounds.map(({ turn, attempt, round, status, toolContinuation, cancel, hungUp }) => [turn, attempt, round, status, toolContinuation, cancel, hungUp]), [
      ["text", 1, 1, 200, false, null, false], ["tool", 1, 2, 200, false, null, false], ["tool", 2, 3, 200, true, null, false], ["cancel", 1, 4, 200, false, "asked", true],
    ])
    for (const { hooks, usage, turn, finalState } of rounds) {
      assert.deepEqual(hooks.map(({ hook, status }) => [hook, status]), [["http.request", undefined], ["http.response", 200]])
      assert.equal(finalState.outcome, turn === "cancel" ? "interrupted" : "succeeded")
      if (turn === "cancel") continue
      const [provider, engine] = [usage.provider as Record<string, number>, usage.engine as { input: number; output: number; reasoning: number }]
      assert.deepEqual([engine.input, engine.output + engine.reasoning], [provider.input_tokens ?? provider.prompt_tokens, provider.output_tokens ?? provider.completion_tokens])
    }
    assert.deepEqual(rounds[2]!.finalState.tools, [{ name: "read", status: "completed" }])
    for (const file of result.reports) {
      const text = readFileSync(file, "utf8")
      for (const word of [KEY, PLATFORM_KEY, "lantern", "Reply with", "Count from", "Paris", folder]) assert(!text.includes(word), `${word} is in a report`)
    }
  })

  await step("the engine that ships", async () => {
    const official = await run("byok", 1, { args: ["--build", "native267", "--turns", "text"] })
    assert.deepEqual([official.sent, official.sdkMode, official.stepsAskedThroughTheModule], [1, "ts", null])
  })

  await step("one round as a sample, with a key from the environment", async () => {
    process.env.LIVE_CHECK_KEY = KEY
    const sample = await run("platform", 1, { args: ["--credential-env", "LIVE_CHECK_KEY"] })
    assert.deepEqual([sample.sent, sample.skipped, sample.lines, process.env.LIVE_CHECK_KEY], [1, ["tool", "cancel"], 1, undefined])
  })

  // The engine tries again by itself. Each time is a round, and at the limit it is told no and stops.
  const busy = (): Answer => ({ status: 503, headers: { "content-type": "application/json", "retry-after": "1" }, parts: ['{"error":{"type":"overloaded_error","message":"overloaded"}}'] })
  await step("a provider that only fails", async () => {
    const failing = await run("custom", 3, { answer: busy, args: ["--turns", "text,text"] })
    assert.deepEqual([failing.seen.length, failing.sent, failing.refused, failing.lines, failing.skipped], [3, 3, 1, 3, ["text"]])
    assert.deepEqual(failing.rounds.map(({ sent, status, refused }) => [sent, status, refused]), [[true, 503, undefined], [true, 503, undefined], [true, 503, undefined], [false, 400, "this run may use 3 rounds"]])
    assert.deepEqual(failing.rounds[0]!.finalState, { outcome: "failed", error: "provider.invalid-request", tools: [] })
  })
  await step("a provider that hangs up", async () => {
    const breaking = await run("platform", 2, { answer: () => ({ cut: true }), args: ["--turns", "text"] })
    assert.deepEqual([breaking.seen.length, breaking.sent, breaking.refused, breaking.lines], [2, 2, 1, 2])
  })

  await step("the refusal at the total", async () => {
    const ledger = join(folder, "shared.jsonl")
    const last = await run("byok", 10, { ledger, used: 98, answer: busy, args: ["--turns", "text"] })
    assert.deepEqual([last.seen.length, last.sent, last.lines, last.rounds.at(-1)!.refused], [2, 2, 100, "all 100 rounds are used"])
    const after = await run("platform", 4, { ledger })
    assert.deepEqual([after.seen.length, after.sent, after.lines, after.skipped], [0, 0, 100, ["text", "tool", "cancel"]])
    await assert.rejects(run("platform", 1, { args: ["--total", "101"] }), /--total is a whole number from 1 to 100/)
  })

  // A provider that says the key again puts it where it must not stay.
  await step("a key in an answer", async () => {
    await assert.rejects(run("platform", 1, { answer: () => ({ status: 401, headers: { "content-type": "application/json" }, parts: [JSON.stringify({ error: { message: `wrong key ${KEY}` } })] }) }), /the key is in/)
    assert(!existsSync(join(folder, `report-${runs - 1}`)) || !readFileSync(join(folder, `rounds-${runs - 1}.jsonl`), "utf8").includes(KEY))
  })

  await step("a ledger or a report that would go away with the profile", async () => {
    const profile = join(folder, "gone-after-the-run")
    for (const option of ["--ledger", "--report"]) for (const place of [profile, profile.toUpperCase(), join(profile, "x", "..")]) {
      const asked = [option, join(place, "deep", "rounds.jsonl")]
      let seen = 0
      for (let time = 0; time < 2; time++) await assert.rejects(run("platform", 1, { answer: (request) => { seen++; return answers("platform")(request) }, args: ["--profile", profile, ...asked, "--total", "1", "--turns", "text"] }), new RegExp(`${option} is outside of --profile`))
      assert.equal(seen, 0)
    }
  })

  await step("a ledger that goes away in the middle", async () => {
    const ledger = join(folder, "taken.jsonl")
    const cut = await run("platform", 4, { ledger, answer: (request) => { rmSync(ledger, { force: true }); return answers("platform")(request) }, args: ["--turns", "text,tool"] }).catch((error: Error) => error)
    assert(!(cut instanceof Error), String(cut))
    assert.deepEqual([cut.seen.length, cut.used, cut.reports.length, "broken" in cut && /was cut or edited/.test(cut.broken!)], [1, null, 1, true])
  })

  await step("a key where another argument belongs", async () => {
    process.env.LIVE_CHECK_KEY = ""
    const said: string[] = []
    const usual = ["--route", "platform", "--model", "m", "--rounds", "1", "--profile", join(folder, "unused"), "--ledger", join(folder, "unused.jsonl"), "--report", join(folder, "unused-report"), "--base-url", "http://127.0.0.1:1/v1"]
    for (const wrong of [["--credential-env", KEY], ["--credential-file", KEY], ["--credential-file", join(folder, KEY)], ["--credential-env", "LIVE_CHECK_KEY", KEY], [`--${KEY}`], [`--credential-env`, "LIVE_CHECK_KEY", "--base-url", KEY], ["--credential-env", "LIVE_CHECK_KEY", "--route", KEY], ["--credential-env", "LIVE_CHECK_KEY", "--rounds", KEY]])
      await live([...usual, ...wrong]).then(() => said.push("it ran"), (error: Error) => said.push(error.message))
    assert.equal(said.length, 8)
    for (const text of said) assert(text !== "it ran" && !text.includes(KEY), text)
  })

  // Longer than any single request of the check, and shorter than the engine would wait.
  await step("a provider that says nothing", async () => {
    const waiting = await run("platform", 1, { answer: () => ({ silent: true }), args: ["--turns", "text"], patience: 31_000 })
    assert.deepEqual([waiting.sent, waiting.reports.length, waiting.rounds[0]!.cancel, waiting.rounds[0]!.hungUp, waiting.rounds[0]!.finalState.outcome, "broken" in waiting], [1, 1, "too late", true, "interrupted", false])
  })

  await step("an engine that dies", async () => {
    const dead = await run("platform", 2, { answer: () => { for (const pid of spawnSync("pgrep", ["-f", `${box.path}.*driver/driver.js`], { encoding: "utf8" }).stdout.split("\n").filter(Boolean)) process.kill(Number(pid), "SIGKILL"); return { silent: true } }, args: ["--turns", "text,text"] })
    assert.deepEqual([dead.sent, dead.reports.length, "broken" in dead && /the turn text broke/.test(dead.broken!), dead.rounds[0]!.finalState.outcome], [1, 1, true, null])
  })

  if (problems.length) process.exitCode = 1
  else console.log("the command for real providers holds")
} finally {
  rmSync(folder, { recursive: true, force: true })
  rmSync(box.path, { recursive: true, force: true })
}
