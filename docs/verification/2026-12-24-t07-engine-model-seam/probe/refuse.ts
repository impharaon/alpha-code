// Stands at the seam and answers nothing. Whatever still reaches the model then went another way.
import { Effect, Stream } from "effect"
import type { TextOperations } from "../../../../packages/ai/src/route/client"
import { AIError } from "../../../../packages/ai/src/schema/index"

const refused = () => new AIError({ reason: new AIError.Unsupported({ operation: "seam", message: "the probe refuses at the seam" }) })

export const textOperations = (): TextOperations => ({
  stream: () => Stream.fail(refused()),
  generate: () => Effect.fail(refused()),
  compact: () => Effect.fail(refused()),
})
