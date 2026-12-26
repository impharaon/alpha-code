// cloud-tools.test.ts —— #1897(ADR-055)原生云工具的 ext 一侧:生产的 createCloudTools / subscribeCloudRuns 经生产的
// createHubBridge,main 那一端由 cloud-main.harness 替(按生产消息形状答)。S2 / S3 与回流的三态答复都在这里。
import { afterEach, describe, expect, test } from "bun:test"
import { cloudToolRequestSchema } from "@codepuppy/contracts-consumer"
import { CLOUD_NATIVE_TOOLS, type CloudToolFailureV1 } from "../../schema/src/codepuppy-cloud-tools"
import { installFakeCloudMain, type FakeCloudMain } from "./cloud-main.harness"
import { BRIDGE_TIMEOUT_MS, CLOUD_RUN_METADATA_KEY, cloudFailureGuidance, cloudToolError, createCloudTools, subscribeCloudRuns } from "./cloud-tools"
import { processState } from "./plugin"

let main: FakeCloudMain | undefined
afterEach(() => main?.restore())

const location = { location: { directory: "/work/project" } } as never
const ctx = () => ({ sessionID: "ses_1", agent: "build", id: "call_1", messageID: "msg_1", signal: new AbortController().signal, progress: async () => {} }) as never
const tools = () => createCloudTools(processState().hubBridge, location)
const byName = (name: string) => tools().find((tool) => tool.name === name)!
const settle = () => new Promise((resolve) => setTimeout(resolve, 0))
const failureOf = async (run: Promise<unknown>) => {
  const error = await run.then(() => undefined, (cause: unknown) => cause)
  expect(error).toBeDefined()
  return failureBody((error as { message: string }).message)
}
/** 失败正文 = 一行指引 + 一行 CloudToolFailureV1 JSON(`#1897` 第 3 层)。 */
const failureBody = (message: string) => {
  const [guidance, json, ...rest] = message.split("\n")
  expect(rest).toEqual([])
  expect(guidance).not.toContain("{")
  return JSON.parse(json!) as Record<string, unknown>
}
const SAMPLE_INPUT: Record<string, unknown> = {
  cloud_web_search: { query: "q" },
  cloud_web_fetch: { url: "https://example.invalid/" },
  cloud_decide: { state: "text", questions: { q1: { type: "noul", instructions: "is it?" } } },
  cloud_image_generate: { prompt: "a cat" },
  cloud_account_status: {},
  cloud_dispatch: { autonomy: "pipeline", kind: "research", input: { question: "q" } },
  cloud_status: { job_id: "job_1" },
  cloud_cancel: { job_id: "job_1" },
}

describe("registration", () => {
  test("eight bridge tools, all out of Code Mode; vision and video come from their own modules; request schemas are the platform contract's", () => {
    main = installFakeCloudMain("ready")
    const list = tools()
    expect(list.map((tool) => tool.name).sort()).toEqual(
      CLOUD_NATIVE_TOOLS.filter((name) => name !== "cloud_vision" && name !== "cloud_video_understand").slice().sort(),
    )
    for (const tool of list) expect(tool.options).toEqual({ codemode: false })
    const search = byName("cloud_web_search").input as { properties: Record<string, unknown>; required: string[]; additionalProperties: boolean }
    const contract = cloudToolRequestSchema("WebSearchRequestV1") as typeof search
    expect(Object.keys(search.properties)).toEqual(Object.keys(contract.properties))
    expect([search.required, search.additionalProperties]).toEqual([contract.required, contract.additionalProperties])
    const generate = byName("cloud_image_generate").input as { properties: Record<string, unknown> }
    expect(Object.keys(generate.properties).sort()).toEqual(["output_path", "prompt"])
  })
})

