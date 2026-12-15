// REQ-125 C6 — alpha 时间线卡片全集(呈现层)。
//
// 形态权威 = docs/design/current/conversation-timeline/design.html ②③④⑥⑧ 节帧:
// 各工具分支体(`#1473` 起作为工作过程某一步的详情,不再常驻)、task(打开子会话)、
// 回合级错误卡 / 工具级错误态 / 重试卡、媒体预览行、产物链接行。
// 数据全部经 store proxy 反应式读取(行对象引用稳定);内容一律纯文本节点(I3),
// 输出体有界(I7,tool-card-model 的双帽);CSS 只用 --a-* 令牌(I5)。
// 未知工具 fail-closed:有界纯文本通用卡。
import type { ToolPart } from "../../../../shared/engine-types"
import { createEffect, createMemo, createResource, createSignal, For, type JSX, Show } from "solid-js"
import type { McpTaskView } from "@opencode/util/codepuppy-mcp-runtime"
import type { McpViewToolData } from "../../../../shared/mcp-app"
import { t } from "../../../i18n"
import { Button } from "../../../design-system"
import { allowanceMessageKey, allowanceResetDate, formatAllowanceReset } from "../../../allowance-presentation"
import { egressDenialCopy, egressDenialOfFailure, netFailureCopy } from "../../net-failure-copy"
import { routeArtifact } from "../../artifact-workbench/renderers/registry"
import { CopyButton } from "../../CopyButton"
import type { TimelineMediaSource, TimelineRow, TurnErrorCause } from "../timeline-model"
import {
  mcpToolOf,
  basenameOf,
  bashDescriptionOf,
  diagnosticsOf,
  dirnameOf,
  mediaLabelOf,
  mediaThumbable,
  openTargetOf,
  questionStepInfoOf,
  taskCardInfoOf,
  toolCardBodyOf,
  toolCardHeadOf,
  videoProgressLineOf,
  toolDevDetailsOf,
  toolProvenanceOf,
  PROVENANCE_SOURCE_KEYS,
  toolStepSourceOf,
  type ToolCardBody,
  type ToolCardHead,
  type ToolProvenance,
  type ToolProvenanceLocation,
  type ToolStepSourceKind,
} from "./tool-card-model"
import { diffViewOf } from "./tool-diff"
import { formatBytes } from "../../../features/activity/format"
import { useTimelineIntents } from "./timeline-intents"
import { ACTION_LABEL } from "../../../extensions/extension-status-word"
import { McpTaskStatus } from "../../mcp/mcp-task-status"
import "./cards.css"

// ── 图标(design.html 帧内路径的本地内联版) ─────────────────────────────────
/** 工具类图标(identity 分派出的 kind;未知 / 降级 = 立方体)。工作过程步骤行复用。 */
export function toolIcon(kind: string): JSX.Element {
  return icons(kind)
}

function icons(kind: string): JSX.Element {
  switch (kind) {
    case "read":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7z" />
          <circle cx="12" cy="12" r="2.5" />
        </svg>
      )
    case "list":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01" />
        </svg>
      )
    case "glob":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M3 7l2-3h5l2 3h7v11H3z" />
          <path d="M8 13h8" />
        </svg>
      )
    case "grep":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="11" cy="11" r="7" />
          <path d="M21 21l-4.3-4.3" />
        </svg>
      )
    case "webfetch":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7" />
          <path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7" />
        </svg>
      )
    case "websearch":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M3 12h18M12 3a15 15 0 0 1 0 18 15 15 0 0 1 0-18z" />
        </svg>
      )
    case "bash":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M4 17l6-6-6-6M12 19h8" />
        </svg>
      )
    case "edit":
    case "apply_patch":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z" />
        </svg>
      )
    case "write":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
          <path d="M14 3v6h6" />
        </svg>
      )
    case "skill":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 3l2.5 5.5L20 11l-5.5 2.5L12 19l-2.5-5.5L4 11l5.5-2.5z" />
        </svg>
      )
    case "task":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M12 7v5l3 2" />
        </svg>
      )
    case "cloud":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M17.5 19a4.5 4.5 0 0 0 .8-8.94 6 6 0 0 0-11.7 1.4A3.75 3.75 0 0 0 7 19z" />
        </svg>
      )
    default:
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M4 7l8-4 8 4-8 4z" />
          <path d="M4 7v10l8 4 8-4V7" />
          <path d="M12 11v10" />
        </svg>
      )
  }
}

/**
 * `#1475` AC5 非我方来源的行内图标:插头 = 第三方连接(MCP),拼图 = 插件,问号 = 来源不明。
 * 只给非我方步骤用 —— 我方步骤永远不带这三种图标(防冒充)。
 */
export function stepSourceIcon(kind: ToolStepSourceKind): JSX.Element {
  switch (kind) {
    case "mcp":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M9 2v5M15 2v5M6 7h12v4a6 6 0 0 1-12 0zM12 17v5" />
        </svg>
      )
    case "plugin":
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M10 3a2 2 0 0 1 4 0v2h4a1 1 0 0 1 1 1v4h-2a2 2 0 0 0 0 4h2v4a1 1 0 0 1-1 1h-4v-2a2 2 0 0 0-4 0v2H6a1 1 0 0 1-1-1v-4h2a2 2 0 0 0 0-4H5V6a1 1 0 0 1 1-1h4z" />
        </svg>
      )
    default:
      return (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M9.5 9a2.5 2.5 0 0 1 4.8 1c0 1.7-2.3 2.2-2.3 3.6M12 17h.01" />
        </svg>
      )
  }
}

/** `#1576` 执行位置的人话:本机 / 云端 / 主机名 / 位置未知。 */
export function provenanceLocationText(location: ToolProvenanceLocation): string {
  if (location.kind === "local") return t("codepuppy.timeline.locationLocal")
  if (location.kind === "cloud") return t("codepuppy.timeline.locationCloud")
  if (location.kind === "remote") return location.host
  return t("codepuppy.timeline.locationUnknown")
}

/**
 * `#1576` 步骤行尾的位置:只写离开这台电脑的(云端 / 远端主机)。本机与位置未知不写 —— 在本机跑是默认,
 * 「位置未知」只是噪音;来源与位置的完整说法在步骤详情底部。
 */
export function stepLocationText(provenance: ToolProvenance): string | undefined {
  const location = provenance.location
  return location.kind === "cloud" || location.kind === "remote" ? provenanceLocationText(location) : undefined
}

