// 定制中心的主区:把既有定制中心直接渲染在外壳工作面里(浏览、安装、授权、启停、卸载、导入等能力原样保留)。
// #1908:页面根就是本宿主的直接子节点,不经 Portal、不贴窗口定位。
import type { Accessor } from "solid-js"
import type { ServerInfo } from "../../sidebar/use-projects"
import { ExtensionHub } from "../../extensions/extension-hub"
import { extHubOpen, setExtHubOpen } from "../../extensions/ext-hub-state"
import "./extensions-page.css"

export function ExtensionsPage(props: { server: Accessor<ServerInfo | undefined>; directory?: Accessor<string | undefined>; directories?: Accessor<readonly string[]> }) {
  return (
    <div class="ui-feature-host" data-feature="extensions">
      <ExtensionHub server={props.server} open={extHubOpen} onClose={() => setExtHubOpen(false)} directory={props.directory} directories={props.directories} />
    </div>
  )
}
