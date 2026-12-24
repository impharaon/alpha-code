// REQ-236 `#1553` —— 附件卡(owner 2026-10-30 批准稿 docs/design/2026-10-30-req236-attachments/frame.html)。
//
// 输入框里:图片是 56px 缩略图(角上是读取方式图标,可点开看大图),文件是文件卡(类型图形、名字、大小 · 读取路径);
// 发送前就没能附上的,是卡内说明 + 移除 / 重试。图片的读取方式对一组图只写一次,放在附件条下面(AC7)。
// 用户消息里:图片缩略图按原比例完整显示(一张时不超过 240×180,多张时每张不超过 104×104;owner 0.3.5 退回了裁切),
// 文件卡第二行是读取结果(AC4),失败 / 没读时给「重新读取 / 请助手读取」—— 那是在输入框里以同一个附件再发一条请求读取的消息,不在后台悄悄重读。
// 「已读取」只陈述打开过,不转述读懂了什么(卡上不显示摘要 / 页数)。
import { createSignal, For, Show } from "solid-js"
import { Dialog } from "../design-system"
import { t } from "../i18n"
import { mediaDurationText } from "../../../../ext/host/shared/media-attachment"
import { MAX_ATTACHMENT_BYTES } from "../../../../ext/host/shared/attachment-path"
import {
  fileRouteOf,
  IMAGE_MAX_BYTES,
  TEXT_MAX_BYTES,
  type AttachmentFailure,
  type ComposerAttachment,
  type ImageRoute,
} from "./composer-attachments-core"
import type { TimelineAttachment, TimelineAttachmentRead } from "./session-timeline/timeline-attachments"
import "./attachment-cards.css"