function chevron() {
  return (
    <svg class="a-tc-chev" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M9 6l6 6-6 6" />
    </svg>
  )
}

/**
 * `#1475` AC5 降级步骤详情里的那一句人话(原来常驻的「详情未展示」挪进详情):第三方 / 插件写出
 * 来源名,来源不明直说,还没有展示规则的我方工具只说「不在这里显示」。来源名是 dispatch 已净化
 * 有界的 origin;调用的输入 / 输出 / 错误零字符进文案。
 */
function safeSentence(head: ToolCardHead): string {
  const source = toolStepSourceOf(head)
  if (source?.kind === "mcp")
    return source.label
      ? t("codepuppy.timeline.stepHiddenMcp", { origin: source.label })
      : t("codepuppy.timeline.stepHiddenMcpAnon")
  // #1576:插件一律不带名字(包名 / 路径只进开发者详情);无快照按第三方说(来源只有三类)。
  if (source?.kind === "plugin") return t("codepuppy.timeline.stepHiddenPluginAnon")
  if (source?.kind === "unknown") return t("codepuppy.timeline.stepHiddenMcpAnon")
  return t("codepuppy.timeline.stepHiddenOwn")
}

/** `#1475` AC6:审批超时对所有 kind、所有来源都是同一句人话(纯静态,错误原文零字符进 DOM)。 */
function AskTimeoutNote() {
  return (
    <>
      <b data-codepuppy-ask-timeout>{t("codepuppy.timeline.askTimeout")}</b>
      <span>{t("codepuppy.timeline.askTimeoutBody")}</span>
    </>
  )
}

/** `#1475` AC6:答完的提问 —— 每个问题列出选项,高亮你选的那项;自己输入的答案单列。 */
function QuestionDetail(props: { part: ToolPart }) {
  const info = createMemo(() => questionStepInfoOf(props.part))
  return (
    <Show when={info()}>
      {(value) => (
        <div class="a-tc-qa" data-codepuppy-question-detail>
          <For each={value().items}>
            {(item) => (
              <div class="a-tc-qa-item">
                <Show
                  when={item.question}
                  fallback={
                    <Show when={item.questionHidden}>
                      <div class="a-tc-qa-q" data-codepuppy-details-hidden>
                        {t("codepuppy.timeline.detailsHidden")}
                      </div>
                    </Show>
                  }
                >
                  <div class="a-tc-qa-q">{item.question}</div>
                </Show>
                <div class="a-tc-qa-opts">
                  <For each={item.options}>
                    {(option) => (
                      <span class="a-tc-qa-opt" data-selected={option.selected ? "true" : undefined}>
                        {option.label}
                      </span>
                    )}
                  </For>
                  <For each={item.custom}>
                    {(answer) => (
                      <span class="a-tc-qa-opt" data-selected="true" data-custom="true">
                        {answer}
                      </span>
                    )}
                  </For>
                </div>
                <Show when={item.truncated}>
                  <TruncatedNote />
                </Show>
              </div>
            )}
          </For>
          <Show when={value().truncated}>
            <TruncatedNote />
          </Show>
        </div>
      )}
    </Show>
  )
}

export function StatBadge(props: { stat: { additions: number; deletions: number } }) {
  return (
    <span class="a-tc-stat">
      <Show when={props.stat.additions > 0}>
        <span class="a-tc-stat-add">+{props.stat.additions}</span>
      </Show>
      <Show when={props.stat.deletions > 0}>
        <span class="a-tc-stat-del">−{props.stat.deletions}</span>
      </Show>
    </span>
  )
}

// ── 输出体分支 ──────────────────────────────────────────────────────────────
function TruncatedNote() {
  return <div class="a-tc-truncated">{t("codepuppy.timeline.truncated")}</div>
}

