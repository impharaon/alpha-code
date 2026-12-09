// 窗口里唯一的连接器登录窗口(#2000 20c):对话、问题入口、连接器启动发起的登录与定制中心用同一个登录窗口
// (PackageOAuthDialog,样张 #hub-stage-oauth 的等待 / 失败两态)。打开就开始登录;没成时窗口留着,说出原因并给「重试」;
// 用户关掉或登录成功,发起方才拿到结果。

import { createSignal, onCleanup, Show } from "solid-js"
import type { McpSignIns, McpStatus } from "../../shared/engine-types"
import { PackageOAuthDialog } from "../extensions/package-account-dialog"
import { MCP_SIGN_IN_CANCELLED } from "../services/engine-mcp-signin"
import { useServer } from "../stores/engine-server"

/**
 * 挂在用户在浏览的服务器(primaryKey)的登录登记上:连接器登录都从那台发起,
 * 看着后台自动化会话(活动服务器是自动化引擎)时照样弹得出来(DESIGN-v033-plugins-preview-office §4.9)。
 */
export function McpSignInHost() {
  const server = useServer()
  return (
    <Show when={server.sync(server.primaryKey)} keyed>
      {(primary) => <McpSignInWindow signIns={primary.mcp.signIns} />}
    </Show>
  )
}

function McpSignInWindow(props: { signIns: McpSignIns }) {
  const [current, setCurrent] = createSignal(props.signIns.list()[0])
  onCleanup(props.signIns.subscribe(() => setCurrent(props.signIns.list()[0])))
  return (
    <Show when={current()} keyed>
      {(request) => {
        let outcome: McpStatus = MCP_SIGN_IN_CANCELLED
        return (
          <PackageOAuthDialog
            open
            label={request.name}
            serviceName={request.name}
            startOnOpen
            authorize={(_name, hooks) => request.attempt(hooks)}
            onOutcome={(status) => void (outcome = status)}
            onClose={() => request.settle(outcome)}
          />
        )
      }}
    </Show>
  )
}
