// Runs a test program of the repository beside an unpacked candidate, away from the repository, and says what it touched. Which
// program that is, and what its tests are, is the matter of the script that asks (`verify-t22-t25.ts`, `verify-services.ts`,
// `verify-permissions.ts`).
import { mkdirSync } from "node:fs"
import { join } from "node:path"
import { detachedEnvironment, developerFolders, place } from "./detached"
import { expect, foreign, watch } from "./verify-candidate"

/** Plays in `folder` beside the application `app`. A test program is told both, and `more`. */
export function player(folder: string, app: string, more: Record<string, string> = {}) {
  const work = join(folder, "elsewhere")
  mkdirSync(work)
  const environment = { ...detachedEnvironment(folder), CODEPUPPY_CANDIDATE_APP: app, ...more }
  /** Runs the test program `built` in that folder, all of it or `only` what is named. That has to pass, which are `tests`. */
  return async (what: string, name: string, built: string, tests: number, ...only: string[]) => {
    const program = place(built, join(folder, "runner", name))
    const watched = watch(folder)
    const began = performance.now()
    const child = Bun.spawn([program.path, ...only, "--nocapture"], { cwd: work, env: environment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
    const [out, err, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    const seconds = Math.round((performance.now() - began) / 100) / 10
    const seen = foreign(what, await watched.end(), folder, developerFolders())
    // All it said: a run that went wrong is told by the order of what happened in it, and not tried again.
    expect(exit === 0 && out.includes(`test result: ok. ${tests} passed; 0 failed`), `${what} ended with ${exit}:\n${out}${err}`)
    return { out, pid: child.pid, facts: { test: `codepuppy-desktop/tests/scenarios/${name}.rs`, testProgramSha256: program.sha256, exit, seconds, environment: Object.keys(environment).sort(), ...seen } }
  }
}
