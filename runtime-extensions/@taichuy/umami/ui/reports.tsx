import { periodBounds, PeriodPicker, FilterButton, TrafficBars, type Period } from './controls';
import React, { useEffect, useMemo, useState } from 'react';
import { Alert, Button, Space, Tag, Typography } from 'antd';
import { Input, Modal, Card, Empty, Pagination, Select, Spin, Tabs, theme } from 'antd';
import { call, hostPath, hostsApi, type HostSummary } from './api';
import { copy, errorText } from './copy';

type Viewer = { ui: { locale?: string }; currentUser?: { isRoot?: boolean; permissions?: readonly string[] } };
type Scope = {
  zh: boolean;
  can: (op: string) => boolean;
  base: string;
  websiteId: string;
  query: string;
  periodQuery: string;
};
type Paged<T> = { data: T[]; count: number; page: number; pageSize: number };
type Site = { id: string; name: string; domain: string };
type Point = { x: string; y: number };
type Stats = { visitors: number; visits: number; pageviews: number; bounces: number; totaltime: number };
type Activity = {
  createdAt: string;
  urlPath: string;
  eventName: string;
  referrerDomain: string;
  browser?: string;
  country?: string;
};
type Visit = {
  id: string;
  lastAt: string;
  browser: string;
  os: string;
  country: string;
  city: string;
  views: number;
  visits: number;
};
type Live = {
  totals: { visitors: number; views: number; events: number; countries: number };
  series: { views: Point[]; visitors: Point[] };
  urls: Record<string, number>;
  events: Activity[];
};
const layout = { display: 'grid', gridTemplateColumns: 'minmax(0,1fr)', gap: 16, minWidth: 0 };
const pairGrid = { ...layout, gridTemplateColumns: 'repeat(auto-fit,minmax(min(100%, max(42%, 360px)),1fr))' };
const dimensions: Record<string, [string, string]> = {
  path: ['页面', 'Pages'],
  entry: ['入口', 'Entries'],
  exit: ['出口', 'Exits'],
  title: ['页面标题', 'Titles'],
  referrer: ['来源', 'Referrers'],
  channel: ['渠道', 'Channels'],
  utmSource: ['UTM 来源', 'UTM source'],
  utmMedium: ['UTM 媒介', 'UTM medium'],
  utmCampaign: ['UTM 活动', 'UTM campaign'],
  utmContent: ['UTM 内容', 'UTM content'],
  utmTerm: ['UTM 词', 'UTM term'],
  browser: ['浏览器', 'Browsers'],
  os: ['操作系统', 'OS'],
  device: ['设备', 'Devices'],
  screen: ['屏幕', 'Screens'],
  country: ['国家', 'Countries'],
  region: ['地区', 'Regions'],
  city: ['城市', 'Cities'],
  event: ['事件', 'Events'],
};
const filterable = (key: string) => !['entry', 'exit', 'channel', 'screen'].includes(key);
const dimension = (key: string, zh: boolean) => dimensions[key][zh ? 0 : 1];
const sitePath = (s: Scope) => `${s.base}/websites/${encodeURIComponent(s.websiteId)}`;

