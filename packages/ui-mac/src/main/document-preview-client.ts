// #1964 design §4.12 —— main 侧对 ext 预览转换 RPC 的客户端。
//
// 与 tool-policy-client 同一形态:sidecar 地址与 Basic 凭据住在 main 的 serverReady,
// `POST /api/rpc/codepuppy.document-preview/convertPdf`,请求体 `{ input }`、成功体 `{ output }`。
// 回执原样交回调用方(rail-preview-host 的 cacheConverted)再校验 —— 这里不信任,也不解释。
import { DOCUMENT_PREVIEW_RPC, type ConvertPdfInput } from "../../../util/src/codepuppy-document"
import { fetchPluginRpc } from "../shared/engine-plugins-loaded"

export type DocumentPreviewServerInfo = { url: string; username: string | null; password: string | null }

export const documentPreviewRpcRoute = `/api/rpc/${DOCUMENT_PREVIEW_RPC.id}/${DOCUMENT_PREVIEW_RPC.methods.convertPdf}`

function authorization(server: DocumentPreviewServerInfo): Record<string, string> {
  if (!server.username && !server.password) return {}
  return { Authorization: `Basic ${Buffer.from(`${server.username ?? ""}:${server.password ?? ""}`).toString("base64")}` }
}

/** 转换失败(引擎没起来、RPC 未接线、非 200、超时、取消)一律抛出;成功时交回 `output`,由调用方校验。 */
export function createDocumentPreviewClient(deps: {
  awaitServer: () => Promise<DocumentPreviewServerInfo>
  fetch?: typeof fetch
}) {
  const doFetch = deps.fetch ?? fetch
  return async (input: ConvertPdfInput, directory: string, signal: AbortSignal): Promise<unknown> => {
    const server = await deps.awaitServer()
    if (!server?.url) throw new Error("engine unavailable")
    const response = await fetchPluginRpc(doFetch, new URL(documentPreviewRpcRoute, server.url), {
      method: "POST",
      headers: {
        ...authorization(server),
        // 引擎侧 location 中间件对这个头做 decodeURIComponent;非 ASCII 路径必须先 encode。
        "x-opencode-directory": encodeURIComponent(directory),
        accept: "application/json",
        "content-type": "application/json",
      },
      body: JSON.stringify({ input }),
      signal,
    })
    if (!response.ok) throw new Error(`preview conversion request failed (HTTP ${response.status})`)
    const body = (await response.json()) as { output?: unknown }
    return body?.output
  }
}
