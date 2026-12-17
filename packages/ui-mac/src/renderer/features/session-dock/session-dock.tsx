// 输入框上方的停靠区(spec 体验约定 9、BR-09、AC-14;design §6「统一阻塞审批卡」被否决)。
//
// 自上而下:子助手进度卡 → 连接器提问卡(SchemaForm,含多选)→ 通用表单卡(FormFieldsForm,§4.1)→ 普通待批准操作卡 → 排队的后续输入。
// 普通审批停靠在这里,不拦住阅读;只有确实需要明确同意的事项(由调用方给出 `consent`)才用阻断式对话框。
// 判断与提交都交给既有权威(审批账本、引擎收件箱、MCP 回复通道),这里只呈现与转发用户的选择。
import { createSignal, For, mapArray, Show, type JSX } from "solid-js"
import {
  ApprovalDockCard,
  Button,
  CollapsibleGroup,
  ConsentDialog,
  Icon,
  InlineNotice,
  QueuedInputsBar,
  SchemaForm,
  StatusIndicator,
  StepProcessRow,
  type ApprovalDecision,
  type ConsentItem,
  type ProcessStep,
  type QueuedAction,
  type RiskLevel,
  type Status,
} from "../../design-system"
import type { ApprovalRequest, FormRequest, McpElicitationReply, McpElicitationRequest } from "../../../shared/engine-types"
import { acceptReply, elicitationSchema, externalFields } from "./elicitation"
import { FormFieldsForm } from "./form-fields-form"
import { queuedLabel, type QueuedItem } from "./inbox-queue"
import "./session-dock.css"

export type SubagentCard = {
  id: string
  title: string
  agent: string
  status: Status
  steps?: ReadonlyArray<ProcessStep>
  onOpen?: () => void
}

export type ConsentRequest = {
  title: string
  description?: JSX.Element
  items: ReadonlyArray<ConsentItem>
  onAllow: () => void | Promise<void>
  onDeny: () => void
}

export type SessionDockProps = {
  subagents?: ReadonlyArray<SubagentCard>
  elicitations?: ReadonlyArray<McpElicitationRequest>
  onElicitationReply?: (request: McpElicitationRequest, reply: McpElicitationReply) => Promise<void>
  /** 两个转换器都不认的引擎表单(§4.1):按 Form.Field 原样渲染。 */
  forms?: ReadonlyArray<FormRequest>
  onFormReply?: (request: FormRequest, answer: Record<string, string | number | boolean | string[]>) => Promise<void>
  onFormCancel?: (request: FormRequest) => Promise<void> | void
  /** 请求来自子会话时的来源标注(子助手 + 子会话标题);本会话或 "global" 交回 undefined。 */
  sourceOf?: (sessionID: string) => string | undefined
  approvals?: ReadonlyArray<ApprovalRequest>
  onApprovalDecide?: (request: ApprovalRequest, decision: ApprovalDecision) => Promise<void> | void
  /** 审批卡的风险档(由调用方按既有风险规则给出)。 */
  riskOf?: (request: ApprovalRequest) => RiskLevel | undefined
  queued?: ReadonlyArray<QueuedItem>
  /** 正在处理的排队行:只禁这一行的菜单(#1994 design §4.6)。 */
  queuedPending?: ReadonlySet<string>
  /** 排队行动作没做成的原因(行 id → 一句话;键 `""` = 清空)。 */
  queuedErrors?: ReadonlyMap<string, string>
  /** 排队行「⋯」里的一项:立即发送 / 退回编辑 / 移除。 */
  onQueuedAction?: (id: string, action: QueuedAction) => void
  onQueuedClear?: () => void
  consent?: ConsentRequest
}

const ACTION_TITLE: Record<string, { title: string; icon: "terminal" | "pencil" | "file" | "globe" | "bot" | "shield" }> = {
  bash: { title: "运行这条命令?", icon: "terminal" },
  shell: { title: "运行这条命令?", icon: "terminal" },
  edit: { title: "修改这些文件?", icon: "pencil" },
  write: { title: "写入这个文件?", icon: "pencil" },
  read: { title: "读取这个文件?", icon: "file" },
  webfetch: { title: "访问这个网址?", icon: "globe" },
  task: { title: "交给子助手处理?", icon: "bot" },
}