// Each mounted resource owns exactly one request. Late responses never cross report scopes.
function Resource<T>({
  zh,
  load,
  poll,
  children,
  fallback,
}: {
  zh: boolean;
  load: (signal: AbortSignal) => Promise<T>;
  poll?: boolean;
  fallback?: React.ReactNode;
  children: (value: T) => React.ReactNode;
}) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const c = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function refresh() {
      try {
        const next = await load(c.signal);
        if (!c.signal.aborted) {
          setData(next);
          setError('');
        }
      } catch (e) {
        if (!c.signal.aborted) setError(errorText((e as { code?: string })?.code ?? '', zh ? copy.zh : copy.en));
      }
      if (poll && !c.signal.aborted) timer = setTimeout(refresh, 10000);
    }
    // Skip effects already cleaned up by a remount before dispatching any RPC.
    void Promise.resolve().then(() => {
      if (!c.signal.aborted) return refresh();
    });
    return () => {
      c.abort();
      clearTimeout(timer);
    };
  }, [retry]);
  if (error)
    return (
      <>
        {fallback}
        <Alert
          type="error"
          message={error}
          action={
            <Button
              onClick={() => {
                setError('');
                setData(undefined);
                setRetry(retry + 1);
              }}
            >
              {zh ? '重试' : 'Retry'}
            </Button>
          }
        />
      </>
    );
  return data === undefined ? (
    <>
      {fallback}
      <Spin />
    </>
  ) : (
    <>{children(data)}</>
  );
}
// Let dispatched reads finish on the multiplexed worker. Resource drops stale results
// and stops polling or paging immediately, without interrupting sibling RPCs.
async function readReport<T>(path: string) {
  const result = await call<{ data: T; status: number; error?: { code: string } }>(path, 'GET');
  if (!result.success || result.data == null)
    throw { code: [401, 403].includes(result.status) ? 'umami_permission_denied' : result.error?.code };
  return result.data;
}
function Query<T>({
  s,
  op,
  path,
  children,
}: {
  s: Scope;
  op: string;
  path: string;
  children: (data: T) => React.ReactNode;
}) {
  if (!s.can(op)) return <Alert type="warning" message={s.zh ? copy.zh.forbidden : copy.en.forbidden} />;
  return (
    <Resource<T>
      key={path}
      zh={s.zh}
      poll={op === 'getRealtime' || op === 'getWebsiteActive'}
      load={() => readReport<T>(path)}
    >
      {children}
    </Resource>
  );
}
async function allPages<T>(signal: AbortSignal, fetchPage: (page: number) => Promise<{ items: T[]; total: number }>) {
  const rows: T[] = [];
  for (let page = 1; !signal.aborted; page++) {
    const { items, total } = await fetchPage(page);
    rows.push(...items);
    if (!items.length || rows.length >= total) break;
  }
  return rows;
}
export function Reports({ ctx, manage }: { ctx: Viewer; manage: () => void }) {
  const zh = !!ctx.ui.locale?.toLowerCase().startsWith('zh');
  const [host, setHost] = useState<string>();
  const [site, setSite] = useState<string>();

  const can = (op: string) =>
    ctx.currentUser?.isRoot === true || ctx.currentUser?.permissions?.includes(`umami.api.${op}`) === true;
  return (
    <div data-testid="umami-reports" style={layout}>
      <Resource zh={zh} load={(signal) => allPages<HostSummary>(signal, (page) => hostsApi.list(signal, page, 20, ''))}>
        {(hosts) => {
          const enabled = hosts.filter((h) => h.enabled);
          if (!enabled.length)
            return (
              <Empty description={zh ? '请先添加或启用连接' : 'Add or enable a connection first'}>
                <Button type="primary" onClick={manage}>
                  {zh ? '配置连接' : 'Configure connection'}
                </Button>
              </Empty>
            );
          const current = enabled.find((h) => h.host_id === host) ?? enabled[0];
          const base = `${hostPath(current.host_id)}/api`;
          const hostPicker = (
            <Select
              aria-label={zh ? '连接' : 'Connection'}
              style={{ width: 200 }}
              value={current.host_id}
              options={enabled.map((h) => ({ value: h.host_id, label: h.name }))}
              onChange={(v) => {
                setHost(v);
                setSite(undefined);
              }}
            />
          );
          return (
            <>
              <Resource
                key={base}
                fallback={hostPicker}
                zh={zh}
                load={(signal) =>
                  allPages<Site>(signal, async (page) => {
                    const list = await readReport<Paged<Site>>(`${base}/websites?page=${page}&pageSize=20`);
                    return { items: list.data, total: list.count };
                  })
                }
              >
                {(sites) => {
                  if (!sites.length)
                    return (
                      <>
                        {hostPicker}
                        <Empty description={zh ? '没有可查看的网站' : 'No accessible websites'} />
                      </>
                    );
                  const websiteId = (sites.find((w) => w.id === site) ?? sites[0]).id;
                  return (
                    <Dashboard
                      key={websiteId}
                      scope={{ zh, can, base, websiteId, query: '', periodQuery: '' }}
                      selector={
                        <Space wrap>
                          {enabled.length > 1 && hostPicker}
                          <Select
                            aria-label={zh ? '网站' : 'Website'}
                            variant="borderless"
                            showSearch
                            optionFilterProp="label"
                            style={{ width: 270, maxWidth: '80vw', fontWeight: 600, fontSize: 18 }}
                            value={websiteId}
                            options={sites.map((w) => ({ value: w.id, label: `${w.name} · ${w.domain}` }))}
                            onChange={setSite}
                          />
                        </Space>
                      }
                    />
                  );
                }}
              </Resource>
            </>
          );
        }}
      </Resource>
    </div>
  );
}
function Dashboard({ scope, selector }: { scope: Scope; selector: React.ReactNode }) {
  const { zh } = scope;
  const [period, setPeriod] = useState<Period>(7);
  const [unit, setUnit] = useState('day');
  const [history, remember] = useState<{ period: Period; unit: string }[]>([]);
  const [tab, setTab] = useState('overview');
  const [filters, setFilters] = useState<Record<string, string>>({});
  const [tick, refresh] = useState(0);
  const range = useMemo(() => periodBounds(period), [period, tick]);
  function changePeriod(value: Period, drill = false) {
    remember(drill ? [...history, { period, unit }] : []);
    setPeriod(value);
    const days = typeof value === 'number' ? value : 1 + (Date.parse(value.to) - Date.parse(value.from)) / 86400000;
    setUnit(days === 1 ? 'hour' : days > 365 ? 'month' : 'day');
  }
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const query = new URLSearchParams({ ...range, ...filters }).toString();
  const s = { ...scope, query, periodQuery: new URLSearchParams(range).toString() };
  const series = `${query}&unit=${unit}&timezone=${encodeURIComponent(timezone)}`;
  const selectFilter = (key: string, value: string) => setFilters({ ...filters, [key]: value });
  const live = tab === 'live';
  return (
    <>
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
        {selector}
        {s.can('getWebsiteActive') && (
          <Query<{ visitors: number }> s={s} op="getWebsiteActive" path={`${sitePath(s)}/active`}>
            {(r) => (
              <Button type="text" onClick={() => setTab('live')}>
                <Tag color="success" style={{ margin: 0 }}>
                  {zh ? '近 5 分钟在线' : 'Active in last 5 min'} · {r.visitors}
                </Tag>
              </Button>
            )}
          </Query>
        )}
      </div>
      <Tabs
        activeKey={tab}
        onChange={setTab}
        items={Object.entries({
          overview: zh ? '数据概览' : 'Overview',
          live: zh ? '实时监控' : 'Realtime',
          sessions: zh ? '访客会话' : 'Sessions',
          events: zh ? '事件分析' : 'Events',
        }).map(([key, label]) => ({ key, label }))}
      />
      <div style={{ display: 'flex', justifyContent: 'space-between', flexWrap: 'wrap', gap: 10 }}>
        {!live && (
          <FilterButton
            zh={zh}
            apply={selectFilter}
            options={Object.keys(dimensions)
              .filter(filterable)
              .map((value) => ({ value, label: dimension(value, zh) }))}
          />
        )}
        <Space wrap>
          {!live && (
            <>
              <Typography.Text type="secondary">{timezone}</Typography.Text>
              {!!history.length && (
                <Button
                  onClick={() => {
                    const last = history[history.length - 1];
                    setPeriod(last.period);
                    setUnit(last.unit);
                    remember(history.slice(0, -1));
                  }}
                >
                  {zh ? '返回上一时间范围' : 'Back to range'}
                </Button>
              )}
              <PeriodPicker zh={zh} value={period} onChange={changePeriod} />
            </>
          )}
          <Button onClick={() => refresh(tick + 1)}>{zh ? '刷新' : 'Refresh'}</Button>
        </Space>
      </div>
      {!live && Object.keys(filters).length > 0 && (
        <Space wrap>
          {Object.entries(filters).map(([key, value]) => (
            <Tag
              key={key}
              style={{ whiteSpace: 'normal', overflowWrap: 'anywhere' }}
              closable
              onClose={() => {
                const next = { ...filters };
                delete next[key];
                setFilters(next);
              }}
            >
              {dimension(key, zh)}: {value}
            </Tag>
          ))}
          <Button type="link" onClick={() => setFilters({})}>
            {zh ? '清空筛选' : 'Clear filters'}
          </Button>
        </Space>
      )}
      <div key={tick} style={layout}>
        {live && <Realtime s={s} />}
        {tab === 'overview' && (
          <Query<Stats & { comparison: Stats }> s={s} op="getWebsiteStats" path={`${sitePath(s)}/stats?${query}`}>
            {(data) => <Summary zh={zh} data={data} />}
          </Query>
        )}
        {(tab === 'overview' || tab === 'events') && (
          <Card
            size="small"
            title={tab === 'overview' ? (zh ? '流量趋势' : 'Traffic') : zh ? '事件趋势' : 'Event trend'}
            extra={
              <Select
                aria-label={zh ? '时间粒度' : 'Interval'}
                value={unit}
                onChange={setUnit}
                options={['hour', 'day', 'month'].map((value, i) => ({
                  value,
                  label: zh ? ['小时', '天', '月'][i] : value,
                }))}
              />
            }
          >
            {tab === 'overview' ? (
              <Query<{ pageviews: Point[]; sessions: Point[] }>
                s={s}
                op="getWebsitePageviews"
                path={`${sitePath(s)}/pageviews?${series}`}
              >
                {(data) => (
                  <TrafficBars
                    zh={zh}
                    views={data.pageviews}
                    visitors={data.sessions}
                    range={range}
                    unit={unit}
                    drill={(value) => changePeriod(value, true)}
                  />
                )}
              </Query>
            ) : (
              <Query<(Point & { t: string })[]>
                s={s}
                op="getWebsiteEventSeries"
                path={`${sitePath(s)}/events/series?${series}`}
              >
                {(rows) => {
                  const sums = new Map<string, number>();
                  for (const row of rows) sums.set(row.t, (sums.get(row.t) ?? 0) + Number(row.y));
                  return <Trend zh={zh} views={Array.from(sums, ([x, y]) => ({ x, y }))} />;
                }}
              </Query>
            )}
          </Card>
        )}
        {tab === 'overview' && (
          <div style={pairGrid}>
            {[
              ['path', 'entry', 'exit', 'title'],
              ['referrer', 'channel', 'utmSource', 'utmMedium', 'utmCampaign', 'utmContent', 'utmTerm'],
              ['browser', 'os', 'device', 'screen'],
              ['country', 'region', 'city'],
            ].map((types) => (
              <Ranking key={types[0]} types={types} s={s} filter={selectFilter} />
            ))}
          </div>
        )}
        {tab === 'events' && <Ranking types={['event']} s={s} filter={selectFilter} />}
        {(tab === 'events' || tab === 'sessions') && <Details key={tab + query} s={s} sessions={tab === 'sessions'} />}
      </div>
    </>
  );
}
function tiles(items: [string, React.ReactNode, React.ReactNode?][]) {
  return (
    <div style={{ ...layout, gridTemplateColumns: 'repeat(auto-fit,minmax(min(100%, 140px),1fr))', gap: 10 }}>
      {items.map(([label, value, change]) => (
        <Card key={label} size="small">
          <Typography.Text type="secondary">{label}</Typography.Text>
          <Typography.Title level={3} style={{ margin: '6px 0' }}>
            {value}
          </Typography.Title>
          {change}
        </Card>
      ))}
    </div>
  );
}
function Summary({ zh, data }: { zh: boolean; data: Stats & { comparison: Stats } }) {
  const values = (x: Stats) =>
    [
      x.visitors,
      x.visits,
      x.pageviews,
      x.visits ? (100 * Math.min(x.visits, x.bounces)) / x.visits : 0,
      x.visits ? x.totaltime / x.visits : 0,
    ].map(Math.round);
  const previous = values(data.comparison);
  const names = zh
    ? ['访客', '访问次数', '浏览量', '跳出率', '平均停留']
    : ['Visitors', 'Visits', 'Views', 'Bounce rate', 'Visit duration'];
  return tiles(
    values(data).map((n, i) => {
      const diff = n - previous[i];
      const delta = `${diff > 0 ? '+' : ''}${diff}${i === 3 ? (zh ? ' 个百分点' : ' pp') : i === 4 ? 's' : ''}`;
      return [
        names[i],
        i === 3 ? `${n}%` : i === 4 ? `${Math.floor(n / 60)}m ${n % 60}s` : n.toLocaleString(),
        <Typography.Text type={!diff ? 'secondary' : diff > 0 !== (i === 3) ? 'success' : 'danger'}>
          {zh ? '较上期 ' : 'vs prior '}
          {delta}
        </Typography.Text>,
      ];
    }),
  );
}
function Trend({ zh, views, visitors }: { zh: boolean; views: Point[]; visitors?: Point[] }) {
  const { token } = theme.useToken();
  const [secondary, setSecondary] = useState(false);
  const [hover, setHover] = useState<number>();
  const points = [...(secondary && visitors ? visitors : views)].sort((a, b) => a.x.localeCompare(b.x));
  const max = points.reduce((m, p) => Math.max(m, p.y), 1);
  const times = points.map((p) => Date.parse(p.x));
  const span = times[times.length - 1] - times[0];
  const x = (i: number) => (span > 0 ? (1000 * (times[i] - times[0])) / span : 500);
  const timestamp = (i: number) => points[i].x.slice(0, 16).replace('T', ' ');

  const y = (v: number) => 175 - (160 * v) / max;
  const active = Math.min(hover ?? points.length - 1, points.length - 1);
  return (
    <div style={{ ...layout, gap: 6 }}>
      {visitors && (
        <Space>
          <Button size="small" type={!secondary ? 'primary' : 'text'} onClick={() => setSecondary(false)}>
            {zh ? '浏览量' : 'Views'}
          </Button>
          <Button size="small" type={secondary ? 'primary' : 'text'} onClick={() => setSecondary(true)}>
            {zh ? '访客' : 'Visitors'}
          </Button>
        </Space>
      )}
      {!points.length ? (
        <Empty />
      ) : (
        <>
          <Typography.Text>
            {timestamp(active)} · <b>{points[active].y.toLocaleString()}</b>
          </Typography.Text>
          <div style={{ display: 'flex', gap: 12 }}>
            <div
              style={{
                display: 'flex',
                flexDirection: 'column',
                justifyContent: 'space-between',
                paddingBlock: 6,
                color: token.colorTextSecondary,
              }}
            >
              <span>{max}</span>
              <span>0</span>
            </div>
            <svg
              role="img"
              aria-label={zh ? '趋势图' : 'Trend'}
              style={{ width: '100%', minWidth: 0, height: 190, overflow: 'visible' }}
              viewBox="0 0 1000 190"
              preserveAspectRatio="none"
              onMouseLeave={() => setHover(undefined)}
              onMouseMove={(event) => {
                const rect = event.currentTarget.getBoundingClientRect();
                const target = ((event.clientX - rect.left) / rect.width) * 1000;
                setHover(
                  points.reduce((best, _, i) => (Math.abs(x(i) - target) < Math.abs(x(best) - target) ? i : best), 0),
                );
              }}
            >
              {[15, 55, 95, 135, 175].map((v) => (
                <line key={v} x1="0" x2="1000" y1={v} y2={v} stroke={token.colorBorderSecondary} />
              ))}
              <polyline
                fill="none"
                stroke={token.colorPrimary}
                strokeWidth={2.5}
                vectorEffect="non-scaling-stroke"
                points={points.map((p, i) => `${x(i)},${y(p.y)}`).join(' ')}
              />
              <line x1={x(active)} x2={x(active)} y1="15" y2="175" stroke={token.colorPrimary} strokeDasharray="4" />
              <circle cx={x(active)} cy={y(points[active].y)} r="5" fill={token.colorPrimary} />
            </svg>
          </div>
          <Space wrap style={{ justifyContent: 'space-between', fontSize: 12 }}>
            <span>{timestamp(0)}</span>
            {points.length > 1 && <span>{timestamp(points.length - 1)}</span>}
          </Space>
        </>
      )}
    </div>
  );
}
function Bars({ rows, filter, zh }: { rows: Point[]; filter?: (value: string) => void; zh: boolean }) {
  const { token } = theme.useToken();
  const max = rows.reduce((m, r) => Math.max(m, r.y), 1);
  return rows.length ? (
    <div style={{ ...layout, gap: 6, maxHeight: 420, overflow: 'auto' }}>
      {rows.map(({ x, y }, i) => {
        const label = x || (zh ? '未指定' : 'Unspecified');
        const content = (
          <>
            <span style={{ overflow: 'hidden', whiteSpace: 'nowrap', textOverflow: 'ellipsis' }}>{label}</span>
            <b>{y.toLocaleString()}</b>
          </>
        );
        const style: React.CSSProperties = {
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          gap: 8,
          padding: '7px 9px',
          borderRadius: token.borderRadius,
          border: 0,
          font: 'inherit',
          color: token.colorText,
          background: `linear-gradient(to right, ${token.colorPrimaryBg} ${(100 * y) / max}%, transparent ${(100 * y) / max}%)`,
        };
        return filter && x ? (
          <button key={i} title={x} style={{ ...style, cursor: 'pointer' }} onClick={() => filter(x)}>
            {content}
          </button>
        ) : (
          <div key={i} title={label} style={style}>
            {content}
          </div>
        );
      })}
    </div>
  ) : (
    <Empty />
  );
}
function Ranking({ s, types, filter }: { s: Scope; types: string[]; filter: (key: string, value: string) => void }) {
  const [type, select] = useState(types[0]);
  const [expanded, expand] = useState(false);
  const [search, find] = useState('');
  const [offset, move] = useState(0);
  const { zh } = s;
  const title = dimension(type, zh);
  const path = `${sitePath(s)}/metrics?${s.query}&type=${type}`;
  const bars = (rows: Point[]) => (
    <Bars
      zh={zh}
      rows={rows}
      filter={
        filterable(type)
          ? (value) => {
              expand(false);
              filter(type, value);
            }
          : undefined
      }
    />
  );
  const paged = type !== 'channel';
  return (
    <Card
      style={{ minWidth: 0 }}
      size="small"
      title={dimension(types[0], zh)}
      extra={
        s.can('getWebsiteMetrics') && (
          <Button
            type="link"
            onClick={() => {
              find('');
              move(0);
              expand(true);
            }}
          >
            {zh ? '查看更多' : 'View more'}
          </Button>
        )
      }
    >
      {types.length > 1 && (
        <Tabs
          size="small"
          activeKey={type}
          onChange={select}
          items={types.map((key) => ({ key, label: dimension(key, zh) }))}
        />
      )}
      <Query<Point[]> s={s} op="getWebsiteMetrics" path={`${path}&limit=10`}>
        {(rows) => bars(rows.slice(0, 10))}
      </Query>
      {expanded && (
        <Modal open title={title} width={820} footer={null} onCancel={() => expand(false)}>
          {paged && (
            <Input.Search
              placeholder={zh ? '搜索' : 'Search'}
              allowClear
              onSearch={(v) => {
                find(v.trim());
                move(0);
              }}
              style={{ marginBottom: 16 }}
            />
          )}
          <Query<Point[]>
            s={s}
            op="getWebsiteMetrics"
            path={paged ? `${path}&limit=21&offset=${offset}&search=${encodeURIComponent(search)}` : path}
          >
            {(rows) => (
              <>
                {bars(paged ? rows.slice(0, 20) : rows)}
                {paged && (
                  <Space style={{ marginTop: 12 }}>
                    <Button disabled={!offset} onClick={() => move(offset - 20)}>
                      {zh ? '上一页' : 'Previous'}
                    </Button>
                    {offset / 20 + 1}
                    <Button disabled={rows.length <= 20} onClick={() => move(offset + 20)}>
                      {zh ? '下一页' : 'Next'}
                    </Button>
                  </Space>
                )}
              </>
            )}
          </Query>
        </Modal>
      )}
    </Card>
  );
}
function LogRows({ rows }: { rows: Activity[] }) {
  return rows.length ? (
    <div style={{ maxHeight: 440, overflow: 'auto' }}>
      {rows.map((r, i) => (
        <div key={i} style={{ paddingBlock: 9, overflowWrap: 'anywhere' }}>
          <Typography.Text type="secondary">
            {new Date(r.createdAt).toLocaleString()} ·{' '}
            {[r.country, r.browser, r.referrerDomain].filter(Boolean).join(' · ')}
          </Typography.Text>
          <div>
            {r.eventName && <Tag>{r.eventName}</Tag>}
            {r.urlPath}
          </div>
        </div>
      ))}
    </div>
  ) : (
    <Empty />
  );
}
function Details({ s, sessions }: { s: Scope; sessions: boolean }) {
  const [page, setPage] = useState(1);
  const [selected, select] = useState('');
  const { zh } = s;
  const path = `${sitePath(s)}/${sessions ? 'sessions' : 'events'}?${s.query}&page=${page}&pageSize=20${sessions ? '' : '&eventType=2'}`;
  const pager = (count: number, size: number) => (
    <Pagination
      simple
      hideOnSinglePage
      current={page}
      total={count}
      pageSize={size}
      onChange={(v) => {
        select('');
        setPage(v);
      }}
    />
  );
  return (
    <Card size="small" title={sessions ? (zh ? '访客会话' : 'Visitor sessions') : zh ? '事件明细' : 'Event details'}>
      {sessions ? (
        <Query<Paged<Visit>> s={s} op="getWebsiteSessions" path={path}>
          {(list) => (
            <>
              {!list.data.length && <Empty />}
              {list.data.map((row) => (
                <div key={row.id} style={{ paddingBlock: 8 }}>
                  <Space wrap>
                    <Typography.Text>{new Date(row.lastAt).toLocaleString()}</Typography.Text>
                    <span>{[row.country, row.city, row.browser, row.os].filter(Boolean).join(' · ')}</span>
                    <Tag>
                      {row.views} {zh ? '浏览量' : 'views'} · {row.visits} {zh ? '访问' : 'visits'}
                    </Tag>
                    {s.can('getWebsiteSessionActivity') && (
                      <Button type="link" onClick={() => select(selected === row.id ? '' : row.id)}>
                        {selected === row.id ? (zh ? '收起' : 'Close') : zh ? '访问路径' : 'Journey'}
                      </Button>
                    )}
                  </Space>
                  {selected === row.id && (
                    <Query<Activity[]>
                      s={s}
                      op="getWebsiteSessionActivity"
                      path={`${sitePath(s)}/sessions/${encodeURIComponent(row.id)}/activity?${s.periodQuery}`}
                    >
                      {(rows) => <LogRows rows={rows} />}
                    </Query>
                  )}
                </div>
              ))}
              {pager(list.count, list.pageSize)}
            </>
          )}
        </Query>
      ) : (
        <Query<Paged<Activity>> s={s} op="getWebsiteEvents" path={path}>
          {(list) => (
            <>
              <LogRows rows={list.data} />
              {pager(list.count, list.pageSize)}
            </>
          )}
        </Query>
      )}
    </Card>
  );
}
function Realtime({ s }: { s: Scope }) {
  const { zh } = s;
  return (
    <>
      <Space wrap>
        <Tag color="processing">{zh ? '每 10 秒刷新 · 近 30 分钟' : 'Every 10 s · last 30 min'}</Tag>
      </Space>
      <Query<Live> s={s} op="getRealtime" path={`${s.base}/realtime/${encodeURIComponent(s.websiteId)}`}>
        {(r) => (
          <>
            {tiles([
              [zh ? '访客' : 'Visitors', r.totals.visitors],
              [zh ? '浏览量' : 'Views', r.totals.views],
              [zh ? '事件' : 'Events', r.totals.events],
              [zh ? '国家' : 'Countries', r.totals.countries],
            ])}
            <Card size="small">
              <Trend zh={zh} views={r.series.views} visitors={r.series.visitors} />
            </Card>
            <div style={pairGrid}>
              <Card size="small" title={zh ? '活跃页面' : 'Active pages'}>
                <Bars
                  zh={zh}
                  rows={Object.entries(r.urls)
                    .map(([x, y]) => ({ x, y }))
                    .sort((a, b) => b.y - a.y)}
                />
              </Card>
              <Card size="small" title={zh ? '实时访问' : 'Live activity'}>
                <LogRows rows={r.events} />
              </Card>
            </div>
          </>
        )}
      </Query>
    </>
  );
}
