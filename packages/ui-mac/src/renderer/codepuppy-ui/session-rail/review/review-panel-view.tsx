// REQ-125 C2 — right-rail review panel, presentational half.
//
// `SessionRailReviewPanelView` owns layout, interaction, and CSS with zero
// upstream session DOM/components (I1) and bounded rendering (I7: cards start
// collapsed, unchanged runs fold, reveals are chunked). It is deliberately free
// of any data-channel import so the component harness can mount it directly;
// the typed data container lives in `review-panel.tsx`.
import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show, untrack } from "solid-js"
import { Button, IconButton, Textarea } from "../../../design-system"
import { t } from "../../../i18n"
import type { ReviewCommentAnchor } from "../../../stores/session-review-comments"
import {
  effectiveDiffView,
  foldRevealCount,
  parseReviewPatch,
  REVIEW_FOLD_CHUNK,
  REVIEW_SPLIT_MIN_WIDTH,
  reviewLineAt,
  reviewPatchOversized,
  reviewTotals,
  splitRowsOf,
  type ReviewDiffView,
  type ReviewFileChange,
  type ReviewLine,
  type ReviewPhase,
  type ReviewSegment,
} from "./review-core"
import "./review-panel.css"

export type ReviewSide = "old" | "new"

/** A confirmed new line comment (#1958): the inline editor's "+" was confirmed with a non-empty note. */
export interface ReviewLineCommentIntent {
  file: string
  /** add/context lines = new, del lines = old; the split view uses the column (left old, right new). */
  side: ReviewSide
  line: ReviewLine
  note: string
  /** The anchor `anchorComment` captured when the editor opened; absent when it could not be captured. */
  anchor?: ReviewCommentAnchor
}

/** A comment pinned under its line: only comments whose turn and patch still match (the container decides). */
export interface ReviewPinnedComment {
  id: string
  file: string
  side: ReviewSide
  line: number
  note: string
}

/** Where the panel should take the user: a file card, and optionally one line in it. */
export interface ReviewFocusTarget {
  file: string
  side?: ReviewSide
  line?: number
}

/** The line-comment surface a card body needs (absent = no "+" entry, no comment rows). */
interface CommentApi {
  file: string
  pinned: (side: ReviewSide, line: number) => readonly ReviewPinnedComment[]
  editing: () => CommentEditing | undefined
  /** Opens the editor for a new comment on a line, freezing its anchor now. */
  begin: (side: ReviewSide, line: ReviewLine) => void
  open: (editing: CommentEditing) => void
  close: () => void
  confirm: (note: string) => void
  remove?: (id: string) => void
  canEdit: boolean
}

/** The one inline editor open in the panel: a new comment on a line, or an existing comment's note. */
interface CommentEditing {
  file: string
  side: ReviewSide
  line: ReviewLine
  /** Editing an existing comment; absent = a new one. */
  id?: string
  note: string
  /** A new comment's anchor, frozen when the editor opened. */
  anchor?: ReviewCommentAnchor
}

export interface ReviewPanelViewProps {
  phase: ReviewPhase
  changes: readonly ReviewFileChange[]
  /** I8: any identity change resets panel-local view state. */
  resetKey: string
  /** #1958: confirming the inline editor on a line. Absent = no "+" entry on lines. */
  onLineComment?: (intent: ReviewLineCommentIntent) => void
  /**
   * Called when the editor opens on a line: what the comment is anchored to (turn, patch, line text, hunk),
   * frozen then and handed back on confirm, so a diff refresh while typing cannot mix versions.
   */
  anchorComment?: (file: string, side: ReviewSide, line: ReviewLine) => ReviewCommentAnchor | undefined
  /** Comments pinned under their lines (current turn, unchanged patch). */
  comments?: readonly ReviewPinnedComment[]
  onEditComment?: (id: string, note: string) => void
  onRemoveComment?: (id: string) => void
  /**
   * Approved files→review linkage: a badged file row targets this file's card —
   * the card opens and receives focus. A fresh request object retriggers even
   * for the same file (the container hands through the identity-gated target).
   * With `line` (a comment chip's jump), the fold holding that line expands and
   * the line itself takes focus.
   */
  focusTarget?: ReviewFocusTarget
  /** REQ-108(#244):文件卡头部「查看整份文件」→ 文件面板查看器(改动看 diff,整份看查看器)。 */
  onOpenFile?: (file: string) => void
}

