// Stands at the seam, says what passes there and hands it to the official implementation.
import { Effect, Exit, Stream } from "effect"
import { generateWith, textOperations as official, type TextOperations } from "../../../../packages/ai/src/route/client"
import type { RequestExecutor } from "../../../../packages/ai/src/route/executor"

const say = (value: object) => console.log(`SEAM ${JSON.stringify(value)}`)
let calls = 0

export const textOperations = (executor: RequestExecutor.Interface): TextOperations => {
  const real = official(executor)
  const stream: TextOperations["stream"] = (request, options) => {
    const call = ++calls
    const events: Record<string, number> = {}
    say({ call, op: "stream", provider: request.model.provider, api: request.model.api.name, model: request.model.id,
      requestHook: options?.http !== undefined, webSocket: options?.webSocket !== undefined, custom: request.model.api.nativeKeys === undefined })
    return real.stream(request, options).pipe(
      Stream.tap((event) => Effect.sync(() => { events[event.type] = (events[event.type] ?? 0) + 1 })),
      Stream.onExit((exit) => Effect.sync(() => say({ call, end: Exit.isSuccess(exit) ? "success" : Exit.hasInterrupts(exit) ? "interrupted" : "failure",
        ...(Exit.isFailure(exit) && !Exit.hasInterrupts(exit) ? { error: (Exit.findErrorOption(exit) as any).value?.reason?._tag } : {}), events }))),
    )
  }
  return {
    stream,
    generate: (request, options) => { say({ op: "generate", next: calls + 1 }); return generateWith(stream)(request, options) },
    compact: ((request: never, options: never) => { say({ op: "compact" }); return (real.compact as any)(request, options) }) as TextOperations["compact"],
  }
}
