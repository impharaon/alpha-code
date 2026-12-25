import { expect, test } from "bun:test"
import { approvedBefore, recordInstallApproval, recordInstallOutcome, settleInstall, takeInstallApproval, installedProgramFolders } from "./install-approval"

const install = "npm i -g x"
const call = (sessionID: string, callID: string) => ({ sessionID, messageID: "msg_1", callID })
/** The user allows `line`, whose install is `npm i -g x`, and it ends as `succeeded` says. */
function ran(sessionID: string, line: string[], succeeded: boolean | undefined) {
  const at = call(sessionID, `call_${Math.random()}`)
  recordInstallApproval(at, [["npm", "i", "-g", "x"]], line, [install])
  takeInstallApproval(at)
  return settleInstall(at, succeeded)
}

test("an approved install that failed is approved for the next try of the same, in that chat, until it has worked", () => {
  ran("ses_1", [install, "x --version"], false)
  // The same line, and the install alone, which is what is left to do.
  expect(approvedBefore("ses_1", [install, "x --version"])).toBe(true)
  expect(approvedBefore("ses_1", [install])).toBe(true)
  // What stood beside it was allowed as a part of that line only.
  expect(approvedBefore("ses_1", ["x --version"])).toBe(false)
  expect(approvedBefore("ses_1", [install, "rm -r y"])).toBe(false)
  expect(approvedBefore("ses_1", [])).toBe(false)
  expect(approvedBefore("ses_2", [install])).toBe(false)
  ran("ses_1", [install, "x --version"], true)
  expect(approvedBefore("ses_1", [install])).toBe(false)
  expect(approvedBefore("ses_1", [install, "x --version"])).toBe(false)
})

test("a declined install, one that was stopped and one in the background approve nothing further", () => {
  // Nobody took the approval: the card was declined, and no command was started.
  recordInstallApproval(call("ses_3", "call_declined"), [["npm", "i", "-g", "x"]], [install], [install])
  settleInstall(call("ses_3", "call_declined"), false)
  expect(approvedBefore("ses_3", [install])).toBe(false)
  // A stopped call never settles.
  recordInstallApproval(call("ses_3", "call_stopped"), [["npm", "i", "-g", "x"]], [install], [install])
  takeInstallApproval(call("ses_3", "call_stopped"))
  expect(approvedBefore("ses_3", [install])).toBe(false)
  ran("ses_3", [install], undefined)
  expect(approvedBefore("ses_3", [install])).toBe(false)
})

test("an install that stayed in the fence did not work, whatever the shell says of its line", () => {
  const at = call("ses_5", "call_1")
  recordInstallApproval(at, [["brew", "install", "x"]], ["echo $(brew install x)", "brew install x"], ["brew install x"])
  takeInstallApproval(at)
  recordInstallOutcome(at, [{ manager: "brew", folder: "/b/bin", isTheirs: true, found: [], hidden: [], shadowed: [], fenced: true }])
  expect(settleInstall(at, true)).toHaveLength(1)
  expect(approvedBefore("ses_5", ["brew install x"])).toBe(true)
})

test("the folder of a program that answers to no name is looked in by the commands to come", () => {
  const at = call("ses_4", "call_1")
  const outcome = { manager: "npm", isTheirs: true, found: [], hidden: [], shadowed: [] }
  recordInstallOutcome(at, [{ ...outcome, folder: "/found/bin", found: ["x"] }, { ...outcome, folder: "/hidden/bin", hidden: ["y"] }])
  expect(installedProgramFolders()).toEqual(["/hidden/bin"])
  expect(settleInstall(at, true).map((install) => install.folder)).toEqual(["/found/bin", "/hidden/bin"])
  expect(settleInstall(at, true)).toEqual([])
})
