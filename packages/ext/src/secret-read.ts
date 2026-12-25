import type { Tool } from "../../schema/src/tool"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"
import { envAssignments, envView, maskSpans } from "./secret-values"

/** Consume an already encoded read page. Page selection and line labels belong to the reader. */
export function projectSecretRead(input: {
  file: ProtectedFiles.ProtectedFile
  result: Tool.Result
  sources: readonly string[]
  requested: string
  target: string
  mask: (text: string) => string
}): Tool.Result {
  if (input.file.view === "notice") return {
    output: { type: "text", offset: 1, content: ProtectedFiles.PROTECTED_FILE_TEXT },
    content: [{ type: "text", text: ProtectedFiles.PROTECTED_FILE_TEXT }],
    metadata: { ...input.result.metadata, truncated: false },
  }
  const output = input.result.output as Record<string, unknown> | undefined
  if (!output || output.type !== "text" || typeof output.content !== "string") throw new Error("Not a text read page")
  const content = typeof input.result.content === "string" ? input.result.content
    : input.result.content?.map((item) => {
        if (item.type !== "text") throw new Error("Non-text read content")
        return item.text
      }).join("\n")
  if (content === undefined) throw new Error("Missing read content")
  const model = content.split("\n")
  const header = model[0]?.match(/^Read file (.*), ((?:lines \d+-\d+|line \d+|0 lines)(?: \(offset \d+ is past the end; the file has \d+ lines?\))?)$/)
  if (!header) throw new Error("Unrecognized read header")
  const more = /^\[Output truncated\. Continue reading with offset: \d+\]$/
  // A line too large for a page is described, and only its start follows; the output itself carries none of it.
  const oversized = model[1]?.match(/^(\d+): \[line \1 is [\d.]+ [KM]B; only its first [\d,]+ characters are shown below\]$/)
  if (oversized && (output.content !== "" || model.length !== (output.next === undefined ? 3 : 4) || (model.length === 4 && !more.test(model[3]!))))
    throw new Error("Unrecognized oversized read line")
  const rows = oversized
    ? [{ index: 2, number: Number.parseInt(oversized[1]!), prefix: "", text: model[2]!, partial: true }]
    : model.slice(1).flatMap((line, index) => {
        const match = line.match(/^(\d+: )(.*)$/)
        if (match) return [{ index: index + 1, number: Number.parseInt(match[1]), prefix: match[1], text: match[2] }]
        if (index === model.length - 2 && more.test(line)) return []
        throw new Error("Unrecognized read line")
      })
  // Whole-file content keeps its final newline, which the numbered lines do not show.
  const body = oversized ? "" : rows.map((row) => row.text).join("\n")
  const ending = output.content === body ? "" : "\n"
  if (output.content !== body + ending) throw new Error("Read representations disagree")
  if (rows.length && rows[0].number !== output.offset) throw new Error("Read offset disagrees")
  const safe = projectEnvRows(input.sources, rows, input.mask)
  const text = [...model]
  text[0] = `Read file ${input.mask(header[1] === input.target ? input.requested : header[1])}, ${header[2]}`
  rows.forEach((row, index) => { text[row.index] = row.prefix + safe[index] })
  return {
    output: { type: output.type, offset: output.offset, content: oversized ? "" : safe.join("\n") + ending, ...(output.next === undefined ? {} : { next: output.next }) },
    content: [{ type: "text", text: `${ProtectedFiles.PROTECTED_FILE_TEXT}\n${text.join("\n")}` }],
    metadata: { ...input.result.metadata, truncated: output.next !== undefined || !!oversized },
  }
}

export function projectEnvRows(sources: readonly string[], rows: readonly { number: number; text: string; partial?: boolean }[], mask: (text: string) => string) {
  if (!rows.length) return []
  const candidates = [...new Set(sources)].flatMap((source) => {
    const records = envAssignments(source)
    const lines = [...source.matchAll(/[^\n]*(?:\n|$)/g)].filter((line) => line[0] !== "")
    const projected: string[] = []
    for (const row of rows) {
      const line = lines[row.number - 1]
      if (!line) return []
      const raw = line[0].replace(/\n$/, "").replace(/\r$/, "")
      const prefix = row.text.replace(/\r$/, "")
      if (row.partial ? !raw.startsWith(prefix) : prefix !== raw) return []
      const start = line.index!
      const end = start + prefix.length
      const record = records.find((item) => item.start <= end && item.end >= start)
      if (!record) {
        projected.push(raw ? ProtectedFiles.REDACTED : "")
        continue
      }
      const left = Math.max(0, Math.min(prefix.length, record.valueStart - start))
      const right = Math.max(0, Math.min(prefix.length, record.valueEnd - start))
      const view = envView(record)
      const value = view.kind === "public" ? prefix.slice(left, right)
        : view.kind === "embedded" ? maskSpans(source, view.spans.map(([from, to]) => [record.valueStart + from, record.valueStart + to] as const), start + left, start + right)
        : record.valueStart <= end ? ProtectedFiles.REDACTED : ""
      projected.push(mask(prefix.slice(0, left) + value))
    }
    return [projected]
  })
  if (!candidates.length || candidates.some((candidate) => JSON.stringify(candidate) !== JSON.stringify(candidates[0])))
    throw new Error("Read page cannot be attributed to a source snapshot")
  return candidates[0]
}
