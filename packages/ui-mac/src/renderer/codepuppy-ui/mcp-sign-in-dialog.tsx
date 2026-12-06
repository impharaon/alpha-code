// McpSignInDialog —— I-01:连接器(MCP)登录进行中时的对话框。交互照上游 packages/app 的 DialogMcpSignIn:等浏览器回来、
// 可以再开一次浏览器、浏览器连不到这台电脑时把地址栏里的地址粘贴回来、取消(关掉对话框也是取消)。到期由引擎判,
// 「去授权」长调用随之以失败返回,对话框跟着消失。数据与动作都从 props 进来(壳把引擎适配器的登记处传下来)。

import { createSignal, onCleanup, Show } from "solid-js"
import type { McpSignIn, McpSignIns } from "../../shared/engine-types"
import { t } from "../i18n"
import { useServer } from "../stores/engine-server"
import { Button } from "./Button"
import { Dialog } from "./Dialog"
import { Input } from "./Input"

/**
 * 窗口里的登录对话框挂在用户在浏览的服务器(primaryKey)的登录登记上:连接器授权都从那台发起(定制中心、后台问题守望),
 * 看着后台自动化会话(活动服务器是自动化引擎)时照样弹得出来(DESIGN-v033-plugins-preview-office §4.9)。
 */
export function McpSignInHost(props: { openLink: (url: string) => void }) {
  const server = useServer()
  return (
    <Show when={server.sync(server.primaryKey)} keyed>
      {(primary) => <McpSignInDialog signIns={primary.mcp.signIns} openLink={props.openLink} />}
    </Show>
  )
}

export function McpSignInDialog(props: { signIns: McpSignIns; openLink: (url: string) => void }) {
  const [current, setCurrent] = createSignal<McpSignIn | undefined>(props.signIns.list()[0])
  onCleanup(props.signIns.subscribe(() => setCurrent(props.signIns.list()[0])))
  return (
    <Show when={current()} keyed>
      {(signIn) => <SignInCard signIn={signIn} signIns={props.signIns} openLink={props.openLink} />}
    </Show>
  )
}

function SignInCard(props: { signIn: McpSignIn; signIns: McpSignIns; openLink: (url: string) => void }) {
  const [pasted, setPasted] = createSignal("")
  const [sending, setSending] = createSignal(false)
  const [error, setError] = createSignal<string>()
  const at = new Date(props.signIn.expires)
  const expires = `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`
  const cancel = () => props.signIns.cancel(props.signIn.id)
  const submit = () => {
    const url = pasted().trim()
    if (!url) return setError(t("codepuppy.mcpSignIn.pasteRequired"))
    setSending(true)
    setError(undefined)
    props.signIns.complete(props.signIn.id, url).then(
      () => setSending(false),
      (failure: unknown) => {
        setSending(false)
        setError(failure instanceof Error ? failure.message : String(failure))
      },
    )
  }
  return (
    <Dialog
      open
      onClose={cancel}
      title={t("codepuppy.mcpSignIn.title", { name: props.signIn.name })}
      description={t("codepuppy.mcpSignIn.waiting", { time: expires })}
      size="sm"
      busy={sending()}
      footer={
        <>
          <Button type="button" onClick={() => props.openLink(props.signIn.url)}>
            {t("codepuppy.mcpSignIn.openBrowser")}
          </Button>
          <Button type="button" variant="ghost" onClick={cancel}>
            {t("codepuppy.mcpSignIn.cancel")}
          </Button>
        </>
      }
    >
      <Show when={props.signIn.paste}>
        <form
          onSubmit={(event) => {
            event.preventDefault()
            submit()
          }}
        >
          <label>
            {t("codepuppy.mcpSignIn.pasteLabel")}
            <Input
              block
              type="text"
              name="redirect"
              autocomplete="off"
              spellcheck={false}
              value={pasted()}
              disabled={sending()}
              aria-invalid={error() !== undefined}
              onInput={(event) => setPasted(event.currentTarget.value)}
            />
          </label>
          <Show when={error()}>{(message) => <p role="alert">{message()}</p>}</Show>
          <Button type="submit" variant="primary" loading={sending()}>
            {t("codepuppy.mcpSignIn.continue")}
          </Button>
        </form>
      </Show>
    </Dialog>
  )
}
