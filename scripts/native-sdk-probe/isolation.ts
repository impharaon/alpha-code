// Every entry of this folder imports this first. The engine settles where its data lives when its code is imported, and some of that code
// runs in this process too, so without these folders a run would write into the real home of whoever starts it.
import { isAbsolute } from "node:path"
import { isInside } from "../test-isolation/env"

const FOLDERS = ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"]

/** Why this environment does not keep a run away from the real home, or nothing. */
function notIsolated(env: Record<string, string | undefined>): string | undefined {
  const root = env.OPENCODE_TEST_HOME
  if (!root || !isAbsolute(root)) return "OPENCODE_TEST_HOME names no folder"
  const outside = FOLDERS.filter((name) => !env[name] || !isInside(root, env[name]))
  return outside.length ? `${outside.join(", ")} ${outside.length > 1 ? "are" : "is"} not inside of OPENCODE_TEST_HOME` : undefined
}

const problem = notIsolated(process.env)
if (problem) throw new Error(`Not started: ${problem}. Set OPENCODE_TEST_HOME to a new temporary folder and XDG_DATA_HOME, XDG_CONFIG_HOME, XDG_STATE_HOME and XDG_CACHE_HOME to folders in it.`)
