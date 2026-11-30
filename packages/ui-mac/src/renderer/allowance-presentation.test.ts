import { describe, expect, test } from "bun:test"
import {
  allowanceMessageKey,
  allowanceResetDate,
  exhaustedWindowsFromPlan,
  formatAllowanceReset,
  planShowsFiveHourRow,
  platformFailureOf,
  showOverflowAction,
} from "./allowance-presentation"

const allowance = {
  windows: ["7d"],
  reset_at: "2026-12-03T13:30:00.000Z",
  resets_in_min: 90,
  wallet_overflow_enabled: false,
  wallet_overflow_available: true,
  balance_fen: 0,
  top_up_url: "https://codepuppy.cn/wallet",
}

const reason = "预授权拒绝: 本周会员额度已用完 [failure_code=account_allowance_exhausted]"

function openai(body: Record<string, unknown> = {}) {
  return JSON.stringify({ error: { message: reason, code: "account_allowance_exhausted", allowance, ...body } })
}

function anthropic(message = reason, extra: Record<string, unknown> = {}) {
  return JSON.stringify({ type: "error", error: { type: "insufficient_quota", message, allowance, ...extra } })
}

describe("platform 402 failure_code is the same on the OpenAI and Anthropic wires", () => {
  test("error.code, the message mark, and error.allowance each identify allowance exhaustion", () => {
    const expected = {
      code: "account_allowance_exhausted",
      allowance: {
        windows: ["7d"],
        resetAt: "2026-12-03T13:30:00.000Z",
        resetsInMin: 90,
        walletOverflowEnabled: false,
        walletOverflowAvailable: true,
        balanceFen: 0,
        topUpUrl: "https://codepuppy.cn/wallet",
      },
    }
    const carriers = [
      platformFailureOf("Payment Required", openai()),
      platformFailureOf("Payment Required", anthropic()),
      platformFailureOf(openai(), ""),
      platformFailureOf(anthropic(), ""),
      platformFailureOf("Payment Required", anthropic("Payment Required")),
      platformFailureOf("Payment Required", openai().replace(" [failure_code=account_allowance_exhausted]", "")),
    ]
    for (const failure of carriers) expect(failure).toEqual(expected)
    // 尾标单独在 message 里、没有 allowance 对象：仍然是额度用尽，时间改问 summary。
    expect(platformFailureOf(reason, "")).toEqual({ code: "account_allowance_exhausted" })
  })

  test("route_usage_stopped stays a billing pause on both wires and does not become an allowance", () => {
    const stoppedReason = "预授权拒绝: charging is stopped [failure_code=route_usage_stopped]"
    const openaiBody = JSON.stringify({ error: { message: stoppedReason, code: "route_usage_stopped" } })
    const anthropicBody = JSON.stringify({
      type: "error",
      error: { type: "insufficient_quota", message: stoppedReason },
    })
    for (const failure of [
      platformFailureOf("Payment Required", openaiBody),
      platformFailureOf("Payment Required", anthropicBody),
      platformFailureOf(stoppedReason, ""),
      platformFailureOf("Payment Required", openaiBody.replace(" [failure_code=route_usage_stopped]", "")),
    ]) {
      expect(failure.code).toBe("route_usage_stopped")
      expect(failure.allowance).toBeUndefined()
    }
  })

  test("insufficient_quota alone is not a failure code", () => {
    const body = JSON.stringify({ type: "error", error: { type: "insufficient_quota", message: "Payment Required" } })
    expect(platformFailureOf("Payment Required", body)).toEqual({})
  })

  test("5h, 7d, and both windows keep the server's window list", () => {
    const both = anthropic(reason.replace("account_allowance_exhausted", "account_allowance_exhausted"), {})
    const five = JSON.stringify({
      error: {
        message: "预授权拒绝: 5 小时会员额度已用完 [failure_code=account_allowance_exhausted]",
        code: "account_allowance_exhausted",
        allowance: { ...allowance, windows: ["5h"] },
      },
    })
    const pair = JSON.stringify({
      type: "error",
      error: {
        type: "insufficient_quota",
        message: "预授权拒绝: 两窗都尽 [failure_code=account_allowance_exhausted]",
        allowance: { ...allowance, windows: ["5h", "7d"] },
      },
    })
    expect(platformFailureOf("", five).allowance?.windows).toEqual(["5h"])
    expect(platformFailureOf("", pair).allowance?.windows).toEqual(["5h", "7d"])
    expect(platformFailureOf("", both).allowance?.windows).toEqual(["7d"])
  })
})

