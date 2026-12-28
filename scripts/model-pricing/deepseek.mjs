// https://api-docs.deepseek.com/quick_start/pricing/ — peak periods fall on the
// same calendar date in UTC and Beijing. Weekends are always off-peak.
// https://www.gov.cn/zhengce/content/202611/content_7085101.htm (end exclusive)
const holidays = [
  ['2027-01-01', '2027-01-04'], ['2027-02-05', '2027-02-14'],
  ['2027-04-03', '2027-04-06'], ['2027-05-01', '2027-05-06'],
  ['2027-06-09', '2027-06-10'], ['2027-09-15', '2027-09-16'],
  ['2027-10-01', '2027-10-08'],
];

// Only migrate the two immutable v2 sources that already carry legacy peak
// windows. Never infer ownership from a user's time-of-day condition alone.
export const legacyPeakIds = new Set([
  '40a6052e-11da-4993-b080-c8997ab3b57f', '8987964e-b290-4303-adc3-aad44c92aa26',
]);

// Complement the ordered off-peak intervals. Reject unknown schedules rather
// than publishing a partial week or guessing how to bill across midnight.
function peakWindows(windows) {
  if (!Array.isArray(windows) || windows.length !== 2) return null;
  const weekdays = windows.find(w => JSON.stringify(w?.weekdays) === '[1,2,3,4,5]');
  const weekend = windows.find(w => JSON.stringify(w?.weekdays) === '[6,7]');
  if (weekend?.hours_utc !== '00:00-00:00' || !Array.isArray(weekdays?.hours_utc)) return null;
  const peaks = [];
  let cursor = '00:00';
  for (const range of weekdays.hours_utc) {
    if (typeof range !== 'string' || !/^(?:[01]\d|2[0-3]):[0-5]\d-(?:[01]\d|2[0-3]):[0-5]\d$/.test(range)) return null;
    const [start, end] = range.split('-');
    if (start < cursor || (end !== '00:00' && end <= start)) return null;
    if (start > cursor) peaks.push({ timezone: 'UTC', weekday_mask: 31, local_time_start: `${cursor}:00`, local_time_end: `${start}:00` });
    cursor = end === '00:00' ? '24:00' : end;
  }
  return cursor === '24:00' && peaks.length ? peaks : null;
}

export function deepseekRules(fallback, resolved, decimalPrice, fields, url) {
  const off = fallback?.off_peak_pricing;
  const windows = peakWindows(off?.windows);
  if (!windows) return null;
  const peak = {}, base = {};
  for (const meter of ['input', 'output', 'cache_hit']) {
    const key = `${meter}_token_unit_price`;
    const field = fields[meter][1];
    base[key] = decimalPrice(off[field], 6);
    peak[key] = decimalPrice(fallback[field], 6);
    if (base[key] === null || peak[key] === null) return null;
    resolved.rates[key] = base[key];
    resolved.origins[meter] = { source: 'litellm', provider: 'deepseek', model: resolved.origins[meter].model,
      field: `off_peak_pricing.${field}`, url };
  }
  return [
    ...windows.map(when => ({ when, overrides: peak })),
    ...holidays.map(([start, end]) => ({ when: { effective_from: `${start}T00:00:00Z`, effective_to: `${end}T00:00:00Z` }, overrides: base })),
  ];
}
