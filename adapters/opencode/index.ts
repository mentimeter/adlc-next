import { spawn } from "node:child_process"; import { lstatSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs"; import { createHash } from
  "node:crypto"; import {dirname,isAbsolute,join,resolve} from "node:path"; import {createInterface} from "node:readline"; export default { id: "adlc-next",
  async setup(ctx) { const install = "adlc-next is unavailable: install adlc-next, put it on PATH, then run adlc-next doctor. It retries on a later call.";
  const recover = "adlc-next stopped or sent an invalid reply. Run adlc-next doctor or restart OpenCode. Call next before retrying done or approve.";
  const slow=op=>`adlc-next is still running but missed the ${op} time limit. Retry; if this repeats, run adlc-next doctor or restart OpenCode.`; const cwd =
  ctx.location.directory, opts = { cwd, stdio: ["pipe", "pipe", "ignore"] }, present = p => !!lstatSync(p, { throwIfNoEntry: false }); const bin = () => { try
  { return process.env.ADLC_NEXT_BIN || pinned() || "adlc-next"; } catch { return "adlc-next"; } }, pinned = () => { const p = JSON.parse(text(new
  URL("./binary.json", import.meta.url))); return isAbsolute(p) && statSync(p, { throwIfNoEntry: false })?.isFile() && p; }; const text = path => { if
  (!statSync(path).isFile()) throw new Error("Not a file"); return readFileSync(path, "utf8").trim(); }; const directory = (base, path) => { if (!path)
  throw new Error("Missing Git directory");const dir=realpathSync(resolve(base,path));if(!statSync(dir).isDirectory()) throw new Error("Not a Git directory");
  return dir; }; const openRun = async session => { try { if (process.env.GIT_DIR !== undefined || process.env.GIT_COMMON_DIR !== undefined) return true; let
  dir = realpathSync(cwd), dot = join(dir, ".git"), branch = git => /^ref: refs\/heads\/(.+)$/.exec(text(join(git, "HEAD")))?.[1]; while (!present(dot)) {
  const up = dirname(dir); if (up === dir) return false; dir = up; dot = join(dir, ".git"); } const git = directory(dir, statSync(dot).isDirectory() ? dot :
  /^gitdir: (.+)$/.exec(text(dot))?.[1]), common = join(git, "commondir"); const root = join(present(common) ? directory(git, text(common)) : git,
  "adlc-next"), runs = join(root, "runs"), head = branch(git); const chain = async id => { const seen = new Set(); while (id != null) { if (typeof id !==
  "string" || !id || seen.has(id) || seen.size > 32) throw 0; seen.add(id); const file = join(root, "sessions", Buffer.from(id).toString("hex")), info = await
  ctx.session.get({ sessionID: id }); const saved = present(file) ? readFileSync(file, "utf8") : null, live = info?.parentID ?? null; if (!info || (saved !==
  null && live !== null && saved !== live)) throw 0; id = live ?? saved; } return seen; }; if (!present(runs)) return false; let caller; if (!session)
  return true; for (const name of readdirSync(runs)) { if (!/^T-[0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(name)) continue; const s = JSON.parse(text(join(runs, name,
  "state.json"))); if (["finished", "stopped"].includes(s?.status)) continue; if (s?.status !== "open" || !head || typeof s.branch !== "string" || !s.branch
  || [head, `heads/${head}`].includes(s.branch)) return true; if (typeof s.session !== "string" || (s.sessions !== undefined && !Array.isArray(s.sessions)))
  return true; caller ??= await chain(session); for (const id of [s.session, ...(s.sessions ?? [])]) if (!id || [...await chain(id)].some(m => caller.has(m)))
  return true; } return false; } catch { return true; } }; const calls = new Map(), parents = new Map(), wakes = new Map(), requests = new Map(), notices =
  new Set(), nonces = []; const isRead = tool => ["read", "glob", "grep", "list"].includes(tool), scope = e => JSON.stringify([e.sessionID, e.messageID]),
  callID=e=>JSON.stringify([e.sessionID,e.messageID,e.id,e.tool]), tracked=e=>!["adlc_next", "execute"].includes(e.tool); const prune = () => { for (const [id,
  c] of calls) if (!c.admitted && Date.now() - c.at >= 10000) calls.delete(id); }; const finish = e => { if (!tracked(e)) return; const id = callID(e), c =
  calls.get(id); if (c && --c.count === 0) calls.delete(id); }; const abort = new AbortController(); let serial = 0, core; const start = () => { const pending
  = new Map(), c = core = { pending }; let child, lines, timer, stall, late, spawned = false; const stop = c.stop = () => { if (c !== core || c.failure)
  return; c.failure = new Error(spawned ? recover : install); c.failedAt = Date.now(); for (const t of [timer, stall, ...wakes.values()]) clearTimeout(t);
  wakes.clear(); for (const p of pending.values()) p.reject(c.failure); pending.clear(); lines?.close(); child?.kill(); }; try { child = c.child =
  spawn(bin(), ["serve"], opts); } catch { stop(); return; } c.ready = new Promise(done => { child.once("spawn", () => { spawned = true; done(); });
  child.once("error", done); }); lines = createInterface({ input: child.stdout }); lines.on("close", stop); child.on("error", stop).on("exit", stop);
  child.stdin.on("error", stop); c.arm = () => { clearTimeout(timer); const [id, p] = pending.entries().next().value ?? []; if (p && late === undefined) timer
 = setTimeout(() => { late = id; stall = setTimeout(stop, 60000); if (!/^(done|approve|turn-ended)$/.test(p.op)) p.reject(Object.assign(new Error(slow(p.op)), {
  late:true })); },p.timeout); }; lines.on("line",line=>{ if(c!==core||c.failure)return; try { const r=JSON.parse(line),p=pending.get(r?.id),head=r?.id===
  pending.keys().next().value; if(!p||(late!=null&&r.id!==late))return stop(); if("replyTimeoutMs" in r||"phase" in r||"stage" in r){const ms=r.replyTimeoutMs,
  phase="phase" in r,stage="stage" in r; if(!head||!Number.isInteger(ms)||ms<=0||ms>2147483647||p.budgetPhase===2||(phase?(stage||r.phase!=="publication"||
  !p.canPublish):(stage?!["git","issue","judge"].includes(r.stage):p.budgetPhase!==0)))return stop();p.budgetPhase=phase?2:1;p.timeout=ms;if(late!=null){
  clearTimeout(stall);stall=setTimeout(stop,ms);}else c.arm();return;}if(late!=null){clearTimeout(stall);late=undefined;}notices.clear();pending.delete(r.id);
  if(head)c.arm();p.resolve(r);}catch{stop();}});};start();const connection=async()=>{if(core.failure&&!abort.signal.aborted&&Date.now()-core.failedAt>=5000)
  start();const c=core;await c.ready;return c;};const ask=async(session,op,args={},c)=>{c??=await connection();if(c.failure)throw c.failure;const id=++serial,
  {pending}=c;return new Promise((resolve,reject)=>{pending.set(id,{op,resolve,reject,budgetPhase:0,timeout:10000,canPublish:/^(start|done)$/.test(op)});if(
  pending.size===1)c.arm();c.child.stdin.write(JSON.stringify({...args,id,session,op,replyBudget:true,replyPhases:true})+"\n");});};const report=(session,
  parentSession,dispatch,messages)=>ask(session,"usage",{parentSession,
  source: "opencode", semantics: "opencode-v2", dispatch, messages }), fingerprints = new Map(), reports = new Map(); const reportTurn = sessionID => { const
  job = (reports.get(sessionID) ?? Promise.resolve()).then(async () => { const parent = (await ctx.session.get({ sessionID })).parentID ?? null, messages =
  [], changed = new Map(); for (const { type, id, model, agent, time, finish, error, tokens, cost } of await ctx.session.context({ sessionID })) if (type ===
  "assistant"){const raw={id,model,agent,time,finish,error:!!error,tokens,cost},key=JSON.stringify([sessionID,id]),value=JSON.stringify(raw);
  if(fingerprints.get(key)!==value){messages.push(raw);changed.set(key,value);}}while(messages.length&&!abort.signal.aborted){const b=messages.splice(0,200);
  await report(sessionID,parent,null,b);for(const raw of b){const key=JSON.stringify([sessionID,raw.id]);fingerprints.set(key,changed.get(key));}}
  }).catch(()=>{}).finally(()=>{if(reports.get(sessionID)===job)reports.delete(sessionID);});reports.set(sessionID,job);}; await ctx.tool.hook("execute.before",
  async e => { prune(); const { sessionID, tool } = e, id = callID(e), entry = calls.get(id) ?? { key: scope(e), at: Date.now(), count: 0, admitted: false };
  if (tracked(e)) { entry.count++; calls.set(id, entry); } let c; try { c = await connection(); if (c.failure) throw c.failure; if (!parents.has(sessionID))
  parents.set(sessionID, (await ctx.session.get({ sessionID })).parentID ?? null); const r = await ask(sessionID, "tool-before", { tool, args: e.input,
  parentSession: parents.get(sessionID) }, c); if (r.ok !== true || r.decision !== "allow") throw new Error([r.reason ?? r.refusal?.message ??
  "The core did not allow this call.", r.next ?? r.refusal?.next ?? "Call adlc_next with action next."].join(" ")); } catch (error) { const read =
  isRead(tool); if (!((c?.failure && error === c.failure) || error?.late) || (!read && (tool === "adlc_next" || await openRun(sessionID)))) { finish(e);
  throw error;}if(!read&&!notices.has(sessionID)){notices.add(sessionID);const text=`${error.message} Tools still work because no adlc-next run is open here.`;
  void Promise.resolve().then(() => ctx.session.synthetic({ sessionID, text, resume: false })).catch(() => {}); } } if (tracked(e)) { entry.admitted = true;
  calls.set(id, entry); } if (tool === "subagent") { const { agent, model, prompt } = e.input ?? {}; entry.dispatch = { call: e.id, startedAt: entry.at,
  agent: agent ?? null, model: model ?? null, briefSha256: typeof prompt === "string" ? createHash("sha256").update(prompt).digest("hex") : null }; } });
const chat = input => new Promise(resolve => { let out = ""; const p = spawn(bin(), ["approve", "--chat"], opts), t = setTimeout(() => p.kill(), 600000);
  p.stdout.on("data", d => { out += d; }); p.on("error", () => resolve(null)); p.stdin.on("error", () => {}); p.stdin.end(JSON.stringify(input));
  p.on("close", () => { clearTimeout(t); try { resolve(JSON.parse(out)); } catch { resolve(null); } }); }); await ctx.tool.hook("execute.after", async e => {
  const dispatch=calls.get(callID(e))?.dispatch; finish(e); const {result,sessionID}=e, child=e.tool === "subagent" && (result?.output?.sessionID ??
  result?.metadata?.sessionID); if(dispatch && typeof child === "string" && child) void report(child,sessionID,dispatch,[]).catch(()=>{}); if(e.status !==
  "completed" || !result || (e.tool !== "question" && !e.tool.toLowerCase().endsWith("openchamber_render"))) return; const r=await chat({...result.output,
  output:result.output,content:result.content,metadata:result.metadata,session:sessionID,tool:e.tool,input:e.input,nonces:[...nonces]}); if(r?.text) result.content=[...(e.tool === "question" ? [] : result.content ?? []),
  {type:"text",text:r.text}]; }); const titles = new Map(), writes = new Map(), applyTitle = (sessionID, title, check = false) => {
  if (abort.signal.aborted || (!check && typeof title !== "string")) return; const key = `session-title:${sessionID}`; writes.set(sessionID,
  (writes.get(sessionID) ?? Promise.resolve()).then(async () => { const last = titles.get(sessionID) ?? await ctx.storage?.get(key); if (last?.locked ||
  (check ? !last?.grace : last?.title === title)) return; if (check) title = last.title; const { title: current } = await ctx.session.get({ sessionID }),
  changed = last && current !== last.title; const locked = !check && changed && Date.now() >= last.grace; if (!locked && (!check || changed)) await
  ctx.session.update({ sessionID, title }); const saved = locked ? { ...last, locked } : { title, grace: check || changed ? 0 : last?.grace ?? Date.now() +
  30000 }; titles.set(sessionID, saved); if (!last) setTimeout(() => applyTitle(sessionID, null, true), 30000).unref(); await ctx.storage?.set(key, saved);
  }).catch(() => {})); }; const capabilities = { toolHook: true, subagents: true, modelPerDispatch: true, turnEnded: true, questions: true, notifications:
  false, commandExpansion: true, approvalPrompt: true, confirmPrompt: true, approvalPage: false, usage: true }; const s=()=>({type:"string"}); await ctx.tool.
 transform(e=>e.add({name:"adlc_next",options:{codemode:false},description:"Follow the core's step packet. Relay owner questions/refusals verbatim; fix agent "+
"ones privately.",input:{type:"object",properties:{action:{...s(),enum:["start","next","done","answer","approve","status","why","confirm"]},request:s(),run:s(),
  step:s(),question:s(),text:s(),reply:s(),kind:s(),params:{type:"object"},reason:s()},required:["action"],additionalProperties:false},execute:async ({action,
  ...args},context) => { const {sessionID}=context; if(action==="start" && requests.has(sessionID)) args.request=requests.get(sessionID); if(action==="done") {
  const key=scope(context), until=Date.now()+120000; try { await new Promise(resolve=>setTimeout(resolve,0)); for (;;) { prune(); if(![...calls.values()]
  .some(c=>c.key===key) || Date.now()>=until) break; if(context.signal.aborted) throw new Error("The call was cancelled. Call next to resume.");
  await new Promise(resolve=>setTimeout(resolve,10)); } } finally { for(const [id,c] of calls) if(c.key===key) calls.delete(id); } }
  if(["start","next"].includes(action)){const {model}=await ctx.session.get({sessionID}),providerID=model?.providerID ?? ctx.options?.modelProvider;
  args.harness={modelProvider:providerID,modelNaming:"provider-prefix",agents:["general"],defaultAgent:"general"};let timer;try{const base=(await Promise.race([
  ctx.provider?.get({providerID}),new Promise(resolve=>{timer=setTimeout(resolve,2000);})]))?.settings?.baseURL;if(typeof base==="string"){
  const url=new URL(base);args.harness.modelBaseURL=url.origin+url.pathname;}}catch{}finally{clearTimeout(timer);}} let page=false; if(action==="start")try{
  page=(await ctx.tool.list()).some(t=>t.id.toLowerCase().endsWith("openchamber_render"));}catch{} const r=await ask(sessionID,action,{...args,...(action === "start" ? {capabilities:{...capabilities,approvalPage:page}} : {})}); if(typeof r.forward === "string") {nonces.push(r.forward);if(nonces.length > 64) nonces.shift();}
  delete r.forward; if(action === "start" && (r.ok === true || r.refusal?.code === "run-open")) requests.delete(sessionID); if(action !== "why")
  applyTitle(sessionID,r.sessionTitle); return {content:JSON.stringify(r)}; } })); await ctx.command.transform(editor => editor.add({name:"adlc-next",
  description:"Start or resume a change.",execute:async ({sessionID,prompt,delivery}) => { const r=await ask(sessionID,"command",{arguments:prompt.text});
  if(r.request != null) requests.set(sessionID,r.request); else requests.delete(sessionID); if(!r.ok) throw new Error(`${r.refusal.message} ${r.refusal.next}`);
  await ctx.session.prompt({...prompt,sessionID,text:r.text,delivery}); } })); const wake=async(id,s=false,turnId,g)=>{try{const clear=()=>{clearTimeout(
  wakes.get(id));wakes.delete(id)};clear();const r=await ask(id,"turn-ended",{wake:s,turnId,wakeGeneration:g}),ms=r.wakeAfterMs;clear();if(Number.isFinite(ms)&&
  ms>=0)wakes.set(id,setTimeout(()=>void wake(id,true,r.wakeId,r.wakeGeneration),ms));if(r.duplicate)return;applyTitle(id,r.sessionTitle);if(r.nudge){try{
  await ctx.session.synthetic({sessionID:id,text:r.nudge,resume:true})}catch{await ctx.session.prompt({sessionID:id,text:r.nudge,delivery:"queue"})}}}catch{
  /* The next write reports how to recover the core. */}};void(async()=>{for await(const e of ctx.event.subscribe({types:["session.execution.succeeded"],
  signal:abort.signal})){await wake(e.data.sessionID,false,e.id);reportTurn(e.data.sessionID);}})().catch(()=>{});return()=>{abort.abort();core.stop();};} };