function CardBody(props: { head: ToolCardHead; body: ToolCardBody }) {
  const term = () => (props.body.type === "term" ? props.body : undefined)
  const text = () => (props.body.type === "text" ? props.body : undefined)
  const files = () => (props.body.type === "files" ? props.body : undefined)
  const dir = () => (props.body.type === "dir" ? props.body : undefined)
  const grep = () => (props.body.type === "grep" ? props.body : undefined)
  const links = () => (props.body.type === "links" ? props.body : undefined)
  const diff = () => (props.body.type === "diff" ? props.body : undefined)
  const write = () => (props.body.type === "write" ? props.body : undefined)
  const patch = () => (props.body.type === "patch" ? props.body : undefined)
  return (
    <>
      <Show when={term()}>
        {(body) => (
          <div class="a-tc-term" data-streaming={body().streaming ? "true" : undefined}>
            <Show when={props.head.target}>
              <span class="a-tc-pmt">$ </span>
              {props.head.target}
              {"\n"}
            </Show>
            {body().output}
            <Show when={body().streaming}>
              <span class="a-tc-cursor" aria-hidden="true" />
            </Show>
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
          </div>
        )}
      </Show>
      <Show when={text()}>
        {(body) => (
          <div class="a-tc-out">
            {body().text}
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
          </div>
        )}
      </Show>
      <Show when={files()}>
        {(body) => (
          <div class="a-tc-files">
            <For each={body().files}>
              {(file) => (
                <div class="a-tc-file-row">
                  <Show
                    when={body().badge}
                    fallback={
                      <svg viewBox="0 0 24 24" aria-hidden="true">
                        <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
                        <path d="M14 3v6h6" />
                      </svg>
                    }
                  >
                    <FileBadge badge={body().badge!} />
                  </Show>
                  <span class="a-tc-file-dir">{dirnameOf(file)}</span>
                  <span class="a-tc-file-name">{basenameOf(file)}</span>
                </div>
              )}
            </For>
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
          </div>
        )}
      </Show>
      <Show when={dir()}>
        {(body) => (
          <div class="a-tc-dir" data-codepuppy-dir-grid>
            <div class="a-tc-dirgrid">
              <For each={body().entries}>
                {(entry) => (
                  <span class="a-tc-dir-item" data-entry={entry.dir ? "dir" : "file"}>
                    <Show
                      when={entry.dir}
                      fallback={
                        <svg viewBox="0 0 24 24" aria-hidden="true">
                          <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
                          <path d="M14 3v6h6" />
                        </svg>
                      }
                    >
                      <svg viewBox="0 0 24 24" aria-hidden="true">
                        <path d="M3 7l2-3h5l2 3h7v11H3z" />
                      </svg>
                    </Show>
                    {entry.name}
                  </span>
                )}
              </For>
            </div>
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
            {/* #583:footer 计数与头部(tool-card-model 的 list 分支)同一条规则 ——
                截断集的条数是**帽住的条数**,不是目录总量,直出即低报。诚实缺席,
                缺席提示由上方 TruncatedNote 承担;不截断才复述计数。 */}
            <Show when={!body().truncated}>
              <div class="a-tc-dircount">{t("codepuppy.timeline.countItems", { count: body().entries.length })}</div>
            </Show>
          </div>
        )}
      </Show>
      <Show when={grep()}>
        {(body) => (
          <div class="a-tc-grep" data-codepuppy-grep-body>
            <For each={body().rows}>
              {(row) => (
                <Show
                  when={row.kind === "match" ? row : undefined}
                  fallback={<div class="a-tc-grep-file">{row.kind === "file" ? row.path : ""}</div>}
                >
                  {(matchRow) => (
                    <div class="a-tc-grep-row">
                      <Show when={matchRow().line !== undefined}>
                        <span class="a-tc-grep-ln">:{matchRow().line}</span>
                      </Show>
                      <span class="a-tc-grep-text">
                        <For each={matchRow().spans}>
                          {(span) => (
                            <Show when={span.hit} fallback={span.text}>
                              <mark class="a-tc-grep-hit">{span.text}</mark>
                            </Show>
                          )}
                        </For>
                      </span>
                    </div>
                  )}
                </Show>
              )}
            </For>
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
          </div>
        )}
      </Show>
      {/* #586 富链接列表(G17):字母徽(不是 favicon,不发远端请求)+ 标题 + 域名。
          title 只来自结构化 allowlist(已过 redactor);缺席时降回清洗后的 href。 */}
      <Show when={links()}>
        {(body) => (
          <div class="a-tc-links">
            <For each={body().links}>
              {(link) => (
                <a class="a-tc-wr" href={link.href} target="_blank" rel="noopener noreferrer">
                  <span class="a-tc-fav" aria-hidden="true">
                    {link.letter}
                  </span>
                  <span class="a-tc-wt" data-fallback={link.title === undefined ? "href" : undefined}>
                    {link.title ?? link.href}
                  </span>
                  <span class="a-tc-wu">{link.host}</span>
                </a>
              )}
            </For>
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
          </div>
        )}
      </Show>
      <Show when={diff()}>{(body) => <DiffBody patch={body().patch} />}</Show>
      <Show when={write()}>
        {(body) => (
          <div class="a-tc-write">
            <Show when={body().path}>
              <div class="a-tc-file-row">
                <FileBadge badge="write" />
                <span class="a-tc-file-dir">{dirnameOf(body().path!)}</span>
                <span class="a-tc-file-name">{basenameOf(body().path!)}</span>
              </div>
            </Show>
            <div class="a-tc-out">
              {body().preview.join("\n")}
              <div class="a-tc-write-note">{t("codepuppy.timeline.writeLines", { count: body().totalLines })}</div>
              <Show when={body().approx}>
                <TruncatedNote />
              </Show>
            </div>
          </div>
        )}
      </Show>
      <Show when={patch()}>
        {(body) => (
          <div class="a-tc-patch">
            <For each={body().files}>
              {(file) => (
                <div class="a-tc-patch-row">
                  <FileBadge badge={file.badge} />
                  <span class="a-tc-file-dir">{dirnameOf(file.path)}</span>
                  <span class="a-tc-file-name">{basenameOf(file.path)}</span>
                  <StatBadge stat={{ additions: file.additions, deletions: file.deletions }} />
                </div>
              )}
            </For>
            <Show when={body().truncated}>
              <TruncatedNote />
            </Show>
          </div>
        )}
      </Show>
    </>
  )
}

// ── 工具级错误卡(#590,design §③ .errcard 帧) ─────────────────────────────
// 标题行 = 固定标题「工具执行失败」+ 复制,由 ToolStepDetail **常驻渲染**
// (R1 Major:超帽错误默认收起时也必须能看到标题、能复制,与设计稿的常驻卡片头
// 同口径);受开合控制的只有 mono 错误正文。error 体不走 CardBody 分支。
// 复制:剪贴板通道缺席即不渲染按钮(fail-closed),与回合末脚注同一口径。
//
// 「模型网关错误」分类:**登记不做**(R3 Blocker 裁决)。引擎侧没有 typed gateway
// provenance,而词面判据在 task 上被证明既无真阳性也有可达误报:
// ① 子会话的 provider 错误由 processor 写进 assistant error 并返回 stop
//   (packages/opencode/src/session/processor.ts:599),而 TaskTool.runTask 只取
//   最后一段 text、不检查 result.info.error(packages/opencode/src/tool/task.ts:200)
//   —— 后台任务照记 completed,模型网关失败根本到不了 task 工具错误卡;
// ② TaskTool 会把模型可控的 subagent_type 原样写进 unknown-agent 错误文本
//   (packages/opencode/src/tool/task.ts:131),"Unknown agent type: gateway" 这类
//   词面即成可达误报;
// ③ ToolPart.tool === "task" 也非可信来源:插件可注册同名自定义工具覆盖内建
//   (registry.ts:251 内建后接自定义、tools.ts:92 按 ID 后写覆盖)。
// 将来上游给 ToolPart 补了结构化的网关失败字段(typed provenance)后,才允许
// 基于**该 typed 字段**恢复分类标题;词面推断在任何情况下都不得回来。
// 代码副标(状态码/原因短语)同理不做:数据面没有状态字段,反推是把推测当事实。
//
// 重试 / 换模型:**登记跳过** —— 工具重跑没有 typed 通道,模型选择器的开合是
// composer 的私有状态(codepuppy-composer 的 useChip,无对外开启入口)。没有现成
// 会话命令入口就不接,不为它们新建链路、也不放只会假装可用的按钮。
function ToolErrorHead(props: { message: string }) {
  const canCopy = typeof navigator !== "undefined" && !!navigator.clipboard
  return (
    <div class="a-tc-err-head">
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <circle cx="12" cy="12" r="9" />
        <path d="M4.9 4.9l14.2 14.2" />
      </svg>
      <b>{t("codepuppy.timeline.toolErrorGeneric")}</b>
      <Show when={canCopy}>
        <CopyButton
          class="a-tc-err-copy"
          dataAttr="data-codepuppy-tool-error-copy"
          label={t("codepuppy.timeline.copyError")}
          text={() => props.message}
        />
      </Show>
    </div>
  )
}

