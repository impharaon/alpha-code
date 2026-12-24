// What the update of a released client is judged by, over folders that stand for its applications and its data. The update itself needs
// the archive of a release and runs with `verify-upgrade.ts`. `scripts/native-architecture/gates.test.ts` runs this.
import { afterAll, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { infoPlist } from "./build-candidate"
import { appBundle, type Channel } from "./candidate"
import { applicationsIn, changed, digests, replacementProblems } from "./verify-upgrade"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "upgrade-rules-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const write = (path: string, text: string) => {
  mkdirSync(dirname(join(folder, path)), { recursive: true })
  writeFileSync(join(folder, path), text)
}
const made = (channel: Channel) => ({ path: `/Applications/${appBundle(channel)}`, plist: infoPlist(channel, "0.4.0") })

test("a package of another channel does not take the place of the released client, though it has its name", () => {
  expect(appBundle("dev")).toBe(appBundle("prod"))
  expect(replacementProblems("prod", made("prod"), made("prod"))).toEqual([])
  expect(replacementProblems("dev", made("dev"), made("prod"))).toEqual([
    "a package of the channel dev is offered to a client of the channel prod",
    "the native client: CFBundleIdentifier is com.tide.codepuppy.dev, and the released client has com.tide.codepuppy",
  ])
  // What the package is counts, and not only what it was noted down as; nor is any archive that of the released client.
  expect(replacementProblems("prod", made("dev"), made("prod"))).toHaveLength(1)
  expect(replacementProblems("prod", made("prod"), made("dev"))).toEqual(["the released client: CFBundleIdentifier is com.tide.codepuppy.dev, and the released client has com.tide.codepuppy"])
})

test("every application that can be started is found, and what one has inside is no other", () => {
  const app = (path: string) => (write(`apps/${path}/Contents/Info.plist`, ""), write(`apps/${path}/Contents/MacOS/Code Puppy`, ""))
  app("Applications/Code Puppy.app")
  app("Applications/Code Puppy.app/Contents/Frameworks/Code Puppy Helper.app")
  mkdirSync(join(folder, "apps/Applications/Empty.app/Contents"), { recursive: true })
  const at = (path: string) => join(folder, "apps", path)
  expect(applicationsIn(at(""))).toEqual([at("Applications/Code Puppy.app")])
  // As an installer leaves one that was stopped between its two moves.
  app("tmp/ShipIt.abc/Code Puppy.app")
  expect(applicationsIn(at(""))).toEqual([at("Applications/Code Puppy.app"), at("tmp/ShipIt.abc/Code Puppy.app")])
})

test("a file of the released client that changed, went or came is named", () => {
  write("data/settings.json", "{}")
  write("data/state/automations/tasks.json", "[]")
  const before = digests(join(folder, "data"))
  expect(changed(before, digests(join(folder, "data")))).toEqual([])
  write("data/state/automations/tasks.json", "[1]")
  write("data/extra.json", "")
  rmSync(join(folder, "data/settings.json"))
  expect(changed(before, digests(join(folder, "data")))).toEqual(["extra.json", "settings.json", "state/automations/tasks.json"])
})
