import { afterAll, beforeEach, describe, expect, test } from "bun:test"
import { persistComposerDraft, persistedComposerDraft } from "./composer-draft-persist"

// 渲染进程的 localStorage:同步、字符串键值。这里用一个内存实现顶上(只换存储,不换被测模块)。
const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage")
const store = new Map<string, string>()
Object.defineProperty(globalThis, "localStorage", {
  configurable: true,
  writable: true,
  value: {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => void store.set(key, String(value)),
    removeItem: (key: string) => void store.delete(key),
    clear: () => store.clear(),
  },
})
afterAll(() => {
  if (original) Object.defineProperty(globalThis, "localStorage", original)
  else delete (globalThis as { localStorage?: unknown }).localStorage
})
beforeEach(() => store.clear())

describe("#2018 I-18 未发送草稿的本机留存", () => {
  test("35 个会话各留一份草稿:全部原样读回,最早那份不被挤掉(没有条数上限)", () => {
    for (let index = 1; index <= 35; index += 1) persistComposerDraft(`session-${index}`, `草稿 ${index}`)
    for (let index = 1; index <= 35; index += 1) expect(persistedComposerDraft(`session-${index}`)).toBe(`草稿 ${index}`)
  })

  test("改写覆盖同一份;空文字(发出 / 清空)只删这一份", () => {
    persistComposerDraft("a", "写到一半")
    persistComposerDraft("b", "另一份")
    persistComposerDraft("a", "写完了")
    expect(persistedComposerDraft("a")).toBe("写完了")
    persistComposerDraft("a", "")
    expect(persistedComposerDraft("a")).toBeUndefined()
    expect(persistedComposerDraft("b")).toBe("另一份")
  })

  test("存储里是坏数据:读不出就当没有,写入照常", () => {
    store.set("codepuppy.composer.drafts", "{not json")
    expect(persistedComposerDraft("a")).toBeUndefined()
    persistComposerDraft("a", "新的")
    expect(persistedComposerDraft("a")).toBe("新的")
  })
})
