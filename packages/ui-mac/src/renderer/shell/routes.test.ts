import { describe, expect, test } from "bun:test"
import { encodeDirectory, hrefFor } from "../../shared/route-manifest"
import { readdirSync } from "node:fs"
import { join } from "node:path"
import { CODEPUPPY_SETTINGS_DEFAULTS } from "../../shared/settings-adapters"
import { notificationFor, remindsFor, soundFor } from "./notifications"
import { resolveShellRoute } from "./routes"
import { problemItems } from "./palette-problems"

describe("shell route handling", () => {
  test("home, new session and canonical session render", () => {
    expect(resolveShellRoute("/", "", ["local"]).kind).toBe("render")
    expect(resolveShellRoute(hrefFor.session("local", "ses_1"), "", ["local"]).kind).toBe("render")
  })

  test("a bare directory goes to that directory's new-session entry", () => {
    expect(resolveShellRoute(`/${encodeDirectory("/work/app")}`, "", ["local"])).toEqual({
      kind: "redirect",
      href: hrefFor.sessionAdmission("/work/app"),
    })
  })

  test("the legacy session URL moves to the canonical one only when a single server makes it unambiguous", () => {
    const legacy = `/${encodeDirectory("/work/app")}/session/ses_1`
    expect(resolveShellRoute(legacy, "", ["local"])).toEqual({ kind: "redirect", href: hrefFor.session("local", "ses_1") })
    expect(resolveShellRoute(legacy, "", ["a", "b"])).toEqual({ kind: "redirect", href: hrefFor.home() })
    expect(resolveShellRoute(legacy, "", [])).toEqual({ kind: "redirect", href: hrefFor.home() })
  })
})

describe("turn notifications", () => {
  const on = { agent: true, permissions: true, errors: true }
  const idle = { type: "session.idle", properties: { sessionID: "s", owner: "user" } } as never
  const asked = { type: "permission.asked", properties: { sessionID: "s", permission: "bash" } } as never
  const failed = { type: "session.error", properties: { sessionID: "s", error: { data: { message: "boom" } }, owner: "user" } } as never

  test("each kind notifies only when its switch is on", () => {
    expect(notificationFor(idle, on)?.kind).toBe("agent")
    expect(notificationFor(asked, on)).toMatchObject({ kind: "permissions", body: "运行命令" })
    expect(notificationFor(failed, on)).toMatchObject({ kind: "errors", body: "boom" })
    expect(notificationFor(idle, { ...on, agent: false })).toBeUndefined()
    expect(notificationFor(asked, { ...on, permissions: false })).toBeUndefined()
    expect(notificationFor(failed, { ...on, errors: false })).toBeUndefined()
    expect(notificationFor(idle, undefined)).toBeUndefined()
  })

  // UX-12:等待批准的系统通知过去把引擎的动作名原样当正文(bash / external_directory)。
  test("UX-12 等待批准的通知正文说要做什么,不露引擎里的动作名;认不出的说「使用工具」", () => {
    const ask = (permission: string) => ({ type: "permission.asked", properties: { sessionID: "s", permission } }) as never
    expect(notificationFor(ask("external_directory"), on)?.body).toBe("访问项目以外的文件夹")
    expect(notificationFor(ask("webfetch"), on)?.body).toBe("打开网页")
    expect(notificationFor(ask("some_new_tool"), on)?.body).toBe("使用工具")
  })
})

describe("turn sounds", () => {
  const idle = { type: "session.idle", properties: { sessionID: "s", owner: "user" } } as never
  const asked = { type: "permission.asked", properties: { sessionID: "s", permission: "bash" } } as never
  const failed = { type: "session.error", properties: { sessionID: "s", error: { data: { message: "boom" } }, owner: "user" } } as never
  const sounds = CODEPUPPY_SETTINGS_DEFAULTS.sounds

  test("each kind picks the user's clip only when its sound switch is on", () => {
    expect(soundFor(idle, sounds)).toBe(sounds.agent)
    expect(soundFor(asked, sounds)).toBe(sounds.permissions)
    expect(soundFor(failed, sounds)).toBe(sounds.errors)
    expect(soundFor(idle, { ...sounds, agentEnabled: false })).toBeUndefined()
    expect(soundFor(asked, { ...sounds, permissionsEnabled: false })).toBeUndefined()
    expect(soundFor(failed, { ...sounds, errorsEnabled: false })).toBeUndefined()
    expect(soundFor(idle, undefined)).toBeUndefined()
  })

  test("a subagent session's completion and error do not remind; approvals always may", () => {
    const parentOf = (id: string) => (id === "s" ? "root" : undefined)
    expect(remindsFor(idle, parentOf)).toBe(false)
    expect(remindsFor(failed, parentOf)).toBe(false)
    expect(remindsFor(asked, parentOf)).toBe(true)
    expect(remindsFor(idle, () => undefined)).toBe(true)
  })

  // DESIGN-desktop-execution-feedback §4.1:自动化回合由自动化自己的结局通知负责;归属不确定的回合不提醒完成。
  test("automation-owned turns neither remind completion nor error; an unknown owner never reminds completion", () => {
    const with_ = (event: { type: string; properties: Record<string, unknown> }, owner: string) => ({ ...event, properties: { ...event.properties, owner } }) as never
    const idleEvent = { type: "session.idle", properties: { sessionID: "s" } }
    const errorEvent = { type: "session.error", properties: { sessionID: "s", error: { data: { message: "boom" } } } }
    expect(remindsFor(with_(idleEvent, "automation"), () => undefined)).toBe(false)
    expect(remindsFor(with_(idleEvent, "unknown"), () => undefined)).toBe(false)
    expect(remindsFor(with_(errorEvent, "automation"), () => undefined)).toBe(false)
    expect(remindsFor(with_(errorEvent, "unknown"), () => undefined)).toBe(true)
  })

  test("the clips ship with ui-mac itself, including every default", () => {
    const owned = readdirSync(join(import.meta.dir, "../assets/audio")).filter((file) => file.endsWith(".aac")).map((file) => file.slice(0, -4))
    for (const id of [sounds.agent, sounds.permissions, sounds.errors]) expect(owned).toContain(id)
    expect(owned).toHaveLength(45) // 旧设置可选的全部片段,用户以前选过哪一段都还在
  })
})

describe("problems in ⌘K", () => {
  test("each unresolved problem is searchable; one with an action runs it, one without reveals the chat entry", () => {
    const ran: string[] = []
    const items = problemItems(
      [
        { key: "a", title: "模型目录刷新失败", attention: false, action: { label: "重试", run: () => {} } },
        { key: "b", title: "连不上工具服务", detail: "github", attention: false },
      ],
      (key) => ran.push(`take ${key}`),
      () => ran.push("reveal"),
    )
    expect(items.map((item) => [item.group, item.label, item.end])).toEqual([
      ["快捷操作", "模型目录刷新失败", "重试"],
      ["快捷操作", "连不上工具服务", undefined],
    ])
    items.forEach((item) => item.run())
    expect(ran).toEqual(["take a", "reveal"])
  })
})
