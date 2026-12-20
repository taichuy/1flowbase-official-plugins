"use strict";
const $ = (id) => document.getElementById(id);
const icons = {
  folder: "M3 7V5a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2ZM3 10h18",
  openFolder: "M3 17V6a2 2 0 0 1 2-2h5l2 3h6a2 2 0 0 1 2 2M3 17l2-6h17l-2 7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-3Z",
  dots: "M5 12h.1m6.9 0h.1m6.9 0h.1",
  back: "M20 12H4m7-7-7 7 7 7",
  gear: "M10 3h4l.6 2.3 2 .9 2.2-1.1 2.1 3.5-1.8 1.7v3.4l1.8 1.7-2.1 3.5-2.2-1.1-2 .9L14 21h-4l-.6-2.3-2-.9-2.2 1.1-2.1-3.5 1.8-1.7v-3.4L3.1 8.6l2.1-3.5 2.2 1.1 2-.9ZM15.4 12a3.4 3.4 0 1 1-6.8 0 3.4 3.4 0 1 1 6.8 0Z",
  check: "m5 12 4 4L19 6",
  select: "M9 5H5v14h14v-7m-10-1 3 3L21 5",
  chats: "M6 18l-3 3V6a3 3 0 0 1 3-3h12a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3H6ZM7 8h10M7 12h6",
  rules: "M4 7h12l-3-3m3 3-3 3M20 17H8l3-3m-3 3 3 3",
  targets: "M3 5h18v6H3zm0 9h18v6H3zM7 8h.1M7 17h.1",
  tasks: "M3 12a9 9 0 1 0 2-5L3 9m0-5v5h5m4-2v5l3 2",
  refresh: "M20 5v5h-5M4 19v-5h5M5 9a8 8 0 0 1 14-1M19 15a8 8 0 0 1-14 1",
  plus: "M12 5v14M5 12h14",
  search: "M16 16l5 5M18 10a8 8 0 1 1-16 0 8 8 0 1 1 16 0",
  next: "M9 5l7 7-7 7",
  send: "M12 16V3m-5 5 5-5 5 5M4 14v6h16v-6",
  expand: "M4 9V4h5m6 0h5v5M4 15v5h5m6 0h5v-5",
};
const icon = (k) => '<svg aria-hidden="true" viewBox="0 0 24 24"><path d="' + icons[k] + '"/></svg>';
const esc = (v) =>
  String(v ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
const leaf = (p) => p.split(/[\\/]/).filter(Boolean).pop() || p || "无项目";
const privacy = "上传包含完整执行轨迹，可能含源码、命令、工具输出和敏感信息。";
const embedded = window.parent !== window && location.hostname !== "127.0.0.1";
let state,
  page = "tree",
  query = "",
  tab = "全部",
  busy = false,
  toastTime,
  sheetAction,
  sequence = 0,
  origin = "*";
const selected = new Set(),
  waiting = new Map();
let ready;
const access = new Promise((resolve) => (ready = resolve));
function rpc(method, params, notify = false) {
  const msg = { jsonrpc: "2.0", method, params };
  if (notify) {
    parent.postMessage(msg, origin);
    return;
  }
  msg.id = ++sequence;
  return new Promise((resolve, reject) => {
    waiting.set(msg.id, { resolve, reject });
    parent.postMessage(msg, origin);
  });
}
async function mount() {
  if (!embedded) return;
  window.addEventListener("message", (e) => {
    if (e.source !== parent || !e.data || e.data.jsonrpc !== "2.0" || (origin !== "*" && e.origin !== origin)) return;
    const { id, result, error, method, params } = e.data;
    if (waiting.has(id)) {
      const job = waiting.get(id);
      waiting.delete(id);
      if (e.origin !== "null") origin = e.origin;
      if (error) job.reject(Error(error.message));
      else job.resolve(result);
    } else if (method === "ui/notifications/tool-result" && params?._meta?.access) {
      ready(params._meta.access);
    } else if (method === "ui/notifications/host-context-changed" && params.theme) {
      document.documentElement.style.colorScheme = params.theme;
    }
  });
  const init = await rpc("ui/initialize", {
    appInfo: { name: "Agent Logs", version: "0.8.0" },
    appCapabilities: { availableDisplayModes: ["inline", "fullscreen"] },
    protocolVersion: "2026-01-26",
  });
  if (init.hostContext?.theme) document.documentElement.style.colorScheme = init.hostContext.theme;
  rpc("ui/notifications/initialized", {}, true);
  rpc("ui/notifications/size-changed", { height: 680 }, true);
  if (window.openai?.toolResponseMetadata?.access) ready(window.openai.toolResponseMetadata.access);
}
async function call(action, fields = {}) {
  const args = { action, revision: state?.revision, ...fields };
  let data;
  if (embedded) {
    const res = await rpc("tools/call", { name: "manage_agent_logs", arguments: { ...args, access: await access } });
    data = res?._meta?.data;
    if (!data) throw Error("未收到组件数据，请从插件重新打开。");
  } else {
    const res = await fetch("/api", {
      method: "POST",
      headers: { "content-type": "application/json", "x-panel": location.hash.slice(1) },
      body: JSON.stringify(args),
    });
    data = await res.json();
  }
  if (data.error) throw Error(data.error);
  return data;
}
function toast(msg) {
  clearTimeout(toastTime);
  $("toast").textContent = msg;
  toastTime = setTimeout(() => ($("toast").textContent = ""), 4200);
}
function sheet(title, html, button, fn) {
  $("submit").disabled = false;
  $("heading").textContent = title;
  $("body").innerHTML = html;
  $("error").textContent = "";
  $("submit").hidden = !button;
  $("submit").textContent = button || "";
  $("cancel").textContent = button ? "取消" : "关闭";
  sheetAction = fn;
  if (!$("drawer").open) $("drawer").showModal();
  $("drawer").scrollTop = 0;
}
function closeSheet() {
  if (!busy) {
    $("drawer").close();
    $("body").replaceChildren();
    sheetAction = null;
  }
}
$("cancel").onclick = $("close").onclick = closeSheet;
$("drawer").oncancel = (e) => {
  e.preventDefault();
  closeSheet();
};
$("sheet").onsubmit = (e) => {
  e.preventDefault();
  if (!busy && sheetAction) sheetAction();
};
async function run(action, fields = {}, message = "已保存") {
  if (busy) return;
  busy = true;
  $("app").inert = true;
  $("sheet").inert = true;
  $("error").textContent = "";
  const button = $("submit"),
    prev = button.textContent;
  if ($("drawer").open) button.textContent = "处理中…";
  try {
    const res = await call(action, fields);
    state = action === "list" ? res : await call("list");
    if (["upload", "override"].includes(action)) {
      batchProject = null;
      selected.clear();
    }
    render();
    busy = false;
    closeSheet();
    if (action === "projects" && fields.targets.length && projectRows(fields.project).length) {
      const p = fields.project;
      sheet(
        "自动同步已保存",
        '<h3 class="wrap">' +
          esc(leaf(p)) +
          '</h3><p class="note">只对新会话生效。该项目另有 ' +
          projectRows(p).length +
          " 个已有会话，可以现在选择日志服务补传。</p>",
        "同步历史会话",
        () => historySheet(p),
      );
      $("cancel").textContent = "暂不补传";
      return;
    }
    if ("done" in res) toast("已同步 " + res.done + " 项 · 待处理 " + res.pending + " 项");
    else if (message) toast(message);
  } catch (e) {
    const msg = e.message === "Failed to fetch" ? "本机连接已结束，请从插件重新打开。" : e.message;
    if ($("drawer").open) $("error").textContent = msg;
    else if (!state) $("main").textContent = msg;
    else toast(msg);
  } finally {
    busy = false;
    $("app").inert = false;
    $("sheet").inert = false;
    if (button.textContent === "处理中…") button.textContent = prev;
  }
}
const enabled = (t) => t.available && t.enabled;
const retry = (m) => ["待重试", "上传失败"].includes(m.status);
function tasks() {
  return state.sessions
    .flatMap((row) =>
      Object.entries(row.marks).map(([id, m]) => ({ row, target: state.targets.find((t) => t.id === id), ...m })),
    )
    .filter((t) => t.target)
    .sort((a, b) => b.at - a.at);
}
const collapsed = new Set(),
  expanded = new Set();
let groups = [],
  batchProject = null,
  showHidden = false,
  focused = "",
  anchor = null,
  menuAction = null;
const previewCount = 5;
function go(next) {
  page = next;
  tab = "全部";
  batchProject = null;
  selected.clear();
  render();
  $("workspace").scrollTop = 0;
}
function render() {
  hideMenu();
  const tree = page === "tree";
  const back = '<button class="plain" id="back" aria-label="返回项目">' + icon("back") + "</button>";
  const add = '<button data-action="add" class="plain">' + icon("plus") + "添加日志服务</button>";
  const settings =
    '<button class="plain" id="settings" aria-label="设置" title="设置" aria-haspopup="menu">' +
    icon("gear") +
    "</button>";
  $("top").innerHTML =
    (tree ? "" : back) +
    '<h1 class="grow">' +
    (tree ? "Agent Logs" : page === "targets" ? "日志服务" : "同步记录") +
    "</h1>" +
    (page === "targets" ? add : "") +
    '<button class="plain" data-action="refresh" aria-label="刷新" title="刷新">' +
    icon("refresh") +
    "</button>" +
    (embedded
      ? '<button class="plain" data-action="expand" aria-label="全屏" title="全屏">' + icon("expand") + "</button>"
      : "") +
    (tree ? settings : "");
  $("find").hidden = !tree;
  $("batch").hidden = batchProject === null;
  $("main").innerHTML = '<div id="content"></div>';
  if (!tree) {
    if (page === "targets") targets();
    else historyView(tasks());
    return;
  }
  $("find").innerHTML =
    '<label class="search">' +
    icon("search") +
    '<input id="search" aria-label="搜索项目或会话" type="search" placeholder="搜索项目或会话" value="' +
    esc(query) +
    '"></label>';
  $("search").oninput = (e) => {
    query = e.target.value;
    $("workspace").scrollTop = 0;
    drawTree();
  };
  const index = new Map();
  for (const row of state.sessions) {
    if (!index.has(row.project)) index.set(row.project, []);
    index.get(row.project).push(row);
  }
  for (const t of state.targets) for (const p of t.projects) if (!index.has(p)) index.set(p, []);
  groups = Array.from(index, ([path, rows]) => ({ path, rows }));
  const counts = new Map();
  for (const g of groups) counts.set(leaf(g.path), (counts.get(leaf(g.path)) || 0) + 1);
  for (const g of groups) g.duplicate = counts.get(leaf(g.path)) > 1;
  drawTree();
}
function menuButton(name, attr) {
  return (
    '<button class="plain dots" data-menu="' +
    attr +
    '" title="更多" aria-label="' +
    esc(name) +
    ' 的更多操作" aria-haspopup="menu">' +
    icon("dots") +
    "</button>"
  );
}
function thread(row) {
  const title = esc(rowTitle(row)),
    id = row.id,
    label = status(row);
  const mark =
    label === "已同步"
      ? '<span class="ok" title="已同步">' + icon("check") + "</span>"
      : label === "未同步"
        ? ""
        : '<span class="muted">' + esc(label) + "</span>";
  const chip = row.archived ? '<span class="muted">已归档</span>' : "";
  const name = '<span class="cut grow">' + title + "</span>";
  let action;
  if (batchProject !== null) {
    action =
      '<label class="line grow"><input type="checkbox" data-select="' +
      id +
      '" ' +
      (selected.has(id) ? "checked" : "") +
      ">" +
      name +
      "</label>";
  } else {
    action = '<button class="line grow" data-detail="' + id + '">' + name + "</button>";
  }
  return (
    '<div class="thread' +
    (focused === id ? " active" : "") +
    '" title="' +
    title +
    '">' +
    action +
    chip +
    mark +
    (batchProject === null ? menuButton(title, id) : "") +
    "</div>"
  );
}
function drawTree() {
  hideMenu();
  const word = query.trim().toLocaleLowerCase();
  const batch = batchProject !== null;
  const visible = groups
    .map((g, i) => {
      if (batch && batchProject !== "*" && batchProject !== g.path) return "";
      const matches = g.path.toLocaleLowerCase().includes(word);
      const rows = g.rows.filter(
        (r) =>
          (batch ? !r.empty : showHidden || word || (!r.empty && !r.archived)) &&
          (matches || rowTitle(r).toLocaleLowerCase().includes(word)),
      );
      if (!rows.length && (word || batch || (g.rows.length && !linked(g.path).length))) return "";
      const open = batch || !!word || !collapsed.has(g.path);
      const full = batch || word || expanded.has(g.path);
      const title = esc(leaf(g.path)),
        context = g.duplicate
          ? '<small class="cut context">' + esc(g.path.split(/[\\/]/).slice(0, -1).join("/")) + "</small>"
          : "";
      const auto = linked(g.path).filter(enabled);
      const signal = auto.length
        ? '<i class="dot ok" title="自动同步至 ' + esc(auto.map((t) => t.name).join("、")) + '"></i>'
        : "";
      const folder =
        '<div class="folder" title="' +
        esc(g.path) +
        '"><button class="line grow" data-folder="' +
        i +
        '" aria-expanded="' +
        open +
        '" ' +
        (word || batch ? "disabled" : "") +
        ">" +
        icon(open ? "openFolder" : "folder") +
        '<span class="cut">' +
        title +
        "</span>" +
        context +
        "</button>" +
        signal +
        (batch ? "" : menuButton(leaf(g.path), "p" + i)) +
        "</div>";
      const more =
        !batch && !word && rows.length > previewCount
          ? '<button class="more" data-more="' + i + '">' + (full ? "收起" : "展开显示") + "</button>"
          : "";
      return (
        '<section class="project">' +
        folder +
        (open ? (full ? rows : rows.slice(0, previewCount)).map(thread).join("") + more : "") +
        "</section>"
      );
    })
    .join("");
  const noServices =
    !state.targets.length && !batch
      ? '<button class="setup" data-action="add">' + icon("plus") + "添加日志服务</button>"
      : "";
  const tools = batch ? '<label class="flex all"><input type="checkbox" id="selectAll">全选当前结果</label>' : "";
  $("content").innerHTML =
    tools +
    (visible ||
      empty(
        "chats",
        word ? "没有匹配的会话" : "暂无本机会话",
        word ? "试试其他标题或项目名称。" : "可在设置中显示归档和空会话。",
      )) +
    noServices;
  updateBatch();
}
function startBatch(path) {
  closeSheet();
  query = "";
  batchProject = path;
  selected.clear();
  render();
  $("workspace").scrollTop = 0;
}
function updateBatch() {
  const batch = batchProject !== null;
  $("batch").hidden = !batch;
  if (!batch) return;
  const inputs = [...document.querySelectorAll("[data-select]")];
  const checked = inputs.filter((i) => i.checked).length;
  const hidden = selected.size - checked;
  $("selectAll").checked = checked > 0 && inputs.length === checked;
  $("selectAll").indeterminate = checked > 0 && checked < inputs.length;
  $("selectAll").disabled = !inputs.length;
  const disabled = selected.size ? "" : "disabled";
  $("batch").innerHTML =
    '<button id="exitBatch" class="plain">取消</button><span class="grow">已选 ' +
    selected.size +
    (hidden ? "（含隐藏 " + hidden + "）" : "") +
    '</span><button class="plain" data-action="override" ' +
    disabled +
    '>自动同步</button><button class="primary" data-action="upload" ' +
    disabled +
    ">同步到…</button>";
}
function hideMenu() {
  $("menu").hidden = true;
  if (anchor) anchor.removeAttribute("aria-expanded");
  anchor = null;
  menuAction = null;
}
function pop(btn, options, fn) {
  if (anchor === btn) {
    hideMenu();
    return;
  }
  hideMenu();
  anchor = btn;
  menuAction = fn;
  btn.setAttribute("aria-expanded", "true");
  const box = $("menu");
  box.innerHTML = options
    .map(
      ([action, title, k]) =>
        '<button role="menuitem" data-action="' +
        action +
        '">' +
        icon(k) +
        '<span class="grow">' +
        title +
        "</span></button>",
    )
    .join("");
  box.hidden = false;
  const r = btn.getBoundingClientRect(),
    w = box.offsetWidth,
    h = box.offsetHeight;
  box.style.left = Math.max(8, Math.min(innerWidth - w - 8, r.right - w)) + "px";
  box.style.top =
    Math.max(6, Math.min(innerHeight - h - 6, r.bottom + h + 8 < innerHeight ? r.bottom + 4 : r.top - h - 4)) + "px";
  box.querySelector("button").focus({ preventScroll: true });
}
function settingsMenu(btn) {
  pop(
    btn,
    [
      ["services", "日志服务", "targets"],
      ["records", "同步记录", "tasks"],
      ["batch", "批量选择", "select"],
      ["project", "添加项目", "plus"],
      ["hidden", showHidden ? "隐藏归档和空会话" : "显示归档和空会话", "folder"],
    ],
    (action) => {
      if (action === "services") go("targets");
      if (action === "records") go("tasks");
      if (action === "batch") startBatch("*");
      if (action === "project") choose("projects");
      if (action === "hidden") {
        showHidden = !showHidden;
        drawTree();
      }
    },
  );
}
function itemMenu(btn, value) {
  if (/^p\d+$/.test(value)) {
    const p = groups[Number(value.slice(1))].path;
    const choices = p ? [["automatic", "自动同步", "rules"]] : [];
    if (projectRows(p).length) {
      if (p) choices.push(["all", "同步全部历史会话", "send"], ["missing", "仅补未同步会话", "check"]);
      choices.push(["batch", "批量选择", "select"]);
    }
    if (!choices.length) {
      toast("此项目没有可同步会话");
      return;
    }
    pop(btn, choices, (action) => {
      if (action === "automatic")
        choose(
          "projects",
          [],
          p,
          linked(p).map((t) => t.id),
        );
      if (action === "all" || action === "missing") historySheet(p, action);
      if (action === "batch") startBatch(p);
    });
  } else {
    const row = state.sessions.find((r) => r.id === value);
    pop(
      btn,
      row.empty
        ? [["detail", "会话详情", "chats"]]
        : [
            ["sync", "立即同步", "send"],
            ["automatic", "自动同步", "rules"],
            ["detail", "查看同步记录", "tasks"],
          ],
      (action) => {
        if (action === "sync") choose("upload", [value]);
        if (action === "automatic") choose("override", [value], "", state.overrides[value] || []);
        if (action === "detail") detail(value);
      },
    );
  }
}
document.addEventListener("pointerdown", (e) => {
  if (anchor && !$("menu").contains(e.target) && !anchor.contains(e.target)) hideMenu();
});
document.addEventListener("keydown", (e) => {
  if (!anchor) return;
  if (e.key === "Escape") {
    anchor.focus({ preventScroll: true });
    hideMenu();
  }
  if (e.key === "Tab") hideMenu();
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const items = [...$("menu").querySelectorAll("button")];
    items[
      (items.indexOf(document.activeElement) + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length
    ].focus();
  }
});
$("workspace").addEventListener("scroll", hideMenu);
window.addEventListener("resize", hideMenu);
function empty(k, title, subtitle, button = "") {
  return (
    '<div class="empty"><div class="badge">' +
    icon(k) +
    "</div><h2>" +
    title +
    "</h2><p>" +
    subtitle +
    "</p>" +
    button +
    "</div>"
  );
}
const addButton = '<button class="primary" data-action="add">' + icon("plus") + "添加日志服务</button>";
function tabs(names) {
  return (
    '<div class="tabs">' +
    names
      .map((n) => '<button class="' + (n === tab ? "current" : "") + '" data-tab="' + n + '">' + n + "</button>")
      .join("") +
    "</div>"
  );
}
function status(row) {
  if (row.empty) return "空会话";
  const marks = Object.values(row.marks),
    done = marks.filter((m) => m.status === "已同步").length;
  if (!marks.length) return "未同步";
  if (marks.some(retry)) return done ? "部分失败" : "待重试";
  return marks.some((m) => m.status === "有更新") ? "有更新" : "已同步";
}
function pill(label) {
  return (
    '<span class="pill ' +
    (label.startsWith("已同步") ? "ok" : /失败|重试|更新/.test(label) ? "warn" : "") +
    '">' +
    esc(label) +
    "</span>"
  );
}
function targets() {
  $("content").innerHTML =
    state.targets
      .map(
        (t) =>
          '<article class="tile"><div class="flex"><div class="badge">' +
          icon("targets") +
          '</div><div class="grow"><h3 class="cut">' +
          esc(t.name) +
          '</h3><small class="cut">' +
          esc(t.base || "配置无法读取") +
          "</small></div>" +
          pill(!t.available ? "配置异常" : t.enabled ? "已启用" : "已暂停") +
          '</div><div class="actions"><small class="grow">' +
          t.projects.length +
          ' 个项目</small><button data-test="' +
          t.id +
          '">测试</button><button data-toggle="' +
          t.id +
          '">' +
          (t.enabled ? "暂停" : "启用") +
          '</button><button data-edit="' +
          t.id +
          '">编辑</button><button class="danger plain" data-remove="' +
          t.id +
          '">移除</button></div></article>',
      )
      .join("") ||
    empty(
      "targets",
      "添加第一个日志服务",
      "每个日志服务对应一个 Agent Logs 应用。相同地址可以绑定不同的密钥。",
      addButton,
    );
  $("content").insertAdjacentHTML("afterbegin", hookSummary());
  if (state.legacy.length)
    $("content").insertAdjacentHTML(
      "beforeend",
      "<h3>已有 CLI 安装</h3>" +
        state.legacy
          .map(
            (l, i) =>
              '<div class="row"><span class="grow wrap">' +
              esc(l.id) +
              "<small>" +
              esc(l.base) +
              '</small></span><button data-legacy="' +
              i +
              '">接管</button></div>',
          )
          .join(""),
    );
}
function field(title, id, value = "", type = "text", hint = "", optional = false) {
  return (
    '<label class="field">' +
    title +
    '<input id="' +
    id +
    '" autocomplete="off" type="' +
    type +
    '" value="' +
    esc(value) +
    '" placeholder="' +
    esc(hint) +
    '" ' +
    (optional ? "" : "required") +
    "></label>"
  );
}
function edit(t, legacy) {
  sheet(
    t ? "编辑日志服务" : legacy ? "接管已有安装" : "添加日志服务",
    field("服务名称", "name", t?.name || legacy?.id, "text", "例如，研发团队") +
      (legacy
        ? "<p>" +
          esc(legacy.base) +
          '</p><div class="note">将备份并移除此安装原有的全量 Hook，保留密钥和断点。重启 Codex 后检查钩子授权。</div>'
        : field("Base URL", "base", t?.base, "url", "https://flow.example.com") +
          field("应用 API Key", "key", "", "password", t ? "留空保留原密钥" : "输入应用密钥", !!t) +
          "<small>远程地址使用 HTTPS。通过空 OTLP 请求测试认证，密钥保存在本机配置文件中。</small>" +
          (t ? '<div class="note">更换地址或密钥会解除此日志服务的项目和会话绑定，请重新授权。</div>' : "")),
    legacy ? "确认接管" : "保存日志服务",
    () =>
      run(
        "connect",
        {
          name: $("name").value.trim(),
          id: t?.id,
          legacy: legacy?.id,
          base: legacy?.base || $("base").value,
          key: legacy ? "" : $("key").value,
        },
        "已保存日志服务",
      ),
  );
}
const projectRows = (p) => state.sessions.filter((row) => row.project === p && !row.empty);
const linked = (p) => state.targets.filter((t) => t.projects.includes(p));
const displayTime = (r) => {
  const time = new Date(r.created);
  return isNaN(time) ? "" : time.toLocaleTimeString("zh-CN", { hour12: false });
};
function rowTitle(r) {
  return r.title === "未命名会话" ? r.title + " · " + displayTime(r) : r.title;
}
function historySheet(p, scope = "missing") {
  const all = projectRows(p);
  if (!state.targets.some(enabled)) {
    closeSheet();
    go("targets");
    if (!state.targets.length) edit();
    return;
  }
  const defaults = linked(p).filter(enabled);
  const choices = state.targets
    .map(
      (t) =>
        '<label class="choice"><input type="checkbox" name="destination" value="' +
        t.id +
        '" ' +
        (defaults.includes(t) ? "checked " : "") +
        (enabled(t) ? "" : "disabled") +
        '><span class="grow"><b>' +
        esc(t.name) +
        (enabled(t) ? "" : " · 暂停") +
        "</b><small>" +
        esc(t.base) +
        "</small></span><small>" +
        all.filter((r) => r.marks[t.id]?.status !== "已同步").length +
        " 待补</small></label>",
    )
    .join("");
  const ids = all.map((r) => r.id);
  const selection = () => [...$("body").querySelectorAll("[name=destination]:checked")].map((input) => input.value);
  sheet(
    "同步历史会话",
    '<h3 class="wrap">' +
      esc(leaf(p)) +
      " · " +
      all.length +
      " 个会话</h3><small>" +
      esc(p) +
      "</small>" +
      '<div class="group">同步范围</div><label class="choice"><input type="radio" name="scope" value="missing" checked>仅补未同步、失败或有更新的会话</label><label class="choice"><input type="radio" name="scope" value="all">全部历史会话</label><button type="button" class="plain accent" id="pickSessions">手动选择会话 →</button>' +
      '<div class="group">接收日志服务</div>' +
      choices +
      '<div class="note"><b id="estimate"></b><p>包含已归档会话，跳过空会话。仅执行一次，不会更改自动同步规则。' +
      privacy +
      "</p></div>",
    "确认同步",
    () => run("history", { project: p, ids, targets: selection(), scope: $("sheet").elements.scope.value }),
  );
  const update = () => {
    const services = selection(),
      missing = $("sheet").elements.scope.value === "missing";
    const counts = all.map((r) => services.filter((id) => !missing || r.marks[id]?.status !== "已同步").length);
    const jobs = counts.reduce((a, b) => a + b, 0);
    $("estimate").textContent = !services.length
      ? "请勾选日志服务"
      : jobs
        ? counts.filter(Boolean).length + " 个会话 · " + services.length + " 个日志服务 · " + jobs + " 项同步任务"
        : "所选服务已全部同步";
    $("submit").disabled = !jobs;
  };
  $("body")
    .querySelectorAll("input")
    .forEach((i) => (i.onchange = update));
  $("sheet").elements.scope.value = scope;
  $("pickSessions").onclick = () => startBatch(p);
  update();
}
function hookSummary() {
  const hook = state.last_hook;
  const time = (at) => new Date(at * 1000).toLocaleString();
  const last = tasks().find(j => j.via === "自动同步" || j.via === "启动补传");
  return '<div class="tile"><b>自动同步</b><small>' +
    (hook ? "最近钩子 · " + esc(hook.event) + " · " + time(hook.at)
          : "还没收到钩子事件。请在 Codex 设置中检查 Agent Logs 的钩子是否受信任。") +
    '</small>' + (last ? '<small>' + esc(last.via) + ' · ' + esc(last.target.name) + ' · ' +
    esc(last.status) + ' · ' + time(last.at) + '</small>' : '') + '</div>';
}
function historyView(jobs) {
  const filtered = jobs.filter(
    (j) => tab === "全部" || (tab === "已同步" ? j.status === "已同步" : retry(j) || j.status === "有更新"),
  );
  $("content").innerHTML =
    hookSummary() + tabs(["全部", "需处理", "已同步"]) +
    (filtered
      .map(
        (j) =>
          '<div class="row"><button class="title" data-detail="' +
          j.row.id +
          '"><b class="cut">' +
          esc(j.row.title) +
          '</b><small class="cut">' +
          esc(j.target.name) + (j.via ? " · " + esc(j.via) : "") +
          (j.at ? " · " + new Date(j.at * 1000).toLocaleString() : "") +
          "</small>" + (j.reason ? '<small class="wrap">' + esc(j.reason) + '</small>' : '') + "</button>" +
          pill(j.status) +
          (retry(j) && enabled(j.target)
            ? '<button data-retry="' + j.row.id + '" data-to="' + j.target.id + '">重试</button>'
            : "") +
          "</div>",
      )
      .join("") || empty("tasks", "暂无同步任务", "会话上传后，你可以在这里查看每个日志服务的结果。"));
}
function choose(action, ids = [], project = "", defaults = []) {
  const chosenIds = new Set(ids);
  const rule = action === "override",
    auto = action === "projects";
  if (!state.targets.length || (action === "upload" && !state.targets.some(enabled))) {
    closeSheet();
    go("targets");
    if (!state.targets.length) edit();
    return;
  }
  if (action === "upload") {
    const chosen = state.sessions.filter((r) => chosenIds.has(r.id));
    defaults = state.targets
      .filter(
        (t) =>
          enabled(t) &&
          chosen.length &&
          chosen.every((r) => state.overrides[r.id]?.includes(t.id) ?? t.projects.includes(r.project)),
      )
      .map((t) => t.id);
  }
  const choices = state.targets
    .map(
      (t) =>
        '<label class="choice"><input name="target" type="checkbox" value="' +
        t.id +
        '" ' +
        (defaults.includes(t.id) ? "checked " : "") +
        (!enabled(t) && !auto && !rule ? "disabled" : "") +
        '><span class="grow"><b>' +
        esc(t.name) +
        (!enabled(t) ? " · 暂停" : "") +
        "</b><small>" +
        esc(t.base) +
        "</small></span></label>",
    )
    .join("");
  const summary = auto
    ? project
      ? "<p>" + esc(project) + "</p>"
      : field("本机项目绝对路径", "project")
    : "<h3>已选择 " +
      ids.length +
      " 个会话</h3>" +
      state.sessions
        .filter((r) => chosenIds.has(r.id))
        .map((r) => '<small class="cut">' + esc(rowTitle(r)) + "</small>")
        .join("");
  sheet(
    auto ? "项目自动同步" : rule ? "会话自动同步" : "选择日志服务",
    summary +
      choices +
      (rule ? '<label class="choice"><input type="checkbox" id="inherit">恢复跟随项目</label>' : "") +
      '<div class="note">' +
      (rule
        ? "保存后覆盖项目规则。勾选的日志服务将在后续触发时接收该会话的完整历史。全部取消表示不自动同步。"
        : auto
          ? "只对开启后新建的普通会话生效。"
          : "仅上传一次，不改变自动同步规则。") +
      privacy +
      "</div>",
    auto || rule ? "保存规则" : "确认上传",
    () => {
      const destinations = [...document.querySelectorAll("[name=target]:checked")].map((i) => i.value);
      if (!auto && !rule && !destinations.length) {
        $("error").textContent = "请至少选择一个日志服务";
        return;
      }
      run(action, {
        ids,
        targets: destinations,
        project: project || $("project")?.value,
        inherit: !!$("inherit")?.checked,
      });
    },
  );
  if (rule)
    $("inherit").onchange = (e) =>
      document.querySelectorAll("[name=target]").forEach((i) => (i.disabled = e.target.checked));
}
function detail(id) {
  focused = id;
  if (page === "tree") drawTree();
  const row = state.sessions.find((r) => r.id === id),
    custom = state.overrides[id];
  if (row.empty) {
    sheet(
      "空会话",
      "<h2>" +
        esc(rowTitle(row)) +
        "</h2><small>" +
        esc(row.project) +
        "</small><div class='note'>本地只有会话信息，没有可同步的消息。</div>",
      null,
    );
    return;
  }
  sheet(
    "会话详情",
    '<h2 class="wrap">' +
      esc(rowTitle(row)) +
      "</h2><small>" +
      esc(row.project) +
      '</small><div class="note">' +
      (!custom
        ? "跟随项目 · 仅适用满足启用时间的普通会话"
        : custom.length
          ? "单独同步到 " +
            state.targets
              .filter((t) => custom.includes(t.id))
              .map((t) => esc(t.name))
              .join("、")
          : "此会话已停止自动同步") +
      '</div><div class="actions"><button data-rule="' +
      id +
      '">设置规则</button><button data-one="' +
      id +
      '">同步到…</button></div>' +
      state.targets
        .map(
          (t) =>
            '<div class="row"><span class="grow wrap">' +
            esc(t.name) +
            "</span>" +
            pill(row.marks[t.id]?.status || "未同步") +
            "</div>",
        )
        .join("") +
      '<br><button data-preview="' +
      id +
      '">预览对话</button><div id="preview"></div>',
    null,
  );
}

document.addEventListener("change", (e) => {
  const id = e.target.dataset.select;
  if (id) {
    e.target.checked ? selected.add(id) : selected.delete(id);
    updateBatch();
  }
  if (e.target.id === "selectAll") {
    for (const i of document.querySelectorAll("[data-select]")) {
      i.checked = e.target.checked;
      i.checked ? selected.add(i.dataset.select) : selected.delete(i.dataset.select);
    }
    updateBatch();
  }
});
document.addEventListener("click", async (e) => {
  const btn = e.target.closest("button");
  if (!btn || busy) return;
  const d = btn.dataset,
    get = (id) => state.targets.find((t) => t.id === id);
  if ($("menu").contains(btn)) {
    const fn = menuAction;
    hideMenu();
    fn?.(d.action);
    return;
  }
  if (btn.id === "settings") return settingsMenu(btn);
  if (d.menu !== undefined) return itemMenu(btn, d.menu);
  if (btn.id === "back") go("tree");
  if (btn.id === "exitBatch") {
    batchProject = null;
    selected.clear();
    render();
  }
  if (d.folder !== undefined || d.more !== undefined) {
    const i = Number(d.folder ?? d.more),
      path = groups[i].path,
      set = d.folder !== undefined ? collapsed : expanded;
    set.has(path) ? set.delete(path) : set.add(path);
    drawTree();
  }
  if (d.tab) {
    tab = d.tab;
    selected.clear();
    render();
  }
  if (d.detail) detail(d.detail);
  if (d.edit) edit(get(d.edit));
  if (d.test) run("test", { id: d.test }, "连接正常");
  if (d.toggle) run("toggle", { id: d.toggle, enabled: !get(d.toggle).enabled });
  if (d.legacy !== undefined) edit(null, state.legacy[Number(d.legacy)]);
  if (d.remove)
    sheet(
      "移除日志服务",
      "<p>移除「" + esc(get(d.remove).name) + "」及其自动同步规则？本机断点、配置文件和已上传记录会保留。</p>",
      "移除",
      () => run("remove", { id: d.remove }),
    );
  if (d.retry)
    sheet(
      "重试同步",
      "<p>重新向「" + esc(get(d.to).name) + "」发送此会话尚未确认的记录。" + privacy + "</p>",
      "重试",
      () => run("retry", { ids: [d.retry], targets: [d.to] }),
    );
  if (d.one) choose("upload", [d.one]);
  if (d.rule) choose("override", [d.rule], "", state.overrides[d.rule] || []);
  if (d.preview) {
    const out = $("preview");
    out.textContent = "正在读取…";
    try {
      const data = await call("preview", { id: d.preview });
      out.innerHTML =
        "<small>只预览对话正文，上传还包含工具轨迹。</small>" +
        data.messages
          .map(
            (m) =>
              "<b>" + (m.role === "user_message" ? "你" : "Codex") + '</b><div class="msg">' + esc(m.text) + "</div>",
          )
          .join("");
    } catch (e) {
      out.textContent = e.message;
    }
  }
  if (d.action === "refresh") run("list", {}, "已刷新");
  if (d.action === "add") edit();
  if (d.action === "project") choose("projects");
  if (d.action === "upload" || d.action === "override") choose(d.action, [...selected]);
  if (d.action === "expand")
    rpc("ui/request-display-mode", { mode: "fullscreen" }).catch(() => toast("当前客户端不支持全屏"));
});
mount()
  .then(() => run("list", {}, ""))
  .catch((e) => ($("main").textContent = e.message));
