// 会话「⋯」里的会话信息(spec AC-14):消息数、轮次、工具调用、输入 / 输出用量,以及导出 Markdown / JSON。界面上不写「token」(#2000)。
// 导出由 main 弹系统保存框,只在用户点击时执行。
import "./memory.css"
import { Show, createResource, createSignal } from "solid-js"
import { Button, Icon, KeyValueList, Popover, toast } from "../../design-system"
import { sessionInspectorService, type SessionRef, type SessionStatsResult } from "../../services/session-inspector"
import { formatTokens } from "./memory-format"

const okStats = (value: SessionStatsResult) => (value.ok ? value : undefined)

export function SessionInfo(props: { session: SessionRef; triggerLabel?: string }) {
  const [open, setOpen] = createSignal(false)
  const [stats, { refetch }] = createResource(open, () => sessionInspectorService.stats(props.session))
  const [exporting, setExporting] = createSignal<"markdown" | "json">()
  const exportAs = async (format: "markdown" | "json") => {
    setExporting(format)
    const result = await sessionInspectorService.exportSession({ ...props.session, format })
    setExporting(undefined)
    if (result.ok) toast.success("已导出", result.savedTo)
    else if (result.code !== "cancelled") toast.error("没能导出", result.message)
  }
  const date = (at: number) => new Date(at).toLocaleString("zh-CN", { hour12: false })
  return (
    <Popover
      open={open()}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) void refetch()
      }}
      label={props.triggerLabel ?? "会话信息"}
      triggerClass="ui-iconbtn sm"
      placement="bottom-end"
      title="会话信息"
      trigger={<Icon name="more" size={14} />}
    >
      <div class="cp-session-info">
        <Show when={stats()} fallback={<div class="cp-dim">正在读取…</div>}>
          {(value) => (
            <Show when={okStats(value())} fallback={<div class="cp-dim">找不到这个会话</div>}>
              {(v) => (
                <KeyValueList
                  items={[
                    { label: "消息", value: <span class="cp-num">{v().messages}</span> },
                    { label: "你的提问", value: <span class="cp-num">{v().userTurns}</span> },
                    { label: "工具调用", value: <span class="cp-num">{v().toolCalls}</span> },
                    { label: "输入用量", value: <span class="cp-num">{formatTokens(v().tokens.input)}</span> },
                    { label: "输出用量", value: <span class="cp-num">{formatTokens(v().tokens.output)}</span> },
                    { label: "缓存命中", value: <span class="cp-num">{formatTokens(v().tokens.cacheRead)}</span> },
                    { label: "开始", value: <span class="cp-num">{date(v().startedAt)}</span> },
                    { label: "最近更新", value: <span class="cp-num">{date(v().updatedAt)}</span> },
                  ]}
                />
              )}
            </Show>
          )}
        </Show>
        <div class="cp-session-info__actions">
          <Button variant="secondary" size="sm" icon="download" loading={exporting() === "markdown"} onClick={() => void exportAs("markdown")}>
            导出 Markdown
          </Button>
          <Button variant="ghost" size="sm" loading={exporting() === "json"} onClick={() => void exportAs("json")}>
            导出 JSON
          </Button>
        </div>
      </div>
    </Popover>
  )
}
