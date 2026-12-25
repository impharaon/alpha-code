// 右栏四页(审查、文件、终端、预览)的数据:一份周报文件夹、助手改过它的一个回合、一个跑着的终端。
// 与原生端截图(codepuppy-desktop/tests/scenarios/native_page.rs)同一套文件与同一处改动。
export const RAIL_PAGES = ["files", "changes", "comments", "terminal", "preview", "code", "block"]

/** 一段文本的改动:每行开头的一格是 ` `、`-` 或 `+`。 */
const lines = (text: string) => text.replace(/\n$/, "").split("\n")

const SUMMARY = ` import { readFileSync } from "node:fs"
 
 const FILES = ["notes.txt", "todo.txt"]
 
 /** 一份文件里的每一行,空行不算。 */
 function linesOf(name: string) {
   return readFileSync(name, "utf8")
     .split("\\n")
     .map((line) => line.trim())
     .filter((line) => line !== "")
 }
 
 /** 把几份文件合成一段话。 */
-export function summary() {
-  return FILES.flatMap(linesOf).join(",")
+export function summary(names = FILES) {
+  const said = names.flatMap(linesOf)
+  return \`这周做了 \${said.length} 件事:\${said.join(";")}。\`
 }
 
 if (import.meta.main) {
   console.log(summary())
 }
`
export const REPORT = `# 本周周报

这周做了**三件事**：

- 原生窗口已经画出来
- 输入法可以组字
- 明暗两种外观都看过

## 下周

| 事情 | 谁 | 哪天 |
| --- | --- | --- |
| 右栏照正式版改 | 小王 | 周三 |
| 写验收记录 | 小李 | 周五 |

> 数字以周五下班前为准。

\`\`\`ts
import { summary } from "./src/summary"
\`\`\`
`
/** 页面 `block` 的回答:一张数据表。 */
export const TABLE = `谁在哪天做完：

\`\`\`datatable
{"columns":[{"key":"what","label":"事情"},{"key":"who","label":"谁"},{"key":"days","label":"天数","align":"right"}],"rows":[{"what":"右栏照正式版改","who":"小王","days":3},{"what":"写验收记录","who":"小李","days":1}]}
\`\`\``
const LONG = "2026-12-第四周-产品与研发联合周报-终稿-已核对-请勿修改.md"
const after = (text: string) => lines(text).filter((line) => !line.startsWith("-")).map((line) => line.slice(1)).join("\n") + "\n"
export const FILES: Record<string, string> = {
  "docs/模板.md": "# 模板\n",
  "src/summary.ts": after(SUMMARY),
  "notes.txt": "原生窗口\n",
  "周报.md": REPORT,
  [LONG]: "# 联合周报\n",
}

const patch = (file: string, body: string[], isNew = false) => {
  const count = (sign: string) => body.filter((line) => line[0] !== sign).length
  const [before, now] = [isNew ? 0 : count("+"), count("-")]
  return `diff --git a/${file} b/${file}\n--- ${isNew ? "/dev/null" : `a/${file}`}\n+++ b/${file}\n@@ -${isNew ? "0,0" : `1,${before}`} +1,${now} @@\n${body.join("\n")}\n`
}
const change = (file: string, body: string[], isNew = false) => ({
  file,
  patch: patch(file, body, isNew),
  additions: body.filter((line) => line[0] === "+").length,
  deletions: body.filter((line) => line[0] === "-").length,
  status: isNew ? "added" : "modified",
})
export const CHANGES = [change("src/summary.ts", lines(SUMMARY)), change("周报.md", lines(REPORT).map((line) => `+${line}`), true)]

/** 一层文件夹:引擎给的是相对项目根的路径。 */
export function listed(folder: string) {
  const at = folder ? `${folder.replace(/\/$/, "")}/` : ""
  const names = Object.keys(FILES).filter((path) => path.startsWith(at)).map((path) => path.slice(at.length).split("/"))
  return [...new Map(names.map(([name, ...rest]) => [name!, { path: `${at}${name}`, type: rest.length ? "directory" : "file" }])).values()]
}

/** 正文读取:main 只给按块读的句柄。 */
const bytes = (path: string) => (FILES[path] === undefined ? undefined : new TextEncoder().encode(FILES[path]))
export const workspaceFile = {
  openRead: async (_: string, path: string) => (bytes(path) ? { ok: true, readId: path, totalBytes: bytes(path)!.length } : { ok: false, code: "missing" }),
  readChunk: async (path: string, offset: number, length: number) => ({ ok: true, bytes: bytes(path)!.slice(offset, offset + length), eof: offset + length >= bytes(path)!.length }),
  closeRead: async () => {},
  openExternal: async () => ({ ok: true }),
  reveal: async () => ({ ok: true }),
  saveCopy: async () => ({ ok: true }),
  stat: async (_: string, paths: string[]) => paths.map((path) => ({ ok: true, size: bytes(path)?.length ?? 0 })),
  digest: async (_: string, paths: string[]) => paths.map(() => ({ ok: false, code: "missing" })),
}

/** 终端里敲过的两条命令与它们说的话。 */
const SAID = "$ git status --short\r\n M src/summary.ts\r\n?? 周报.md\r\n$ ls\r\n2026-12-第四周-产品与研发联合周报-终稿-已核对-请勿修改.md\r\ndocs\r\nnotes.txt\r\nsrc\r\n周报.md\r\n$ "

/** 顶替终端的输出流:连上就把说过的话送来;别的地址照旧。 */
export function serveTerminal(origin: string) {
  const Real = window.WebSocket
  const Served = function (this: WebSocket, url: string | URL, protocols?: string | string[]) {
    if (new URL(String(url)).origin !== origin.replace(/^http/, "ws")) return new Real(url, protocols)
    const socket = Object.assign(new EventTarget(), { readyState: 0, binaryType: "blob", send: () => {}, close: () => {} })
    setTimeout(() => {
      socket.readyState = 1
      socket.dispatchEvent(new Event("open"))
      socket.dispatchEvent(new MessageEvent("message", { data: SAID }))
    })
    return socket
  }
  window.WebSocket = Object.assign(Served, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 }) as never
}
