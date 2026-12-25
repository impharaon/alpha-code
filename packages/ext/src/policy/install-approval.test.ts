import { expect, test } from "bun:test"
import { approvedBefore as tries, type CommandEnd, recordInstallApproval, recordInstallOutcome, settleInstall, takeInstallApproval, installedProgramFolders } from "./install-approval"
import { sameInstall } from "./software-install"
import { capabilityRulesAllow } from "./store"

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

test("a compound install saved per command is recognized as saved so revoking after failure asks again", () => {
  const line = ["npm i -g cp-third", "cp-third"]
  let saved = [
    { action: "shell", resource: "npm i -g cp-third", effect: "allow" as const, match: "exact" as const },
    { action: "shell", resource: "cp-third", effect: "allow" as const, match: "exact" as const },
  ]
  const isSaved = (resources: readonly string[]) =>
    resources.every((resource) =>
      capabilityRulesAllow(saved, "shell", [resource])
      || saved.some((rule) => rule.action === "shell" && sameInstall(rule.resource, resource)),
    )

  expect(isSaved(line)).toBe(true)
  expect(isSaved(["npm install --global cp-third"])).toBe(true)

  const at = call("ses_compound", "call_1")
  recordInstallApproval(at, [["npm", "i", "-g", "cp-third"]], { cwd: "/p", line, installs: [line[0]!], isSaved: () => isSaved([line[0]!]) })
  takeInstallApproval(at)
  settleInstall(at, "failed")

  // Revoking the saved install rule must not leave a hidden failed-retry bypass.
  saved = saved.filter((rule) => rule.resource !== "npm i -g cp-third")
  expect(isSaved(line)).toBe(false)
  expect(approvedBefore("ses_compound", line)).toBe(false)
  expect(approvedBefore("ses_compound", [line[0]!])).toBe(false)
})
