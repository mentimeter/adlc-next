// service/main.ts
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { existsSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { timingSafeEqual } from "node:crypto";
// node_modules/@openchamber/sdk/dist/scrollbar-style.js
var GUEST_SCROLLING_ATTRIBUTE = "data-oc-scrolling";
var GUEST_SCROLLBAR_CSS = `
:root {
  /* Quiet at rest like the app's own thumbs; hover gives a clear grab target. */
  --oc-scrollbar-thumb: color-mix(in srgb, var(--oc-muted, currentColor) 18%, transparent);
  --oc-scrollbar-thumb-hover: color-mix(in srgb, var(--oc-muted, currentColor) 36%, transparent);
  scrollbar-gutter: stable;
}
* {
  scrollbar-width: thin;
  scrollbar-color: transparent transparent;
}
:hover, [${GUEST_SCROLLING_ATTRIBUTE}] {
  scrollbar-color: var(--oc-scrollbar-thumb) transparent;
}
/* Chromium's standard scrollbar properties otherwise override its pseudo-elements. */
@supports selector(::-webkit-scrollbar) {
  *, :hover, [${GUEST_SCROLLING_ATTRIBUTE}] { scrollbar-width: auto; scrollbar-color: auto; }
  ::-webkit-scrollbar { width: 6px; height: 6px; background: transparent; }
  ::-webkit-scrollbar-track { background: transparent; }
  ::-webkit-scrollbar-thumb {
    background: transparent;
    border-radius: 999px;
    min-width: 24px;
    min-height: 24px;
  }
  :hover::-webkit-scrollbar-thumb, [${GUEST_SCROLLING_ATTRIBUTE}]::-webkit-scrollbar-thumb { background: var(--oc-scrollbar-thumb); }
  ::-webkit-scrollbar-thumb:hover { background: var(--oc-scrollbar-thumb-hover); }
  ::-webkit-scrollbar-corner { background: transparent; }
  ::-webkit-scrollbar-button { display: none; width: 0; height: 0; }
}
@media (forced-colors: active) {
  *, :hover, [${GUEST_SCROLLING_ATTRIBUTE}] { scrollbar-color: auto; }
  ::-webkit-scrollbar-thumb, ::-webkit-scrollbar-thumb:hover { background: CanvasText; }
}
`;
function installGuestScrollbarActivity(doc) {
  const root = doc.documentElement;
  if (root.hasAttribute("data-oc-scrollbar-activity"))
    return;
  root.setAttribute("data-oc-scrollbar-activity", "");
  const timers = new WeakMap;
  doc.addEventListener("scroll", (event) => {
    const target = event.target === doc ? root : event.target;
    if (!(target instanceof Element))
      return;
    if (!target.hasAttribute("data-oc-scrolling"))
      target.setAttribute("data-oc-scrolling", "");
    const pending = timers.get(target);
    if (pending !== undefined)
      clearTimeout(pending);
    timers.set(target, setTimeout(() => {
      timers.delete(target);
      target.removeAttribute("data-oc-scrolling");
    }, 1000));
  }, { capture: true, passive: true });
}
var GUEST_SCROLLBAR_SCRIPT = `(${installGuestScrollbarActivity.toString()})(document);`;
// node_modules/@openchamber/sdk/dist/manifest.js
var GUEST_PROVIDER_LOGO_BYTES_MAX = 1024 * 1024;
var TRACKER_URL_TOKENS = ["{id}", "{segment}", "{segments+}"];
var TRACKER_URL_TOKEN_SET = new Set(TRACKER_URL_TOKENS);
// node_modules/@openchamber/sdk/dist/session-events.js
var GUEST_SESSION_EVENT_TYPES = [
  "turn-finished",
  "turn-failed",
  "permission-asked",
  "question-asked",
  "turn-started",
  "session-created",
  "session-archived",
  "session-deleted"
];
var SESSION_EVENTS_WIRE_VERSION = 1;
var SESSION_EVENTS_IDLE_MS = 10 * 60000;
var EVENT_TYPES = new Set(GUEST_SESSION_EVENT_TYPES);
var isGuestSessionEventType = (value) => EVENT_TYPES.has(value);
var readSessionEventRequest = (body) => {
  let wire;
  try {
    const parsed = JSON.parse(body);
    if (Object(parsed) !== parsed || parsed === null)
      return null;
    wire = parsed;
  } catch {
    return null;
  }
  const { v, requestId, event, content } = wire;
  if (v !== SESSION_EVENTS_WIRE_VERSION)
    return null;
  if (String(requestId) !== requestId || requestId.length === 0)
    return null;
  if (Object(event) !== event || event === undefined)
    return null;
  const { id, type, at, session, project, linked, permission, question } = event;
  if (String(id) !== id || id.length === 0)
    return null;
  if (String(type) !== type || !isGuestSessionEventType(type))
    return null;
  if (!Number.isFinite(at))
    return null;
  if (Object(session) !== session || session === undefined)
    return null;
  const sessionId = session.id;
  if (String(sessionId) !== sessionId || sessionId.length === 0)
    return null;
  const parentId = session.parentId;
  if (parentId !== null && (String(parentId) !== parentId || parentId.length === 0))
    return null;
  if (Object(project) !== project || project === undefined)
    return null;
  const directory = project.directory;
  if (directory !== null && (String(directory) !== directory || directory.length === 0))
    return null;
  if (!Array.isArray(linked))
    return null;
  const request = {
    v: SESSION_EVENTS_WIRE_VERSION,
    requestId,
    event: { id, type, at: Number(at), session: { id: sessionId, parentId }, project: { directory }, linked }
  };
  if (permission !== undefined) {
    if (Object(permission) !== permission)
      return null;
    const permissionRequestId = permission.requestId;
    if (String(permissionRequestId) !== permissionRequestId || permissionRequestId.length === 0)
      return null;
    request.event.permission = { requestId: permissionRequestId };
  }
  if (question !== undefined) {
    if (Object(question) !== question)
      return null;
    const { kind, id: questionId } = question;
    if (kind !== "form" && kind !== "page")
      return null;
    if (String(questionId) !== questionId || questionId.length === 0)
      return null;
    request.event.question = { kind, id: questionId };
  }
  if (content !== undefined) {
    if (Object(content) !== content || content.type !== type)
      return null;
    request.content = content;
  }
  return request;
};
// node_modules/@openchamber/sdk/dist/service-host.js
var SERVICE_HOST_PATH = "/service/call";
var OPENCHAMBER_HOST_CALLBACK_URL_ENV = "OPENCHAMBER_HOST_CALLBACK_URL";
var SERVICE_HOST_TIMEOUT_MS = 30000;
var SERVICE_SCHEDULE_IDLE_MS = 10 * 60000;
var MENTIONS_IDLE_MS = 10 * 60000;
class ServiceHostError extends Error {
  code;
  status;
  constructor(message, code, status) {
    super(message);
    this.name = "ServiceHostError";
    this.code = code;
    this.status = status;
  }
}
var createServiceHost = ({ env }) => {
  const call = async (method, input) => {
    const base = env[OPENCHAMBER_HOST_CALLBACK_URL_ENV];
    const token = env.OPENCHAMBER_SERVICE_TOKEN;
    if (!base || !token)
      throw new ServiceHostError("This service was not started by OpenChamber.", "HOST_UNAVAILABLE", 0);
    let response;
    try {
      response = await fetch(`${base.replace(/\/+$/, "")}${SERVICE_HOST_PATH}`, {
        method: "POST",
        headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
        body: JSON.stringify({ method, input }),
        signal: AbortSignal.timeout(SERVICE_HOST_TIMEOUT_MS)
      });
    } catch {
      throw new ServiceHostError("OpenChamber did not answer.", "HOST_UNAVAILABLE", 0);
    }
    const body = await response.json().catch(() => null);
    if (response.ok && body?.result !== undefined)
      return body.result;
    throw new ServiceHostError(body?.error?.message ?? `OpenChamber answered HTTP ${response.status}.`, body?.error?.code ?? "HOST_UNAVAILABLE", response.status);
  };
  return {
    sessions: {
      start: (input) => call("sessions.start", input),
      send: (sessionId, prompt) => call("sessions.send", { sessionId, prompt }),
      retry: (sessionId) => call("sessions.retry", { sessionId }),
      status: (sessionId) => call("sessions.status", { sessionId }),
      lastReply: (sessionId) => call("sessions.lastReply", { sessionId }),
      stop: (sessionId) => call("sessions.stop", { sessionId }),
      answerPermission: (sessionId, requestId, answer) => call("sessions.answerPermission", { sessionId, requestId, ...answer }),
      answerForm: (sessionId, formId, values, message) => call("sessions.answerForm", { sessionId, formId, values, ...message === undefined ? {} : { message } })
    },
    setInstructions: (directory, text) => call("instructions.set", { directory, text }),
    emit: (topic, data) => call("panels.emit", { topic, data }),
    readSettings: () => call("settings.read", {}).then(({ settings }) => settings),
    readLocale: () => call("locale.read", {}).then(({ locale }) => locale),
    opencodePlugin: {
      getOptions: () => call("opencodePlugin.getOptions", {}),
      setOptions: (options, update) => {
        const input = { options };
        if (update?.unset !== undefined)
          input.unset = update.unset;
        if (update?.replace !== undefined)
          input.replace = update.replace;
        return call("opencodePlugin.setOptions", input);
      }
    },
    needsConfiguration: (message) => call("status.set", { needsConfiguration: message }),
    setMark: (target, mark) => call("marks.set", { target, mark }),
    notify: (input) => call("notifications.send", input),
    providerAccounts: {
      list: () => call("providerAccounts.list", {}).then(({ providers }) => providers),
      activate: (input) => call("providerAccounts.activate", input)
    }
  };
};
// node_modules/@openchamber/sdk/dist/waits.js
var WAITS_WIRE_VERSION = 1;
var parseBody = (body) => {
  try {
    const parsed = JSON.parse(body);
    return Object(parsed) === parsed && parsed !== null && !Array.isArray(parsed) ? parsed : null;
  } catch {
    return null;
  }
};
var argsOf = (wire) => {
  if (Object(wire) !== wire || wire === undefined || Array.isArray(wire))
    return null;
  const args = {};
  for (const [name, entry] of Object.entries(wire)) {
    if (String(entry) !== entry && !Number.isFinite(entry) && entry !== true && entry !== false)
      return null;
    args[name] = entry;
  }
  return args;
};
var readWaitStartRequest = (body) => {
  const wire = parseBody(body);
  if (!wire || wire.v !== WAITS_WIRE_VERSION)
    return null;
  const { requestId, wait } = wire;
  if (String(requestId) !== requestId || requestId.length === 0)
    return null;
  if (Object(wait) !== wait || wait === undefined)
    return null;
  const { id, type, session } = wait;
  if (String(id) !== id || id.length === 0 || String(type) !== type || type.length === 0)
    return null;
  const args = argsOf(wait.args);
  if (!args)
    return null;
  if (Object(session) !== session || session === undefined)
    return null;
  const sessionId = session.id;
  if (String(sessionId) !== sessionId || sessionId.length === 0)
    return null;
  const directory = session.directory;
  if (directory !== null && (String(directory) !== directory || directory.length === 0))
    return null;
  return { v: WAITS_WIRE_VERSION, requestId, wait: { id, type, args, session: { id: sessionId, directory } } };
};
var readWaitStopRequest = (body) => {
  const wire = parseBody(body);
  if (!wire || wire.v !== WAITS_WIRE_VERSION)
    return null;
  const { requestId, wait } = wire;
  if (String(requestId) !== requestId || requestId.length === 0)
    return null;
  if (Object(wait) !== wait || wait === undefined || wait.state === undefined)
    return null;
  const { id, type, state } = wait;
  if (String(id) !== id || id.length === 0 || String(type) !== type || type.length === 0)
    return null;
  const args = argsOf(wait.args);
  if (!args)
    return null;
  return { v: WAITS_WIRE_VERSION, requestId, wait: { id, type, args, state } };
};
var readWaitCheckRequest = (body) => {
  const wire = parseBody(body);
  if (!wire || wire.v !== WAITS_WIRE_VERSION)
    return null;
  const { requestId } = wire;
  if (String(requestId) !== requestId || requestId.length === 0 || !Array.isArray(wire.waits))
    return null;
  const waits = [];
  for (const entry of wire.waits) {
    if (Object(entry) !== entry || entry.state === undefined)
      return null;
    const { id, type, state } = entry;
    if (String(id) !== id || id.length === 0 || String(type) !== type || type.length === 0)
      return null;
    const args = argsOf(entry.args);
    if (!args)
      return null;
    waits.push({ id, type, args, state });
  }
  return { v: WAITS_WIRE_VERSION, requestId, waits };
};
// node_modules/@openchamber/sdk/dist/file-editor.js
var patternExpressions = new Map;
// node_modules/@openchamber/sdk/dist/opencode-plugin.js
var RESERVED_OPTION_KEYS = new Set(["prototype", "constructor"]);
// node_modules/@openchamber/sdk/dist/contract.js
var GUEST_FILE_STAT_KINDS = ["file", "directory", "other", "missing"];
var GUEST_GENERATE_LATE_KEEP_MS = 60 * 60000;
var HOST_REQUEST_ERROR_CODES = [
  "HOST_UNAVAILABLE",
  "HOST_TIMEOUT",
  "HOST_REJECTED",
  "DISCONNECTED",
  "DISABLED",
  "BAD_PATH",
  "NO_INTEGRATION",
  "NO_SERVICE",
  "SERVICE_FAILED",
  "REQUEST_FAILED",
  "RESPONSE_TOO_LARGE",
  "NO_SESSION",
  "SESSION_BUSY",
  "NOT_GRANTED",
  "NO_DIRECTORY",
  "NOT_FOUND",
  "FILE_TOO_LARGE",
  "DENIED",
  "NO_MODEL",
  "MODEL_FAILED",
  "TOO_MANY_NOTIFICATIONS",
  "UNSUPPORTED"
];
var SERVICE_STATUS_VALUES = ["stopped", "starting", "ready", "failed"];
var hostRequestErrorCodeSet = new Set(HOST_REQUEST_ERROR_CODES);
var serviceStatusSet = new Set(SERVICE_STATUS_VALUES);
var fileStatKindSet = new Set(GUEST_FILE_STAT_KINDS);
var HOST_PUSH_TYPES = new Set([
  "workspace",
  "shells",
  "knowledge",
  "workflow-runs",
  "ready",
  "directory",
  "session",
  "connection",
  "settings",
  "opencode-plugin-options",
  "session-lifecycle",
  "item",
  "resolve",
  "action",
  "service-event",
  "status-control-event",
  "popover-closed",
  "file-open",
  "file-snapshot",
  "file-saved",
  "generate-late",
  "microphone-audio",
  "microphone-ended"
]);
// node_modules/@openchamber/sdk/dist/service-providers.js
var BROWSER_CONTROL_ACTIONS = [
  "browser.open",
  "browser.snapshot",
  "browser.click",
  "browser.type",
  "browser.select",
  "browser.scroll",
  "browser.back",
  "browser.forward",
  "browser.inspect",
  "browser.capture",
  "browser.resize",
  "browser.close"
];
var BROWSER_PROVIDER_IDLE_MS = 10 * 60000;
var CONTROL_ACTIONS = new Set(BROWSER_CONTROL_ACTIONS);
var SOURCE_CONTROL_PROVIDER_IDLE_MS = 10 * 60000;
var NOTIFICATIONS_PROVIDER_IDLE_MS = 10 * 60000;
var TRACKER_PROVIDER_IDLE_MS = 10 * 60000;
var QUOTA_PROVIDER_IDLE_MS = 10 * 60000;
// node_modules/@openchamber/sdk/dist/service-surface.js
var SURFACE_CONTROLLERS = ["none", "agent", "user"];
var CONTROLLERS = new Set(SURFACE_CONTROLLERS);
// src/shared/model.ts
var ARCHIVABLE = new Set(["done", "stopped", "failed", "abandoned"]);
var startedAt = (run) => run.times?.started ?? 0;
function pickChatRun(runs) {
  const open = runs.find((run) => !ARCHIVABLE.has(run.state));
  if (open)
    return open;
  let picked;
  for (const run of runs)
    if (!picked || startedAt(run) > startedAt(picked))
      picked = run;
  return picked;
}

// service/main.ts
var PORT = Number(process.env.OPENCHAMBER_SERVICE_PORT ?? "0");
var TOKEN = process.env.OPENCHAMBER_SERVICE_TOKEN ?? "";
var DATA_DIR = process.env.OPENCHAMBER_SERVICE_DATA_DIR ?? "";
var host = createServiceHost({ env: process.env });
var POLL_MS = 3000;
var IDLE_AFTER_MS = 60000;
var SESSION_ID = /^ses_[A-Za-z0-9]+$/;
var backendSpawning = false;
var state = {
  backend: null,
  restartAt: 0,
  restartDelay: 2000,
  snapshot: null,
  version: 0,
  snapshotText: "",
  questions: {},
  instructions: new Map,
  alerted: new Set,
  lastFrameAt: 0,
  idleSent: true,
  notifyQueue: [],
  notifySentAt: [],
  notifyDraining: false,
  notifyTimer: null,
  settings: {}
};
async function readSettings() {
  try {
    return await host.readSettings();
  } catch {
    return state.settings;
  }
}
function emitChanged() {
  host.emit("changed", { at: Date.now() }).catch(() => {});
}
function findBinary(settings) {
  const configured = String(settings["adlc-path"] ?? "").trim();
  if (configured) {
    try {
      if (existsSync(configured) || configured === "adlc-next")
        return configured;
    } catch {}
    return configured;
  }
  const home = homedir();
  const candidates = ["adlc-next", join(home, ".cargo/bin/adlc-next"), "/opt/homebrew/bin/adlc-next", "/usr/local/bin/adlc-next", join(home, ".local/bin/adlc-next")];
  for (const candidate of candidates) {
    if (candidate === "adlc-next" || existsSync(candidate))
      return candidate;
  }
  return null;
}
function scheduleRestart(settings) {
  state.restartAt = Date.now() + state.restartDelay;
  state.restartDelay = Math.min(60000, state.restartDelay * 2);
}
function dashboardFolder(settings) {
  const home = homedir();
  const named = String(settings["repos-file"] ?? "").trim();
  const stateDir = String(settings["state-dir"] ?? "").trim() || join(home, ".local", "state");
  const file = named || join(stateDir, "adlc", "repos.json");
  let repos = [];
  try {
    const doc = JSON.parse(readFileSync(file, "utf8"));
    if (Array.isArray(doc.repos))
      repos = doc.repos;
  } catch {
    return home;
  }
  for (const entry of repos) {
    if (typeof entry !== "string" || !isAbsolute(entry) || !entry.endsWith("/.git"))
      continue;
    const top = dirname(entry);
    try {
      if (statSync(join(top, ".git")).isDirectory())
        return top;
    } catch {}
  }
  return home;
}
async function startBackend() {
  if (state.backend || backendSpawning)
    return;
  backendSpawning = true;
  const settings = await readSettings();
  state.settings = settings;
  const binary = findBinary(settings);
  if (!binary) {
    backendSpawning = false;
    host.needsConfiguration("adlc-next was not found. Install it, or set its path in Settings → Extensions → ADLC.").catch(() => {});
    scheduleRestart(settings);
    return;
  }
  const home = homedir();
  const extraPath = [join(home, ".cargo/bin"), "/opt/homebrew/bin", "/usr/local/bin", join(home, ".local/bin")].join(":");
  const env = { ...process.env, PATH: `${extraPath}:${process.env.PATH ?? ""}` };
  const xdg = String(settings["state-dir"] ?? "").trim();
  if (xdg)
    env.XDG_STATE_HOME = xdg;
  const repos = String(settings["repos-file"] ?? "").trim();
  if (repos)
    env.ADLC_NEXT_REPOS = repos;
  let child;
  try {
    child = spawn(binary, ["dashboard", "--serve", "--port", "0"], { cwd: dashboardFolder(settings), env, stdio: ["pipe", "pipe", "pipe"] });
  } catch {
    backendSpawning = false;
    scheduleRestart(settings);
    return;
  }
  const lines = createInterface({ input: child.stdout });
  let ready = false;
  lines.on("line", (line) => {
    if (ready)
      return;
    try {
      const info = JSON.parse(line.trim());
      if (typeof info.url === "string" && typeof info.token === "string") {
        ready = true;
        backendSpawning = false;
        state.backend = { url: info.url.replace(/\/+$/, ""), token: info.token, child };
        state.restartDelay = 2000;
        state.idleSent = false;
        host.needsConfiguration(null).catch(() => {});
        pollOnce().catch(() => {});
      }
    } catch {}
  });
  child.on("exit", () => {
    backendSpawning = false;
    if (state.backend?.child === child)
      state.backend = null;
    scheduleRestart(settings);
  });
  child.on("error", () => {
    backendSpawning = false;
    if (state.backend?.child === child)
      state.backend = null;
    scheduleRestart(settings);
  });
  child.stderr?.resume();
}
var EXPORT_LIMIT = 512 * 1024 * 1024;
function exportFolder() {
  const downloads = join(homedir(), "Downloads");
  try {
    if (statSync(downloads).isDirectory())
      return downloads;
  } catch {}
  return homedir();
}
function exportSession(sessionId) {
  return new Promise((resolve) => {
    const home = homedir();
    const extraPath = [join(home, ".opencode/bin"), "/opt/homebrew/bin", "/usr/local/bin", join(home, ".local/bin")].join(":");
    let child;
    try {
      child = spawn("opencode", ["session", "export", sessionId], {
        cwd: home,
        env: { ...process.env, PATH: `${process.env.PATH ?? ""}:${extraPath}` },
        stdio: ["ignore", "pipe", "pipe"]
      });
    } catch {
      resolve({ ok: false, error: "opencode was not found on PATH." });
      return;
    }
    const out = [];
    let size = 0;
    let err = "";
    child.stdout?.on("data", (chunk) => {
      size += chunk.length;
      if (size > EXPORT_LIMIT) {
        child.kill("SIGTERM");
        return;
      }
      out.push(chunk);
    });
    child.stderr?.on("data", (chunk) => {
      if (err.length < 4000)
        err += chunk.toString("utf8");
    });
    child.on("error", () => resolve({ ok: false, error: "opencode was not found on PATH." }));
    child.on("close", (code) => {
      if (size > EXPORT_LIMIT) {
        resolve({ ok: false, error: "The export is larger than 512 MB." });
        return;
      }
      if (code !== 0) {
        const line = err.trim().split(`
`).filter(Boolean).pop() ?? "";
        resolve({ ok: false, error: `opencode session export failed${line ? `: ${line}` : "."}` });
        return;
      }
      const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
      const path = join(exportFolder(), `opencode-session-${sessionId}-${stamp}.json`);
      try {
        writeFileSync(path, Buffer.concat(out));
        resolve({ ok: true, path });
      } catch {
        resolve({ ok: false, error: `Could not write ${path}.` });
      }
    });
  });
}
async function exportReplay(run) {
  const res = await adlcFetch("GET", `/api/replay?run=${encodeURIComponent(run)}`);
  if (!res)
    return { ok: false, status: 503, error: "The ADLC dashboard did not answer." };
  if (res.status !== 200 || res.body?.ok !== true) {
    return { ok: false, status: 502, error: String(res.body?.error ?? `The ADLC dashboard answered ${res.status}.`) };
  }
  const safe = run.replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^\.+/, "").slice(0, 80) || "run";
  const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
  const path = join(exportFolder(), `adlc-replay-${safe}-${stamp}.json`);
  try {
    writeFileSync(path, `${JSON.stringify(res.body, null, 2)}
`);
    return { ok: true, path };
  } catch {
    return { ok: false, status: 502, error: `Could not write ${path}.` };
  }
}
async function adlcFetch(method, path, body, timeoutMs = 20000) {
  const backend = state.backend;
  if (!backend)
    return null;
  try {
    const res = await fetch(`${backend.url}${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${backend.token}`,
        ...method === "POST" ? { Origin: backend.url, "Content-Type": "application/json" } : {}
      },
      ...body !== undefined ? { body: JSON.stringify(body) } : {},
      signal: AbortSignal.timeout(timeoutMs)
    });
    const text = await res.text();
    let parsed = null;
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
    return { status: res.status, body: parsed };
  } catch {
    return null;
  }
}
function opencodeRegistrationFiles() {
  const files = [];
  const configured = String(state.settings["state-dir"] ?? "").trim();
  if (configured)
    files.push(join(configured, "opencode", "service.json"));
  const xdg = String(process.env.XDG_STATE_HOME ?? "").trim();
  if (xdg)
    files.push(join(xdg, "opencode", "service.json"));
  files.push(join(homedir(), ".local", "state", "opencode", "service.json"));
  return [...new Set(files)];
}
function loopbackOrigin(raw) {
  if (typeof raw !== "string")
    return null;
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:")
      return null;
    const host = url.hostname;
    if (host !== "127.0.0.1" && host !== "localhost" && host !== "[::1]")
      return null;
    return url.origin;
  } catch {
    return null;
  }
}
async function opencodeSessionAction(action, sessionId) {
  if (!/^[A-Za-z0-9_-]{1,512}$/.test(sessionId) || sessionId.startsWith("-"))
    return null;
  for (const file of opencodeRegistrationFiles()) {
    try {
      if (!existsSync(file))
        continue;
      const registration = JSON.parse(readFileSync(file, "utf8"));
      const origin = loopbackOrigin(registration.url);
      if (!origin)
        continue;
      const headers = { Accept: "application/json" };
      if (typeof registration.password === "string" && registration.password) {
        headers.Authorization = "Basic " + Buffer.from(`opencode:${registration.password}`).toString("base64");
      }
      if (action === "archive")
        headers["Content-Type"] = "application/json";
      const res = await fetch(`${origin}/api/session/${encodeURIComponent(sessionId)}`, {
        method: action === "archive" ? "PATCH" : "DELETE",
        headers,
        ...action === "archive" ? { body: JSON.stringify({ archived: true }) } : {},
        signal: AbortSignal.timeout(8000)
      });
      const text = await res.text();
      let body = null;
      try {
        body = text ? JSON.parse(text) : null;
      } catch {
        body = null;
      }
      return { status: res.status, body };
    } catch {}
  }
  return null;
}
async function opencodeRequest(method, path, body) {
  for (const file of opencodeRegistrationFiles()) {
    try {
      if (!existsSync(file))
        continue;
      const registration = JSON.parse(readFileSync(file, "utf8"));
      const origin = loopbackOrigin(registration.url);
      if (!origin)
        continue;
      const headers = { Accept: "application/json" };
      if (typeof registration.password === "string" && registration.password) {
        headers.Authorization = "Basic " + Buffer.from(`opencode:${registration.password}`).toString("base64");
      }
      if (body !== undefined)
        headers["Content-Type"] = "application/json";
      const res = await fetch(`${origin}${path}`, { method, headers, ...body !== undefined ? { body: JSON.stringify(body) } : {}, signal: AbortSignal.timeout(8000) });
      const text = await res.text();
      let parsed = null;
      try {
        parsed = text ? JSON.parse(text) : null;
      } catch {
        parsed = null;
      }
      return { status: res.status, body: parsed };
    } catch {}
  }
  return null;
}
async function markChatRead(sessionId) {
  const path = `/api/session/${encodeURIComponent(sessionId)}`;
  const got = await opencodeRequest("GET", path);
  if (!got || got.status < 200 || got.status >= 300)
    return false;
  const time = (got.body?.data ?? got.body)?.time;
  const idle = typeof time?.idle === "number" ? time.idle : null;
  if (idle === null)
    return true;
  if (typeof time?.viewed === "number" && time.viewed >= idle)
    return true;
  const viewed = await opencodeRequest("POST", `${path}/view`, { idle });
  return !!viewed && viewed.status >= 200 && viewed.status < 300;
}
var SEARCH_LIMIT = 100;
function openchamberOrigin() {
  const port = (process.env.OPENCHAMBER_DESKTOP_PORT ?? "").trim() || (() => {
    try {
      const settings = JSON.parse(readFileSync(join(homedir(), ".config", "openchamber", "settings.json"), "utf8"));
      return String(settings.desktopLocalPort ?? "");
    } catch {
      return "";
    }
  })();
  return /^\d{2,5}$/.test(port) ? `http://127.0.0.1:${port}` : null;
}
async function searchTranscripts(query) {
  const origin = openchamberOrigin();
  if (!origin)
    return { available: false, hits: [] };
  try {
    const params = new URLSearchParams({ q: query, lifecycle: "active", limit: String(SEARCH_LIMIT) });
    const res = await fetch(`${origin}/api/openchamber/message-search/sessions?${params}`, { signal: AbortSignal.timeout(8000) });
    if (!res.ok)
      return { available: false, hits: [] };
    const body = await res.json();
    if (body.status === "query-too-short")
      return { available: true, hits: [] };
    if (body.status !== "ok" || !Array.isArray(body.hits))
      return { available: false, hits: [] };
    const hits = [];
    for (const raw of body.hits) {
      if (typeof raw.sessionId !== "string" || !SESSION_ID.test(raw.sessionId))
        continue;
      const snippet = typeof raw.snippet === "string" ? raw.snippet.replace(/[\uE000\uE001]/g, "").replace(/\s+/g, " ").trim().slice(0, 300) : "";
      hits.push({ sessionId: raw.sessionId, snippet, matchCount: typeof raw.matchCount === "number" ? raw.matchCount : 1 });
    }
    return { available: true, hits };
  } catch {
    return { available: false, hits: [] };
  }
}
async function syncInstructions(runs) {
  const next = new Map;
  for (const run of runs) {
    if (run.harness && run.harness !== "opencode" && run.harness !== "openchamber")
      continue;
    if (run.status !== undefined && run.status !== "open")
      continue;
    if (!run.folder)
      continue;
    if (run.state === "done" || run.state === "stopped" || run.state === "abandoned")
      continue;
    const title = String(run.title || run.request || run.run || "").slice(0, 120);
    const text = `ADLC run ${run.run} ("${title}") owns this folder. Work on this run only through that run's chat; do not edit files here for other requests. If the owner asks for a change to this run, use its feedback round.`;
    next.set(run.folder, text.slice(0, 4096));
  }
  for (const [dir, text] of next) {
    if (state.instructions.get(dir) === text)
      continue;
    try {
      await host.setInstructions(dir, text);
      state.instructions.set(dir, text);
    } catch {}
  }
  for (const dir of [...state.instructions.keys()]) {
    if (next.has(dir))
      continue;
    try {
      await host.setInstructions(dir, "");
    } catch {}
    state.instructions.delete(dir);
  }
}
async function drainNotify() {
  if (state.notifyDraining)
    return;
  state.notifyDraining = true;
  try {
    while (state.notifyQueue.length) {
      const now = Date.now();
      state.notifySentAt = state.notifySentAt.filter((at) => now - at < 60000);
      if (state.notifySentAt.length >= 5) {
        if (!state.notifyTimer) {
          state.notifyTimer = setTimeout(() => {
            state.notifyTimer = null;
            drainNotify();
          }, 15000);
          state.notifyTimer.unref?.();
        }
        return;
      }
      const next = state.notifyQueue.shift();
      try {
        await host.notify({ title: next.title.slice(0, 120), body: next.body.slice(0, 500), tag: next.tag.slice(0, 128), showWhenFocused: false });
        state.notifySentAt.push(Date.now());
      } catch (error) {
        const code = error instanceof ServiceHostError ? error.code : "";
        const status = error instanceof ServiceHostError ? error.status : 0;
        if (code === "TOO_MANY_NOTIFICATIONS" || status === 429) {
          state.notifyQueue.unshift(next);
          return;
        }
      }
    }
  } finally {
    state.notifyDraining = false;
  }
}
async function checkAlerts(runs) {
  const settings = state.settings;
  if (settings["alerts-primary"] === "false" || settings["alerts-failed"] === "false")
    return;
  for (const run of runs) {
    if (!shownRun(run))
      continue;
    if (run.state !== "failed" && run.state !== "stalled")
      continue;
    const key = `run:${run.run}:${run.state}:${run.times?.lastEvent ?? 0}`;
    if (state.alerted.has(key))
      continue;
    state.alerted.add(key);
    if (state.alerted.size > 500)
      state.alerted = new Set([...state.alerted].slice(-300));
    const what = run.state === "stalled" ? "stalled" : "failed";
    const title = run.title || run.request || run.run;
    const detail = run.request ? String(run.request).slice(0, 200) : run.step?.label ? `At ${run.step.label}` : "";
    state.notifyQueue.push({ tag: `run:${run.run}`, title: `ADLC run ${what}: ${title}`, body: detail });
  }
  await drainNotify();
}
var polling = false;
async function pollOnce() {
  if (polling)
    return;
  polling = true;
  try {
    const now = Date.now();
    if (!state.backend) {
      if (!backendSpawning && now >= state.restartAt)
        await startBackend();
      return;
    }
    const idle = now - state.lastFrameAt > IDLE_AFTER_MS;
    if (idle !== state.idleSent) {
      state.idleSent = idle;
      const res = await adlcFetch("POST", "/api/idle", { idle });
      if (res && res.status === 200)
        refreshIdleFrames();
    }
    const res = await adlcFetch("GET", "/api/snapshot");
    if (!res || res.status !== 200 || !res.body || res.body.ok !== true)
      return;
    const text = JSON.stringify(res.body);
    if (text === state.snapshotText)
      return;
    state.snapshotText = text;
    state.snapshot = res.body;
    state.version += 1;
    await syncInstructions(state.snapshot.runs ?? []);
    await checkAlerts(state.snapshot.runs ?? []);
    emitChanged();
  } finally {
    polling = false;
  }
}
function frameSeen() {
  state.lastFrameAt = Date.now();
  if (state.idleSent)
    pollOnce().catch(() => {});
}
function runSessions(run) {
  const ids = [];
  if (run.session?.open)
    ids.push(run.session.open);
  const watch = run.sessions;
  if (Array.isArray(watch)) {
    for (const id of watch)
      if (typeof id === "string")
        ids.push(id);
  }
  return ids;
}
function waitingLabel(run) {
  if (run.state === "waiting")
    return run.waitingFor === undefined || run.label === "Needs you" ? "You" : "You";
  switch (run.state) {
    case "working":
    case "starting":
      return "Agent";
    case "stalled":
      return "You (the run stalled)";
    case "failed":
      return "You (the run failed)";
    default:
      return run.status === "open" ? "Agent" : "—";
  }
}
var STATE_TONE = {
  waiting: "warning",
  failed: "error",
  stalled: "warning",
  starting: "info",
  working: "info",
  stopped: "muted",
  done: "success",
  abandoned: "muted"
};
function statusView(snapshot, sessionId, question) {
  const runs = snapshot?.runs ?? [];
  const run = sessionId ? pickChatRun(runs.filter((r) => runSessions(r).includes(sessionId))) : undefined;
  if (!run) {
    return { rows: [{ kind: "note", id: "none", text: "No ADLC run for this chat.", tone: "muted" }] };
  }
  const tone = STATE_TONE[run.state] ?? "info";
  const percent = typeof run.percent === "number" ? run.percent : 0;
  const phaseLabel = run.phaseName || run.phase || run.label || run.state;
  const summary = `${run.label ?? phaseLabel}${run.phase && run.phase !== run.label ? " " + run.phase : ""} · ${percent}%`.slice(0, 60);
  const rows = [];
  rows.push({
    kind: "line",
    id: "phase",
    label: "ADLC run",
    icon: "flashlight",
    dot: tone,
    content: { kind: "bar", value: percent, tone },
    value: `${percent}%`
  });
  rows.push({ kind: "line", id: "step", label: "Step", content: { kind: "text", text: (run.step?.label ?? "—").slice(0, 120) } });
  rows.push({ kind: "line", id: "waiting", label: "Waiting on", value: waitingLabel(run).slice(0, 60) });
  if (question) {
    rows.push({ kind: "line", id: "question", label: "Needs you", content: { kind: "text", text: question.title.slice(0, 120), tone: "warning" } });
  }
  const pr = run.pullRequest;
  if (pr && pr.url) {
    rows.push({ kind: "line", id: "pr", label: "Pull request", content: { kind: "chips", chips: [{ id: "pr", label: `#${pr.number ?? "PR"}`, tone: "info", url: String(pr.url) }] } });
  }
  const actions = [];
  if (run.canStop)
    actions.push({ kind: "button", id: "stop", label: "Stop", variant: "destructive", confirm: "Stop this run?" });
  if (run.canResume)
    actions.push({ kind: "button", id: "resume", label: "Resume" });
  if (actions.length)
    rows.push({ kind: "line", id: "actions", label: "Run", actions });
  return { summary, rows };
}
function shownRun(run) {
  return run.harness !== "claude-code";
}
function runForSession(sessionId) {
  if (!sessionId)
    return;
  return pickChatRun((state.snapshot?.runs ?? []).filter((r) => shownRun(r) && runSessions(r).includes(sessionId)));
}
var WAIT_TERMINAL = new Set(["waiting", "failed", "stalled", "done", "stopped", "abandoned"]);
var PR_FEEDBACK_WINDOW_MS = 15 * 60 * 1000;
async function readFeedback(run) {
  const res = await adlcFetch("GET", `/api/feedback?run=${encodeURIComponent(run)}`);
  if (!res || res.status !== 200 || !res.body || typeof res.body !== "object")
    return null;
  return res.body;
}
function waitRunId(args) {
  const run = typeof args.run === "string" ? args.run.trim() : "";
  return /^[A-Za-z0-9_.-]{1,80}$/.test(run) ? run : "";
}
function feedbackIds(reply) {
  if (!reply || reply.ok !== true || !Array.isArray(reply.items))
    return [];
  return reply.items.map((item) => typeof item.id === "string" ? item.id.slice(0, 48) : "").filter(Boolean).slice(-60);
}
function stateObject(raw) {
  return raw && typeof raw === "object" && !Array.isArray(raw) ? raw : null;
}
function feedbackItemLine(item) {
  const author = item.author ? `${item.author} ` : "";
  const where = item.path ? ` (${item.path}${typeof item.line === "number" ? `:${item.line}` : ""})` : "";
  const kind = item.name ? item.kind && item.kind !== item.name ? `${item.kind} ${item.name}` : item.name : item.kind ?? "item";
  const text = String(item.excerpt || item.problem || item.text || item.name || item.conclusion || "").replace(/\s+/g, " ").trim().slice(0, 200);
  return `${author}${kind}${where}${text ? `: ${text}` : ""}`;
}
function feedbackSummary(run, reply, fresh, flags) {
  const pr = reply.pullRequest?.number ? `PR #${reply.pullRequest.number}` : "Pull request";
  const parts = [];
  if (flags.conflict)
    parts.push("has a merge conflict");
  if (flags.settled)
    parts.push("checks settled");
  if (fresh.length)
    parts.push(`${fresh.length} new feedback ${fresh.length === 1 ? "item" : "items"}`);
  let text = `ADLC run ${run}: ${pr} ${parts.join(", ")}.`;
  if (reply.pullRequest?.pending)
    text += " Checks are still running.";
  if (fresh.length)
    text += ` ${fresh.slice(0, 3).map(feedbackItemLine).join("; ")}${fresh.length > 3 ? `; and ${fresh.length - 3} more` : ""}.`;
  return text.slice(0, 2000);
}
function waitLabel(run) {
  const row = (state.snapshot?.runs ?? []).find((r) => r.run === run);
  return `Run ${run}${row?.title ? `: ${String(row.title).slice(0, 50)}` : ""}`.slice(0, 80);
}
async function waitStart(text) {
  const req = readWaitStartRequest(text);
  if (!req)
    return { status: 400, body: { ok: false, error: "not a wait request" } };
  const type = req.wait.type;
  const run = waitRunId(req.wait.args);
  if (!run)
    return { status: 200, body: { ok: false, error: "Pass args.run: an ADLC run id." } };
  const known = (state.snapshot?.runs ?? []).find((r) => r.run === run);
  if (!known)
    return { status: 200, body: { ok: false, error: `No ADLC run ${run} is in the snapshot yet.` } };
  if (type === "pr-feedback" || type === "adlc/pr-feedback") {
    const reply = await readFeedback(run);
    const ok = reply?.ok === true;
    const head = typeof reply?.pullRequest?.headSha === "string" && reply.pullRequest.headSha ? reply.pullRequest.headSha : null;
    return {
      status: 200,
      body: {
        ok: true,
        state: {
          v: 1,
          seen: feedbackIds(reply),
          conflict: ok && reply?.pullRequest?.conflict === true,
          pending: ok ? reply?.pullRequest?.pending === true : null,
          head,
          since: Date.now()
        },
        label: waitLabel(run)
      }
    };
  }
  if (type === "child-run" || type === "adlc/child-run") {
    return { status: 200, body: { ok: true, state: { v: 1, state: known.state }, label: waitLabel(run) } };
  }
  return { status: 200, body: { ok: false, error: `Unknown wait type ${type}.` } };
}
async function checkPrFeedback(wait) {
  const run = waitRunId(wait.args);
  if (!run)
    return { id: wait.id, fired: false };
  const now = Date.now();
  const reply = await readFeedback(run);
  const previous = stateObject(wait.state);
  if (!reply || reply.ok !== true) {
    if (!previous) {
      return { id: wait.id, fired: false, state: { v: 1, seen: [], conflict: false, pending: null, head: null, since: now } };
    }
    const since = typeof previous.since === "number" ? previous.since : now;
    if (now - since >= PR_FEEDBACK_WINDOW_MS)
      return { id: wait.id, complete: true };
    return { id: wait.id, fired: false, state: { ...previous, since } };
  }
  if (reply.pullRequest?.merged === true || reply.pullRequest?.state === "closed") {
    return { id: wait.id, complete: true };
  }
  const head = typeof reply.pullRequest?.headSha === "string" && reply.pullRequest.headSha ? reply.pullRequest.headSha : null;
  const items = Array.isArray(reply.items) ? reply.items : [];
  const conflict = reply.pullRequest?.conflict === true;
  const pending = reply.pullRequest?.pending === true;
  if (!previous || !Array.isArray(previous.seen)) {
    const since = typeof previous?.since === "number" ? previous.since : now;
    return { id: wait.id, fired: false, state: { v: 1, seen: feedbackIds(reply), conflict, pending, head, since } };
  }
  const previousHead = typeof previous.head === "string" && previous.head ? previous.head : null;
  const since = previousHead !== head || typeof previous.since !== "number" ? now : previous.since;
  if (now - since >= PR_FEEDBACK_WINDOW_MS) {
    return { id: wait.id, complete: true };
  }
  const seen = new Set(previous.seen.map(String));
  const fresh = items.filter((item) => typeof item.id === "string" && !seen.has(item.id));
  const newConflict = conflict && previous.conflict !== true;
  const settled = previous.pending === true && !pending;
  if (fresh.length || newConflict) {
    return { id: wait.id, fired: true, summary: feedbackSummary(run, reply, fresh, { conflict: newConflict, settled }) };
  }
  return { id: wait.id, fired: false, state: { v: 1, seen: previous.seen, conflict, pending, head, since } };
}
function checkChildRun(wait) {
  const run = waitRunId(wait.args);
  if (!run)
    return { id: wait.id, fired: false };
  const row = (state.snapshot?.runs ?? []).find((r) => r.run === run);
  const previous = stateObject(wait.state);
  if (!row)
    return { id: wait.id, fired: false, state: previous ?? { v: 1, state: "" } };
  if (!previous || typeof previous.state !== "string" || !previous.state) {
    return { id: wait.id, fired: false, state: { v: 1, state: row.state } };
  }
  if (row.state !== previous.state && WAIT_TERMINAL.has(row.state)) {
    const summary = `ADLC child run ${run} is now ${row.state}${row.label ? ` (${row.label})` : ""}: ${String(row.title || row.request || run).slice(0, 160)}.`;
    return { id: wait.id, fired: true, summary: summary.slice(0, 2000) };
  }
  return { id: wait.id, fired: false, state: { v: 1, state: row.state } };
}
async function waitCheck(text) {
  const req = readWaitCheckRequest(text);
  if (!req)
    return { status: 400, body: { error: "not a wait request" } };
  const results = [];
  for (const wait of req.waits) {
    if (wait.type === "pr-feedback" || wait.type === "adlc/pr-feedback")
      results.push(await checkPrFeedback(wait));
    else if (wait.type === "child-run" || wait.type === "adlc/child-run")
      results.push(checkChildRun(wait));
    else
      results.push({ id: wait.id, fired: false });
  }
  return { status: 200, body: { results } };
}
function waitStop(text) {
  const req = readWaitStopRequest(text);
  if (!req)
    return { status: 400, body: { ok: false } };
  return { status: 200, body: { ok: true } };
}
var PROJECT_TTL_MS = 10 * 60 * 1000;
var projectCache = new Map;
function readProjectRepo(directory) {
  let top = resolve(directory);
  for (;; ) {
    const dotGit = join(top, ".git");
    if (existsSync(dotGit)) {
      try {
        let commonDir;
        if (statSync(dotGit).isDirectory()) {
          commonDir = dotGit;
        } else {
          const line = /^gitdir:\s*(.+)$/m.exec(readFileSync(dotGit, "utf8"))?.[1]?.trim() ?? "";
          const gitDir = isAbsolute(line) ? line : resolve(top, line);
          const common = join(gitDir, "commondir");
          commonDir = existsSync(common) ? resolve(gitDir, readFileSync(common, "utf8").trim()) : gitDir;
        }
        return { commonDir: realpathSync(commonDir), adlc: existsSync(join(top, ".adlc", "config.json")) };
      } catch {
        return { commonDir: null, adlc: false };
      }
    }
    const up = dirname(top);
    if (up === top)
      return { commonDir: null, adlc: false };
    top = up;
  }
}
function projectRepo(directory, now) {
  const hit = projectCache.get(directory);
  if (hit && now - hit.at < PROJECT_TTL_MS)
    return hit.value;
  const value = readProjectRepo(directory);
  projectCache.set(directory, { at: now, value });
  return value;
}
function send(res, status, body) {
  const text = JSON.stringify(body);
  res.writeHead(status, { "content-type": "application/json; charset=utf-8", "content-length": Buffer.byteLength(text) });
  res.end(text);
}
function authorized(req) {
  const header = req.headers.authorization ?? "";
  if (!TOKEN)
    return false;
  const given = Buffer.from(header);
  const expected = Buffer.from(`Bearer ${TOKEN}`);
  return given.length === expected.length && timingSafeEqual(given, expected);
}
function readBody(req, limit = 1e6) {
  return new Promise((resolve, reject) => {
    let size = 0;
    const chunks = [];
    req.on("data", (chunk) => {
      size += chunk.length;
      if (size > limit) {
        reject(new Error("too large"));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}
function json(text) {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}
async function forwardAction(action, runs) {
  const res = await adlcFetch("POST", "/api/action", { action, runs });
  if (!res)
    return { ok: false, status: 503, body: { ok: false, message: "The ADLC dashboard is not running. Retry in a moment." } };
  return { ok: res.status === 200 && res.body?.ok === true, status: res.status, body: res.body };
}
var ALLOWED_ACTIONS = new Set(["stop", "resume", "delete"]);
function parseSessionId(open) {
  if (typeof open !== "string")
    return null;
  const match = /[?&/]?(?:openchamber|opencode):\/\/session\/([^/?#]+)/.exec(open) ?? /session\/([A-Za-z0-9_-]+)/.exec(open);
  return match ? match[1] ?? null : null;
}
var server = createServer(async (req, res) => {
  try {
    if (!authorized(req)) {
      send(res, 401, { ok: false, error: "unauthorized" });
      return;
    }
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const path = url.pathname;
    const method = req.method ?? "GET";
    if (path !== "/health")
      frameSeen();
    if (method === "GET" && path === "/health") {
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/session-events") {
      const ev = readSessionEventRequest(await readBody(req));
      if (!ev) {
        send(res, 400, { ok: false, error: "not a session event" });
        return;
      }
      const result = { ok: true };
      send(res, 200, result);
      const sid = ev.event.session.id;
      const content = ev.content;
      if (ev.event.type === "question-asked") {
        const kind = ev.event.question?.kind ?? (content?.type === "question-asked" ? content.ask.kind : "form");
        const id = ev.event.question?.id ?? (content?.type === "question-asked" ? content.ask.id : "");
        const title = content?.type === "question-asked" && content.ask.title ? content.ask.title : "Question from the run";
        const fields = content?.type === "question-asked" && content.ask.kind === "form" ? content.ask.fields : undefined;
        state.questions[sid] = { sessionId: sid, formId: id, formKind: kind, title, fields, since: ev.event.at };
      } else if (ev.event.type === "turn-started" || ev.event.type === "turn-finished") {
        delete state.questions[sid];
      }
      emitChanged();
      return;
    }
    if (method === "GET" && path === "/snapshot") {
      const snapshot = state.snapshot ? { ...state.snapshot, runs: (state.snapshot.runs ?? []).filter(shownRun) } : null;
      send(res, 200, {
        ok: true,
        connected: !!state.backend,
        version: state.version,
        snapshot,
        questions: state.questions,
        error: state.snapshot ? null : state.backend ? "Starting adlc-next…" : "adlc-next is not running. Check its path in Settings → Extensions → ADLC."
      });
      return;
    }
    if (method === "POST" && path === "/action") {
      const doc = json(await readBody(req));
      const action = String(doc?.action ?? "");
      const runs = Array.isArray(doc?.runs) ? doc.runs.filter((r) => typeof r === "string").slice(0, 50) : [];
      if (!ALLOWED_ACTIONS.has(action) || action !== "delete" && runs.length === 0) {
        send(res, 400, { ok: false, message: "That action is not offered here." });
        return;
      }
      const result = await forwardAction(action, runs);
      send(res, result.ok ? 200 : result.status === 200 ? 502 : result.status, result.body);
      return;
    }
    if (method === "GET" && path === "/settings") {
      const repo = url.searchParams.get("repo");
      const backend = state.backend;
      if (!backend) {
        send(res, 503, { ok: false, error: "The ADLC dashboard is not running. Retry in a moment." });
        return;
      }
      const res2 = await adlcFetch("GET", repo ? `/api/settings?repo=${encodeURIComponent(repo)}` : "/api/settings");
      if (!res2) {
        send(res, 503, { ok: false, error: "The ADLC dashboard did not answer." });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: "Empty answer from the dashboard." });
      return;
    }
    if (method === "POST" && path === "/settings") {
      const doc = json(await readBody(req));
      if (!doc || typeof doc.key !== "string") {
        send(res, 400, { ok: false, error: "Missing setting key." });
        return;
      }
      const body = doc.value === null || doc.value === undefined ? { key: doc.key, value: null } : { key: doc.key, value: doc.value };
      const res2 = await adlcFetch("POST", "/api/settings", body);
      if (!res2) {
        send(res, 503, { ok: false, error: "The ADLC dashboard did not answer." });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: "Empty answer from the dashboard." });
      return;
    }
    if (method === "POST" && path === "/archived-marks") {
      const doc = json(await readBody(req));
      const marks = {};
      if (doc?.marks && typeof doc.marks === "object") {
        for (const [id, at] of Object.entries(doc.marks).slice(0, 500)) {
          if (/^ses_[A-Za-z0-9]+$/.test(id) && typeof at === "number")
            marks[id] = at;
        }
      }
      host.emit("archived-marks", { marks }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/hidden-done") {
      const doc = json(await readBody(req));
      const keys = Array.isArray(doc?.keys) ? doc.keys.filter((k) => typeof k === "string" && k.length <= 300).slice(-500) : [];
      host.emit("hidden-done", { keys }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/read-marks") {
      const doc = json(await readBody(req));
      const marks = {};
      if (doc?.marks && typeof doc.marks === "object") {
        for (const [id, at] of Object.entries(doc.marks).slice(0, 500)) {
          if (/^ses_[A-Za-z0-9]+$/.test(id) && typeof at === "number")
            marks[id] = at;
        }
      }
      host.emit("read-marks", { marks }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/repo-filter") {
      const doc = json(await readBody(req));
      host.emit("repo-filter", { value: typeof doc?.value === "string" ? doc.value.slice(0, 500) : "" }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/older-runs") {
      const doc = json(await readBody(req));
      host.emit("older-runs", { on: doc?.on === true }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/unread-only") {
      const doc = json(await readBody(req));
      host.emit("unread-only", { on: doc?.on === true }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "POST" && path === "/board-scope") {
      const doc = json(await readBody(req));
      if (doc?.scope !== "runs" && doc?.scope !== "chats") {
        send(res, 400, { ok: false, error: "scope must be runs or chats." });
        return;
      }
      host.emit("board-scope", { scope: doc.scope }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === "GET" && path === "/search") {
      const query = (url.searchParams.get("q") ?? "").trim().slice(0, 200);
      send(res, 200, { ok: true, query, ...query ? await searchTranscripts(query) : { available: true, hits: [] } });
      return;
    }
    if (method === "POST" && path === "/prefs") {
      const doc = json(await readBody(req));
      if (typeof doc?.all !== "boolean") {
        send(res, 400, { ok: false, error: "all must be true or false." });
        return;
      }
      const res2 = await adlcFetch("POST", "/api/prefs", { all: doc.all });
      if (!res2) {
        send(res, 503, { ok: false, error: "The ADLC dashboard did not answer." });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false });
      return;
    }
    if (method === "POST" && path === "/export-session") {
      const doc = json(await readBody(req));
      const sessionId = typeof doc?.sessionId === "string" ? doc.sessionId : "";
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionId)) {
        send(res, 400, { ok: false, error: "Not a session id." });
        return;
      }
      const result = await exportSession(sessionId);
      send(res, result.ok ? 200 : 502, result);
      return;
    }
    if (method === "POST" && path === "/export-replay") {
      const doc = json(await readBody(req));
      const run = typeof doc?.run === "string" ? doc.run.trim() : "";
      if (!run || run.length > 200) {
        send(res, 400, { ok: false, error: "Not a run id." });
        return;
      }
      const result = await exportReplay(run);
      send(res, result.ok ? 200 : result.status, result);
      return;
    }
    if (method === "POST" && path === "/project-repos") {
      const doc = json(await readBody(req));
      const directories = Array.isArray(doc?.directories) ? doc.directories.filter((d) => typeof d === "string" && isAbsolute(d)).slice(0, 200) : [];
      const now = Date.now();
      send(res, 200, { ok: true, projects: directories.map((directory) => ({ directory, ...projectRepo(directory, now) })) });
      return;
    }
    if (method === "GET" && path === "/repo-view") {
      const repo = url.searchParams.get("repo") ?? "";
      const res2 = await adlcFetch("GET", `/api/settings/repository?repo=${encodeURIComponent(repo)}`);
      if (!res2) {
        send(res, 503, { ok: false, error: "The ADLC dashboard did not answer." });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: "Empty answer from the dashboard." });
      return;
    }
    if (method === "GET" && path === "/replay") {
      const run = url.searchParams.get("run") ?? "";
      const res2 = await adlcFetch("GET", `/api/replay?run=${encodeURIComponent(run)}`);
      if (!res2) {
        send(res, 503, { ok: false, error: "The ADLC dashboard did not answer." });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: "Empty answer from the dashboard." });
      return;
    }
    if (method === "GET" && path === "/why") {
      const run = url.searchParams.get("run") ?? "";
      const res2 = await adlcFetch("GET", `/api/why?run=${encodeURIComponent(run)}`);
      if (!res2) {
        send(res, 503, { ok: false, error: "The ADLC dashboard did not answer." });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: "Empty answer from the dashboard." });
      return;
    }
    if (method === "POST" && path === "/chat/read") {
      const doc = json(await readBody(req));
      const ids = Array.isArray(doc?.sessionIds) ? doc.sessionIds.filter((id) => typeof id === "string" && /^ses_[A-Za-z0-9]+$/.test(id)).slice(0, 500) : [];
      if (!ids.length) {
        send(res, 400, { ok: false, message: "No chat ids." });
        return;
      }
      let read = 0;
      for (const id of ids)
        if (await markChatRead(id))
          read++;
      send(res, 200, { ok: true, read, failed: ids.length - read });
      return;
    }
    if (method === "POST" && (path === "/chat/archive" || path === "/chat/delete")) {
      const doc = json(await readBody(req));
      const sessionId = typeof doc?.sessionId === "string" ? doc.sessionId : "";
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionId)) {
        send(res, 400, { ok: false, message: "Not a chat id." });
        return;
      }
      const action = path === "/chat/delete" ? "delete" : "archive";
      const reply = await opencodeSessionAction(action, sessionId);
      if (!reply) {
        send(res, 503, { ok: false, message: "OpenCode is not reachable. Check that it is running, then try again." });
        return;
      }
      if (reply.status === 404) {
        send(res, 200, { ok: true, action, gone: true });
        return;
      }
      if (reply.status < 200 || reply.status >= 300) {
        send(res, 502, { ok: false, message: `OpenCode answered ${reply.status}.` });
        return;
      }
      send(res, 200, { ok: true, action });
      return;
    }
    if (method === "POST" && path === "/chat/rename") {
      const doc = json(await readBody(req));
      const sessionId = typeof doc?.sessionId === "string" ? doc.sessionId : "";
      const title = typeof doc?.title === "string" ? doc.title.trim() : "";
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionId)) {
        send(res, 400, { ok: false, message: "Not a chat id." });
        return;
      }
      if (!title) {
        send(res, 400, { ok: false, message: "Type a title for the chat." });
        return;
      }
      const reply = await opencodeRequest("PATCH", `/api/session/${encodeURIComponent(sessionId)}`, { title });
      if (!reply) {
        send(res, 503, { ok: false, message: "OpenCode is not reachable. Check that it is running, then try again." });
        return;
      }
      if (reply.status === 404) {
        send(res, 404, { ok: false, message: "The chat is not in OpenCode anymore." });
        return;
      }
      if (reply.status < 200 || reply.status >= 300) {
        send(res, 502, { ok: false, message: `OpenCode answered ${reply.status}.` });
        return;
      }
      send(res, 200, { ok: true, title });
      return;
    }
    if (method === "POST" && (path === "/done/archive" || path === "/done/delete")) {
      const doc = json(await readBody(req));
      const runId = typeof doc?.run === "string" ? doc.run : "";
      const run = [...state.snapshot?.runs ?? [], ...state.snapshot?.recent ?? []].find((r) => r.run === runId);
      if (!run || !shownRun(run)) {
        send(res, 200, { ok: true, action: path === "/done/delete" ? "delete" : "archive", gone: true });
        return;
      }
      const sessionId = run.session?.open || run.session?.holder || "";
      const action = path === "/done/delete" ? "delete" : "archive";
      const reply = await opencodeSessionAction(action, sessionId);
      if (!reply) {
        send(res, 503, { ok: false, message: "OpenCode is not reachable. Check that it is running, then try again." });
        return;
      }
      if (reply.status < 200 || reply.status >= 300) {
        send(res, 502, { ok: false, message: `OpenCode answered ${reply.status}.` });
        return;
      }
      send(res, 200, { ok: true, action });
      return;
    }
    if (method === "POST" && path === "/waits/start") {
      const result = await waitStart(await readBody(req));
      send(res, result.status, result.body);
      return;
    }
    if (method === "POST" && path === "/waits/check") {
      const result = await waitCheck(await readBody(req));
      send(res, result.status, result.body);
      return;
    }
    if (method === "POST" && path === "/waits/stop") {
      const result = waitStop(await readBody(req));
      send(res, result.status, result.body);
      return;
    }
    if (method === "POST" && path === "/repo-preview") {
      const doc = json(await readBody(req));
      if (!doc?.repo || !doc.patch || typeof doc.patch !== "object") {
        send(res, 400, { ok: false, problems: ["A repository and a change are needed."] });
        return;
      }
      const res2 = await adlcFetch("POST", "/api/settings/repository/preview", { repo: doc.repo, patch: doc.patch });
      if (!res2) {
        send(res, 503, { ok: false, problems: ["The ADLC dashboard did not answer."] });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, problems: ["Empty answer from the dashboard."] });
      return;
    }
    if (method === "POST" && path === "/repo-request") {
      const doc = json(await readBody(req));
      if (!doc?.repo || !doc.patch || typeof doc.patch !== "object") {
        send(res, 400, { ok: false, message: "A repository and a change are needed." });
        return;
      }
      const preview = await adlcFetch("POST", "/api/settings/repository/preview", { repo: doc.repo, patch: doc.patch });
      if (!preview || preview.status !== 200) {
        send(res, 502, { ok: false, message: "The preview did not answer." });
        return;
      }
      if (preview.body?.ok !== true) {
        send(res, 200, { ok: false, message: "Fix the problems before you send the request.", problems: preview.body?.problems ?? [] });
        return;
      }
      const requestText = String(preview.body.request ?? "");
      const started = await adlcFetch("POST", "/api/action", { action: "new", runs: [], text: requestText, repo: doc.repo, harness: "openchamber" });
      if (!started || started.status !== 200) {
        send(res, 502, { ok: false, message: "ADLC did not accept the request. Retry in a moment." });
        return;
      }
      const body = started.body ?? {};
      if (body.ok !== true) {
        send(res, 200, { ok: false, message: String(body.message ?? "ADLC did not start the request.") });
        return;
      }
      const sessionId = parseSessionId(body.open);
      send(res, 200, { ok: true, sessionId, open: body.open ?? null, message: body.message ?? "Request started." });
      return;
    }
    if (method === "GET" && path === "/status") {
      const sessionId = url.searchParams.get("sessionId");
      const question = sessionId ? state.questions[sessionId] ?? null : null;
      send(res, 200, statusView(state.snapshot, sessionId, question));
      return;
    }
    if (method === "POST" && path === "/status") {
      const doc = json(await readBody(req));
      const sessionId = url.searchParams.get("sessionId");
      const run = runForSession(sessionId);
      const id = String(doc?.id ?? "");
      if (!run || id !== "stop" && id !== "resume") {
        send(res, 400, { ok: false, message: "That control does not apply now." });
        return;
      }
      if (id === "stop" && !run.canStop) {
        send(res, 409, { message: "This run cannot stop now." });
        return;
      }
      if (id === "resume" && !run.canResume) {
        send(res, 409, { message: "This run cannot resume now." });
        return;
      }
      const result = await forwardAction(id, [run.run]);
      if (!result.ok) {
        send(res, 502, { message: String(result.body?.message ?? "ADLC did not accept the action.") });
        return;
      }
      emitChanged();
      send(res, 200, { ok: true });
      return;
    }
    send(res, 404, { ok: false, error: "not found" });
  } catch (error) {
    try {
      send(res, 500, { ok: false, error: error instanceof Error ? error.message : "failed" });
    } catch {}
  }
});
server.listen(PORT, "127.0.0.1", () => {
  (async () => {
    state.settings = await readSettings();
    await startBackend();
    pollOnce().catch(() => {});
  })();
  const timer = setInterval(() => void pollOnce().catch(() => {}), POLL_MS);
  timer.unref?.();
});
function refreshIdleFrames() {}
