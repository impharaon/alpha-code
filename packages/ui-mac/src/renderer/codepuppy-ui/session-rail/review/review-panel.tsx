// REQ-125 C2 / REQ-142 — right-rail review panel, typed data container.
//
// Reads the latest turn's diff records by projecting the synced message store
// (`turnDiffsOf`: the engine persists each turn's changes into that turn's
// user message, REQ-142) keyed by the C1 live identity, and triggers the
// idempotent message sync. All async results stay inside the upstream keyed
// store — the panel keeps no local copy, so a session switch can never surface
// another session's diff (I8). Form and interaction live in
// `review-panel-view.tsx` (I1: codepuppy-owned, layout-free of upstream session
// components).
//
// #1958 line comments: the session-level store (`stores/session-review-comments`)
// is keyed by the same identity triple as the draft stash. A new comment records
// the turn the panel shows (`latestReviewTurnOf`) and the sha256 of that file's
// patch; only comments whose turn and patch still match are pinned under lines —
// the rest are outdated, kept, and flagged in the composer instead.
import { useServerSync } from "../../../stores/engine-sync"
import {
  reviewCommentOutdated,
  reviewDiffFingerprint,
  type ReviewCommentAnchor,
  type SessionReviewComments,
} from "../../../stores/session-review-comments"
import { createEffect, createMemo, createSignal, on, untrack } from "solid-js"
import type { CodePuppySessionLiveContext, SessionRailApi } from "../../session-workspace/session-workspace-shell"
import { identityKey } from "../../session-workspace/session-workspace-core"
import { projectVcsFor, reviewFileChangeOf, reviewHunkOf, reviewIdentityKeyOf, reviewPhaseOf, type ReviewLine } from "./review-core"
import { latestReviewTurnOf, turnDiffsOf } from "./review-turn-diffs"
import {
  SessionRailReviewPanelView,
  type ReviewFocusTarget,
  type ReviewLineCommentIntent,
  type ReviewPinnedComment,
  type ReviewSide,
} from "./review-panel-view"

/** A comment chip's jump into this panel, minted for one session identity (`identityKey`). */
export interface ReviewFocusRequest {
  key: string
  target: ReviewFocusTarget
}

export function SessionRailReviewPanel(props: {
  live: CodePuppySessionLiveContext
  /** Rail linkage api: `reviewTarget` (identity-gated in the shell) opens + focuses a file card;
   *  `openFileViewer` (REQ-108) hands a file to the files-panel viewer. */
  rail?: Pick<SessionRailApi, "reviewTarget" | "openFileViewer">
  /** #1958 the session-level line comment store; absent = no "+" entry on lines. */
  comments?: SessionReviewComments
  /** #1958 a comment chip's jump (file + side + line, or file only when outdated); consumed once. */
  focusRequest?: () => ReviewFocusRequest | undefined
  onFocusRequestDone?: () => void
}) {
  const sync = useServerSync()
  const identity = () => props.live.current()?.identity
  const state = () => {
    const id = identity()
    return id ? sync.directory(id.directory).state : undefined
  }

  const changes = createMemo(() => {
    const id = identity()
    if (!id) return undefined
    return turnDiffsOf(state()?.message[id.sessionID])
  })
  // The turn the panel shows — its user message id anchors new comments (#1958).
  const turn = createMemo(() => {
    const id = identity()
    return id ? latestReviewTurnOf(state()?.message[id.sessionID]) : undefined
  })
  // Fail-closed narrowing of the channel payload: a non-array or malformed
  // record never reaches the view (it degrades to the clean empty state).
  const rows = createMemo(() => {
    const list = changes()
    if (!Array.isArray(list)) return []
    return list.flatMap((diff) => {
      const row = reviewFileChangeOf(diff)
      return row ? [row] : []
    })
  })
  const phase = createMemo(() => {
    const id = identity()
    if (!id) return "loading" as const
    return reviewPhaseOf({
      ready: state()?.status === "ready",
      vcs: projectVcsFor(sync.global.projects, id.directory),
      // Emptiness is judged on the narrowed rows; only a missing channel value
      // means "still loading".
      diffs: changes() === undefined ? undefined : rows(),
    })
  })

  // Idempotent initial load: sync the session's messages into the upstream
  // store keyed by sessionID (no panel-local async state); live
  // `message.updated` events keep the projection fresh afterwards.
  createEffect(() => {
    const id = identity()
    if (!id) return
    if (state()?.status !== "ready") return
    if (!props.live.accepts(id)) return
    if (untrack(() => state()?.message[id.sessionID] !== undefined)) return
    void sync.session.sync(id.directory, id.sessionID)
  })

  const sessionKey = () => identityKey(identity())
  const pinned = createMemo((): ReviewPinnedComment[] => {
    const key = sessionKey()
    if (!key || !props.comments) return []
    const current = turn()
    return props.comments
      .list(key)
      .filter((comment) => !reviewCommentOutdated(comment, current))
      .map(({ id, file, side, line, note }) => ({ id, file, side, line, note }))
  })
  // The anchor is frozen when the editor opens (turn, patch fingerprint, line text, hunk): a diff refresh
  // while the note is being typed cannot mix the old line with the new patch. Confirm stores it as is.
  const anchorComment = (file: string, side: ReviewSide, line: ReviewLine): ReviewCommentAnchor | undefined => {
    const current = turn()
    const patch = rows().find((row) => row.file === file)?.patch
    const at = side === "old" ? line.oldLine : line.newLine
    if (!current || patch === undefined || at === undefined) return undefined
    const hunk = reviewHunkOf(patch, side, at)
    return {
      file,
      side,
      line: at,
      kind: line.kind,
      snippet: line.text,
      ...(hunk === undefined ? {} : { hunk }),
      source: { turnMessageID: current.messageID, diffFingerprint: reviewDiffFingerprint(patch) },
    }
  }
  const addComment = (intent: ReviewLineCommentIntent) => {
    const key = sessionKey()
    if (!key || !intent.anchor) return
    props.comments?.add(key, { ...intent.anchor, note: intent.note })
  }

  // Focus target = the shell's file linkage or a comment chip's line jump, whichever came last.
  const [focus, setFocus] = createSignal<ReviewFocusTarget | undefined>(undefined)
  createEffect(
    on(
      () => props.rail?.reviewTarget(),
      // The shell's target is identity-gated: it reads absent after a session switch, and so does ours.
      (target) => setFocus(target ? { file: target.file } : undefined),
    ),
  )
  createEffect(() => {
    const request = props.focusRequest?.()
    if (!request || request.key !== sessionKey()) return
    setFocus(request.target)
    untrack(() => props.onFocusRequestDone?.())
  })

  return (
    <SessionRailReviewPanelView
      phase={phase()}
      changes={rows()}
      resetKey={reviewIdentityKeyOf(identity())}
      onLineComment={props.comments ? addComment : undefined}
      anchorComment={props.comments ? anchorComment : undefined}
      comments={pinned()}
      onEditComment={props.comments ? (id, note) => {
        const key = sessionKey()
        if (key) props.comments?.update(key, id, note)
      } : undefined}
      onRemoveComment={props.comments ? (id) => {
        const key = sessionKey()
        if (key) props.comments?.remove(key, id)
      } : undefined}
      focusTarget={focus()}
      onOpenFile={props.rail?.openFileViewer ? (file) => props.rail!.openFileViewer!(file) : undefined}
    />
  )
}
