import { expect, test } from "bun:test"
import { resolveTemplate } from "@solid-primitives/i18n"
import { dict as en } from "../renderer/i18n/en"
import { dict as zh } from "../renderer/i18n/zh"
import { mcpAppRailView, mcpTaskCardView, mcpTaskPercent, skillConsentBarView, type McpText } from "./mcp-extension-views"

const JARGON = /SEP-|SHA|MRTR|io\.modelcontextprotocol|WebContentsView|CSP|digest|摘要/
const textFor = (dictionary: Record<string, string>): McpText => (key, params) => resolveTemplate(dictionary[key]!, params)
const text = textFor(zh)
const textEn = textFor(en)

test("first-time consent bar asks once for the server's skills with allow / not-now", () => {
  const view = skillConsentBarView({ kind: "first", serverName: "Docs", skills: [{ name: "写周报", description: "按模板生成" }, { name: "查资料" }] }, text)
  expect(view.title).toBe("允许使用来自「Docs」的 2 项技能？")
  expect([view.primary.label, view.secondary.label]).toEqual(["允许", "暂不使用"])
  expect(view.toggle).toBeUndefined()
  expect(JSON.stringify(view)).not.toMatch(JARGON)
})

test("update bar keeps one-click allow visible while collapsed; expanding only reveals the changes", () => {
  const base = { kind: "updated" as const, serverName: "Docs", skill: { name: "写周报" }, changes: [{ kind: "added" as const, text: "新增附件模板" }, { kind: "removed" as const, text: "旧说明" }], rootText: { current: "# 新正文" } }
  const collapsed = skillConsentBarView({ ...base, expanded: false }, text)
  expect(collapsed.title).toBe("「写周报」内容已更新，需重新允许")
  expect(collapsed.primary).toEqual({ label: "允许更新", decision: "allow" })
  expect(collapsed.toggle).toEqual({ label: "查看改动", expanded: false }, text)
  expect(collapsed.changes).toBeUndefined()
  const expanded = skillConsentBarView({ ...base, expanded: true }, text)
  expect(expanded.primary.label).toBe("允许更新")
  expect(expanded.changes).toEqual([{ label: "新增", text: "新增附件模板" }, { label: "移除", text: "旧说明" }])
  expect(expanded.rootText).toBe("# 新正文")
})

test("task progress is real or indeterminate, never invented", () => {
  expect(mcpTaskPercent({ completed: 2, total: 5 })).toBe(40)
  for (const bad of [undefined, { completed: 1, total: 0 }, { completed: 3, total: 2 }, { completed: -1, total: 2 }, { completed: Number.NaN, total: 2 }]) expect(mcpTaskPercent(bad)).toBeUndefined()
  const working = { status: "working" as const, cancelRequested: false, transport: "connected" as const }
  expect(mcpTaskCardView(working, text)).toMatchObject({ label: "正在后台处理…", percent: undefined, cancel: { label: "取消", disabled: false } })
  expect(mcpTaskCardView({ ...working, progress: { completed: 13, total: 20 } }, text).label).toBe("进度 65%")
})

test("cancel shows 正在取消… until the server reports a final state", () => {
  const cancelling = mcpTaskCardView({ status: "working", cancelRequested: true, transport: "connected" }, text)
  expect(cancelling).toMatchObject({ label: "正在取消…", busy: true, cancel: { disabled: true } })
  expect(mcpTaskCardView({ status: "cancelled", cancelRequested: true, transport: "connected" }, text)).toEqual({ label: "已取消", busy: false })
  const completed = mcpTaskCardView({ status: "completed", cancelRequested: false, transport: "connected", resultSummary: "共 3 页", artifacts: [{ name: "报告.pdf", uri: "x" }] }, text)
  expect(completed).toMatchObject({ label: "已完成", resultSummary: "共 3 页" })
  expect(completed.cancel).toBeUndefined()
  expect(mcpTaskCardView({ status: "failed", cancelRequested: false, transport: "connected", statusMessage: "服务不可用" }, text)).toMatchObject({ label: "未能完成", detail: "服务不可用" })
})

test("rail notice is plain, never echoes the address, and offers dismiss / close", () => {
  const view = mcpAppRailView({ viewId: "v", owner: { serverKey: "s", sessionID: "a", toolCallID: "t" }, resourceUri: "ui://chart", title: "销售图表", serverName: "BI", status: "open", notice: { reason: "request-denied", message: "https://x.example/?token=secret" } }, text)
  expect(view.notice?.text).toBe("已阻止该视图访问未允许的地址")
  expect(JSON.stringify(view)).not.toContain("secret")
  expect(view.notice?.actions.map((action) => action.action)).toEqual(["dismiss-notice", "close"])
  expect(mcpAppRailView({ viewId: "v", owner: { serverKey: "s", sessionID: "a", toolCallID: "t" }, resourceUri: "ui://chart", title: "t", serverName: "BI", status: "closed" }, text)).toEqual({ title: "t", serverName: "BI", open: false })
})

test("English copy mirrors every state in plain language, without protocol terms", () => {
  const consent = skillConsentBarView({ kind: "first", serverName: "Docs", skills: [{ name: "Report" }] }, textEn)
  expect([consent.title, consent.primary.label, consent.secondary.label]).toEqual(["Allow 1 skill from \u201cDocs\u201d?", "Allow", "Not now"])
  expect(skillConsentBarView({ kind: "first", serverName: "Docs", skills: [{ name: "a" }, { name: "b" }] }, textEn).title).toBe("Allow 2 skills from \u201cDocs\u201d?")
  const updated = skillConsentBarView({ kind: "updated", serverName: "Docs", skill: { name: "Report" }, changes: [{ kind: "changed", text: "x" }], expanded: true }, textEn)
  expect([updated.primary.label, updated.toggle?.label, updated.changes?.[0]?.label]).toEqual(["Allow update", "Hide changes", "Changed"])
  const working = { status: "working" as const, cancelRequested: false, transport: "connected" as const }
  expect(mcpTaskCardView({ ...working, progress: { completed: 1, total: 4 } }, textEn).label).toBe("Progress 25%")
  expect(mcpTaskCardView({ ...working, cancelRequested: true }, textEn).label).toBe("Cancelling\u2026")
  const rail = mcpAppRailView({ viewId: "v", owner: { serverKey: "s", sessionID: "a", toolCallID: "t" }, resourceUri: "ui://chart", title: "t", serverName: "BI", status: "open", notice: { reason: "external-link-blocked", message: "m" } }, textEn)
  expect(rail.notice?.text).toBe("An outside link was blocked")
  const copy = Object.entries(en).filter(([key]) => key.startsWith("codepuppy.mcp.")).concat(Object.entries(zh).filter(([key]) => key.startsWith("codepuppy.mcp.")))
  // #1886: the tool card's view trigger adds one key per language (52 → 54).
  expect(copy.length).toBe(54)
  expect(copy.filter(([, value]) => JARGON.test(value))).toEqual([])
})
