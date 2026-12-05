import { whenSettled } from "../../workspace-writable"
// 终端引擎 channel(右栏终端面板的消费合同)。PTY 宿主是窗口外壳的工作区终端(stores/terminal-channel,
// RootShell 按「服务器 + 目录」各挂一份);这里只给当前会话铸一份带三元身份的 channel,新建前等工作区可写判定落定。
import { createMemo, type Accessor, type ParentProps } from "solid-js"
import { t } from "../../../i18n"
import { useTerminalEngineChannel } from "../../../stores/terminal-channel"
import type { CodePuppySessionLiveSnapshot } from "../../session-workspace/session-workspace-core"
import { sameIdentityProjection } from "./terminal-engine-adapter-core"
import type { CodePuppyTerminalEngineChannel } from "./terminal-rail-core"

const LABELS = {
  numbered: (number: number) => t("codepuppy.terminal.titleNumbered", { number }),
  get untitled() {
    return t("codepuppy.session.terminal")
  },
}

/** 工作区终端宿主缺席(不在 RootShell 的工作区终端之下)= channel 缺席:面板落空态,不升级成崩溃。 */
export function useCodePuppyTerminalEngineChannel(
  current: Accessor<CodePuppySessionLiveSnapshot | undefined>,
): Accessor<CodePuppyTerminalEngineChannel | undefined> {
  const identity = createMemo(() => current()?.identity, undefined, { equals: sameIdentityProjection })
  return createMemo(() => {
    let channel: CodePuppyTerminalEngineChannel | undefined
    try {
      channel = useTerminalEngineChannel(identity(), LABELS)
    } catch {
      return undefined
    }
    if (!channel) return undefined
    const minted = channel
    return {
      ...minted,
      create: async () => {
        const target = minted.identity
        await whenSettled(target.serverKey, target.directory)
        minted.create()
      },
    }
  })
}

/** 首页右栏:终端是工作区级的,由窗口外壳按当前工作区目录挂着;这里不再另挂一份。 */
export function WorkspaceTerminalScope(props: ParentProps<{ directory: string }>) {
  return <>{props.children}</>
}
