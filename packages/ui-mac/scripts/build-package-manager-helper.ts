import { join } from "node:path"
import { buildPackageManagerHelper as build } from "../../ext/scripts/build-package-manager-helper"
import { PACKAGE_MANAGER_HELPER } from "../src/main/package-manager-helper"

export { signPackageManagerHelper } from "../../ext/scripts/build-package-manager-helper"
export const PACKAGE_MANAGER_HELPER_OUT = join(import.meta.dirname, "../native/codepuppy-fence/build", PACKAGE_MANAGER_HELPER)

export const buildPackageManagerHelper = (out = PACKAGE_MANAGER_HELPER_OUT) => build(out)

if (import.meta.main && process.platform === "darwin") console.log(buildPackageManagerHelper())
