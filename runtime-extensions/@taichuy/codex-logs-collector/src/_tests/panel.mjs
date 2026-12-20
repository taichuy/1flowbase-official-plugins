import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import * as fs from "node:fs";
import os from "node:os";
import path from "node:path";

test("isolated local plugin: consent, scope, authentication, retry and existing checkpoints", async (t) => {
  const bin = process.env.FLOWBASE_COLLECTOR_TEST_BINARY;
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "logs panel "));
  const env = { ...process.env, CODEX_HOME: home, LOCALAPPDATA: home, XDG_DATA_HOME: home };
  const project = path.join(home, "app");
  const sessions = path.join(home, "sessions");
  fs.mkdirSync(sessions);
  function sample(id, cwd, stamp) {
    const file = path.join(sessions, id + ".jsonl");
    const timestamp = stamp || new Date().toISOString();
    fs.writeFileSync(
      file,
      [
        { type: "session_meta", payload: { id, cwd, timestamp } },
        { type: "event_msg", payload: { type: "task_started", turn_id: "test" } },
        { type: "event_msg", payload: { type: "user_message", message: id } },
        { type: "event_msg", payload: { type: "task_complete", turn_id: "test" } },
      ]
        .map((row) => JSON.stringify({ timestamp, ...row }))
        .join("\n") + "\n",
    );
    return file;
  }
  const old = sample("old", project, "2024-01-01T00:00:00Z");
  let fail = false;
  const batches = [];
  const remote = createServer(async (req, res) => {
    let body = "";
    for await (const b of req) body += b;
    res.setHeader("content-type", "application/json");
    if (!["Bearer synthetic", "Bearer second"].includes(req.headers.authorization)) {
      res.writeHead(401);
      return res.end("{}");
    }
    if (req.url === "/api/logs/otlp/v1/traces") {
      assert.deepEqual(JSON.parse(body), { resourceSpans: [] });
      return res.end("{}");
    }
    assert.equal(req.url, "/api/logs/v1/events");
    if (fail && req.headers.authorization === "Bearer synthetic") {
      res.writeHead(503);
      return res.end("{}");
    }
    const batch = JSON.parse(body);
    batches.push({ key: req.headers.authorization, batch });
    res.end(JSON.stringify({ data: { accepted_events: batch.events.length, duplicate_events: 0, record_ids: [] } }));
  });
  remote.listen(0, "127.0.0.1");
  await once(remote, "listening");
  const base = "http://127.0.0.1:" + remote.address().port;
  const app = spawn(bin, ["panel", "--no-open"], { env });
  t.after(async () => {
    remote.close();
    if (app.exitCode === null) {
      app.kill();
      await once(app, "exit");
    }
    fs.rmSync(home, { recursive: true, force: true });
  });
  const url = new URL(
    await Promise.race([
      once(app.stdout, "data").then(([b]) => b.toString().trim()),
      once(app, "exit").then(() => {
        throw Error("panel unavailable");
      }),
    ]),
  );
  const call = async (action, fields = {}, origin = url.origin) => {
    const revision = action === "list" ? undefined : (await call("list")).revision;
    const res = await fetch(url.origin + "/api", {
      method: "POST",
      headers: { origin, "x-panel": url.hash.slice(1), "content-type": "application/json" },
      body: JSON.stringify({ action, revision, ...fields }),
    });
    return res.json();
  };
  const hook = async (file) => {
    const child = spawn(bin, ["plugin-hook"], { env });
    child.stdin.end(JSON.stringify({ hook_event_name: "UserPromptSubmit", transcript_path: file }));
    assert.equal((await once(child, "exit"))[0], 0);
  };
  assert.ok((await call("list", {}, "https://outside.invalid")).error);

  const connect = (name, key) => call("connect", { base, name, key });
  assert.ok((await connect("bad", "wrong")).error);
  const a = (await connect("A", "synthetic")).id;
  const b = (await connect("B", "second")).id;
  assert.ok(a && b && a !== b);
  const index = path.join(home, "session_index.jsonl");
  fs.writeFileSync(
    index,
    [
      { id: "old", thread_name: "第一次命名", updated_at: "2025-02-01T00:00:00Z" },
      { id: "old", thread_name: "重命名后的会话", updated_at: "2026-01-02T00:00:00Z" },
    ]
      .map((r) => JSON.stringify(r))
      .join("\n") + "\n{",
  );
  const list = await call("list");
  assert.equal(list.sessions[0].title, "重命名后的会话");
  const empty = sample("empty", project);
  fs.writeFileSync(empty, fs.readFileSync(empty, "utf8").split("\n")[0] + "\n");
  const entry = (await call("list")).sessions.find((r) => r.empty);
  assert.match(entry.title, /^未命名会话/);
  assert.ok((await call("upload", { ids: [entry.id], targets: [a] })).error);
  const prompt = sample("prompt", project);
  fs.utimesSync(old, 1900000000, 1900000000);
  assert.equal((await call("list")).sessions[0].id, list.sessions[0].id, "recently resumed first");
  fs.appendFileSync(
    empty,
    JSON.stringify({
      type: "response_item",
      payload: {
        role: "user",
        type: "message",
        internal_chat_message_metadata_passthrough: { content_item_kinds: ["context", "user.text"] },
        content: [{ text: "injected" }, { text: "正确的用户标题" }],
      },
    }) + "\n",
  );
  assert.ok((await call("list")).sessions.some((r) => r.title === "正确的用户标题"));
  fs.unlinkSync(empty);
  fs.unlinkSync(prompt);
  assert.equal(list.targets.length, 2);
  assert.ok(!JSON.stringify(list).includes("synthetic"));
  assert.equal(list.sessions.length, 1);
  assert.ok((await connect("duplicate", "second")).error);
  await hook(old);
  assert.deepEqual(await call("projects", { project, targets: [a, b] }), { ok: true });
  await new Promise((r) => setTimeout(r, 5));
  const ids = [list.sessions[0].id];
  assert.ok((await call("upload", { ids, targets: [a], revision: list.revision })).error);
  assert.ok((await call("upload", { ids, targets: [] })).error);
  assert.ok((await call("upload", { ids: ["../bad"], targets: [a] })).error);
  await hook(old);
  await hook(sample("other", project + "2"));
  assert.equal(batches.length, 0);
  const fresh = sample("fresh", project);
  if (process.platform === "win32") {
    const root = path.join(home, "plugin with spaces");
    fs.cpSync(path.resolve(import.meta.dirname, "../../../../../codex-plugins/agent-logs"), root, { recursive: true });
    fs.copyFileSync(bin, path.join(root, "codex-logs-collector.exe"));
    const { hooks } = JSON.parse(fs.readFileSync(path.join(root, "hooks/hooks.json"), "utf8"));
    const commands = new Set(Object.values(hooks).map(([group]) => group.hooks[0].commandWindows));
    assert.equal(commands.size, 1);
    const proc = spawn("pwsh.exe", ["-NoProfile", "-NonInteractive", "-Command", [...commands][0]], {
      env: { ...env, PLUGIN_ROOT: root },
    });
    proc.stdin.end(JSON.stringify({ hook_event_name: "Stop", transcript_path: fresh }));
    assert.equal((await once(proc, "exit"))[0], 0);
    assert.equal(batches.length, 2);
  }
  await hook(fresh);
  assert.deepEqual(new Set(batches.map((x) => x.key)), new Set(["Bearer synthetic", "Bearer second"]));
  const count = batches.length;
  await hook(fresh);
  assert.equal(batches.length, count);
  fail = true;
  await hook(sample("retry", project));
  fail = false;
  const retry = (await call("list")).sessions.find((r) => r.title === "retry");
  assert.equal(retry.marks[a].status, "待重试");
  assert.equal(retry.marks[b].status, "已同步");
  assert.match(retry.marks[a].reason, /503/);
  assert.equal((await call("list")).last_hook.event, "UserPromptSubmit");
  const before = batches.length;
  assert.deepEqual(await call("retry", { ids: [retry.id], targets: [a] }), { done: 1, pending: 0 });
  assert.ok(batches.length > before);
  assert.ok(batches.slice(before).every((x) => x.key === "Bearer synthetic"));
  const missed = sample("cold-start", project);
  const excluded = sample("excluded", project);
  const excludedId = (await call("list")).sessions.find(r => r.title === "excluded").id;
  await call("override", { ids: [excludedId], targets: [] });
  await call("toggle", { id: b, enabled: false });
  const initial = batches.length;
  const mcp = spawn(bin, ["mcp"], { env });
  try {
    for (let i = 0; i < 80 && batches.length === initial; i++)
      await new Promise(resolve => setTimeout(resolve, 100));
    const now = await call("list");
    assert.equal(now.sessions.find(r => r.title === "cold-start").marks[a]?.status, "已同步");
    assert.equal(now.sessions.find(r => r.title === "cold-start").marks[a]?.via, "启动补传");
    assert.deepEqual(batches.slice(initial).map(x => x.key), ["Bearer synthetic"]);
    assert.deepEqual(now.sessions.find(r => r.title === "excluded").marks, {});
  } finally {
    mcp.stdin.end();
    await once(mcp, "exit");
  }
  fs.unlinkSync(missed);
  fs.unlinkSync(excluded);
  await call("toggle", { id: b, enabled: true });
  const paused = batches.length;
  await call("toggle", { id: a, enabled: false });
  await hook(sample("paused", project));
  assert.ok(batches.length > paused && batches.slice(paused).every((x) => x.key === "Bearer second"));
  assert.ok((await call("upload", { ids, targets: [a] })).error);
  await call("toggle", { id: a, enabled: true });
  const archive = path.join(home, "archived_sessions");
  fs.mkdirSync(archive);
  const moved = path.join(archive, "old.jsonl");
  fs.renameSync(old, moved);
  assert.equal((await call("list")).sessions.find((r) => r.id === ids[0]).archived, true);
  const start = batches.length;
  assert.deepEqual(await call("upload", { ids, targets: [b] }), { done: 1, pending: 0 });
  assert.ok(batches.length > start && batches.slice(start).every((x) => x.key === "Bearer second"));
  const done = batches.length;
  await call("upload", { ids, targets: [b] });
  assert.equal(batches.length, done);
  await call("override", { ids, targets: [a] });
  await hook(moved);
  assert.ok(batches.length > done && batches.slice(done).every((x) => x.key === "Bearer synthetic"));
  const batchProject = project + "-history";
  sample("history-one", batchProject, "2024-02-01T11:00:00Z");
  sample("history-two", batchProject, "2024-02-02T11:00:00Z");
  const items = (await call("list")).sessions.filter((r) => r.project === batchProject);
  const plan = { project: batchProject, ids: items.map((r) => r.id), targets: [a, b], scope: "missing" };
  const previously = batches.length;
  await call("projects", { project: batchProject, targets: [a, b] });
  assert.equal(batches.length, previously);
  assert.ok((await call("history", { ...plan, ids: [...plan.ids, ...ids] })).error);
  assert.equal(batches.length, previously);
  await call("upload", { ids: [items[0].id], targets: [a] });
  assert.deepEqual(await call("history", plan), { done: 3, pending: 0 });
  assert.deepEqual(await call("history", plan), { done: 0, pending: 0 });
  assert.deepEqual(await call("history", { ...plan, scope: "all" }), { done: 4, pending: 0 });
  assert.equal((await call("list")).targets.filter((t) => t.projects.includes(batchProject)).length, 2);
  const last = batches.length;
  await call("override", { ids, targets: [] });
  await call("projects", { project, targets: [] });
  await hook(sample("off", project));
  assert.equal(batches.length, last);
  assert.ok((await call("connect", { id: a, name: "New", base })).id === a);
  assert.ok((await call("remove", { id: b })).ok);
  assert.equal((await call("list")).targets.length, 1);
  await call("remove", { id: a });
  // A pre-existing installer may already have delivered the same source.
  const config = path.join(home, "1flowbase", "collectors", "codex", "existing", "config.json");
  const cli = (...args) => {
    const result = spawnSync(bin, [...args, "--config", config], { env, input: "synthetic" });
    assert.equal(result.status, 0, result.stderr.toString());
  };
  cli("configure", "--endpoint", base + "/api/logs/v1/events", "--key-stdin");
  cli("install-hooks");
  cli("install-hooks");
  const legacyHook = spawn(bin, ["hook", "--config", config], { env });
  legacyHook.stdin.end(JSON.stringify({ hook_event_name: "UserPromptSubmit", transcript_path: moved }));
  assert.equal((await once(legacyHook, "exit"))[0], 0);
  assert.ok(batches.length > last);
  const prior = batches.length;
  const beforeLegacy = await call("list");
  assert.equal(beforeLegacy.legacy[0].id, "existing");
  assert.ok((await connect("legacy", "synthetic")).error);
  const legacy = (await call("connect", { base, name: "legacy", legacy: "existing" })).id;
  assert.ok(legacy);
  assert.doesNotMatch(fs.readFileSync(path.join(home, "hooks.json"), "utf8"), /1flowbase agent logs/);
  assert.deepEqual((await call("list")).targets[0].projects, []);
  assert.deepEqual(await call("upload", { ids, targets: [legacy] }), { done: 1, pending: 0 });
  assert.equal(batches.length, prior);
  // 0.5.0 upgrade: keep the original grant time and the existing ACK.
  const root = path.join(home, "1flowbase", "collectors", "codex", ".plugin");
  const settings = path.join(root, fs.readdirSync(root)[0], "settings.json");
  const previous = JSON.stringify({ config, projects: { [project]: 1234 } });
  fs.writeFileSync(settings, previous);
  const migrated = await call("list");
  assert.deepEqual(migrated.targets[0].projects, [project]);
  assert.equal(fs.readFileSync(settings, "utf8"), previous);
  await hook(moved);
  assert.equal(batches.length, prior);
  assert.ok((await connect("new target", "second")).id);
  assert.equal(JSON.parse(fs.readFileSync(settings, "utf8")).targets.previous.projects[project], 1234);
  assert.equal((await call("list")).targets.length, 2);
  const preview = await call("preview", { id: ids[0] });
  assert.deepEqual(preview.messages, [{ role: "user_message", text: "old" }]);
});
test("MCP Apps surface never lists private data in model content", async (t) => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "logs-mcp-"));
  const child = spawn(process.env.FLOWBASE_COLLECTOR_TEST_BINARY, ["mcp"], {
    env: { ...process.env, CODEX_HOME: home, LOCALAPPDATA: home, XDG_DATA_HOME: home },
  });
  const rl = (await import("node:readline")).createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  t.after(() => {
    child.kill();
    fs.rmSync(home, { recursive: true, force: true });
  });
  let id = 0;
  async function rpc(method, params = {}) {
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }) + "\n");
    const row = await rl.next();
    assert.ok(!row.done);
    return JSON.parse(row.value).result;
  }
  assert.ok((await rpc("initialize", { protocolVersion: "2025-06-18" })).capabilities.resources);
  const { tools } = await rpc("tools/list");
  assert.deepEqual(tools[1]._meta.ui.visibility, ["app"]);
  const uri = tools[0]._meta.ui.resourceUri;
  const data = await rpc("resources/read", { uri });
  assert.equal(data.contents[0].mimeType, "text/html;profile=mcp-app");
  assert.match(data.contents[0].text, /ui\/initialize/);
  const tab = await rpc("tools/call", { name: tools[0].name, arguments: {} });
  assert.ok(tab._meta.access);
  assert.ok(!JSON.stringify(tab.content).includes(tab._meta.access));
  const query = (access) => rpc("tools/call", { name: tools[1].name, arguments: { action: "list", access } });
  assert.ok((await query("bad")).isError);
  const state = await query(tab._meta.access);
  assert.deepEqual(state._meta.data.targets, []);
  assert.ok(!JSON.stringify(state.content).includes("sessions"));
});
test("MCP owns one stable loopback panel across idle stdin, restarts and competing clients", async (t) => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "logs-lifetime-"));
  const env = { ...process.env, CODEX_HOME: home, LOCALAPPDATA: home, XDG_DATA_HOME: home };
  const bin = process.env.FLOWBASE_COLLECTOR_TEST_BINARY;
  const active = new Set();
  t.after(async () => {
    for (const child of active) {
      if (child.exitCode === null) {
        const closed = once(child, "exit");
        child.kill();
        await closed;
      }
    }
    fs.rmSync(home, { recursive: true, force: true });
  });
  async function start() {
    const child = spawn(bin, ["mcp"], { env });
    active.add(child);
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize" }) + "\n");
    const [data] = await once(child.stdout, "data");
    assert.equal(JSON.parse(data).id, 1);
    return child;
  }
  async function stop(child) {
    const closed = once(child, "exit");
    child.stdin.end();
    assert.equal((await closed)[0], 0);
    active.delete(child);
  }
  const address = () => {
    const probe = spawnSync(bin, ["panel", "--no-open"], { env, timeout: 3000 });
    assert.equal(probe.status, 0, "panel should reuse the MCP listener and exit");
    return new URL(probe.stdout.toString().trim());
  };
  const first = await start();
  const url = address();
  assert.equal(url.hostname, "127.0.0.1");
  const check = async () => {
    assert.ok(address().href === url.href);
    const res = await fetch(url.origin + "/api", {
      method: "POST", headers: { origin: url.origin, "x-panel": url.hash.slice(1), "content-type": "application/json" },
      body: JSON.stringify({ action: "list" }), signal: AbortSignal.timeout(3000),
    });
    assert.deepEqual((await res.json()).targets, []);
  };
  await check();
  const second = await start();
  await check();
  await stop(first);
  for (let i = 0; i < 50; i++) {
    if (await fetch(url.origin).then(r => r.ok, () => false)) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  await check();
  await stop(second);
  await assert.rejects(fetch(url.origin));
  const restarted = await start();
  await check();
  await stop(restarted);

  // A different application can take the previous port between launches.
  const other = createServer((req, res) => res.end("unrelated"));
  other.listen(Number(url.port), "127.0.0.1");
  await once(other, "listening");
  t.after(() => other.close());
  const moved = await start();
  const next = address();
  assert.notEqual(next.port, url.port);
  assert.ok(next.hash !== url.hash);
  assert.equal((await fetch(next.origin + "/api", {
    method: "POST", headers: { origin: next.origin, "x-panel": url.hash.slice(1), "content-type": "application/json" },
    body: JSON.stringify({ action: "list" }),
  })).status, 403);
  await stop(moved);

  const standalone = spawn(bin, ["panel", "--no-open"], { env });
  active.add(standalone);
  const [data] = await once(standalone.stdout, "data");
  assert.ok(data.toString().trim() === next.href);
  const closed = once(standalone, "exit", { signal: AbortSignal.timeout(6000) });
  const plugin = await start();
  assert.equal((await closed)[0], 0);
  active.delete(standalone);
  assert.ok(address().href === next.href);
  await stop(plugin);
});