describe("AC-08 S3 / S2 — the pushed access state decides, without an engine restart", () => {
  test("logged-out or recovering ⇒ every bridge tool fails not-authenticated with next codepuppy_access, and nothing reaches main", async () => {
    main = installFakeCloudMain("logged-out")
    await processState().hubBridge.refreshCloudAccess()
    for (const tool of tools()) {
      const failure = await failureOf(Promise.resolve(tool.execute(SAMPLE_INPUT[tool.name], ctx())))
      expect([tool.name, failure.code, failure.next]).toEqual([tool.name, "not-authenticated", "codepuppy_access"])
    }
    main.setAccess("recovering")
    await settle()
    expect((await failureOf(Promise.resolve(byName("cloud_status").execute({ job_id: "job_1" }, ctx())))).code).toBe("not-authenticated")
    expect(main.calls).toHaveLength(0)
  })

  test("logged-out → ready push ⇒ the same tool instance's next call goes to main and returns its answer", async () => {
    main = installFakeCloudMain("logged-out")
    await processState().hubBridge.refreshCloudAccess()
    const search = byName("cloud_web_search")
    await failureOf(Promise.resolve(search.execute({ query: "q" }, ctx())))
    main.answer(() => ({ ok: true, output: { query: "q", provider: "tavily", results: [] } }))
    main.setAccess("ready")
    await settle()
    const result = (await search.execute({ query: "q" }, ctx())) as { content: string }
    expect(JSON.parse(result.content)).toEqual({ query: "q", provider: "tavily", results: [] })
    expect(main.calls.map((call) => [call.tool, call.input, call.call])).toEqual([
      ["cloud_web_search", { query: "q" }, { directory: "/work/project", sessionID: "ses_1", agent: "build", callID: "call_1", messageID: "msg_1" }],
    ])
  })
})

describe("AC-02 N2 — slow tools are not cut off by the bridge's 20 s default", () => {
  test("image generation waits longer than main's own 180 s budget; every tool waits at least its main budget", () => {
    expect(BRIDGE_TIMEOUT_MS.cloud_image_generate).toBeGreaterThan(180_000)
    for (const name of ["cloud_web_search", "cloud_web_fetch", "cloud_decide"] as const) expect(BRIDGE_TIMEOUT_MS[name]).toBeGreaterThan(90_000)
    for (const name of ["cloud_account_status", "cloud_dispatch", "cloud_status", "cloud_cancel"] as const) expect(BRIDGE_TIMEOUT_MS[name]).toBeGreaterThan(15_000)
  })
})

