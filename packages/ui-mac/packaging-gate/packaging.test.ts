// AC-07 PR leg: real Node config load + unsigned flat macOS package (`--dir --publish never`) under a clean-tree
// invariant. Selected only by build inputs (.gate-tests reads), run by its own serial runner.
import { reportPackagingGate } from "./gate-report"

await reportPackagingGate("pr")
