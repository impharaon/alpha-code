// Tool cards of a measured session, as the desktop timeline would draw them (plan 切片八「AC-04/05/06/12 实测」, AC-05).
//
//   bun ./scripts/document-quality/tool-cards.ts <run.messages.json>...
//
// Each saved transcript (the engine's own message list, written by the measurement host) goes through the product's adapter
// (`toV1Messages`) and the timeline's card dispatch (`toolCardDispatchOf`, `toolTitleKeyOf`); the step title is the zh string the
// card shows. Prints JSON per file: the `codepuppy_document` cards in order with title and status, and whether a completed 渲染
// card and a completed 检查 card are both present.
import { readFileSync } from "node:fs"
import { basename } from "node:path"
import { toV1Messages } from "../../src/engine-adapter/opencode2/v1-shapes"
import { toolCardDispatchOf, toolTitleKeyOf } from "../../src/renderer/codepuppy-ui/session-timeline/cards/tool-card-model"
import { dict } from "../../src/renderer/i18n/zh"

const strings = dict as Record<string, string>
const report: Record<string, unknown> = {}
for (const file of process.argv.slice(2)) {
  const messages = JSON.parse(readFileSync(file, "utf8")) as Parameters<typeof toV1Messages>[1]
  const sessionID = (messages.find((message) => "sessionID" in message) as { sessionID?: string } | undefined)?.sessionID ?? "ses_measured"
  const cards = toV1Messages(sessionID, messages).flatMap((message) =>
    message.parts.flatMap((part) => {
      if (part.type !== "tool" || part.tool !== "codepuppy_document") return []
      const dispatch = toolCardDispatchOf(part)
      const key = toolTitleKeyOf(dispatch)
      return [{ title: key ? strings[key] ?? key : null, stage: dispatch.documentStage ?? null, status: part.state.status, metadataOnly: dispatch.metadataOnly }]
    }),
  )
  const shown = (stage: string) => cards.some((card) => card.stage === stage && card.status === "completed" && !card.metadataOnly)
  report[basename(file)] = { renderAndInspect: shown("render") && shown("inspect"), cards }
}
console.log(JSON.stringify(report, null, 1))