export function approvalTitle(action: string) {
  return ACTION_TITLE[action] ?? { title: `允许「${action}」?`, icon: "shield" as const }
}

export function SessionDock(props: SessionDockProps) {
  // 排队栏的行按条目各映射一次:没变的条目留着原来那一行(展开着的菜单不随别的条目进出而收起)。
  const queuedInputs = mapArray(() => props.queued ?? [], (item) => ({ id: item.id, text: queuedLabel(item), delivery: item.delivery }))
  return (
    <div class="sd-dock" aria-label="待处理事项">
      <For each={props.subagents ?? []}>{(card) => <SubagentProgress card={card} />}</For>
      <For each={props.elicitations ?? []}>{(request) => <ElicitationCard request={request} source={props.sourceOf?.(request.sessionID)} onReply={props.onElicitationReply} />}</For>
      <For each={props.forms ?? []}>
        {(request) => <GenericFormCard request={request} source={props.sourceOf?.(request.sessionID)} onReply={props.onFormReply} onCancel={props.onFormCancel} />}
      </For>
      <For each={props.approvals ?? []}>
        {(request, index) => <ApprovalCard request={request} index={index()} total={props.approvals!.length} risk={props.riskOf?.(request)} source={props.sourceOf?.(request.sessionID)} onDecide={props.onApprovalDecide} />}
      </For>
      <QueuedInputsBar
        items={queuedInputs()}
        pending={props.queuedPending}
        errors={props.queuedErrors}
        onAction={(id, action) => props.onQueuedAction?.(id, action)}
        onClear={() => props.onQueuedClear?.()}
      />
      <Show when={props.consent}>
        {(consent) => (
          <ConsentDialog open title={consent().title} description={consent().description} items={consent().items} onAllow={consent().onAllow} onDeny={consent().onDeny} />
        )}
      </Show>
    </div>
  )
}

function SubagentProgress(props: { card: SubagentCard }) {
  return (
    <section class="sd-subagent" aria-label={`子助手:${props.card.title}`} data-status={props.card.status}>
      <CollapsibleGroup
        title={
          <span class="sd-subagent-h">
            <Icon name="bot" size={14} />
            <b>{props.card.agent}</b>
            <span class="ui-ellipsis">{props.card.title}</span>
          </span>
        }
        meta={<StatusIndicator status={props.card.status} variant="pill" />}
      >
        <Show when={props.card.steps && props.card.steps.length > 0} fallback={<span class="faint">还没有步骤</span>}>
          <StepProcessRow summary={<span>{props.card.steps!.length} 步</span>} steps={props.card.steps!} defaultOpen />
        </Show>
        <Show when={props.card.onOpen}>
          {(open) => (
            <Button size="xs" variant="ghost" icon="arrow-right" onClick={() => open()()}>
              打开子对话
            </Button>
          )}
        </Show>
      </CollapsibleGroup>
    </section>
  )
}

function ApprovalCard(props: { request: ApprovalRequest; index: number; total: number; risk?: RiskLevel; source?: string; onDecide?: SessionDockProps["onApprovalDecide"] }) {
  const [pending, setPending] = createSignal(false)
  const [error, setError] = createSignal<string>()
  const head = approvalTitle(props.request.action)
  const decide = async (decision: ApprovalDecision) => {
    if (!props.onDecide) return
    setPending(true)
    setError(undefined)
    try {
      await props.onDecide(props.request, decision)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setPending(false)
    }
  }
  return (
    <ApprovalDockCard
      title={head.title}
      icon={head.icon}
      risk={props.risk}
      pending={pending()}
      allowAlways={(props.request.save?.length ?? 0) > 0}
      provenance={props.source ? <span class="faint">{props.source}</span> : undefined}
      status={
        <Show when={props.total > 1}>
          <span class="faint num">
            {props.index + 1} / {props.total}
          </span>
        </Show>
      }
      onDecide={(decision) => void decide(decision)}
    >
      <div class="sd-resources">
        <For each={props.request.resources}>{(resource) => <code class="sd-cmd">{resource}</code>}</For>
      </div>
      <Show when={error()}>
        {(text) => (
          <InlineNotice tone="error">
            <span>{text()}</span>
          </InlineNotice>
        )}
      </Show>
    </ApprovalDockCard>
  )
}

