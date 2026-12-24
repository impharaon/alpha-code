import { resolve } from "node:path"

const adapter = JSON.stringify(resolve(import.meta.dir, "../../ext/engine/fenced-fs-util.ts"))
const KEY = Symbol.for("codepuppy.test.engine-fenced-files")

/** An engine source as the production bundle sees it: its file service is the L1 fenced one (scripts/build-engine.ts aliases it). */
export const fencedFiles = (code: string) =>
  code.replaceAll('from "@opencode/util/fs-util"', `from ${adapter}`).replaceAll('from "./fs-util.js"', `from ${adapter}`)

/** Set by engine-sandbox.preload.ts, for the other test plugins that load an engine source: only the first matching plugin runs. */
export const useFencedFiles = () => void Object.assign(globalThis, { [KEY]: true })
export const withEngineFiles = (code: string) => ((globalThis as Record<symbol, unknown>)[KEY] ? fencedFiles(code) : code)
