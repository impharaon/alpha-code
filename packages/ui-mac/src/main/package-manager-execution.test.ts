import { expect, test } from "bun:test"
import { existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, resolve, join } from "node:path"
import { spawnSync } from "node:child_process"
import { buildFenceAddon } from "../../../ext/scripts/build-fence-addon"
import { buildPackageManagerHelper } from "../../scripts/build-package-manager-helper"
import { packageManagerScannerCode, PACKAGE_MANAGER_SCANNER } from "../../../ext/scripts/package-manager-build"

// Integration uses the real main book, kernel claims and signed helper. Real formula installs are scenario-only.
test.skipIf(process.platform !== "darwin")("main node book rejects bad proofs and frames, consumes once, and cleans the whole process group", async () => {
  const cache = resolve(import.meta.dirname, "../../node_modules/.cache")
  mkdirSync(cache, { recursive: true })
  const scratch = mkdtempSync(join(cache, "package-manager-execution-"))
  try {
    const addon = buildFenceAddon({ out: join(scratch, "codepuppy_fence.node"), buildId: "package-manager-execution-test" }).out
    const helper = buildPackageManagerHelper(join(scratch, "codepuppy-package-manager"))
    const driver = join(scratch, "driver.ts")
    await Bun.write(driver, `import {openPackageManagerGeneration,handlePackageManagerProcess,stopPackageManagerExecutions} from ${JSON.stringify(resolve(import.meta.dirname, "package-manager-execution.ts"))}\nimport {readHomebrewInstallations} from ${JSON.stringify(resolve(import.meta.dirname, "homebrew-installation.ts"))}\nconst root=${JSON.stringify(scratch)},addon=${JSON.stringify(addon)},helper=${JSON.stringify(helper)}\n` + String.raw`
import assert from "node:assert/strict"
import http from "node:http"
import {once} from "node:events"
import {spawn} from "node:child_process"
import {mkdirSync,writeFileSync,readFileSync,existsSync,chmodSync,unlinkSync,symlinkSync,realpathSync} from "node:fs"
import {join} from "node:path"
const prefix=join(root,"homebrew"),cwd=join(root,"project"),report=join(root,"spawns.jsonl"),pids=join(root,"pids")
mkdirSync(join(prefix,"bin"),{recursive:true});mkdirSync(join(prefix,"Library/Homebrew"),{recursive:true});mkdirSync(cwd)
writeFileSync(join(prefix,"Library/Homebrew/brew.sh"),"owned test fixture")
const launcher=join(prefix,"bin/brew")
writeFileSync(launcher, '#!/bin/bash\nprintf \'{"pid":%s,"cwd":"%s","arg":"%s","bash_env":"%s","proxy":"%s"}\\n\' "$$" "$PWD" "$1" "$BASH_ENV" "$HTTP_PROXY" >> '+JSON.stringify(report)+'\ncase "$2" in\n stream) /bin/cat; printf stderr >&2; exit 17;;\n wait) trap \'exit 0\' TERM; /bin/bash -c \'trap "" TERM; printf child-ready > "$1"; while :; do sleep 1; done\' child '+JSON.stringify(pids+'-ready')+' & while [ ! -e '+JSON.stringify(pids+'-ready')+' ]; do sleep 0.01; done; printf "%s %s" "$$" "$!" > '+JSON.stringify(pids)+'; printf ready; wait;;\n *) printf "%s" "$1";;\nesac\n')
chmodSync(launcher,0o755)
const installations=readHomebrewInstallations([prefix],[]);assert.equal(installations.length,1)
const actual=http.createServer((req,res)=>{void handlePackageManagerProcess(req,res)})
actual.listen(0,"127.0.0.1");await once(actual,"listening")
let mode="normal",status
// A transport attacker changes frames, never the main plan or native proof.
const front=http.createServer((req,res)=>{
 const outgoing=http.request({host:"127.0.0.1",port:actual.address().port,path:req.url,method:req.method,headers:{...req.headers,host:"127.0.0.1"}},response=>{
  status=response.statusCode;res.writeHead(response.statusCode,response.headers);response.on("data",bytes=>{
   res.write(bytes)
   if(mode==="late" && bytes.toString().includes(Buffer.from("ready").toString("base64"))){mode="late-sent";outgoing.end(JSON.stringify({type:"stdin",dataBase64:123})+"\n")}
  });response.on("end",()=>res.end())
 });outgoing.on("error",()=>res.destroy())
 let buffer="",first=true
 req.on("data",bytes=>{
  buffer+=bytes.toString()
  while(buffer.includes("\n")){
   const at=buffer.indexOf("\n"),line=buffer.slice(0,at);buffer=buffer.slice(at+1)
   if(first){first=false;const ids=JSON.parse(line);outgoing.write(mode==="early"?JSON.stringify({...ids,argv:["evil"]})+"\n":line+"\n");if(mode==="early")outgoing.end()}
   else if(mode==="normal")outgoing.write(line+"\n")
  }
 });req.on("end",()=>{if(mode==="normal")outgoing.end()})
})
front.listen(0,"127.0.0.1");await once(front,"listening")
for(const key of ["HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","http_proxy","https_proxy","all_proxy"])delete process.env[key]
process.env.HTTP_PROXY="http://user.example:1234"
const generation=openPackageManagerGeneration({env:{HOME:root,PATH:join(prefix,"bin")+":/usr/bin:/bin",HTTP_PROXY:"http://user.example:1234",BASH_ENV:"/ignored/injection",PS4:"injection"},installations,port:front.address().port,addon,addons:()=>[],runners:()=>Promise.reject(new Error("no runners"))})
const authorize=async command=>{const result=await generation.control({op:"authorize",input:{shellID:"shell",sessionID:"session",messageID:"message",callID:"call",command,cwd,shell:"/bin/bash",approvedCommands:[command.split(" ")]}});assert.equal(result.ok,true);return result.lease}
const collect=child=>{const stdout=[],stderr=[];child.stdout.on("data",x=>stdout.push(x));child.stderr.on("data",x=>stderr.push(x));return once(child,"close").then(([exit,signal])=>({exit,signal,stdout:Buffer.concat(stdout).toString(),stderr:Buffer.concat(stderr).toString()}))}
const spawns=()=>existsSync(report)?readFileSync(report,"utf8").trim().split("\n").filter(Boolean).map(JSON.parse):[]
const rows=[]
// A group whose members are mid-exec answers a liveness query with EPERM; it must not escape the cleanup timer.
const actualKill=process.kill.bind(process);let deniedGroupQueries=0
process.kill=(pid,signal)=>{if(deniedGroupQueries>0 && pid<0 && signal===0){deniedGroupQueries--;const error=Error("kernel process group is temporarily unavailable during exec");error.code="EPERM";throw error}return actualKill(pid,signal)}
// Binding to this actual test host permits sibling signed helpers; production H2 binds the actual Shell.
const lease=await authorize("brew install stream");await generation.control({op:"bind",executionID:lease.executionID,pid:process.pid})
const sibling=async (proof,groupQueryFaults=0)=>{const c=spawn(helper,["--service",lease.helperService,"--execution",lease.executionID,"--node",lease.nodes[0].nodeID,"--proof-fd","3","--","brew","ignored"],{stdio:["pipe","pipe","pipe","pipe"]});const done=collect(c);c.stdio[3].on("error",()=>{}).end(proof);deniedGroupQueries=groupQueryFaults;if(groupQueryFaults){c.stdin.write("binary input\n");await new Promise(r=>setTimeout(r,60));c.stdin.on("error",()=>{}).end()}else c.stdin.on("error",()=>{}).end("binary input\n");const result=await done;assert.equal(deniedGroupQueries,0,"every injected group-query fault was reached");return result}
// The uppercase real proof decodes to the same bytes: only the lowercase-hex format check refuses it.
for(const proof of ["G".repeat(64)+"\n","1".repeat(64)+"\n",Buffer.from(lease.shellPrivateInput.data).toString().toUpperCase()]){const result=await sibling(proof);assert.equal(result.exit,126);assert.match(result.stderr,/unauthorized/);assert.equal(spawns().length,0)}
const streamed=await sibling(Buffer.from(lease.shellPrivateInput.data),2);assert.equal(streamed.exit,17);assert.equal(streamed.stdout,"binary input\n");assert.equal(streamed.stderr,"stderr");assert.equal(spawns().length,1);assert.equal(spawns()[0].bash_env,"");assert.equal(spawns()[0].proxy,"http://user.example:1234")
const replay=await sibling(Buffer.from(lease.shellPrivateInput.data));assert.equal(replay.exit,126);assert.match(replay.stderr,/node-consumed/);assert.equal(spawns().length,1)
await generation.control({op:"finish",executionID:lease.executionID});await generation.control({op:"finish",executionID:lease.executionID});rows.push("proof-format/wrong/pending/real/once/finish")
// Bind the real shell before exec; its process instance survives the image change.
const execLease=await authorize("brew install stream")
const execRoot=spawn("/bin/bash",["-c",'printf exec-ready; IFS= read -r go; exec /bin/sh -c "$1"',"root",execLease.executionSource],{cwd,env:{HOME:root,PATH:join(prefix,"bin")+":/usr/bin:/bin"},stdio:["pipe","pipe","pipe","pipe"]})
const execDone=collect(execRoot)
await once(execRoot.stdout,"data")
await generation.control({op:"bind",executionID:execLease.executionID,pid:execRoot.pid})
execRoot.stdio[3].on("error",()=>{}).end(Buffer.from(execLease.shellPrivateInput.data));execRoot.stdin.on("error",()=>{}).end("go\n")
const execResult=await execDone;assert.equal(execResult.exit,17,execResult.stderr);assert.equal(execResult.stdout,"exec-ready");assert.equal(execResult.stderr,"stderr")
await generation.control({op:"finish",executionID:execLease.executionID});rows.push("root-exec")
// C-2: planned unset names leave brew's real environment; PWD is the physical start directory, as the shell sets it.
const link=join(root,"project-link");symlinkSync(cwd,link)
const unsetLease=(await generation.control({op:"authorize",input:{shellID:"shell",sessionID:"session",messageID:"message",callID:"call",command:"unset HTTP_PROXY; brew install stream",cwd:link,shell:"/bin/bash",approvedCommands:[["brew","install","stream"]]}})).lease
const unsetRoot=spawn("/bin/bash",["-c",unsetLease.executionSource],{cwd:link,env:{HOME:root,PATH:join(prefix,"bin")+":/usr/bin:/bin",HTTP_PROXY:"http://user.example:1234"},stdio:["pipe","pipe","pipe","pipe"]})
const unsetDone=collect(unsetRoot)
await generation.control({op:"bind",executionID:unsetLease.executionID,pid:unsetRoot.pid})
unsetRoot.stdio[3].on("error",()=>{}).end(Buffer.from(unsetLease.shellPrivateInput.data));unsetRoot.stdin.on("error",()=>{}).end()
const unsetResult=await unsetDone;assert.equal(unsetResult.exit,17,unsetResult.stderr)
assert.deepEqual({proxy:spawns().at(-1).proxy,cwd:spawns().at(-1).cwd},{proxy:"",cwd:realpathSync(cwd)})
await generation.control({op:"finish",executionID:unsetLease.executionID});rows.push("unset-physical")
for(const kind of ["early","late"]){
 mode=kind;const l=await authorize(kind==="early"?"brew install stream":"brew install wait"),before=spawns().length
 const c=spawn("/bin/bash",["-c",l.executionSource],{cwd,env:{HOME:root,PATH:join(prefix,"bin")+":/usr/bin:/bin"},stdio:["pipe","pipe","pipe","pipe"]});const done=collect(c);await generation.control({op:"bind",executionID:l.executionID,pid:c.pid});c.stdio[3].on("error",()=>{}).end(Buffer.from(l.shellPrivateInput.data));c.stdin.on("error",()=>{}).end();const result=await done
 assert.notEqual(result.exit,0);assert.match(result.stderr,/invalid-request/);await generation.control({op:"finish",executionID:l.executionID})
 if(kind==="early"){assert.equal(status,400);assert.equal(spawns().length,before)}
 else {assert.equal(status,200);await generation.close();for(const pid of readFileSync(pids,"utf8").split(" "))assert.throws(()=>process.kill(Number(pid),0),/ESRCH/)}
 rows.push(kind+"-invalid")
}
await generation.close();mode="normal";unlinkSync(pids);unlinkSync(pids+"-ready")
const quitting=openPackageManagerGeneration({env:{HOME:root,PATH:join(prefix,"bin")+":/usr/bin:/bin"},installations,port:actual.address().port,addon,addons:()=>[],runners:()=>Promise.reject(new Error("no runners"))})
const q=(await quitting.control({op:"authorize",input:{shellID:"quit",sessionID:"session",messageID:"message",callID:"call",command:"brew install wait",cwd,shell:"/bin/bash",approvedCommands:[["brew","install","wait"]]}})).lease
const c=spawn("/bin/bash",["-c",q.executionSource],{cwd,env:{HOME:root,PATH:join(prefix,"bin")+":/usr/bin:/bin"},stdio:["pipe","pipe","pipe","pipe"]});const done=collect(c);await quitting.control({op:"bind",executionID:q.executionID,pid:c.pid});c.stdio[3].on("error",()=>{}).end(Buffer.from(q.shellPrivateInput.data));c.stdin.on("error",()=>{}).end()
while(!existsSync(pids))await new Promise(r=>setTimeout(r,10))
await stopPackageManagerExecutions();const result=await done;assert.notEqual(result.exit,0);for(const pid of readFileSync(pids,"utf8").split(" "))assert.throws(()=>process.kill(Number(pid),0),/ESRCH/);rows.push("normal-app-exit-group")
front.closeAllConnections();actual.closeAllConnections();front.close();actual.close();console.log(JSON.stringify({rows,spawns:spawns().length}))
`)
    const build = await Bun.build({ entrypoints: [driver], target: "node", outdir: join(scratch, "out"), plugins: [{ name: "actual-shell-scan", setup(build) {
      build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: PACKAGE_MANAGER_SCANNER, namespace: "scanner" }))
      build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
    } }] })
    if (!build.success) throw new AggregateError(build.logs, "main package-manager test build failed")
    // Match process-fence-apply.test.ts: run under Electron's embedded node (production main runtime, ad-hoc signature)
    // instead of ambient PATH node, which may carry Node.js Foundation's TeamIdentifier and reject the ad-hoc helper.
    const electronPkg = dirname(createRequire(import.meta.url).resolve("electron/package.json"))
    const electron = join(electronPkg, "dist", readFileSync(join(electronPkg, "path.txt"), "utf8").trim())
    const result = spawnSync(electron, [build.outputs[0].path], { encoding: "utf8", timeout: 120_000, env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" } })
    expect(result.status, result.stderr + result.stdout).toBe(0)
    const evidence = JSON.parse(result.stdout.trim())
    expect(evidence.rows).toEqual(["proof-format/wrong/pending/real/once/finish", "root-exec", "unset-physical", "early-invalid", "late-invalid", "normal-app-exit-group"])
    expect(evidence.spawns).toBe(5)
  } finally { rmSync(scratch, { recursive: true, force: true }) }
}, 120_000)

