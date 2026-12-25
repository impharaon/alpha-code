#!/usr/bin/env bun
// Puts a page of the released client beside the same page of the native one, at the same size, with the same data:
//
//   bun scripts/native-pages/shot.ts released <page|all> <light|dark|both>
//   bun scripts/native-pages/shot.ts native   <page|all> <light|dark|both>
//   bun scripts/native-pages/shot.ts sheet    <page|all>
//
// `SHOT_WIDTH=900` has both draw a window that is as narrow, `SHOT_FONT=18` a client whose font size was set to that; with another
// `CODEPUPPY_SHOTS` the pictures stay apart from the usual ones.
//
// `sheet` puts the pictures the other two made side by side, released left, native right, light above dark. They all lie in
// `CODEPUPPY_SHOTS` or, without it, in `~/.cache/cp-native-u30/shots/pages`, each with a `.txt` that has the place and the size of
// everything drawn, in points, and on the released side its type and colours as well.
//
// Neither side needs a screen, the installed application, its data, a key store or the network. `released` is the renderer of
// `packages/ui-mac` from its own entry in a headless Chromium (`packages/ui-mac/test-visual/released`). `native` is the production
// shell with its real layout over a real engine, drawn by its own renderer without a window (`codepuppy-desktop/tests/scenarios/native_page.rs`).
// So no picture is one of a screen: the title bar's buttons, the edge and shadow of the window and the colours of a display are in none.
// Whether a real window can be seen and used is what `on_screen_t05` is for.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { deflateSync, inflateSync } from "node:zlib"
import { testsLiveIn } from "../test-isolation/home"

const COMPOSER = ["composer", "composer-tiers", "composer-add", "composer-commands", "composer-files"]
const CHAT = ["chat", "chat-working", "chat-answering", "chat-steps", "chat-error", "chat-queue", "chat-question", "chat-long", "chat-narrow"]
/** 定制中心 in its other channels and states: what the catalog has, and with five packages installed. */
const EXTENSIONS = [
  "ext-reached", "ext-skills", "ext-agents", "ext-packages", "ext-search", "ext-no-match", "ext-offer", "ext-offer-package", "ext-cloud",
  "ext-installed", "ext-packages-installed", "ext-skills-installed", "ext-agents-installed", "ext-menu",
  "ext-package", "ext-package-connector", "ext-skill", "ext-agent",
  "ext-builtin-menu", "ext-builtin-text", "ext-builtin-ask", "ext-builtin-changed",
]
const ACCOUNT = ["account", "account-signed-out", "account-used-up", "account-bills", "account-loading", "account-failed", "account-menu"]
// The window of the website's pages about the account. `native_page` has `wallet-sign-in` as well: there the released client shows
// the page of the website that signs in, which is none of ours.
const WALLET = ["wallet-loading", "wallet-failed"]
const AUTOMATIONS = ["automations", "automations-new", "automations-content", "automations-settings"]
const MODELS = ["models", "models-keys", "models-refused", "models-more", "models-add", "models-service", "models-key", "models-failed"]
const SETTINGS = ["settings", "settings-tools", "settings-sites", "settings-appearance", "settings-notifications", "settings-keybinds", "settings-memory", "settings-runtimes", "settings-diagnostics", "settings-problems"]
const OVER = ["chat-menu", "rename", "delete", "search", "search-found", "gone", "zoomed"]
const BESIDE = ["files", "changes", "comments", "terminal", "preview", "code", "block"]
const PAGES = ["home", ...CHAT, ...COMPOSER, "model-picker", "approval", ...SETTINGS, ...ACCOUNT, ...WALLET, ...MODELS, "extensions", ...EXTENSIONS, ...AUTOMATIONS, ...OVER, ...BESIDE]
const LOOKS = ["light", "dark"]
const root = resolve(import.meta.dir, "../..")
const shots = resolve(process.env.CODEPUPPY_SHOTS ?? join(homedir(), ".cache/cp-native-u30/shots/pages"))
const at = (side: string, page: string, look: string) => join(shots, `${page}-${look}-${side}.png`)

const [does, page = "", look = "", ...rest] = process.argv.slice(2)
const pages = page === "all" ? PAGES : PAGES.filter((known) => known === page)
const looks = look === "both" ? LOOKS : LOOKS.filter((known) => known === look)
const isSheet = does === "sheet" && look === ""
if (rest.length || !pages.length || !(isSheet || ((does === "released" || does === "native") && looks.length))) {
  const said = readFileSync(import.meta.path, "utf8").split("\n").slice(1).filter((line, at, lines) => lines.slice(0, at + 1).every((before) => before.startsWith("//")))
  console.error(said.map((line) => line.slice(3)).join("\n") + `\n\npages: ${PAGES.join(" ")}`)
  process.exit(2)
}
mkdirSync(shots, { recursive: true })

/** Runs `command` in `folder`, and ends with it when it fails. */
function run(folder: string, command: string[]) {
  const { exitCode } = Bun.spawnSync(command, { cwd: join(root, folder), stdio: ["ignore", "inherit", "inherit"] })
  if (exitCode !== 0) process.exit(exitCode)
}

/** Rune writes its pictures without compression, sixteen megabytes each. */
function pack(file: string) {
  const png = readFileSync(file)
  const [parts, data] = [[png.subarray(0, 8)], [] as Buffer[]]
  const chunk = (type: string, body: Buffer) => {
    const [length, sum, named] = [Buffer.alloc(4), Buffer.alloc(4), Buffer.concat([Buffer.from(type, "latin1"), body])]
    length.writeUInt32BE(body.length)
    sum.writeUInt32BE(Bun.hash.crc32(named))
    parts.push(length, named, sum)
  }
  for (let from = 8; from < png.length; ) {
    const [length, type] = [png.readUInt32BE(from), png.toString("latin1", from + 4, from + 8)]
    const body = png.subarray(from + 8, from + 8 + length)
    if (type === "IEND") chunk("IDAT", deflateSync(inflateSync(Buffer.concat(data)), { level: 6 }))
    if (type === "IDAT") data.push(body)
    else chunk(type, body)
    from += length + 12
  }
  writeFileSync(file, Buffer.concat(parts))
}

/** The native client is drawn in a home of its own. */
const home = mkdtempSync(join(tmpdir(), "native-page-"))
process.on("exit", () => rmSync(home, { recursive: true, force: true }))

for (const page of pages) {
  if (isSheet) {
    const pictures = LOOKS.flatMap((look) => ["released", "native"].map((side) => at(side, page, look)))
    const missing = pictures.filter((file) => !existsSync(file))
    if (missing.length) {
      console.error(`these pictures are not there yet:\n${missing.join("\n")}`)
      process.exit(1)
    }
    run("packages/ui-mac", ["bun", "test-visual/released/sheet.ts", join(shots, `sheet-${page}.png`), page, ...pictures])
    continue
  }
  for (const look of looks) {
    const out = at(does!, page, look)
    if (does === "released") {
      run("packages/ui-mac", ["bun", "test-visual/released/shot.ts", page, look, out])
      continue
    }
    run("codepuppy-desktop", ["cargo", "test", ...testsLiveIn(home), "--quiet", "--locked", "--offline", "-p", "codepuppy-desktop", "--test", "native_page", "--", page, look, out])
    pack(out)
  }
}
