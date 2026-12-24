// R5: keep the upstream service and callers; add actual target facts at the approved build seam.
/** Every caller of `authorizeExternal` in core, with the access it asks for. */
const callers = {
  "file-write": ["write", "access.authorizeExternal([target], context)"],
  "tool/plugin/patch": ["write", "access.authorizeExternal([target], context, {"],
  "tool/plugin/grep": ["read", "access.authorizeExternal([target], context)"],
  "tool/plugin/glob": ["read", "access.authorizeExternal([target], context)"],
  "tool/plugin/opencode": ["read", "access.authorizeExternal([target], context)"],
  "tool/plugin/cd": ["read", "access.authorizeExternal([target], context, {"],
  "tool/plugin/image-generate": ["write", "access.authorizeExternal([target, stemProbe], context)"],
  "tool/plugin/video-generate": ["write", "access.authorizeExternal([target, sibling], context)", "access.authorizeExternal([actual], auth.context)"],
  // One request covers the source it reads and the target it writes.
  "tool/plugin/machine": ["write", "access.authorizeExternal([source, target], context)"],
  "codemode/bun": ["read", "access.authorizeExternal([target], host.context)"],
} as const satisfies Record<string, readonly ["read" | "write", ...string[]]>

/** The Core sources this rewrites (`packages/core/src/<name>.ts`). */
export const sources = ["file-access", "shell/permissions", ...(Object.keys(callers) as (keyof typeof callers)[])] as const

export function projectDirectoryAccessSource(code: string, file: string): string | undefined {
  const source = sources.find((source) => file.endsWith(`/core/src/${source}.ts`))
  if (!source) return
  const replace = (text: string, from: string, to: string) => {
    if (text.split(from).length - 1 !== 1) throw new Error(`FileAccess directory access seam moved in ${source}`)
    return text.replaceAll(from, to)
  }
  const facts = (access: string, targets: string) =>
    `directoryAccess: { access: ${access}, targets: ${targets}.filter((target) => target.externalDirectory).map((target) => ({ absolute: target.absolute, directory: target.externalDirectory!.directory })) }`
  if (source === "file-access") {
    const signature = 'context: Invocation,\n    metadata?: Permission.AssertInput["metadata"],'
    const implementation = 'context: Invocation,\n      metadata?: Permission.AssertInput["metadata"],'
    const contract = replace(code, signature, 'context: Invocation,\n    access: "read" | "write",\n    metadata?: Permission.AssertInput["metadata"],')
    const axis = replace(contract, implementation, 'context: Invocation,\n      access: "read" | "write",\n      metadata?: Permission.AssertInput["metadata"],')
    const stated = replace(axis, '...(metadata === undefined ? {} : { metadata }),', `metadata: { ...metadata, ${facts("access", "targets")} },`)
    return replace(stated, 'authorizeExternal([target], context)', 'authorizeExternal([target], context, "read")')
  }
  // A command may write wherever it runs or points, so its folders are asked for as writes.
  if (source === "shell/permissions") {
    const listed = replace(code, "const external = FileAccess.externalDirectoryRequest([input.target, ...directories])", "const reached = [input.target, ...directories]\n  const external = FileAccess.externalDirectoryRequest(reached)")
    return replace(listed, "  return [external, command].flatMap(", `  return [external && { ...external, metadata: { ${facts('"write" as const', "reached")} } }, command].flatMap(`)
  }
  const [access, ...calls] = callers[source]
  return calls.reduce((text, call) => replace(text, call, call.endsWith(", {") ? call.replace(/\{$/, `"${access}", {`) : call.replace(/\)$/, `, "${access}")`)), code)
}
