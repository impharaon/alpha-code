import { parseYaml } from "./parsers"

/** Existing ConfigMarkdown frontmatter behavior, with YAML kept inside the pure kernel. */
export function parseMarkdown(content: string): { data: Record<string, unknown>; content: string } | undefined {
  try {
    return parse(content)
  } catch {
    try { return parse(sanitize(content)) } catch { return undefined }
  }
}

function parse(content: string): { data: Record<string, unknown>; content: string } {
  const source = content.replace(/^\uFEFF/, "")
  if (!source.startsWith("---") || source[3] === "-") return { data: {}, content: source }
  const rest = source.slice(3)
  const end = rest.indexOf("\n---")
  // gray-matter parses the whole remainder when no closing delimiter exists; malformed YAML then fails.
  const data: unknown = parseYaml(end < 0 ? rest : rest.slice(0, end))
  if (data !== undefined && data !== null && (typeof data !== "object" || Array.isArray(data))) throw new Error("Invalid frontmatter")
  return { data: (data ?? {}) as Record<string, unknown>, content: end < 0 ? "" : rest.slice(end + 4).replace(/^\r/, "").replace(/^\n/, "") }
}

function sanitize(content: string): string {
  const match = content.match(/^---\r?\n([\s\S]*?)\r?\n---/)
  if (!match) return content
  const frontmatter = match[1]!
  return content.replace(frontmatter, () => frontmatter.split(/\r?\n/).flatMap(line => {
    if (line.trim().startsWith("#") || line.trim() === "" || /^\s+/.test(line)) return [line]
    const entry = line.match(/^([a-zA-Z_][a-zA-Z0-9_]*)\s*:\s*(.*)$/)
    if (!entry) return [line]
    const value = entry[2]!.trim()
    if (value === "" || value === ">" || value === "|" || value.startsWith('"') || value.startsWith("'") || !value.includes(":")) return [line]
    return [`${entry[1]}: |-`, `  ${value}`]
  }).join("\n"))
}
