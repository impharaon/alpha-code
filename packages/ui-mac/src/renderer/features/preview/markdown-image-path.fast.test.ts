// 「Markdown 相对图片只读项目里的文件」那道闸(0.3.7 #file-preview-md):越出项目根、带协议、绝对路径、编码绕行都必须落空。
import { expect, test } from "bun:test"
import { resolveMarkdownImage } from "./markdown-image-path"

const DOC = "docs/report.md"

test("项目里的相对图片按 Markdown 所在目录解析;查询串、锚点去掉;百分号转义还原", () => {
  expect(resolveMarkdownImage(DOC, "./assets/a.png")).toBe("docs/assets/a.png")
  expect(resolveMarkdownImage(DOC, "assets/a.png?v=2#top")).toBe("docs/assets/a.png")
  expect(resolveMarkdownImage(DOC, "../img/a.png")).toBe("img/a.png")
  expect(resolveMarkdownImage(DOC, "assets/../b.png")).toBe("docs/b.png")
  expect(resolveMarkdownImage(DOC, "a%20b.png")).toBe("docs/a b.png")
  expect(resolveMarkdownImage(DOC, "assets\\c.png"), "反斜杠按目录分隔").toBe("docs/assets/c.png")
  expect(resolveMarkdownImage("README.md", "shot.png"), "根目录下的 Markdown").toBe("shot.png")
})

test("越出项目根:直接写、百分号编码、反斜杠、混在中间的 .. 都落空", () => {
  for (const src of [
    "../../a.png",
    "../../../etc/passwd",
    "assets/../../../a.png",
    "%2e%2e/%2e%2e/a.png",
    "%2E%2E%2F%2E%2E%2Fa.png",
    "..%2f..%2fa.png",
    "..\\..\\a.png",
    "..%5c..%5ca.png",
  ])
    expect(resolveMarkdownImage(DOC, src), src).toBeUndefined()
  expect(resolveMarkdownImage("README.md", "../a.png"), "根目录再往上").toBeUndefined()
})

test("绝对路径与带协议的地址落空(本机文件、网络、data / javascript、Windows 盘符与 UNC)", () => {
  for (const src of [
    "/etc/passwd",
    "%2fetc%2fpasswd",
    "file:///etc/passwd",
    "file:a.png",
    "http://tracker.example/pixel.png",
    "https://example.com/a.png",
    "data:image/png;base64,AAAA",
    "javascript:alert(1)",
    "C:\\Windows\\a.png",
    "c:/a.png",
    "\\\\server\\share\\a.png",
    "//example.com/a.png",
  ])
    expect(resolveMarkdownImage(DOC, src), src).toBeUndefined()
})

test("坏转义、控制字符、空地址与指向目录的地址落空", () => {
  for (const src of ["%E0%A4%A", "a%00.png", "a\u0007.png", "", "./", ".", "..", "assets/", "%2e"]) expect(resolveMarkdownImage(DOC, src), JSON.stringify(src)).toBeUndefined()
})