function reducedMotion(): boolean {
  return typeof window !== "undefined" && !!window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
}

function FileGlyph() {
  return (
    <svg class="a-rvw-fic" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
      <path d="M14 3v6h6" />
    </svg>
  )
}

function ChevronGlyph(props: { class?: string }) {
  return (
    <svg class={props.class} viewBox="0 0 24 24" aria-hidden="true">
      <path d="m9.5 18 6-6-6-6" />
    </svg>
  )
}

function UnfoldGlyph(props: { class?: string }) {
  return (
    <svg class={props.class} viewBox="0 0 24 24" aria-hidden="true">
      <path d="M7 13l5 5 5-5M7 7l5 5 5-5" />
    </svg>
  )
}

function StatPair(props: { additions: number; deletions: number }) {
  return (
    <span class="a-rvw-stat" aria-label={t("codepuppy.review.fileStat", { additions: props.additions, deletions: props.deletions })}>
      <Show when={props.additions > 0 || props.deletions === 0}>
        <span class="a-rvw-stat-add">+{props.additions}</span>
      </Show>
      <Show when={props.deletions > 0}>
        <span class="a-rvw-stat-del">−{props.deletions}</span>
      </Show>
    </span>
  )
}

/** Which side a unified-view line belongs to: del lines are old, add/context lines new. */
function sideOf(line: ReviewLine): ReviewSide {
  return line.kind === "del" ? "old" : "new"
}

function numberOn(line: ReviewLine, side: ReviewSide): number | undefined {
  return side === "old" ? line.oldLine : line.newLine
}

/** The (side, number) pairs a rendered line answers to: a unified context line stands on both sides. */
function anchorsOf(line: ReviewLine, only?: ReviewSide): { side: ReviewSide; at: number }[] {
  const sides: ReviewSide[] = only ? [only] : line.kind === "context" ? ["old", "new"] : [sideOf(line)]
  return sides.flatMap((side) => {
    const at = numberOn(line, side)
    return at === undefined || !reviewLineAt(line, side, at) ? [] : [{ side, at }]
  })
}

const lineKey = (side: ReviewSide, at: number) => `${side}:${at}`

/** Card-local registry of focusable line elements (no DOM queries: lines register themselves). */
type LineRegistry = Map<string, HTMLElement>

function registerLine(registry: LineRegistry, el: HTMLElement, anchors: { side: ReviewSide; at: number }[]) {
  const keys = anchors.map(({ side, at }) => lineKey(side, at))
  keys.forEach((key) => registry.set(key, el))
  onCleanup(() => keys.forEach((key) => registry.get(key) === el && registry.delete(key)))
}

function CommentEntryButton(props: { onClick: () => void }) {
  return <IconButton class="a-rvw-cmt" icon="plus" size="xs" label={t("codepuppy.review.addComment")} onClick={() => props.onClick()} />
}

