import { sha256Hex } from "@codepuppy/kernel"

export function packageKey(scope: string, scopeKey: string, packageId: string) {
  return sha256Hex(new TextEncoder().encode(scope + "\n" + scopeKey + "\n" + packageId)).slice(0, 32)
}
