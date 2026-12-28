import { expect, test } from "bun:test"
import { mkdtempSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { approvedBefore as tries, type CommandEnd, recordInstallApproval, recordInstallOutcome, settleInstall, takeInstallApproval, installedProgramFolders } from "./install-approval"
import { sameInstall } from "./software-install"
import { capabilityRulesAllow, loadCapabilityRules } from "./store"

const install = "npm i -g x"
const call = (sessionID: string, callID: string) => ({ sessionID, messageID: "msg_1", callID })
const card = (line: string[], installs = [install]) => ({ cwd: "/p", line, installs, isSaved: () => false })
const approvedBefore = (sessionID: string, request: string[]) => tries(sessionID, "/p", request).length > 0
/** The user allows `line`, whose install is `npm i -g x`, and it ends as `end` says. */
function ran(sessionID: string, line: string[], end: CommandEnd | undefined) {
  const at = call(sessionID, `call_${Math.random()}`)
  recordInstallApproval(at, [["npm", "i", "-g", "x"]], card(line))
  takeInstallApproval(at)
  return settleInstall(at, end)
}

test("an approved install that failed is approved for the next try of the same, in that chat, until it has worked", () => {
  ran("ses_1", [install, "x --version"], "failed")
  // The same line, and the install alone, which is what is left to do.
  expect(approvedBefore("ses_1", [install, "x --version"])).toBe(true)
  expect(approvedBefore("ses_1", [install])).toBe(true)
  // What stood beside it was allowed as a part of that line only.
  expect(approvedBefore("ses_1", ["x --version"])).toBe(false)
  expect(approvedBefore("ses_1", [install, "rm -r y"])).toBe(false)
  expect(approvedBefore("ses_1", [])).toBe(false)
  expect(approvedBefore("ses_2", [install])).toBe(false)
  expect(tries("ses_1", "/elsewhere", [install])).toEqual([])
  ran("ses_1", [install, "x --version"], "worked")
  expect(approvedBefore("ses_1", [install])).toBe(false)
  expect(approvedBefore("ses_1", [install, "x --version"])).toBe(false)
})

test("a declined install, one that was stopped and one in the background approve nothing further", () => {
  // Nobody took the approval: the card was declined, and no command was started.
  recordInstallApproval(call("ses_3", "call_declined"), [["npm", "i", "-g", "x"]], card([install]))
  settleInstall(call("ses_3", "call_declined"), "failed")
  expect(approvedBefore("ses_3", [install])).toBe(false)
  ran("ses_3", [install], "stopped")
  expect(approvedBefore("ses_3", [install])).toBe(false)
  // Neither does the word that let the first try run, once the second was stopped.
  ran("ses_3", [install], "failed")
  ran("ses_3", [install], "stopped")
  expect(approvedBefore("ses_3", [install])).toBe(false)
  // One in the background is settled when its result is there.
  ran("ses_3", [install], undefined)
  expect(approvedBefore("ses_3", [install])).toBe(false)
  // Nobody saw a card for it: 启用 let it run, and is there or not the next time.
  recordInstallApproval(call("ses_3", "call_switched_on"), [["npm", "i", "-g", "x"]])
  takeInstallApproval(call("ses_3", "call_switched_on"))
  settleInstall(call("ses_3", "call_switched_on"), "failed")
  expect(approvedBefore("ses_3", [install])).toBe(false)
})

test("an install that stayed in the fence did not work, whatever the shell says of its line", () => {
  const at = call("ses_5", "call_1")
  recordInstallApproval(at, [["brew", "install", "x"]], card(["echo $(brew install x)", "brew install x"], ["brew install x"]))
  takeInstallApproval(at)
  recordInstallOutcome(at, [{ manager: "brew", folder: "/b/bin", isTheirs: true, found: [], hidden: [], shadowed: [], fenced: true }])
  expect(settleInstall(at, "worked")).toHaveLength(1)
  expect(approvedBefore("ses_5", ["brew install x"])).toBe(true)
})

test("the folder of a program that answers to no name is looked in by the commands to come", () => {
  const at = call("ses_4", "call_1")
  const outcome = { manager: "npm", isTheirs: true, found: [], hidden: [], shadowed: [] }
  recordInstallOutcome(at, [{ ...outcome, folder: "/found/bin", found: ["x"] }, { ...outcome, folder: "/hidden/bin", hidden: ["y"] }])
  expect(installedProgramFolders()).toEqual(["/hidden/bin"])
  expect(settleInstall(at, "worked").map((install) => install.folder)).toEqual(["/found/bin", "/hidden/bin"])
  expect(settleInstall(at, "worked")).toEqual([])
})

test("a compound install saved per command in capability-rules.json is read by loadCapabilityRules and stops bypassing once revoked", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "cp-ext-cap-rules-"))
  const file = path.join(dir, "capability-rules.json")
  const at = "2026-12-25T00:00:00.000Z"
  const writeDoc = (entries: readonly Record<string, unknown>[]) =>
    writeFileSync(file, JSON.stringify({ version: 1, partitions: { anonymous: { prj_1: entries } } }, null, 2) + "\n")

  try {
    const line = ["npm i -g cp-third", "cp-third"]
    writeDoc([
      { action: "shell", resource: "npm i -g cp-third", effect: "allow", match: "exact", at },
      { action: "shell", resource: "cp-third", effect: "allow", match: "exact", at },
      { action: "external_directory_read", resource: "/outside/sub", effect: "allow", match: "exact", at },
    ])

    const readSaved = () => loadCapabilityRules(file, "anonymous", "prj_1", "user-global")
    const coversInstall = (resources: readonly string[]) => {
      const saved = readSaved()
      return resources.every((resource) =>
        capabilityRulesAllow(saved, "shell", [resource])
        || saved.some((rule) => rule.action === "shell" && sameInstall(rule.resource, resource)),
      )
    }

    expect(coversInstall(line)).toBe(true)
    expect(coversInstall(["npm install --global cp-third"])).toBe(true)
    // Read-only external_directory_read covers reads of `/outside/sub/*`, never writes (`external_directory`) or wider `/outside/*`.
    expect(capabilityRulesAllow(readSaved(), "external_directory_read", ["/outside/sub/*"])).toBe(true)
    expect(capabilityRulesAllow(readSaved(), "external_directory_read", ["/outside/other/*"])).toBe(false)
    expect(capabilityRulesAllow(readSaved(), "external_directory", ["/outside/sub/*"])).toBe(false)

    const callRef = call("ses_compound", "call_1")
    recordInstallApproval(callRef, [["npm", "i", "-g", "cp-third"]], {
      cwd: "/p",
      line,
      installs: [line[0]!],
      isSaved: () => coversInstall([line[0]!]),
    })
    takeInstallApproval(callRef)
    settleInstall(callRef, "failed")

    // Revoking the install rule in capability-rules.json must not leave a hidden failed-retry bypass.
    writeDoc([{ action: "shell", resource: "cp-third", effect: "allow", match: "exact", at }])
    expect(coversInstall(line)).toBe(false)
    expect(approvedBefore("ses_compound", line)).toBe(false)
    expect(approvedBefore("ses_compound", [line[0]!])).toBe(false)

    // Item 1: permanent allow chosen on the card, then revoked WHILE the install is running, must NOT create
    // a free "allowed once" retry when that running install subsequently fails.
    const midCall = call("ses_mid_revoke", "call_mid")
    writeDoc([])
    recordInstallApproval(midCall, [["npm", "i", "-g", "cp-third"]], {
      cwd: "/p",
      line,
      installs: [line[0]!],
      isSaved: () => coversInstall([line[0]!]),
    })
    // User answers "always allow": desktop persists capability-rules.json before releasing the call.
    writeDoc([
      { action: "shell", resource: "npm i -g cp-third", effect: "allow", match: "exact", at },
      { action: "shell", resource: "cp-third", effect: "allow", match: "exact", at },
    ])
    takeInstallApproval(midCall)
    // While the install is running, the user revokes the permanent rule in Settings.
    writeDoc([{ action: "shell", resource: "cp-third", effect: "allow", match: "exact", at }])
    settleInstall(midCall, "failed")
    expect(approvedBefore("ses_mid_revoke", line)).toBe(false)
    expect(approvedBefore("ses_mid_revoke", [line[0]!])).toBe(false)

    // Item 1b: if an earlier allow-once failed (`failed` populated), and then a permanent rule runs and is revoked
    // mid-install before failing, the permanent rule superseded the old one-time retry so the next try still asks.
    const onceCall = call("ses_supersede", "call_once")
    writeDoc([])
    recordInstallApproval(onceCall, [["npm", "i", "-g", "cp-third"]], {
      cwd: "/p",
      line,
      installs: [line[0]!],
      isSaved: () => coversInstall([line[0]!]),
    })
    takeInstallApproval(onceCall)
    settleInstall(onceCall, "failed")
    expect(approvedBefore("ses_supersede", [line[0]!])).toBe(true)
    const savedCall = call("ses_supersede", "call_saved")
    writeDoc([
      { action: "shell", resource: "npm i -g cp-third", effect: "allow", match: "exact", at },
      { action: "shell", resource: "cp-third", effect: "allow", match: "exact", at },
    ])
    recordInstallApproval(savedCall, [["npm", "i", "-g", "cp-third"]], {
      cwd: "/p",
      line,
      installs: [line[0]!],
      isSaved: () => coversInstall([line[0]!]),
      saved: true,
    })
    takeInstallApproval(savedCall)
    writeDoc([])
    settleInstall(savedCall, "failed")
    expect(approvedBefore("ses_supersede", [line[0]!])).toBe(false)

    // Item 3: literal folder rules cover the folder and sub-folders below it on whole path components, never siblings.
    writeDoc([
      { action: "external_directory", resource: "/outside/one/*", effect: "allow", at },
      { action: "external_directory_read", resource: "/outside/QA?", effect: "allow", match: "exact", at },
      { action: "external_directory_read", resource: "/outside/*", effect: "allow", match: "exact", at },
    ])
    for (const [action, probe, expected] of [
      ["external_directory", "/outside/one/*", true],
      ["external_directory", "/outside/one/within/*", true],
      ["external_directory", "/outside/one/within/notes.md", true],
      ["external_directory", "/outside/one-more/*", false],
      ["external_directory_read", "/outside/QA?/*", true],
      ["external_directory_read", "/outside/QA?/within/*", true],
      ["external_directory_read", "/outside/QA?/notes.md", true],
      ["external_directory_read", "/outside/QA1/*", false],
      ["external_directory_read", "/outside/QA1/within/*", false],
      ["external_directory_read", "/outside/QA?/../QA1/*", false],
      ["external_directory_read", "/outside/*/*", true],
      ["external_directory_read", "/outside/*/within/*", true],
      ["external_directory_read", "/outside/other/*", false],
    ] as const) {
      expect(capabilityRulesAllow(readSaved(), action, [probe])).toBe(expected)
    }

    // P0 Finding 3: a folder rule saved under its canonical path covers writes/reads requested through a symlink to it,
    // while a symlink inside an allowed folder pointing outside stays closed.
    const realAllowed = realpathSync(mkdtempSync(path.join(dir, "real-private-")))
    const otherReal = realpathSync(mkdtempSync(path.join(dir, "other-secret-")))
    const linkToAllowed = path.join(dir, "work-out-link")
    const escapeInsideAllowed = path.join(realAllowed, "escape-link")
    symlinkSync(realAllowed, linkToAllowed)
    symlinkSync(otherReal, escapeInsideAllowed)
    writeDoc([
      { action: "external_directory", resource: `${realAllowed}/*`, effect: "allow", at },
      { action: "external_directory_read", resource: realAllowed, effect: "allow", match: "exact", at },
    ])
    expect(capabilityRulesAllow(readSaved(), "external_directory", [`${linkToAllowed}/*`])).toBe(true)
    expect(capabilityRulesAllow(readSaved(), "external_directory", [`${linkToAllowed}/new-sub/a.txt`])).toBe(true)
    expect(capabilityRulesAllow(readSaved(), "external_directory_read", [`${linkToAllowed}/*`])).toBe(true)
    expect(capabilityRulesAllow(readSaved(), "external_directory", [`${escapeInsideAllowed}/*`])).toBe(false)
    expect(capabilityRulesAllow(readSaved(), "external_directory_read", [`${escapeInsideAllowed}/secret.txt`])).toBe(false)

    // Audit A-2: a saved folder rule is a fixed real-directory identity, never a path to re-resolve later.
    // Replacing the granted directory path with a symlink to `otherReal` transfers no grant to `otherReal`.
    renameSync(realAllowed, `${realAllowed}-moved`)
    symlinkSync(otherReal, realAllowed)
    expect(capabilityRulesAllow(readSaved(), "external_directory", [`${otherReal}/*`])).toBe(false)
    expect(capabilityRulesAllow(readSaved(), "external_directory_read", [`${otherReal}/*`])).toBe(false)
    expect(capabilityRulesAllow(readSaved(), "external_directory", [`${realAllowed}/*`])).toBe(false)
    expect(capabilityRulesAllow(readSaved(), "external_directory_read", [`${realAllowed}/*`])).toBe(false)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
