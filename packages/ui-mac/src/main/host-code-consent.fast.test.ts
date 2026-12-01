import { expect, test } from "bun:test"
import { randomUUID } from "node:crypto"
import { createHostCodeConsent, type HostCodeCandidate } from "./host-code-consent"

// Fast: main-owned DTOs, no third-party format or Electron globals.
test("window consent binds source project revision and generation and commits once", async () => {
  let commits = 0
  let releases = 0
  let revision = "first"
  const actions = createHostCodeConsent(async () => ({
    name: "runtime",
    sourceLabel: "source",
    revisionLabel: "fixed",
    sourceKey: "source",
    revision,
    project: "global",
    generation: 0,
    consentRequired: true,
    commit: async () => {
      commits++
      return { packageId: "local:runtime", enabled: true }
    },
    release: () => {
      releases++
    },
  }))
  const request = {
    action: "install" as const,
    ref: { kind: "candidate" as const, candidateId: "candidate" },
    scope: { kind: "global" as const },
  }
  const preview = await actions.preview(1, request)
  if (!preview.ok) throw Error(preview.code)
  const input = { previewId: preview.value.previewId, requestId: randomUUID() }
  expect(await actions.confirm(2, input)).toEqual({ ok: false, code: "unknown-preview" })
  expect(commits).toBe(0)
  expect(await actions.confirm(1, input)).toMatchObject({ ok: true })
  expect(await actions.confirm(1, { ...input, requestId: randomUUID() })).toMatchObject({ ok: true })
  expect(commits).toBe(1)
  const next = await actions.preview(1, request)
  if (!next.ok) throw Error(next.code)
  revision = "changed"
  expect(await actions.confirm(1, { previewId: next.value.previewId, requestId: randomUUID() })).toEqual({
    ok: false,
    code: "revision-changed",
  })
  expect(commits).toBe(1)
  expect(releases).toBe(4)
})

test.each(["sourceKey", "project", "generation"] as const)(
  "confirmation rejects changed %s without committing",
  async (field) => {
    let changed = false
    const actions = createHostCodeConsent(
      async () =>
        ({
          name: "runtime",
          sourceLabel: "source",
          revisionLabel: "fixed",
          sourceKey: "source",
          revision: "same",
          project: "global",
          generation: 0,
          consentRequired: true,
          ...(changed ? { [field]: field === "generation" ? 1 : "changed" } : {}),
          commit: async () => {
            throw Error("must not commit")
          },
          release() {},
        }) as HostCodeCandidate,
    )
    const preview = await actions.preview(1, {
      action: "enable",
      ref: { kind: "installed", packageId: "local:runtime", scopeKey: "" },
      scope: { kind: "global" },
    })
    if (!preview.ok) throw Error(preview.code)
    changed = true
    expect(await actions.confirm(1, { previewId: preview.value.previewId, requestId: randomUUID() })).toEqual({
      ok: false,
      code: field === "sourceKey" ? "source-changed" : field === "project" ? "project-changed" : "revision-changed",
    })
  },
)

test("a new preview and destroyed window revoke unconsumed previews", async () => {
  let released = 0
  const actions = createHostCodeConsent(async () => ({
    name: "runtime",
    sourceLabel: "source",
    revisionLabel: "fixed",
    sourceKey: "source",
    revision: "same",
    project: "global",
    generation: 0,
    consentRequired: true,
    commit: async () => ({ packageId: "local:runtime", enabled: true }),
    release() {
      released++
    },
  }))
  const request = {
    action: "install" as const,
    ref: { kind: "candidate" as const, candidateId: "candidate" },
    scope: { kind: "global" as const },
  }
  const first = await actions.preview(1, request)
  await actions.preview(1, request)
  if (!first.ok) throw Error(first.code)
  expect(await actions.confirm(1, { previewId: first.value.previewId, requestId: randomUUID() })).toEqual({
    ok: false,
    code: "unknown-preview",
  })
  actions.dispose(1)
  expect(released).toBe(2)
})
