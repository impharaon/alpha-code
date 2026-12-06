import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import {
  canEditUserMessageForSession,
  createSessionEditUserMessageHandler,
  discardStaleEditRequest,
} from "./session-edit-user-message"
import { identityKey, type CodePuppySessionLiveSnapshot } from "./session-workspace-core"

const tsx = readFileSync(join(import.meta.dir, "codepuppy-session-workspace.tsx"), "utf8")
const shell = readFileSync(join(import.meta.dir, "session-workspace-shell.tsx"), "utf8")
const dock = readFileSync(join(import.meta.dir, "session-composer-dock.tsx"), "utf8")
const composerMount = readFileSync(join(import.meta.dir, "session-composer-mount.tsx"), "utf8")
const dockCore = readFileSync(join(import.meta.dir, "session-dock-core.ts"), "utf8")
const permissionFeed = readFileSync(join(import.meta.dir, "session-permission-feed.ts"), "utf8")
const css = readFileSync(join(import.meta.dir, "session-workspace.css"), "utf8")
const rendererIndex = readFileSync(join(import.meta.dir, "../../index.tsx"), "utf8")
// ADR-056:旧侧栏(sidebar/codepuppy-sidebar.tsx)与冻结的 codepuppy-app 已退役;窗口外框与对话侧栏归 shell/,
// 顶栏是设计系统 AppShell 的 `.tb`。
const sidebar = readFileSync(join(import.meta.dir, "../../shell/chat-sidebar.tsx"), "utf8")
const windowFrame = readFileSync(join(import.meta.dir, "../../design-system/spatial/app-shell.tsx"), "utf8")
const frameCss = readFileSync(join(import.meta.dir, "../../design-system/components.css"), "utf8")
const shellCss = readFileSync(join(import.meta.dir, "../../shell/shell.css"), "utf8")

describe("REQ-125 C1b seam skeleton mount", () => {
  test("real Solid mount covers the skeleton, host toggles, and both status states", () => {
    const result = Bun.spawnSync({
      cmd: [
        process.execPath,
        "test",
        resolve(import.meta.dir, "../../../../test-component/session-workspace.cases.ts"),
      ],
      cwd: resolve(import.meta.dir, "../../../.."),
      env: process.env,
    })
    const output = `${result.stdout.toString()}${result.stderr.toString()}`
    if (result.exitCode !== 0) throw new Error(output)
    // 判据只有「子进程绿」:钉总数会在别人合法新增一条用例时误红,而 `toContain("0 fail")`
    // 反过来能被 "10 fail" 匹配上 —— 取回真实数字再比,并要求至少跑过一条。
    const fail = output.match(/(\d+) fail\b/)?.[1]
    const pass = Number(output.match(/(\d+) pass\b/)?.[1] ?? 0)
    expect({ fail, ran: pass > 0 }).toEqual({ fail: "0", ran: true })
  })
})

describe("REQ-125 #862 edit resend production behavior", () => {
  const identity = { serverKey: "sidecar", directory: "/tmp/workspace", sessionID: "ses_1" }
  const intent = { sessionID: "ses_1", messageID: "msg_1", text: "完整原文" }
  const snapshot: CodePuppySessionLiveSnapshot = {
    identity,
    project: "workspace",
    title: "session",
    activity: "running",
  }

  test("unknown and child session metadata fail closed", () => {
    expect(canEditUserMessageForSession(identity, undefined)).toBe(false)
    expect(
      canEditUserMessageForSession(identity, {
        id: "ses_1",
        directory: "/tmp/workspace",
        title: "session",
        parentID: "parent",
      }),
    ).toBe(false)
    expect(canEditUserMessageForSession(identity, { id: "ses_1", directory: "/tmp/workspace", title: "session" })).toBe(
      true,
    )
  })

  test("same-session prefill survives while an identity switch discards it", () => {
    let request: Parameters<typeof discardStaleEditRequest>[0] = {
      identityKey: identityKey(identity),
      revision: 1,
      text: intent.text,
    }
    const discard = () => (request = undefined)

    discardStaleEditRequest(request, identity, discard)
    expect(request).toBeDefined()
    discardStaleEditRequest(request, { ...identity, sessionID: "ses_2" }, discard)
    expect(request).toBeUndefined()
  })

  test("engine error blocks prefill, preserves the reason, and reports failure", async () => {
    const calls: string[] = []
    const applied: unknown[] = []
    const rejected: unknown[] = []
    const engineError = { code: "revert-rejected" }
    const handler = createSessionEditUserMessageHandler({
      current: () => snapshot,
      accepts: () => true,
      canEdit: () => true,
      session: () => ({
        abort: async () => void calls.push("abort"),
        revert: async () => (calls.push("revert"), { error: engineError }),
      }),
      apply: (request) => applied.push(request),
      reject: (error) => rejected.push(error),
    })

    await handler(intent)
    expect(calls).toEqual(["abort", "revert"])
    expect(applied).toEqual([])
    expect(rejected).toHaveLength(1)
    expect((rejected[0] as Error & { cause?: unknown }).cause).toBe(engineError)
  })

  test("in-flight duplicate reuses one revert and an identity switch never prefills", async () => {
    let resolveRevert!: (value: unknown) => void
    const reverted = new Promise<unknown>((resolve) => (resolveRevert = resolve))
    let accepted = true
    let revertCalls = 0
    const applied: unknown[] = []
    const handler = createSessionEditUserMessageHandler({
      current: () => ({ ...snapshot, activity: "idle" }),
      accepts: () => accepted,
      canEdit: () => true,
      session: () => ({
        abort: async () => {},
        revert: async () => (revertCalls++, reverted),
      }),
      apply: (request) => applied.push(request),
      reject: () => {},
    })

    const first = handler(intent)
    const duplicate = handler(intent)
    await Promise.resolve()
    expect(revertCalls).toBe(1)
    accepted = false
    resolveRevert({ data: true })
    await Promise.all([first, duplicate])
    expect(applied).toEqual([])
  })
})

