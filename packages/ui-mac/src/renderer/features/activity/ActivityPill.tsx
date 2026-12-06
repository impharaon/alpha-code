// 顶栏 · 后台活动胶囊(spec BR-06 / AC-10,样张 #topbar-activity)。有后台工作时出现;没有任何条目时不渲染、不占位。
// 点开看每一项的状态、进度与取消入口,完成后收进「最近完成」;有来源对话的条目可以回到那段对话。
import "./activity.css"
import { For, Show, createSignal } from "solid-js"
import { Badge, Icon, IconButton, Popover, QuotaMeter, StatusIndicator, toast } from "../../design-system"
import { activityService, type ActivityItem } from "../../services/activity"
import { createActivityState } from "./activity-state"
import { KIND_LABEL, elapsedText, originText, progressRatio, progressText } from "./format"

export type ActivityOrigin = NonNullable<ActivityItem["origin"]>

export function ActivityPill(props: { onOpenOrigin?: (origin: ActivityOrigin) => void; now?: () => number }) {
  const activity = createActivityState()
  const [open, setOpen] = createSignal(false)
  const [cancelling, setCancelling] = createSignal<string | undefined>()
  const now = () => (props.now ?? Date.now)()
  const overall = () => {
    const measured = activity.active().flatMap((item) => (item.progress?.total ? [item.progress] : []))
    const total = measured.reduce((sum, progress) => sum + (progress.total ?? 0), 0)
    return { used: measured.reduce((sum, progress) => sum + progress.done, 0), total }
  }
  const cancel = async (item: ActivityItem) => {
    setCancelling(item.id)
    const result = await activityService.cancel(item.id)
    setCancelling(undefined)
    if (!result.ok) toast.error(result.code === "not-cancellable" ? "这一项已经不能取消" : result.code === "not-found" ? "这一项已经结束" : `没能取消:${result.message ?? "请稍后再试"}`)
  }
  const openOrigin = (origin: ActivityOrigin) => {
    setOpen(false)
    props.onOpenOrigin?.(origin)
  }

  const Row = (row: { item: ActivityItem; finished?: boolean }) => (
    <li class="cp-activity__row" data-activity-id={row.item.id} data-status={row.item.status}>
      <StatusIndicator status={row.item.status} variant="only" />
      <div class="cp-activity__body">
        <div class="cp-activity__title">{row.item.title}</div>
        <div class="cp-activity__meta">
          <span>{KIND_LABEL[row.item.kind]}</span>
          <Show when={originText(row.item)}>{(text) => <span>{text()}</span>}</Show>
          <Show when={progressText(row.item)}>{(text) => <span class="cp-activity__num">{text()}</span>}</Show>
          <Show when={!row.finished}>
            <span class="cp-activity__num">已用 {elapsedText(row.item.startedAt, now())}</span>
          </Show>
          <Show when={row.item.error}>{(error) => <span class="cp-activity__error">{error()}</span>}</Show>
        </div>
        <Show when={!row.finished && progressRatio(row.item) !== undefined}>
          <QuotaMeter label={`${row.item.title} 进度`} used={row.item.progress!.done} total={row.item.progress!.total!} warnAt={2} critAt={2} />
        </Show>
      </div>
      <div class="cp-activity__actions">
        <Show when={row.item.origin?.sessionID && props.onOpenOrigin}>
          <IconButton icon="arrow-up-right" size="sm" label="回到对话" onClick={() => openOrigin(row.item.origin!)} />
        </Show>
        <Show when={row.item.cancellable}>
          <IconButton icon="x" size="sm" label={`取消 ${row.item.title}`} disabled={cancelling() === row.item.id} onClick={() => void cancel(row.item)} />
        </Show>
      </div>
    </li>
  )

  return (
    <Show when={activity.items().length > 0}>
      <Popover
        open={open()}
        onOpenChange={setOpen}
        label={`后台活动:${activity.active().length} 项进行中`}
        triggerClass="ui-btn ui-btn--ghost ui-btn--sm cp-activity__trigger"
        placement="bottom-end"
        trigger={
          <>
            <Show when={overall().total > 0} fallback={<Icon name={activity.active().length > 0 ? "loader" : "circle-check"} size={14} />}>
              <QuotaMeter label="后台活动整体进度" variant="ring" size={16} used={overall().used} total={overall().total} warnAt={2} critAt={2} />
            </Show>
            <Show when={activity.active().length > 0} fallback={<span>最近完成</span>}>
              <span>后台活动</span>
              <Badge count tone="neutral">{String(activity.active().length)}</Badge>
            </Show>
          </>
        }
        title="后台活动"
      >
        <div class="cp-activity">
          <Show when={activity.active().length > 0}>
            <ul class="cp-activity__list" aria-label="进行中">
              <For each={activity.active()}>{(item) => <Row item={item} />}</For>
            </ul>
          </Show>
          <Show when={activity.finished().length > 0}>
            <div class="cp-activity__section">最近完成</div>
            <ul class="cp-activity__list" aria-label="最近完成">
              <For each={activity.finished()}>{(item) => <Row item={item} finished />}</For>
            </ul>
          </Show>
        </div>
      </Popover>
    </Show>
  )
}
