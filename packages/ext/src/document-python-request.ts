// #2000 F2: the engine runs MCP transforms synchronously, so the document Python environment cannot be awaited inside one
// (a value applied after an await reached only a definition the engine had already taken, and every later rebuild then read
// the Office servers as changed and restarted them). It is asked for once per folder — after the folder's document
// registration, the only order main answers — and the reload that follows applies it synchronously (plugin.ts).
export function documentPythonEnvironmentRequest(input: {
  /** Settles once this folder's document registration finished: true = registered. */
  registered: Promise<boolean>
  resolve: () => Promise<unknown>
  reload: () => Promise<unknown>
  error: (line: string) => void
  describe: (cause: unknown) => string
}) {
  let requested = false
  return () => {
    if (requested) return
    requested = true
    void input.registered.then(async (registered) => {
      if (!registered) return input.error("[@codepuppy/ext] document Python environment unavailable: document tools are not registered here")
      try {
        await input.resolve()
      } catch (cause) {
        requested = false // a later rebuild asks again
        return input.error(`[@codepuppy/ext] document Python environment unavailable: ${input.describe(cause)}`)
      }
      await input.reload().catch((cause) => input.error(`[@codepuppy/ext] MCP reload failed: ${input.describe(cause)}`))
    })
  }
}
