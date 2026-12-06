// 首页右栏(desktop-ui-refresh BR-05,冻结稿 #home-right-panel;owner U-02;DESIGN-v033-plugins-preview-office §4.11)。
//
// 首页还没有对话,右栏只给当前项目(未选时就是默认工作区)的「文件」「终端」与唯一动态「预览」;「审查」进了对话才出现。
// 右栏本体与会话页是同一个 SessionRightRail —— 本文件只做首页的接线:项目身份(sessionID 为空)、目录绑定的终端 provider、
// 按项目持有的预览 store,以及一次性预览请求(⌘K 文件结果、云作业交付项)的取走。
// 开合读 session-workspace/right-panel-state 的全应用唯一信号(顶栏右侧开关读写它)。
import { createComputed, createEffect, createMemo, on, Show, untrack } from "solid-js"
import { createPreviewStore, pendingPreview, takePreview, type PreviewSource } from "../features/preview"
import { useServerSync } from "../stores/engine-sync"
import { sandboxApplied } from "./sandbox-state"
import {
  useCodePuppyTerminalEngineChannel,
  WorkspaceTerminalScope,
} from "./session-rail/terminal/terminal-engine-adapter"
import { rightPanelOpen, setRightPanelOpen } from "./session-workspace/right-panel-state"
import {
  identityKey,
  sameSessionIdentity,
  type CodePuppySessionIdentity,
  type CodePuppySessionLiveSnapshot,
} from "./session-workspace/session-workspace-core"
import { WorkspaceRightPanel, type CodePuppySessionLiveContext } from "./session-workspace/session-workspace-shell"
import "./session-workspace/session-workspace.css"

export function HomeRightPanel(props: { directory: () => string | undefined; serverKey: () => string | undefined }) {
  // 身份只在项目或服务器真的换了才换:快照抖动不重挂文件树 / 终端。
  const identity = createMemo<CodePuppySessionIdentity | undefined>(
    () => {
      const directory = props.directory()
      const serverKey = props.serverKey()
      return directory && serverKey ? { serverKey, directory, sessionID: "" } : undefined
    },
    undefined,
    { equals: (left, right) => (left && right ? sameSessionIdentity(left, right) : left === right) },
  )
  // 预览按项目持有:换项目就清空,上一个项目的预览不在下一个里重新打开;右栏收起再展开不丢。
  const preview = createPreviewStore()
  createComputed(on(() => identityKey(identity()), () => preview.reset(), { defer: true }))
  // 投递到本项目的一次性预览请求:取走、补上本项目的工作区身份,在唯一预览位打开并展开右栏(右栏默认收起)。
  // 目录不符的请求留着,等那个项目的右栏挂上来取(从别的项目打开交付项时,新对话页随后才挂)。
  createEffect(() => {
    pendingPreview()
    const current = identity()
    const target = takePreview(current?.directory)
    if (!current || !target) return
    untrack(() => {
      preview.open({ ...target, workspace: { serverKey: current.serverKey, directory: current.directory } } as PreviewSource)
      setRightPanelOpen(true)
    })
  })
  return (
    <Show when={rightPanelOpen() ? identity() : undefined} keyed>
      {(current) => (
        <WorkspaceTerminalScope directory={current.directory}>
          <HomeRail identity={current} preview={preview} />
        </WorkspaceTerminalScope>
      )}
    </Show>
  )
}

function HomeRail(props: { identity: CodePuppySessionIdentity; preview: ReturnType<typeof createPreviewStore> }) {
  const sync = useServerSync()
  const snapshot: CodePuppySessionLiveSnapshot = {
    identity: props.identity,
    project: props.identity.directory,
    title: "",
    activity: "idle",
  }
  const live: CodePuppySessionLiveContext = {
    current: () => snapshot,
    accepts: (candidate) => sameSessionIdentity(candidate, props.identity),
  }
  const terminalChannel = useCodePuppyTerminalEngineChannel(live.current)
  return (
    <WorkspaceRightPanel
      live={live}
      // 文件页签的内容在 SessionRightRail 里(目录树 + 本次产出);这里只登记它可用。
      panels={{ files: () => null }}
      preview={props.preview}
      files={{ listDir: (directory, sub) => sync.client.file.list(directory, sub) }}
      terminalChannel={terminalChannel}
      sandbox={sandboxApplied}
    />
  )
}