const BADGE_KEYS = {
  add: "codepuppy.timeline.badgeAdd",
  modify: "codepuppy.timeline.badgeModify",
  delete: "codepuppy.timeline.badgeDelete",
  move: "codepuppy.timeline.badgeMove",
  read: "codepuppy.timeline.badgeRead",
  write: "codepuppy.timeline.badgeWrite",
} as const

/** 文件行徽章六态(读取/写入/移动/新增/修改/删除)。 */
export function FileBadge(props: { badge: keyof typeof BADGE_KEYS }) {
  return (
    <span class="a-tc-badge" data-badge={props.badge}>
      {t(BADGE_KEYS[props.badge])}
    </span>
  )
}

function DiffBody(props: { patch: string }) {
  const view = createMemo(() => diffViewOf(props.patch))
  return (
    <Show when={!view().unavailable} fallback={<div class="a-tc-out">{t("codepuppy.timeline.diffUnavailable")}</div>}>
      <div class="a-tc-diff">
        <For each={view().rows}>
          {(row) => (
            <Show when={row.kind !== "gap"} fallback={<div class="a-tc-diff-gap" aria-hidden="true" />}>
              <div class="a-tc-diff-line" data-kind={row.kind}>
                <span class="a-tc-diff-gut">{row.kind === "add" ? row.newLine : row.oldLine}</span>
                <span class="a-tc-diff-sign">{row.kind === "add" ? "+" : row.kind === "del" ? "−" : " "}</span>
                <span class="a-tc-diff-text">{row.text}</span>
              </div>
            </Show>
          )}
        </For>
        <Show when={view().truncated}>
          <TruncatedNote />
        </Show>
      </div>
    </Show>
  )
}

// ── `#1473` 工作过程某一步的详情(复用各类卡片正文,不再常驻) ─────────────
// 头部信息(动作 / 对象 / 失败)已在步骤行上说过一遍,这里不重复(design §6「每样信息只出现
// 一次」);成功不挂状态;「开发者详情」只在详情底部。来源安全规则不变:metadata-only 降级
// 只有确定的隐藏理由与开发者详情,input / output / error 的内容零字符进 DOM。
/**
 * MCP 2026 `#mcp-task-card` + `#mcp-app-rail`:a background task this call started, live inside the card, and the
 * `ui://` view its tool declares (opens, or reopens after closing, in the right rail). Absent intents render nothing.
 */
// Spec「体验约定」: a view the tool returns opens straight into the right rail. Only calls this window saw still running
// open on their own, once; finished calls replayed from history wait for the user's click (the card can reopen any time).
const mcpLiveCalls = new Set<string>()
const mcpOpenedCalls = new Set<string>()
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

/** §4.5: the card's own data for its view — arguments, then its CallToolResult, or the task's cancellation. */
export function mcpViewToolDataOf(part: ToolPart, task?: McpTaskView): McpViewToolData {
  const state = part.state as { status: string; input?: unknown; output?: unknown; error?: unknown; metadata?: unknown }
  const data: McpViewToolData = record(state.input) ? { input: state.input } : {}
  if (task?.status === "cancelled") return { ...data, cancelled: task.statusMessage ? { reason: task.statusMessage } : {} }
  if (state.status === "completed") {
    const structured = record(state.metadata) && record(state.metadata.structuredContent) ? state.metadata.structuredContent : undefined
    return {
      ...data,
      result: { content: [{ type: "text", text: typeof state.output === "string" ? state.output : "" }], ...(structured ? { structuredContent: structured } : {}) },
    }
  }
  if (state.status === "error") return { ...data, result: { content: [{ type: "text", text: typeof state.error === "string" ? state.error : "" }], isError: true } }
  return data
}

/** AC-06: a validated tool icon in the step row; without one the row keeps its usual icon. */
export function McpToolIcon(props: { part: ToolPart }) {
  const intents = useTimelineIntents()
  const tool = createMemo(() => (intents.mcpToolIcon ? mcpToolOf(props.part) : undefined))
  const [icon] = createResource(tool, (value) => intents.mcpToolIcon!(value.server, value.tool).catch(() => undefined))
  // Only a SafeIcon reaches here: an inline raster main already decoded and checked.
  return <Show when={icon()?.src.startsWith("data:image/") ? icon() : undefined}>{(safe) => <img class="a-tl-pf-mcp-icon" data-codepuppy-mcp-icon src={safe().src} alt="" width={16} height={16} />}</Show>
}

export function McpToolExtras(props: { part: ToolPart }) {
  const intents = useTimelineIntents()
  const task = createMemo(() => intents.mcpTask?.(props.part.callID))
  const tool = createMemo(() => (intents.mcpView ? mcpToolOf(props.part) : undefined))
  const [view] = createResource(tool, (value) => intents.mcpView!.target(value.server, value.tool).catch(() => undefined))
  createEffect(() => {
    const callID = props.part.callID
    const status = props.part.state.status
    if (status === "pending" || status === "running") mcpLiveCalls.add(callID)
    const target = view()
    if (status !== "completed" || !target || !mcpLiveCalls.has(callID) || mcpOpenedCalls.has(callID)) return
    mcpOpenedCalls.add(callID)
    mcpLiveCalls.delete(callID)
    intents.mcpView?.open(target, callID, mcpViewToolDataOf(props.part, task()))
  })
  // A view opened while the call was still running gets the outcome when the card reaches it.
  createEffect(() => {
    const status = props.part.state.status
    const cancelled = task()?.status === "cancelled"
    if (status === "completed" || status === "error" || cancelled) intents.mcpView?.update(props.part.callID, mcpViewToolDataOf(props.part, task()))
  })
  return (
    <>
      <Show when={task()}>
        {(value) => (
          <McpTaskStatus
            task={{ status: value().status, statusMessage: value().inputError ?? value().statusMessage, cancelRequested: value().cancelRequested, transport: value().transport, ...value().presentation }}
            onCancel={() => intents.cancelMcpTask?.(value())}
          />
        )}
      </Show>
      <Show when={view()}>
        {(target) => (
          <button type="button" class="a-swk-btn" data-codepuppy-mcp-view-open onClick={() => {
              // A view the user opened is not opened a second time when the call completes.
              mcpOpenedCalls.add(props.part.callID)
              intents.mcpView?.open(target(), props.part.callID, mcpViewToolDataOf(props.part, task()))
            }}>
            {t("codepuppy.mcp.view.open")}
          </button>
        )}
      </Show>
    </>
  )
}