/** ADR-057 Textarea in place: ⌘/Ctrl+Enter confirms, Esc cancels, an empty note cannot be confirmed. */
function CommentEditor(props: {
  label: string
  value: string
  confirmLabel: string
  onInput: (value: string) => void
  onConfirm: (note: string) => void
  onCancel: () => void
  /** Where focus goes back when the editor closes and the control that opened it is gone: its line. */
  returnFocus: () => HTMLElement | undefined
}) {
  let wrap: HTMLDivElement | undefined
  let opener: HTMLElement | undefined
  const empty = () => props.value.trim().length === 0
  const confirm = () => {
    if (!empty()) props.onConfirm(props.value.trim())
  }
  onMount(() => {
    const active = document.activeElement
    if (active instanceof HTMLElement && active !== document.body && !wrap?.contains(active)) opener = active
    wrap?.getElementsByTagName("textarea")[0]?.focus()
  })
  // Esc, ⌘/Ctrl+Enter, Cancel and Save all remove the textarea: hand focus back to the control that
  // opened the editor, else to its line. Focus already moved elsewhere (a click outside) stays there.
  onCleanup(() => {
    const active = document.activeElement
    if (active && active !== document.body && !(wrap?.contains(active) ?? false)) return
    ;(opener?.isConnected ? opener : props.returnFocus())?.focus()
  })
  return (
    <div
      class="a-rvw-cmtedit"
      data-review-comment-editor
      ref={(el) => (wrap = el)}
      onKeyDown={(event) => {
        if (event.isComposing) return
        if (event.key === "Escape") {
          event.preventDefault()
          event.stopPropagation()
          props.onCancel()
          return
        }
        if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
          event.preventDefault()
          confirm()
        }
      }}
    >
      <Textarea
        label={props.label}
        value={props.value}
        onChange={props.onInput}
        rows={2}
        placeholder={t("codepuppy.review.commentPlaceholder")}
      />
      <div class="a-rvw-cmtedit-acts">
        <Button size="sm" variant="ghost" onClick={() => props.onCancel()}>
          {t("codepuppy.review.commentCancel")}
        </Button>
        <Button
          size="sm"
          variant="primary"
          aria-keyshortcuts="Meta+Enter Control+Enter"
          disabledReason={empty() ? { message: t("codepuppy.review.commentEmpty") } : undefined}
          onClick={confirm}
        >
          {props.confirmLabel}
        </Button>
      </div>
    </div>
  )
}

/** Comments pinned under one line, plus the inline editor when it is open on that line. */
function LineComments(props: { api: CommentApi; line: ReviewLine; only?: ReviewSide; registry: LineRegistry }) {
  const anchors = () => anchorsOf(props.line, props.only)
  const pinned = () => anchors().flatMap(({ side, at }) => props.api.pinned(side, at))
  const editingHere = createMemo(() => {
    const editing = props.api.editing()
    if (!editing || editing.file !== props.api.file) return undefined
    const at = numberOn(editing.line, editing.side)
    return at !== undefined && anchors().some((anchor) => anchor.side === editing.side && anchor.at === at) ? editing : undefined
  })
  const label = () => t("codepuppy.review.commentLabel", { line: String(numberOn(props.line, props.only ?? sideOf(props.line)) ?? "") })
  const editor = (confirmLabel: string) => {
    const here = untrack(editingHere)
    const at = here ? numberOn(here.line, here.side) : undefined
    const line = () => (here && at !== undefined ? props.registry.get(lineKey(here.side, at)) : undefined)
    return (
      <CommentEditor
        label={label()}
        returnFocus={line}
        value={props.api.editing()?.note ?? ""}
        confirmLabel={confirmLabel}
        onInput={(note) => {
          const editing = props.api.editing()
          if (editing) props.api.open({ ...editing, note })
        }}
        onConfirm={props.api.confirm}
        onCancel={props.api.close}
      />
    )
  }
  return (
    <>
      <For each={pinned()}>
        {(comment) => (
          <Show
            when={editingHere()?.id !== comment.id}
            fallback={<div class="a-rvw-cmtrow">{editor(t("codepuppy.review.commentSave"))}</div>}
          >
            <div class="a-rvw-cmtrow" data-review-comment={comment.id}>
              <div class="a-rvw-cmtbox">
                <p class="a-rvw-cmtnote">{comment.note}</p>
                <span class="a-rvw-cmtacts">
                  <Show when={props.api.canEdit}>
                    <IconButton
                      icon="pencil"
                      size="xs"
                      label={t("codepuppy.review.editComment")}
                      onClick={() =>
                        props.api.open({ file: comment.file, side: comment.side, line: props.line, id: comment.id, note: comment.note })
                      }
                    />
                  </Show>
                  <Show when={props.api.remove}>
                    {(remove) => (
                      <IconButton icon="trash" size="xs" label={t("codepuppy.review.removeComment")} onClick={() => remove()(comment.id)} />
                    )}
                  </Show>
                </span>
              </div>
            </div>
          </Show>
        )}
      </For>
      <Show when={editingHere() && editingHere()!.id === undefined}>
        <div class="a-rvw-cmtrow">{editor(t("codepuppy.review.commentConfirm"))}</div>
      </Show>
    </>
  )
}

