// What the native desktop is compared with: this released client. Its rules and its updater read the same vectors and the same feed as
// the desktop does, its look is the one the desktop was given, and T24 goes through its surfaces and entry points. The gates of the
// native desktop themselves run in scripts/native-architecture/gates.fast.test.ts and gates.test.ts and need nothing of this package.
import { expect, test } from "bun:test"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { createRequire } from "node:module"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { readG10Inputs } from "../../../../scripts/native-architecture/g10"
import "../../../../scripts/native-architecture/t24-parity.cases"
import { readWireInputs } from "../../../../scripts/native-architecture/wire"
import { MANIFEST_FILE, RELEASED_VERSION, SAMPLES } from "../../../../scripts/native-package/release"
import released from "../../package.json"
import { buildOfficePreview } from "../../scripts/build-office-preview"
import { checkSelectedModel, preflightBlockReason, preferredModelRef } from "../renderer/codepuppy-ui/model-default-core"
import { createEngineClient } from "../renderer/services/engine-client"
import { OFFICE_PREVIEW_ASSETS } from "../shared/office-preview"

const root = join(import.meta.dir, "../../../..")
const { vectors } = readWireInputs(root)

test("golden vectors: a selection of the user's own key is kept, and held back until the engine has it", () => {
  const model = (text: string) => preferredModelRef(text)!
  for (const one of vectors.byokRetention) {
    const engineModels = (one.engine ?? []).map(model)
    const facts = { loggedIn: false, platformProviderId: "codepuppy", engineModels }
    const verdict = checkSelectedModel(model(one.selected), {
      ...facts, accountUsable: false, configuredProviders: [], localKeyedByokProviders: one.localKeyed, catalog: null,
    })
    const send = preflightBlockReason(model(one.selected), { ...facts, engineFactsReady: one.engine !== null, hasConfiguredByok: one.localKeyed.length > 0 })
    expect({ selection: verdict.ok ? "kept" : verdict.reason, send: send ?? "allowed" }, one.case).toEqual({ selection: one.selection, send: one.send })
  }
})

test("golden vectors: a send whose answer never came is looked up by its id and never sent again", async () => {
  const id = "msg_golden"
  for (const one of vectors.ambiguousSend) {
    const calls: string[] = []
    const answer = (): Response => {
      if (one.answer === "transport") throw new TypeError("connection reset")
      if (one.answer === "timeout") throw new DOMException("no answer in time", "TimeoutError")
      if (one.answer === "server-error") return Response.json({ message: "upstream reset" }, { status: 502 })
      if (one.answer === "conflict") return Response.json({ _tag: "ConflictError", message: "taken" }, { status: 409 })
      if (one.answer === "session-not-found") return Response.json({ _tag: "SessionNotFoundError", message: "gone" }, { status: 404 })
      return Response.json({ data: { id, sessionID: "ses_1", type: "user", delivery: "queue" } })
    }
    const fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const request = new Request(input, init)
      const call = `${request.method} ${new URL(request.url).pathname}`
      calls.push(call)
      if (call === "POST /api/session/ses_1/prompt") return answer()
      if (call === "GET /api/session/ses_1/inbox") {
        return Response.json({ data: one.found ? [{ id, sessionID: "ses_1", type: "user", delivery: "queue", time: { created: 1 }, data: { text: "hi" } }] : [] })
      }
      if (call === "GET /api/session/ses_1") return Response.json({ data: { id: "ses_1", projectID: "prj_1", title: "", location: { directory: "/work" }, time: { created: 1, updated: 1 } } })
      return Response.json({ message: "not here" }, { status: 404 })
    }
    const client = createEngineClient(
      { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:1" } },
      { fetch: fetch as typeof globalThis.fetch },
    )
    const admission = await client.session.promptAsync("ses_1", { messageID: id, delivery: "queue", parts: [{ type: "text", text: "hi" }] })
    const result = admission.admitted ? "admitted" : admission.failure.kind === "ambiguous" ? "unconfirmed" : "refused"
    expect({ probed: calls.some(call => call.endsWith("/inbox")), result }, one.case).toEqual({ probed: one.probed, result: one.result })
    expect(calls.filter(call => call.endsWith("/prompt")), one.case).toHaveLength(1)
  }
})

