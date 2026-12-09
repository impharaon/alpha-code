// REQ-074: the connectivity probe must hit the SAME URL the runtime SDK will hit, or a passing
// test stops predicting a working session (the zhipuai regression: probe joined /v1/messages while
// "@ai-sdk/anthropic" joins /messages onto a baseURL that itself carries /v1). Convention locked
// here: baseURL includes /v1; probe appends /messages (anthropic) or /chat/completions (openai).

import { afterEach, describe, expect, test } from "bun:test"
import { testProvider, testSavedProvider } from "./provider-test"

const realFetch = globalThis.fetch

function stubFetch(status = 200) {
  const calls: { url: string; headers: Record<string, string> }[] = []
  globalThis.fetch = (async (url: any, init: any) => {
    calls.push({ url: String(url), headers: init?.headers ?? {} })
    return new Response(status === 200 ? "{}" : "err", { status })
  }) as typeof fetch
  return calls
}

afterEach(() => {
  globalThis.fetch = realFetch
})

describe("provider probe URL joining matches the runtime SDKs", () => {
  test("anthropic compat appends /messages (baseURL already carries /v1)", async () => {
    const calls = stubFetch()
    const r = await testProvider({
      compat: "anthropic",
      baseURL: "https://open.bigmodel.cn/api/anthropic/v1",
      apiKey: "sk-x",
      model: "glm-5.2",
    })
    expect(r.ok).toBe(true)
    expect(calls[0].url).toBe("https://open.bigmodel.cn/api/anthropic/v1/messages")
    expect(calls[0].headers["x-api-key"]).toBe("sk-x")
    expect(calls[0].headers["anthropic-version"]).toBeDefined()
  })

  test("openai compat appends /chat/completions", async () => {
    const calls = stubFetch()
    const r = await testProvider({
      compat: "openai",
      baseURL: "https://api.deepseek.com/v1",
      apiKey: "sk-y",
      model: "deepseek-v4-flash",
    })
    expect(r.ok).toBe(true)
    expect(calls[0].url).toBe("https://api.deepseek.com/v1/chat/completions")
    expect(calls[0].headers["authorization"]).toBe("Bearer sk-y")
  })

  test("trailing slashes on baseURL are normalized before joining", async () => {
    const calls = stubFetch()
    await testProvider({ compat: "anthropic", baseURL: "https://x.example/v1/", apiKey: "k", model: "m" })
    expect(calls[0].url).toBe("https://x.example/v1/messages")
  })

  test("a non-2xx answer surfaces status + body snippet (no silent success)", async () => {
    stubFetch(401)
    const r = await testProvider({ compat: "openai", baseURL: "https://x.example/v1", apiKey: "k", model: "m" })
    expect(r.ok).toBe(false)
    if (!r.ok) expect(r.reason).toContain("401")
  })
})

// 设置页每行「测试」:渲染层只给 id 与模型名;地址只取 main 的适配器表 / 自定义节点真源,密钥只取已保存的那一份。
describe("testSavedProvider resolves address and key in main, never from the caller", () => {
  const source = {
    adapter: (id: string) => (id === "anthropic" ? { compat: "anthropic" as const, baseURL: "https://api.anthropic.com/v1", keyEnv: "ANTHROPIC_API_KEY" } : undefined),
    custom: (id: string) => (id === "corp" ? { compat: "openai" as const, baseURL: "https://llm.corp.example/v1", models: ["qwen"] } : undefined),
    storedKey: (id: string) => (id === "corp" ? "sk-corp" : undefined),
    env: (name: string) => (name === "ANTHROPIC_API_KEY" ? "sk-env" : undefined),
  }

  test("catalog provider: adapter address + env key; custom provider: truth-file address + stored key + its first model", async () => {
    const calls = stubFetch()
    expect(await testSavedProvider("anthropic", "claude", source)).toMatchObject({ ok: true })
    expect(calls[0]!.url).toBe("https://api.anthropic.com/v1/messages")
    expect(calls[0]!.headers["x-api-key"]).toBe("sk-env")
    expect(await testSavedProvider("corp", "", source)).toMatchObject({ ok: true })
    expect(calls[1]!.url).toBe("https://llm.corp.example/v1/chat/completions")
    expect(calls[1]!.headers["authorization"]).toBe("Bearer sk-corp")
  })

  test("unknown id or no saved key: no request leaves the machine", async () => {
    const calls = stubFetch()
    expect(await testSavedProvider("evil", "m", source)).toEqual({ ok: false, reason: "找不到这个服务商" })
    expect(await testSavedProvider("anthropic", "m", { ...source, env: () => undefined })).toEqual({ ok: false, reason: "还没有保存密钥" })
    expect(calls).toEqual([])
  })
})