function UnifiedLine(props: { file: string; line: ReviewLine; api?: CommentApi; registry: LineRegistry }) {
  const gutter = () => {
    const value = props.line.kind === "del" ? props.line.oldLine : props.line.newLine
    return value === undefined ? "" : String(value)
  }
  return (
    <>
      <div
        class="a-rvw-dl"
        classList={{ "a-rvw-dl--add": props.line.kind === "add", "a-rvw-dl--del": props.line.kind === "del" }}
        tabIndex={-1}
        ref={(el) => registerLine(props.registry, el, anchorsOf(props.line))}
      >
        <span class="a-rvw-gut" aria-hidden="true">
          {gutter()}
        </span>
        <span class="a-rvw-sign" aria-hidden="true">
          {props.line.kind === "add" ? "+" : props.line.kind === "del" ? "−" : ""}
        </span>
        <span class="a-rvw-text">{props.line.text}</span>
        <Show when={props.api}>
          {(api) => (
            <CommentEntryButton
              onClick={() => api().begin(sideOf(props.line), props.line)}
            />
          )}
        </Show>
      </div>
      <Show when={props.api}>{(api) => <LineComments api={api()} line={props.line} registry={props.registry} />}</Show>
    </>
  )
}

function SplitCell(props: { file: string; line: ReviewLine | undefined; side: ReviewSide; api?: CommentApi; registry: LineRegistry }) {
  const gutter = () => {
    const value = props.side === "old" ? props.line?.oldLine : props.line?.newLine
    return value === undefined ? "" : String(value)
  }
  return (
    <div
      class={`a-rvw-sl a-rvw-sl--${props.side}`}
      classList={{
        "a-rvw-sl--add": props.line?.kind === "add",
        "a-rvw-sl--del": props.line?.kind === "del",
        "a-rvw-sl--blank": props.line === undefined,
      }}
      data-review-side={props.side}
      tabIndex={props.line ? -1 : undefined}
      ref={(el) => props.line && registerLine(props.registry, el, anchorsOf(props.line, props.side))}
    >
      <span class="a-rvw-gut" aria-hidden="true">
        {gutter()}
      </span>
      <span class="a-rvw-text">{props.line?.text ?? ""}</span>
      {/* 空白格没有入口:那一侧不存在这一行。 */}
      <Show when={props.api && props.line ? { api: props.api, line: props.line } : undefined}>
        {(entry) => (
          <CommentEntryButton
            onClick={() => entry().api.begin(props.side, entry().line)}
          />
        )}
      </Show>
    </div>
  )
}

/** The comment slot under one split cell, in that cell's column (grid row of its own). */
function SplitComments(props: { line: ReviewLine | undefined; side: ReviewSide; api?: CommentApi; registry: LineRegistry }) {
  const target = () => (props.api && props.line ? { api: props.api, line: props.line } : undefined)
  const present = () => {
    const entry = target()
    if (!entry) return false
    const anchors = anchorsOf(entry.line, props.side)
    if (anchors.some(({ side, at }) => entry.api.pinned(side, at).length > 0)) return true
    const editing = entry.api.editing()
    if (!editing || editing.file !== entry.api.file || editing.side !== props.side) return false
    return anchors.some(({ at }) => numberOn(editing.line, editing.side) === at)
  }
  return (
    <Show when={present() && target()}>
      {(entry) => (
        <div class={`a-rvw-scmt a-rvw-scmt--${props.side}`} data-review-side-comments={props.side}>
          <LineComments api={entry().api} line={entry().line} only={props.side} registry={props.registry} />
        </div>
      )}
    </Show>
  )
}

function SplitRun(props: { file: string; rows: { left?: ReviewLine; right?: ReviewLine }[]; api?: CommentApi; registry: LineRegistry }) {
  return (
    <div class="a-rvw-split">
      <For each={props.rows}>
        {(row) => (
          <>
            <SplitCell file={props.file} line={row.left} side="old" api={props.api} registry={props.registry} />
            <SplitCell file={props.file} line={row.right} side="new" api={props.api} registry={props.registry} />
            <SplitComments line={row.left} side="old" api={props.api} registry={props.registry} />
            <SplitComments line={row.right} side="new" api={props.api} registry={props.registry} />
          </>
        )}
      </For>
    </div>
  )
}

