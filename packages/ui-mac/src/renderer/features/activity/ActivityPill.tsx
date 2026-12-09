// 顶栏 · 后台活动胶囊(spec BR-06 / AC-10,样张 #topbar-activity)。有后台工作时出现;没有任何条目时不渲染、不占位。
// 点开看每一项的状态、进度与取消入口,完成后收进「最近完成」;有来源对话的条目可以回到那段对话。
import "./activity.css"
import { For, Show, createSignal } from "solid-js"
import { Badge, BrandIcon, Icon, IconButton, Popover, QuotaMeter, StatusIndicator, toast } from "../../design-system"
import { activityService, type ActivityItem } from "../../services/activity"
import { createActivityState } from "./activity-state"
import { KIND_ICON, KIND_LABEL, brandOf, elapsedText, originText, progressRatio, progressText, remainingText } from "./format"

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
    if (!result.ok) toast.error(result.code === "not-cancellable" ? "这一项已经不能取消" : result.code === "not-found" ? "这一项已经结束" : "没能取消，请稍后再试")
  }
  const openOrigin = (origin: ActivityOrigin) => {
    setOpen(false)
    props.onOpenOrigin?.(origin)
  }

  // 一行(#topbar-activity `.ui-act-row`):行首是种类图标(对得上品牌的用品牌标记,如下载的 Word / PDF 文件),
  // 标题后云端任务带「云端」;说明里是来源项目、进度与还要多久、已用时;不在进行中的(等待、需要处理、失败、完成)在说明最前面写出状态。
  const Row = (row: { item: ActivityItem; finished?: boolean }) => (
    <li class="ui-act-row cp-activity__row" data-activity-id={row.item.id} data-status={row.item.status}>
      <Show
        when={brandOf(row.item)}
        fallback={
          <span class="ui-logo sm quiet">
            <Icon name={KIND_ICON[row.item.kind]} size={14} label={KIND_LABEL[row.item.kind]} />
          </span>
        }
      >
        {(brand) => (
          <span class="ui-logo sm">
            <BrandIcon name={brand()} size={16} label={KIND_LABEL[row.item.kind]} />
          </span>
        )}
      </Show>
      <div class="cp-activity__body">
        <div class="t cp-activity__title">
          <span class="ellipsis">{row.item.title}</span>
          <Show when={row.item.kind === "cloud-run"}>
            <Badge tone="outline">云端</Badge>
          </Show>
        </div>
        <div class="m cp-activity__meta">
          <Show when={row.item.status !== "running"}>
            <StatusIndicator status={row.item.status} />
          </Show>
          <span class="cp-activity__num">
            {[
              row.finished ? undefined : row.item.detail,
              originText(row.item),
              progressText(row.item),
              row.finished ? undefined : remainingText(row.item, now()),
              row.finished ? undefined : `已用 ${elapsedText(row.item.startedAt, now())}`,
              row.item.error,
            ]
              .filter(Boolean)
              .join(" · ")}
          </span>
        </div>
        <Show when={!row.finished && progressRatio(row.item) !== undefined}>
          <div class="ui-meter-bar cp-activity__bar" role="progressbar" aria-label={`${row.item.title} 进度`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(progressRatio(row.item)! * 100)}>
            <i style={{ width: `${Math.round(progressRatio(row.item)! * 100)}%` }} />
          </div>
        </Show>
      </div>
      <div class="acts cp-activity__actions">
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
        // #topbar-activity:胶囊 = 整体进度环 +「N 项进行中」;都做完了只剩「最近完成」。
        triggerClass={["ui-activity cp-activity__trigger", open() ? "is-open" : ""].filter(Boolean).join(" ")}
        placement="bottom-end"
        trigger={
          <>
            <Show when={overall().total > 0} fallback={<Icon name={activity.active().length > 0 ? "loader" : "circle-check"} size={14} />}>
              <QuotaMeter label="后台活动整体进度" variant="ring" size={14} used={overall().used} total={overall().total} warnAt={2} critAt={2} />
            </Show>
            <Show when={activity.active().length > 0} fallback={<span>最近完成</span>}>
              <span class="num">{`${activity.active().length} 项进行中`}</span>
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
