// 把同一页的四张截图拼成一张:左正式版、右原生端,上浅色、下深色。平时经 `bun scripts/native-package/shot.ts sheet …`。
// 运行:`bun test-visual/released/sheet.ts <out.png> <页名> <正式版浅色> <原生端浅色> <正式版深色> <原生端深色>`。
import { readFileSync } from "node:fs"
import { launch } from "./browser"

const [out, page, ...pictures] = process.argv.slice(2)
if (!out || !page || pictures.length !== 4) {
  console.error("usage: sheet.ts <out.png> <page> <released light> <native light> <released dark> <native dark>")
  process.exit(2)
}
const names = ["正式版 · 浅色", "原生端 · 浅色", "正式版 · 深色", "原生端 · 深色"]
const cells = pictures.map((file, at) => `<figure><figcaption>${page} · ${names[at]}</figcaption><img src="data:image/png;base64,${readFileSync(file).toString("base64")}"></figure>`)
const browser = await launch()
try {
  const view = await browser.newPage({ viewport: { width: 2624, height: 1000 } })
  await view.setContent(`<style>
    body { margin: 0; padding: 16px; display: grid; grid-template-columns: 1280px 1280px; gap: 24px 32px; background: #808080; font: 600 20px system-ui, -apple-system, "PingFang SC", sans-serif; color: #fff }
    figure { margin: 0 } figcaption { padding: 4px 0 8px } img { display: block; width: 1280px }
  </style>${cells.join("")}`)
  await view.evaluate(() => Promise.all([...document.images].map((image) => image.decode())))
  await view.screenshot({ path: out, fullPage: true })
  console.log(out)
} finally {
  await browser.close()
}