describe("allowance copy and the PRO 5-hour mirror", () => {
  test("reset_at is formatted in local time", () => {
    const when = new Date("2026-12-03T13:30:00.000Z")
    const pad = (value: number) => String(value).padStart(2, "0")
    expect(formatAllowanceReset(when)).toBe(
      `${pad(when.getMonth() + 1)}月${pad(when.getDate())}日 ${pad(when.getHours())}:${pad(when.getMinutes())}`,
    )
    expect(allowanceResetDate({ resetAt: "2026-12-03T13:30:00.000Z" })?.toISOString()).toBe(when.toISOString())
  })

  test("resetsInMin counts forward from now when reset_at is absent", () => {
    const now = new Date("2026-12-03T10:00:00.000Z")
    expect(allowanceResetDate({ resetsInMin: 180 }, now)?.toISOString()).toBe("2026-12-03T13:00:00.000Z")
  })

  test("message keys name the exhausted window", () => {
    expect(allowanceMessageKey(["7d"], true)).toBe("codepuppy.timeline.turnErrorAllowance7d")
    expect(allowanceMessageKey(["5h"], true)).toBe("codepuppy.timeline.turnErrorAllowance5h")
    expect(allowanceMessageKey(["5h", "7d"], true)).toBe("codepuppy.timeline.turnErrorAllowanceBoth")
    expect(allowanceMessageKey([], false)).toBe("codepuppy.timeline.turnErrorAllowancePlain")
  })

  test("overflow action follows the payload and stays available for an older server", () => {
    expect(showOverflowAction(undefined)).toBe(true)
    expect(showOverflowAction({ windows: ["7d"], walletOverflowAvailable: true, walletOverflowEnabled: false })).toBe(true)
    expect(showOverflowAction({ windows: ["7d"], walletOverflowAvailable: false })).toBe(false)
    expect(showOverflowAction({ windows: ["7d"], walletOverflowEnabled: true })).toBe(false)
  })

  test("a 5-hour window that copies the 7-day window is not its own row", () => {
    const week = { usedCredits: 16000, limitCredits: 16000, resetsInMin: 2400 }
    const five = { usedCredits: 400, limitCredits: 2000, resetsInMin: 40 }
    expect(planShowsFiveHourRow({ window5h: week, window7d: week })).toBe(false)
    expect(planShowsFiveHourRow({ window5h: five, window7d: week })).toBe(true)
  })

  test("summary fallback reports the full window and ignores a mirrored 5-hour copy", () => {
    const week = { usedCredits: 16000, limitCredits: 16000, resetsInMin: 2400 }
    expect(exhaustedWindowsFromPlan({ status: "active", window5h: week, window7d: week })).toEqual({
      windows: ["7d"],
      resetsInMin: 2400,
    })
    const five = { usedCredits: 2000, limitCredits: 2000, resetsInMin: 30 }
    const seven = { usedCredits: 100, limitCredits: 3200, resetsInMin: 4000 }
    expect(exhaustedWindowsFromPlan({ status: "active", window5h: five, window7d: seven })).toEqual({
      windows: ["5h"],
      resetsInMin: 30,
    })
    expect(
      exhaustedWindowsFromPlan({
        status: "active",
        window5h: five,
        window7d: { usedCredits: 3200, limitCredits: 3200, resetsInMin: 4000 },
      })?.resetsInMin,
    ).toBe(4000)
  })
})
