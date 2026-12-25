import { expect, test } from "bun:test"
import { createRequire } from "node:module"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

// Scenario/nightly: actual shipped Electron Node loader, without touching desktop application state.
test("Electron resolves self-root modules and erasable TS but rejects import escape before evaluation", async () => {
  const root = mkdtempSync(join(tmpdir(), "runtime-resolve-node-"))
  try {
    const built = await Bun.build({ entrypoints: [join(import.meta.dir, "../../../ext/host/main/host-code-resolve-guard.ts"), join(import.meta.dir, "../../../plugin/src/host.ts")], outdir: root, naming: "[name].js", target: "node", format: "esm" })
    expect(built.success).toBe(true)
    writeFileSync(join(root, "package.json"), '{"type":"module"}')
    const driver = join(root, "driver.mjs")
    writeFileSync(driver, `
import { installRuntimePluginResolveGuard } from './host-code-resolve-guard.js';
import { Host } from './host.js';
import { mkdirSync, writeFileSync, existsSync, realpathSync } from 'node:fs';
import { join } from 'node:path'; import { pathToFileURL } from 'node:url';
const root = realpathSync(${JSON.stringify(root)}); const runtime = join(root,'runtime'); mkdirSync(runtime);
writeFileSync(join(runtime,'local.ts'),'const n: number = 42; export default n');
writeFileSync(join(runtime,'index.mjs'),'export { default } from "./local.ts"');
const shim = join(runtime,'.entries','entry'); mkdirSync(shim,{recursive:true});
writeFileSync(join(shim,'server.mjs'),'export { default } from "../../local.ts"');
writeFileSync(join(root,'outside.mjs'),'import { writeFileSync } from "node:fs"; writeFileSync('+JSON.stringify(join(root,'escaped'))+', "executed")');
writeFileSync(join(runtime,'escape.mjs'),'import "../outside.mjs"');
const absent = installRuntimePluginResolveGuard({packages:[{entries:[{enabled:true,tripped:false,hostCode:{materialization:'copy',runtimeRoot:join(root,'missing-runtime')}}]}]}); absent.deregister();
const guard = installRuntimePluginResolveGuard({packages:[{entries:[{enabled:true,tripped:false,hostCode:{materialization:'copy',runtimeRoot:runtime}}]}]});
const server = Host.resolve({directory:shim}).server;
if(!server || !server.endsWith('/server.mjs') || (await import(server)).default !== 42) throw Error('synthetic package.json parent blocked shim resolution');
if ((await import(pathToFileURL(join(runtime,'index.mjs')).href)).default !== 42) throw Error('self-root failed');
let code; try { await import(pathToFileURL(join(runtime,'escape.mjs')).href) } catch(error) { code=error.code }
if(code !== 'ERR_CODEPUPPY_PLUGIN_IMPORT_ESCAPE' || existsSync(join(root,'escaped'))) throw Error('escape guard failed');
guard.deregister(); console.log(JSON.stringify({node:process.versions.node, code}));
`)
    const electron = createRequire(import.meta.url)("electron") as string
    const child = Bun.spawn([electron, driver], { env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" }, stdout: "pipe", stderr: "pipe" })
    const [code, stdout, stderr] = await Promise.all([child.exited, new Response(child.stdout).text(), new Response(child.stderr).text()])
    expect(code, stderr).toBe(0)
    expect(stdout).toContain('"code":"ERR_CODEPUPPY_PLUGIN_IMPORT_ESCAPE"')
  } finally { rmSync(root, { recursive: true, force: true }) }
}, 30_000)