/** A line the panel was asked to take the user to (a comment chip's jump). */
interface LineRequest {
  file: string
  side: ReviewSide
  line: number
}

function ReviewFileCard(props: {
  change: ReviewFileChange
  open: boolean
  view: ReviewDiffView
  onToggle: () => void
  api?: CommentApi
  focusLine?: LineRequest
  onFocusLineDone?: (request: LineRequest) => void
  onOpenFile?: (file: string) => void
  registerHeader?: (el: HTMLButtonElement) => void
}) {
  const kindKey = () =>
    props.change.kind === "added"
      ? ("codepuppy.review.kindAdded" as const)
      : props.change.kind === "deleted"
        ? ("codepuppy.review.kindDeleted" as const)
        : ("codepuppy.review.kindModified" as const)

  return (
    <article class="a-rvw-file" classList={{ "a-rvw-file--open": props.open }} data-review-file={props.change.file}>
      <div class="a-rvw-fhead-row">
        <button
          type="button"
          class="a-rvw-fhead"
          aria-expanded={props.open}
          onClick={props.onToggle}
          ref={(el) => props.registerHeader?.(el)}
        >
          <ChevronGlyph class="a-rvw-chev" />
          <span class="a-rvw-fn">
            <Show when={props.change.dir}>
              <span class="a-rvw-dir">{props.change.dir}</span>
            </Show>
            {props.change.name}
          </span>
          <span class={`a-rvw-kind a-rvw-kind--${props.change.kind}`}>{t(kindKey())}</span>
          <StatPair additions={props.change.additions} deletions={props.change.deletions} />
        </button>
        {/* REQ-108 一跳可达的第二跳:改动看 diff(本卡),整份文件去查看器。删除的文件没有整份可看。 */}
        <Show when={props.onOpenFile && props.change.kind !== "deleted"}>
          <button
            type="button"
            class="a-rvw-fopen"
            data-review-open-file={props.change.file}
            title={t("codepuppy.review.viewWholeFile")}
            aria-label={t("codepuppy.review.viewWholeFile")}
            onClick={() => props.onOpenFile!(props.change.file)}
          >
            <FileGlyph />
          </button>
        </Show>
      </div>
      <Show when={props.open}>
        <ReviewFileBody
          change={props.change}
          view={props.view}
          api={props.api}
          focusLine={props.focusLine}
          onFocusLineDone={props.onFocusLineDone}
        />
      </Show>
    </article>
  )
}

