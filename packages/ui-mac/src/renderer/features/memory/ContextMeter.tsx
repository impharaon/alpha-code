// 输入框右下角的上下文圆环(样张 #settings-memory-storage 上半):圆环是已用 / 模型窗口;点开是百分比、「已用 X 万 / 共 Y 万」、
// 按规则与记忆 / 技能 / 对话 / 文件与工具结果分段的占用条,本次带入了哪些规则、技能、连接器与记忆(量得出的写多少),以及「压缩对话」。
// 数据来自 services/session-inspector(main 读引擎会话,token 按正文粗估)。没有会话或引擎没起时不渲染。
import "./memory.css"
import { For, Show, createResource, createSignal } from "solid-js"
import { Button, Icon, Popover, QuotaMeter, StackedMeter, toast, type IconName } from "../../design-system"
import { sessionInspectorService, type ContextSource, type SessionRef } from "../../services/session-inspector"
import { formatTokens } from "./memory-format"

const KIND: Record<ContextSource["kind"], { label: string; icon: IconName }> = {
  instruction: { label: "规则", icon: "file-text" },
  skill: { label: "技能", icon: "book" },
  mcp: { label: "连接器", icon: "plug" },
  memory: { label: "长期记忆", icon: "notebook" },
}

/** `refreshKey` 变了就重读(输入框传回合运行态:回合结束时用量已变)。`onCompact` 给了才有「压缩对话」。 */
export function ContextMeter(props: { session: SessionRef | undefined; refreshKey?: unknown; onCompact?: () => Promise<unknown> }) {
  const [open, setOpen] = createSignal(false)
  const [compacting, setCompacting] = createSignal(false)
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
  const percent = (used: number, window: number | null) => (window ? Math.round((used / window) * 100) : 0)
  const compact = async (run: () => Promise<unknown>) => {
    setCompacting(true)
    try {
      await run()
      setOpen(false)
      toast.success("正在压缩对话")
    } catch {
      toast.error("没能压缩对话,可以再试一次")
    } finally {
      setCompacting(false)
      void refetch()
    }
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
          label={`上下文 ${percent(value().usedTokens, value().windowTokens)}%`}
          triggerClass="ui-btn ui-btn--ghost ui-btn--sm cp-context__trigger"
          placement="top-end"
          trigger={
            <QuotaMeter label="上下文用量" variant="ring" size={18} used={value().usedTokens} total={value().windowTokens ?? Math.max(value().usedTokens, 1)} />
          }
        >
          <div class="cp-context">
            <div class="cp-context__head">
              <b>上下文</b>
              <span class="grow" />
              <Show when={value().windowTokens}>
                <b class="cp-num" data-context-percent>
                  {percent(value().usedTokens, value().windowTokens)}%
                </b>
              </Show>
              <span class="cp-num cp-dim" data-context-amount>
                {value().windowTokens ? `已用 ${formatTokens(value().usedTokens)} / 共 ${formatTokens(value().windowTokens!)}` : `已用 ${formatTokens(value().usedTokens)}`}
              </span>
            </div>
            <StackedMeter
              label="上下文占用"
              total={value().windowTokens ?? value().usedTokens}
              segments={[
                { label: "规则与记忆", value: value().groups.rules },
                { label: "技能", value: value().groups.skills },
                { label: "对话", value: value().groups.conversation },
                { label: "文件与工具结果", value: value().groups.files },
              ]}
              format={formatTokens}
              remaining={value().windowTokens ? "剩余" : undefined}
            />
            <Show when={value().sources.length > 0}>
              <div class="cp-context__section">本次带入</div>
              <ul class="cp-context__list">
                <For each={value().sources}>
                  {(source) => (
                    <li class="cp-context__row" data-kind={source.kind}>
                      <Icon name={KIND[source.kind].icon} size={14} />
                      <span class="cp-context__label">{source.label}</span>
                      <span class="cp-dim">{KIND[source.kind].label}</span>
                      <Show when={source.tokens !== undefined}>
                        <span class="cp-num cp-dim">{formatTokens(source.tokens!)}</span>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={props.onCompact}>
              {(run) => (
                <div class="cp-context__actions">
                  <Button variant="secondary" size="sm" loading={compacting()} disabled={value().groups.conversation + value().groups.files === 0} onClick={() => void compact(run())}>
                    压缩对话
                  </Button>
                </div>
              )}
            </Show>
          </div>
        </Popover>
      )}
    </Show>
  )
}
