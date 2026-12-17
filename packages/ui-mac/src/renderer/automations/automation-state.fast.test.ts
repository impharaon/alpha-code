// 自动化主区与左栏用同一筛选(SPEC-desktop-execution-feedback AC-09 / BR-09,DESIGN §4.2):主区、操作对象与可见选择一致,
// 零项筛选不回退到筛选外的任务,回到有结果的范围后仍是原来选的那条。
import { afterEach, expect, test } from "bun:test"
import { resolveAutomationView, setAutomationFilter, showAutomation } from "./automation-state"

const tasks = [
  { id: "standup", execution: "local" as const },
  { id: "reply", execution: "local" as const },
]

afterEach(() => {
  showAutomation(undefined)
  setAutomationFilter("all")
})

test("本机任务切到零项筛选(云端)⇒ empty,不显示筛选外的任务", () => {
  showAutomation({ kind: "task", id: "reply" })
  setAutomationFilter("cloud")
  expect(resolveAutomationView(tasks, false)).toEqual({ kind: "empty" })
})

test("回到有结果的范围 ⇒ 仍是原来选的那条", () => {
  showAutomation({ kind: "task", id: "reply" })
  setAutomationFilter("cloud")
  setAutomationFilter("local")
  expect(resolveAutomationView(tasks, false)).toEqual({ kind: "task", id: "reply" })
})

test("没选过 ⇒ 当前筛选下的第一条;一条都没有且看的是全部 ⇒ 新建表单(原有入口)", () => {
  setAutomationFilter("local")
  expect(resolveAutomationView([{ id: "cloud-1", execution: "cloud" }, ...tasks], false)).toEqual({ kind: "task", id: "standup" })
  setAutomationFilter("all")
  expect(resolveAutomationView([], false)).toEqual({ kind: "new" })
  setAutomationFilter("cloud")
  expect(resolveAutomationView([], false)).toEqual({ kind: "empty" })
})

test("点了新建 ⇒ 新建表单,不受筛选影响;清单还在读 ⇒ undefined", () => {
  showAutomation({ kind: "new" })
  setAutomationFilter("cloud")
  expect(resolveAutomationView(tasks, false)).toEqual({ kind: "new" })
  showAutomation(undefined)
  expect(resolveAutomationView(tasks, true)).toBeUndefined()
})
