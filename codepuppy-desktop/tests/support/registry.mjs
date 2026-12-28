// The registries a user installs from, on this computer: every package is made as it is asked for, and what its name
// says is what it does. The registries of npm and yarn answer behind TLS on the first port this prints; the second one is
// the proxy a program of the user reaches it through, whatever host it asks for.
import { createHash } from "node:crypto"
import { appendFileSync, existsSync, readFileSync } from "node:fs"
import { createServer as createProxy } from "node:http"
import { createServer } from "node:https"
import { connect } from "node:net"
import { gzipSync } from "node:zlib"

const [heard, unplugged, key, cert] = process.argv.slice(2)
const addon = new URL("addon.js", import.meta.url)

/** One file of a tar archive. */
function entry(name, content, mode) {
  const head = Buffer.alloc(512)
  const put = (text, at) => head.write(text, at, "latin1")
  const octal = (value, length) => `${value.toString(8).padStart(length - 1, "0")}\0`
  put(name, 0)
  put(octal(mode, 8), 100)
  put(octal(0, 8), 108)
  put(octal(0, 8), 116)
  put(octal(content.length, 12), 124)
  put(octal(1_700_000_000, 12), 136)
  put("        ", 148)
  put("0", 156)
  put("ustar\0" + "00", 257)
  put(octal(head.reduce((sum, byte) => sum + byte, 0), 7) + " ", 148)
  return Buffer.concat([head, content, Buffer.alloc((512 - (content.length % 512)) % 512)])
}

/** `cp-<name>` brings one program of that name, which says which one it is. That of `cp-addon` does what an add-on does. */
function described(name) {
  const own = { name, version: "1.0.0", description: "Made for a test", license: "MIT" }
  if (!name.includes("lib")) own.bin = { [name.replace(/^@.*\//, "")]: "run.js" }
  // It has a page of its own in the manual, as npm itself and many a tool do.
  if (name.includes("manual")) own.man = ["./tool.1"]
  if (name.includes("broken")) own.scripts = { postinstall: "echo 'there is no compiler on this computer' >&2; exit 7" }
  if (name.includes("stays")) own.scripts = { postinstall: "sleep 86123" }
  return own
}

function archive(name) {
  const file = (path, text, mode = 0o644) => entry(`package/${path}`, Buffer.from(text), mode)
  return gzipSync(Buffer.concat([
    file("package.json", JSON.stringify(described(name))),
    file("run.js", name === "cp-addon" ? readFileSync(addon) : `#!/usr/bin/env node\nconsole.log("${name} 1.0.0")\n`, 0o755),
    file("tool.1", ".TH TOOL 1\n"),
    Buffer.alloc(1024),
  ]))
}

function answer(request, response) {
  const path = decodeURIComponent(new URL(request.url, "https://registry.npmjs.org").pathname)
  appendFileSync(heard, `${request.method} ${path}\n`)
  const say = (status, type, body) => response.writeHead(status, { "Content-Type": type, "Content-Length": body.length }).end(body)
  const json = (status, value) => say(status, "application/json", Buffer.from(JSON.stringify(value)))
  const name = path.slice(1).split("/-/")[0]
  if (!/^(@[a-z]+\/)?cp-[a-z-]+$/.test(name) || name.includes("unknown")) return json(404, { error: "Not found" })
  const packed = archive(name)
  if (path.endsWith(".tgz")) return say(200, "application/octet-stream", packed)
  const dist = {
    tarball: `https://registry.npmjs.org/${name}/-/${name.replace(/^@.*\//, "")}-1.0.0.tgz`,
    integrity: `sha512-${createHash("sha512").update(packed).digest("base64")}`,
    shasum: createHash("sha1").update(packed).digest("hex"),
  }
  json(200, {
    name,
    "dist-tags": { latest: "1.0.0" },
    versions: { "1.0.0": { ...described(name), dist } },
    time: { created: "2024-01-01T00:00:00.000Z", modified: "2024-01-01T00:00:00.000Z", "1.0.0": "2024-01-01T00:00:00.000Z" },
  })
}

const registry = createServer({ key: readFileSync(key), cert: readFileSync(cert) }, answer)
// Nothing gets through while the file is there.
registry.on("connection", (socket) => existsSync(unplugged) && socket.destroy())
registry.on("tlsClientError", () => {})
const proxy = createProxy((_, response) => response.writeHead(403).end())
proxy.on("connect", (request, client, early) => {
  appendFileSync(heard, `CONNECT ${request.url}\n`)
  const far = connect(registry.address().port, "127.0.0.1", () => {
    client.write("HTTP/1.1 200 Connected\r\n\r\n")
    far.write(early)
    client.pipe(far).pipe(client)
  })
  const end = () => (client.destroy(), far.destroy())
  client.on("error", end).on("close", end)
  far.on("error", end).on("close", end)
})
registry.listen(0, "127.0.0.1", () => proxy.listen(0, "127.0.0.1", () => console.log(registry.address().port, proxy.address().port)))
