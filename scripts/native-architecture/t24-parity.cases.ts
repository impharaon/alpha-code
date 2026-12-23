// S4-2 T24 + EP-14: the parity manifest holds on this checkout, and the verifier fails and names what is missing
// when one thing is taken from it (AC-17, AC-18). The mutations are the verifier's own, so the command and this
// suite prove the same ones.
import { describe, expect, test } from "bun:test"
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
  missingHistory,
  nativeCommands,
  shownOnCandidate,
  verifyT24Parity,
} from "./verify-t24-parity"
import { FRONTEND_SURFACE_MANIFEST } from "../../packages/ui-mac/src/shared/frontend-surface-manifest"
import readiness from "../../docs/verification/2026-12-22-c6-t24-t25-t26-readiness/readiness-report.json"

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
    // A shallow clone does not have the commit of that report.
    const classes = authorityClasses("report")
    if (classes) expect([...classes.values()].filter((name) => name === "previously-gapped")).toHaveLength(20)
  })

  test("states the boundaries the plan names", () => {
    const gap = (entries: { id: string; gap?: string }[], id: string) =>
      entries.find((entry) => entry.id === id)?.gap ?? ""
    expect(gap(T24_MANIFEST.ipc, "ipc.wallet")).toContain("WalletSession")
    expect(gap(T24_MANIFEST.ipc, "ipc.web-surface")).toMatch(/HtmlPreviewSandbox.*McpAppSandbox.*forbid\(unsafe_code\)/)
    expect(gap(T24_MANIFEST.ipc, "ipc.runner")).toContain("launchd")
    expect(gap(T24_MANIFEST.ipc, "ipc.egress")).toContain("originalProxyEnvironment")
    expect(gap(T24_MANIFEST.ipc, "ipc.extensions")).toContain("unserved_shell")
    // Compared by value: `toMatchObject` of Bun writes a matcher into the object it is given, which is everybody's manifest.
    const onboarding = T24_MANIFEST.surfaces.find((entry) => entry.id === "overlay.onboarding")
    expect(onboarding?.status).toBe("justified-not-applicable")
    expect(onboarding?.justification).toContain("U-15")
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

  test("a run counts for the candidate it passed on and for no other", () => {
    const scenarios = "codepuppy-desktop/tests/scenarios"
    const journey = `${scenarios}/candidate_core_journey.rs::one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one`
    const program = "scripts/native-package/verify-candidate.ts::codepuppy-identity.md"
    const ran = (status: string) => () => ({
      status,
      candidate: { sourceCommit: "a" },
      platforms: { "macOS-arm64": { status, candidate: { sourceCommit: "a" } } },
    })
    expect(shownOnCandidate(journey, "a", ran("passed"))).toBe("⑥")
    expect(shownOnCandidate(journey, "a", ran("failed"))).toBeNull()
    expect(shownOnCandidate(journey, "b", ran("passed"))).toBeNull()
    expect(shownOnCandidate(program, "a", ran("verified-detached-candidate"))).toBe("⑦")
    expect(shownOnCandidate(program, "a", ran("unverified"))).toBeNull()
    // Nor does it count for what stands beside it in the same file.
    for (const other of [
      `${scenarios}/candidate_core_journey.rs`,
      `${scenarios}/candidate_core_journey.rs::another_test`,
      `${scenarios}/candidate_runtime_benchmarks.rs::a_failed_look_at_the_sockets_is_an_error_and_not_zero`,
      `${scenarios}/hc05_full_journey.rs::one_user_goes_from_the_first_start_to_a_scheduled_run`,
      "scripts/native-package/verify-candidate.ts::another",
    ])
      expect(shownOnCandidate(other, "a", () => ({ ...ran("passed")(), raw: [{}] }))).toBeNull()
  })

  test("a full clone without a commit the comparison needs is an error, and a shallow one is held to the files", () => {
    const nothing = { has: () => false, landed: () => false }
    const missing = missingHistory({ shallow: false, ...nothing })
    expect(missing).toHaveLength(2)
    expect(missingHistory({ shallow: false, has: () => false, landed: () => true })).toEqual([missing[0]!])
    expect(missingHistory({ shallow: false, has: () => true, landed: () => false })).toEqual([missing[1]!])
    expect(missingHistory({ shallow: false, has: () => true, landed: () => true })).toEqual([])
    expect(missingHistory({ shallow: true, ...nothing })).toEqual([])
    // The commit of the candidate is squashed away, so no clone is asked for it.
    const { sourceCommit } = verifyT24Parity().summary.candidate
    expect(missingHistory({ shallow: false, has: (commit) => commit !== sourceCommit, landed: () => true })).toEqual([])
  })

  test("a candidate without its commit or its trees is an error, and so are trees that are not those of the commit", () => {
    const { sourceCommit, productTrees } = readiness.candidate
    const errors = (said: unknown) => verifyT24Parity(undefined, said).errors
    expect(errors({ sourceCommit, productTrees })).toEqual([])
    for (const bad of [undefined, null, "", 7, "HEAD", sourceCommit.slice(0, 10), sourceCommit.toUpperCase(), `${sourceCommit}\n`]) {
      expect(errors({ sourceCommit: bad, productTrees })).toEqual([expect.stringContaining("candidate.sourceCommit")])
      for (const path of ["codepuppy-desktop", "packages"])
        expect(errors({ sourceCommit, productTrees: { ...productTrees, [path]: bad } })).toEqual([
          expect.stringContaining(`candidate.productTrees["${path}"]`),
        ])
    }
    expect(errors({ sourceCommit })).toHaveLength(2)
    expect(errors(null)).toHaveLength(3)

    // Any commit of this checkout has trees to compare; the candidate's own is not in every clone.
    const git = (object: string) => Bun.spawnSync(["git", "rev-parse", object], { cwd: import.meta.dir }).stdout.toString().trim()
    const here = { "codepuppy-desktop": git("HEAD:codepuppy-desktop"), packages: git("HEAD:packages") }
    const head = git("HEAD")
    expect(errors({ sourceCommit: head, productTrees: here })).toEqual([])
    for (const path of ["codepuppy-desktop", "packages"])
      expect(errors({ sourceCommit: head, productTrees: { ...here, [path]: "0".repeat(40) } })).toEqual([
        expect.stringMatching(new RegExp(`productTrees\\["${path}"\\] is 0{40}, and that of ${head} is ${here[path as keyof typeof here]}`)),
      ])
    // Without the commit only the shape can be judged, and nobody has to fetch it.
    expect(errors({ sourceCommit: "0".repeat(40), productTrees })).toEqual([])
  })

  test("a mutation the verifier lets through is reported", () => {
    expect(missedMutations([{ name: "nothing is changed", change: () => {}, expects: "surface" }])).toHaveLength(1)
  })
})
