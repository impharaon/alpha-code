// S4-2 T24 + EP-14: the parity manifest holds on this checkout, and the verifier fails and names what is missing
// when one thing is taken from it (AC-17, AC-18). The mutations are the verifier's own, so the command and this
// suite prove the same ones.
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import {
  IPC_FAMILIES,
  NEEDED,
  SYSTEM_CALLBACKS,
  type T24Manifest,
  T24_MANIFEST,
  T24_MUTATIONS,
  UPSTREAM_GROUPS,
  authorityClasses,
  classOf,
  legacyChannels,
  legacyCommands,
  legacyEvents,
  missedMutations,
  missingHistory,
  nativeCommands,
  packageErrors,
  READINESS,
  RUNTIME,
  UPGRADE,
  says,
  shownOnCandidate,
  verifyT24Parity,
} from "./verify-t24-parity"
import { registeredTests } from "./ts-tests"
import { AUTHORITIES, type Binding, CALLBACKS, COMMANDS, IPC, SURFACES, UPSTREAM } from "./t24-bindings"
import { FRONTEND_SURFACE_MANIFEST } from "../../packages/ui-mac/src/shared/frontend-surface-manifest"

const readiness = JSON.parse(readFileSync(join(import.meta.dir, "../..", READINESS), "utf8"))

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

  // The groups and the batches are of their day; what was registered or closed after it is judged all the same.
  test("an authority of today has a class, and a later change is credited with what it brought", () => {
    if (!authorityClasses("report")) return
    expect(classOf("composer-tier-matrix")).toBe("previously-gapped")
    expect(classOf("registered-tomorrow")).toBe("other")
    const credited = (id: string, change: string) => {
      const changed = structuredClone(T24_MANIFEST)
      const row = changed.authorities.find((row) => row.id === id)!
      row.closedBy = [...(row.closedBy ?? []), change]
      return verifyT24Parity(changed).errors
    }
    expect(credited("composer-tier-matrix", "#2064")).toEqual([])
    expect(credited("unattended-run-permissions", "#2064")).toEqual(["authority unattended-run-permissions credits #2064, which added none of its symbols or tests"])
    expect(credited("composer-tier-matrix", "batch 4")).toEqual(["authority composer-tier-matrix credits batch 4, which is no pull request"])
  })

  test("states the boundaries the plan names", () => {
    const gap = (entries: { id: string; gap?: string }[], id: string) =>
      entries.find((entry) => entry.id === id)?.gap ?? ""
    expect(gap(T24_MANIFEST.ipc, "ipc.wallet")).toContain("WalletSession")
    expect(gap(T24_MANIFEST.ipc, "ipc.web-surface")).toMatch(/HtmlPreviewSandbox.*McpAppSandbox.*WebView2/)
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
const CITED = ["nativeSourceFiles", "requiredSymbols", "verificationTests"]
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
            // Each of the two has what is not its own, and one that is named does not speak for the other. Only what is cited for one
            // may support the other as well: two that share the test they are proven by, or a source.
            const silent = [one, other].filter(
              (id) => !errors.some((error) => error.startsWith(`${SECTIONS[section]} ${id} `)),
            )
            if (silent.length > (CITED.includes(field) ? 1 : 0))
              unnoticed.push(`${field} of ${one} and ${other}: nothing about ${silent.join(" and ")}`)
          }
        }
      }
      expect(unnoticed).toEqual([])
      expect(exchanged).toBeGreaterThan(real.length)
    },
    120_000,
  )

  // A list that is not there, is empty or holds nothing is an error of its row, and no crash of the verifier.
  test.each(
    Object.entries(NEEDED).flatMap(([section, fields]) =>
      fields.map((field) => [field, section as keyof typeof NEEDED] as const),
    ),
  )("no %s of %s is missing or empty unnoticed", (field, section) => {
    for (const value of [undefined, null, [], [""], [null], [{}]]) {
      const manifest = structuredClone(T24_MANIFEST)
      const rows = rowsOf(manifest, section).filter((row) => field in row)
      expect(rows.length).toBeGreaterThan(0)
      for (const row of rows) {
        if (value === undefined) delete row[field]
        else row[field] = value
      }
      const { errors } = verifyT24Parity(manifest)
      expect(rows.filter(({ id }) => !errors.some((error) => error.startsWith(`${SECTIONS[section]} ${id} `)))).toEqual(
        [],
      )
    }
  })

  // Every level on its own, so that the first one above what a row has earned is refused, and with it each one after that. A row may
  // claim less than its test shows: quitting is shown on a window, and the menu that says it never was.
  test("no row claims a level above what the test shows that it is proven by", () => {
    const levels = ["②", "③", "④", "⑤", "⑥", "⑦"]
    const [highest, understated]: string[][] = [[], []]
    for (const section of Object.keys(SECTIONS) as (keyof typeof SECTIONS)[]) {
      const claimed = rowsOf(T24_MANIFEST, section).filter((row) => row.evidenceLevel)
      const refused = levels.map((level) => {
        const manifest = structuredClone(T24_MANIFEST)
        for (const row of rowsOf(manifest, section)) if (row.evidenceLevel) row.evidenceLevel = level
        const { errors } = verifyT24Parity(manifest)
        return new Set(
          claimed
            .filter(({ id }) =>
              errors.some((error) => error.startsWith(`${SECTIONS[section]} ${id} `) && /\bclaims\b/.test(error)),
            )
            .map(({ id }) => id),
        )
      })
      for (const { id, evidenceLevel } of claimed) {
        const first = refused.findIndex((ids) => ids.has(id))
        if (first < 0) highest!.push(id)
        const earned = first < 0 ? levels.length : first
        if (levels.indexOf(evidenceLevel as string) < earned - 1) understated!.push(`${id} up to ${levels[earned - 1]}`)
        expect(refused.slice(earned).every((ids) => ids.has(id))).toBe(true)
      }
    }
    // Nothing is above the run of a detached candidate, and this is the one row such a run proves.
    expect(highest).toEqual(["engine-data-config-sovereignty"])
    expect(understated).toEqual(["app.standard up to ④"])
  })

  test("every word of a binding is said by a test its row cites beside its proof", () => {
    const tables = {
      surfaces: SURFACES,
      ipc: IPC,
      commands: COMMANDS,
      systemCallbacks: CALLBACKS,
      upstreamGroups: UPSTREAM,
      authorities: AUTHORITIES,
    }
    const unused = Object.entries(tables).flatMap(([section, table]) =>
      Object.entries(table as Record<string, Binding>).flatMap(([id, { seen = [] }]) => {
        const row = rowsOf(T24_MANIFEST, section as keyof typeof SECTIONS).find((row) => row.id === id)
        if (!row) return [`${section} ${id} is no row`]
        const tests = ((row.verificationTests as string[] | undefined) ?? []).filter((test) => test !== row.provenBy)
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
    const one = { sourceCommit: "a", bundleSha256: "b0078087", platform: "macOS-arm64", engine: "2.6.7", buildId: "native267", sdkMode: "ts" }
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
    // The same source, built again, is another package, and so is one for another system or with another engine or build of it.
    for (const other of [
      rebuilt,
      { ...one, platform: "windows-x64" },
      { ...one, engine: "2.2.5" },
      { ...one, buildId: "native267RustAi" },
      { ...one, sdkMode: "rust" },
    ]) {
      expect(shownOnCandidate(journey, other, ran("passed"))).toBeNull()
      expect(shownOnCandidate(program, other, ran("verified-detached-candidate"))).toBeNull()
    }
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
    const { sourceCommit, productTrees, bundleSha256, platform, engine, buildId, sdkMode } = readiness.candidate
    // What it is no candidate of is said first; the rows that rest on it fall with it.
    const errors = (said: object | null) =>
      verifyT24Parity(undefined, said && { platform, engine, ...said }).errors.filter((error) =>
        error.startsWith("candidate."),
      )
    expect(
      verifyT24Parity(undefined, { sourceCommit, productTrees, bundleSha256, platform, engine, buildId, sdkMode }).errors,
    ).toEqual([])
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
    for (const name of ["platform", "engine"])
      for (const bad of [undefined, "", 7])
        expect(errors({ sourceCommit, productTrees, bundleSha256, [name]: bad })).toEqual([
          expect.stringContaining(`candidate.${name}`),
        ])
    expect(errors({ sourceCommit })).toHaveLength(3)
    expect(errors(null)).toHaveLength(6)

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
    for (const file of ["t22-evidence.json", "t25-benchmarks.json", "g10-evidence.json", "upgrade-evidence.json"])
      expect(errors).toContainEqual(
        expect.stringMatching(new RegExp(`${file} is of the bundleSha256 ${readiness.candidate.bundleSha256}, and .* speaks of ${rebuilt}`)),
      )
  })

  test("the candidate of another system has none of the runs", () => {
    const { errors } = verifyT24Parity(undefined, { ...readiness.candidate, platform: "windows-x64" })
    for (const file of ["t22-evidence.json", "t25-benchmarks.json", "g10-evidence.json", "upgrade-evidence.json"])
      expect(errors).toContainEqual(
        expect.stringMatching(new RegExp(`${file} is of the platform macOS-arm64, and .* speaks of windows-x64`)),
      )
  })

  test("evidence of another package, platform, engine or number under the name of the candidate is named", () => {
    const folder = dirname(READINESS)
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
      expect.stringContaining("t25-benchmarks.json 30 runs were of the package"),
    ])
    expect(errors("upgrade-evidence.json", (facts) => delete facts.candidate)).toContainEqual(
      expect.stringMatching(/upgrade-evidence\.json is of the bundleSha256 undefined, and /),
    )
    expect(errors("t22-evidence.json", ({ candidate }) => (candidate.sourceCommit = "3".repeat(40)))).toEqual([
      expect.stringContaining(`${folder}/t22-evidence.json is of the sourceCommit 3333`),
    ])
    expect(errors("t22-evidence.json", ({ candidate }) => (candidate.platform = "windows-x64"))).toEqual([
      expect.stringMatching(/t22-evidence\.json is of the platform windows-x64, and .* speaks of macOS-arm64$/),
    ])
    // The engine is what most of the numbers are about, and the manifest inside of the package says which one it is.
    for (const file of [`${folder}/t25-benchmarks.json`, `${folder}/t22-evidence.json`, RUNTIME, UPGRADE])
      for (const [name, value] of Object.entries({ engine: "2.2.5", buildId: "native267RustAi", sdkMode: "rust" }))
        expect(errors(file, (facts) => ((facts.candidate ?? facts)[name] = value))).toContainEqual(
          expect.stringMatching(
            new RegExp(`${file} is of the ${name} ${value}, and .*readiness-report.json speaks of`),
          ),
        )
    // A copy beside the measured report may say what it likes; no number is taken from it.
    expect(errors("readiness-report.json", ({ benchmarks }) => (benchmarks.file = "alternate.json"))).toEqual([
      `${folder}/readiness-report.json takes its numbers from alternate.json, and the measured report is ${folder}/t25-benchmarks.json`,
    ])
    // And the measured one is held to what its own runs saw, whatever it sums them up to.
    expect(errors("t25-benchmarks.json", ({ raw }) => (raw[0].failure = "it hung"))).toContainEqual(
      expect.stringMatching(/t25-benchmarks\.json .*it failed: it hung/),
    )
    // The report repeats numbers; they are the measured ones or none.
    expect(errors("readiness-report.json", ({ benchmarks }) => (benchmarks.cells[1].p50Ms.warmFrame = 5))).toEqual([
      `benchmarks.cells/1 of ${folder}/readiness-report.json is not what ${folder}/t25-benchmarks.json measured`,
    ])
    expect(errors("readiness-report.json", ({ benchmarks }) => benchmarks.cells.pop())).toHaveLength(2)
  })

  test("only what a TypeScript file registers is a test of it", () => {
    const source = [
      'import { it as check } from "bun:test"',
      '// test("in a comment", () => {})',
      'const table = { "in a table": { action: "x" } }',
      'const text = `test("in a text", () => {})`',
      'describe("in a group", () => { test("in a group of tests", () => { used() }) })',
      'describe("an empty group", () => {})',
      'test.skip("left out", () => {})',
      'test.todo("not written")',
      'test.each([1, 2])("for each %s", () => { used() })',
      "const probe = (name: string) => test(name, () => { used() })",
      'probe("through a helper")',
      'other("not a test", () => {})',
    ].join("\n")
    const found = registeredTests(source, join(import.meta.dir, "sample.test.ts")).map(({ name }) => name)
    for (const name of ["in a group of tests", "for each %s", "through a helper"]) expect(found).toContain(name)
    for (const name of [
      "in a comment",
      "in a table",
      "in a text",
      "an empty group",
      "left out",
      "not written",
      "not a test",
    ])
      expect(found).not.toContain(name)
    // The bindings name every command, and none of them is a test there.
    const bindings = join(import.meta.dir, "t24-bindings.ts")
    expect(registeredTests(readFileSync(bindings, "utf8"), bindings)).toEqual([])
  })

  test("a mutation the verifier lets through is reported", () => {
    expect(missedMutations([{ name: "nothing is changed", change: () => {}, expects: "surface" }])).toHaveLength(1)
  })
})
