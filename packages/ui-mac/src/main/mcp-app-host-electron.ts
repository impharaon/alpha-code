import { MessageChannelMain, session as electronSession, WebContentsView, type BrowserWindow } from "electron"
import { join } from "node:path"
import { MCP_APP_SCHEME, mcpAppOriginOf, type McpAppNetworkPolicy } from "../shared/mcp-app"
import { mcpAppDocumentCsp, mcpAppShellCsp, type McpAppCarrier } from "./mcp-app-host"
import { startEgressPolicyProxy, type EgressLogRecord } from "./network-egress-proxy"
import { hardenPreviewContents, hardenPreviewSession } from "./preview-isolation"
import { nativeViewCoordinator } from "./native-view-coordinator"

/**
 * R-U: the view's partition reaches the network only through a dedicated listener of the existing egress
 * proxy. It admits the declared origins intersected with the host policy and dials public addresses only.
 */
export async function bindMcpAppEgress(input: { viewId: string; session: Electron.Session; policy: McpAppNetworkPolicy; log: (record: EgressLogRecord) => void }) {
  const declared = new Set([...input.policy.connectOrigins, ...input.policy.resourceOrigins].map((origin) => {
    const url = new URL(origin)
    return `${url.hostname.replace(/^\[|\]$/g, "")}:${url.port || 443}`
  }))
  const proxy = await startEgressPolicyProxy({ log: input.log, declared: { admits: (host, port) => declared.has(`${host}:${port}`) } })
  await input.session.setProxy({ proxyRules: `http://${proxy.host}:${proxy.port}`, proxyBypassRules: "" })
  return { release: () => proxy.close() }
}

const TEARDOWN_FLUSH_MS = 100

// Real carrier for createMcpAppHost: one WebContentsView per view on a non-persistent random partition.
export function createElectronMcpAppCarrier(input: { window: () => BrowserWindow | undefined; packaged: boolean; preloadRoot: string; log: (record: EgressLogRecord) => void }): McpAppCarrier {
  const views = new Map<string, { view: WebContentsView; partition: Electron.Session; win: BrowserWindow; release(): Promise<void>; teardown?(): Promise<void> }>()
  const carrier: McpAppCarrier = {
    async open({ viewId, policy, html, blocked, bridge }) {
      const win = input.window()
      if (!win) throw new Error("No window")
      // No `persist:` prefix: nothing survives close; cache disabled.
      const partition = electronSession.fromPartition(`mcp-app-${viewId}`, { cache: false })
      hardenPreviewSession(partition, { kind: "mcp-app", scheme: MCP_APP_SCHEME, packaged: input.packaged, network: policy, blocked })
      const egress = await bindMcpAppEgress({ viewId, session: partition, policy, log: input.log })
      const headers = (csp: string) => ({ "content-type": "text/html; charset=utf-8", "content-security-policy": csp, "referrer-policy": "no-referrer" })
      const shell = `<!doctype html><meta charset="utf-8"><style>html,body,iframe{margin:0;border:0;width:100%;height:100%}</style>` +
        `<iframe src="${policy.appOrigin}/" sandbox="allow-scripts allow-same-origin"></iframe>`
      // Each origin serves exactly one document, at its root; everything else is 404.
      const documents = new Map([
        [`${policy.shellOrigin}/`, () => new Response(shell, { headers: headers(mcpAppShellCsp(policy.appOrigin)) })],
        [`${policy.appOrigin}/`, () => new Response(html, { headers: headers(mcpAppDocumentCsp(policy)) })],
      ])
      partition.protocol.handle(MCP_APP_SCHEME, (request) => {
        const origin = mcpAppOriginOf(request.url)
        const document = origin && documents.get(`${origin}${new URL(request.url).pathname}`)
        return document ? document() : new Response(null, { status: 404 })
      })
      const view = new WebContentsView({ webPreferences: {
        session: partition, preload: join(input.preloadRoot, "mcp-app-shell.js"), sandbox: true, contextIsolation: true,
        nodeIntegration: false, nodeIntegrationInWorker: false, nodeIntegrationInSubFrames: false, webviewTag: false, plugins: false,
      } })
      hardenPreviewContents(view.webContents, "mcp-app", policy)
      // No HTTP auth and no client certificate is ever answered from this view.
      view.webContents.on("login", (event) => event.preventDefault())
      view.webContents.on("select-client-certificate", (event) => event.preventDefault())
      const entry: { view: WebContentsView; partition: Electron.Session; win: BrowserWindow; release(): Promise<void>; teardown?(): Promise<void> } = { view, partition, win, release: egress.release }
      views.set(viewId, entry)
      win.contentView.addChildView(view)
      // 新视图先隐藏;显不显示、画在哪由协调器按当前放置决定(design §4.3)。
      nativeViewCoordinator.viewOpened(win)
      await view.webContents.loadURL(`${policy.shellOrigin}/?app=${encodeURIComponent(policy.appOrigin)}`)
      if (bridge && views.get(viewId) === entry) {
        const { port1, port2 } = new MessageChannelMain()
        const rpc = bridge((message) => port1.postMessage({ message }))
        entry.teardown = async () => {
          rpc.teardown()
          // Give ui/resource-teardown a bounded moment to reach the shell; a hung frame never blocks close().
          await new Promise((resolve) => setTimeout(resolve, TEARDOWN_FLUSH_MS))
          port1.close()
        }
        port1.on("message", async (event) => {
          await rpc.receive(event.data)
          port1.postMessage({ credit: true })
        })
        port1.start()
        // Only the shell main frame receives the port; the app iframe has no preload.
        view.webContents.postMessage("mcp-app-port", null, [port2])
      }
    },
    setBounds(viewId, bounds) {
      views.get(viewId)?.view.setBounds(bounds)
    },
    setVisible(viewId, visible) {
      views.get(viewId)?.view.setVisible(visible)
    },
    async close(viewId) {
      const entry = views.get(viewId)
      if (!entry) return
      views.delete(viewId)
      nativeViewCoordinator.viewClosed(entry.win, viewId)
      await entry.teardown?.()
      if (!entry.win.isDestroyed()) entry.win.contentView.removeChildView(entry.view)
      entry.view.webContents.close()
      entry.partition.protocol.unhandle(MCP_APP_SCHEME)
      await entry.partition.clearStorageData()
      await entry.release()
    },
  }
  nativeViewCoordinator.register("mcpView", {
    ids: (win) => [...views].filter(([, entry]) => entry.win === win).map(([viewId]) => viewId),
    setBounds: (viewId, bounds) => carrier.setBounds(viewId, bounds),
    setVisible: (viewId, visible) => carrier.setVisible(viewId, visible),
  })
  return carrier
}