/**
 * owner 2026-12-09:助手用到一个要登录的连接器、这一步没成,它的结果上带「登录」,打开窗口里唯一的登录窗口
 * (会话顶上不再挂这句提醒)。登好了(引擎报的状态不再是要登录)它自己消失;登录没成由那个窗口自己说。
 */
function ConnectorSignIn(props: { part: ToolPart }) {
  const intents = useTimelineIntents()
  const [busy, setBusy] = createSignal(false)
  const server = createMemo(() => {
    const needsSignIn = intents.connectorNeedsSignIn
    const call = props.part.state.status === "error" && intents.authenticateMcp ? mcpToolOf(props.part) : undefined
    return call && needsSignIn?.(call.server) ? call.server : undefined
  })
  const signIn = (name: string) => {
    const authenticate = intents.authenticateMcp
    if (busy() || !authenticate) return
    setBusy(true)
    void authenticate(name).finally(() => setBusy(false))
  }
  return (
    <Show when={server()}>
      {(name) => (
        <div class="a-tc-actions">
          <Button size="xs" variant="secondary" data-codepuppy-connector-sign-in="" loading={busy()} onClick={() => signIn(name())}>
            {ACTION_LABEL.authorize}
          </Button>
        </div>
      )}
    </Show>
  )
}

export function ToolStepDetail(props: { part: ToolPart }) {
  const head = createMemo(() => toolCardHeadOf(props.part))
  const video = createMemo(() => videoProgressLineOf(props.part))
  const body = createMemo(() => toolCardBodyOf(props.part))
  const hasBody = () => body().type !== "none" && body().type !== "hidden" && body().type !== "error"
  // #879:命令说明副行经模型层 identity 分派 + redactor(不再直读 input)。
  const description = createMemo(() => bashDescriptionOf(props.part))
  const task = createMemo(() => (head().kind === "task" ? taskCardInfoOf(props.part) : undefined))
  const intents = useTimelineIntents()
  // T8「在面板打开」:write/edit 的文件目标 + openFile intent 双在场才渲染(fail-closed)。
  const openPath = createMemo(() => openTargetOf(props.part))
  // T19 诊断行:edit/write 完成态的本文件 ERROR 级诊断(有界;缺席零渲染)。
  const diag = createMemo(() => diagnosticsOf(props.part))
  // #587 开发者详情:快照在场才有(无快照历史行没有可信 identity 可陈列)。
  const dev = createMemo(() => toolDevDetailsOf(props.part))
  // `#1576` 详情底部的「来源 · 位置」:每一步都有(只读持久化快照)。
  const provenance = createMemo(() => toolProvenanceOf(props.part))
  // `#1475` AC6:审批超时只说人话,不再显示引擎原文(所有 kind 同一句)。
  const errorBody = () => {
    const value = body()
    return value.type === "error" && !head().askTimedOut ? value : undefined
  }
  // `#1757`:失败原文里写着本机出网拒绝(含原因)时,卡片按原因说一句人话。
  const egressDenied = createMemo(() => egressDenialOfFailure(props.part.state.status === "error" ? props.part.state.error : undefined))
  return (
    <div class="a-tl-pf-detail" data-codepuppy-step-detail>
      <Show when={video()}>{(value) => <div class="a-tc-facts" data-codepuppy-video-progress>{t(value().key as Parameters<typeof t>[0])} · {value().amount}</div>}</Show>
      {/* 次级事实(原卡头的第二行):目录 / include、子任务 agent。脱敏失败出确定标记(AC5)。 */}
      <Show when={head().detail || head().detailHidden || task()?.agent || task()?.agentHidden}>
        <div class="a-tc-facts">
          <Show when={head().detail}>
            <span class="a-tc-detail">{head().detail}</span>
          </Show>
          <Show when={head().detailHidden}>
            <span class="a-tc-detail" data-codepuppy-details-hidden>
              {t("codepuppy.timeline.detailsHidden")}
            </span>
          </Show>
          <Show when={task()?.agent}>
            <span class="a-tc-agent">
              <i aria-hidden="true" />
              {task()!.agent}
            </span>
          </Show>
          <Show when={task()?.agentHidden}>
            <span class="a-tc-agent" data-codepuppy-details-hidden>
              <i aria-hidden="true" />
              {t("codepuppy.timeline.detailsHidden")}
            </span>
          </Show>
        </div>
      </Show>
      {/* `#1475`:命令说明已是步骤行的对象(每样信息只出现一次),命令原文是终端正文首行。
          #934 Minor:说明脱敏失败 → 步骤行退回命令,确定标记留在这里(AC5)。 */}
      <Show when={description()?.hidden}>
        <div class="a-tc-subdesc" data-codepuppy-details-hidden>
          {t("codepuppy.timeline.detailsHidden")}
        </div>
      </Show>
      <Show when={(task()?.childSessionID && intents.openSession) || (openPath() && intents.openFile)}>
        <div class="a-tc-actions">
          <Show when={task()?.childSessionID && intents.openSession}>
            <button type="button" class="a-tc-open" onClick={() => intents.openSession!(task()!.childSessionID!)}>
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M15 3h6v6M10 14L21 3M21 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5" />
              </svg>
              {t("codepuppy.timeline.openSubtask")}
            </button>
          </Show>
          <Show when={openPath() && intents.openFile}>
            <button
              type="button"
              class="a-tc-openp"
              data-codepuppy-open-in-panel
              onClick={() => intents.openFile!({ path: openPath()! })}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M15 3h6v6M10 14L21 3M21 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5" />
              </svg>
              {t("codepuppy.timeline.openInPanel")}
            </button>
          </Show>
        </div>
      </Show>
      {/* #587 安全通用卡(AC2):metadata-only 降级陈述确定的隐藏理由;纯静态文案,
          不携带参数/错误/输出,也没有任何展开入口。#1214 AC2:审批超时是确定结局,
          文案仍纯静态,错误原文零字符进 DOM。 */}
      <Show when={head().metadataOnly}>
        <div class="a-tc-safe" data-codepuppy-safe-card>
          <Show when={head().askTimedOut} fallback={<span>{safeSentence(head())}</span>}>
            <AskTimeoutNote />
          </Show>
        </div>
      </Show>
      <Show when={!head().metadataOnly && head().askTimedOut}>
        <div class="a-tc-safe" data-codepuppy-ask-timeout-card>
          <AskTimeoutNote />
        </div>
      </Show>
      <Show when={head().kind === "question"}>
        <QuestionDetail part={props.part} />
      </Show>
      {/* AC5:redactor 失败的整字段 → 确定「详情已隐藏」,无 raw 旁路。 */}
      <Show when={body().type === "hidden"}>
        <div class="a-tc-out" data-codepuppy-details-hidden>
          {t("codepuppy.timeline.detailsHidden")}
        </div>
      </Show>
      <Show when={hasBody()}>
        <CardBody head={head()} body={body()} />
      </Show>
      <Show when={errorBody()}>
        {(err) => (
          <div class="a-tc-err" role="alert">
            <ToolErrorHead message={err().message} />
            {/* `#1757`:本机出网策略拒的,按拒绝原因说一句(你拒绝了 / 不是公网地址 / 超时 / 不可用)。#2000:这一句**换掉**原文 ——
                原文里附着写给模型的那句(「不要排查网络或绕开代理」),不是给用户读的;原文仍可经标题行的复制拿到。 */}
            <Show when={egressDenied()}>
              {(denied) => (
                <div class="a-tc-net" data-codepuppy-egress-denied={denied().detail ?? "policy"}>
                  {egressDenialCopy(denied())}
                </div>
              )}
            </Show>
            {/* `#1572`:认得出卡在哪一层就在原错误文字之上加一句;原文字不动(认不出时整块逐字不变)。 */}
            <Show when={!egressDenied() && err().netLayer}>
              {(layer) => (
                <div class="a-tc-net" data-codepuppy-net-layer={layer()}>
                  {netFailureCopy(layer(), err().host)}
                </div>
              )}
            </Show>
            <Show when={!egressDenied()}>
              <div class="a-tc-error-body">
                {err().message}
                <Show when={err().truncated}>
                  <TruncatedNote />
                </Show>
              </div>
            </Show>
          </div>
        )}
      </Show>
      <ConnectorSignIn part={props.part} />
      <Show when={diag().rows.length > 0}>
        <div class="a-tc-diag" data-codepuppy-tool-diagnostics>
          <For each={diag().rows}>
            {(row) => (
              <div class="a-tc-diag-row">
                <span class="a-tc-diag-lvl">{t("codepuppy.timeline.diagError")}</span>
                <span class="a-tc-diag-loc">{row.line === undefined ? row.file : `${row.file}:${row.line}`}</span>
                <span class="a-tc-diag-msg">{row.message}</span>
              </div>
            )}
          </For>
          <Show when={diag().truncated}>
            <TruncatedNote />
          </Show>
        </div>
      </Show>
      <div class="a-tc-prov" data-codepuppy-step-provenance>
        {t("codepuppy.timeline.stepProvenance", {
          source: t(PROVENANCE_SOURCE_KEYS[provenance().source]),
          location: provenanceLocationText(provenance().location),
        })}
      </div>
      {/* #587 开发者详情(AC3/AC4):technical-id / canonical identity / authority 证明只在这里,
          且只在详情底部;默认折叠(原生 details 无 open 属性),纯文本、已限长,不参与任何
          授权/策略/计费判定(cards-contract 的 import 面棘轮钉着)。#1576 加 location / origin。 */}
      <Show when={dev()}>
        {(info) => (
          <details class="a-tc-dev" data-codepuppy-dev-details>
            <summary>{t("codepuppy.timeline.devDetails")}</summary>
            <div class="a-tc-dev-body">
              <Show when={info().readable}>{(readable) => <div data-tool-readable>{readable()}</div>}</Show>
              <div>{info().canonical}</div>
              <div>technical-id: {info().technicalId}</div>
              <div>authority: {info().authority}</div>
              <div>location: {info().location}</div>
              <Show when={info().origin}>{(origin) => <div>origin: {origin()}</div>}</Show>
            </div>
          </details>
        )}
      </Show>
    </div>
  )
}

