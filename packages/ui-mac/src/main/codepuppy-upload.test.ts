import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtempSync, realpathSync, rmSync, truncateSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { CLOUD_PIPELINE_KINDS, CONTROL_ENVELOPE_MAX_BYTES } from "@codepuppy/contracts-consumer"
import type { CloudDispatchResult } from "../preload/types"
import { assertSafeUploadResult, createMainUploadService } from "./codepuppy-upload"
import { MAX_UPLOAD_BYTES, MAX_UPLOAD_FILES } from "./codepuppy-upload-manifest"

const accepted: CloudDispatchResult = {
  schema_version: 1,
  job_id: "job_upload_1",
  status: "queued",
  autonomy: "pipeline",
  kind: "code-review",
  urls: { status: "/status", events: "/events", result: "/result" },
}

const jwt = (value: unknown) =>
  `${Buffer.from("{}").toString("base64url")}.${Buffer.from(JSON.stringify(value)).toString("base64url")}.signature`

describe("main upload admission and one-shot consent", () => {
  let root = ""

  beforeEach(() => {
    root = mkdtempSync(join(tmpdir(), "codepuppy-upload-service-"))
  })

  afterEach(() => rmSync(root, { recursive: true, force: true }))

  test("non-sensitive explicit files dispatch silently and never request issuance", async () => {
    writeFileSync(join(root, "clean.ts"), "export const answer = 42\n")
    const calls = { issue: 0, dispatch: 0 }
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async () => { calls.issue++; return "unused" },
      dispatch: async () => { calls.dispatch++; return accepted },
      log: () => {},
      id: () => "manifest-clean",
    })
    const result = await service.prepare(
      1,
      { kind: "code-review" },
      { projectDirectory: root, files: [join(root, "clean.ts")] },
    )
    expect(result).toMatchObject({ status: "sent", privacy: "clear", job: accepted, directory: realpathSync(root) })
    expect(calls).toEqual({ issue: 0, dispatch: 1 })
    expect(() => assertSafeUploadResult(result)).not.toThrow()
  })

  test("sensitive consent freezes exact scope and binds mocked alpha-web issuance response", async () => {
    const selected = join(root, "contact.txt")
    const original = "Call 13800138000。\n"
    writeFileSync(selected, original)
    const calls = { issue: 0, dispatch: 0 }
    const dispatched: Array<Parameters<Parameters<typeof createMainUploadService>[0]["dispatch"]>[0]> = []
    const now = new Date("2026-07-22T12:00:00.000Z")
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async (input) => {
        calls.issue++
        const manifest = JSON.parse(input.manifestJson) as { manifest_id: string; egress: unknown }
        return jwt({
          schema_version: 1,
          iss: "codepuppy-web",
          aud: "codepuppy-platform-upload",
          sub: "tenant-a",
          token_use: "upload_consent",
          purpose: "artifact.upload",
          scope: ["artifact.upload"],
          iat: Math.floor(now.getTime() / 1000),
          exp: Math.floor(now.getTime() / 1000) + 300,
          jti: "consent-1",
          manifest_id: manifest.manifest_id,
          manifest_sha256: input.manifestSha256,
          egress: manifest.egress,
        })
      },
      dispatch: async (input) => { calls.dispatch++; dispatched.push(input); return accepted },
      log: () => {},
      now: () => now,
      id: () => "manifest-sensitive",
    })

    const prepared = await service.prepare(
      7,
      { kind: "code-review" },
      { projectDirectory: root, files: [selected] },
    )
    expect(prepared).toMatchObject({ status: "consent-required", preview: { fileCount: 1 } })
    expect(calls).toEqual({ issue: 0, dispatch: 0 })
    writeFileSync(selected, "expanded after preview: hi@example.com\n")
    if (prepared.status !== "consent-required") throw new Error("expected consent")
    expect(await service.confirm(8, prepared.requestId)).toEqual({ status: "failed", error: "upload-selection-invalid" })
    expect(calls).toEqual({ issue: 0, dispatch: 0 })
    const confirmed = await service.confirm(7, prepared.requestId)
    expect(confirmed).toMatchObject({ status: "sent", privacy: "confirmed", job: accepted })
    expect(calls).toEqual({ issue: 1, dispatch: 1 })
    expect(dispatched[0]?.body.upload.files).toEqual([{ path: "contact.txt", content: original }])
    expect(dispatched[0]?.uploadConsent).toContain(".")
    expect(() => assertSafeUploadResult(confirmed)).not.toThrow()
    expect(await service.confirm(7, prepared.requestId)).toEqual({ status: "failed", error: "upload-selection-invalid" })
  })

  // [#940] 派发腿的分类错误不再坍缩成 "upload-dispatch-failed":平台分类码 / unauthorized /
  // network / http-<status> 回退,原样过 IPC 到 renderer 的错误行(那是用户可观察的那一端)。
  // 两条腿各用不同字面量 —— 期望值恰好等于一个可硬编码常量的判据杀不掉写死。
  test("dispatch-leg classified errors propagate verbatim instead of collapsing to a generic code", async () => {
    writeFileSync(join(root, "clean.ts"), "export const ok = true\n")
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async () => "unused",
      dispatch: async () => ({ error: "billing_unready" }),
      log: () => {},
      id: () => "manifest-clean",
    })
    const result = await service.prepare(
      1,
      { kind: "code-review" },
      { projectDirectory: root, files: [join(root, "clean.ts")] },
    )
    expect(result).toEqual({ status: "failed", error: "billing_unready" })
    expect(() => assertSafeUploadResult(result)).not.toThrow()
  })

  test("consent-leg dispatch rejections keep their platform code through confirm", async () => {
    const selected = join(root, "contact.txt")
    writeFileSync(selected, "Call 13800138000。\n")
    const now = new Date("2026-07-22T12:00:00.000Z")
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async (input) => {
        const manifest = JSON.parse(input.manifestJson) as { manifest_id: string; egress: unknown }
        return jwt({
          schema_version: 1,
          iss: "codepuppy-web",
          aud: "codepuppy-platform-upload",
          sub: "tenant-a",
          token_use: "upload_consent",
          purpose: "artifact.upload",
          scope: ["artifact.upload"],
          iat: Math.floor(now.getTime() / 1000),
          exp: Math.floor(now.getTime() / 1000) + 300,
          jti: "consent-940",
          manifest_id: manifest.manifest_id,
          manifest_sha256: input.manifestSha256,
          egress: manifest.egress,
        })
      },
      dispatch: async () => ({ error: "upload_consent_replayed" }),
      log: () => {},
      now: () => now,
      id: () => "manifest-sensitive",
    })
    const prepared = await service.prepare(
      7,
      { kind: "code-review" },
      { projectDirectory: root, files: [selected] },
    )
    if (prepared.status !== "consent-required") throw new Error("expected consent")
    expect(await service.confirm(7, prepared.requestId)).toEqual({ status: "failed", error: "upload_consent_replayed" })
  })

  test("cancelled consent and cancelled picker semantics never issue or upload", async () => {
    writeFileSync(join(root, "contact.txt"), "hi@example.com")
    const calls = { issue: 0, dispatch: 0 }
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async () => { calls.issue++; return "unused" },
      dispatch: async () => { calls.dispatch++; return accepted },
      log: () => {},
    })
    const prepared = await service.prepare(
      2,
      { kind: "code-review" },
      { projectDirectory: root, files: [join(root, "contact.txt")] },
    )
    if (prepared.status !== "consent-required") throw new Error("expected consent")
    expect(service.cancel(2, prepared.requestId)).toEqual({ status: "cancelled" })
    expect(calls).toEqual({ issue: 0, dispatch: 0 })
  })

  test("manifest exceeding 256 files or 100 MiB total or 256 KiB control envelope fails closed before issuance", async () => {
    const small = join(root, "small.txt")
    const huge = join(root, "huge.txt")
    const control = join(root, "control.txt")
    writeFileSync(small, "plain")
    writeFileSync(huge, "")
    truncateSync(huge, MAX_UPLOAD_BYTES + 1)
    writeFileSync(control, "x".repeat(CONTROL_ENVELOPE_MAX_BYTES))
    const calls = { issue: 0, dispatch: 0 }
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async () => { calls.issue++; return "unused" },
      dispatch: async () => { calls.dispatch++; return accepted },
      log: () => {},
    })
    expect(
      await service.prepare(
        1,
        { kind: "code-review" },
        { projectDirectory: root, files: Array.from({ length: MAX_UPLOAD_FILES + 1 }, () => small) },
      ),
    ).toEqual({ status: "failed", error: "upload-file-limit" })
    expect(
      await service.prepare(1, { kind: "code-review" }, { projectDirectory: root, files: [huge] }),
    ).toEqual({ status: "failed", error: "upload-size-limit" })
    expect(
      await service.prepare(1, { kind: "code-review" }, { projectDirectory: root, files: [control] }),
    ).toEqual({ status: "failed", error: "upload-control-limit" })
    expect(calls).toEqual({ issue: 0, dispatch: 0 })
  })

  test("wrong manifest binding fails closed and error logging contains only a stable code", async () => {
    const selected = join(root, "contact.txt")
    writeFileSync(selected, "hi@example.com")
    const logs: string[] = []
    let dispatches = 0
    const service = createMainUploadService({
      identity: () => ({ accessToken: "secret-token", tenantId: "tenant-a" }),
      issue: async (input) => {
        const manifest = JSON.parse(input.manifestJson) as { manifest_id: string; egress: unknown }
        return jwt({
          schema_version: 1,
          iss: "codepuppy-web",
          aud: "codepuppy-platform-upload",
          sub: "tenant-a",
          token_use: "upload_consent",
          purpose: "artifact.upload",
          scope: ["artifact.upload"],
          iat: 1,
          exp: 9999999999,
          jti: "wrong-binding",
          manifest_id: manifest.manifest_id,
          manifest_sha256: "0".repeat(64),
          egress: manifest.egress,
        })
      },
      dispatch: async () => { dispatches++; return accepted },
      log: (message) => logs.push(message),
    })
    const prepared = await service.prepare(1, { kind: "code-review" }, { projectDirectory: root, files: [selected] })
    if (prepared.status !== "consent-required") throw new Error("expected consent")
    expect(await service.confirm(1, prepared.requestId)).toEqual({ status: "failed", error: "upload-consent-invalid" })
    expect(dispatches).toBe(0)
    expect(logs).toEqual(["[codepuppy-upload] failed code=upload-consent-invalid"])
    expect(logs.join(" ")).not.toContain("secret-token")
    expect(logs.join(" ")).not.toContain(root)
  })

  // #1895 U1:显式文件上传不再只认 code-review —— vendored 管线注册表(cloud-pipeline-registry.json)里每个
  // 非视频 kind 都走同一条准备 → 同意 → 发送,发出去的 body 里 kind 与 input 是调用方给的那一个;注册表外的
  // kind 与视频(它有自己的 prepareVideo)具名拒绝,零签发零派发。
  test("#1895 U1: every non-video registry kind prepares, consents and sends with its own kind and input", async () => {
    writeFileSync(join(root, "contact.txt"), "hi@example.com\n")
    const kinds = CLOUD_PIPELINE_KINDS.filter((kind) => kind !== "video-understanding")
    expect(kinds.length).toBeGreaterThan(1)
    for (const kind of kinds) {
      const bodies: Array<{ kind: string; input: unknown }> = []
      const service = createMainUploadService({
        identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
        issue: async (input) => {
          const manifest = JSON.parse(input.manifestJson) as { manifest_id: string; egress: unknown }
          const iat = Math.floor(Date.now() / 1000)
          return jwt({
            schema_version: 1,
            iss: "codepuppy-web",
            aud: "codepuppy-platform-upload",
            sub: "tenant-a",
            token_use: "upload_consent",
            purpose: "artifact.upload",
            scope: ["artifact.upload"],
            iat,
            exp: iat + 300,
            jti: `consent-${kind}`,
            manifest_id: manifest.manifest_id,
            manifest_sha256: input.manifestSha256,
            egress: manifest.egress,
          })
        },
        dispatch: async ({ body }) => {
          bodies.push({ kind: body.kind, input: body.input })
          return { ...accepted, kind }
        },
        log: () => {},
      })
      const input = { focus: `focus-${kind}` }
      const prepared = await service.prepare(3, { kind, input }, { projectDirectory: root, files: [join(root, "contact.txt")] })
      if (prepared.status !== "consent-required") throw new Error(`expected consent for ${kind}`)
      const sent = await service.confirm(3, prepared.requestId)
      expect(sent).toMatchObject({ status: "sent", privacy: "confirmed", job: { kind } })
      expect(bodies).toEqual([{ kind, input }])
    }
  })

  test("#1895 U1: unknown kinds and the video kind are refused by name; a non-object input is a selection error", async () => {
    writeFileSync(join(root, "clean.ts"), "export const answer = 42\n")
    const calls = { issue: 0, dispatch: 0 }
    const logs: string[] = []
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async () => { calls.issue++; return "unused" },
      dispatch: async () => { calls.dispatch++; return accepted },
      log: (line) => logs.push(line),
    })
    const selection = { projectDirectory: root, files: [join(root, "clean.ts")] }
    const refuse = (intent: unknown) => service.prepare(4, intent as Parameters<typeof service.prepare>[1], selection)
    expect(await refuse({ kind: "made-up-pipeline" })).toEqual({ status: "failed", error: "upload-kind-unsupported" })
    expect(await refuse({ kind: "video-understanding" })).toEqual({ status: "failed", error: "upload-kind-unsupported" })
    expect(await refuse(undefined)).toEqual({ status: "failed", error: "upload-kind-unsupported" })
    expect(await refuse({ kind: "docs", input: ["not", "an", "object"] })).toEqual({ status: "failed", error: "upload-selection-invalid" })
    expect(await refuse({ kind: "docs", input: "text" })).toEqual({ status: "failed", error: "upload-selection-invalid" })
    expect(calls).toEqual({ issue: 0, dispatch: 0 })
    expect(logs.filter((line) => line.includes("upload-kind-unsupported"))).toHaveLength(3)
  })

  test("#1895 U1: one pending consent per sender and kind — a second prepare cancels the first, other kinds stay", async () => {
    writeFileSync(join(root, "contact.txt"), "hi@example.com\n")
    const service = createMainUploadService({
      identity: () => ({ accessToken: "access-secret", tenantId: "tenant-a" }),
      issue: async () => "unused",
      dispatch: async () => accepted,
      log: () => {},
    })
    const selection = { projectDirectory: root, files: [join(root, "contact.txt")] }
    const first = await service.prepare(5, { kind: "docs" }, selection)
    const other = await service.prepare(5, { kind: "bugfix" }, selection)
    if (first.status !== "consent-required" || other.status !== "consent-required") throw new Error("expected consent")
    const firstWait = service.wait(first.requestId, new AbortController().signal)
    const second = await service.prepare(5, { kind: "docs" }, selection)
    if (second.status !== "consent-required") throw new Error("expected consent")
    expect(await Promise.race([firstWait, Bun.sleep(30_000).then(() => "still-pending")])).toEqual({ status: "cancelled" })
    expect(await service.confirm(5, first.requestId)).toEqual({ status: "failed", error: "upload-selection-invalid" })
    expect(service.cancel(5, other.requestId)).toEqual({ status: "cancelled" })
    expect(service.cancel(5, second.requestId)).toEqual({ status: "cancelled" })
  })

  test("upload handler runtime assertion rejects credential or manifest fields", () => {
    expect(() => assertSafeUploadResult({ status: "failed", error: "upload-consent-invalid", token: "secret" })).toThrow()
    expect(() => assertSafeUploadResult({ status: "cancelled", nested: { manifest: {} } })).toThrow()
  })
})

