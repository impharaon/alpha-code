/**
 * codepuppy(#2000 U-53): the permission evaluate event also carries the request's `save` — what 「始终允许」 saves, one pattern per
 * resource — and a Code Puppy hook may narrow it (a declared add-on command saves that literal command). Upstream's
 * `PermissionEvaluation` (effect/permission.ts, promise/permission.ts) does not declare the field and stays upstream (north-star).
 * The engine (packages/core/src/permission.ts) hands every hook the same event object and reads the field back from it.
 */
export type PermissionEvaluationSave = { save?: ReadonlyArray<string> }
