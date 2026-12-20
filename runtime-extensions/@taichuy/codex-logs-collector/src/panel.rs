use agent_logs_collector::{
    atomic_write, collect_one, configure, hash, probe_logs, validate_source, CheckpointLock, Config,
};
use anyhow::{ensure, Context, Result};
use codex_logs_collector::CodexAdapter;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
mod mcp;
mod server;
pub use mcp::run as mcp;
pub use server::serve;

const EVENTS: &str = "/api/logs/v1/events";
fn view() -> String {
    include_str!("panel/index.html")
        .replace("/*STYLE*/", include_str!("panel/style.css"))
        .replace("/*SCRIPT*/", include_str!("panel/view.js"))
}
type Projects = BTreeMap<PathBuf, i64>;
#[derive(Default, Serialize, Deserialize)]
struct Settings {
    targets: BTreeMap<String, Target>,
    overrides: BTreeMap<String, BTreeSet<String>>,
}
#[derive(Serialize, Deserialize)]
struct Target {
    name: String,
    config: PathBuf,
    projects: Projects,
    enabled: bool,
}
impl Settings {
    fn detach(&mut self, id: &str) {
        // Keep empty overrides: removing a destination must not enable inheritance.
        for selected in self.overrides.values_mut() {
            selected.remove(id);
        }
        self.targets.remove(id);
    }
    fn routes(&self, item: &Session, id: &str) -> bool {
        self.targets.get(id).is_some_and(|target| {
            target.enabled
                && self.overrides.get(&item.id).map_or_else(
                    || item.allowed(&target.projects),
                    |selected| selected.contains(id),
                )
        })
    }
}
struct Panel {
    adapter: CodexAdapter,
    root: PathBuf,
    settings: PathBuf,
}
#[derive(Clone, Serialize)]
struct Session {
    id: String,
    project: PathBuf,
    created: String,
    title: String,
    empty: bool,
    archived: bool,
    #[serde(skip)]
    modified: Option<std::time::SystemTime>,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    automatic: bool,
    marks: BTreeMap<String, Mark>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Mark {
    status: String,
    bytes: u64,
    #[serde(default)]
    at: i64,
    #[serde(default)]
    via: String,
    #[serde(default)]
    reason: String,
}

type Titles = BTreeMap<String, String>;
fn indexed_titles(home: &Path) -> Titles {
    let mut titles = Titles::new();
    let path = home.join("session_index.jsonl");
    if path.is_symlink() {
        return titles;
    }
    let Ok(file) = fs::File::open(path) else {
        return titles;
    };
    // Codex appends renames. A partially written last entry must not hide earlier names.
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let (Some(id), Some(name)) = (record["id"].as_str(), record["thread_name"].as_str()) {
            if !name.trim().is_empty() {
                titles.insert(id.into(), name.trim().into());
            }
        }
    }
    titles
}
fn user_text(row: &Value) -> Option<&str> {
    let p = &row["payload"];
    if row["type"] == "event_msg" && p["type"] == "user_message" {
        return p["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
    }
    if row["type"] != "response_item" || p["type"] != "message" || p["role"] != "user" {
        return None;
    }
    let kinds = p["internal_chat_message_metadata_passthrough"]["content_item_kinds"].as_array()?;
    p["content"]
        .as_array()?
        .iter()
        .zip(kinds)
        .find_map(|(part, kind)| {
            if !matches!(kind.as_str(), Some("user.text" | "user.answered_question")) {
                return None;
            }
            part["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}
#[derive(Clone, Copy)]
enum Delivery {
    Manual,
    Missing,
    Hook(bool),
    Recovery,
}
fn inspect(path: &Path, titles: Option<&Titles>) -> Result<Session> {
    let mut lines = BufReader::new(fs::File::open(path)?).lines();
    let header = lines.next().context("No header")??;
    let row: Value = serde_json::from_str(&header)?;
    ensure!(row["type"] == "session_meta", "Missing session metadata");
    let p = &row["payload"];
    let session = p["id"].as_str().context("Missing session ID")?;
    ensure!(!session.is_empty(), "Empty session ID");
    let project = PathBuf::from(p["cwd"].as_str().unwrap_or_default());
    let created = p["timestamp"]
        .as_str()
        .or_else(|| row["timestamp"].as_str())
        .unwrap_or_default()
        .to_string();
    let mut title = titles
        .and_then(|index| index.get(session))
        .cloned()
        .unwrap_or_default();
    let mut empty = true;
    for line in lines {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        empty = false;
        if titles.is_none() || !title.is_empty() {
            break;
        }
        if let Ok(row) = serde_json::from_str::<Value>(&line) {
            if let Some(text) = user_text(&row) {
                title = text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(100)
                    .collect();
                break;
            }
        }
    }
    if title.is_empty() {
        title = "未命名会话".to_owned()
    }
    Ok(Session {
        id: hash(header),
        project,
        created,
        title,
        empty,
        archived: false,
        modified: None,
        path: path.to_owned(),
        automatic: p["forked_from_id"].is_null()
            && p["forked_from_ordinal_exclusive"].is_null()
            && p["subagent_history_start_ordinal"].is_null()
            && p["source"]["subagent"].is_null(),
        marks: BTreeMap::new(),
    })
}
impl Session {
    fn allowed(&self, projects: &Projects) -> bool {
        self.automatic
            && self.project.is_absolute()
            && projects.get(&self.project).is_some_and(|start| {
                OffsetDateTime::parse(&self.created, &Rfc3339).is_ok_and(|created| {
                    created.unix_timestamp_nanos() >= i128::from(*start) * 1_000_000
                })
            })
    }
}
fn read_dir(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(!path.is_symlink(), "不能使用符号链接");
    let mut paths = vec![];
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if !entry.file_type()?.is_symlink() {
            paths.push(entry.path())
        }
    }
    Ok(paths)
}
impl Panel {
    fn new(home: PathBuf) -> Result<Self> {
        #[cfg(windows)]
        let data = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Missing LOCALAPPDATA")?);
        #[cfg(not(windows))]
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .context("Missing data directory")?;
        ensure!(data.is_absolute(), "Expected absolute user data directory");
        let root = data.join("1flowbase/collectors/codex");
        let settings = root
            .join(".plugin")
            .join(&hash(home.to_string_lossy().as_bytes())[..32])
            .join("settings.json");
        Ok(Self {
            adapter: CodexAdapter { codex_home: home },
            root,
            settings,
        })
    }
    fn load(&self) -> Result<Settings> {
        if !self.settings.try_exists()? {
            return Ok(Settings::default());
        }
        let raw: Value = serde_json::from_slice(&fs::read(&self.settings)?)?;
        if raw.get("targets").is_some() {
            return Ok(serde_json::from_value(raw)?);
        }
        // 0.5.0 held one config. Keep the original checkpoint directory and activation times.
        #[derive(Deserialize)]
        struct Previous {
            config: Option<PathBuf>,
            projects: Projects,
        }
        let old: Previous = serde_json::from_value(raw)?;
        let mut s = Settings::default();
        if let Some(config) = old.config {
            s.targets.insert(
                "previous".into(),
                Target {
                    name: "原日志服务".into(),
                    config,
                    projects: old.projects,
                    enabled: true,
                },
            );
        }
        Ok(s)
    }
    fn config(&self, t: &Target) -> Result<Config> {
        let c = Config::load(&t.config)?;
        ensure!(
            c.source_path == self.adapter.codex_home,
            "日志服务绑定了其他 Codex 目录"
        );
        Ok(c)
    }
    fn legacy(&self) -> Result<BTreeMap<String, (PathBuf, Config)>> {
        let mut result = BTreeMap::new();
        for dir in read_dir(&self.root)? {
            let path = dir.join("config.json");
            if let Ok(c) = Config::load(&path) {
                if c.source_path == self.adapter.codex_home && c.endpoint.ends_with(EVENTS) {
                    result.insert(
                        dir.file_name().unwrap().to_string_lossy().into_owned(),
                        (path, c),
                    );
                }
            }
        }
        Ok(result)
    }
    fn mark(c: &Config, id: &str) -> PathBuf {
        c.state_path.with_file_name("plugin-status").join(&id[..32])
    }
    fn inventory(&self, s: &Settings) -> Result<Vec<Session>> {
        let titles = indexed_titles(&self.adapter.codex_home);
        let archive = self.adapter.codex_home.join("archived_sessions");
        let mut dirs = vec![self.adapter.codex_home.join("sessions"), archive.clone()];
        let mut rows = vec![];
        let configs: Vec<_> = s
            .targets
            .iter()
            .filter_map(|(id, t)| self.config(t).ok().map(|c| (id, c)))
            .collect();
        while let Some(dir) = dirs.pop() {
            for path in read_dir(&dir)? {
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if !path.is_file() || path.extension().is_none_or(|x| x != "jsonl") {
                    continue;
                }
                let Ok(mut item) = inspect(&path, Some(&titles)) else {
                    continue;
                };
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                item.archived = path.starts_with(&archive);
                item.modified = meta.modified().ok();
                for (id, c) in &configs {
                    if let Ok(bytes) = fs::read(Self::mark(c, &item.id)) {
                        let mut m: Mark = serde_json::from_slice(&bytes)?;
                        if m.status == "已同步" && m.bytes != meta.len() {
                            m.status = "有更新".into()
                        }
                        item.marks.insert((*id).clone(), m);
                    }
                }
                rows.push(item);
            }
        }
        rows.sort_by(|a, b| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| b.created.cmp(&a.created))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(rows)
    }
    fn snapshot(&self, s: &Settings, revision: &str) -> Result<Value> {
        let legacy = self
            .legacy()?
            .into_iter()
            .filter(|(_, (path, _))| !s.targets.values().any(|t| &t.config == path))
            .map(|(id, (_, c))| json!({"id":id,"base":c.endpoint.trim_end_matches(EVENTS)}))
            .collect::<Vec<_>>();
        let targets = s
            .targets
            .iter()
            .map(|(id, t)| {
                let c = self.config(t).ok();
                json!({"id":id,"name":t.name,"enabled":t.enabled,"available":c.is_some(),
              "base":c.as_ref().map(|v|v.endpoint.trim_end_matches(EVENTS)),
              "projects":t.projects.keys().collect::<Vec<_>>()})
            })
            .collect::<Vec<_>>();
        let last_hook = fs::read(self.settings.with_file_name("last-hook.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
        Ok(
            json!({"last_hook":last_hook,"revision":revision,"legacy":legacy,"targets":targets,"overrides":s.overrides,"sessions":self.inventory(s)?}),
        )
    }
    async fn connect(&self, s: &mut Settings, v: &Value) -> Result<String> {
        let name = v["name"].as_str().unwrap_or_default().trim();
        ensure!(!name.is_empty(), "请输入日志服务名称");
        let base = v["base"]
            .as_str()
            .context("请输入服务地址")?
            .trim()
            .trim_end_matches('/');
        let key = v["key"].as_str().unwrap_or_default().trim();
        let endpoint = format!("{base}{EVENTS}");
        let editing = v["id"].as_str();
        ensure!(
            !s.targets
                .iter()
                .any(|(id, t)| Some(id.as_str()) != editing && t.name == name),
            "该名称已存在"
        );
        if let Some(id) = editing {
            let t = s.targets.get_mut(id).context("日志服务已移除")?;
            if key.is_empty() {
                ensure!(
                    self.config(t)?.endpoint == endpoint,
                    "修改地址必须重新输入密钥"
                );
                t.name = name.into();
                return Ok(id.to_owned());
            }
        }
        let old = self.legacy()?;
        let (path, credential) = if let Some(id) = v["legacy"].as_str() {
            let (path, c) = old.get(id).context("找不到原安装")?;
            ensure!(c.endpoint == endpoint, "地址与原安装不符");
            (path.clone(), c.api_key.as_str())
        } else {
            ensure!(
                !old.values()
                    .any(|(_, c)| c.endpoint == endpoint && c.api_key == key),
                "请从已有安装接管该应用"
            );
            let dir = self
                .settings
                .parent()
                .unwrap()
                .join(&hash(format!("{endpoint}\0{key}"))[..32]);
            (dir.join("config.json"), key)
        };
        ensure!(
            !s.targets.iter().any(|(id, t)| Some(id.as_str()) != editing
                && (t.config == path
                    || self
                        .config(t)
                        .is_ok_and(|c| c.endpoint == endpoint && c.api_key == credential))),
            "该应用已添加"
        );
        probe_logs(base, credential).await?;
        if v["legacy"].is_string() {
            super::hooks::register(&path, &self.adapter.codex_home, false)?;
        } else {
            configure(
                &path,
                endpoint,
                &self.adapter.codex_home,
                credential.to_string(),
            )?;
        }
        if let Some(id) = editing {
            if let Some(t) = s.targets.get_mut(id) {
                if t.config == path {
                    t.name = name.into();
                    return Ok(id.into());
                }
            }
            // Never redirect existing grants to a different server or credential.
            s.detach(id);
        }
        let id = agent_logs_collector::panel_nonce();
        s.targets.insert(
            id.clone(),
            Target {
                name: name.into(),
                enabled: true,
                config: path,
                projects: Projects::new(),
            },
        );
        Ok(id)
    }
    async fn deliver(&self, c: &Config, item: &Session, mode: Delivery) -> Result<bool> {
        let path = Self::mark(c, &item.id);
        let bytes = fs::metadata(&item.path)?.len();
        let via = match mode {
            Delivery::Hook(_) => "自动同步",
            Delivery::Recovery => "启动补传",
            _ => "手动同步",
        };
        let pending = if matches!(mode, Delivery::Hook(_) | Delivery::Recovery) {
            "待重试"
        } else {
            "上传失败"
        };
        let write = |status: &str, reason: &str| {
            atomic_write(
                &path,
                &serde_json::to_vec(&Mark {
                    status: status.into(),
                    via: via.into(),
                    reason: reason.into(),
                    bytes,
                    at: OffsetDateTime::now_utc().unix_timestamp(),
                })?,
            )
        };
        write(pending, "上次同步未完成")?;
        ensure!(inspect(&item.path, None)?.id == item.id, "会话已更改");
        let report = match collect_one(c, &self.adapter, &item.path).await {
            Ok(report) => report,
            Err(error) => {
                // Only expose a numeric HTTP status, never raw paths, payloads or credentials.
                let text = error.to_string();
                let code = text
                    .split_once("HTTP ")
                    .and_then(|(_, tail)| tail.get(..3))
                    .filter(|s| s.bytes().all(|b| b.is_ascii_digit()));
                let reason = match code {
                    Some(code) => format!("日志服务拒绝上传 · HTTP {code}"),
                    None if text.contains("Upload failed") => "无法连接日志服务".into(),
                    None if text.contains("receipt") => "日志服务回执异常".into(),
                    _ => "采集未完成，请检查会话文件或服务配置".into(),
                };
                write(pending, &reason)?;
                return Ok(false);
            }
        };
        if report.unattributed_files != 0 || matches!(mode, Delivery::Hook(false)) {
            write(pending, "等待会话写入完成")?;
            return Ok(false);
        }
        write("已同步", "")?;
        Ok(true)
    }

    async fn dispatch(
        &self,
        s: &Settings,
        selected: &BTreeSet<String>,
        rows: Vec<Session>,
        mode: Delivery,
    ) -> Result<Value> {
        // One worker per destination. Checkpoints within each destination serialize.
        let mut tasks = tokio::task::JoinSet::new();
        let rows = std::sync::Arc::new(rows);
        let mut count = 0;
        ensure!(
            selected
                .iter()
                .all(|id| s.targets.get(id).is_some_and(|t| t.enabled)),
            "日志服务不存在或已暂停"
        );
        for id in selected {
            let target = &s.targets[id];
            let missing = matches!(mode, Delivery::Missing);
            let id = id.clone();
            let panel = Self::new(self.adapter.codex_home.clone())?;
            let c = self.config(target);
            let rows = rows.clone();
            tasks.spawn(async move {
                let mut done = 0;
                let mut attempts = 0;
                for row in rows.iter() {
                    if missing && row.marks.get(&id).is_some_and(|m| m.status == "已同步") {
                        continue;
                    }
                    attempts += 1;
                    if let Ok(ref c) = c {
                        if panel.deliver(c, row, mode).await.unwrap_or(false) {
                            done += 1;
                        }
                    }
                }
                (done, attempts)
            });
        }
        let mut done = 0;
        while let Some(result) = tasks.join_next().await {
            let (success, attempts) = result?;
            done += success;
            count += attempts;
        }
        Ok(json!({"done":done,"pending":count-done}))
    }
    async fn request(&self, v: Value) -> Result<Value> {
        let _lock = CheckpointLock::wait(&self.settings)?;
        let mut s = self.load()?;
        let action = v["action"].as_str().context("缺少操作")?;
        let revision = hash(serde_json::to_vec(&s)?);
        if action == "list" {
            return self.snapshot(&s, &revision);
        }
        ensure!(v["revision"] == revision, "配置发生变化，请刷新后重新确认");
        let id = v["id"].as_str().unwrap_or_default();
        let mut result = json!({"ok":true});
        match action {
            "connect" => result = json!({"id":self.connect(&mut s,&v).await?}),
            "remove" => {
                ensure!(s.targets.contains_key(id), "日志服务已移除");
                s.detach(id);
            }
            "test" => {
                let c = self.config(s.targets.get(id).context("日志服务已移除")?)?;
                probe_logs(
                    c.endpoint.strip_suffix(EVENTS).context("地址无效")?,
                    &c.api_key,
                )
                .await?;
                return Ok(result);
            }
            "toggle" => {
                let t = s.targets.get_mut(id).context("日志服务已移除")?;
                t.enabled = v["enabled"].as_bool().context("缺少日志服务状态")?;
            }
            "projects" | "override" | "upload" | "history" | "retry" => {
                let targets: BTreeSet<String> = serde_json::from_value(v["targets"].clone())?;
                ensure!(
                    targets.iter().all(|id| s.targets.contains_key(id)),
                    "日志服务列表已变化"
                );
                if action == "projects" {
                    let project: PathBuf = serde_json::from_value(v["project"].clone())?;
                    ensure!(project.is_absolute(), "请输入项目绝对路径");
                    let now =
                        (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000 + 1) as i64;
                    for (id, t) in &mut s.targets {
                        if targets.contains(id) {
                            t.projects.entry(project.clone()).or_insert(now);
                        } else {
                            t.projects.remove(&project);
                        }
                    }
                } else {
                    let ids: BTreeSet<String> = serde_json::from_value(v["ids"].clone())?;
                    let chosen: Vec<_> = self
                        .inventory(&s)?
                        .into_iter()
                        .filter(|row| ids.contains(&row.id))
                        .collect();
                    ensure!(
                        !ids.is_empty() && chosen.len() == ids.len(),
                        "会话已变化，请刷新"
                    );
                    ensure!(chosen.iter().all(|r| !r.empty), "空会话没有可同步的消息");
                    if action == "history" {
                        let project: PathBuf = serde_json::from_value(v["project"].clone())?;
                        ensure!(
                            !targets.is_empty()
                                && project.is_absolute()
                                && chosen.iter().all(|r| r.project == project),
                            "请确认项目与日志服务"
                        );
                        let mode = match v["scope"].as_str() {
                            Some("all") => Delivery::Manual,
                            Some("missing") => Delivery::Missing,
                            _ => anyhow::bail!("请选择历史同步范围"),
                        };
                        return self.dispatch(&s, &targets, chosen, mode).await;
                    }
                    if action == "override" {
                        for id in ids {
                            if v["inherit"] == true {
                                s.overrides.remove(&id);
                            } else {
                                s.overrides.insert(id, targets.clone());
                            }
                        }
                    } else {
                        ensure!(!targets.is_empty(), "请选择日志服务");
                        if action == "retry" {
                            for row in &chosen {
                                for target in &targets {
                                    let mark = row.marks.get(target).context("没有待重试的任务")?;
                                    ensure!(
                                        mark.status == "上传失败"
                                            || (mark.status == "待重试" && s.routes(row, target)),
                                        "任务状态或自动授权已改变，请重新选择会话"
                                    );
                                }
                            }
                        }
                        return self.dispatch(&s, &targets, chosen, Delivery::Manual).await;
                    }
                }
            }
            "preview" => {
                let item = self
                    .inventory(&s)?
                    .into_iter()
                    .find(|r| r.id == id)
                    .context("会话未找到")?;
                let mut messages = vec![];
                for line in BufReader::new(fs::File::open(item.path)?).lines() {
                    let Ok(row) = serde_json::from_str::<Value>(&line?) else {
                        continue;
                    };
                    if row["type"] != "event_msg" {
                        continue;
                    }
                    let payload = &row["payload"];
                    if matches!(
                        payload["type"].as_str(),
                        Some("agent_message" | "user_message")
                    ) {
                        if let Some(text) = payload["message"].as_str() {
                            messages.push(json!({"role":payload["type"],"text":text}));
                        }
                    }
                }
                return Ok(json!({"messages":messages}));
            }
            _ => anyhow::bail!("未知操作"),
        }
        atomic_write(&self.settings, &serde_json::to_vec(&s)?)?;
        Ok(result)
    }
}

// One scan per startup burst. Revalidate each route under the settings lock
// so pausing a destination while a scan runs also stops subsequent deliveries.
async fn recover(home: PathBuf) -> Result<()> {
    let panel = Panel::new(home)?;
    if !panel.settings.is_file() {
        return Ok(());
    }
    let Ok(_scan) = CheckpointLock::acquire(&panel.settings.with_file_name("recovery")) else {
        return Ok(());
    };
    let initial = panel.load()?;
    if !initial.targets.iter().any(|(id, t)| {
        t.enabled
            && (!t.projects.is_empty() || initial.overrides.values().any(|ids| ids.contains(id)))
    }) {
        return Ok(());
    }
    for row in panel.inventory(&initial)? {
        if row.empty {
            continue;
        }
        let mut selected: BTreeSet<_> = initial
            .targets
            .keys()
            .filter(|id| {
                initial.routes(&row, id)
                    && !row.marks.get(*id).is_some_and(|m| m.status == "已同步")
            })
            .cloned()
            .collect();
        if selected.is_empty() {
            continue;
        }
        let _lock = CheckpointLock::wait(&panel.settings)?;
        let current = panel.load()?;
        selected.retain(|id| {
            current.routes(&row, id) && current.targets[id].config == initial.targets[id].config
        });
        if !selected.is_empty() {
            panel
                .dispatch(&current, &selected, vec![row], Delivery::Recovery)
                .await?;
        }
    }
    Ok(())
}

pub async fn hook(home: PathBuf) -> Result<()> {
    let panel = Panel::new(home)?;
    if !panel.settings.try_exists()? {
        return Ok(());
    }
    let mut bytes = vec![];
    std::io::stdin().read_to_end(&mut bytes)?;
    let input: Value = serde_json::from_slice(&bytes)?;
    let event = input["hook_event_name"].as_str().unwrap_or_default();

    if !matches!(
        event,
        "UserPromptSubmit" | "PostToolUse" | "Stop" | "Interrupt" | "SessionEnd"
    ) {
        return Ok(());
    }
    let _ = atomic_write(
        &panel.settings.with_file_name("last-hook.json"),
        &serde_json::to_vec(
            &json!({"event":event,"at":OffsetDateTime::now_utc().unix_timestamp()}),
        )?,
    );
    let Some(path) = input["transcript_path"].as_str() else {
        return Ok(());
    };
    let path = Path::new(path);

    if !path.is_absolute() || !path.is_file() {
        return Ok(());
    }
    let s = panel.load()?;
    if !s.targets.values().filter(|t| t.enabled).any(|t| {
        panel
            .config(t)
            .is_ok_and(|c| validate_source(&c, &panel.adapter, path).is_ok())
    }) {
        return Ok(());
    }
    let item = inspect(path, None)?;
    if item.empty {
        return Ok(());
    }
    let mut selected: BTreeSet<_> = s
        .targets
        .keys()
        .filter(|id| s.routes(&item, id))
        .cloned()
        .collect();
    if selected.is_empty() {
        return Ok(());
    }
    let settled = match (event, input["turn_id"].as_str()) {
        ("Stop" | "Interrupt", Some(turn)) => super::hooks::await_terminal(path, turn).await?,
        _ => true,
    };
    let _lock = CheckpointLock::wait(&panel.settings)?;
    let current = panel.load()?;
    selected.retain(|id| current.routes(&item, id));
    panel
        .dispatch(&current, &selected, vec![item], Delivery::Hook(settled))
        .await?;
    Ok(())
}