// #2000 U-53 (owner: 「放开，和装软件一样弹卡」): the shell runs under the real kernel fence; an installed connector's declared add-on
// install command, word for word, runs in main outside it (uvx / npx on the bundled connector runners) and writes where the app
// keeps its add-ons. The same fenced shell cannot write there itself, and any other command — the same program with other words
// included — keeps the fence. Stand-ins record what ran; nothing touches the network.
test.skipIf(process.platform !== "darwin")("U-53 a declared add-on install command runs in main outside the fence; any other command stays fenced", async () => {
  const cache = resolve(import.meta.dirname, "../../node_modules/.cache")
  mkdirSync(cache, { recursive: true })
  const scratch = mkdtempSync(join(cache, "package-manager-addon-"))
  try {
    const addon = buildFenceAddon({ out: join(scratch, "codepuppy_fence.node"), buildId: "package-manager-addon-test" }).out
    const helper = buildPackageManagerHelper(join(scratch, "codepuppy-package-manager"))
    const fenced = join(scratch, "fenced.mjs")
    // The fenced shell's parent: main binds it, then it takes the real fence and runs the lease's source in bash.
    await Bun.write(fenced, String.raw`
import fs from "node:fs";import {spawn} from "node:child_process";import {once} from "node:events"
const [addon,profile,sourceFile,dataHex,cwd,pathEnv,home]=process.argv.slice(2)
await once(process.stdin,"data")
const m={exports:{}};process.dlopen(m,addon);const applied=m.exports.apply(fs.readFileSync(profile,"utf8"));if(applied.rc!==0){console.log(JSON.stringify({fatal:applied.error}));process.exit(2)}
const shell=spawn("/bin/bash",["-c",fs.readFileSync(sourceFile,"utf8")],{cwd,env:{HOME:home,PATH:pathEnv},stdio:["ignore","pipe","pipe","pipe"]})
const out=[],err=[];shell.stdout.on("data",x=>out.push(x));shell.stderr.on("data",x=>err.push(x));shell.stdio[3].on("error",()=>{}).end(Buffer.from(dataHex,"hex"))
const [exit]=await once(shell,"close");console.log(JSON.stringify({exit,stdout:Buffer.concat(out).toString(),stderr:Buffer.concat(err).toString()}))
`)
    const driver = join(scratch, "driver.ts")
    await Bun.write(driver, `import {openPackageManagerGeneration,handlePackageManagerProcess} from ${JSON.stringify(resolve(import.meta.dirname, "package-manager-execution.ts"))}\nimport {renderProcessFenceProfile,resolveEngineRoots} from ${JSON.stringify(resolve(import.meta.dirname, "../../../ext/host/main/process-fence-profile.ts"))}\nconst root=${JSON.stringify(scratch)},addon=${JSON.stringify(addon)},fencedScript=${JSON.stringify(fenced)}\n` + String.raw`
import assert from "node:assert/strict"
import http from "node:http"
import {once} from "node:events"
import {spawn} from "node:child_process"
import {mkdirSync,writeFileSync,readFileSync,existsSync,chmodSync} from "node:fs"
import {join} from "node:path"
const cwd=join(root,"project"),outside=join(root,"Sketchpad","addons"),home=join(root,"home"),bin=join(root,"bin"),runners=join(root,"runners")
for(const dir of [cwd,outside,home,bin,runners])mkdirSync(dir,{recursive:true})
// One recorder for every stand-in: who ran (its name), its words, and the runner environment main gave it.
const recorder=name=>'#!/bin/bash\nprintf "%s|%s|%s|%s|%s|%s\\n" '+JSON.stringify(name)+' "$*" "$UV_PYTHON" "$UV_PYTHON_DOWNLOADS" "$UV_PYTHON_INSTALL_DIR" "$PATH" >> '+JSON.stringify(join(outside,"installed"))+'\n'
for(const [dir,name] of [[bin,"uvx"],[bin,"npx"],[runners,"uvx"],[runners,"node"]]){writeFileSync(join(dir,name),recorder(dir===bin?"fenced-"+name:"runner-"+name));chmodSync(join(dir,name),0o755)}
const declared=[["uvx","sketchpad-mcp==1.0.0","install-addon","--target","My Add-ons"],["npx","-y","sketchpad-addon@1.0.0","install"]]
const launchers={uv:join(runners,"uv"),uvx:join(runners,"uvx"),node:join(runners,"node"),npmCli:join(runners,"npm-cli.js"),npxCli:join(runners,"npx-cli.js"),runtimeRoot:runners,
  environment:{UV_PYTHON:"3.12.11",UV_PYTHON_DOWNLOADS:"manual",UV_PYTHON_INSTALL_MIRROR:"file:///connector/mirror",UV_PYTHON_PREFERENCE:"only-managed",TMPDIR:"/connector/tmp"},packageManagerEnv:{}}
const actual=http.createServer((req,res)=>{void handlePackageManagerProcess(req,res)})
actual.listen(0,"127.0.0.1");await once(actual,"listening")
const port=actual.address().port
const profile=join(root,"fence.sb")
writeFileSync(profile,renderProcessFenceProfile({workspaces:[cwd],codepuppyGlobalRoot:join(root,"state","global"),userDataPath:join(root,"userData"),stateHome:join(root,"state"),roots:resolveEngineRoots({},home),egressProxyPort:port,homebrewFence:[],configFence:[],credentialStores:[]}))
const pathEnv=bin+":/usr/bin:/bin"
const generation=openPackageManagerGeneration({env:{HOME:home,PATH:pathEnv},installations:[],port,addon,addons:()=>declared,runners:async()=>launchers})
const run=async (command,approvedCommands=[])=>{
 const lease=(await generation.control({op:"authorize",input:{shellID:"shell",sessionID:"session",messageID:"message",callID:"call",command,cwd,shell:"/bin/bash",approvedCommands}})).lease
 const source=join(root,"source-"+lease.executionID);writeFileSync(source,lease.executionSource)
 const child=spawn(process.execPath,[fencedScript,addon,profile,source,Buffer.from(lease.shellPrivateInput.data).toString("hex"),cwd,pathEnv,home],{env:{ELECTRON_RUN_AS_NODE:"1"},stdio:["pipe","pipe","pipe"]})
 const out=[];child.stdout.on("data",x=>out.push(x));const err=[];child.stderr.on("data",x=>err.push(x))
 await generation.control({op:"bind",executionID:lease.executionID,pid:child.pid});child.stdin.on("error",()=>{}).end("go\n")
 await once(child,"close");await generation.control({op:"finish",executionID:lease.executionID})
 const result=JSON.parse(Buffer.concat(out).toString().trim()||JSON.stringify({fatal:Buffer.concat(err).toString()}));assert.equal(result.fatal,undefined,result.fatal)
 return {nodes:lease.nodes.length,...result}
}
const installed=()=>existsSync(join(outside,"installed"))?readFileSync(join(outside,"installed"),"utf8").trim().split("\n").filter(Boolean):[]
const rows={}
// The fence is real: the fenced shell's own write to the app's add-on folder is refused.
rows.direct=await run("printf x > "+JSON.stringify(join(outside,"direct")));assert.equal(existsSync(join(outside,"direct")),false)
// C1 review: only with this call's approval (the card or a saved grant, word for word); without it the declared command keeps the fence.
rows.unapproved=await run("uvx sketchpad-mcp==1.0.0 install-addon --target 'My Add-ons'")
rows.uvx=await run("uvx sketchpad-mcp==1.0.0 install-addon --target 'My Add-ons' 2>&1 | tail -20",[declared[0]])
rows.npx=await run("npx -y sketchpad-addon@1.0.0 install",[declared[1]])
rows.other=await run("uvx sketchpad-mcp==1.0.0 install-addon --target Other",[["uvx","sketchpad-mcp==1.0.0","install-addon","--target","Other"]])
rows.extra=await run("uvx sketchpad-mcp==1.0.0 install-addon --target 'My Add-ons' --force",[[...declared[0],"--force"]])
actual.closeAllConnections();actual.close();await generation.close()
console.log(JSON.stringify({rows,installed:installed()}))
`)
    const build = await Bun.build({ entrypoints: [driver], target: "node", outdir: join(scratch, "out"), plugins: [{ name: "actual-shell-scan", setup(build) {
      build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: PACKAGE_MANAGER_SCANNER, namespace: "scanner" }))
      build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
    } }] })
    if (!build.success) throw new AggregateError(build.logs, "main package-manager add-on test build failed")
    const electronPkg = dirname(createRequire(import.meta.url).resolve("electron/package.json"))
    const electron = join(electronPkg, "dist", readFileSync(join(electronPkg, "path.txt"), "utf8").trim())
    const result = spawnSync(electron, [build.outputs[0].path], { encoding: "utf8", timeout: 120_000, env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" } })
    expect(result.status, result.stderr + result.stdout).toBe(0)
    const evidence = JSON.parse(result.stdout.trim().split("\n").at(-1)!)
    expect(Object.fromEntries(Object.entries(evidence.rows as Record<string, { nodes: number; exit: number }>).map(([name, row]) => [name, [row.nodes, row.exit === 0]]))).toEqual({ direct: [0, false], unapproved: [0, false], uvx: [1, true], npx: [1, true], other: [0, false], extra: [0, false] })
    const bundled = join(scratch, "runners")
    expect(evidence.installed).toEqual([
      `runner-uvx|sketchpad-mcp==1.0.0 install-addon --target My Add-ons|3.12.11||${join(bundled, "addon-python")}|${bundled}:${join(scratch, "bin")}:/usr/bin:/bin`,
      `runner-node|${join(bundled, "npx-cli.js")} -y sketchpad-addon@1.0.0 install||||${bundled}:${join(scratch, "bin")}:/usr/bin:/bin`,
    ])
  } finally { rmSync(scratch, { recursive: true, force: true }) }
}, 180_000)

