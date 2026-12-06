import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"

const core = readFileSync(join(import.meta.dir, "review-core.ts"), "utf8")
const container = readFileSync(join(import.meta.dir, "review-panel.tsx"), "utf8")
const view = readFileSync(join(import.meta.dir, "review-panel-view.tsx"), "utf8")
const css = readFileSync(join(import.meta.dir, "review-panel.css"), "utf8")
const workspace = readFileSync(join(import.meta.dir, "../../session-workspace/codepuppy-session-workspace.tsx"), "utf8")
const shell = readFileSync(join(import.meta.dir, "../../session-workspace/session-workspace-shell.tsx"), "utf8")

describe("REQ-125 C2 review panel behavior", () => {
  test("real Solid mount covers list, folds, split, empty states, reset, and comment entry", () => {
    const result = Bun.spawnSync({
      cmd: [
        process.execPath,
        "test",
        resolve(import.meta.dir, "../../../../../test-component/session-rail-review.cases.ts"),
      ],
      cwd: resolve(import.meta.dir, "../../../../.."),
      env: process.env,
    })
    const output = `${result.stdout.toString()}${result.stderr.toString()}`
    if (result.exitCode !== 0) throw new Error(output)
    expect(output).toContain("25 pass")
    expect(output).toContain("0 fail")
  })
})

describe("REQ-125 C2 I1 whitelist and token static ratchets", () => {
  const shipped = { core, container, view }

  test("review sources never import upstream session components or touch upstream DOM", () => {
    const forbidden = [
      "@pierre/",
      "app/pages/session",
      "app/src/pages",
      "MessageTimeline",
      "MessagePart",
      "basic-tool",
      "tool-error-card",
      "querySelector",
      "MutationObserver",
      "innerHTML",
      "createElement(",
    ]
    Object.values(shipped).forEach((source) => forbidden.forEach((token) => expect(source).not.toContain(token)))
  })

  test("data flows only through the typed channel in the container; the view is channel-free", () => {
    expect(container).toContain('import { useServerSync } from "../../../stores/engine-sync"')
    // REQ-142: the panel projects the latest turn's diffs from the synced message
    // store; the structurally-dead session_diff channel must stay gone.
    expect(container).toContain("turnDiffsOf(")
    expect(container).not.toContain("session_diff")
    expect(view).not.toContain("stores/engine-sync")
    // The diff itself is never recomputed: the server patch is parsed with the
    // whitelisted jsdiff engine, in core only.
    expect(core).toContain('from "diff"')
    expect(view).not.toContain('from "diff"')
    expect(container).not.toContain('from "diff"')
  })

  test("async loads and view state are bound to the C1 session identity (I8)", () => {
    expect(container).toContain("props.live.accepts(")
    expect(container).toContain("reviewIdentityKeyOf(")
    expect(view).toContain("props.resetKey")
  })

  test("panel CSS uses only --a-* tokens and respects reduced motion", () => {
    expect(
      [...css.matchAll(/var\((--[^,)]+)/g)].map((match) => match[1]).filter((token) => !token?.startsWith("--a-")),
    ).toEqual([])
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|oklch\(/i)
    expect(css).toContain("@media (prefers-reduced-motion: reduce)")
  })

  test("#1958 R1 the line \"+\" keeps its own size and colour over the shared icon-button rules", () => {
    // `.ui-iconbtn.sm` (24px) and `.ui-iconbtn:hover` (transparent) are 0,2,0: an unscoped `.a-rvw-cmt` loses to both.
    const rule = (selector: string) => css.match(new RegExp(`(?:^|\\n)${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*\\{([^}]*)\\}`))?.[1] ?? ""
    expect(css).not.toMatch(/(?:^|\n)\.a-rvw-cmt\s*\{/)
    const base = rule(".a-rvw-root .ui-iconbtn.a-rvw-cmt")
    expect(base).toContain("width: 17px")
    expect(base).toContain("height: 17px")
    expect(base).toContain("background: var(--a-accent-solid)")
    const hover = rule(".a-rvw-root .ui-iconbtn.a-rvw-cmt:hover")
    expect(hover).toContain("background: var(--a-accent-solid)")
    expect(hover).toContain("color: var(--a-text-on-accent)")
  })

  test("the shell exposes the rail slot and the workspace wires the review panel into it", () => {
    expect(shell).toContain("SessionRailPanelRenderers")
    expect(shell).toContain('state.rendererFor("review")?.(rail)')
    expect(workspace).toContain("SessionRailReviewPanel")
    // Production assembly must hand the rail api through, or the files→review
    // linkage silently dies at the last joint (integration audit Major-1).
    expect(workspace).toMatch(/review: \(rail\) => \(\s*<SessionRailReviewPanel\s+live=\{live\}\s+rail=\{rail\}/)
    expect(container).toContain("props.rail?.reviewTarget()")
    expect(container).toContain("focusTarget={focus()}")
    // #1958: the production mount hands the session-level comment store and the chip jump through.
    expect(workspace).toContain("comments={sessionReviewComments}")
    expect(workspace).toContain("focusRequest={reviewFocusRequest}")
    expect(workspace).toContain("selectReviewComment={jumpToReviewComment}")
  })
})
