// REQ-125 C2 — harness runtime for the data container (`SessionRailReviewPanel`).
// The cases file mocks stores/engine-sync with review-fake-sync BEFORE importing
// this module, so the real container code runs end-to-end against a
// controllable typed channel: real load trigger, real keyed-store reads, real
// identity binding (I8) — behavior, not source-string, assertions.
import { createSignal } from "solid-js"
import { render } from "solid-js/web"
import { sameSessionIdentity, type CodePuppySessionLiveSnapshot } from "../../session-workspace/session-workspace-core"
import type { CodePuppySessionLiveContext } from "../../session-workspace/session-workspace-shell"
import { createSessionReviewComments, type SessionReviewComments } from "../../../stores/session-review-comments"
import { identityKey } from "../../session-workspace/session-workspace-core"
import { SessionRailReviewPanel, type ReviewFocusRequest } from "./review-panel"
import type { ReviewFocusTarget } from "./review-panel-view"

export function containerSnapshotFor(sessionID: string): CodePuppySessionLiveSnapshot {
  return {
    identity: { serverKey: "sidecar", directory: "/tmp/workspace", sessionID },
    project: "workspace",
    title: "整理架构说明",
    activity: "idle",
  }
}

/** A well-formed SDK-shaped diff record whose patch header matches its file. */
export function containerDiffFixture() {
  return {
    file: "codepuppy-ui/button.css",
    additions: 1,
    deletions: 1,
    status: "modified",
    patch: [
      "--- codepuppy-ui/button.css",
      "+++ codepuppy-ui/button.css",
      "@@ -1,1 +1,1 @@",
      "-.a-btn:focus { outline: none; }",
      "+.a-btn:focus-visible { box-shadow: var(--a-ring-focus); }",
      "",
    ].join("\n"),
  }
}

const [snapshot, setSnapshot] = createSignal<CodePuppySessionLiveSnapshot | undefined>(containerSnapshotFor("ses_a"))
const [focusRequest, setFocusRequest] = createSignal<ReviewFocusRequest | undefined>(undefined)
let store: SessionReviewComments = createSessionReviewComments()
let focusDone = 0

export { render }

export function ReviewContainerHarness() {
  const live: CodePuppySessionLiveContext = {
    current: snapshot,
    accepts: (identity) => sameSessionIdentity(identity, snapshot()?.identity),
  }
  return (
    <SessionRailReviewPanel
      live={live}
      comments={store}
      focusRequest={focusRequest}
      onFocusRequestDone={() => {
        focusDone += 1
        setFocusRequest(undefined)
      }}
    />
  )
}

/** The session-level comment store the harness hands the real container (fresh per case). */
export function containerCommentStore(): SessionReviewComments {
  return store
}

/** The store key of a harness session (the workspace's `identityKey`). */
export function containerSessionKey(sessionID = "ses_a"): string {
  return identityKey(containerSnapshotFor(sessionID).identity)!
}

/** #1958: a composer chip's jump, as the workspace mints it. */
export function requestContainerFocus(target: ReviewFocusTarget, sessionID = "ses_a") {
  setFocusRequest({ key: containerSessionKey(sessionID), target })
}

export function containerFocusRequestsDone(): number {
  return focusDone
}

export function setContainerSession(sessionID: string) {
  setSnapshot(containerSnapshotFor(sessionID))
}

export function resetContainerHarness() {
  setSnapshot(containerSnapshotFor("ses_a"))
  setFocusRequest(undefined)
  store = createSessionReviewComments()
  focusDone = 0
}