function ReviewFileBody(props: {
  change: ReviewFileChange
  view: ReviewDiffView
  api?: CommentApi
  focusLine?: LineRequest
  onFocusLineDone?: (request: LineRequest) => void
}) {
  // Oversized patches never reach the parser (I6/I7): bounded placeholder instead.
  const oversized = () => !!props.change.patch && reviewPatchOversized(props.change.patch)
  // Parsed only while the card is open (I7: collapsed cards cost nothing); the
  // parsed file name must agree with the record's file (fail-closed).
  const parsed = createMemo(() =>
    props.change.patch && !oversized() ? parseReviewPatch(props.change.patch, props.change.file) : undefined,
  )
  // Fold reveals and the block cursor are card-local: collapsing a card releases them.
  const [revealClicks, setRevealClicks] = createSignal<Record<number, number>>({})
  const [blockPos, setBlockPos] = createSignal(0)
  const blockEls = new Map<number, HTMLElement>()
  const lineEls: LineRegistry = new Map()

  const revealFold = (segmentIndex: number) =>
    setRevealClicks((current) => ({ ...current, [segmentIndex]: (current[segmentIndex] ?? 0) + 1 }))

  // #1958 a comment chip's jump: reveal the fold holding the line (same chunked
  // reveal as a click), then scroll to the line and focus it. One request is
  // applied once — a card re-created by a later diff update does not re-jump.
  createEffect(() => {
    const request = props.focusLine
    const diff = parsed()
    if (!request || !diff) return
    untrack(() =>
      diff.segments.forEach((segment, index) => {
        if (segment.type !== "fold") return
        const position = segment.lines.findIndex((line) => reviewLineAt(line, request.side, request.line))
        if (position < 0) return
        const clicks = Math.ceil((position + 1) / REVIEW_FOLD_CHUNK)
        if ((revealClicks()[index] ?? 0) < clicks) setRevealClicks((current) => ({ ...current, [index]: clicks }))
      }),
    )
    queueMicrotask(() => {
      const el = lineEls.get(lineKey(request.side, request.line))
      el?.scrollIntoView?.({ block: "center", behavior: reducedMotion() ? "auto" : "smooth" })
      el?.focus()
      props.onFocusLineDone?.(request)
    })
  })

  const goBlock = (delta: number) => {
    const total = parsed()?.blockCount ?? 0
    if (total === 0) return
    const next = Math.min(total - 1, Math.max(0, blockPos() + delta))
    setBlockPos(next)
    blockEls.get(next)?.scrollIntoView?.({ block: "nearest", behavior: reducedMotion() ? "auto" : "smooth" })
  }

  const unifiedLines = (lines: readonly ReviewLine[]) => (
    <For each={lines}>{(line) => <UnifiedLine file={props.change.file} line={line} api={props.api} registry={lineEls} />}</For>
  )

  const segmentView = (segment: ReviewSegment, index: number) => {
    if (segment.type === "block") {
      const lines = segment.lines
      return (
        <div
          class="a-rvw-block"
          data-review-block={segment.index}
          ref={(el) => blockEls.set(segment.index, el)}
        >
          <Show when={props.view === "split"} fallback={unifiedLines(lines)}>
            <SplitRun file={props.change.file} rows={splitRowsOf(lines)} api={props.api} registry={lineEls} />
          </Show>
        </div>
      )
    }
    const expandable = segment.lines.length === segment.count
    const shown = () => (expandable ? foldRevealCount(segment.count, revealClicks()[index] ?? 0) : 0)
    const remaining = () => segment.count - shown()
    const visible = () => segment.lines.slice(0, shown())
    return (
      <>
        <Show when={shown() > 0}>
          <Show when={props.view === "split"} fallback={unifiedLines(visible())}>
            <SplitRun
              file={props.change.file}
              rows={visible().map((line) => ({ left: line, right: line }))}
              api={props.api}
              registry={lineEls}
            />
          </Show>
        </Show>
        <Show when={remaining() > 0}>
          <button
            type="button"
            class="a-rvw-fold"
            data-review-fold
            disabled={!expandable}
            onClick={() => revealFold(index)}
          >
            <UnfoldGlyph class="a-rvw-fold-ic" />
            {t("codepuppy.review.foldExpand", { count: remaining() })}
          </button>
        </Show>
      </>
    )
  }

  return (
    <div class="a-rvw-fbody">
      <Show when={oversized()}>
        <div class="a-rvw-nodiff" data-review-oversized>
          {t("codepuppy.review.oversized")}
          <StatPair additions={props.change.additions} deletions={props.change.deletions} />
        </div>
      </Show>
      <Show when={!oversized()}>
      <Show when={parsed()} fallback={<div class="a-rvw-nodiff">{t("codepuppy.review.noTextDiff")}</div>}>
        {(diff) => (
          <>
            <Show when={diff().blockCount > 1}>
              <div class="a-rvw-hunknav">
                <span>{t("codepuppy.review.hunkLabel")}</span>
                <span class="a-rvw-hunknum">
                  {Math.min(blockPos(), diff().blockCount - 1) + 1} / {diff().blockCount}
                </span>
                <span class="a-rvw-grow" aria-hidden="true" />
                <button type="button" aria-label={t("codepuppy.review.hunkPrev")} onClick={() => goBlock(-1)}>
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M18 15l-6-6-6 6" />
                  </svg>
                </button>
                <button type="button" aria-label={t("codepuppy.review.hunkNext")} onClick={() => goBlock(1)}>
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M6 9l6 6 6-6" />
                  </svg>
                </button>
              </div>
            </Show>
            <div class="a-rvw-diff">
              <For each={diff().segments}>{(segment, index) => segmentView(segment, index())}</For>
            </div>
          </>
        )}
      </Show>
      </Show>
    </div>
  )
}

