import { describe, expect, test } from "bun:test"
import { decodeContract } from "@codepuppy/contracts-consumer"
import type { AutomationTask } from "../shared/automation-types"
import { cloudScheduleEnvelopeFor, cloudScheduleRegistrationFor } from "./cloud-schedule-config"
import { createCloudTools } from "../../../ext/src/cloud-tools"
import { guardCloudEnvelope } from "./cloud-envelope-guard"

const hasUploadAuthorityReference = (value: unknown) =>
  /upload[_-]?consent|manifest_sha256|consent[_-]?token|x-codepuppy-upload-consent/i.test(JSON.stringify(value))

describe("upload authority is absent from non-explicit channels", () => {
  test("schedule, native cloud tool and bounded-agent surfaces have no upload consent channel", () => {
    const task: AutomationTask = {
      id: "task-1",
      name: "Daily research",
      nlText: "daily",
      schedule: { kind: "cron", expr: "0 9 * * *" },
      target: { projectDir: "/project", agent: "codepuppy-automation" },
      prompt: "Research release notes",
      execution: "cloud",
      permissionProfile: "readonly",
      budget: { maxDurationMin: 15 },
      overlapPolicy: "skip",
      catchUpPolicy: "skip",
      notify: { system: true },
      enabled: true,
      createdAt: "2026-07-22T00:00:00.000Z",
    }
    const savedSchedule = cloudScheduleRegistrationFor(task, "0 9 * * *")
    // `#1897`(ADR-055):桌面云能力从云 MCP 定义换成 ext 的原生工具 —— 模型看得到的是这十个工具的名字、说明与入参 schema。
    const nativeTools = createCloudTools(
      { cloudAccess: () => "ready", cloudCall: async () => { throw new Error("not called") } },
      { location: { directory: "/project" } } as never,
    ).map((tool) => ({ name: tool.name, description: tool.description, input: tool.input }))
    const boundedAgent = guardCloudEnvelope({
      autonomy: "bounded-agent",
      objective: "Review the public release notes",
      capabilities: ["web_search"],
      // [#918] bounded-agent 必须显式声明工具集合(平台把「没声明」归一成零工具)。
      constraints: { allowed_tools: ["web"] },
    })

    expect(hasUploadAuthorityReference(savedSchedule)).toBe(false)
    expect(nativeTools.length).toBeGreaterThan(0)
    expect(hasUploadAuthorityReference(nativeTools)).toBe(false)
    expect(boundedAgent.ok).toBe(true)
    expect(hasUploadAuthorityReference(boundedAgent)).toBe(false)
  })

  test("renderer or agent injection of upload authority hits upload-main-gate-required", () => {
    expect(
      guardCloudEnvelope({
        autonomy: "bounded-agent",
        objective: "work",
        capabilities: [],
        upload_consent: "forged",
      }),
    ).toEqual({ ok: false, error: "upload-main-gate-required" })
    expect(
      guardCloudEnvelope({
        autonomy: "pipeline",
        kind: "code-review",
        input: { manifest: { consent_required: false } },
      }),
    ).toEqual({ ok: false, error: "upload-main-gate-required" })
  })

  test("input.diff and code-review remain grandfathered", () => {
    expect(
      guardCloudEnvelope({ autonomy: "pipeline", kind: "code-review", input: { diff: "diff --git a/a b/a\n" } }).ok,
    ).toBe(true)
  })

  // #400 / platform#255:schedule 注册端(alpha-platform lib/schedules.ts:134)用同一份
  // CloudJobRequestV1Schema 全量校验 envelope。这条判据跑的是**出货的信封构造器 × 出货的编译
  // schema**:幂等键漏掉/不合形,这里在平台部署之前就红 —— 而不是等用户保存云档自动化吃 400。
  test("the cloud-schedule registration envelope satisfies the shipped CloudJobRequestV1 wire contract", () => {
    const task: AutomationTask = {
      id: "task-2",
      name: "Daily research",
      nlText: "daily",
      schedule: { kind: "cron", expr: "0 9 * * *" },
      target: { projectDir: "/project", agent: "codepuppy-automation" },
      prompt: "Research release notes",
      execution: "cloud",
      permissionProfile: "readonly",
      budget: { maxDurationMin: 15 },
      overlapPolicy: "skip",
      catchUpPolicy: "skip",
      notify: { system: true },
      enabled: true,
      createdAt: "2026-07-22T00:00:00.000Z",
    }
    const envelope = cloudScheduleEnvelopeFor(task)
    const decoded = decodeContract("CloudJobRequestV1", envelope, "cloud-http")
    expect(decoded.idempotency_key).toMatch(/^[A-Za-z0-9._-]{8,128}$/)
    // 一次注册 = 一个意图 = 一把键;两次注册不得共享身份。
    expect(decoded.idempotency_key).not.toBe(
      decodeContract("CloudJobRequestV1", cloudScheduleEnvelopeFor(task), "cloud-http").idempotency_key,
    )
  })
})
