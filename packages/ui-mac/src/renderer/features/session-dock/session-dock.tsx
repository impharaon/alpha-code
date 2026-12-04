// 输入框上方的停靠区(spec 体验约定 9、BR-09、AC-14;design §6「统一阻塞审批卡」被否决)。
//
// 自上而下:子助手进度卡 → 连接器提问卡(SchemaForm,含多选)→ 普通待批准操作卡 → 排队的后续输入。
// 普通审批停靠在这里,不拦住阅读;只有确实需要明确同意的事项(由调用方给出 `consent`)才用阻断式对话框。
// 判断与提交都交给既有权威(审批账本、引擎收件箱、MCP 回复通道),这里只呈现与转发用户的选择。
import { createSignal, For, Show, type JSX } from "solid-js"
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
  type RiskLevel,
  type Status,
} from "../../design-system"
import type { ApprovalRequest, McpElicitationReply, McpElicitationRequest } from "../../../shared/engine-types"
import { acceptReply, elicitationSchema, externalFields } from "./elicitation"
import type { QueuedItem } from "./inbox-queue"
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
  approvals?: ReadonlyArray<ApprovalRequest>
  onApprovalDecide?: (request: ApprovalRequest, decision: ApprovalDecision) => Promise<void> | void
  /** 审批卡的风险档(由调用方按既有风险规则给出)。 */
  riskOf?: (request: ApprovalRequest) => RiskLevel | undefined
  queued?: ReadonlyArray<QueuedItem>
  onQueuedInsertNow?: (id: string) => void
  onQueuedEdit?: (id: string) => void
  onQueuedRemove?: (id: string) => void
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
  return (
    <div class="sd-dock" aria-label="待处理事项">
      <For each={props.subagents ?? []}>{(card) => <SubagentProgress card={card} />}</For>
      <For each={props.elicitations ?? []}>{(request) => <ElicitationCard request={request} onReply={props.onElicitationReply} />}</For>
      <For each={props.approvals ?? []}>
        {(request, index) => <ApprovalCard request={request} index={index()} total={props.approvals!.length} risk={props.riskOf?.(request)} onDecide={props.onApprovalDecide} />}
      </For>
      <QueuedInputsBar
        items={props.queued ?? []}
        onInsertNow={(id) => props.onQueuedInsertNow?.(id)}
        onEdit={(id) => props.onQueuedEdit?.(id)}
        onRemove={(id) => props.onQueuedRemove?.(id)}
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

function ApprovalCard(props: { request: ApprovalRequest; index: number; total: number; risk?: RiskLevel; onDecide?: SessionDockProps["onApprovalDecide"] }) {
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
      allowSession={(props.request.save?.length ?? 0) > 0}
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

function ElicitationCard(props: { request: McpElicitationRequest; onReply?: SessionDockProps["onElicitationReply"] }) {
  const reply = (value: McpElicitationReply) => props.onReply?.(props.request, value) ?? Promise.resolve()
  const external = externalFields(props.request.fields)
  const formFields = props.request.fields.filter((field) => field.type !== "external")
  return (
    <ApvCard title={props.request.title} server={props.request.server}>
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
          <div class="ui-approval-f">
            <Button variant="ghost" size="sm" onClick={() => void reply({ action: "decline" })}>
              拒绝
            </Button>
            <Button variant="primary" size="sm" onClick={() => void reply({ action: "accept", content: {} })}>
              完成
            </Button>
          </div>
        }
      >
        <SchemaForm
          schema={elicitationSchema(props.request.fields)}
          submitLabel="提交"
          cancelLabel="拒绝"
          footerNote={<span>由「{props.request.server}」发起</span>}
          onSubmit={(values) => reply(acceptReply(values))}
          onCancel={() => void reply({ action: "decline" })}
        />
      </Show>
    </ApvCard>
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
