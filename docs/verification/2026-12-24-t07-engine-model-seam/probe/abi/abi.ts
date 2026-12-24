// T07: builds lib.rs against packages/ai-rs outside the repository, offline and with upstream's lock file, loads it into the
// standalone Node 24 and runs one step there.   bun …/probe/abi/abi.ts [out.json]
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { join, resolve } from "node:path"

const repo = resolve(import.meta.dir, "../../../../..")
const node = process.env.NODE24 ?? join(homedir(), ".cache/cp-native-u30/node24/bin/node")
const rust = join(repo, "packages/ai-rs")
const work = mkdtempSync(join(realpathSync(tmpdir()), "t07-abi-"))
const run = (command: string, ...args: string[]) => {
  const done = spawnSync(command, args, { cwd: work, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 })
  assert.equal(done.status, 0, command + " " + args.join(" ") + "\n" + done.stderr)
  return done.stdout
}
try {
  mkdirSync(join(work, "src"))
  copyFileSync(join(import.meta.dir, "lib.rs"), join(work, "src/lib.rs"))
  copyFileSync(join(rust, "Cargo.lock"), join(work, "Cargo.lock"))
  writeFileSync(join(work, "Cargo.toml"), `[package]
name = "t07-abi"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
crate-type = ["cdylib"]

[dependencies]
opencode-ai = { path = ${JSON.stringify(join(rust, "crates/opencode-ai"))}, default-features = false, features = ["openai-compatible"] }
bytes = "1"
futures-util = { version = "0.3", default-features = false, features = ["std"] }
serde_json = "1"

[workspace]
`)
  writeFileSync(join(work, "build.rs"), `fn main() { if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") { println!("cargo:rustc-cdylib-link-arg=-Wl,-undefined,dynamic_lookup"); } }\n`)
  run("cargo", "build", "--quiet", "--offline")
  const target = process.env.CARGO_TARGET_DIR ?? join(work, "target")
  copyFileSync(join(target, "debug/libt07_abi.dylib"), join(work, "t07.node"))
  // A real answer of a provider (packages/ai/test/fixtures/recordings).
  const origin = "packages/ai/test/fixtures/recordings/deepinfra-chat/deepinfra-llama-3-3-70b-text.json"
  const { response } = JSON.parse(readFileSync(join(repo, origin), "utf8")).interactions[0]
  writeFileSync(join(work, "answer.txt"), response.body)
  const said = run(node, "-e", `const m = require(${JSON.stringify(join(work, "t07.node"))}); const body = require("fs").readFileSync("answer.txt", "utf8");
    console.log(JSON.stringify({ node: process.versions.node, napi: process.versions.napi, request: JSON.parse(m.step("http://provider.invalid/v1")), answered: JSON.parse(m.step("http://provider.invalid/v1", body)) }))`)
  const { answered, request, ...versions } = JSON.parse(said)
  const text = answered.events.filter((event: any) => event.type === "text-delta").map((event: any) => event.text).join("")
  assert.equal(text, "Hello!")
  assert.equal(answered.events.at(-1).type, "finish")
  const linked = run("cargo", "tree", "--offline", "--edges", "normal", "--prefix", "none").split("\n").map((line) => line.split(" ")[0]!)
  const evidence = {
    schema: 1, task: "T07", ...versions, module: "raw Node-API, no binding crate",
    askedToSend: request, events: answered.events.map((event: any) => event.type), text, answer: origin + "#0",
    httpClientsLinked: ["reqwest", "hyper", "rustls", "tokio-tungstenite", "native-tls"].filter((name) => linked.includes(name)),
  }
  assert.deepEqual(evidence.httpClientsLinked, [])
  if (process.argv[2]) writeFileSync(process.argv[2], JSON.stringify(evidence, null, 2) + "\n")
  console.log(JSON.stringify(evidence, null, 1))
} finally {
  rmSync(work, { recursive: true, force: true })
}
