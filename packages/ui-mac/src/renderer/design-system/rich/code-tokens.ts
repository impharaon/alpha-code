// CodeBlock / DiffViewer 的纯逻辑:轻量着色分词(只分注释、字符串、数字、关键字、函数名)与统一 diff 解析。
// 输出是带类名的文本片段,渲染时逐段放进 span,不经 innerHTML。

export type TokenClass = "k" | "s" | "n" | "c" | "f"
export type Token = { text: string; cls?: TokenClass }

const KEYWORDS = new Set(
  (
    "const let var function return if else for while do switch case break continue new class extends import from export default " +
    "async await try catch finally throw typeof instanceof in of interface type enum public private protected static readonly " +
    "def lambda elif pass raise with as yield None True False and or not is fn pub mut impl struct trait use mod match loop " +
    "package func go defer select chan map range nil true false null undefined this self echo then fi done esac local"
  ).split(" "),
)

const HASH_COMMENT = new Set(["python", "py", "bash", "sh", "shell", "zsh", "yaml", "yml", "toml", "ruby", "rb"])

const MARKDOWN = new Set(["md", "markdown", "mdx"])

/** Markdown 原文:只标标题行、围栏行与行内代码;正文是文字,不按程序语言着色(撇号、if、数字都不是语法)。 */
function tokenizeMarkdown(lines: string[]): Token[][] {
  let fenced = false
  return lines.map((line) => {
    if (/^[ \t]{0,3}(`{3,}|~{3,})/.test(line)) {
      fenced = !fenced
      return line ? [{ text: line, cls: "c" }] : []
    }
    if (fenced) return line ? [{ text: line, cls: "s" }] : []
    if (/^[ \t]{0,3}#{1,6}(\s|$)/.test(line)) return [{ text: line, cls: "k" }]
    const out: Token[] = []
    let rest = line
    for (let hit = /`[^`]+`/.exec(rest); hit; hit = /`[^`]+`/.exec(rest)) {
      if (hit.index > 0) out.push({ text: rest.slice(0, hit.index) })
      out.push({ text: hit[0], cls: "s" })
      rest = rest.slice(hit.index + hit[0].length)
    }
    if (rest) out.push({ text: rest })
    return out
  })
}

/** 按行分词;多行注释与多行字符串跨行保持状态。Markdown 只标结构(见 tokenizeMarkdown)。 */
export function tokenize(code: string, language = ""): Token[][] {
  const hashComments = HASH_COMMENT.has(language.toLowerCase())
  const lines = code.replace(/\r\n?/g, "\n").split("\n")
  if (MARKDOWN.has(language.toLowerCase())) return tokenizeMarkdown(lines)
  let block: "comment" | "`" | undefined
  return lines.map((line) => {
    const out: Token[] = []
    let i = 0
    const push = (text: string, cls?: TokenClass) => text && out.push(cls ? { text, cls } : { text })
    while (i < line.length) {
      if (block === "comment") {
        const end = line.indexOf("*/", i)
        push(line.slice(i, end < 0 ? line.length : end + 2), "c")
        i = end < 0 ? line.length : end + 2
        if (end >= 0) block = undefined
        continue
      }
      if (block === "`") {
        const end = findClose(line, i, "`")
        push(line.slice(i, end < 0 ? line.length : end + 1), "s")
        i = end < 0 ? line.length : end + 1
        if (end >= 0) block = undefined
        continue
      }
      const rest = line.slice(i)
      if (rest.startsWith("//") || (hashComments && rest.startsWith("#"))) {
        push(rest, "c")
        break
      }
      if (rest.startsWith("/*")) {
        const end = line.indexOf("*/", i + 2)
        push(line.slice(i, end < 0 ? line.length : end + 2), "c")
        if (end < 0) {
          block = "comment"
          break
        }
        i = end + 2
        continue
      }
      const ch = line[i]!
      if (ch === '"' || ch === "'" || ch === "`") {
        const end = findClose(line, i + 1, ch)
        if (end < 0 && ch === "`") {
          push(rest, "s")
          block = "`"
          break
        }
        push(line.slice(i, end < 0 ? line.length : end + 1), "s")
        i = end < 0 ? line.length : end + 1
        continue
      }
      const number = /^(0x[\da-f]+|\d[\d_]*(\.\d+)?(e[+-]?\d+)?)\b/i.exec(rest)
      if (number && !/[\w$]/.test(line[i - 1] ?? "")) {
        push(number[0], "n")
        i += number[0].length
        continue
      }
      const word = /^[A-Za-z_$][\w$]*/.exec(rest)
      if (word) {
        const next = line.slice(i + word[0].length).trimStart()
        push(word[0], KEYWORDS.has(word[0]) ? "k" : next.startsWith("(") ? "f" : undefined)
        i += word[0].length
        continue
      }
      push(ch)
      i += 1
    }
    return merge(out)
  })
}

function findClose(line: string, from: number, quote: string): number {
  for (let i = from; i < line.length; i++) {
    if (line[i] === "\\") i++
    else if (line[i] === quote) return i
  }
  return -1
}

/** 相邻同类片段合并,减少 span 数。 */
function merge(tokens: Token[]): Token[] {
  const out: Token[] = []
  for (const token of tokens) {
    const last = out[out.length - 1]
    if (last && last.cls === token.cls) last.text += token.text
    else out.push({ ...token })
  }
  return out
}

export type DiffLine = { kind: "add" | "del" | "ctx" | "hunk"; text: string; oldNo?: number; newNo?: number }

/** 解析统一 diff(git diff / patch)。文件头行(diff/index/---/+++)略过;@@ 行保留作为分段。 */
export function parseUnifiedDiff(diff: string): { lines: DiffLine[]; added: number; removed: number } {
  const lines: DiffLine[] = []
  let oldNo = 0
  let newNo = 0
  let added = 0
  let removed = 0
  let inHunk = false
  for (const raw of diff.replace(/\r\n?/g, "\n").split("\n")) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(raw)
    if (hunk) {
      oldNo = Number(hunk[1])
      newNo = Number(hunk[2])
      inHunk = true
      lines.push({ kind: "hunk", text: raw })
      continue
    }
    if (!inHunk) continue
    if (raw.startsWith("diff ") || raw.startsWith("index ") || raw.startsWith("--- ") || raw.startsWith("+++ ")) {
      inHunk = false
      continue
    }
    if (raw.startsWith("+")) {
      lines.push({ kind: "add", text: raw.slice(1), newNo: newNo++ })
      added++
    } else if (raw.startsWith("-")) {
      lines.push({ kind: "del", text: raw.slice(1), oldNo: oldNo++ })
      removed++
    } else if (raw.startsWith("\\")) {
      continue
    } else if (raw.startsWith(" ") || raw === "") {
      lines.push({ kind: "ctx", text: raw.slice(1), oldNo: oldNo++, newNo: newNo++ })
    }
  }
  while (lines.length > 0 && lines[lines.length - 1]!.kind === "ctx" && lines[lines.length - 1]!.text === "") lines.pop()
  return { lines, added, removed }
}
