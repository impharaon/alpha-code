// The tests of this package run in a folder of their own, and so does what they and a person start by hand.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, symlinkSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { REAL_HOME_KEY, TEST_ROOT_KEY, isInside, isolatedEnv, testRoot } from "../../../scripts/test-isolation/env"
import { expectChildIsolatedAndRealEnvOutside, expectIsolatedProcess } from "../../../scripts/test-isolation/guard"

const repo = resolve(import.meta.dir, "../../..")
const ISOLATION = join(repo, "scripts/native-sdk-probe/isolation.ts")
const ENTRIES = ["parity.ts", "verify-t12.ts", "client-certificate.ts", "live/run.ts", "live/check.ts"].map((name) => join("scripts/native-sdk-probe", name)).concat("docs/verification/2026-12-24-t07-engine-model-seam/probe/seam.ts")
const HOMES = ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"]
const run = (args: string[], env: Record<string, string>) => spawnSync(process.execPath, args, { cwd: testRoot(), env, encoding: "utf8", timeout: 120_000 })
/** What a run has around it when a person starts it: no preload before it, and a home that is not to be written into. */
const byHand = () => {
  const root = realpathSync(mkdtempSync(join(testRoot(), "by-hand-")))
  const [home, tmp] = [join(root, "home"), join(root, "tmp")]
  mkdirSync(home)
  mkdirSync(tmp)
  // Bun keeps the sources it has compiled in the home it was started with, before any code of a run; without that a write is ours.
  return { root, home, env: { PATH: process.env.PATH!, HOME: home, TMPDIR: tmp, [REAL_HOME_KEY]: home, BUN_RUNTIME_TRANSPILER_CACHE_PATH: "0" } as Record<string, string> }
}
/** The folders a run settles on: those of its environment, and those the engine's code derives from them. */
const settled = (env: Record<string, string>) => {
  const { status, stdout, stderr } = run(["-e", `await import(${JSON.stringify(ISOLATION)})
    const { Global } = await import(${JSON.stringify(join(repo, "packages/util/src/global.ts"))})
    const { data, cache, config, state, home } = Global.Path
    console.log(JSON.stringify({ own: process.env.OPENCODE_TEST_HOME, env: ${JSON.stringify(HOMES)}.map((name) => process.env[name]), engine: [data, cache, config, state, home] }))`], env)
  if (status !== 0) throw new Error(stderr)
  return JSON.parse(stdout) as { own?: string; env: string[]; engine: string[] }
}

test("the tests run in a folder of their own", () => {
  expectIsolatedProcess()
  expectChildIsolatedAndRealEnvOutside()
})

test("each entry of the harness settles its home before any other code", async () => {
  for (const entry of ENTRIES) {
    const imports = [...(await Bun.file(join(repo, entry)).text()).matchAll(/^import .*?"(.+?)"$/gm)].map((found) => found[1]!).filter((from) => !from.startsWith("node:"))
    expect([entry, /(^|\/)(isolation|managed-engine)$/.test(imports[0]!)]).toEqual([entry, true])
  }
  const [first] = [...(await Bun.file(join(repo, "scripts/native-sdk-probe/managed-engine.ts")).text()).matchAll(/^import .*?"(.+?)"$/gm)]
  expect(first![1]).toBe("./isolation")
})

test("without a home a run makes its own, writes nothing into the real one and removes it", () => {
  const { home, env } = byHand()
  const got = settled(env)
  expect(isInside(env.TMPDIR!, got.own!)).toBe(true)
  for (const folder of [...got.env, ...got.engine]) expect([folder, isInside(got.own!, folder)]).toEqual([folder, true])
  expect(existsSync(got.own!)).toBe(false)
  // Folders of the real home in the environment are no home of its own.
  const real = settled({ ...env, XDG_DATA_HOME: join(home, ".local/share"), XDG_CONFIG_HOME: join(home, ".config") })
  for (const folder of [...real.env, ...real.engine]) expect([folder, isInside(real.own!, folder)]).toEqual([folder, true])
  // A whole entry starts, and asks for its arguments.
  expect(run([join(repo, "scripts/native-sdk-probe/live/run.ts")], env).stderr).toContain("--profile is needed")
  expect(readdirSync(home)).toEqual([])
  expect(readdirSync(env.TMPDIR!)).toEqual([])
})

test("a home that is there already is taken as it is", () => {
  // The preload of a test has made one.
  const preloaded = settled(isolatedEnv())
  expect(preloaded.own).toBeUndefined()
  expect(preloaded.env).toEqual(HOMES.map((name) => process.env[name]!))
  // Its mark alone does not make one.
  const { home, env } = byHand()
  const marked = settled({ ...env, [TEST_ROOT_KEY]: testRoot(), XDG_DATA_HOME: "/elsewhere" })
  expect(isInside(env.TMPDIR!, marked.own!)).toBe(true)
  expect(settled({ ...env, [TEST_ROOT_KEY]: home, ...Object.fromEntries(HOMES.map((name) => [name, join(home, name)])) }).own).toStartWith(env.TMPDIR!)
  // A person has given one.
  const given = join(env.TMPDIR!, "given")
  mkdirSync(given)
  const folders = Object.fromEntries(HOMES.map((name) => [name, join(given, name)]))
  expect(settled({ ...env, OPENCODE_TEST_HOME: given, ...folders })).toMatchObject({ own: given, env: Object.values(folders) })
  expect(existsSync(given)).toBe(true)
})

test("a wrong home and the real one are refused", () => {
  const { root, home, env } = byHand()
  const within = (folder: string) => ({ ...env, OPENCODE_TEST_HOME: folder, ...Object.fromEntries(HOMES.map((name) => [name, join(folder, name)])) }) as Record<string, string>
  const good = within(join(root, "given"))
  const link = join(root, "link")
  symlinkSync(home, link)
  const real = "OPENCODE_TEST_HOME holds the real home"
  const wrong: Array<[string, Record<string, string>, string]> = [
    ["a relative one", { ...good, OPENCODE_TEST_HOME: "relative" }, "OPENCODE_TEST_HOME names no folder"],
    ["the real one", within(home), real],
    ["the real one behind a link", within(link), real],
    ["a folder around the real one", within(dirname(home)), real],
    ["the real data folder", within(join(home, ".local")), real],
    ...HOMES.flatMap((name): Array<[string, Record<string, string>, string]> => {
      const { [name]: _, ...without } = good
      return [[`without ${name}`, without, `${name} is not inside`], [`${name} elsewhere`, { ...good, [name]: "/elsewhere" }, `${name} is not inside`]]
    }),
    // The account names the real home too when nothing else does.
    ["the home of the account", (({ [REAL_HOME_KEY]: _, ...rest }) => rest)(within("/")), real],
  ]
  for (const [what, given, why] of wrong) {
    const { status, stderr } = run([ISOLATION], given)
    expect([what, status, stderr.includes(why)]).toEqual([what, 1, true])
  }
  for (const entry of ENTRIES) {
    const { status, stderr } = run([join(repo, entry)], { ...good, OPENCODE_TEST_HOME: "relative" })
    expect([entry, status, stderr.includes("Not started: OPENCODE_TEST_HOME names no folder")]).toEqual([entry, 1, true])
  }
  expect(readdirSync(home)).toEqual([])
})
