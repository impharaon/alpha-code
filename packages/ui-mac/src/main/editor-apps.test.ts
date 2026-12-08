import { describe, expect, test } from "bun:test"
import { installedEditors, openTextFile } from "./editor-apps"

// #2000 样张 #shell-settings「打开文件用」:可选的是本机装了的编辑器,按 .app 自己写的 bundle id 认。
describe("#2000 installed editors are found by bundle id", () => {
  const plist = (app: string) => `${app}/Contents/Info.plist`

  test("Spotlight hits and default locations both count, but only when the app's own bundle id matches", async () => {
    const ids: Record<string, string> = {
      [plist("/Applications/Visual Studio Code.app")]: "com.microsoft.VSCode",
      [plist("/Users/me/Applications/Zed.app")]: "dev.zed.Zed",
      // 名字叫 Cursor,但其实是别的东西 ⇒ 不算。
      [plist("/Applications/Cursor.app")]: "com.example.not-cursor",
      [plist("/Volumes/Tools/Xcode-beta.app")]: "com.apple.dt.Xcode",
    }
    const calls: string[] = []
    const editors = await installedEditors({
      platform: "darwin",
      home: "/Users/me",
      exists: (path) => ["/Users/me/Applications/Zed.app", "/Applications/Cursor.app"].includes(path),
      run: async (command, args) => {
        calls.push(command)
        if (command === "/usr/bin/mdfind") {
          if (args[0] === 'kMDItemCFBundleIdentifier == "com.microsoft.VSCode"') return "/Applications/Visual Studio Code.app\n"
          if (args[0] === 'kMDItemCFBundleIdentifier == "com.apple.dt.Xcode"') return "/Volumes/Tools/Xcode-beta.app\n"
          return ""
        }
        const id = ids[args.at(-1)!]
        if (!id) throw new Error("no such file")
        return `${id}\n`
      },
      icon: async (app) => (app.includes("Visual Studio Code") ? "data:image/png;base64,AAAA" : undefined),
    })
    expect(editors).toEqual([
      { bundleId: "com.microsoft.VSCode", name: "Visual Studio Code", icon: "data:image/png;base64,AAAA" },
      { bundleId: "dev.zed.Zed", name: "Zed" },
      { bundleId: "com.apple.dt.Xcode", name: "Xcode" },
    ])
    expect(calls).toContain("/usr/bin/plutil")
  })

  test("Spotlight failing still finds apps in the default locations; other platforms list nothing", async () => {
    const editors = await installedEditors({
      platform: "darwin",
      home: "/Users/me",
      exists: (path) => path === "/Applications/Sublime Text.app",
      run: async (command, args) => {
        if (command === "/usr/bin/mdfind") throw new Error("spotlight off")
        if (args.at(-1) === "/Applications/Sublime Text.app/Contents/Info.plist") return "com.sublimetext.4"
        throw new Error("no such file")
      },
    })
    expect(editors).toEqual([{ bundleId: "com.sublimetext.4", name: "Sublime Text" }])
    expect(await installedEditors({ platform: "win32", run: async () => "should not run" })).toEqual([])
  })
})

describe("#2000 opening a text file follows 打开文件用", () => {
  const opened = () => {
    const calls: string[][] = []
    return {
      calls,
      openPath: async (file: string) => (calls.push(["default", file]), ""),
      run: async (command: string, args: string[]) => (calls.push([command, ...args]), ""),
    }
  }

  test("a chosen editor opens it by bundle id; 系统默认, an unknown id or another platform use the default app", async () => {
    const chosen = opened()
    await openTextFile("/w/a.ts", { editor: () => "dev.zed.Zed", openPath: chosen.openPath, run: chosen.run, platform: "darwin" })
    expect(chosen.calls).toEqual([["/usr/bin/open", "-b", "dev.zed.Zed", "/w/a.ts"]])
    for (const [editor, platform] of [["", "darwin"], ["com.example.Terminal", "darwin"], [undefined, "darwin"], ["dev.zed.Zed", "win32"]] as const) {
      const other = opened()
      await openTextFile("/w/a.ts", { editor: () => editor, openPath: other.openPath, run: other.run, platform })
      expect(other.calls, `${editor} on ${platform}`).toEqual([["default", "/w/a.ts"]])
    }
  })

  test("the chosen editor was uninstalled ⇒ the file still opens with the default app", async () => {
    const calls: string[][] = []
    await openTextFile("/w/a.ts", {
      editor: () => "com.microsoft.VSCode",
      openPath: async (file) => (calls.push(["default", file]), ""),
      run: async () => {
        throw new Error("Unable to find application with identifier com.microsoft.VSCode")
      },
      platform: "darwin",
    })
    expect(calls).toEqual([["default", "/w/a.ts"]])
  })
})
