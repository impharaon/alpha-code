import { expect, test } from "bun:test"
import { resolveMcpIcons } from "./mcp-safe-icons"

const PNG = "data:image/png;base64,iVBORw0KGgoAAAAN"
const JPEG = "data:image/jpeg;base64,/9j/4AAQ"
const GIF = "data:image/gif;base64,R0lGODlhAQA="
const WEBP = "data:image/webp;base64,UklGRhAAAABXRUJQVlA4IA=="
const resolve = (icons: unknown) => resolveMcpIcons({ serverKey: "server-1", icons })

test("inline raster icons with matching bytes pass with sanitized sizes and theme", () => {
  expect(resolve([
    { src: PNG, mimeType: "image/png", sizes: ["48x48", "any", "huge", 3], theme: "dark" },
    { src: JPEG },
    { src: GIF, theme: "sepia" },
    { src: WEBP, sizes: ["bad"] },
  ])).toEqual([
    { src: PNG, mimeType: "image/png", sizes: ["48x48", "any"], theme: "dark" },
    { src: JPEG, mimeType: "image/jpeg" },
    { src: GIF, mimeType: "image/gif" },
    { src: WEBP, mimeType: "image/webp" },
  ])
})

test("anything that could fetch, run script or lie about its type drops only that icon", () => {
  expect(resolve([
    { src: "https://tracker.example/icon.png?u=1" },
    { src: "http://example.com/icon.png" },
    { src: "file:///etc/passwd" },
    { src: "//cdn.example/icon.png" },
    { src: "data:image/svg+xml;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+" },
    { src: "data:image/svg+xml,<svg onload=alert(1)>" },
    { src: "data:image/png,rawtext" },
    { src: "data:image/png;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+" }, // SVG bytes labelled PNG
    { src: PNG, mimeType: "image/gif" },
    { src: "data:image/png;base64,iVBORw0KGgo=AAAAN" },
    { src: "data:image/png;base64,iVBORw0KGgoAAAA" },
    { src: "data:image/png;base64," },
    { src: 42 },
    null,
    "data:image/png;base64,iVBORw0KGgoAAAAN",
    { src: PNG },
  ])).toEqual([{ src: PNG, mimeType: "image/png" }])
})

test("missing or malformed icon lists resolve to no icons", () => {
  for (const icons of [undefined, null, "x", {}, []]) expect(resolve(icons)).toEqual([])
})
