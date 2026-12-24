// 设置「自动批准权限」(`permissions.autoApprove`,#668)的判定。
//
// 开关默认关:关时每个审批请求都由用户在审批卡上决定。开时,普通会话审批由审批面直接以「允许一次」回复,
// 不弹卡;下面三类始终弹卡由用户决定,开关不改它们:
//  · 工作区外的目录访问(`external_directory` / `metadata.directoryAccess`):写目录要先经 main 的围栏授权
//    (`approveDirectoryWrite`,ADR-051),只能从卡上走;
//  · 定制中心安装(`metadata.policy.install`、`codepuppy_hub_*`):装上的是会在本机运行的代码;
//  · 回复失败的那一条(陈旧 / 已了结):回到卡上,让用户看到原因。
import { directoryAccessMetadata } from "../../../../ext/host/shared/directory-write-approval"
import type { ApprovalRequest } from "../../shared/engine-types"

export function autoApprovable(request: ApprovalRequest): boolean {
  if (request.action === "external_directory" || directoryAccessMetadata(request.metadata)) return false
  if (request.action.startsWith("codepuppy_hub_")) return false
  const policy = request.metadata?.policy
  if (policy && typeof policy === "object" && "install" in policy) return false
  return true
}
