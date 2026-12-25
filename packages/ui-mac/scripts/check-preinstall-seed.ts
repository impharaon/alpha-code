#!/usr/bin/env bun
// `#1889`: offline check run by scripts/assert-seed-assets.sh (codepuppy-check [7/14]). The committed preinstall seed
// JSON and every seed ZIP must match first-party-plugins.lock.json byte for byte, and no unpinned ZIP may ship.
import { resolve } from "node:path"
import { verifyPreinstallSeedIntegrity } from "../src/main/first-party-seed"

const problems = verifyPreinstallSeedIntegrity(resolve(import.meta.dir, "../../ext/resources"))
for (const problem of problems) console.error(`::error::preinstall seed: ${problem}`)
process.exit(problems.length ? 1 : 0)
