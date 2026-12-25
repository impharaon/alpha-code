// Every entry of this folder imports this first. The engine settles where its data lives when its code is imported, and some of that code
// runs in this process too, so a run has a home of its own before anything else is loaded. It is the one the test preload has made, or
// the one of OPENCODE_TEST_HOME; without either the run makes one and removes it at its end. The real home is never one.
import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { isAbsolute, join } from "node:path"
import { REAL_HOME_KEY, TEST_ROOT_KEY, isInside } from "../test-isolation/env"

const FOLDERS = { XDG_DATA_HOME: ".local/share", XDG_CONFIG_HOME: ".config", XDG_STATE_HOME: ".local/state", XDG_CACHE_HOME: ".cache" }

const settled = (folder: string) => {
  try { return realpathSync.native(folder) } catch { return folder }
}

/** Whether a run in `root` would reach the home of this account or the folders programs keep their data in there. */
function holdsRealHome(root: string) {
  // Bun answers with HOME while there is one, and with the account's own record without it.
  const account = spawnSync(process.execPath, ["-e", "process.stdout.write(require('os').userInfo().homedir)"], { env: {}, encoding: "utf8" }).stdout
  if (!account) throw new Error("Not started: this account names no home to keep away from")
  return [account, process.env[REAL_HOME_KEY]].some((home) => home && ["", ...Object.values(FOLDERS)].some((folder) => isInside(settled(root).replace(/\/$/, ""), settled(join(home, folder)))))
}

const outside = (root: string, names: string[]) => names.filter((name) => !process.env[name] || !isInside(root, process.env[name]))

/** Why the given home does not keep a run away from the real one, or nothing. */
function problemOf(root: string): string | undefined {
  if (!isAbsolute(root)) return "OPENCODE_TEST_HOME names no folder"
  if (holdsRealHome(root)) return "OPENCODE_TEST_HOME holds the real home"
  const wrong = outside(root, Object.keys(FOLDERS))
  return wrong.length ? `${wrong.join(", ")} ${wrong.length > 1 ? "are" : "is"} not inside of OPENCODE_TEST_HOME` : undefined
}

const given = process.env.OPENCODE_TEST_HOME
const preloaded = process.env[TEST_ROOT_KEY]
if (given) {
  const problem = problemOf(given)
  if (problem) throw new Error(`Not started: ${problem}. Set OPENCODE_TEST_HOME to a new temporary folder and XDG_DATA_HOME, XDG_CONFIG_HOME, XDG_STATE_HOME and XDG_CACHE_HOME to folders in it, or set none of them.`)
} else if (!preloaded || outside(preloaded, ["HOME", ...Object.keys(FOLDERS)]).length || holdsRealHome(preloaded)) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "sdk-probe-")))
  process.env.OPENCODE_TEST_HOME = home
  for (const [name, folder] of Object.entries(FOLDERS)) mkdirSync((process.env[name] = join(home, folder)), { recursive: true })
  process.on("exit", () => rmSync(home, { recursive: true, force: true }))
}
