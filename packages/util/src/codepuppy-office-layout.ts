// Office runtime layout facts with zero imports, so build checkers can read them without util's runtime chain (#1882).
/** Where the app-bundled interpreter sits inside `office-runtime/` (build-office-runtime.ts's layout): the Windows
 *  runtime has `python.exe` at its root, the POSIX one `bin/python3`. The python slot resolves to this. */
export function officeRuntimePython(platform: string): string {
  return platform === "win32" ? "python.exe" : "bin/python3"
}
