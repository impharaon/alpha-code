// 输入框右下角的上下文圆环(样张 #settings-memory-storage 上半):圆环是已用 / 模型窗口,点开看本次带入了哪些规则、技能、
// 记忆及大小。数据来自 services/session-inspector(main 读引擎会话)。没有会话或引擎没起时不渲染。
import "./memory.css"
import { For, Show, createResource, createSignal } from "solid-js"
import { Popover, QuotaMeter } from "../../design-system"
import { sessionInspectorService, type ContextSource, type SessionRef } from "../../services/session-inspector"
import { formatSize, formatTokens } from "./memory-format"

const KIND_LABEL: Record<ContextSource["kind"], string> = { instruction: "规则", skill: "技能", mcp: "连接器", memory: "长期记忆" }

/** `refreshKey` 变了就重读(输入框传回合运行态:回合结束时用量已变)。 */
export function ContextMeter(props: { session: SessionRef | undefined; refreshKey?: unknown }) {
  const [open, setOpen] = createSignal(false)
  // 打开时也重新读一次:回合之间的用量会变。
  const [breakdown, { refetch }] = createResource(
    () => {
      const session = props.session
      return session ? { ...session, key: props.refreshKey } : undefined
    },
    ({ directory, sessionID }) => sessionInspectorService.contextBreakdown({ directory, sessionID }),
  )
  const ready = () => {
    const value = breakdown()
    return value?.ok ? value : undefined
  }
  return (
    <Show when={ready()}>
      {(value) => (
        <Popover
          open={open()}
          onOpenChange={(next) => {
            setOpen(next)
            if (next) void refetch()
          }}
          label={`上下文 ${value().windowTokens ? Math.round((value().usedTokens / value().windowTokens!) * 100) : 0}%`}
          triggerClass="ui-btn ui-btn--ghost ui-btn--sm cp-context__trigger"
          placement="top-end"
          title="上下文"
          trigger={
            <QuotaMeter label="上下文用量" variant="ring" size={18} used={value().usedTokens} total={value().windowTokens ?? Math.max(value().usedTokens, 1)} />
          }
        >
          <div class="cp-context">
            <div class="cp-context__head cp-num">
              {value().windowTokens ? `${formatTokens(value().usedTokens)} / ${formatTokens(value().windowTokens!)}` : `已用 ${formatTokens(value().usedTokens)}`}
            </div>
            <Show when={value().sources.length > 0} fallback={<div class="cp-dim">这次没有带入额外的规则、技能或记忆</div>}>
              <div class="cp-context__section">本次带入</div>
              <ul class="cp-context__list">
                <For each={value().sources}>
                  {(source) => (
                    <li class="cp-context__row" data-kind={source.kind}>
                      <span class="cp-context__label">{source.label}</span>
                      <span class="cp-dim">{KIND_LABEL[source.kind]}</span>
                      <span class="cp-num cp-dim">{formatSize(source.bytes)}</span>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </div>
        </Popover>
      )}
    </Show>
  )
}
