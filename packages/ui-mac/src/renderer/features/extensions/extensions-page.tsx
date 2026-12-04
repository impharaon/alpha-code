// 定制中心的主区:把既有定制中心挂在外壳工作面里(浏览、安装、授权、启停、卸载、导入等能力原样保留)。
import { createSignal, Show, type Accessor } from "solid-js"
import type { ServerInfo } from "../../sidebar/use-projects"
import { ExtensionHub } from "../../extensions/extension-hub"
import { extHubOpen, setExtHubOpen } from "../../extensions/ext-hub-state"
import "./extensions-page.css"

export function ExtensionsPage(props: { server: Accessor<ServerInfo | undefined>; directories?: Accessor<readonly string[]> }) {
  const [host, setHost] = createSignal<HTMLElement>()
  return (
    <div class="ui-feature-host" data-feature="extensions" ref={setHost}>
      <Show when={host()}>
        {(element) => <ExtensionHub server={props.server} open={extHubOpen} onClose={() => setExtHubOpen(false)} directories={props.directories} mount={element()} />}
      </Show>
    </div>
  )
}
