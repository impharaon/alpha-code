// #2000 C1 review round 2: the installer main runs outside the fence is bound to what it is. The real fenced run (own keg, relinks to
// /bin/bash and into another formula, a planted file) is in package-manager-execution.test.ts; this covers the system-install side
// against this Mac's real /usr/bin.
import { afterAll, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { resolveInstallerLaunch } from "./package-installer"

const root = realpathSync(mkdtempSync(join(tmpdir(), "package-installer-")))
afterAll(() => rmSync(root, { recursive: true, force: true }))
const launch = (program: string, PATH: string, argv = ["install", "rake"]) => resolveInstallerLaunch({ program, argv, cwd: root, env: { HOME: root, PATH }, installations: [] })

test.skipIf(!existsSync("/usr/bin/gem"))("a system installer found in a system directory runs by its own interpreter; the same file linked from a user directory does not", () => {
  const ruby = "/System/Library/Frameworks/Ruby.framework/Versions/2.6/usr/bin/ruby"
  expect(launch("gem", "/usr/bin:/bin")).toMatchObject({ executable: ruby, args: ["/usr/bin/gem", "install", "rake"], env: { PATH: "/usr/bin:/bin" } })
  // A directory the fenced shell can write: whatever it links there is not a system install.
  const user = join(root, "bin")
  mkdirSync(user)
  symlinkSync("/usr/bin/gem", join(user, "gem"))
  symlinkSync("/bin/bash", join(user, "pipx"))
  expect(launch("gem", `${user}:/usr/bin:/bin`)).toBeUndefined()
  expect(launch("pipx", `${user}:/usr/bin:/bin`, ["install", "cowsay"])).toBeUndefined()
  // A manager the fence serves never leaves it.
  expect(launch("npm", "/usr/bin:/bin", ["install", "-g", "x"])).toBeUndefined()
})
