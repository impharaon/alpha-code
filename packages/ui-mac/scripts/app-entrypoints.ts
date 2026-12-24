// The desktop app's build entrypoints for electron.vite.config.ts. Every path is relative to the ui-mac package root
// (electron-vite's root), not to this file.
//
// Why this table is not inline in electron.vite.config.ts (`#2042`): the shared test selector (affected-tests) reads a
// quoted path in a module as a read of that file, resolved against the module's own directory. Inline in the config,
// which sits at the package root, each entry named the real file, so every module an entrypoint imports reached the
// config and, through the packaging gate's `reads` in .gate-tests, selected the packaging gate for ordinary app changes.
// From scripts/ these package-root paths name no file; a change to this table still reaches the config through its
// import and selects the packaging gate.
export const APP_ENTRYPOINTS = {
  main: { index: "src/main/index.ts", sidecar: "../ext/host/main/sidecar.ts" },
  mainNode: { "execution-file-worker": "../ext/host/main/execution-file-worker.ts" },
  preload: { index: "src/preload/index.ts", recovery: "src/preload/recovery.ts", "mcp-app-shell": "src/preload/mcp-app-shell.ts" },
  rendererRoot: "src/renderer",
  renderer: { main: "src/renderer/index.html", recovery: "src/renderer/recovery.html" },
}
