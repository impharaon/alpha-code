// AC-05 / AC-07 nightly leg (`--full`): S9 Plan B signed fence harness under CODEPUPPY_TEST_SIGNED_FENCE=1 and the
// notarized production package, each a named skip when the signing identity or notary credentials are absent.
import { reportPackagingGate } from "./gate-report"

await reportPackagingGate("nightly")
