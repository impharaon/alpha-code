// Provider connectivity probe (main process). Sends ONE minimal (max_tokens:1) chat request to the
// gateway with the user's key to verify "reachable + authenticated + model exists" before persisting
// (decided 2026-06-27: 1-token chat, not just /models). The key stays in the main process — the
// renderer only gets {ok, ms} or {ok:false, reason}. No opencode internals (ADR-006): global fetch.

import type { ProviderTestInput, ProviderTestResult } from "../../../ext/host/shared/codepuppy-model-types"

const TIMEOUT_MS = 12_000

function joinUrl(base: string, suffix: string): string {
  return base.replace(/\/+$/, "") + suffix
}

export async function testProvider(input: ProviderTestInput): Promise<ProviderTestResult> {
  const { compat, baseURL, apiKey, model } = input
  if (!baseURL || !apiKey || !model) return { ok: false, reason: "缺少 baseURL / key / model" }

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), TIMEOUT_MS)
  const started = Date.now()
  try {
    // URL convention (REQ-074): baseURL always INCLUDES /v1 (matching both SDKs' own defaults), and
    // the probe appends exactly what the runtime SDK appends — anthropic "@ai-sdk/anthropic" does
    // `${baseURL}/messages`, openai-compatible does `${baseURL}/chat/completions`. The probe passing
    // must predict the session working; a diverging join here is how "测试通、会话不通" happened.
    const isAnthropic = compat === "anthropic"
    const url = isAnthropic ? joinUrl(baseURL, "/messages") : joinUrl(baseURL, "/chat/completions")
    const headers: Record<string, string> = { "content-type": "application/json" }
    if (isAnthropic) {
      headers["x-api-key"] = apiKey
      headers["anthropic-version"] = "2023-06-01"
    } else {
      headers["authorization"] = `Bearer ${apiKey}`
    }
    const body = JSON.stringify({
      model,
      max_tokens: 1,
      messages: [{ role: "user", content: "ping" }],
    })
    const res = await fetch(url, { method: "POST", headers, body, signal: controller.signal })
    const ms = Date.now() - started
    if (res.ok) return { ok: true, ms }
    // Reached the gateway but it rejected. Auth/quota/model errors are real failures; surface the
    // status + a short body snippet so the user can fix it (no silent success — [[silent-failure]]).
    let detail = ""
    try {
      detail = (await res.text()).slice(0, 160)
    } catch {
      /* ignore body read errors */
    }
    return { ok: false, reason: `HTTP ${res.status}${detail ? ` · ${detail}` : ""}` }
  } catch (error) {
    if (error instanceof Error && error.name === "AbortError") return { ok: false, reason: "连接超时" }
    return { ok: false, reason: error instanceof Error ? error.message : "连接失败" }
  } finally {
    clearTimeout(timer)
  }
}

/** 测一个**已保存**的服务商:地址与接口类型只取 main 自己的权威(目录适配器表 / 自定义节点真源),密钥只取已保存的那一份。 */
export type SavedProviderSource = {
  adapter: (id: string) => { compat: "openai" | "anthropic"; baseURL: string; keyEnv: string } | undefined
  custom: (id: string) => { compat: "openai" | "anthropic"; baseURL: string; models: readonly string[] } | undefined
  storedKey: (id: string) => string | undefined
  env: (name: string) => string | undefined
}

/**
 * 设置页每行的「测试」:渲染层手里没有密钥,也不能决定把密钥发去哪 —— 只给 id 和要测的模型名,
 * 地址由 main 按 id 查(渲染层传来的地址一律不用),否则一个被攻破的渲染层就能把已保存的密钥送到任意地址。
 */
export async function testSavedProvider(id: string, model: string, source: SavedProviderSource): Promise<ProviderTestResult> {
  const adapter = source.adapter(id)
  const custom = adapter ? undefined : source.custom(id)
  const target = adapter ?? custom
  if (!target) return { ok: false, reason: "找不到这个服务商" }
  const apiKey = source.storedKey(id) ?? (adapter ? source.env(adapter.keyEnv) : undefined)
  if (!apiKey) return { ok: false, reason: "还没有保存密钥" }
  const probeModel = model || custom?.models[0] || ""
  return testProvider({ compat: target.compat, baseURL: target.baseURL, apiKey, model: probeModel })
}
