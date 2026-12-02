import { session as electronSession, WebContentsView, type BrowserWindow } from "electron"
import { MCP_APP_SCHEME } from "../shared/mcp-app"
import { mcpAppDocumentCsp, mcpAppShellCsp, type McpAppCarrier } from "./mcp-app-host"
import { hardenPreviewContents, hardenPreviewSession } from "./preview-isolation"

// Real carrier for createMcpAppHost: one WebContentsView per view on a non-persistent random partition.
export function createElectronMcpAppCarrier(input: { window: () => BrowserWindow | undefined; packaged: boolean }): McpAppCarrier {
  const views = new Map<string, { view: WebContentsView; partition: Electron.Session }>()
  return {
    async open({ viewId, policy, html, blocked }) {
      const win = input.window()
      if (!win) throw new Error("No window")
      // No `persist:` prefix: nothing survives close; cache disabled.
      const partition = electronSession.fromPartition(`mcp-app-${viewId}`, { cache: false })
      hardenPreviewSession(partition, { kind: "mcp-app", scheme: MCP_APP_SCHEME, packaged: input.packaged, network: policy, blocked })
      const headers = (csp: string) => ({ "content-type": "text/html; charset=utf-8", "content-security-policy": csp, "referrer-policy": "no-referrer" })
      const shell = `<!doctype html><meta charset="utf-8"><style>html,body,iframe{margin:0;border:0;width:100%;height:100%}</style>` +
        `<iframe src="${policy.appOrigin}/" sandbox="allow-scripts allow-same-origin"></iframe>`
      partition.protocol.handle(MCP_APP_SCHEME, (request) => {
        const url = new URL(request.url)
        if (url.pathname === "/" && url.origin === policy.shellOrigin) return new Response(shell, { headers: headers(mcpAppShellCsp(policy.appOrigin)) })
        if (url.pathname === "/" && url.origin === policy.appOrigin) return new Response(html, { headers: headers(mcpAppDocumentCsp(policy)) })
        return new Response(null, { status: 404 })
      })
      const view = new WebContentsView({ webPreferences: {
        session: partition, sandbox: true, contextIsolation: true, nodeIntegration: false, nodeIntegrationInWorker: false,
        nodeIntegrationInSubFrames: false, webviewTag: false, plugins: false,
      } })
      hardenPreviewContents(view.webContents, "mcp-app", policy)
      // No HTTP auth and no client certificate is ever answered from this view.
      view.webContents.on("login", (event) => event.preventDefault())
      view.webContents.on("select-client-certificate", (event) => event.preventDefault())
      views.set(viewId, { view, partition })
      win.contentView.addChildView(view)
      await view.webContents.loadURL(`${policy.shellOrigin}/`)
    },
    setBounds(viewId, bounds) {
      views.get(viewId)?.view.setBounds(bounds)
    },
    async close(viewId) {
      const entry = views.get(viewId)
      if (!entry) return
      views.delete(viewId)
      entry.view.webContents.close()
      for (const win of [input.window()]) win?.contentView.removeChildView(entry.view)
      entry.partition.protocol.unhandle(MCP_APP_SCHEME)
      await entry.partition.clearStorageData()
    },
  }
}
