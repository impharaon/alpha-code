import { ipcMain } from "electron"
import type { MainCloudHttpClient, CloudRequestResult } from "./main-cloud-http-client"

// alpha-web app/api/feedback/route.ts and lib/user-reports.ts own validation and limits.
export type FeedbackSubmission = { category: "ux" | "model" | "other"; body: string; contact?: string | null; sessionRef?: string | null }
export type FeedbackSubmissionResult = CloudRequestResult<{ ok: true }>

export function registerFeedbackIpcHandlers(client: MainCloudHttpClient, web: () => string) {
  ipcMain.handle("feedback-submit", async (_event, input: FeedbackSubmission): Promise<FeedbackSubmissionResult> => {
    try {
      return await client.request({ tokenDomain: "none" }, () => `${web().replace(/\/+$/, "")}/api/feedback`, {
        method: "POST", redirect: "error", headers: { "content-type": "application/json" }, body: JSON.stringify(input),
      }, text => {
        const value: unknown = JSON.parse(text)
        if (value && typeof value === "object" && "ok" in value && value.ok === true) return { ok: true as const }
        throw new Error("invalid feedback response")
      })
    } catch { return { error: "invalid_request" } }
  })
}