function ElicitationCard(props: { request: McpElicitationRequest; source?: string; onReply?: SessionDockProps["onElicitationReply"] }) {
  const reply = (value: McpElicitationReply) => props.onReply?.(props.request, value) ?? Promise.resolve()
  const external = externalFields(props.request.fields)
  const formFields = props.request.fields.filter((field) => field.type !== "external")
  // U08:只有「在浏览器完成」时,「完成 / 拒绝」点下去在原位转圈,没交回去就说出来(按钮不消失,可再点)。
  const [busy, setBusy] = createSignal<"accept" | "decline">()
  const [failed, setFailed] = createSignal(false)
  const settle = async (value: McpElicitationReply) => {
    if (busy()) return
    setBusy(value.action === "decline" ? "decline" : "accept")
    setFailed(false)
    try {
      await reply(value)
    } catch {
      setFailed(true)
    } finally {
      setBusy(undefined)
    }
  }
  return (
    <ApvCard title={props.request.title} server={props.source ? `${props.request.server} · ${props.source}` : props.request.server}>
      <Show when={props.request.message}>
        <p class="sd-lead">{props.request.message}</p>
      </Show>
      <For each={external}>
        {(field) => (
          <InlineNotice
            tone="info"
            title={field.title ?? "需要在浏览器中完成"}
            actions={
              <Button size="sm" variant="secondary" icon="external" onClick={() => window.api.openLink(field.url)}>
                打开
              </Button>
            }
          >
            <span>{field.description ?? field.url}</span>
          </InlineNotice>
        )}
      </For>
      <Show
        when={formFields.length > 0}
        fallback={
          <>
            <Show when={failed()}>
              <InlineNotice tone="error">
                <span>没能交回去，请再试一次。</span>
              </InlineNotice>
            </Show>
            <div class="ui-approval-f">
              <Button variant="ghost" size="sm" loading={busy() === "decline"} disabled={busy() !== undefined} onClick={() => void settle({ action: "decline" })}>
                拒绝
              </Button>
              <Button variant="primary" size="sm" loading={busy() === "accept"} disabled={busy() !== undefined} onClick={() => void settle(acceptReply({}, props.request.fields))}>
                完成
              </Button>
            </div>
          </>
        }
      >
        <SchemaForm
          schema={elicitationSchema(props.request.fields)}
          submitLabel="提交"
          cancelLabel="拒绝"
          footerNote={<span>由「{props.request.server}」发起</span>}
          onSubmit={(values) => reply(acceptReply(values, props.request.fields))}
          onCancel={() => void reply({ action: "decline" })}
        />
      </Show>
    </ApvCard>
  )
}

/** 通用表单卡:不经 SchemaForm(它不认 `when`),由 FormFieldsForm 按引擎语义重算可见字段;回复失败表单留着并说出原因。 */
function GenericFormCard(props: {
  request: FormRequest
  source?: string
  onReply?: SessionDockProps["onFormReply"]
  onCancel?: SessionDockProps["onFormCancel"]
}) {
  return (
    <ApprovalDockCard title={props.request.form.title} icon="list-tree" provenance={props.source ? <span class="faint">{props.source}</span> : undefined} footer={<></>}>
      <FormFieldsForm
        fields={props.request.form.fields}
        onSubmit={(answer) => props.onReply?.(props.request, answer) ?? Promise.resolve()}
        onCancel={() => void props.onCancel?.(props.request)}
      />
    </ApprovalDockCard>
  )
}

/** 连接器提问外框:与审批卡同一套停靠样式,页脚由表单自带。 */
function ApvCard(props: { title: string; server: string; children: JSX.Element }) {
  return (
    <ApprovalDockCard title={props.title} icon="plug" provenance={<span class="faint">{props.server}</span>} footer={<></>}>
      {props.children}
    </ApprovalDockCard>
  )
}