test("the updater of today reads the feed and would fetch the archive", () => {
  const { evidence } = readG10Inputs(root)
  const provider = createRequire(import.meta.path)("electron-updater/out/providers/Provider")
  const { updater, artifacts, version } = JSON.parse(evidence.get(`${SAMPLES}/${MANIFEST_FILE}`)!.toString("utf8"))
  const name = updater.feeds[0].filename as string
  const feed = evidence.get(`${SAMPLES}/${name}`)!.toString("utf8")
  const info = provider.parseUpdateInfo(feed, name, new URL(`https://example.invalid/${name}`))
  expect(info.version).toBe(version)
  // What `MacUpdater` does with them: the files of its architecture, and of those the archive.
  const offered = provider.resolveFiles(info, new URL("https://example.invalid/")).filter((file: { url: URL }) => file.url.pathname.includes("arm64"))
  const chosen = provider.findFile(offered, "zip", ["pkg", "dmg"])
  const archive = artifacts.find((file: { kind: string }) => file.kind === "updater-archive")
  expect([chosen.url.pathname, chosen.info.sha512, chosen.info.size]).toEqual([`/${archive.filename}`, archive.sha512, archive.size])
})

test("a native release has to be newer than this client", () => {
  expect(RELEASED_VERSION).toBe(released.version)
})

/** The tests of codepuppy-ui hold its tokens, icons and marks to copies of these. */
const LOOK = [
  "packages/ui-mac/src/renderer/codepuppy-ui/tokens.css",
  "packages/ui-mac/src/renderer/design-system/icon-paths.ts",
  "packages/ui-mac/src/renderer/design-system/provider-marks.ts",
  "packages/ui-mac/src/renderer/design-system/tokens.css",
  "packages/ui-mac/src/renderer/extensions/ext-presentation.tsx",
]

test("the look the native client was given is the one of this client", () => {
  const samples = join(root, "codepuppy-desktop/tests/samples")
  const sources: { file: string; path: string; part?: string }[] = JSON.parse(readFileSync(join(samples, "sources.json"), "utf8"))
  const given = sources.filter(({ file }) => file.startsWith("look/"))
  expect(given.map(({ path }) => path).sort()).toEqual(LOOK)
  // One that is not the same: copy it anew with its commit and digest, and the tests of codepuppy-ui name what is different there.
  // Of one it was given a part of, that part is still in it.
  const isSame = ({ file, path, part }: (typeof given)[number]) => {
    const [sample, own] = [join(samples, file), join(root, path)].map((it) => readFileSync(it, "utf8"))
    return part ? own!.includes(sample!) : own === sample
  }
  expect(given.filter((it) => !isSame(it)).map(({ path }) => path)).toEqual([])
})

test("the catalog the native client comes with is the one this client comes with", () => {
  const [native, own] = ["codepuppy-desktop/apps/desktop/assets/catalog.json", "packages/ui-mac/resources/catalog-v2/snapshot.json"].map((it) => readFileSync(join(root, it)))
  // One that is not the same: `bun scripts/sync-catalog-snapshot.mjs` writes both.
  expect(native!.equals(own!)).toBe(true)
})

test("the page the native client's tests lay documents out with is the one of this client", async () => {
  const samples = join(root, "codepuppy-desktop/tests/samples/office-preview")
  const built = mkdtempSync(join(tmpdir(), "office-preview-"))
  // The libraries in the page look at this one, which a test run has and the build of a package does not.
  const { NODE_ENV } = process.env
  delete process.env.NODE_ENV
  try {
    await buildOfficePreview(join(root, "packages/ui-mac"), built)
    // One that is not the same: copy it anew with the commit of its source and its digest.
    expect(Object.keys(OFFICE_PREVIEW_ASSETS).filter((name) => !readFileSync(join(samples, name)).equals(readFileSync(join(built, name))))).toEqual([])
  } finally {
    process.env.NODE_ENV = NODE_ENV
    rmSync(built, { recursive: true, force: true })
  }
})