// ── 本轮产出(#timeline-rich-blocks / #topbar-activity `.turn-files`):这一回合改过的文件,每个一枚文件卡 ──
// 名字 + 文件大小(文件已不在时退回增删行数);点一下在右栏唯一预览里打开(宿主没接预览时跳到审查页签;两个都没有就只展示)。
// 同名文件写出完整路径才分得开;完整路径也给读屏。大小查回来之前那一格先空着,不先显示一个随后要换掉的数。
export function TurnDiffSummaryRow(props: { row: Extract<TimelineRow, { kind: "diffsum" }> }) {
  const intents = useTimelineIntents()
  const open = () => intents.openWorkspaceFile ?? intents.openFile
  const [sizes, setSizes] = createSignal<{ key: string; sizes: ReadonlyMap<string, number | undefined> }>()
  const sizeKey = () => (intents.fileSizes ? props.row.files.map((file) => file.file).join("\n") : undefined)
  createEffect(() => {
    const key = sizeKey()
    const lookup = intents.fileSizes
    if (key === undefined || !lookup) return
    const paths = key.split("\n")
    void lookup(paths)
      .catch(() => paths.map(() => undefined))
      .then((found) => {
        if (sizeKey() === key) setSizes({ key, sizes: new Map(paths.map((path, at) => [path, found[at]])) })
      })
  })
  /** 查回来的大小;没接查询 / 文件已不在 → null(显示增删行数);还在查 → undefined(先空着)。 */
  const sizeOf = (path: string): number | null | undefined => {
    if (sizeKey() === undefined) return null
    const current = sizes()
    if (!current || current.key !== sizeKey()) return undefined
    return current.sizes.get(path) ?? null
  }
  const sizeCell = (file: { file: string; additions: number; deletions: number }) => {
    const size = sizeOf(file.file)
    if (size === undefined) return undefined
    if (size === null) return <StatBadge stat={{ additions: file.additions, deletions: file.deletions }} />
    return <span class="sz num">{formatBytes(size)}</span>
  }
  const shownName = (path: string) => {
    const name = basenameOf(path)
    return props.row.files.filter((other) => basenameOf(other.file) === name).length > 1 ? path : name
  }
  const fileInner = (file: { file: string; additions: number; deletions: number }) => (
    <>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
        <path d="M14 3v6h6" />
      </svg>
      <span class="ellipsis">{shownName(file.file)}</span>
      {sizeCell(file)}
    </>
  )
  return (
    <section class="a-tl-row a-turn-files" data-codepuppy-timeline-row="diffsum" aria-label={t("codepuppy.timeline.turnFiles")}>
      <div class="turn-files-h">{t("codepuppy.timeline.turnFiles")}</div>
      <div class="turn-files">
        <For each={props.row.files}>
          {(file) => (
            <Show when={open()} fallback={<span class="ui-filepill">{fileInner(file)}</span>}>
              {(openFile) => (
                <button type="button" class="ui-filepill" aria-label={`${t("codepuppy.timeline.turnFilesOpen")} ${file.file}`} onClick={() => openFile()({ path: file.file })}>
                  {fileInner(file)}
                </button>
              )}
            </Show>
          )}
        </For>
      </div>
      <Show when={props.row.truncated}>
        <TruncatedNote />
      </Show>
    </section>
  )
}

