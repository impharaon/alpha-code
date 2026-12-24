// The seam: `packages/ai/src/ai.ts` takes `textOperations` from `./route/client.js` and puts it into `AI.Service`. A build
// that resolves that one import elsewhere has exactly one implementation of `stream`, `generate` and `compact`.
import { resolve } from "node:path"

const ai = resolve(import.meta.dir, "../../../../packages/ai/src/ai.ts")

export const standIn = (file: string) => {
  let taken = 0
  return {
    name: "probe:text-operations",
    enforce: "pre" as const,
    resolveId(this: { resolve: Function }, id: string, importer?: string) {
      // The file at the seam finds packages where the AI package does.
      if (importer && resolve(importer) === resolve(import.meta.dir, file) && !id.startsWith(".")) return this.resolve(id, ai, { skipSelf: true })
      if (id !== "./route/client.js" || !importer || resolve(importer) !== ai) return
      taken++
      return resolve(import.meta.dir, file)
    },
    buildEnd() {
      if (taken !== 1) throw new Error(`the seam was taken ${taken} times`)
    },
  }
}