describe("failures stay CloudToolFailureV1", () => {
  test("main's failure is thrown verbatim (code, request_id, next) and also rides in metadata for the card", async () => {
    main = installFakeCloudMain("ready")
    const failure = { ok: false as const, code: "account_allowance_exhausted", message: "no allowance left", request_id: "req_42", next: "cloud_account_status" as const }
    main.answer(() => ({ ok: false, status: 402, failure }))
    const error = await Promise.resolve(byName("cloud_dispatch").execute(SAMPLE_INPUT.cloud_dispatch, ctx())).then(() => undefined, (cause: unknown) => cause)
    expect(failureBody((error as { message: string }).message)).toEqual(failure)
    expect((error as { metadata?: Record<string, unknown> }).metadata).toEqual({ codepuppyCloudFailure: failure })
  })

  // `#1897` AC-09(ADR-005 第 3 层):每种失败的第一行点名边界、说不要原样重试、给出下一步;下一步与 `next` 一致。
  test("the first line names the boundary, says not to retry unchanged, and names the next step that matches next", () => {
    const cases: Array<[CloudToolFailureV1, string, string]> = [
      [{ ok: false, code: "not-authenticated", message: "x", next: "codepuppy_access" }, "codepuppy_access", "Do not retry it unchanged"],
      [{ ok: false, code: "account_allowance_exhausted", message: "x", next: "cloud_account_status" }, "cloud_account_status", "Do not retry it unchanged"],
      [{ ok: false, code: "invalid-input", message: "x", next: "none" }, "tell the user", "Do not retry it unchanged"],
      [{ ok: false, code: "upstream_unavailable", message: "x", next: "none", retryable: true }, "tell the user", "not in a loop"],
    ]
    for (const [failure, step, retry] of cases) {
      const line = cloudFailureGuidance(failure)
      expect(line, failure.code).toContain(`The Code Puppy cloud did not run this call (${failure.code})`)
      expect(line, failure.code).toContain(step)
      expect(line, failure.code).toContain(retry)
      expect(line, failure.code).not.toContain("{")
      expect(cloudToolError(failure).message.split("\n")).toEqual([line, JSON.stringify(failure)])
    }
  })

  test("I-46: paid-unsaved, ran-result-lost, outcome-unknown and account-changed never claim 'did not run', and retryable never invents 'retry once'", async () => {
    const paidUnsaved: CloudToolFailureV1 = {
      ok: false,
      code: "disk",
      message: "the image was generated and charged, but not saved: disk full; the cloud keeps it as art_1",
      certainty: "charged-unsaved",
      retryable: false,
      request_id: "req_img_1",
      next: "none",
    }
    const paidAccountChanged: CloudToolFailureV1 = {
      ok: false,
      code: "account-changed",
      message: "the image was generated and charged, but not saved here because the account changed; the cloud keeps it as art_2",
      certainty: "charged-unsaved",
      retryable: false,
      request_id: "req_img_2",
      next: "codepuppy_access",
    }
    const resultLost: CloudToolFailureV1 = {
      ok: false,
      code: "result-lost",
      message: "the cloud ran this call, but its answer was lost",
      certainty: "ran-result-lost",
      retryable: false,
      request_id: "req_search_1",
      next: "none",
    }
    const outcomeUnknown: CloudToolFailureV1 = {
      ok: false,
      code: "outcome-unknown",
      message: "the cloud did not answer and may have run and charged this call. Its outcome cannot be looked up and it is not sent again; ask the user to check the account's usage before asking for it anew",
      certainty: "outcome-unknown",
      retryable: false,
      request_id: "req_dec_1",
      next: "none",
    }
    const accountChanged: CloudToolFailureV1 = {
      ok: false,
      code: "account-changed",
      message: "the account changed while the call was on its way",
      certainty: "outcome-unknown",
      retryable: false,
      request_id: "req_acct_1",
      next: "codepuppy_access",
    }
    const bridgeTimeout: CloudToolFailureV1 = {
      ok: false,
      code: "cloud-bridge-timeout",
      message: "timed out waiting for main",
      certainty: "outcome-unknown",
      next: "none",
    }

    for (const failure of [paidUnsaved, paidAccountChanged, resultLost, outcomeUnknown, accountChanged, bridgeTimeout]) {
      const line = cloudFailureGuidance(failure)
      expect(line, failure.code).not.toContain("did not run this call")
      expect(line, failure.code).toContain("Do not retry it unchanged")
      expect(line, failure.code).not.toContain("{")
    }
    expect(cloudFailureGuidance(paidUnsaved)).toContain("already ran and charged")
    expect(cloudFailureGuidance(paidUnsaved)).toContain("not saved")
    expect(cloudFailureGuidance(paidAccountChanged)).toContain("already ran and charged")
    expect(cloudFailureGuidance(paidAccountChanged)).toContain("codepuppy_access")
    expect(cloudFailureGuidance(resultLost)).toContain("already ran")
    expect(cloudFailureGuidance(resultLost)).toContain("answer was lost")
    expect(cloudFailureGuidance(outcomeUnknown)).toContain("unknown")
    expect(cloudFailureGuidance(bridgeTimeout)).toContain("unknown")
    expect(cloudFailureGuidance(accountChanged)).toContain("unknown")
    expect(cloudFailureGuidance(accountChanged)).toContain("codepuppy_access")

    const temporary = cloudFailureGuidance({ ok: false, code: "rate-limited", message: "slow down", retryable: true, next: "none" })
    expect(temporary).not.toContain("retry once")
    expect(temporary).toContain("not in a loop")
    expect(temporary).toContain("tell the user")

    // End-to-end tool call counting requests & effects when paid-unsaved or result-lost returns from main
    main = installFakeCloudMain("ready")
    let effects = 0
    main.answer(() => {
      effects += 1
      return { ok: false, failure: paidUnsaved }
    })
    const err = await Promise.resolve(byName("cloud_image_generate").execute({ prompt: "a cat" }, ctx())).then(
      () => undefined,
      (cause: unknown) => cause as { message: string },
    )
    expect([main.calls.length, effects]).toEqual([1, 1])
    expect(err?.message.split("\n")[0]).not.toContain("did not run this call")
    expect(err?.message.split("\n")[0]).toContain("already ran and charged")
  })

  test("I-46: cloudFailureGuidance reads wire certainty directly instead of guessing from message wording", async () => {
    const opaqueCharged: CloudToolFailureV1 = {
      ok: false,
      code: "disk",
      message: "ENOSPC",
      certainty: "charged-unsaved",
      retryable: false,
      request_id: "req_c1",
      next: "none",
    }
    const unreadable2xx: CloudToolFailureV1 = {
      ok: false,
      code: "contract-incompatible",
      message: "the cloud answer does not match its contract",
      certainty: "ran-result-lost",
      retryable: false,
      request_id: "req_c2",
      next: "none",
    }
    const unknownWithCustomCode: CloudToolFailureV1 = {
      ok: false,
      code: "custom-code",
      message: "no answer",
      certainty: "outcome-unknown",
      retryable: false,
      request_id: "req_c3",
      next: "none",
    }

    expect(cloudFailureGuidance(opaqueCharged)).toContain("already ran and charged")
    expect(cloudFailureGuidance(opaqueCharged)).not.toContain("did not run this call")
    expect(cloudFailureGuidance(unreadable2xx)).toContain("already ran")
    expect(cloudFailureGuidance(unreadable2xx)).not.toContain("did not run this call")
    expect(cloudFailureGuidance(unknownWithCustomCode)).toContain("unknown")
    expect(cloudFailureGuidance(unknownWithCustomCode)).not.toContain("did not run this call")

    // Also verify `certainty` crosses the real bridge parser (`parseCloudOutbound` / `isCloudToolFailure`) intact.
    main = installFakeCloudMain("ready")
    main.answer(() => ({ ok: false, failure: unreadable2xx }))
    const err = await Promise.resolve(byName("cloud_web_search").execute({ query: "q" }, ctx())).then(
      () => undefined,
      (cause: unknown) => cause as { message: string },
    )
    expect(err?.message.split("\n")[0]).toContain("already ran")
    expect(err?.message.split("\n")[0]).not.toContain("did not run this call")
    expect(failureBody(err!.message)).toEqual(unreadable2xx)
  })
})