describe("REQ-125 C1b I1 and Recovery static ratchets", () => {
  test("does not import or query upstream session DOM and no longer embeds SessionPage", () => {
    const forbidden = [
      "app/src/pages/session",
      "MessageTimeline",
      "MessagePart",
      "basic-tool",
      "tool-error-card",
      "querySelector",
      "MutationObserver",
      "UpstreamSessionLeaf",
      "SessionPage",
    ]
    forbidden.forEach((token) =>
      expect(`${tsx}\n${shell}\n${dock}\n${composerMount}\n${dockCore}\n${permissionFeed}`).not.toContain(token),
    )
    expect(tsx).not.toContain("preloadSessionLeaf")
    expect(sidebar).not.toContain("preloadSessionLeaf")
    expect(tsx).toContain("useServer()")
    expect(tsx).toContain("useServerSync()")
    expect(tsx).toContain("<SessionLiveProvider")
  })

  test("uses one alpha 46px topbar and only --a-* CSS variables", () => {
    expect(shell.match(/<header\b/g)).toHaveLength(1)
    expect(css.match(/\.a-swk-topbar \{[^}]*\}/)?.[0]).toContain("height: 46px")
    expect(
      [...css.matchAll(/var\((--[^,)]+)/g)].map((match) => match[1]).filter((token) => !token.startsWith("--a-")),
    ).toEqual([])
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|oklch\(/i)
    expect(css).toContain("@media (prefers-reduced-motion: reduce)")
  })

  test("child-session state is mutually exclusive with a sendable composer (zero promptAsync path when child)", () => {
    // SessionComposerMount hosts the only send surface (CodePuppyComposer). It must mount exactly
    // once, and only as the fallback of the childSession() gate — so a child session renders
    // just the child card, with no composer host and hence no reachable prompt/send/promptAsync
    // path. The composer itself lives only inside the mount wrapper, never directly in the dock.
    expect(dock.match(/<SessionComposerMount\b/g)).toHaveLength(1)
    expect(dock).not.toContain("<CodePuppyComposer")
    expect(dock).toMatch(
      /when=\{childSession\(\)\}[\s\S]*?fallback=\{[\s\S]*?<SessionComposerMount\b[\s\S]*?SessionChildCard/,
    )
    expect(composerMount.match(/<CodePuppyComposer\b/g)).toHaveLength(1)
  })

  test("composer instance is keyed by identity; the per-identity stash captures/restores on remount (I8-bound)", () => {
    // The gate unmounts the composer when a session turns out to be a child (info late). A
    // per-identity draft stash captures the draft on that unmount and re-injects it on remount,
    // so unmount is not unrecoverable loss. The stash is window-level (#1957): the dock itself
    // remounts on a project switch, so a stash created inside it would drop every draft.
    expect(dock).toContain('import { sessionDraftStash } from "../../stores/session-drafts"')
    expect(dock).not.toContain("createComposerDraftStash")
    expect(dock).toMatch(/<SessionComposerMount\b[\s\S]*?drafts=\{draftStash\}/)
    // Root fix (round 4): the composer instance is KEYED by identity — a same-workspace session
    // switch tears down the old instance (its cleanup captures under its own keyed key) and
    // mounts a fresh one for the new identity. Key and instance lifecycle are one, so there is no
    // "frozen key vs reactive directory" split: continued edits after a switch land in the new key.
    expect(composerMount).toContain("const key = identityKey(props.identity())")
    expect(composerMount).toContain("when={mount()}")
    expect(composerMount).toContain("keyed")
    // restore/capture use the memoized mounted identity key, never a cleanup-time re-read of identity().
    expect(composerMount).toContain("const draft = props.drafts.restore(key)")
    expect(composerMount).toContain("initialText={mounted.initialText}")
    expect(composerMount).toMatch(/onDraftSnapshot=\{[^}]*props\.drafts\.capture\(mounted\.key,\s*draft\)/)
    expect(composerMount).not.toMatch(/capture\(identityKey\(/)
    // Identity undefined ⇒ no composer, just a light placeholder (mounts once identity resolves;
    // avoids the empty-key drop).
    expect(composerMount).toContain("a-swk-composer-pending")
  })

  test("`#1399`:dock 发布的「等你」信号经 workspace 的 signal 进时间线;审批卡不搬进时间线", () => {
    expect(tsx).toContain("publishTurnWait={setTurnWait}")
    expect(tsx).toContain("turnWait={turnWait}")
    expect(dock).toContain("approvalSource: pendingApprovals()[0]?.tool")
    expect(dockCore).toContain("export function turnWaitOf(")
    expect(tsx).not.toContain("PermissionDialog")
  })

  test("#862 编辑重发接入 fail-closed session info 闸与生产行为函数", () => {
    expect(tsx).toContain("canEditUserMessageForSession")
    expect(tsx).toContain("createSessionEditUserMessageHandler")
    expect(tsx).toContain("discardStaleEditRequest(editRequest(), current()?.identity")
    expect(tsx).toContain('pushToast({ kind: "error", title: t("codepuppy.timeline.editResendFailed") })')
    expect(dock).toContain("editRequest={props.editRequest}")
    expect(composerMount).toContain("edit?.identityKey === key")
    expect(composerMount).toContain("revision: edit.revision")
  })

  test("the window chrome owns the single top bar and its drag region; the workspace only fills its title slot (#574)", () => {
    // ADR-056:上游 NewLayout 的 `ownsTitlebar` 标记随冻结前端退役;常驻顶栏现在是设计系统 AppShell 的 `.tb`
    // (窗口拖拽区),右侧交互件从拖拽区挖出。工作区只把面包屑渲染进标题槽(topbarTitleHost),没有外框时才自带 .a-swk-topbar。
    expect(windowFrame.match(/<header\b/g)).toHaveLength(1)
    expect(windowFrame).toContain(`<header class="tb">`)
    expect(frameCss.match(/\.ui-root \.tb \{[^}]*\}/)?.[0]).toContain("app-region: drag")
    expect(shellCss).toMatch(/\.ui-app-shell \.tb-right \* \{[^}]*app-region: no-drag/)
    expect(shell).toContain("topbarTitleHost")
    // 无外框的回退顶栏(组件用例)仍是拖拽区。
    expect(css.match(/\.a-swk-topbar \{[^}]*\}/)?.[0]).toContain("app-region: drag")
    expect(css).toMatch(/\.a-swk-topbar :is\([^)]*button[^)]*\) \{[^}]*app-region: no-drag/)
    // REQ-126 AC7(#658):浮动终端/审查开关整块退休,遮它的规则也不得留下。
    const chromeCss = readFileSync(join(import.meta.dir, "../../sidebar/sidebar.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "")
    expect(chromeCss).not.toContain("codepuppy-topbar-right")
  })

  test("keeps the single session composition and existing Alpha Recovery boundary", () => {
    // ADR-056:会话叶由窗口路由(index.tsx 的 ChatMain)直接挂,不再经冻结 AppInterface 的 surface 接缝。
    expect(rendererIndex.match(/<CodePuppySessionWorkspace\b/g)).toHaveLength(1)
    expect(rendererIndex).toMatch(/<SurfaceBoundary surface="session">\s*<CodePuppySessionWorkspace projects=\{props\.projects\} \/>/)
    expect(tsx).toContain(`<SurfaceBoundary surface="session">`)
    expect(tsx).not.toMatch(/fallback|legacy/i)
  })

  // `#1361` 的接线锚 —— **不是行为闸**(理由同本文件其余接线锚:bun 下加载不了这棵组件树)。
  // 行为半场在 settings-directory.test.ts:那里直测「侧栏清单缺这一格时回落到活会话身份」。
  // 这三行罩的是它够不到的那一半:会话页真的登记了、离开时真的注销了、壳真的消费了带回落的那个查表。
  // 少了登记这一端,行为闸照绿而缺陷原样回来(设置页永远拿不到登记)。
  test("`#1361`:会话页登记活会话身份,壳层设置面据此回落", () => {
    expect(tsx).toContain(`createEffect(() => publishActiveSessionIdentity(current()?.identity))`)
    expect(tsx).toContain(`onCleanup(() => publishActiveSessionIdentity(undefined))`)
    // 新外壳(#1911 3A):设置与定制中心「本项目」读壳层的当前工作区,它与会话页同源 —— 引擎登记的会话目录;
    // 重连中还没重新定位时沿用这个会话上次解析过的目录(DESIGN-v033-core-reliability §4.2,#1920),没有会话才取草稿的目录。
    expect(rendererIndex).toContain(`const located = id ? sync.session.directoryOf(id) : undefined`)
    expect(rendererIndex).toContain(`const directory = id ? (located ?? untrack(() => windowWorkspace.lastSessionDirectory(id))) : draft ? tabs.draft(draft)?.directory : undefined`)
    expect(rendererIndex).toContain(`directory={workspaceDirectory}`)
  })
})
