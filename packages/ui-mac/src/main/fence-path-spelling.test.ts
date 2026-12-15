// DESIGN-engine-config-fence D21 (I-87): every path rendered into the fence, and every path compared with its rule text, takes the
// one spelling `fenceRealpath` gives. Seatbelt matches only the plain spelling of a firmlinked path (FI/k87 probe.out); Electron's
// realpath keeps `/System/Volumes/Data/…` (FI/k87 realpath.out). Known-bad cases §10 D21 ① ② ③ (engineWrites) ⑤ ⑥; ③ readWriteScope
// and ④ containerWrites are in server.test.ts.
import { describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { e9EngineWrites } from "../../test-component/e9-engine-writes.fixture"
import { DATA_VOLUME, withElectronRealpath } from "../../test-component/electron-realpath"
import { homebrewFenceLocations, readHomebrewInstallations } from "./homebrew-installation"
import { SANDBOX_EXEC } from "./process-fence-compile"
import { planProtectedLocations } from "./process-fence-plan"
import { fenceRealpath, renderProcessFenceProfile } from "./process-fence-profile"

const darwin = process.platform === "darwin"

function cacheRoot(prefix: string): string {
  const base = join(import.meta.dir, "../../node_modules/.cache")
  mkdirSync(base, { recursive: true })
  return realpathSync.native(mkdtempSync(join(base, prefix)))
}

const write = (profile: string, file: string) => spawnSync(SANDBOX_EXEC, ["-p", profile, "/bin/sh", "-c", 'printf probe > "$1"', "probe", file], { encoding: "utf8" })

describe.skipIf(!darwin)("D21 the planner under Electron renders the plain spelling (① ② ⑥)", () => {
  async function plan(root: string, arm: "fence" | "native"): Promise<string> {
    const dependencies = JSON.parse(readFileSync(join(import.meta.dir, "../../package.json"), "utf8")).dependencies
    const built = await Bun.build({ entrypoints: [join(import.meta.dir, "fence-path-spelling-planner.fixture.ts")], target: "node", format: "esm", external: Object.keys(dependencies).filter((name) => name !== "@codepuppy/contracts-consumer" && name !== "@codepuppy/kernel") })
    expect(built.success, built.logs.map(String).join("\n")).toBe(true)
    const script = join(root, `planner-${arm}.mjs`)
    writeFileSync(script, new Uint8Array(await built.outputs[0]!.arrayBuffer()))
    const electronPackage = dirname(require.resolve("electron/package.json"))
    const electron = join(electronPackage, "dist", readFileSync(join(electronPackage, "path.txt"), "utf8").trim())
    const child = Bun.spawn({ cmd: [electron, script], env: { ...process.env, ELECTRON_RUN_AS_NODE: "1", CODEPUPPY_FENCE_SPELLING_ROOT: root, CODEPUPPY_FENCE_SPELLING_ARM: arm }, stdout: "pipe", stderr: "pipe" })
    const [output, error, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    expect(code, error).toBe(0)
    const result = JSON.parse(output) as { profile: string; rawRealpath: string }
    // The premise: Electron's own realpath keeps the Data-volume spelling (Bun's would not, and this test would prove nothing).
    expect(result.rawRealpath).toBe(`${DATA_VOLUME}${join(root, "A")}`)
    return result.profile
  }

  test("XDG roots, userData and a workspace spelled on the Data volume: CF, C1, W1, W3–W5 and W8 all render plain", async () => {
    const root = cacheRoot("fence-spelling-planner-")
    try {
      const profile = await plan(root, "fence")
      const rows = profile.split("\n")
      expect(rows.filter((row) => row.includes(`${DATA_VOLUME}/`))).toEqual([])
      const has = (fragment: string) => expect(rows.some((row) => row.includes(fragment)), fragment).toBe(true)
      has(`(subpath "${join(root, "A")}")`) // W1
      has(`(subpath "${join(root, "install")}")`) // W3
      has(`(subpath "${join(root, "home", ".local", "state", "codepuppy", "dev", "opencode")}")`) // W3 (XDG_STATE_HOME)
      has(`(subpath "${join(root, "home", ".local", "share", "codepuppy", "dev", "opencode")}")`) // W4
      has(`(subpath "${join(root, "home", ".cache", "codepuppy", "dev", "opencode")}")`) // W5
      has(`"${join(root, "A", ".config", "opencode")}"`) // CF-1 (the standalone config root under XDG_CONFIG_HOME)
      has(`"${join(root, "install", "credentials")}"`) // C1

      // ② sandbox arm: a write into the protected config root from inside the workspace is refused with the plain render; the
      // ccc94c7f13 wiring renders the same rule in the Data-volume spelling, and seatbelt lets the write through.
      const target = join(root, "A", ".config", "opencode", "opencode.json")
      const blocked = write(profile, target)
      expect(blocked.status, blocked.stderr).not.toBe(0)
      expect(blocked.stderr).toContain("Operation not permitted")
      const old = await plan(root, "native")
      expect(old.split("\n").filter((row) => row.includes(`${DATA_VOLUME}/`)).length).toBeGreaterThan(0)
      const escaped = write(old, target)
      expect(escaped.status, escaped.stderr).toBe(0)
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }, 60_000)
})

describe.skipIf(!darwin)("D21 comparisons take the plain spelling (③ engineWrites, ⑤ homebrew)", () => {
  test("engineWrites answers the Data-volume spelling of a target the same as its plain spelling", async () => {
    const project = cacheRoot("fence-spelling-engine-")
    try {
      const { writes, protectedDir, aux } = e9EngineWrites(project)
      const answers = await withElectronRealpath(() =>
        [join(project, "out.pdf"), join(protectedDir, "opencode.json"), join(dirname(project), "outside.pdf")].flatMap((path) => [writes(path, "file"), writes(`${DATA_VOLUME}${path}`, "file")]),
      )
      expect(answers).toEqual([true, true, false, false, false, false])
      rmSync(aux, { recursive: true, force: true })
    } finally {
      rmSync(project, { recursive: true, force: true })
    }
  })

  test("a Homebrew prefix whose launcher links to a Data-volume spelled repository renders plain, and the fence refuses the launcher", async () => {
    const root = cacheRoot("fence-spelling-homebrew-")
    try {
      const prefix = join(root, "prefix")
      const repository = join(root, "repository")
      mkdirSync(join(prefix, "bin"), { recursive: true })
      mkdirSync(join(repository, "bin"), { recursive: true })
      mkdirSync(join(repository, "Library/Homebrew"), { recursive: true })
      writeFileSync(join(repository, "bin/brew"), "launcher marker")
      writeFileSync(join(repository, "Library/Homebrew/brew.sh"), "library marker")
      // The link a user's install may carry: an absolute target in the Data-volume spelling. Electron resolves it to that spelling.
      symlinkSync(`${DATA_VOLUME}${join(repository, "bin/brew")}`, join(prefix, "bin/brew"))
      const locations = await withElectronRealpath(() => homebrewFenceLocations(readHomebrewInstallations([prefix], [])))
      expect(locations.length).toBeGreaterThan(0)
      expect(locations.filter((location) => location.path.startsWith(DATA_VOLUME))).toEqual([])
      expect(locations).toContainEqual({ kind: "literal", path: join(repository, "bin/brew") })
      const deny = planProtectedLocations(locations, undefined, { realpath: (path) => fenceRealpath(path) }).configFence.filter((rule) => rule.kind !== "dat-files")
      const profile = renderProcessFenceProfile({
        roots: { home: join(root, "home"), configHome: join(root, "home", ".config"), dataHome: join(root, "data"), cacheHome: join(root, "cache") },
        workspaces: [root], userWritableLocations: [], userDataPath: join(root, "userData"), stateHome: join(root, "userData"), codepuppyGlobalRoot: join(root, "global"),
        egressProxyPort: 4443, configFence: [], homebrewFence: deny, credentialStores: [],
      })
      const refused = write(profile, join(repository, "bin/brew"))
      expect(refused.status, refused.stderr).not.toBe(0)
      expect(readFileSync(join(repository, "bin/brew"), "utf8")).toBe("launcher marker")
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })
})
