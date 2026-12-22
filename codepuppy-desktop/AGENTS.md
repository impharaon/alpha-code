# Native desktop

Use [module ownership](../docs/architecture/modules.md) and the [architecture checks](../scripts/native-architecture/README.md). Start from the applicable [upgrade criteria](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/spec.md). Query ADR-059 for lifecycle, ADR-060 for responsibility and ADR-061 for workspace sourcing. Read the relevant child instructions explicitly when starting at the repository root.

Use `bun scripts/native-architecture/impact.ts --module <crate> --compact` from the repository root to locate tests. Check the relevant Cargo targets and run `bun scripts/native-architecture/check.ts`. Validate behavior at the real entry point. Preserve clean channel initialization without legacy data migration. Keep the legacy client in maintenance scope.
