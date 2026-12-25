// cloud-native-tools.test.ts —— #1897(ADR-055;计划 N1–N4、N6、N7)主进程的原生云工具执行面。
// 生产的 createCloudNativeTools + 生产的请求适配(viaMainCloudHttp)+ 生产的 MainCloudHttpClient + 生产的产物下载
// (downloadArtifactToFile,真 SHA-256 校验);只有网络那一端是记录请求的 fetch。响应样例是生产者已发布的字节,
// 没有发布样例的四个同步结果用契约分级测试里同一份最小值(那里先过生产者自己的严格 schema)。
import { afterAll, beforeEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { isContractIncompatibleError } from "@codepuppy/contracts-consumer"
import type { CloudCallRequest, CloudCallTool } from "../../../ext/host/shared/cloud-native-bridge"
import { createCloudNativeTools, viaMainCloudHttp } from "./cloud-native-tools"
import { downloadArtifactToFile } from "./codepuppy-artifact-download"
import { createMainCloudHttpClient } from "./main-cloud-http-client"

const PLATFORM = "https://platform.test"
const CLOUD = "https://cloud.test"
const producer = (name: string) =>
  Bun.file(path.join(import.meta.dir, "../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer", name))
    .json()
    .then((file: { value: unknown }) => file.value)

const PNG = Buffer.from("png-bytes-for-test")
const PNG_SHA = createHash("sha256").update(PNG).digest("hex")
const ARTIFACT_ID = `art_tool_image_generate_${"0".repeat(32)}`
const imageResult = (sha = PNG_SHA) => ({
  provider: "openai",
  model: "gpt-image-2.5-flare",
  width: 1024,
  height: 1024,
  image_count: 1,
  reservation_id: "res_fixture",
  input_tokens: 10,
  output_tokens: 20,
  artifacts: [
    {
      schemaVersion: 1,
      id: ARTIFACT_ID,
      source: "cloud",
      name: "image.png",
      size: PNG.length,
      claimedMime: "image/png",
      detectedMime: "image/png",
      sha256: sha,
      trust: "platform",
      role: "primary",
      contentRef: { kind: "http-stream", url: `/v1/cloud/artifacts/${ARTIFACT_ID}/content`, auth: "bearer" },
      verification: { status: "verified" },
      provenance: { producer: "tool", tool: "image_generate" },
    },
  ],
})

type Wire = { method: string; url: string; authorization: string | null; requestId: string | null; body?: unknown }
let wire: Wire[] = []
let routes: Record<string, (request: Request) => Response | Promise<Response>> = {}
let access: "ready" | "recovering" | "logged-out" = "ready"
let tracked: unknown[] = []
const roots: string[] = []
afterAll(() => roots.forEach((root) => fs.rmSync(root, { recursive: true, force: true })))

const fetchImpl = (async (input: string | URL | Request, init?: RequestInit) => {
  const request = new Request(input, init)
  const url = new URL(request.url)
  const text = request.method === "GET" ? "" : await request.text()
  wire.push({
    method: request.method,
    url: `${url.origin}${url.pathname}${url.search}`,
    authorization: request.headers.get("authorization"),
    requestId: request.headers.get("x-request-id"),
    ...(text ? { body: JSON.parse(text) } : {}),
  })
  const route = routes[`${request.method} ${url.origin}${url.pathname}`]
  if (!route) return Response.json({ error: { code: "not_found", message: "no route" } }, { status: 404 })
  return route(request)
}) as typeof fetch

const client = createMainCloudHttpClient({
  fetch: fetchImpl,
  accessToken: (purpose) => `tok-${purpose}`,
  archiveToken: () => undefined,
  refreshTokens: async () => ({ outcome: "failed", generation: 0 }) as never,
  authIdentityEpoch: () => 1,
  isContractIncompatibleError,
  reportContractFailure: () => {},
  warn: () => {},
})
const tools = createCloudNativeTools({
  access: () => access,
  endpoints: () => ({ platform: PLATFORM, cloud: CLOUD }),
  request: viaMainCloudHttp(() => client),
  download: (input, finalize) => downloadArtifactToFile(input, { token: "tok-artifact.read", base: CLOUD, fetchImpl, finalize }),
  track: (input) => void tracked.push(input),
  runArtifactPath: (directory, runId, name) => path.join(directory, ".codepuppy", "runs", runId, "artifacts", name),
  log: () => {},
})

let project = ""
let seq = 0
/** 一条 sidecar 连接;宿主(hub-view)用该连接的 post 作身份。 */
const connection = {}
const request = (tool: CloudCallTool, input: unknown, id: number): CloudCallRequest => ({
  type: "codepuppy.cloud.call",
  id,
  tool,
  input,
  call: { directory: project, sessionID: "ses_1", agent: "build", callID: "call_1", messageID: "msg_1" },
})
const call = (tool: CloudCallTool, input: unknown) => tools.call(request(tool, input, ++seq), connection)
const listFiles = (root: string): string[] =>
  fs.existsSync(root)
    ? fs.readdirSync(root, { withFileTypes: true }).flatMap((entry) => (entry.isDirectory() ? listFiles(path.join(root, entry.name)) : [path.join(root, entry.name)]))
    : []

beforeEach(() => {
  wire = []
  tracked = []
  access = "ready"
  project = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-native-cloud-")))
  roots.push(project)
  routes = {
    [`POST ${PLATFORM}/v1/tools/web_search`]: () => Response.json({ query: "q", provider: "tavily", results: [{ title: "t", url: "https://example.com", snippet: "s" }] }),
    [`POST ${PLATFORM}/v1/tools/web_fetch`]: () => Response.json({ url: "https://example.com", status: 200, content_type: "text/html", content: "<p>x</p>" }),
    [`POST ${PLATFORM}/v1/tools/vision`]: () => Response.json({ text: "a cat", model: "qwen", fallback_used: false, usage: { prompt_tokens: 1, completion_tokens: 1 } }),
    [`POST ${PLATFORM}/v1/tools/decide`]: () => Response.json({ model: "jev", answers: { q1: { type: "noul", noul: 0.5 } } }),
    [`POST ${PLATFORM}/v1/tools/image_generate`]: () => Response.json(imageResult()),
    [`GET ${CLOUD}/v1/cloud/artifacts/${ARTIFACT_ID}/content`]: () => new Response(PNG, { headers: { "content-type": "image/png" } }),
    [`GET ${CLOUD}/v1/cloud/account-status`]: async () => Response.json(await producer("account-status.json")),
    [`POST ${CLOUD}/v1/cloud/jobs`]: async () => Response.json(await producer("cloud-job-accepted.json"), { status: 202 }),
  }
})

describe("AC-02 N1 — every sync tool is one main-process request with its own purpose-scoped bearer", () => {
  test("web search, web fetch, vision, decide, account status and image generation each reach their route once", async () => {
    const cases: Array<[CloudCallTool, unknown, string, string, string]> = [
      ["cloud_web_search", { query: "q" }, "POST", `${PLATFORM}/v1/tools/web_search`, "tok-model.invoke"],
      ["cloud_web_fetch", { url: "https://example.com" }, "POST", `${PLATFORM}/v1/tools/web_fetch`, "tok-model.invoke"],
      ["cloud_vision", { image: Buffer.from("x").toString("base64"), mime: "image/png" }, "POST", `${PLATFORM}/v1/tools/vision`, "tok-model.invoke"],
      ["cloud_decide", { state: "text", questions: { q1: { type: "noul", instructions: "is it?" } } }, "POST", `${PLATFORM}/v1/tools/decide`, "tok-model.invoke"],
      ["cloud_account_status", { task: "research" }, "GET", `${CLOUD}/v1/cloud/account-status?task=research`, "tok-account.read"],
    ]
    for (const [tool, input, method, url, bearer] of cases) {
      wire = []
      const reply = await call(tool, input)
      expect([tool, reply.ok]).toEqual([tool, true])
      expect(wire.map((item) => [item.method, item.url, item.authorization])).toEqual([[method, url, `Bearer ${bearer}`]])
      expect(wire[0]!.requestId).toMatch(/\S/)
      if (method === "POST") expect(wire[0]!.body).toEqual(input)
    }
    wire = []
    expect((await call("cloud_image_generate", { prompt: "a cat" })).ok).toBe(true)
    expect(wire.map((item) => [item.method, item.url, item.authorization])).toEqual([
      ["POST", `${PLATFORM}/v1/tools/image_generate`, "Bearer tok-model.invoke"],
      ["GET", `${CLOUD}/v1/cloud/artifacts/${ARTIFACT_ID}/content`, "Bearer tok-artifact.read"],
    ])
    expect(wire[0]!.body).toEqual({ prompt: "a cat" })
  })

  test("an input the platform contract rejects never leaves the app", async () => {
    const reply = await call("cloud_web_search", { query: "q", extra: true })
    expect(reply).toMatchObject({ ok: false, failure: { code: "invalid-input" } })
    expect(wire).toEqual([])
  })

  test("not signed in or still recovering ⇒ not-authenticated with next codepuppy_access, nothing sent", async () => {
    for (const state of ["logged-out", "recovering"] as const) {
      access = state
      expect(await call("cloud_status", { job_id: "job_1" })).toMatchObject({ ok: false, failure: { code: "not-authenticated", next: "codepuppy_access" } })
    }
    expect(wire).toEqual([])
  })
})

describe("AC-02 N2 — cancelling the tool call aborts the main-process request", () => {
  test("cancel(id) aborts the in-flight fetch and the call settles as a failure", async () => {
    let aborted = false
    routes[`POST ${PLATFORM}/v1/tools/web_search`] = (request) =>
      new Promise<Response>((_resolve, reject) =>
        request.signal.addEventListener("abort", () => {
          aborted = true
          reject(request.signal.reason)
        }),
      )
    const id = seq + 1
    const pending = call("cloud_web_search", { query: "slow" })
    await Bun.sleep(5)
    tools.cancel(id, connection)
    const reply = await Promise.race([pending, Bun.sleep(30_000).then(() => "hung" as const)])
    expect(reply).not.toBe("hung")
    expect((reply as { ok: boolean }).ok).toBe(false)
    expect(aborted).toBe(true)
  })

  test("two sidecars each with an id 1 call in flight: cancelling one connection's id 1 leaves the other's running", async () => {
    // 交互 / 自动化两台 sidecar 的请求号各自从 1 起;只按号记的在途表会让一台的取消打断另一台。
    const aborted: string[] = []
    const release: Array<() => void> = []
    routes[`POST ${PLATFORM}/v1/tools/web_search`] = (incoming) => {
      // 请求体已被上面的 fetchImpl 读进 wire;按到达顺序取它的 query。
      const query = (wire.at(-1)?.body as { query: string }).query
      return new Promise<Response>((resolve, reject) => {
        incoming.signal.addEventListener("abort", () => {
          aborted.push(query)
          reject(incoming.signal.reason)
        })
        release.push(() => resolve(Response.json({ query, provider: "tavily", results: [] })))
      })
    }
    const interactive = {}
    const automation = {}
    const first = tools.call(request("cloud_web_search", { query: "interactive" }, 1), interactive)
    const second = tools.call(request("cloud_web_search", { query: "automation" }, 1), automation)
    await Bun.sleep(5)
    tools.cancel(1, interactive)
    const cancelled = await Promise.race([first, Bun.sleep(30_000).then(() => "hung" as const)])
    expect(cancelled).toMatchObject({ id: 1, ok: false })
    expect(aborted).toEqual(["interactive"])
    for (const resolve of release) resolve()
    const kept = await Promise.race([second, Bun.sleep(30_000).then(() => "hung" as const)])
    expect(kept).toMatchObject({ id: 1, ok: true, output: { query: "automation" } })
    expect(aborted).toEqual(["interactive"])
  })
})

describe("AC-10 N3 — the generated image lands verified, atomically, inside the project", () => {
  test("default path under .codepuppy/runs/<artifact id>/artifacts and an output_path both hold the descriptor's bytes", async () => {
    const first = await call("cloud_image_generate", { prompt: "a cat" })
    const saved = path.join(project, ".codepuppy", "runs", ARTIFACT_ID, "artifacts", "image.png")
    expect(first).toMatchObject({ ok: true, output: { saved_path: saved, width: 1024, height: 1024, sha256: PNG_SHA } })
    expect(createHash("sha256").update(fs.readFileSync(saved)).digest("hex")).toBe(PNG_SHA)
    const second = await call("cloud_image_generate", { prompt: "a cat", output_path: "assets/cat.png" })
    expect(second).toMatchObject({ ok: true, output: { saved_path: path.join(project, "assets", "cat.png"), sha256: PNG_SHA } })
    expect(fs.readFileSync(path.join(project, "assets", "cat.png"))).toEqual(PNG)
  })

  test("`..`, an absolute path and a symlink that escapes the project are refused before any request", async () => {
    const outside = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-native-outside-"))
    roots.push(outside)
    fs.symlinkSync(outside, path.join(project, "escape"))
    for (const output_path of ["../cat.png", path.join(outside, "cat.png"), "escape/cat.png"])
      expect(await call("cloud_image_generate", { prompt: "a cat", output_path })).toMatchObject({ ok: false, failure: { code: "output-path-outside-project" } })
    expect(wire).toEqual([])
    expect(fs.readdirSync(outside)).toEqual([])
  })

  // R1 Major 1(AC-10、D-18):远端生图要等几十秒,出界检查只在请求前做一次不够 —— 等待期间项目里的目录可以被换成指向项目外的链接。
  const swapForOutsideLink = (outside: string) => {
    fs.rmSync(path.join(project, "assets"), { recursive: true, force: true })
    fs.symlinkSync(outside, path.join(project, "assets"))
  }
  test("R1 Major 1: the folder is swapped for an outside symlink during the generate request ⇒ refused before any byte is fetched or written", async () => {
    const outside = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-native-outside-"))
    roots.push(outside)
    fs.mkdirSync(path.join(project, "assets"))
    routes[`POST ${PLATFORM}/v1/tools/image_generate`] = () => {
      swapForOutsideLink(outside)
      return Response.json(imageResult())
    }
    expect(await call("cloud_image_generate", { prompt: "a cat", output_path: "assets/cat.png" })).toMatchObject({ ok: false, failure: { code: "output-path-outside-project", next: "none" } })
    expect(fs.readdirSync(outside)).toEqual([])
    expect(wire.map((item) => item.url)).toEqual([`${PLATFORM}/v1/tools/image_generate`])
  })

  test("R1 Major 1: the folder is swapped while the bytes download ⇒ refused at the final rename; no image and no temporary file is left outside", async () => {
    const outside = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-native-outside-"))
    roots.push(outside)
    fs.mkdirSync(path.join(project, "assets"))
    routes[`GET ${CLOUD}/v1/cloud/artifacts/${ARTIFACT_ID}/content`] = () => {
      swapForOutsideLink(outside)
      return new Response(PNG, { headers: { "content-type": "image/png" } })
    }
    expect(await call("cloud_image_generate", { prompt: "a cat", output_path: "assets/cat.png" })).toMatchObject({ ok: false, failure: { code: "output-path-outside-project" } })
    expect(fs.readdirSync(outside)).toEqual([])
  })

  test("R1 Major 1 control: the same folder left alone ⇒ the image lands", async () => {
    fs.mkdirSync(path.join(project, "assets"))
    expect(await call("cloud_image_generate", { prompt: "a cat", output_path: "assets/cat.png" })).toMatchObject({ ok: true, output: { sha256: PNG_SHA } })
  })

  test("a digest mismatch leaves neither the target nor a temporary file", async () => {
    routes[`POST ${PLATFORM}/v1/tools/image_generate`] = () => Response.json(imageResult("b".repeat(64)))
    const reply = await call("cloud_image_generate", { prompt: "a cat", output_path: "assets/cat.png" })
    expect(reply.ok).toBe(false)
    expect(listFiles(project)).toEqual([])
  })
})

describe("AC-02 N4 / AC-10 N7 — dispatch", () => {
  test("an accepted job is tracked at once with its originating session; main writes the idempotency key", async () => {
    const reply = await call("cloud_dispatch", { autonomy: "pipeline", kind: "research", input: { question: "q" } })
    const accepted = (await producer("cloud-job-accepted.json")) as { job_id: string }
    expect(reply).toMatchObject({ ok: true, output: { job_id: accepted.job_id } })
    expect(wire.map((item) => [item.method, item.url, item.authorization])).toEqual([["POST", `${CLOUD}/v1/cloud/jobs`, "Bearer tok-cloud.dispatch"]])
    expect(wire[0]!.body).toMatchObject({ schema_version: 1, autonomy: "pipeline", kind: "research", artifact_policy: { delivery: "descriptor_only" } })
    expect((wire[0]!.body as { idempotency_key?: unknown }).idempotency_key).toEqual(expect.any(String))
    expect(tracked).toEqual([{ directory: project, runId: accepted.job_id, origin: { sessionID: "ses_1", messageID: "msg_1", partID: "call_1" } }])
  })

  test("the retired asynchronous image-generation kind is refused by name and never sent", async () => {
    expect(await call("cloud_dispatch", { autonomy: "pipeline", kind: "image-generation", input: { prompt: "x" } })).toMatchObject({
      ok: false,
      failure: { code: "image_generation_is_sync" },
    })
    expect(wire).toEqual([])
    expect(tracked).toEqual([])
  })
})

describe("AC-09 N6 — the platform's code and request id reach the model unchanged", () => {
  test("402 account_allowance_exhausted and account_wallet_insufficient keep code, message and request_id, and point at cloud_account_status", async () => {
    for (const code of ["account_allowance_exhausted", "account_wallet_insufficient"]) {
      routes[`POST ${PLATFORM}/v1/tools/web_search`] = () =>
        Response.json({ error: { code, message: `no ${code}`, request_id: "req_42", retryable: false } }, { status: 402 })
      const reply = await call("cloud_web_search", { query: "q" })
      expect(reply).toEqual({
        type: "codepuppy.cloud.call.reply",
        id: seq,
        ok: false,
        status: 402,
        failure: { ok: false, code, message: `no ${code}`, next: "cloud_account_status", retryable: false, request_id: "req_42" },
      })
    }
  })
})