function ReviewEmpty(props: { kind: "no-vcs" | "clean" }) {
  return (
    <div class="a-rvw-empty" data-review-empty={props.kind}>
      <span class="a-rvw-empty-ic" aria-hidden="true">
        <Show
          when={props.kind === "no-vcs"}
          fallback={
            <svg viewBox="0 0 24 24">
              <path d="M20 6L9 17l-5-5" />
            </svg>
          }
        >
          <svg viewBox="0 0 24 24">
            <circle cx="6.5" cy="17.5" r="2.2" />
            <circle cx="17.5" cy="6.5" r="2.2" />
            <path d="M6.5 15.3V9.5a3 3 0 0 1 3-3h4" />
            <path d="m11.5 4.5 2 2-2 2" />
            <path d="M17.5 8.7v5.8a3 3 0 0 1-3 3h-4" />
            <path d="m12.5 19.5-2-2 2-2" />
          </svg>
        </Show>
      </span>
      <b>{props.kind === "no-vcs" ? t("codepuppy.review.emptyNoVcsTitle") : t("codepuppy.review.emptyCleanTitle")}</b>
      <p>{props.kind === "no-vcs" ? t("codepuppy.review.emptyNoVcsBody") : t("codepuppy.review.emptyCleanBody")}</p>
    </div>
  )
}