// ── 回合级错误卡(全宽,纯文本,无动作) ────────────────────────────────────
function turnNetCopy(row: Extract<TimelineRow, { kind: "turnError" }>): string | undefined {
  if (row.netLayer) return netFailureCopy(row.netLayer, row.netHost)
  if (row.netUnattributed) return t("codepuppy.net.unattributed")
  return undefined
}

// `#1588`(批准稿 frame.html#turn-error):五类认得出的原因 —— 标题说原因、按钮走既有入口,错误名 / 状态码 / 服务原话
// 只进「开发者详情」。按钮的 intent 缺席即不出(fail-closed);「换模型」= 输入框模型选择器,composer 没登记时不出。
const TURN_ERROR_TITLE: Record<TurnErrorCause, Parameters<typeof t>[0]> = {
  billing: "codepuppy.timeline.turnErrorBilling",
  allowance: "codepuppy.timeline.turnErrorAllowancePlain",
  routeStopped: "codepuppy.timeline.turnErrorRouteStopped",
  auth: "codepuppy.timeline.turnErrorAuth",
  rateLimit: "codepuppy.timeline.turnErrorRateLimit",
  contextOverflow: "codepuppy.timeline.turnErrorContextOverflow",
  outputLength: "codepuppy.timeline.turnErrorOutputLength",
}

function TurnErrorActions(props: { cause: TurnErrorCause }) {
  const intents = useTimelineIntents()
  const [continueFailed, setContinueFailed] = createSignal(false)
  const action = (label: Parameters<typeof t>[0], run: (() => void) | undefined) =>
    run && (
      <button type="button" class="a-turn-err-act" onClick={() => run()}>
        {t(label)}
      </button>
    )
  // 「继续」走中断行同一个续写入口:发送被拒同样就地说失败,不静默吞掉。
  const resume = () => {
    const handler = intents.continueTurn
    if (!handler) return undefined
    return () => {
      setContinueFailed(false)
      void Promise.resolve()
        .then(handler)
        .catch(() => setContinueFailed(true))
    }
  }
  const buttons = createMemo(() => {
    if (props.cause === "allowance") return []
    // 线路停收不是额度问题,充值没用:换一个模型,或等停收恢复后重试(重试走回合卡已有的继续入口)。
    if (props.cause === "routeStopped")
      return [action("codepuppy.timeline.turnErrorChooseModel", intents.chooseModel), action("codepuppy.common.retry", resume())]
    if (props.cause === "billing")
      return [
        action("codepuppy.timeline.turnErrorRecharge", intents.recharge),
        action("codepuppy.timeline.turnErrorChooseModel", intents.chooseModel),
      ]
    if (props.cause === "auth")
      return [
        action("codepuppy.timeline.turnErrorSignIn", intents.signIn),
        action("codepuppy.timeline.turnErrorSettings", intents.openSettings),
      ]
    if (props.cause === "contextOverflow")
      return [
        action("codepuppy.timeline.turnErrorNewChat", intents.newSession),
        action("codepuppy.timeline.turnErrorChooseModel", intents.chooseModel),
      ]
    if (props.cause === "outputLength") return [action("codepuppy.timeline.turnErrorContinue", resume())]
    return []
  })
  return (
    <Show when={buttons().some(Boolean)}>
      <span class="a-turn-err-acts" data-codepuppy-turn-error-actions>
        {buttons()}
        <Show when={continueFailed()}>
          <span class="a-tl-int-failed" role="status">
            {t("codepuppy.timeline.continueFailed")}
          </span>
        </Show>
      </span>
    </Show>
  )
}

/** 错误名 / 状态码 / 服务原话只进这里(`#1588` 批准稿的「开发者详情」)。 */
function TurnErrorDevDetails(props: { row: Extract<TimelineRow, { kind: "turnError" }> }) {
  const detail = () =>
    [props.row.name, props.row.statusCode].filter((item) => item !== undefined).join(" ") +
    (props.row.message ? ` · ${props.row.message}` : "")
  return (
    <details class="a-turn-err-dev" data-codepuppy-dev-details>
      <summary>{t("codepuppy.timeline.devDetails")}</summary>
      <span class="a-turn-err-code">{detail()}</span>
    </details>
  )
}

function AllowanceExhaustedBody(props: { row: Extract<TimelineRow, { kind: "turnError" }> }) {
  const intents = useTimelineIntents()
  const headline = createMemo(() => {
    const item = props.row.allowance
    const when = item ? allowanceResetDate(item) : undefined
    const key = allowanceMessageKey(item?.windows ?? [], when !== undefined)
    if (!when) return t(key)
    return t(key, { when: formatAllowanceReset(when) })
  })
  return (
    <>
      <b>{headline()}</b>
      <Show when={intents.enableOverflow}>
        <span class="a-turn-err-acts" data-codepuppy-turn-error-actions>
          <button type="button" class="a-turn-err-act" onClick={() => intents.enableOverflow?.()}>
            {t("codepuppy.timeline.turnErrorEnableOverflow")}
          </button>
        </span>
      </Show>
      <TurnErrorDevDetails row={props.row} />
    </>
  )
}

