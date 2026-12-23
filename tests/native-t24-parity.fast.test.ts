// S4-2 T24 + EP-14: the parity manifest holds on this checkout, and the verifier fails and names what is missing
// when one thing is taken from it (AC-17, AC-18). The mutations are the verifier's own, so the command and this
// suite prove the same ones.
import { describe, expect, test } from "vitest"
import {
  IPC_FAMILIES,
  SYSTEM_CALLBACKS,
  T24_MANIFEST,
  T24_MUTATIONS,
  UPSTREAM_GROUPS,
  authorityClasses,
  legacyChannels,
  legacyCommands,
  legacyEvents,
  missedMutations,
  nativeCommands,
  verifyT24Parity,
} from "../scripts/native-architecture/verify-t24-parity"
import { FRONTEND_SURFACE_MANIFEST } from "../packages/ui-mac/src/shared/frontend-surface-manifest"

const names = T24_MUTATIONS.map((mutation) => mutation.name)

describe("the manifest on this checkout", () => {
  const { ok, errors, summary } = verifyT24Parity()

  test("has no error", () => {
    expect(errors).toEqual([])
    expect(ok).toBe(true)
  })

  test("accounts for every surface, entry point, upstream group and authority", () => {
    expect(summary).toMatchObject({
      surfaces: 19,
      ipcCapabilities: 36,
      upstreamGroups: 11,
      activeAuthorities: 88,
      previouslyGapped20: { total: 20 },
      previouslyStatic59: { total: 59 },
      ep14CorrectionsVerified: true,
    })
    expect(summary.entrypoints).toBe(summary.ipcCapabilities + summary.commands + summary.systemCallbacks)
  })

  // A reader that finds nothing would let every deletion through, so the denominators are pinned to known members.
  test("reads its denominators from the live sources", () => {
    expect(legacyChannels("live")).toEqual(
      expect.arrayContaining(["auth-start", "cloud-dispatch", "settings-write", "STARTUP_TIMELINE_CHANNEL"]),
    )
    expect(legacyChannels("live").length).toBeGreaterThan(300)
    expect(legacyCommands("live")).toEqual(
      expect.arrayContaining(["session.new", "command.palette", "role:quit", "label:清除数据…"]),
    )
    expect(legacyEvents("live")).toEqual(
      expect.arrayContaining(["app:open-url", "app:second-instance", "power:resume", "app:before-quit"]),
    )
    expect(nativeCommands("live").get("SurfaceConversation")).toEqual({ id: "mode.chat", chord: "mod+1" })
    expect([...authorityClasses("report").values()].filter((name) => name === "previously-gapped")).toHaveLength(20)
  })

  test("states the boundaries the plan names", () => {
    const gap = (entries: { id: string; gap?: string }[], id: string) =>
      entries.find((entry) => entry.id === id)?.gap ?? ""
    expect(gap(T24_MANIFEST.ipc, "ipc.wallet")).toContain("WalletSession")
    expect(gap(T24_MANIFEST.ipc, "ipc.web-surface")).toMatch(/HtmlPreviewSandbox.*McpAppSandbox.*forbid\(unsafe_code\)/)
    expect(gap(T24_MANIFEST.ipc, "ipc.runner")).toContain("launchd")
    expect(gap(T24_MANIFEST.ipc, "ipc.extensions")).toContain("unserved_shell")
    expect(T24_MANIFEST.surfaces.find((entry) => entry.id === "overlay.onboarding")).toMatchObject({
      status: "justified-not-applicable",
      justification: expect.stringContaining("U-15"),
    })
  })
})

describe("the negative checks", () => {
  test("cover every surface, IPC capability, system callback and upstream group", () => {
    for (const { id } of FRONTEND_SURFACE_MANIFEST) expect(names).toContain(`surface ${id} is deleted`)
    for (const name of Object.values(IPC_FAMILIES).flat())
      expect(names).toContain(`IPC capability ipc.${name} is deleted`)
    for (const id of SYSTEM_CALLBACKS) expect(names).toContain(`system callback ${id} is deleted`)
    for (const id of UPSTREAM_GROUPS) expect(names).toContain(`upstream group ${id} is deleted`)
  })

  test.each(T24_MUTATIONS)("$name", (mutation) => {
    const manifest = structuredClone(T24_MANIFEST)
    mutation.change(manifest)
    const { ok, errors } = verifyT24Parity(manifest)
    expect(ok).toBe(false)
    expect(errors.filter((error) => error.includes(mutation.expects))).not.toEqual([])
  })

  test("a mutation the verifier lets through is reported", () => {
    expect(missedMutations([{ name: "nothing is changed", change: () => {}, expects: "surface" }])).toHaveLength(1)
  })
})