export function SessionRailReviewPanelView(props: ReviewPanelViewProps) {
  let rootEl: HTMLElement | undefined
  const [selectedView, setSelectedView] = createSignal<ReviewDiffView>("unified")
  // A Map keeps attacker-controlled file names ("__proto__", "constructor", …)
  // from ever reading through a prototype chain; membership is a strict boolean.
  const [openFiles, setOpenFiles] = createSignal<ReadonlyMap<string, boolean>>(new Map())
  const [width, setWidth] = createSignal<number | undefined>(undefined)

  // #1958: the one inline comment editor open in the panel. Held here, not in a
  // card, so a card re-created by a diff update keeps the note being typed.
  const [editing, setEditing] = createSignal<CommentEditing | undefined>(undefined)
  const [lineRequest, setLineRequest] = createSignal<LineRequest | undefined>(undefined)

  // I8: identity switches drop every piece of panel-local view state.
  createEffect(() => {
    props.resetKey
    setOpenFiles(new Map())
    setSelectedView("unified")
    setEditing(undefined)
    setLineRequest(undefined)
  })

  // Files→review linkage consumption: an incoming target opens its card and moves
  // focus onto it. Tracks `phase`/`changes` too, so a target minted while the diff
  // set is loading applies once it has loaded; unknown files are a silent no-op.
  // Each target object applies once: a later diff update does not pull focus back
  // (it would steal it from the comment being typed).
  const headerEls = new Map<string, HTMLButtonElement>()
  let applied: ReviewFocusTarget | undefined
  createEffect(() => {
    const target = props.focusTarget
    if (!target || target === applied) return
    // Only a list still loading waits (its cards are not rendered yet); a settled list without the file
    // (an outdated comment's file) drops the jump, so a later turn touching that file does not steal focus.
    if (props.phase === "loading") return
    applied = target
    if (!props.changes.some((change) => change.file === target.file)) return
    setOpenFiles((current) => {
      if (current.get(target.file) === true) return current
      const next = new Map(current)
      next.set(target.file, true)
      return next
    })
    const header = headerEls.get(target.file)
    header?.scrollIntoView?.({ block: "nearest", behavior: reducedMotion() ? "auto" : "smooth" })
    header?.focus()
    // With a line, the card body expands the fold holding it and focuses the line itself.
    setLineRequest(
      target.side && target.line !== undefined ? { file: target.file, side: target.side, line: target.line } : undefined,
    )
  })

  const commentApi = (file: string): CommentApi | undefined => {
    if (!props.onLineComment) return undefined
    return {
      file,
      pinned: (side, at) =>
        (props.comments ?? []).filter((comment) => comment.file === file && comment.side === side && comment.line === at),
      editing,
      begin: (side, line) =>
        setEditing({ file, side, line, note: "", anchor: untrack(() => props.anchorComment?.(file, side, line)) }),
      open: (next) => setEditing(next),
      close: () => setEditing(undefined),
      confirm: (note) => {
        const current = editing()
        if (!current) return
        setEditing(undefined)
        if (current.id !== undefined) props.onEditComment?.(current.id, note)
        else
          props.onLineComment?.({
            file: current.file,
            side: current.side,
            line: current.line,
            note,
            ...(current.anchor ? { anchor: current.anchor } : {}),
          })
      },
      remove: props.onRemoveComment,
      canEdit: !!props.onEditComment,
    }
  }

  onMount(() => {
    if (typeof ResizeObserver === "undefined" || !rootEl) return
    const observer = new ResizeObserver((entries) => {
      const measured = entries[0]?.contentRect.width
      // Zero width means hidden/not laid out — no basis for the narrow fallback.
      if (measured) setWidth(measured)
    })
    observer.observe(rootEl)
    onCleanup(() => observer.disconnect())
  })

  // Below the approved width the split view cannot apply: the seg control must
  // show (and only offer) the state that is actually in effect.
  const narrow = () => {
    const measured = width()
    return measured !== undefined && measured < REVIEW_SPLIT_MIN_WIDTH
  }
  const view = () => effectiveDiffView(selectedView(), width())
  const totals = createMemo(() => reviewTotals(props.changes))
  const isOpen = (file: string) => openFiles().get(file) === true
  const allOpen = () => props.changes.length > 0 && props.changes.every((change) => isOpen(change.file))
  const toggleAll = () => {
    const next = !allOpen()
    setOpenFiles(new Map(props.changes.map((change) => [change.file, next])))
  }
  const toggleFile = (file: string) =>
    setOpenFiles((current) => {
      const next = new Map(current)
      next.set(file, current.get(file) !== true)
      return next
    })

  return (
    <section
      class="a-rvw-root"
      data-codepuppy-session-review
      data-review-phase={props.phase}
      aria-label={t("codepuppy.review.panelLabel")}
      ref={(el) => (rootEl = el)}
    >
      <Show when={props.phase === "no-vcs"}>
        <ReviewEmpty kind="no-vcs" />
      </Show>
      <Show when={props.phase === "clean"}>
        <ReviewEmpty kind="clean" />
      </Show>
      <Show when={props.phase === "changes"}>
        <div class="a-rvw-sum">
          <span class="a-rvw-sum-title">{t("codepuppy.review.title")}</span>
          <span class="a-rvw-sum-count">{t("codepuppy.review.fileCount", { count: props.changes.length })}</span>
          <StatPair additions={totals().additions} deletions={totals().deletions} />
          <span class="a-rvw-grow" aria-hidden="true" />
          <div class="a-rvw-seg" role="group" aria-label={t("codepuppy.review.viewMode")}>
            <button
              type="button"
              classList={{ "a-rvw-seg--on": view() === "unified" }}
              aria-pressed={view() === "unified"}
              onClick={() => setSelectedView("unified")}
            >
              {t("codepuppy.review.viewUnified")}
            </button>
            <button
              type="button"
              classList={{ "a-rvw-seg--on": view() === "split" }}
              aria-pressed={view() === "split"}
              disabled={narrow()}
              onClick={() => setSelectedView("split")}
            >
              {t("codepuppy.review.viewSplit")}
            </button>
          </div>
          <button
            type="button"
            class="a-rvw-expand"
            title={allOpen() ? t("codepuppy.review.collapseAll") : t("codepuppy.review.expandAll")}
            onClick={toggleAll}
          >
            <span class="a-rvw-expand-tx">{allOpen() ? t("codepuppy.review.collapseAll") : t("codepuppy.review.expandAll")}</span>
            <UnfoldGlyph class="a-rvw-expand-ic" />
          </button>
        </div>
        <div class="a-rvw-list">
          <For each={props.changes}>
            {(change) => (
              <ReviewFileCard
                change={change}
                open={isOpen(change.file)}
                view={view()}
                onToggle={() => toggleFile(change.file)}
                api={commentApi(change.file)}
                focusLine={lineRequest()?.file === change.file ? lineRequest() : undefined}
                onFocusLineDone={(request) => lineRequest() === request && setLineRequest(undefined)}
                onOpenFile={props.onOpenFile}
                registerHeader={(el) => headerEls.set(change.file, el)}
              />
            )}
          </For>
        </div>
      </Show>
    </section>
  )
}
