// 对话里用户发的图片的真浏览器版式场景(alpha-code#2004 第 25 项)。挂生产 SessionTimelineView:一条带图片附件的用户消息
// (经生产投影 projectTimelineRows → 附件缩略图)后面跟一条助手回复,与生产同一套时间线 CSS 与设计系统 CSS,只桩数据。
// `?images=portrait`(默认)一张竖图;`?images=portrait,landscape` 两张。图片在页面里用 canvas 现画(上沿一条「头」色带,
// 下沿一条「脚」色带),尺寸写在 window.__images 里供测试比对。
import { render } from "solid-js/web"
import "../src/renderer/design-system/components.css"
import { projectTimelineRows } from "../src/renderer/codepuppy-ui/session-timeline/timeline-model"
import { SessionTimelineView } from "../src/renderer/codepuppy-ui/session-timeline/session-timeline-view"
import { setLocale } from "../src/renderer/i18n"
import "./harness.css"

setLocale("zh")

const SIZES: Record<string, { width: number; height: number }> = {
  portrait: { width: 1000, height: 1500 },
  landscape: { width: 1600, height: 900 },
}
const kinds = (new URLSearchParams(location.search).get("images") ?? "portrait").split(",").filter((kind) => kind in SIZES)

function paint(size: { width: number; height: number }): string {
  const canvas = document.createElement("canvas")
  canvas.width = size.width
  canvas.height = size.height
  const g = canvas.getContext("2d")!
  g.fillStyle = "rgb(236, 228, 210)"
  g.fillRect(0, 0, size.width, size.height)
  g.fillStyle = "rgb(200, 30, 40)"
  g.fillRect(0, 0, size.width, Math.round(size.height * 0.08))
  g.fillStyle = "rgb(30, 60, 200)"
  g.fillRect(0, size.height - Math.round(size.height * 0.08), size.width, Math.round(size.height * 0.08))
  return canvas.toDataURL("image/png")
}

const images = kinds.map((kind, index) => ({ kind, name: `${kind}-${index + 1}.png`, ...SIZES[kind]!, url: paint(SIZES[kind]!) }))
;(window as unknown as { __images: typeof images }).__images = images

const created = Date.now() - 60_000
const rows = projectTimelineRows({
  messages: [
    { id: "msg_u1", sessionID: "ses_1", role: "user", time: { created }, agent: "build", model: { providerID: "deepseek", modelID: "deepseek-reasoner" } },
    {
      id: "msg_a1",
      sessionID: "ses_1",
      role: "assistant",
      time: { created: created + 1_000, completed: created + 5_000 },
      parentID: "msg_u1",
      modelID: "deepseek-reasoner",
      providerID: "deepseek",
      mode: "build",
      agent: "build",
      path: { cwd: "/tmp", root: "/tmp" },
      cost: 0,
      tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    },
  ] as never,
  partsOf: (id: string) =>
    (id === "msg_u1"
      ? [
          ...images.map((image, index) => ({ id: `prt_f${index}`, sessionID: "ses_1", messageID: "msg_u1", type: "file", mime: "image/png", filename: image.name, url: image.url })),
          { id: "prt_u1", sessionID: "ses_1", messageID: "msg_u1", type: "text", text: "照这张图的风格再画一张。" },
        ]
      : [{ id: "prt_a1", sessionID: "ses_1", messageID: "msg_a1", type: "text", text: "好的,我先看看这张图的构图和配色。" }]) as never,
  status: "idle",
})

render(
  () => (
    <div class="vh-shell">
      <div class="vh-timeline">
        <SessionTimelineView
          rows={rows}
          ready={true}
          epoch="sidecar /tmp ses_chat_images"
          emptyTitle="对话图片"
          history={{ more: false, loading: false }}
          onLoadOlder={() => Promise.resolve()}
          intents={{}}
          displayNames={{ agent: (agent) => agent, model: (_provider, model) => model }}
        />
      </div>
    </div>
  ),
  document.getElementById("root")!,
)
;(window as unknown as { __harnessReady: boolean }).__harnessReady = true
