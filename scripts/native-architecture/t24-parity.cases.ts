// S4-2 T24 + EP-14: the parity manifest holds on this checkout, and the verifier fails and names what is missing
// when one thing is taken from it (AC-17, AC-18). The mutations are the verifier's own, so the command and this
// suite prove the same ones.
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import {
  IPC_FAMILIES,
  SYSTEM_CALLBACKS,
  type T24Manifest,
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
  packageErrors,
  says,
  shownOnCandidate,
  verifyT24Parity,
} from "./verify-t24-parity"
import { AUTHORITIES, type Binding, CALLBACKS, COMMANDS, IPC, SURFACES, UPSTREAM } from "./t24-bindings"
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

type Row = { id: string } & Record<string, unknown>
const SECTIONS = {
  surfaces: "surface",
  ipc: "IPC capability",
  commands: "command",
  systemCallbacks: "system callback",
  upstreamGroups: "upstream group",
  authorities: "authority",
  ep14Corrections: "EP-14 correction",
} as const
const rowsOf = (manifest: T24Manifest, section: keyof typeof SECTIONS) => manifest[section] as unknown as Row[]
/** The order of a list says nothing here. */
const same = (left: unknown, right: unknown) => {
  const plain = (value: unknown) =>
    JSON.stringify(Array.isArray(value) ? value.map((item) => JSON.stringify(item)).sort() : (value ?? null))
  return plain(left) === plain(right)
}

/** Every two of `count` rows once, in rounds in which no row is in two pairs. */
function rounds(count: number): [number, number][][] {
  const even = count + (count % 2)
  return Array.from({ length: even - 1 }, (_, round) => {
    const ring = [0, ...Array.from({ length: even - 1 }, (_, at) => 1 + ((at + round) % (even - 1)))]
    return Array.from({ length: even / 2 }, (_, at): [number, number] => [ring[at]!, ring[even - 1 - at]!]).filter(
      ([left, right]) => left < count && right < count,
    )
  })
}

