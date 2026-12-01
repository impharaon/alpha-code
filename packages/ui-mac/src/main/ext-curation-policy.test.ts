import { expect, test } from "bun:test"
import { readSessionGrantIdsSync } from "./ext-curation-policy"

test("V2 catalog packages have no public session-grant policy", () => {
  for (const channel of ["stable", "preview", "dev"] as const)
    expect(readSessionGrantIdsSync("/unavailable", channel)).toEqual({ ok: true, ids: new Set() })
})
