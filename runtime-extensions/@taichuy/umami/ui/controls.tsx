import React, { useState } from 'react';
import { Button, Input, Modal, Select, Space, theme, Typography } from 'antd';

export type Period = number | { from: string; to: string };
export function calendarDay(date: Date) {
  return [
    date.getFullYear(),
    String(date.getMonth() + 1).padStart(2, '0'),
    String(date.getDate()).padStart(2, '0'),
  ].join('-');
}
export function periodBounds(period: Period) {
  const now = new Date();
  const start = typeof period === 'number' ? new Date(now) : new Date(period.from + 'T00:00:00');
  const end = typeof period === 'number' ? now : new Date(period.to + 'T23:59:59.999');
  if (typeof period === 'number') start.setDate(start.getDate() - period + 1);
  start.setHours(0, 0, 0, 0);
  return { startAt: String(+start), endAt: String(Math.min(+end, +now)) };
}
export function PeriodPicker({ zh, value, onChange }: { zh: boolean; value: Period; onChange: (v: Period) => void }) {
  const [open, setOpen] = useState(false);
  const [from, start] = useState('');
  const [to, end] = useState('');
  const today = calendarDay(new Date());
  return (
    <>
      <Select
        aria-label={zh ? '日期范围' : 'Date range'}
        style={{ width: typeof value === 'number' ? 156 : 244 }}
        value={typeof value === 'number' ? String(value) : `${value.from} – ${value.to}`}
        options={[
          ...[1, 7, 30, 90].map((n) => ({
            value: String(n),
            label: n === 1 ? (zh ? '今天' : 'Today') : zh ? `最近 ${n} 天` : `Last ${n} days`,
          })),
          { value: 'custom', label: zh ? '自定义日期' : 'Custom range' },
        ]}
        onSelect={(v) => {
          if (v !== 'custom') return onChange(Number(v));
          const bounds = periodBounds(value);
          start(calendarDay(new Date(+bounds.startAt)));
          end(calendarDay(new Date(+bounds.endAt)));
          setOpen(true);
        }}
      />
      <Modal
        open={open}
        title={zh ? '自定义日期' : 'Custom range'}
        onCancel={() => setOpen(false)}
        okText={zh ? '应用' : 'Apply'}
        okButtonProps={{ disabled: !from || !to || from.length !== 10 || to.length !== 10 || from > to || to > today }}
        onOk={() => {
          onChange({ from, to });
          setOpen(false);
        }}
      >
        <label>
          {zh ? '开始日期' : 'Start date'}
          <Input type="date" value={from} max={to || today} onChange={(e) => start(e.target.value)} />
        </label>
        <label>
          {zh ? '结束日期' : 'End date'}
          <Input type="date" value={to} min={from} max={today} onChange={(e) => end(e.target.value)} />
        </label>
      </Modal>
    </>
  );
}
export function FilterButton({
  zh,
  options,
  apply,
}: {
  zh: boolean;
  options: { value: string; label: string }[];
  apply: (key: string, value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [key, select] = useState('path');
  const [text, edit] = useState('');
  const title = zh ? '添加筛选' : 'Add filter';
  function submit() {
    if (text.trim()) {
      apply(key, text.trim());
      setOpen(false);
    }
  }
  return (
    <>
      <Button
        onClick={() => {
          edit('');
          setOpen(true);
        }}
      >
        {title}
      </Button>
      <Modal
        title={title}
        open={open}
        okText={zh ? '应用' : 'Apply'}
        okButtonProps={{ disabled: !text.trim() }}
        onOk={submit}
        onCancel={() => setOpen(false)}
      >
        <Space direction="vertical" style={{ width: '100%' }}>
          <Select
            aria-label={zh ? '维度' : 'Dimension'}
            style={{ width: '100%' }}
            options={options}
            value={key}
            onChange={select}
          />
          <Input
            aria-label={zh ? '筛选值' : 'Filter value'}
            placeholder={zh ? '输入匹配值' : 'Enter a value'}
            value={text}
            onChange={(e) => edit(e.target.value)}
            onPressEnter={submit}
          />
        </Space>
      </Modal>
    </>
  );
}

type Sample = { x: string; y: number };
export function TrafficBars({
  zh,
  views,
  visitors,
  unit,
  range,
  drill,
}: {
  zh: boolean;
  views: Sample[];
  visitors: Sample[];
  unit: string;
  range: { startAt: string; endAt: string };
  drill: (p: Period) => void;
}) {
  const { token } = theme.useToken();
  const [hidden, hide] = useState(-1);
  const [hover, focus] = useState<number>();
  const labels = zh ? ['浏览量', '访客'] : ['Views', 'Visitors'];
  const colors = [token.blue, token.colorPrimary];
  const floor = (d: Date) => {
    d.setMinutes(0, 0, 0);
    if (unit !== 'hour') d.setHours(0);
    if (unit === 'month') d.setDate(1);
    return d;
  };
  const key = (d: Date) => `${calendarDay(d)}${unit === 'hour' ? ` ${String(d.getHours()).padStart(2, '0')}:00` : ''}`;
  // Umami returns bucket labels in the requested timezone, even when suffixed with Z.
  const series = [views, visitors].map(
    (rows) =>
      new Map(
        rows.map((p) => [
          key(
            floor(
              new Date(
                p.x
                  .replace(' ', 'T')
                  .replace(/Z$/, '')
                  .replace(/^(\d{4}-\d\d-\d\d)$/, '$1T00:00:00'),
              ),
            ),
          ),
          p.y,
        ]),
      ),
  );
  const buckets: { label: string; from: string; to: string; values: number[] }[] = [];
  for (const d = floor(new Date(+range.startAt)); +d <= +range.endAt; ) {
    const label = key(d);
    const from = calendarDay(d);
    if (unit === 'month') d.setMonth(d.getMonth() + 1);
    else if (unit === 'day') d.setDate(d.getDate() + 1);
    else d.setHours(d.getHours() + 1);
    buckets.push({ label, from, to: calendarDay(new Date(+d - 1)), values: series.map((m) => m.get(label) ?? 0) });
  }
  const peak = buckets.reduce((max, b) => Math.max(max, ...b.values.map((v, i) => (hidden === i ? 0 : v))), 1);
  const top = Math.ceil(peak / 4) * 4;
  const active = buckets[hover ?? -1] ?? buckets.at(-1);
  return (
    <div style={{ display: 'grid', gap: 12, minWidth: 0 }}>
      <Space wrap>
        {labels.map((label, i) => (
          <Button
            key={label}
            type="text"
            aria-pressed={hidden !== i}
            onClick={() => hide(hidden === i ? -1 : i)}
            style={{ opacity: hidden === i ? 0.45 : 1 }}
          >
            <span style={{ background: colors[i], width: 10, height: 10, borderRadius: 3 }} />
            {label} <b>{active?.values[i].toLocaleString()}</b>
          </Button>
        ))}
        <Typography.Text type="secondary">{active?.label}</Typography.Text>
      </Space>
      <div style={{ display: 'flex', gap: 12 }}>
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            justifyContent: 'space-between',
            color: token.colorTextSecondary,
            fontSize: 12,
          }}
        >
          {[4, 3, 2, 1, 0].map((n) => (
            <span key={n}>{(top * n) / 4}</span>
          ))}
        </div>
        <div style={{ flex: 1, minWidth: 0, overflowX: 'auto' }}>
          <div style={{ minWidth: buckets.length * 5 }}>
            <div
              role="group"
              aria-label={zh ? '流量明细' : 'Traffic buckets'}
              style={{ display: 'flex', height: 250, position: 'relative', marginBlock: 8 }}
              onMouseLeave={() => focus(undefined)}
            >
              <svg
                role="img"
                aria-label={zh ? '趋势图' : 'Trend'}
                style={{ position: 'absolute', inset: 0, width: '100%', height: '100%', pointerEvents: 'none' }}
              >
                {[0, 25, 50, 75, 100].map((n) => (
                  <line key={n} x1="0" x2="100%" y1={`${n}%`} y2={`${n}%`} stroke={token.colorBorderSecondary} />
                ))}
              </svg>
              {buckets.map((b, i) => (
                <button
                  key={b.label}
                  data-bucket={b.label}
                  aria-label={`${b.label} · ${labels[0]} ${b.values[0]} · ${labels[1]} ${b.values[1]}`}
                  aria-disabled={unit === 'hour'}
                  onFocus={() => focus(i)}
                  onMouseEnter={() => focus(i)}
                  onClick={() => {
                    focus(i);
                    if (unit !== 'hour') drill({ from: b.from, to: b.to });
                  }}
                  style={{
                    background: hover === i ? token.colorFillTertiary : 'transparent',
                    padding: 0,
                    border: 0,
                    flex: 1,
                    minWidth: 0,
                    display: 'flex',
                    justifyContent: 'center',
                    alignItems: 'end',
                    cursor: unit === 'hour' ? 'default' : 'pointer',
                    position: 'relative',
                  }}
                >
                  {b.values.map(
                    (v, j) =>
                      hidden !== j && (
                        <span
                          key={j}
                          style={{
                            height: `${(100 * v) / top}%`,
                            width: '39%',
                            maxWidth: 44,
                            background: colors[j],
                            borderRadius: '3px 3px 0 0',
                          }}
                        />
                      ),
                  )}
                </button>
              ))}
            </div>
            <div
              style={{
                display: 'flex',
                justifyContent: 'space-between',
                fontSize: 12,
                color: token.colorTextSecondary,
              }}
            >
              {[...new Set([0, Math.floor(buckets.length / 2), buckets.length - 1])].map((i) => (
                <span key={i}>
                  {buckets[i]?.label.slice(
                    unit === 'hour' ? 11 : unit === 'month' ? 0 : 5,
                    unit === 'month' ? 7 : undefined,
                  )}
                </span>
              ))}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