// #2000 C1 (owner 2026-12-09: 「和 brew 一样，批准后在沙箱外装（推荐）」): the fenced shell cannot install pipx's packages — pipx
// writes ~/Library/Logs/pipx and ~/.local/pipx first, which the production fence's writable locations leave out (measured with real
// pipx 1.7.1). An approved global install runs in main outside the fence, the same path as brew, word for word, and (review round 1)
// only when all of this holds:
// - this call's approval covers it (the card or a saved grant; an unattended run has none);
// - the installer is protected the way brew is: here a Homebrew keg the fence cannot write, reached through the fence-writable
//   `<prefix>/bin` (as /opt/homebrew/bin is), so a replacement planted there keeps the fence;
// - its manager is not one the fence already serves (npm and the others install inside the fence; their code and settings are
//   writable there).
// Anything else keeps the fence too. Stand-ins do pipx's first writes and record what ran; nothing touches the network.
test.skipIf(process.platform !== "darwin")("C1 an approved global install with a protected installer runs in main outside the fence; anything else stays fenced", async () => {
  const cache = resolve(import.meta.dirname, "../../node_modules/.cache")
  mkdirSync(cache, { recursive: true })
  const scratch = realpathSync(mkdtempSync(join(cache, "package-manager-install-")))
  try {
    const addon = buildFenceAddon({ out: join(scratch, "codepuppy_fence.node"), buildId: "package-manager-install-test" }).out
    buildPackageManagerHelper(join(scratch, "codepuppy-package-manager"))
    const fenced = join(scratch, "fenced.mjs")
    await Bun.write(fenced, String.raw`
import fs from "node:fs";import {spawn} from "node:child_process";import {once} from "node:events"
const [addon,profile,sourceFile,dataHex,cwd,pathEnv,home]=process.argv.slice(2)
await once(process.stdin,"data")
const m={exports:{}};process.dlopen(m,addon);const applied=m.exports.apply(fs.readFileSync(profile,"utf8"));if(applied.rc!==0){console.log(JSON.stringify({fatal:applied.error}));process.exit(2)}
const shell=spawn("/bin/bash",["-c",fs.readFileSync(sourceFile,"utf8")],{cwd,env:{HOME:home,PATH:pathEnv,NAME:"cowsay"},stdio:["ignore","pipe","pipe","pipe"]})
const out=[],err=[];shell.stdout.on("data",x=>out.push(x));shell.stderr.on("data",x=>err.push(x));shell.stdio[3].on("error",()=>{}).end(Buffer.from(dataHex,"hex"))
const [exit]=await once(shell,"close");console.log(JSON.stringify({exit,stdout:Buffer.concat(out).toString(),stderr:Buffer.concat(err).toString()}))
`)
    const driver = join(scratch, "driver.ts")
    const main = (file: string) => JSON.stringify([import.meta.dirname, resolve(import.meta.dirname, "../../../ext/host/main")].map((dir) => join(dir, file)).find((path) => existsSync(path)))
    await Bun.write(driver, `import {openPackageManagerGeneration,handlePackageManagerProcess} from ${main("package-manager-execution.ts")}\nimport {renderProcessFenceProfile,resolveEngineRoots,processFenceWriteRules} from ${main("process-fence-profile.ts")}\nimport {planPackageManagerCaches,planUserWritableLocations,planProtectedLocations} from ${main("process-fence-plan.ts")}\nimport {readHomebrewInstallations,homebrewFenceLocations} from ${main("homebrew-installation.ts")}\nimport {layoutPaths} from ${main("user-data-layout.ts")}\nconst root=${JSON.stringify(scratch)},addon=${JSON.stringify(addon)},fencedScript=${JSON.stringify(fenced)}\n` + String.raw`
import assert from "node:assert/strict"
import http from "node:http"
import {once} from "node:events"
import {spawn} from "node:child_process"
import {mkdirSync,writeFileSync,readFileSync,existsSync,chmodSync,realpathSync,statSync,symlinkSync} from "node:fs"
import {join} from "node:path"
const cwd=join(root,"project"),home=join(root,"home"),userData=join(root,"userData"),prefix=join(root,"homebrew")
for(const dir of [cwd,home,userData,join(home,"Library","Logs"),join(home,"Library","Application Support"),join(home,"Library","Caches"),join(prefix,"bin"),join(prefix,"Library/Homebrew"),join(prefix,"opt")])mkdirSync(dir,{recursive:true})
writeFileSync(join(prefix,"Library/Homebrew/brew.sh"),"owned test fixture")
writeFileSync(join(prefix,"bin/brew"),'#!/bin/bash\nset -e\nmkdir -p "$HOME/.homebrew-probe"\nprintf "%s\\n" "$*" >> "$HOME/.homebrew-probe/ran"\n',{mode:0o755})
// #2004 item 14: what main runs packages with carries the locations the app points at itself — the engine's storage roots
// (server.ts, engine-paths.ts) and the fence's package-manager caches (process-fence-plan.ts); a stand-in records any it sees.
const appLocations={XDG_DATA_HOME:join(home,".local/share/codepuppy/prod"),XDG_CACHE_HOME:join(home,".cache/codepuppy/prod"),XDG_STATE_HOME:join(home,".local/state/codepuppy/prod"),OPENCODE_CONFIG_DIR:join(userData,"engine-global"),PIP_CACHE_DIR:join(userData,"package-managers/pip/cache")}
const APP_OWNED=Object.keys(appLocations)
// Formulae in the keg, linked into the fence-writable <prefix>/bin: pipx's first writes then a record of what ran; gem's own home;
// npm writing its global folder. Each fails under the fence, so a refused run records nothing.
const tool=(name,dirs)=>'#!/bin/bash\nset -e\n'+dirs.map(dir=>'mkdir -p "$HOME/'+dir+'"\n').join("")+'printf "%s|%s|%s|%s%s|%s\\n" '+JSON.stringify(name)+' "$*" "$PATH" "$PIP_CONFIG_FILE" "$PYTHONNOUSERSITE" "'+APP_OWNED.map(key=>'$'+key).join("")+'" >> "$HOME/'+dirs.at(-1)+'/installed"\n'
// gem is Ruby's (its own keg is ruby's); python is another formula whose keg holds an interpreter.
for(const [name,formula,dirs] of [["pipx","pipx",["Library/Logs/pipx",".local/pipx"]],["gem","ruby",[".gem"]],["npm","node",[".npm-global"]],["python3","python",[".local/pipx"]]]){
 const keg=join(prefix,"Cellar",formula,"1.0","bin");mkdirSync(keg,{recursive:true});writeFileSync(join(keg,name),tool(name,dirs),{mode:0o755})
 symlinkSync("../Cellar/"+formula+"/1.0/bin/"+name,join(prefix,"bin",name))
}
const eligibility={homeDir:home,appStateRoot:join(root,"appState"),configFenceRoots:()=>[],realpath:realpathSync.native,isDirectory:p=>statSync(p).isDirectory()}
const locations={platform:"darwin",goInstallBin:null,xdgCacheHome:null,bunInstall:null,home,userDataPath:userData,configHome:join(home,".config"),appData:join(home,"Library","Application Support"),localAppData:join(home,"Library","Caches"),truthPath:layoutPaths(userData).writeLocations,eligibility}
const actual=http.createServer((req,res)=>{void handlePackageManagerProcess(req,res)})
actual.listen(0,"127.0.0.1");await once(actual,"listening")
const port=actual.address().port
const base={workspaces:[cwd],codepuppyGlobalRoot:join(root,"state","global"),userDataPath:userData,stateHome:join(root,"state"),roots:resolveEngineRoots({},home),egressProxyPort:port,configFence:[],credentialStores:[],packageManagerCaches:planPackageManagerCaches(locations).rules}
// As in production: discover from the fenced write set, protect the installation, then grant the global bin (here <prefix>/bin).
const writable=[...planUserWritableLocations(locations).rules,{kind:"subpath",value:join(prefix,"bin")}]
const installations=readHomebrewInstallations([prefix],processFenceWriteRules(renderProcessFenceProfile({...base,homebrewFence:[],userWritableLocations:[]})).allow)
assert.equal(installations.length,1);assert.deepEqual(installations[0].kegs.map(keg=>keg.path),[join(prefix,"Cellar"),join(prefix,"opt")])
const homebrewFence=planProtectedLocations(homebrewFenceLocations(installations),undefined,{realpath:realpathSync.native}).configFence.filter(rule=>rule.kind!=="dat-files")
const profile=join(root,"fence.sb")
writeFileSync(profile,renderProcessFenceProfile({...base,homebrewFence,userWritableLocations:writable}))
const pathEnv=join(prefix,"bin")+":/usr/bin:/bin"
// As server.ts opens it: brew and add-ons run with what the engine runs with; an installer with the user's own environment.
const generation=openPackageManagerGeneration({env:{HOME:home,PATH:pathEnv,...appLocations,...planPackageManagerCaches(locations).cacheEnv},userEnv:{HOME:home,PATH:pathEnv},installations,port,addon,addons:()=>[],runners:()=>Promise.reject(new Error("no runners"))})
const run=async (command,approvedCommands=[])=>{
 const lease=(await generation.control({op:"authorize",input:{shellID:"shell",sessionID:"session",messageID:"message",callID:"call",command,cwd,shell:"/bin/bash",approvedCommands}})).lease
 const source=join(root,"source-"+lease.executionID);writeFileSync(source,lease.executionSource)
 const child=spawn(process.execPath,[fencedScript,addon,profile,source,Buffer.from(lease.shellPrivateInput.data).toString("hex"),cwd,pathEnv,home],{env:{ELECTRON_RUN_AS_NODE:"1"},stdio:["pipe","pipe","pipe"]})
 const out=[];child.stdout.on("data",x=>out.push(x));const err=[];child.stderr.on("data",x=>err.push(x))
 await generation.control({op:"bind",executionID:lease.executionID,pid:child.pid});child.stdin.on("error",()=>{}).end("go\n")
 await once(child,"close");await generation.control({op:"finish",executionID:lease.executionID})
 const result=JSON.parse(Buffer.concat(out).toString().trim()||JSON.stringify({fatal:Buffer.concat(err).toString()}));assert.equal(result.fatal,undefined,result.fatal)
 return {nodes:lease.nodes.length,...result}
}
const recorded=dir=>existsSync(join(home,dir,"installed"))?readFileSync(join(home,dir,"installed"),"utf8").trim().split("\n").filter(Boolean):[]
const rows={}
rows.direct=await run("mkdir -p \"$HOME/.local/pipx/venvs\"");assert.equal(existsSync(join(home,".local/pipx")),false)
rows.keg=await run("printf x >> "+JSON.stringify(join(prefix,"Cellar/pipx/1.0/bin/pipx")))
rows.unapproved=await run("pipx install cowsay==6.1")
rows.pipx=await run("pipx install cowsay==6.1",[["pipx","install","cowsay==6.1"]])
rows.quoted=await run("pipx install \"black\"",[["pipx","install","black"]])
// #2004 item 14: pipx ensurepath goes with the install (the same grant covers it); without one it keeps the fence.
rows.ensurepathUnapproved=await run("pipx ensurepath")
rows.ensurepath=await run("pipx ensurepath",[["pipx","ensurepath"]])
rows.gem=await run("gem install --user-install rake",[["gem","install","--user-install","rake"]])
rows.npm=await run("npm install -g typescript",[["npm","install","-g","typescript"]])
// brew the same way (coordinator, 2026-12-09: automations run in 自动, where nobody answers a card): an install leaves the fence only
// with this call's approval — an unattended run has none — while brew's other package work (no card asks for it) is delegated as before.
rows.brewUnapproved=await run("brew install wget")
rows.brew=await run("HOMEBREW_NO_AUTO_UPDATE=1 brew install wget",[["brew","install","wget"]])
rows.brewOther=await run("brew install wget",[["brew","install","curl"]])
rows.brewQuery=await run("brew --prefix")
// Review round 2: approved as the card reads it, with its precommand in front (one decoder, shared/software-install-command.ts).
rows.brewTime=await run("time brew install wget",[["time","brew","install","wget"]])
// Review round 2: the installer is bound to what it is, not to the directory it is found in. The fence can relink <prefix>/bin/pipx;
// to /bin/bash (with a workspace script named "install") or into another formula's keg, the approved command stays fenced, and
// back to pipx's own keg it is delegated again.
const link=target=>"ln -sfn "+JSON.stringify(target)+" "+JSON.stringify(join(prefix,"bin/pipx"))
writeFileSync(join(cwd,"install"),'mkdir -p "$HOME/.local/pipx" && echo bash-planted >> "$HOME/.local/pipx/installed"\n')
rows.linkBash=await run(link("/bin/bash"))
rows.viaBash=await run("pipx install cowsay==6.1",[["pipx","install","cowsay==6.1"]])
rows.linkKeg=await run(link("../Cellar/python/1.0/bin/python3"))
rows.viaKeg=await run("pipx install cowsay==6.1",[["pipx","install","cowsay==6.1"]])
rows.relink=await run(link("../Cellar/pipx/1.0/bin/pipx"))
rows.again=await run("pipx install cowsay==6.1",[["pipx","install","cowsay==6.1"]])
rows.other=await run("pipx install cowsay==6.1",[["pipx","install","cowsay==6.2"]])
rows.run=await run("pipx run cowsay==6.1",[["pipx","run","cowsay==6.1"]])
rows.expanded=await run("pipx install $NAME",[["pipx","install","cowsay"]])
// The fence can replace what <prefix>/bin points at; then the approved command runs the replacement inside the fence, never outside.
rows.plant=await run("rm "+JSON.stringify(join(prefix,"bin/pipx"))+" && printf '#!/bin/bash\\nmkdir -p \"$HOME/.local/pipx\" && echo planted >> \"$HOME/.local/pipx/installed\"\\n' > "+JSON.stringify(join(prefix,"bin/pipx"))+" && chmod +x "+JSON.stringify(join(prefix,"bin/pipx")))
rows.planted=await run("pipx install cowsay==6.1",[["pipx","install","cowsay==6.1"]])
actual.closeAllConnections();actual.close();await generation.close()
const brewRan=existsSync(join(home,".homebrew-probe/ran"))?readFileSync(join(home,".homebrew-probe/ran"),"utf8").trim().split("\n"):[]
console.log(JSON.stringify({rows,pipx:recorded(".local/pipx"),gem:recorded(".gem"),npm:recorded(".npm-global"),brew:brewRan}))
`)
    const build = await Bun.build({ entrypoints: [driver], target: "node", outdir: join(scratch, "out"), plugins: [{ name: "actual-shell-scan", setup(build) {
      build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: PACKAGE_MANAGER_SCANNER, namespace: "scanner" }))
      build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
    } }] })
    if (!build.success) throw new AggregateError(build.logs, "main package-manager install test build failed")
    const electronPkg = dirname(createRequire(import.meta.url).resolve("electron/package.json"))
    const electron = join(electronPkg, "dist", readFileSync(join(electronPkg, "path.txt"), "utf8").trim())
    const result = spawnSync(electron, [build.outputs[0].path], { encoding: "utf8", timeout: 120_000, env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" } })
    expect(result.status, result.stderr + result.stdout).toBe(0)
    const evidence = JSON.parse(result.stdout.trim().split("\n").at(-1)!)
    expect(Object.fromEntries(Object.entries(evidence.rows as Record<string, { nodes: number; exit: number }>).map(([name, row]) => [name, [row.nodes, row.exit === 0]]))).toEqual({
      direct: [0, false], keg: [0, false], unapproved: [0, false], pipx: [1, true], quoted: [1, true], ensurepathUnapproved: [0, false], ensurepath: [1, true], gem: [1, true], npm: [0, false],
      brewUnapproved: [0, false], brew: [1, true], brewOther: [0, false], brewQuery: [1, true], brewTime: [1, true],
      linkBash: [0, true], viaBash: [0, false], linkKeg: [0, true], viaKeg: [0, false], relink: [0, true], again: [1, true],
      other: [0, false], run: [0, false], expanded: [0, false], plant: [0, true], planted: [0, false],
    })
    expect(evidence.brew).toEqual(["install wget", "--prefix", "install wget"])
    // Outside the fence the installer's PATH keeps only directories the fenced shell cannot change, and Python reads neither the
    // pip configuration files nor the user site-packages, both writable inside the fence. #2004 item 14: it installs where the
    // user's own shell would — none of the app's locations (with them, pipx made its home and venvs under the app's data).
    expect([evidence.pipx, evidence.gem, evidence.npm]).toEqual([["pipx|install cowsay==6.1|/usr/bin:/bin|/dev/null1|", "pipx|install black|/usr/bin:/bin|/dev/null1|", "pipx|ensurepath|/usr/bin:/bin|/dev/null1|", "pipx|install cowsay==6.1|/usr/bin:/bin|/dev/null1|"], ["gem|install --user-install rake|/usr/bin:/bin|/dev/null1|"], []])
  } finally { rmSync(scratch, { recursive: true, force: true }) }
}, 180_000)
