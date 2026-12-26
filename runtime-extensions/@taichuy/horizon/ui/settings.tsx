import React, { useEffect, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Drawer,
  Grid,
  Empty,
  Input,
  Select,
  Space,
  Switch,
  Tabs,
  Tag,
  Typography,
  theme,
  Popconfirm,
} from "antd";
import {
  DataTable,
  DataTableLayout,
  DataTableColumnSettings,
  usePersistedDataTableConfiguration,
} from "@1flowbase/data-table";
import { request } from "@1flowbase/plugin-settings";

type Config = {
  channel: string;
  enabled: boolean;
  targets: string[];
  has_key: boolean;
};
type Row = {
  channel: string;
  title: string;
  url: string;
  source?: string;
  published_at?: string | number;
  story_id?: string;
  score?: number;
  comments?: number;
};
type Report = {
  items: Row[];
  outcomes: { channel: string; error?: string; count?: number }[];
  status: string;
};
const repo = "https://github.com/Thysrael/Horizon";
async function call<T>(
  op: string,
  params: Record<string, string> = {},
  draft?: object,
) {
  const post = op === "save" || op === "search_twitter";
  const search = new URLSearchParams(params).toString();
  const result = await request<
    T & { success: boolean; error?: { code: string } }
  >({
    path:
      "/api/console/managed-services/horizon/" +
      op +
      (!post && search ? "?" + search : ""),
    method: post ? "POST" : "GET",
    body: post ? (draft ?? params) : undefined,
    cache: "no-store",
  });
  if (!result.success) throw Error(result.error?.code || "request_failed");
  return result;
}
const names: Record<string, string> = {
  google: "Google News",
  gdelt: "GDELT",
  hackernews: "Hacker News",
  github: "GitHub",
  rss: "RSS / Atom",
  reddit: "Reddit",
  telegram: "Telegram",
  twitter: "X · Apify",
  openbb: "OpenBB",
};
const defaults: Record<string, string> = {
  google: "OpenAI",
  gdelt: "OpenAI",
  github: "rust-lang/rust",
  twitter: "OpenAI",
  openbb: "AAPL",
};
const tools: Record<string, string> = {
  google: "search_google_news",
  gdelt: "search_gdelt",
  hackernews: "get_hackernews",
  github: "get_github_releases",
  rss: "get_rss_items",
  reddit: "get_reddit_posts",
  telegram: "get_telegram_messages",
  twitter: "search_twitter",
  openbb: "get_company_news",
};
const paid = (id: string) => ["twitter", "openbb"].includes(id);
const link = (url: string, label: string) => (
  <Typography.Link href={url} target="_blank" rel="noopener noreferrer">
    {label} ↗
  </Typography.Link>
);
export default function Horizon({
  ctx,
}: {
  ctx: {
    ui: { locale?: string };
    currentUser?: { isRoot?: boolean; permissions?: readonly string[] };
  };
}) {
  const zh = ctx.ui.locale?.startsWith("zh");
  const t = (cn: string, en: string) => (zh ? cn : en);
  const can = (id: string) =>
    ctx.currentUser?.isRoot ||
    ctx.currentUser?.permissions?.includes("horizon." + id);
  const info: Record<string, [string, string, string?]> = {
    google: [
      t(
        "Google 新闻 RSS · 无需注册，按关键词和地区版本查询。",
        "Google News RSS · Public keyword search by edition.",
      ),
      "https://news.google.com/rss",
    ],
    gdelt: [
      t(
        "全球新闻 DOC API · 无需注册，短词可能被拒绝。",
        "Public DOC API · Short terms may be rejected.",
      ),
      "https://blog.gdeltproject.org/gdelt-doc-2-0-api-debuts/",
    ],
    hackernews: [
      t(
        "Algolia 公开接口 · 无需注册，查看首页帖子和评论。",
        "Public Algolia front page and comments.",
      ),
      "https://hn.algolia.com/api",
    ],
    github: [
      t(
        "公开仓库发布与用户动态 · 可匿名访问，限流时可创建只读 Token。",
        "Public releases and activity. Optional read-only token for rate limits.",
      ),
      "https://github.com/settings/tokens",
      "rust-lang/rust",
    ],
    rss: [
      t(
        "公开订阅 · 每行一个 HTTPS 地址，勿填密钥或私有链接。",
        "Public HTTPS feeds, one per line. No private links or tokens.",
      ),
      "https://www.rssboard.org/rss-specification",
      "https://hnrss.org/frontpage",
    ],
    reddit: [
      t(
        "社区热门帖 · 每行填写社区名，无需 r/。公开访问可能受限。",
        "Hot posts. One subreddit per line without r/. Access may be restricted.",
      ),
      "https://www.reddit.com/dev/api/",
      "programming",
    ],
    telegram: [
      t(
        "公开频道预览 · 每行填写频道名，去掉 @。",
        "Public channel previews. One handle per line without @.",
      ),
      "https://t.me/s/telegram",
      "telegram",
    ],
    twitter: [
      t(
        "Apify · 注册后在 Integrations 复制 Token，开通 altimis/scweet。每次查询或测试都会启动计费任务。",
        "Apify · Enable altimis/scweet and copy the Integrations token. Each test or query starts a billable run.",
      ),
      "https://console.apify.com/account/integrations",
    ],
    openbb: [
      t(
        "填写 OpenBB HTTPS 网关根地址，可选 Bearer Token。供应商密钥在 OpenBB 配置，默认 nasdaq。改址清除旧密钥。",
        "HTTPS gateway root and optional bearer token. Set provider keys in OpenBB. Default nasdaq. Changing URL clears token.",
      ),
      "https://docs.openbb.co/odp/python/quickstart/rest_api",
      "https://openbb.example.com",
    ],
  };
  const [configs, setConfigs] = useState<Config[]>([]),
    [op, setOp] = useState("search_news"),
    [term, setTerm] = useState(""),
    [days, setDays] = useState("1"),
    [edition, setEdition] = useState(""),
    [provider, setProvider] = useState("nasdaq");
  const [draft, setDraft] = useState<Config>(),
    [key, setKey] = useState<string>(),
    [error, setError] = useState(""),
    [notice, setNotice] = useState(""),
    [busy, setBusy] = useState(false),
    [report, setReport] = useState<Report>(),
    [filter, setFilter] = useState("");
  const { token } = theme.useToken();
  const [tab, setTab] = useState("search");
  const reason = (code: string) =>
    (
      ({
        rate_limited: t(
          "请求过于频繁，请稍后重试",
          "Rate limited. Try again later.",
        ),
        access_denied: t(
          "访问受限，请检查渠道权限或凭证",
          "Access denied. Check access or credentials.",
        ),
        network: t("网络请求失败", "Network request failed"),
        invalid_url: t("需要公开 HTTPS 域名地址", "Use a public HTTPS domain"),
        target_required: t("请先填写查询对象", "Configure a target first"),
        key_required: t("需要 Token", "Token required"),
        invalid_target: t("查询对象格式错误", "Invalid target"),
        upstream: t("上游服务异常", "Upstream unavailable"),
      }) as Record<string, string>
    )[code] ?? code;
  const fail = (e: unknown) =>
    setError(
      e instanceof Error ? reason(e.message) : t("请求失败", "Request failed"),
    );
  useEffect(() => {
    let live = true;
    call<{ items: Config[] }>(can("settings") ? "settings" : "list_channels")
      .then((r) => {
        if (live)
          setConfigs(
            r.items.map((c) =>
              can("settings") ? c : { ...c, enabled: true, targets: [] },
            ),
          );
      })
      .catch(fail);
    return () => {
      live = false;
    };
  }, []);
  const enabled = configs.filter((c) => c.enabled);
  const options = enabled.map((c) => ({
    value: tools[c.channel],
    label: names[c.channel],
  }));
  if (enabled.some((c) => ["google", "gdelt"].includes(c.channel)))
    options.unshift({
      value: "search_news",
      label: t("跨渠道新闻", "News search"),
    });
  if (enabled.some((c) => c.channel === "github"))
    options.push({
      value: "get_github_events",
      label: t("GitHub 用户动态", "GitHub events"),
    });
  if (enabled.some((c) => c.channel === "hackernews"))
    options.push({
      value: "get_hackernews_comments",
      label: t("HN 评论", "HN comments"),
    });
  const news = ["search_news", "search_google_news", "search_gdelt"].includes(
    op,
  );
  const keyword = news || op === "search_twitter";
  const placeholders: Record<string, string> = {
    get_github_releases: "owner/repo",
    get_github_events: "username",
    get_company_news: "AAPL",
    get_hackernews_comments: "Story ID",
  };
  const savedTargets =
    configs
      .find((c) => c.channel === "github")
      ?.targets.filter((x) =>
        op === "get_github_events" ? !x.includes("/") : x.includes("/"),
      ) ?? [];
  const change = (next: string) => {
    setOp(next);
    setTerm("");
    setReport(undefined);
    setFilter("");
    setError("");
    setNotice("");
  };
  async function execute(action: string, value: string, test = false) {
    setBusy(true);
    setError("");
    setNotice("");
    if (!test) {
      setReport(undefined);
      setFilter("");
    }
    try {
      const args: Record<string, string> = {};
      if (action.startsWith("search_")) args.query = value.trim();
      else if (value) args.target = value.trim();
      if (action.startsWith("search_") && action !== "search_twitter") {
        args.days = test ? "1" : days;
        if (edition && !test) args.edition = edition;
      }
      if (action === "get_company_news")
        args.provider = test ? "nasdaq" : provider;
      const r = await call<Report>(action, args);
      if (test) {
        const errors = r.outcomes.filter((x) => x.error);
        if (errors.length) throw Error(errors.map((x) => x.error).join(", "));
        setNotice(t("连接正常，返回 ", "Connected · ") + r.items.length);
      } else setReport(r);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }
  function openConfig(config: Config) {
    setDraft(config);
    setKey(undefined);
    setNotice("");
    setError("");
  }
  async function save(config: Config, credential?: string) {
    setBusy(true);
    setError("");
    try {
      const { channel, enabled, targets } = config;
      const r = await call<{ item: Config }>(
        "save",
        {},
        {
          channel,
          enabled,
          targets: targets.map((x) => x.trim()).filter(Boolean),
          key: credential,
        },
      );
      setConfigs(configs.map((c) => (c.channel === channel ? r.item : c)));
      setDraft(undefined);
      setKey(undefined);
      change("search_news");
      setNotice(t("已保存", "Saved"));
    } catch (e) {
      if (!draft && e instanceof Error && e.message === "target_required") {
        openConfig(config);
      }
      fail(e);
    } finally {
      setBusy(false);
    }
  }
  const confirm = (
    id: string,
    action: () => void,
    label: string,
    primary = false,
    disabled = false,
  ) => {
    const button = (
      <Button
        type={primary ? "primary" : "link"}
        size={primary ? "middle" : "small"}
        disabled={disabled || busy}
        onClick={paid(id) ? undefined : action}
      >
        {label}
      </Button>
    );
    return paid(id) ? (
      <Popconfirm
        title={t("此请求可能计费，继续？", "This may incur fees. Continue?")}
        onConfirm={action}
      >
        {button}
      </Popconfirm>
    ) : (
      button
    );
  };
  const search = (
    <Space orientation="vertical" size="middle" style={{ width: "100%" }}>
      <Card size="small">
        <Space wrap>
          <Select
            disabled={busy}
            aria-label="Channel"
            style={{ width: 192 }}
            value={options.some((o) => o.value === op) ? op : undefined}
            placeholder={t("选择渠道", "Select source")}
            options={options}
            onChange={change}
          />
          {(keyword || placeholders[op]) && (
            <Input
              allowClear
              style={{ width: 240 }}
              value={term}
              onChange={(e) => setTerm(e.target.value)}
              placeholder={
                keyword ? t("输入关键词", "Search keywords") : placeholders[op]
              }
            />
          )}
          {(op === "get_github_events" || op === "get_github_releases") &&
            savedTargets.length > 0 && (
              <Select
                style={{ width: 170 }}
                value={undefined}
                placeholder={t("选择已保存对象", "Saved targets")}
                options={savedTargets.map((value) => ({ value, label: value }))}
                onChange={(v: string) => setTerm(v)}
              />
            )}
          {op === "get_company_news" && (
            <Input
              value={provider}
              placeholder="Provider"
              onChange={(e) => setProvider(e.target.value)}
            />
          )}
          {news && (
            <>
              <Select
                style={{ width: 110 }}
                value={days}
                onChange={setDays}
                options={["1", "3", "7", "30"].map((value) => ({
                  value,
                  label: value + t(" 天", " d"),
                }))}
              />
              <Select
                style={{ width: 140 }}
                value={edition}
                onChange={setEdition}
                options={[
                  { value: "", label: t("默认地区", "Default") },
                  { value: "cn", label: "中国 · 中文" },
                  { value: "us", label: "US · English" },
                  { value: "gb", label: "UK · English" },
                ]}
              />
            </>
          )}
          {confirm(
            op === "search_twitter"
              ? "twitter"
              : op === "get_company_news"
                ? "openbb"
                : "",
            () => execute(op, term),
            busy ? t("查询中…", "Loading…") : t("查询", "Search"),
            true,
            !options.some((o) => o.value === op) ||
              Boolean((keyword || placeholders[op]) && !term.trim()),
          )}
        </Space>
        {op === "search_news" && (
          <div style={{ marginTop: 10 }}>
            <Typography.Text type="secondary">
              {t(
                "仅查询已启用的 Google News 和 GDELT，按原文链接去重。",
                "Searches enabled Google News and GDELT, deduplicated by URL.",
              )}
            </Typography.Text>
          </div>
        )}
      </Card>
      {report ? (
        <>
          <Space wrap>
            <Button
              type={filter ? "text" : "primary"}
              size="small"
              onClick={() => setFilter("")}
            >
              {t("全部", "All")} {report.items.length}
            </Button>
            {Array.from(new Set(report.items.map((i) => i.channel))).map(
              (id) => (
                <Button
                  key={id}
                  type={filter === id ? "primary" : "text"}
                  size="small"
                  onClick={() => setFilter(id)}
                >
                  {names[id]}{" "}
                  {report.items.filter((i) => i.channel === id).length}
                </Button>
              ),
            )}
          </Space>
          {report.outcomes.map(
            (x, i) =>
              x.error && (
                <Alert
                  key={i}
                  type="warning"
                  showIcon
                  title={`${names[x.channel]} · ${reason(x.error)}`}
                />
              ),
          )}
          {!report.items.length && (
            <Empty description={t("无结果", "No results")} />
          )}
          {report.items
            .filter((r) => !filter || r.channel === filter)
            .map((r) => (
              <article
                key={r.url}
                style={{
                  padding: "12px 0",
                  borderBottom: `1px solid ${token.colorBorderSecondary}`,
                  overflowWrap: "anywhere",
                }}
              >
                <Space wrap>
                  <Tag color="cyan">{names[r.channel]}</Tag>
                  <Typography.Text type="secondary">
                    {r.source} ·{" "}
                    {typeof r.published_at === "number"
                      ? new Date(r.published_at * 1000).toLocaleString()
                      : r.published_at}
                  </Typography.Text>
                  {r.score != null && <span>▲ {r.score}</span>}
                  {r.comments != null && (
                    <span>
                      {t("评论", "Comments")} {r.comments}
                    </span>
                  )}
                  {r.story_id && <span>ID {r.story_id}</span>}
                </Space>
                <div style={{ marginTop: 6, fontSize: 16 }}>
                  {link(r.url, r.title || r.url)}
                </div>
              </article>
            ))}
        </>
      ) : (
        <Empty
          description={t(
            "选择渠道，查询实时内容",
            "Select a source to query live content",
          )}
        />
      )}
    </Space>
  );
  const mobile = Grid.useBreakpoint().md === false;
  const columns = [
    {
      key: "channel",
      title: t("渠道", "Channel"),
      width: 158,
      mobileRole: "title" as const,
      render: (_: unknown, c: Config) => (
        <Typography.Text strong>{names[c.channel]}</Typography.Text>
      ),
    },
    {
      key: "enabled",
      title: t("状态", "Status"),
      width: 106,
      render: (_: unknown, c: Config) => (
        <Switch
          aria-label={`${names[c.channel]} · ${t("启用渠道", "Enable channel")}`}
          checked={c.enabled}
          disabled={!can("save") || busy}
          onChange={(enabled) => {
            const next = { ...c, enabled };
            if (enabled && paid(c.channel)) openConfig(next);
            else void save(next);
          }}
        />
      ),
    },
    {
      key: "billing",
      title: t("费用", "Billing"),
      width: 112,
      render: (_: unknown, c: Config) =>
        paid(c.channel) ? (
          <Tag color="warning">{t("可能计费", "Metered")}</Tag>
        ) : (
          t("公开访问", "Public")
        ),
    },
    {
      key: "has_key",
      title: t("凭证", "Credentials"),
      width: 126,
      render: (_: unknown, c: Config) =>
        c.has_key
          ? t("已配置", "Configured")
          : c.channel === "twitter"
            ? t("未配置", "Not set")
            : ["github", "openbb"].includes(c.channel)
              ? t("可选", "Optional")
              : "—",
    },
    {
      key: "description",
      title: t("说明", "Description"),
      width: 280,
      sizing: "fill" as const,
      render: (_: unknown, c: Config) => info[c.channel][0],
    },
    {
      key: "actions",
      title: t("操作", "Actions"),
      width: 256,
      mobileRole: "actions" as const,
      render: (_: unknown, c: Config) => {
        const id = c.channel;
        return (
          <Space size={4} wrap>
            <Button
              type="link"
              size="small"
              disabled={!can("save") || busy}
              onClick={() => openConfig(c)}
            >
              {t("配置", "Configure")}
            </Button>
            {confirm(
              id,
              () =>
                execute(
                  tools[id],
                  id === "github"
                    ? c.targets.find((x) => x.includes("/")) || defaults.github
                    : defaults[id] || "",
                  true,
                ),
              t("测试连接", "Test"),
              false,
              !c.enabled,
            )}
            {link(info[id][1], t("开通与文档", "Access"))}
          </Space>
        );
      },
    },
  ];
  const configuration = usePersistedDataTableConfiguration({
    columns,
    storageKey: "1flowbase.horizon.channels.columns.v1",
  });
  const [pageSize, setPageSize] = useState(10);
  const channels = (
    <DataTableLayout>
      <DataTable
        columns={columns}
        configuration={configuration}
        rowKey="channel"
        dataSource={configs}
        page={1}
        pageSize={pageSize}
        total={configs.length}
        pageSizeOptions={[10, 20, 50]}
        onPageChange={(_: number, size: number) => setPageSize(size)}
        mobileList={
          mobile
            ? {
                resetKey: "horizon-channels",
                hasMore: false,
                loading: false,
                failed: false,
                onLoadMore: async () => {},
              }
            : undefined
        }
        toolbar={
          <div style={{ display: "flex", justifyContent: "flex-end" }}>
            <DataTableColumnSettings
              columns={columns}
              configuration={configuration}
              ariaLabel={t("列设置", "Columns")}
              placeholder={t("列设置", "Columns")}
              resetLabel={t("重置列", "Reset columns")}
            />
          </div>
        }
      />
    </DataTableLayout>
  );
  const about = (
    <Card title="Horizon">
      <p>
        {t(
          "数据采集设计参考开源仓库（MIT），数据由各平台提供。",
          "Source design inspired by the MIT project. Content belongs to upstream platforms.",
        )}
      </p>
      {link(repo, "Thysrael/Horizon")}
      <p>
        MCP · horizon ·{" "}
        {link("/settings/mcp-management", t("MCP 设置", "MCP settings"))}
      </p>
      <p>
        {t(
          "仅开放查询工具。启用计费渠道后，获授权的 Agent 可直接消耗额度。",
          "Read-only tools. Authorized agents can spend quota on enabled paid channels.",
        )}
      </p>
    </Card>
  );
  const id = draft?.channel || "";
  const feedback = error ? (
    <Alert type="error" title={error} showIcon />
  ) : notice ? (
    <Alert type="success" title={notice} />
  ) : null;
  return (
    <section
      style={{
        height: "100%",
        minWidth: 0,
        overflow: "auto",
        padding: 16,
        boxSizing: "border-box",
      }}
    >
      <Space wrap>
        <Typography.Title level={3} style={{ margin: 0 }}>
          Horizon
        </Typography.Title>
        <Tag>
          {enabled.length} / {configs.length} {t("已启用", "enabled")}
        </Tag>
      </Space>
      {!draft && feedback}
      <Tabs
        activeKey={tab}
        onChange={(v) => {
          setTab(v);
          setNotice("");
          setError("");
        }}
        items={[
          { key: "search", label: t("信息搜索", "Search"), children: search },
          ...(can("settings")
            ? [
                {
                  key: "channels",
                  label: t("渠道管理", "Channels"),
                  children: channels,
                },
              ]
            : []),
          { key: "about", label: t("关于", "About"), children: about },
        ]}
      />
      {draft && (
        <Drawer
          open
          title={names[id]}
          size="min(440px,100vw)"
          onClose={() => {
            setDraft(undefined);
            setKey(undefined);
            setError("");
          }}
          extra={
            <Button
              type="primary"
              loading={busy}
              onClick={() => save(draft, key)}
            >
              {t("保存", "Save")}
            </Button>
          }
        >
          <Space orientation="vertical" size="middle" style={{ width: "100%" }}>
            {feedback}
            <Space>
              <Switch
                checked={draft.enabled}
                onChange={(enabled) => setDraft({ ...draft, enabled })}
              />
              {t("启用渠道", "Enable channel")}
            </Space>
            <div>{info[id][0]}</div>
            {link(info[id][1], t("服务入口与文档", "Access and docs"))}
            {paid(id) && (
              <Alert
                type="warning"
                title={t(
                  "启用后 Agent 也可发起计费查询。",
                  "Agents can also incur charges once enabled.",
                )}
              />
            )}
            {info[id][2] && (
              <>
                <strong>
                  {id === "openbb"
                    ? "HTTPS URL"
                    : t("查询对象（每行一个）", "Targets (one per line)")}
                </strong>
                <Input.TextArea
                  rows={id === "openbb" ? 2 : 5}
                  value={draft.targets.join("\n")}
                  placeholder={info[id][2]}
                  onChange={(e) =>
                    setDraft({ ...draft, targets: e.target.value.split("\n") })
                  }
                />
              </>
            )}
            {["github", "openbb", "twitter"].includes(id) && (
              <>
                <strong>
                  {id === "twitter" ? "Apify Token" : "Bearer Token"}
                </strong>
                <Input.Password
                  autoComplete="new-password"
                  value={key ?? ""}
                  placeholder={
                    draft.has_key
                      ? t("已保存，留空保持", "Saved · leave blank to keep")
                      : "Token"
                  }
                  onChange={(e) => setKey(e.target.value || undefined)}
                />
                {draft.has_key && (
                  <Button danger onClick={() => setKey("")}>
                    {key === ""
                      ? t("保存后清除", "Clear on save")
                      : t("清除凭证", "Clear token")}
                  </Button>
                )}
              </>
            )}
            {link(
              repo,
              t("参考仓库 · Thysrael/Horizon", "Reference · Thysrael/Horizon"),
            )}
          </Space>
        </Drawer>
      )}
    </section>
  );
}