describe("AC-02 N5 — run return into the originating session", () => {
  const run = { directory: "/work/project", sessionID: "ses_1", runId: "job_7", dir: "/work/project/.codepuppy/runs/job_7/artifacts", files: ["report.md"] }
  const sessionApi = (stored: Array<{ metadata?: Record<string, unknown> }>, missing = false) => {
    const synthetic: unknown[] = []
    return {
      synthetic,
      context: {
        location: { directory: "/work/project" },
        session: {
          context: async () => {
            if (missing) throw Object.assign(new Error("gone"), { _tag: "SessionNotFoundError" })
            return stored
          },
          synthetic: async (input: { metadata?: Record<string, unknown> }) => {
            synthetic.push(input)
            stored.push({ metadata: input.metadata })
            return input
          },
        },
      } as never,
    }
  }
  const admissions = (target: FakeCloudMain) =>
    target.sent.filter((message) => (message as { type?: string }).type === "codepuppy.cloud.run-admission")

  test("admitted once with the run mark; a repeated push is recognised and not posted twice", async () => {
    main = installFakeCloudMain("ready")
    const api = sessionApi([])
    const stop = subscribeCloudRuns(api.context, processState().hubBridge)
    main.runReady(run)
    await settle()
    await settle()
    main.runReady(run)
    await settle()
    await settle()
    stop()
    expect(api.synthetic).toHaveLength(1)
    expect(api.synthetic[0]).toMatchObject({
      sessionID: "ses_1",
      delivery: "queue",
      resume: true,
      metadata: { [CLOUD_RUN_METADATA_KEY]: { runId: "job_7", dir: run.dir, files: ["report.md"] } },
    })
    expect(String((api.synthetic[0] as { text: string }).text)).toContain("/work/project/.codepuppy/runs/job_7/artifacts/report.md")
    expect(admissions(main).map((message) => (message as { status: string }).status)).toEqual(["admitted", "admitted"])
  })

  test("session gone ⇒ missing (main stops); another directory ⇒ elsewhere (main keeps it)", async () => {
    main = installFakeCloudMain("ready")
    const gone = sessionApi([], true)
    const stop = subscribeCloudRuns(gone.context, processState().hubBridge)
    main.runReady(run)
    await settle()
    await settle()
    main.runReady({ ...run, directory: "/other", runId: "job_8" })
    await settle()
    await settle()
    stop()
    expect(gone.synthetic).toHaveLength(0)
    expect(admissions(main).map((message) => [(message as { runId: string }).runId, (message as { status: string }).status])).toEqual([
      ["job_7", "missing"],
      ["job_8", "elsewhere"],
    ])
  })
})
