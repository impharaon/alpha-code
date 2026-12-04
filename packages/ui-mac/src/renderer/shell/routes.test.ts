import { describe, expect, test } from "bun:test"
import { encodeDirectory, hrefFor } from "../../shared/route-manifest"
import { notificationFor } from "./notifications"
import { resolveShellRoute } from "./routes"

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
  const idle = { type: "session.idle", properties: { sessionID: "s" } } as never
  const asked = { type: "permission.asked", properties: { sessionID: "s", permission: "bash" } } as never
  const failed = { type: "session.error", properties: { sessionID: "s", error: { data: { message: "boom" } } } } as never

  test("each kind notifies only when its switch is on", () => {
    expect(notificationFor(idle, on)?.kind).toBe("agent")
    expect(notificationFor(asked, on)).toMatchObject({ kind: "permissions", body: "bash" })
    expect(notificationFor(failed, on)).toMatchObject({ kind: "errors", body: "boom" })
    expect(notificationFor(idle, { ...on, agent: false })).toBeUndefined()
    expect(notificationFor(asked, { ...on, permissions: false })).toBeUndefined()
    expect(notificationFor(failed, { ...on, errors: false })).toBeUndefined()
    expect(notificationFor(idle, undefined)).toBeUndefined()
  })
})