test("video uses the same sender and tenant bound consent state and retains the original sensitive path",async()=>{
  const {createVideoUploadSnapshot}=await import("./codepuppy-upload-manifest")
  const {fileDigest}=await import("../../../ext/resources/video-mcp/cache")
  const file=join(import.meta.dir,"fixtures/video/platform-sample.mp4")
  const snapshot=await createVideoUploadSnapshot({directory:"/project",path:file,originalPath:"/project/.ssh/recording.mp4",bytes:await Bun.file(file).size,sha256:await fileDigest(file),mime:"video/mp4"},"tenant-a")
  let tenant="tenant-a",sent=0
  const issuance = Promise.withResolvers<void>()
  let holdIssuance=false
  const issueStarted = Promise.withResolvers<void>()
  const service=createMainUploadService({identity:()=>({tenantId:tenant,accessToken:"test"}),issue:async()=>{if(holdIssuance){issueStarted.resolve();await issuance.promise};return jwt({schema_version:1,iss:"codepuppy-web",aud:"codepuppy-platform-upload",sub:"tenant-a",token_use:"upload_consent",purpose:"artifact.upload",scope:["artifact.upload"],iat:1,exp:4000000000,jti:"test",manifest_id:snapshot.manifest.manifest_id,manifest_sha256:snapshot.manifestSha256,egress:snapshot.manifest.egress})},dispatch:async()=>{throw new Error("not the text path")},log:()=>{}})
  const send=async()=>{sent++;return accepted}
  const result=await service.prepareVideo(42,snapshot,send)
  expect(result.status).toBe("consent-required");expect(sent).toBe(0)
  if(result.status !== "consent-required")throw new Error("expected privacy card")
  expect(result.preview.files[0]?.path).toContain(".ssh/recording.mp4")
  expect(await service.confirm(7,result.requestId)).toMatchObject({status:"failed",error:"upload-selection-invalid"})
  const waiting=service.wait(result.requestId,new AbortController().signal)
  expect(await service.confirm(42,result.requestId)).toMatchObject({status:"sent",privacy:"confirmed"})
  expect((await waiting).status).toBe("sent");expect(sent).toBe(1)
  const changed=await service.prepareVideo(42,snapshot,send)
  if(changed.status !== "consent-required")throw new Error("expected privacy card")
  tenant="tenant-b";expect(await service.confirm(42,changed.requestId)).toMatchObject({status:"failed",error:"not-authenticated"});expect(sent).toBe(1)
  tenant="tenant-a";holdIssuance=true
  const closing=await service.prepareVideo(42,snapshot,send)
  if(closing.status !== "consent-required")throw new Error("expected privacy card")
  const confirming=service.confirm(42,closing.requestId)
  await issueStarted.promise
  service.clear(42)
  issuance.resolve()
  expect(await confirming).toEqual({status:"cancelled"})
  expect(sent).toBe(1)
})
