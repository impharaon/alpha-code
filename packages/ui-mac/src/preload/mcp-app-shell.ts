import { ipcRenderer } from "electron"

// MCP 2026 design §4.5: the trusted shell's only capability is this view's MessagePort.
// The app iframe has no preload; messages are accepted only from that iframe's window at its exact origin,
// forwarded one at a time (single credit), and answered with the exact app origin as targetOrigin.
const appOrigin = new URLSearchParams(location.search).get("app") ?? ""
let port: MessagePort | undefined
const queue: unknown[] = []
let credit = true

function frame() {
  return document.querySelector("iframe")?.contentWindow ?? undefined
}
function pump() {
  if (!port || !credit || !queue.length) return
  credit = false
  port.postMessage(queue.shift())
}

ipcRenderer.once("mcp-app-port", (event) => {
  port = event.ports[0]
  if (!port) return
  port.onmessage = (message: MessageEvent) => {
    const data = message.data as { credit?: true; message?: unknown }
    if (data?.credit) { credit = true; pump() }
    if (data?.message !== undefined) frame()?.postMessage(data.message, appOrigin)
  }
  port.start()
  pump()
})

window.addEventListener("message", (event) => {
  const source = frame()
  if (!appOrigin || !source || event.source !== source || event.origin !== appOrigin) return
  queue.push(event.data)
  pump()
})
