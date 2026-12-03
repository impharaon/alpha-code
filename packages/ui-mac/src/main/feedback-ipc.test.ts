import { expect, test } from "bun:test"
import { mockElectron } from "../../test-component/electron-mock"
import { createMainCloudHttpClient } from "./main-cloud-http-client"

const handlers = new Map<string, (event: unknown, input: unknown) => Promise<unknown>>()
mockElectron(() => ({ ipcMain: { handle: (channel: string, handler: (event: unknown, input: unknown) => Promise<unknown>) => handlers.set(channel, handler) } }))
const { registerFeedbackIpcHandlers } = await import("./feedback-ipc")

test("feedback IPC submits the web endpoint's public JSON contract through the cloud client", async () => {
  const sent: { url: string; init?: RequestInit }[] = []
  let response = Response.json({ ok: true }, { status: 201 })
  let fail = false
  const client = createMainCloudHttpClient({
    fetch: (async (input, init) => { sent.push({ url: String(input), init }); if (fail) throw new TypeError("fetch failed"); return response }) as typeof fetch,
    accessToken: () => "must-not-send", archiveToken: () => "must-not-send", refreshTokens: async () => ({ outcome: "failed" as const, generation: 0 }),
    authIdentityEpoch: () => 0, isContractIncompatibleError: () => false, reportContractFailure: () => {}, warn: () => {}, requestId: () => "feedback-request",
  })
  registerFeedbackIpcHandlers(client, () => "https://web.feedback.test")
  // alpha-web@c93a207 tests/user-reports.test.mjs positive sample; response from app/api/feedback/route.ts.
  const input = { category: "ux", body: "登录后应用没反应" }
  const submit = handlers.get("feedback-submit")!
  expect(await submit(null, input)).toEqual({ ok: true })
  expect(sent[0]!.url).toBe("https://web.feedback.test/api/feedback")
  expect(sent[0]!.init?.method).toBe("POST")
  expect(JSON.parse(String(sent[0]!.init?.body))).toEqual(input)
  const headers = new Headers(sent[0]!.init?.headers)
  expect(headers.get("content-type")).toBe("application/json")
  expect(headers.get("x-request-id")).toBe("feedback-request")
  expect(headers.has("authorization")).toBe(false)
  response = Response.json({ error: "rate_limited" }, { status: 429 })
  expect(await submit(null, input)).toEqual({ error: "http-429", status: 429 })
  expect(sent).toHaveLength(2)
  fail = true
  expect(await submit(null, input)).toMatchObject({ error: "network" })
  expect(sent).toHaveLength(3)
})