function TurnErrorCauseBody(props: { row: Extract<TimelineRow, { kind: "turnError" }>; cause: TurnErrorCause }) {
  if (props.cause === "allowance") return <AllowanceExhaustedBody row={props.row} />
  return (
    <>
      <b>{t(TURN_ERROR_TITLE[props.cause])}</b>
      <TurnErrorActions cause={props.cause} />
      <TurnErrorDevDetails row={props.row} />
    </>
  )
}

export function TurnErrorCard(props: { row: Extract<TimelineRow, { kind: "turnError" }> }) {
  return (
    <div
      class="a-tl-row a-turn-err"
      data-codepuppy-timeline-row="turn-error"
      data-cause={props.row.cause}
      role="alert"
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <circle cx="12" cy="12" r="9" />
        <path d="M12 8v5M12 16h.01" />
      </svg>
      <div class="a-turn-err-content">
        <Show when={props.row.cause} fallback={<TurnErrorDefaultBody row={props.row} />}>
          {(cause) => <TurnErrorCauseBody row={props.row} cause={cause()} />}
        </Show>
      </div>
    </div>
  )
}

/** 认不出原因的回合错误:`#1588` 之前的呈现,逐字不变。 */
function TurnErrorDefaultBody(props: { row: Extract<TimelineRow, { kind: "turnError" }> }) {
  return (
    <>
      <b>{t("codepuppy.timeline.turnErrorTitle")}</b>
      {/* `#1382`:围栏拒绝时换的是**这一句**,卡的形态不变(已批帧 2026-07-23:图标 + 固定
          标题 + 一段正文 + mono 错误码)。换掉而不是追加,是因为被换掉的那段正文正是
          `Forbidden: alpha egress policy: …` 这串英文工程话 —— 它今天就在这里,而用户读不出
          「是自己这台电脑拦的」。归因只在认出 reason=unregistered 时给;认不出一律走原文案。 */}
      {/* `#1572`:不是策略拒绝、但引擎认出了卡在哪一层(或明确没拿到任何应答)⇒ 同一位置换成分层那一句;
          认不出一律走原文案。 */}
      <Show
        when={props.row.egressDenied}
        fallback={
          <Show
            when={turnNetCopy(props.row)}
            fallback={
              <Show when={props.row.message}>
                <p>{props.row.message}</p>
              </Show>
            }
          >
            {(copy) => <p data-codepuppy-net-layer={props.row.netLayer ?? "unattributed"}>{copy()}</p>}
          </Show>
        }
      >
        {(denied) => <p data-codepuppy-egress-denied={denied().detail ?? "policy"}>{egressDenialCopy(denied())}</p>}
      </Show>
      {/* 说出了联网失败卡在哪(或明确是中途断开)⇒ 错误名与引擎原文只进开发者详情(0.2.4 owner「总是有这些报错」);
          围栏拒绝与认不出的保持已批帧的 mono 错误码。 */}
      <Show
        when={!props.row.egressDenied && turnNetCopy(props.row)}
        fallback={<span class="a-turn-err-code">{props.row.name}</span>}
      >
        <TurnErrorDevDetails row={props.row} />
      </Show>
    </>
  )
}

// ── 助手侧媒体预览行(数据源 = 工具附件通道 / 顶层 file part 的快照) ────────
export function TimelineMediaRow(props: { media: TimelineMediaSource }) {
  const intents = useTimelineIntents()
  const inner = () => (
    <>
      <span class="a-media-thumb" aria-hidden="true">
        <Show
          when={mediaThumbable(props.media.url)}
          fallback={
            <svg viewBox="0 0 24 24">
              <rect x="3" y="4" width="18" height="16" rx="2" />
              <circle cx="8.5" cy="10" r="1.6" />
              <path d="M21 16l-5-5L6 20" />
            </svg>
          }
        >
          <img src={props.media.url} alt="" loading="lazy" />
        </Show>
      </span>
      <span class="a-media-name">
        <b>{props.media.name}</b>
        <small>{mediaLabelOf(props.media.mime, props.media.name)}</small>
      </span>
    </>
  )
  return (
    <div class="a-tl-row a-media" data-codepuppy-timeline-row="media">
      <Show when={intents.focusArtifact} fallback={<div class="a-media-row">{inner()}</div>}>
        <button
          type="button"
          class="a-media-row"
          onClick={() =>
            intents.focusArtifact!(props.media)
          }
        >
          {inner()}
        </button>
      </Show>
    </div>
  )
}

// ── 产物链接行(§⑥ 已批形态) ──────────────────────────────────────────────
/** `#1922`:本回合本机写成的文档 —— 点开在右栏唯一预览(与「本次产出」同一个工作区文件来源);没有打开入口时按钮不可点。 */
export function TimelineLocalDeliveries(props: { row: Extract<TimelineRow, { kind: "localDeliveries" }> }) {
  const intents = useTimelineIntents()
  return (
    <div class="a-tl-row a-artrows" data-codepuppy-timeline-row="localDeliveries" role="list" aria-label={t("codepuppy.timeline.localDeliveriesLabel")}>
      <For each={props.row.files}>
        {(file) => (
          <div role="listitem">
            <Button variant="ghost" size="sm" icon="file" disabled={!intents.openWorkspaceFile} onClick={() => intents.openWorkspaceFile?.({ path: file.path })}>
              {file.name}
            </Button>
          </div>
        )}
      </For>
    </div>
  )
}

export function TimelineArtifactRows(props: { row: Extract<TimelineRow, { kind: "artifacts" }> }) {
  const intents = useTimelineIntents()
  return (
    <div
      class="a-tl-row a-artrows"
      data-codepuppy-timeline-row="artifacts"
      role="list"
      aria-label={t("codepuppy.timeline.artifactsLabel")}
    >
      <For each={props.row.links}>
        {(link) => (
          <button
            type="button"
            class="a-artrow"
            role="listitem"
            data-previewable={routeArtifact({ name: link.name }).rendererId !== "fallback" ? "true" : "false"}
            disabled={!intents.focusArtifact}
            onClick={() => intents.focusArtifact?.({ id: link.id, name: link.name, runId: link.runId })}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7" />
              <path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7" />
            </svg>
            <span class="a-artrow-name">{link.name}</span>
          </button>
        )}
      </For>
    </div>
  )
}