describe("what stands in a row belongs to it", () => {
  // Nobody has to think of the mistake: whatever any two rows of a section can exchange is exchanged, field by field. A level below what
  // the tests of its row show is an understatement and true of both, so levels are raised instead, one by one.
  test.each(Object.keys(SECTIONS) as (keyof typeof SECTIONS)[])(
    "no two rows of %s exchange anything unnoticed",
    (section) => {
      const real = rowsOf(T24_MANIFEST, section)
      const fields = [...new Set(real.flatMap((row) => Object.keys(row)))].filter((field) => field !== "evidenceLevel")
      const unnoticed: string[] = []
      let exchanged = 0
      for (const field of fields) {
        for (const pairs of rounds(real.length)) {
          const manifest = structuredClone(T24_MANIFEST)
          const rows = rowsOf(manifest, section)
          const changed = pairs.filter(([left, right]) => {
            const [one, other] = [rows[left]!, rows[right]!]
            // Two rows that differ in nothing but their id are the same claim about either.
            if (
              same(one[field], other[field]) ||
              (field === "id" && fields.every((key) => key === "id" || same(one[key], other[key])))
            )
              return false
            const held = one[field]
            one[field] = other[field]
            other[field] = held
            for (const row of [one, other]) if (row[field] === undefined) delete row[field]
            return true
          })
          if (changed.length === 0) continue
          exchanged += changed.length
          const { errors } = verifyT24Parity(manifest)
          for (const [left, right] of changed) {
            const [one, other] = [real[left]!.id, real[right]!.id]
            if (!errors.some((error) => [one, other].some((id) => error.startsWith(`${SECTIONS[section]} ${id} `))))
              unnoticed.push(`${field} of ${one} and ${other}`)
          }
        }
      }
      expect(unnoticed).toEqual([])
      expect(exchanged).toBeGreaterThan(real.length)
    },
    120_000,
  )

  test("no row claims a level above what its tests show", () => {
    const levels = ["②", "③", "④", "⑤", "⑥", "⑦"]
    for (const section of Object.keys(SECTIONS) as (keyof typeof SECTIONS)[]) {
      const manifest = structuredClone(T24_MANIFEST)
      const rows = rowsOf(manifest, section).filter((row) => row.evidenceLevel)
      const shown = new Map(rows.map((row) => [row.id, row.evidenceLevel as string]))
      // One level up at a time, until each was refused.
      for (let round = 0; round < levels.length && shown.size; round++) {
        for (const row of rows)
          if (shown.has(row.id)) row.evidenceLevel = levels[levels.indexOf(row.evidenceLevel as string) + 1] ?? "⑧"
        const { errors } = verifyT24Parity(manifest)
        for (const { id } of rows)
          if (
            errors.some(
              (error) => error.startsWith(`${SECTIONS[section]} ${id} `) && /claims|evidence level/.test(error),
            )
          )
            shown.delete(id)
      }
      expect([...shown.keys()]).toEqual([])
    }
  })

  test("every word of a binding is said by a test its row cites", () => {
    const tables = {
      surfaces: SURFACES,
      ipc: IPC,
      commands: COMMANDS,
      systemCallbacks: CALLBACKS,
      upstreamGroups: UPSTREAM,
      authorities: AUTHORITIES,
    }
    const unused = Object.entries(tables).flatMap(([section, table]) =>
      Object.entries(table as Record<string, Binding>).flatMap(([id, { seen }]) => {
        const row = rowsOf(T24_MANIFEST, section as keyof typeof SECTIONS).find((row) => row.id === id)
        if (!row) return [`${section} ${id} is no row`]
        const tests = (row.verificationTests as string[] | undefined) ?? []
        return seen.filter((word) => !tests.some((name) => says(name, word))).map((word) => `${id}: ${word}`)
      }),
    )
    expect(unused).toEqual([])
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
    const one = { sourceCommit: "a", bundleSha256: "b0078087" }
    const rebuilt = { ...one, bundleSha256: "3086249b" }
    const ran = (status: string) => () => ({
      status,
      candidate: one,
      platforms: { "macOS-arm64": { status, candidate: one } },
    })
    expect(shownOnCandidate(journey, one, ran("passed"))).toBe("⑥")
    expect(shownOnCandidate(journey, one, ran("failed"))).toBeNull()
    expect(shownOnCandidate(journey, { ...one, sourceCommit: "b" }, ran("passed"))).toBeNull()
    expect(shownOnCandidate(program, one, ran("verified-detached-candidate"))).toBe("⑦")
    expect(shownOnCandidate(program, one, ran("unverified"))).toBeNull()
    // The same source, built again, is another package.
    expect(shownOnCandidate(journey, rebuilt, ran("passed"))).toBeNull()
    expect(shownOnCandidate(program, rebuilt, ran("verified-detached-candidate"))).toBeNull()
    // Nor does it count for what stands beside it in the same file.
    for (const other of [
      `${scenarios}/candidate_core_journey.rs`,
      `${scenarios}/candidate_core_journey.rs::another_test`,
      `${scenarios}/candidate_runtime_benchmarks.rs::a_failed_look_at_the_sockets_is_an_error_and_not_zero`,
      `${scenarios}/hc05_full_journey.rs::one_user_goes_from_the_first_start_to_a_scheduled_run`,
      "scripts/native-package/verify-candidate.ts::another",
    ])
      expect(shownOnCandidate(other, one, () => ({ ...ran("passed")(), raw: [{}] }))).toBeNull()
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
    const { sourceCommit, productTrees, bundleSha256 } = readiness.candidate
    const errors = (said: unknown) => verifyT24Parity(undefined, said).errors
    expect(errors({ sourceCommit, productTrees, bundleSha256 })).toEqual([])
    for (const bad of [
      undefined,
      null,
      "",
      7,
      "HEAD",
      sourceCommit.slice(0, 10),
      sourceCommit.toUpperCase(),
      `${sourceCommit}\n`,
    ]) {
      expect(errors({ sourceCommit: bad, productTrees, bundleSha256 })).toEqual([
        expect.stringContaining("candidate.sourceCommit"),
      ])
      for (const path of ["codepuppy-desktop", "packages"])
        expect(errors({ sourceCommit, bundleSha256, productTrees: { ...productTrees, [path]: bad } })).toEqual([
          expect.stringContaining(`candidate.productTrees["${path}"]`),
        ])
    }
    expect(errors({ sourceCommit, productTrees })).toEqual([expect.stringContaining("candidate.bundleSha256")])
    expect(errors({ sourceCommit })).toHaveLength(3)
    expect(errors(null)).toHaveLength(4)

    // Any commit of this checkout has trees to compare; the candidate's own is not in every clone.
    const git = (object: string) =>
      Bun.spawnSync(["git", "rev-parse", object], { cwd: import.meta.dir })
        .stdout.toString()
        .trim()
    const here = { "codepuppy-desktop": git("HEAD:codepuppy-desktop"), packages: git("HEAD:packages") }
    const head = git("HEAD")
    // No candidate was built from it, which is said as well.
    const ofTrees = (said: object) =>
      errors({ bundleSha256, ...said }).filter((error) => error.includes("productTrees"))
    expect(ofTrees({ sourceCommit: head, productTrees: here })).toEqual([])
    for (const path of ["codepuppy-desktop", "packages"])
      expect(ofTrees({ sourceCommit: head, productTrees: { ...here, [path]: "0".repeat(40) } })).toEqual([
        expect.stringMatching(
          new RegExp(`productTrees\\["${path}"\\] is 0{40}, and that of ${head} is ${here[path as keyof typeof here]}`),
        ),
      ])
    // Without the commit only the shape can be judged, and nobody has to fetch it.
    expect(ofTrees({ sourceCommit: "0".repeat(40), productTrees })).toEqual([])
  })

  test("a package built again from the same source keeps nothing that ran on the first one", () => {
    const rebuilt = "3086249b".padEnd(64, "0")
    const { errors } = verifyT24Parity(undefined, { ...readiness.candidate, bundleSha256: rebuilt })
    for (const file of ["t22-evidence.json", "t25-benchmarks.json", "g10-evidence.json"])
      expect(errors).toContainEqual(
        expect.stringMatching(new RegExp(`${file} is of the bundleSha256 b0078087\\w+, and .* speaks of ${rebuilt}`)),
      )
  })

  test("evidence of another package, platform or number under the name of the candidate is named", () => {
    const folder = "docs/verification/2026-12-22-c6-t24-t25-t26-readiness"
    const errors = (file: string, change: (facts: any) => void) =>
      packageErrors(readiness.candidate, (path) => {
        const facts = JSON.parse(readFileSync(join(import.meta.dir, "../..", path), "utf8"))
        if (path.endsWith(file)) change(facts)
        return facts
      })
    expect(errors("", () => {})).toEqual([])
    // One of the three is replaced, and the report about them is not.
    expect(errors("t25-benchmarks.json", ({ candidate }) => (candidate.bundleSha256 = "3".repeat(64)))).toEqual([
      expect.stringContaining(`${folder}/t25-benchmarks.json is of the bundleSha256 3333`),
    ])
    expect(errors("t22-evidence.json", ({ candidate }) => (candidate.sourceCommit = "3".repeat(40)))).toEqual([
      expect.stringContaining(`${folder}/t22-evidence.json is of the sourceCommit 3333`),
    ])
    expect(errors("t22-evidence.json", ({ candidate }) => (candidate.platform = "windows-x64"))).toEqual([
      "the runs of the candidate are of windows-x64 and macOS-arm64",
    ])
    // The report repeats numbers; they are the measured ones or none.
    expect(errors("readiness-report.json", ({ benchmarks }) => (benchmarks.cells[1].p50Ms.warmFrame = 5))).toEqual([
      `benchmarks.cells/1 of ${folder}/readiness-report.json is not what t25-benchmarks.json measured`,
    ])
    expect(errors("readiness-report.json", ({ benchmarks }) => benchmarks.cells.pop())).toHaveLength(2)
  })

  test("a mutation the verifier lets through is reported", () => {
    expect(missedMutations([{ name: "nothing is changed", change: () => {}, expects: "surface" }])).toHaveLength(1)
  })
})