function sizeText(bytes: number | undefined): string {
  if (bytes === undefined) return ""
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`
  return `${Math.max(1, Math.round(bytes / 1024))} KB`
}

function extOf(name: string): string {
  const dot = name.lastIndexOf(".")
  return dot > 0 ? name.slice(dot + 1).slice(0, 4).toUpperCase() : "FILE"
}

const FAILURE_KEY: Record<AttachmentFailure, Parameters<typeof t>[0]> = {
  type: "codepuppy.attach.failType",
  "image-size": "codepuppy.attach.failImageSize",
  "text-size": "codepuppy.attach.failTextSize",
  "document-size": "codepuppy.attach.failDocumentSize",
  "too-large": "codepuppy.attach.failDocumentSize",
  read: "codepuppy.attach.failRead",
  source_missing: "codepuppy.attach.mediaMissing",
  source_unreadable: "codepuppy.attach.mediaUnreadable",
  source_changed: "codepuppy.attach.mediaChanged",
  "not-project": "codepuppy.attach.failStage",
  "write-failed": "codepuppy.attach.failStage",
  invalid: "codepuppy.attach.failStage",
}

/** 超限说法里的上限读同一份常量(改上限,文案跟着变)。 */
const FAILURE_LIMIT: Partial<Record<AttachmentFailure, number>> = {
  "image-size": IMAGE_MAX_BYTES,
  "text-size": TEXT_MAX_BYTES,
  "document-size": MAX_ATTACHMENT_BYTES,
  "too-large": MAX_ATTACHMENT_BYTES,
}
const failureText = (reason: AttachmentFailure) => {
  const limit = FAILURE_LIMIT[reason]
  if (limit === undefined) return t(FAILURE_KEY[reason])
  return t(FAILURE_KEY[reason], { size: limit >= 1024 * 1024 ? `${limit / 1024 / 1024} MB` : `${limit / 1024} KB` })
}

const IMAGE_ROUTE_KEY: Record<ImageRoute, Parameters<typeof t>[0]> = {
  native: "codepuppy.attach.imageNative",
  cloud: "codepuppy.attach.imageCloud",
  none: "codepuppy.attach.imageNone",
  unknown: "codepuppy.attach.imageUnknown",
}

const READ_KEY = (read: TimelineAttachmentRead): Parameters<typeof t>[0] => {
  switch (read.kind) {
    case "sent":
      return "codepuppy.attach.readSent"
    case "saved":
      return "codepuppy.attach.readSaved"
    case "waiting":
      return "codepuppy.attach.readWaiting"
    case "read":
      return "codepuppy.attach.readDone"
    case "not-read":
      return "codepuppy.attach.readNotRead"
    case "empty":
      return "codepuppy.attach.readEmpty"
    case "failed":
      return read.reason === "not-running"
        ? "codepuppy.attach.readFailedNotRunning"
        : read.reason === "timeout"
          ? "codepuppy.attach.readFailedTimeout"
          : "codepuppy.attach.readFailedUnreadable"
  }
}

const READ_TONE: Record<TimelineAttachmentRead["kind"], "ok" | "warn" | "error" | undefined> = {
  sent: "ok",
  read: "ok",
  saved: undefined,
  waiting: undefined,
  "not-read": "warn",
  empty: "warn",
  failed: "error",
}

/** 读取方式图标:眼睛 = 直接看;云 = 云端识图;划掉的眼睛 = 看不了;问号 = 不确定(不靠颜色区分)。 */
function RouteIcon(props: { route: ImageRoute }) {
  return (
    <svg class="a-att-route-ic" viewBox="0 0 24 24" aria-hidden="true">
      <Show when={props.route === "native" || props.route === "none"}>
        <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z" />
        <circle cx="12" cy="12" r="3" />
      </Show>
      <Show when={props.route === "none"}>
        <path d="M4 4l16 16" />
      </Show>
      <Show when={props.route === "cloud"}>
        <path d="M7 18h10a4 4 0 0 0 .5-7.97A6 6 0 0 0 6.1 9.5 4.25 4.25 0 0 0 7 18z" />
      </Show>
      <Show when={props.route === "unknown"}>
        <path d="M9.2 9a3 3 0 1 1 4.3 2.7c-.9.4-1.5 1.2-1.5 2.2v.6M12 18h.01" />
      </Show>
    </svg>
  )
}

function TypeGlyph(props: { name: string }) {
  return (
    <span class="a-att-glyph" aria-hidden="true">
      <svg viewBox="0 0 40 40">
        <path d="M11 5h13l7 7v21a2 2 0 0 1-2 2H11a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z" />
        <path d="M24 5v7h7" />
      </svg>
      <span class="a-att-glyph-ext">{extOf(props.name)}</span>
    </span>
  )
}

function StatusIcon(props: { tone: "ok" | "warn" | "error" | undefined }) {
  return (
    <Show when={props.tone}>
      <svg class="a-att-status-ic" data-tone={props.tone} viewBox="0 0 24 24" aria-hidden="true">
        <Show when={props.tone === "ok"} fallback={<path d="M12 7v6M12 17h.01" />}>
          <path d="M5 12.5l4.5 4.5L19 7.5" />
        </Show>
      </svg>
    </Show>
  )
}

/**
 * 缩略图 + 看大图。看大图是设计系统的对话框:整张图按原比例、按窗口大小收放,下方写像素与大小;Esc、点对话框外、
 * 关闭按钮都关,焦点回到缩略图。不再在原位弹小浮层 —— 时间线的行带绘制隔离(`.a-tl-row` 的 content-visibility),
 * 浮层出了这一行就被裁掉(#2004 第 25 项)。
 */
function Thumb(props: { url: string; name: string; size?: number; route?: ImageRoute; large?: boolean }) {
  const [open, setOpen] = createSignal(false)
  const [dims, setDims] = createSignal("")
  let button: HTMLButtonElement | undefined
  const onOpenChange = (next: boolean) => {
    setOpen(next)
    // 设计系统的对话框不经 Kobalte 的触发器打开,关上时 Kobalte 不会把焦点还回来:等它卸掉(下一拍)再还给缩略图。
    if (!next) setTimeout(() => button?.focus())
  }
  return (
    <span class="a-att-thumb-wrap">
      <button
        ref={button}
        type="button"
        class="a-att-thumb"
        data-large={props.large ? "" : undefined}
        aria-label={t("codepuppy.attach.open", { name: props.name })}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
      >
        <img src={props.url} alt="" />
        {/* 名字是按钮的可读名称(读屏);输入框条里它也是附件名的定位点。 */}
        <span class="a-att-sr a-comp-att-name">{props.name}</span>
        <Show when={props.route}>
          <span class="a-att-thumb-route">
            <RouteIcon route={props.route!} />
          </span>
        </Show>
      </button>
      <Dialog open={open()} onOpenChange={onOpenChange} title={props.name} width="lg">
        <figure class="a-att-viewer">
          <img src={props.url} alt="" onLoad={(e) => setDims(`${e.currentTarget.naturalWidth} × ${e.currentTarget.naturalHeight}`)} />
          <figcaption>{[dims(), sizeText(props.size)].filter(Boolean).join(" · ")}</figcaption>
        </figure>
      </Dialog>
    </span>
  )
}

function RemoveButton(props: { onClick: () => void }) {
  return (
    <button type="button" class="a-comp-att-x" aria-label={t("codepuppy.composer.removeAttachment")} onClick={props.onClick}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M7 7l10 10M17 7L7 17" />
      </svg>
    </button>
  )
}

export function ComposerAttachmentStrip(props: {
  attachments: readonly ComposerAttachment[]
  reading: boolean
  imageRoute: ImageRoute
  onRemove: (id: string) => void
  onRetry: (id: string) => void
}) {
  const images = () => props.attachments.filter((a) => a.kind === "image").length
  return (
    <Show when={props.attachments.length > 0 || props.reading}>
      <div class="a-comp-atts" role="list" aria-label={t("codepuppy.attach.list", { count: props.attachments.length })}>
        <For each={props.attachments}>
          {(a) => (
            <span class="a-comp-att" data-kind={a.kind} role="listitem">
              <Show
                when={a.kind === "image" ? a : undefined}
                fallback={
                  <span class="a-att-card" data-failed={a.kind === "failed" ? "" : undefined} title={a.name}>
                    <TypeGlyph name={a.name} />
                    <span class="a-att-text">
                      <span class="a-comp-att-name">{a.name}</span>
                      <span class="a-att-sub">
                        <Show
                          when={a.kind === "failed" ? a : undefined}
                          fallback={
                            <>
                              <span class="a-att-size">{sizeText(a.size)}</span>
                              <Show when={(a.kind === "video" || a.kind === "audio") && a.durationMs !== null ? { ms: a.durationMs } : undefined}>
                                {(duration) => <span>{` · ${mediaDurationText(duration().ms)}`}</span>}
                              </Show>
                              {" · "}
                              <span class="a-att-route" data-route={fileRouteOf(a.kind === "text" ? "text" : "document")}>
                                {t(a.kind === "text" ? "codepuppy.attach.routeInline" : "codepuppy.attach.routeLocal")}
                              </span>
                            </>
                          }
                        >
                          {(failed) => (
                            <>
                              <span class="a-att-fail">{failureText(failed().reason)}</span>
                              <Show when={failed().file}>
                                <button type="button" class="a-att-link" onClick={() => props.onRetry(a.id)}>
                                  {t("codepuppy.attach.retry")}
                                </button>
                              </Show>
                            </>
                          )}
                        </Show>
                      </span>
                    </span>
                  </span>
                }
              >
                {(image) => <Thumb url={image().url} name={a.name} size={a.size} route={props.imageRoute} />}
              </Show>
              <RemoveButton onClick={() => props.onRemove(a.id)} />
            </span>
          )}
        </For>
        <Show when={props.reading}>
          <span class="a-comp-att" data-kind="reading" role="listitem">
            <span class="a-att-card" data-pending="">
              <span class="a-att-text">
                <span class="a-att-sub">{t("codepuppy.attach.reading")}</span>
              </span>
            </span>
          </span>
        </Show>
      </div>
      <Show when={images() > 0}>
        <div class="a-att-image-route" data-route={props.imageRoute}>
          <RouteIcon route={props.imageRoute} />
          <span>{t(IMAGE_ROUTE_KEY[props.imageRoute], { count: images() })}</span>
        </div>
      </Show>
    </Show>
  )
}

export function TimelineAttachments(props: {
  attachments: readonly TimelineAttachment[]
  onReadAgain?: (attachment: TimelineAttachment) => void
}) {
  const thumbs = () => props.attachments.filter((a) => a.media === "image" && a.url)
  const cards = () => props.attachments.filter((a) => !(a.media === "image" && a.url))
  return (
    <div class="a-tl-attachments">
      <Show when={thumbs().length > 0}>
        <div class="a-tl-attach-thumbs">
          <For each={thumbs()}>
            {(a) => (
              <span class="a-tl-attach" data-media="image">
                <Thumb url={a.url!} name={a.name} size={a.size} large={thumbs().length === 1} />
              </span>
            )}
          </For>
        </div>
      </Show>
      <For each={cards()}>
        {(a) => {
          const action = () =>
            a.staged && props.onReadAgain && (a.read?.kind === "failed" || a.read?.kind === "not-read")
              ? a.read.kind === "failed"
                ? t("codepuppy.attach.readAgain")
                : t("codepuppy.attach.askToRead")
              : undefined
          return (
            <span class="a-tl-attach a-att-card" data-media={a.media} data-failed={a.read?.kind === "failed" ? "" : undefined} title={a.name}>
              <TypeGlyph name={a.name} />
              <span class="a-att-text">
                <span class="a-comp-att-name">{a.name}</span>
                <span class="a-att-sub" role="status">
                  <Show when={a.read} fallback={<span class="a-att-size">{a.localMedia ? [sizeText(a.size), a.localMedia.durationMs === null ? "" : mediaDurationText(a.localMedia.durationMs), t("codepuppy.attach.routeLocal")].filter(Boolean).join(" · ") : a.label}</span>}>
                    {(read) => (
                      <>
                        <StatusIcon tone={READ_TONE[read().kind]} />
                        <span class="a-att-result">{t(READ_KEY(read()))}</span>
                        <Show when={(read().kind === "read" || read().kind === "sent") && a.size !== undefined}>
                          <span class="a-att-size">{` · ${sizeText(a.size)}`}</span>
                        </Show>
                      </>
                    )}
                  </Show>
                  <Show when={action()}>
                    <button type="button" class="a-att-link" onClick={() => props.onReadAgain?.(a)}>
                      {action()}
                    </button>
                  </Show>
                </span>
              </span>
            </span>
          )
        }}
      </For>
    </div>
  )
}
