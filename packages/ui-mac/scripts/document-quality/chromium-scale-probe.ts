// One-time probe (plan 切片八「AC-04/05/06/12 实测」): the product's documentChromium renders one HTML page and one design canvas in
// never-shown offscreen windows of the windowless host copy, and records whether the page PNGs come out at CSS size on this display.
//   bun build scripts/document-quality/chromium-scale-probe.ts --target=node --format=cjs --external electron --outfile <dir>/probe.cjs
//   PROBE_DIR=<dir> PROBE_OUT=result.json <evidence>/host/Electron.app/Contents/MacOS/Electron <dir>/probe.cjs
import { app, screen } from "electron"
import { createHash } from "node:crypto"
import { mkdirSync, readFileSync, writeFileSync, realpathSync } from "node:fs"
import { join } from "node:path"
import { documentChromium } from "../../src/main/document-chromium"
const here = process.env.PROBE_DIR!
// The probe's HOME has no login keychain: a mock keychain keeps Chromium from asking macOS (and showing a dialog).
app.commandLine.appendSwitch("use-mock-keychain")
app.setPath("userData", join(here, "userData"))
app.dock?.hide()
app.on("window-all-closed", () => {})
app.whenReady().then(async () => {
  const workspace = join(here, "workspace")
  mkdirSync(join(workspace, ".document-output"), { recursive: true })
  const directory = realpathSync(workspace)
  const page = join(directory, "page.html")
  writeFileSync(page, "<!doctype html><html><body style='margin:0;width:800px;height:1500px;background:#fff'><h1>测试 2x</h1></body></html>")
  const poster = join(directory, "poster.html")
  writeFileSync(poster, "<!doctype html><html><body style='margin:0'><canvas width='600' height='900'></canvas><h1 style='position:absolute;top:0'>海报</h1></body></html>")
  const digest = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex")
  const caller = { location: { directory }, sessionID: "ses_probe" } as never
  const result: Record<string, unknown> = { scaleFactors: screen.getAllDisplays().map((display) => display.scaleFactor) }
  for (const [kind, path, extra] of [["html", page, { viewport: { width: 800, height: 600 } }], ["design", poster, { outputPath: join(directory, "poster.png") }]] as const) {
    const checkId = "probe-" + kind
    const rendered = await documentChromium({ caller, checkId, revision: 0, request: { kind, path, ...extra } as never, sourceSha256: digest(path) }).catch((error) => ({ status: "threw", detail: String(error) }))
    result[kind] = rendered.status === "rendered" ? { status: "rendered", pages: (rendered as any).receipt.pages.map((p: any) => [p.width, p.height]) } : rendered
  }
  writeFileSync(join(here, process.env.PROBE_OUT!), JSON.stringify(result, null, 1))
  app.exit(0)
})
