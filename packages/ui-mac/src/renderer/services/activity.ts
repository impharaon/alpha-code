// design §4.6 ActivityService:跨会话后台活动(云任务、产物下载、运行环境下载、MCP 后台任务)。数据在 main,这里只转发。
import type { ActivityCancelResult, ActivityDelta, ActivitySnapshot } from "../../shared/domain-services"

export type { ActivityCancelResult, ActivityDelta, ActivityItem, ActivityKind, ActivitySnapshot } from "../../shared/domain-services"

export type ActivityService = {
  snapshot(): Promise<ActivitySnapshot>
  onUpdate(cb: (delta: ActivityDelta) => void): () => void
  cancel(id: string): Promise<ActivityCancelResult>
}

export const activityService: ActivityService = {
  snapshot: () => window.api.activity.snapshot(),
  onUpdate: (cb) => window.api.activity.onUpdate(cb),
  cancel: (id) => window.api.activity.cancel(id),
}
