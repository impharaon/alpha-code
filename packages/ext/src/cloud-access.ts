// cloud-access — 本机登录态与云工具是否可用(`codepuppy_access` 的答案)。
//
// #1897(ADR-055,D-12):唯一判据是 main 推来的云能力就绪态(CloudAccessState:ready | recovering | logged-out),
// 只看凭据与续期,不看平台 / 自带密钥模式;不再读启动文档里云 MCP 定义的 Authorization 引用。桥取不到(CLI / 测试宿主)
// 或 main 还没推过 ⇒ 按未登录答,不猜。
import type { CloudAccessStateV1 } from "../../ui-mac/src/shared/cloud-native-bridge"
import { CLOUD_ACCESS_LOGIN_HINT } from "./context-injection"
import type { HubBridge } from "./hub-bridge"

export function cloudAccessState(bridge: Pick<HubBridge, "cloudAccess">): { state: CloudAccessStateV1; loginHint: string } {
  return { state: bridge.cloudAccess()?.state ?? "logged-out", loginHint: CLOUD_ACCESS_LOGIN_HINT }
}
