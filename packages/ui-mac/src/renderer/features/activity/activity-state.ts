// 活动胶囊的状态:先取在途快照,再按版本号接增量。快照返回之前到达的增量先暂存,快照落下后只重放比它新的那些,
// 晚到的旧增量一律丢弃(不会把已移除的条目复活)。
import { createSignal, onCleanup } from "solid-js"
import { activityService, type ActivityDelta, type ActivityItem } from "../../services/activity"

const TERMINAL = new Set(["success", "error", "cancelled"])

export function isFinished(item: ActivityItem) {
  return TERMINAL.has(item.status)
}

/** 合并一个增量;版本号不比当前新则原样返回。 */
export function applyActivityDelta(state: { revision: number; items: ActivityItem[] }, delta: ActivityDelta) {
  if (delta.revision <= state.revision) return state
  const removed = new Set([...delta.removed, ...delta.upserts.map((item) => item.id)])
  return { revision: delta.revision, items: [...state.items.filter((item) => !removed.has(item.id)), ...delta.upserts] }
}

export function createActivityState() {
  const [state, setState] = createSignal<{ revision: number; items: ActivityItem[] }>({ revision: -1, items: [] })
  let early: ActivityDelta[] | undefined = []
  const stop = activityService.onUpdate((delta) => {
    if (early) early.push(delta)
    else setState((current) => applyActivityDelta(current, delta))
  })
  onCleanup(stop)
  void activityService.snapshot().then((snapshot) => {
    let next = snapshot
    for (const delta of early ?? []) next = applyActivityDelta(next, delta)
    early = undefined
    setState(next)
  })
  return {
    items: () => state().items,
    active: () => state().items.filter((item) => !isFinished(item)).sort((a, b) => a.startedAt - b.startedAt),
    finished: () => state().items.filter(isFinished).sort((a, b) => b.updatedAt - a.updatedAt),
  }
}
