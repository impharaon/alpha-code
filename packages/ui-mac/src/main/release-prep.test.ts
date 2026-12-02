// R-08 (design §4.8, AC-06) release:prep's version stage, offline: the strict version parser, the channel rule, and the
// write of packages/ui-mac/package.json + every consumer pin (the same enumeration #1255 judges), on a synthetic tree
// with the real pin layout. `bun install`, the catalog sync and the sampler run only in a real prep.
import { afterEach, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { writeReleaseVersion } from "../../scripts/release-prep"
import { CONSUMER_PIN_DIR, SHIPPED_VERSION_FILE, assertReleaseVersionChannel, driftingSites, parseReleaseVersion } from "../../scripts/release-version"

const REPO_ROOT = resolve(import.meta.dir, "../../../..")
const PINS = ["alpha-code-640/ledger-page.json", "alpha-code-1556/model-catalog-v3.json"]
const dirs: string[] = []
afterEach(() => dirs.splice(0).forEach((dir) => rmSync(dir, { recursive: true, force: true })))

const codeOf = (work: () => unknown) => {
  try {
    work()
  } catch (error) {
    return (error as { code?: string }).code
  }
  return "passed"
}

/** The real package.json and pins, copied byte for byte, plus a bun.lock carrying the ui-mac workspace version. */
function tree(lockVersion: string) {
  const root = mkdtempSync(join(tmpdir(), "release-prep-"))
  dirs.push(root)
  for (const path of [SHIPPED_VERSION_FILE, ...PINS.map((pin) => join(CONSUMER_PIN_DIR, pin))]) {
    mkdirSync(dirname(join(root, path)), { recursive: true })
    writeFileSync(join(root, path), readFileSync(join(REPO_ROOT, path)))
  }
  writeFileSync(join(root, "bun.lock"), `{\n  "workspaces": {\n    "packages/ui-mac": {\n      "name": "ui-mac",\n      "version": "${lockVersion}",\n    },\n  },\n}\n`)
  return root
}

describe("release version parser", () => {
  for (const valid of ["0.2.10", "1.0.0", "0.3.0-beta.1", "1.0.0-rc.1+build.5", "0.3.0+20261202", "1.0.0-0.3.7", "1.0.0-x-y-z.--"])
    test(`accepts ${valid}`, () => expect(parseReleaseVersion(valid)).toBe(valid as never))
  for (const invalid of ["v0.2.9", "0.2", "0.2.9.1", "01.2.3", "0.02.3", "1.2.3-01", "1.2.3-", "1.2.3+", " 0.2.9", "0.2.9 "])
    test(`refuses ${JSON.stringify(invalid)}`, () => expect(codeOf(() => parseReleaseVersion(invalid))).toBe("release-version-invalid"))
  test("a prerelease is refused on prod and accepted on beta/dev", () => {
    expect(codeOf(() => assertReleaseVersionChannel(parseReleaseVersion("0.3.0-beta.1"), "prod"))).toBe("release-version-channel")
    expect(codeOf(() => assertReleaseVersionChannel(parseReleaseVersion("0.3.0-beta.1"), "beta"))).toBe("passed")
    expect(codeOf(() => assertReleaseVersionChannel(parseReleaseVersion("0.3.0"), "prod"))).toBe("passed")
  })
})

describe("release:prep version stage", () => {
  test("moves package.json and both consumer pins; every other byte of the pins stays", () => {
    const root = tree("9.9.9")
    const before = PINS.map((pin) => readFileSync(join(root, CONSUMER_PIN_DIR, pin), "utf8"))
    const changed = writeReleaseVersion(root, parseReleaseVersion("9.9.9"))
    expect(changed.sort()).toEqual([SHIPPED_VERSION_FILE, ...PINS.map((pin) => join(CONSUMER_PIN_DIR, pin))].sort())
    expect(driftingSites(root)).toEqual([])
    PINS.forEach((pin, index) => {
      const after = JSON.parse(readFileSync(join(root, CONSUMER_PIN_DIR, pin), "utf8"))
      expect(after.consumer_version).toBe("9.9.9")
      expect({ ...after, consumer_version: undefined }).toEqual({ ...JSON.parse(before[index]!), consumer_version: undefined })
    })
    expect(JSON.parse(readFileSync(join(root, SHIPPED_VERSION_FILE), "utf8")).version).toBe("9.9.9")
  })

  test("a rerun with the same version changes nothing", () => {
    const root = tree("9.9.9")
    writeReleaseVersion(root, parseReleaseVersion("9.9.9"))
    expect(writeReleaseVersion(root, parseReleaseVersion("9.9.9"))).toEqual([])
  })

  test("the lockfile copy is bun's to write: before bun install it is still reported as drift", () => {
    const root = tree("0.0.1")
    writeReleaseVersion(root, parseReleaseVersion("9.9.9"))
    expect(driftingSites(root).map((site) => site.where)).toEqual(['bun.lock  →  workspaces["packages/ui-mac"].version'])
  })

  test("a pin whose consumer_version cannot be located exactly once stops before any file is written", () => {
    const root = tree("9.9.9")
    const pin = join(root, CONSUMER_PIN_DIR, PINS[1]!)
    writeFileSync(pin, readFileSync(pin, "utf8").replace(/"consumer_version":\s*"[^"]*"/, '"consumer_version": "0.1.0",\n  "consumer_version": "0.1.0"'))
    const shipped = readFileSync(join(root, SHIPPED_VERSION_FILE), "utf8")
    expect(codeOf(() => writeReleaseVersion(root, parseReleaseVersion("9.9.9")))).toBe("release-prep-shape")
    expect(readFileSync(join(root, SHIPPED_VERSION_FILE), "utf8")).toBe(shipped)
  })
})
