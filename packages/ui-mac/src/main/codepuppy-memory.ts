// 本机长期记忆(ADR-025 Memory/ 目录契约、ADR-031、ADR-045 §1–§2;design §4.6 MemoryService)。
//
// 真源 = 用户工作目录 `Memory/*.md`,一条记忆一个文件,用户可读可编辑可删。条目身份写在文件头(`id:`),与文件名解耦;
// 没有文件头的用户自建文件,身份按相对路径派生,第一次在界面里保存时补上文件头。revision = 整份字节的 sha256 前 16 位。
// 每次写(新增/修改/删除/确认候选)之后**同步**重渲 `<globalRoot>/memory-context/<sha256(projectKey)>.md`:只收已确认的
// 本项目条目与 user-private 条目,数量与字节有上限,未指定归属与待确认候选一律不进(fail-closed)。
// 某项目已没有条目时写空文件而不删(memory-seam.engine.cases.ts 实测:删掉再写回,引擎的监听不会恢复)。
// electron-free,目录可注入,整面可单测。
import { createHash, randomUUID } from "node:crypto"
import * as fs from "node:fs"
import * as path from "node:path"
import type {
  MemoryDeleteResult,
  MemoryError,
  MemoryItem,
  MemoryItemResult,
  MemoryReadResult,
  MemoryScope,
  MemoryUpsertInput,
} from "../shared/domain-services"
import { MEMORY_CONTEXT_HEADER, MEMORY_CONTEXT_ITEM_MARK, MEMORY_CONTEXT_LIMIT_FILE, MEMORY_CONTEXT_MAX_BYTES, MEMORY_CONTEXT_MAX_ITEMS, MEMORY_DEFAULT_MAX_ITEMS, MEMORY_USER_PRIVATE_KEY } from "../../../ext/host/shared/memory-context"
import { memoryContextFileName } from "../../../ext/host/shared/memory-context-file"

// 渲染文件只装用户的字;「这是背景、不是指令」那句是 alpha 的字,由 ext 的登记外框 `user.memory-context` 加(ADR-045 §2、REQ-157)。
const CONTEXT_HEADER = MEMORY_CONTEXT_HEADER

type Parsed = { meta: Record<string, string>; body: string; hasHeader: boolean }

function parseFile(text: string): Parsed {
  const match = /^---\n([\s\S]*?)\n---\n?/.exec(text.replace(/\r\n/g, "\n"))
  if (!match) return { meta: {}, body: text, hasHeader: false }
  const meta: Record<string, string> = {}
  for (const line of match[1]!.split("\n")) {
    const at = line.indexOf(":")
    if (at > 0) meta[line.slice(0, at).trim()] = line.slice(at + 1).trim()
  }
  return { meta, body: text.replace(/\r\n/g, "\n").slice(match[0].length), hasHeader: true }
}

function parseScope(value: string | undefined): MemoryScope {
  if (value === "user-private") return { kind: "user-private" }
  if (value?.startsWith("project:") && value.length > "project:".length) return { kind: "project", projectKey: value.slice("project:".length) }
  return { kind: "unassigned" }
}

function scopeText(scope: MemoryScope) {
  return scope.kind === "project" ? `project:${scope.projectKey}` : scope.kind
}

const oneLine = (value: string) => value.replace(/[\r\n]+/g, " ").trim()
const revisionOf = (text: string) => createHash("sha256").update(text).digest("hex").slice(0, 16)
const pathId = (relPath: string) => `path-${createHash("sha256").update(relPath).digest("hex").slice(0, 16)}`
export { memoryContextFileName }

function serialize(input: { id: string; title: string; scope: MemoryScope; state: MemoryItem["state"]; body: string }) {
  const body = input.body.endsWith("\n") ? input.body : `${input.body}\n`
  return `---\nid: ${input.id}\ntitle: ${oneLine(input.title)}\nscope: ${scopeText(input.scope)}\nstate: ${input.state}\n---\n${body}`
}

function slug(title: string) {
  const ascii = title.normalize("NFKD").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40)
  return ascii || "memory"
}

