// #1964 design §4.12 —— main → ext 预览转换 RPC 的客户端:路由、凭据、目录头、取消,以及「回执不在这里解释」。
import { expect, test } from "bun:test"
import { createDocumentPreviewClient, documentPreviewRpcRoute } from "./document-preview-client"

const INPUT = { sourcePath: "/w/深度/deck.pptx", sourceSha256: "a".repeat(64), python: "/p/python3", soffice: "/r/soffice" }

function capture(response: () => Response) {
  const requests: Array<{ url: string; init: RequestInit }> = []
  const fetch = (async (url: URL, init: RequestInit) => {
    requests.push({ url: String(url), init })
    return response()
  }) as unknown as typeof globalThis.fetch
  return { requests, fetch }
}

test("POSTs { input } to the plugin RPC route with Basic auth and the encoded directory; returns output untouched", async () => {
  const receipt = { status: "converted", jobRoot: "/j", pdfPath: "/j/x.pdf", pdfSha256: "b".repeat(64), extra: 1 }
  const { requests, fetch } = capture(() => Response.json({ output: receipt }))
  const convert = createDocumentPreviewClient({ awaitServer: async () => ({ url: "http://127.0.0.1:4096", username: "u", password: "p" }), fetch })
  const controller = new AbortController()
  expect(await convert(INPUT, "/w/深度", controller.signal)).toEqual(receipt)
  expect(documentPreviewRpcRoute).toBe("/api/rpc/codepuppy.document-preview/convertPdf")
  expect(requests).toHaveLength(1)
  expect(requests[0]!.url).toBe("http://127.0.0.1:4096/api/rpc/codepuppy.document-preview/convertPdf")
  const headers = requests[0]!.init.headers as Record<string, string>
  expect(headers.Authorization).toBe(`Basic ${Buffer.from("u:p").toString("base64")}`)
  expect(headers["x-opencode-directory"]).toBe(encodeURIComponent("/w/深度"))
  expect(JSON.parse(String(requests[0]!.init.body))).toEqual({ input: INPUT })
  expect(requests[0]!.init.signal).toBe(controller.signal)
})

test("a non-200 answer, an engine that is not up, or a cancelled call all reject", async () => {
  const signal = new AbortController().signal
  const refused = capture(() => new Response(JSON.stringify({ type: "rpc.unavailable" }), { status: 400 }))
  await expect(
    createDocumentPreviewClient({ awaitServer: async () => ({ url: "http://127.0.0.1:1", username: null, password: null }), fetch: refused.fetch })(INPUT, "/w", signal),
  ).rejects.toThrow("HTTP 400")
  expect((refused.requests[0]!.init.headers as Record<string, string>).Authorization).toBeUndefined()
  await expect(createDocumentPreviewClient({ awaitServer: async () => Promise.reject(new Error("engine down")) })(INPUT, "/w", signal)).rejects.toThrow("engine down")
  const cancelled = new AbortController()
  cancelled.abort()
  const aborting = (async (_url: URL, init: RequestInit) => {
    init.signal?.throwIfAborted()
    return Response.json({ output: {} })
  }) as unknown as typeof fetch
  await expect(
    createDocumentPreviewClient({ awaitServer: async () => ({ url: "http://127.0.0.1:1", username: null, password: null }), fetch: aborting })(INPUT, "/w", cancelled.signal),
  ).rejects.toThrow()
})
