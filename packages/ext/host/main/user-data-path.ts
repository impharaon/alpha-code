import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
let mainUserDataPath: string | undefined
export function configureUserDataPath(path: string) {
  mainUserDataPath = path
}
export function desktopUserDataPath(): string {
  const path = tryCodePuppyBootstrap()?.paths.userData ?? mainUserDataPath
  if (!path) throw new Error("desktop userData path has not been initialized")
  return path
}