function writeAtomic(file: string, text: string) {
  fs.mkdirSync(path.dirname(file), { recursive: true })
  const temp = `${file}.${process.pid}.${randomUUID().slice(0, 8)}.tmp`
  fs.writeFileSync(temp, text, { mode: 0o600 })
  fs.renameSync(temp, file)
}

const failure = (code: MemoryError["code"], message: string): MemoryError => ({ ok: false, code, message })
const ioFailure = (error: unknown) => failure("io", error instanceof Error ? error.message : String(error))

type Entry = { item: MemoryItem; body: string; file: string }

/** `maxItems`:每次对话最多带入几条(设置「每次最多带入」);渲染时写进 limit.json,ext 读两份文件时按它截。 */
export function createMemoryStore(deps: { memoryDir: () => string; contextDir: () => string; injectEnabled?: () => boolean; maxItems?: () => number }) {

  function scan(): Entry[] {
    const dir = deps.memoryDir()
    let names: string[]
    try {
      names = fs.readdirSync(dir)
    } catch {
      return []
    }
    const entries: Entry[] = []
    for (const name of names.sort()) {
      if (!name.endsWith(".md") || name.startsWith(".")) continue
      const file = path.join(dir, name)
      let text: string
      let stat: fs.Stats
      try {
        stat = fs.lstatSync(file)
        if (!stat.isFile()) continue
        text = fs.readFileSync(file, "utf8")
      } catch {
        continue
      }
      const parsed = parseFile(text)
      const heading = /^#\s+(.+)$/m.exec(parsed.body)?.[1]
      entries.push({
        file,
        body: parsed.body,
        item: {
          id: parsed.meta.id || pathId(name),
          title: parsed.meta.title || heading?.trim() || name.slice(0, -3),
          scope: parseScope(parsed.meta.scope),
          revision: revisionOf(text),
          relPath: path.join(path.basename(dir), name),
          updatedAt: Math.round(stat.mtimeMs),
          state: parsed.meta.state === "candidate" ? "candidate" : "active",
        },
      })
    }
    return entries
  }

  const find = (id: string) => scan().find((entry) => entry.item.id === id)

  /** 按当前真源重渲上下文文件(同步):「所有项目」一份 + 每个有关项目一份,同一条只进一份。返回写过的文件名。 */
  function render(): string[] {
    // 「在对话中使用记忆」关着:每一份带入文件都写空(只留文件头),对话里不带任何记忆;条目本身不动。
    const inject = deps.injectEnabled?.() ?? true
    const entries = scan().filter((entry) => inject && entry.item.state === "active").sort((a, b) => b.item.updatedAt - a.item.updatedAt)
    const contextDir = deps.contextDir()
    const keys = new Set([MEMORY_USER_PRIVATE_KEY, ...entries.flatMap((entry) => (entry.item.scope.kind === "project" ? [entry.item.scope.projectKey] : []))])
    // 以前写过的项目:条目都删了也要写空,读文件头里记下的 projectKey。
    try {
      for (const name of fs.readdirSync(contextDir)) {
        if (!name.endsWith(".md")) continue
        const first = fs.readFileSync(path.join(contextDir, name), "utf8").split("\n", 1)[0] ?? ""
        if (first.startsWith(CONTEXT_HEADER)) keys.add(first.slice(CONTEXT_HEADER.length, -" -->".length).trim())
      }
    } catch {
      /* 目录还没建:没有旧文件要清。 */
    }
    const written: string[] = []
    writeAtomic(path.join(contextDir, MEMORY_CONTEXT_LIMIT_FILE), `${JSON.stringify({ maxItems: deps.maxItems?.() ?? MEMORY_DEFAULT_MAX_ITEMS })}\n`)
    for (const key of keys) {
      const chosen = entries.filter((entry) =>
        key === MEMORY_USER_PRIVATE_KEY ? entry.item.scope.kind === "user-private" : entry.item.scope.kind === "project" && entry.item.scope.projectKey === key,
      )
      const blocks: string[] = []
      let bytes = 0
      for (const entry of chosen) {
        if (blocks.length >= MEMORY_CONTEXT_MAX_ITEMS) break
        const block = `${MEMORY_CONTEXT_ITEM_MARK}\n## ${entry.item.title} [${entry.item.id}]\n${entry.body.trim()}\n`
        const size = Buffer.byteLength(block)
        if (bytes + size > MEMORY_CONTEXT_MAX_BYTES) break
        blocks.push(block)
        bytes += size
      }
      const header = `${CONTEXT_HEADER} ${key} -->\n`
      const text = blocks.length === 0 ? header : `${header}${blocks.join("\n")}`
      const name = memoryContextFileName(key)
      writeAtomic(path.join(contextDir, name), text)
      written.push(name)
    }
    return written
  }

  function validScope(scope: unknown): scope is MemoryScope {
    if (!scope || typeof scope !== "object") return false
    const value = scope as { kind?: unknown; projectKey?: unknown }
    if (value.kind === "project") return typeof value.projectKey === "string" && value.projectKey.trim().length > 0 && !/[\r\n]/.test(value.projectKey)
    return value.kind === "user-private" || value.kind === "unassigned"
  }

  function commit(entry: { file: string; id: string; title: string; scope: MemoryScope; state: MemoryItem["state"]; body: string }): MemoryItemResult {
    try {
      writeAtomic(entry.file, serialize(entry))
      render()
    } catch (error) {
      return ioFailure(error)
    }
    const saved = find(entry.id)
    return saved ? { ok: true, item: saved.item } : failure("io", "the memory was written but could not be read back")
  }

  return {
    list(): MemoryItem[] {
      return scan().map((entry) => entry.item)
    },
    read(id: string): MemoryReadResult {
      const entry = find(id)
      return entry ? { ok: true, item: entry.item, body: entry.body } : failure("not-found", "no memory with that id")
    },
    upsert(input: MemoryUpsertInput): MemoryItemResult {
      if (!input || typeof input.title !== "string" || !input.title.trim() || typeof input.body !== "string" || !validScope(input.scope))
        return failure("invalid", "a memory needs a title, a body and a scope")
      if (input.id !== undefined) {
        const entry = find(input.id)
        if (!entry) return failure("not-found", "no memory with that id")
        if (input.baseRevision !== undefined && input.baseRevision !== entry.item.revision)
          return failure("conflict", "the memory changed since it was opened")
        return commit({ file: entry.file, id: entry.item.id, title: input.title, scope: input.scope, state: entry.item.state, body: input.body })
      }
      const id = randomUUID()
      const file = path.join(deps.memoryDir(), `${slug(input.title)}-${id.slice(0, 8)}.md`)
      return commit({ file, id, title: input.title, scope: input.scope, state: "active", body: input.body })
    },
    /** 只在用户显式操作时调用(ADR-031 §6):删除指定条目并同步重渲。 */
    delete(ids: string[]): MemoryDeleteResult {
      if (!Array.isArray(ids) || ids.length === 0 || ids.some((id) => typeof id !== "string")) return failure("invalid", "nothing to delete")
      const entries = scan().filter((entry) => ids.includes(entry.item.id))
      if (entries.length === 0) return failure("not-found", "no memory with those ids")
      const deleted: string[] = []
      try {
        for (const entry of entries) {
          fs.unlinkSync(entry.file)
          deleted.push(entry.item.id)
        }
        render()
      } catch (error) {
        return ioFailure(error)
      }
      return { ok: true, deleted }
    },
    confirmCandidate(id: string): MemoryItemResult {
      const entry = find(id)
      if (!entry) return failure("not-found", "no memory with that id")
      if (entry.item.state !== "candidate") return failure("invalid", "the memory is not waiting for confirmation")
      return commit({ file: entry.file, id: entry.item.id, title: entry.item.title, scope: entry.item.scope, state: "active", body: entry.body })
    },
    render,
    contextFile: (projectKey: string) => path.join(deps.contextDir(), memoryContextFileName(projectKey)),
  }
}

export type MemoryStore = ReturnType<typeof createMemoryStore>
