import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

// The settings host loads one TSX entry; exercise its DTO helpers without a browser.
const source = readFileSync(new URL('../page.tsx', import.meta.url), 'utf8');
const copy = source.slice(source.indexOf('const COPY ='), source.indexOf('const SAMPLE_PREVIEW_TEXT'));
const helpers = source.slice(source.indexOf('function agentLogSubjects('), source.indexOf('export default function'));
const { COPY, agentLogSubjects, subjectRowsFor, subjectPayload } = Function(stripTypeScriptTypes(copy + helpers) +
  '\nreturn { COPY, agentLogSubjects, subjectRowsFor, subjectPayload };')();
const global = { subject_id: 'all', name: 'backend default', binding: null };
const saved = { ...global, binding: { enabled: false, restore_output: true } };

test('saved global wins over candidates and is localized without changing its identity', () => {
  const logs = agentLogSubjects([global], [saved]);
  for (const [locale, name] of [['zh', '全部来源'], ['en', 'All sources']]) {
    const rows = subjectRowsFor('agent_logs', [], [], logs, COPY[locale]);
    assert.deepEqual(rows.map(r => [r.subject_kind, r.subject_id, r.name, r.binding]),
      [['agent_logs', 'all', name, saved.binding]]);
  }
});

test('switch, create and batch edits keep logs one-way without changing other defaults', () => {
  const row = { ...global, subject_kind: 'agent_logs' };
  assert.deepEqual(subjectPayload(row, { enabled: true }), {
    subject_name: global.name, enabled: true, create_only: true, restore_output: false, rule_mode: 'all_enabled', rule_ids: [],
  });
  const patch = { enabled: false, restore_output: true, rule_mode: 'selected_rules', rule_ids: ['email'] };
  assert.deepEqual(subjectPayload({ ...row, ...saved }, patch), { subject_name: saved.name, ...patch, restore_output: false });
  assert.equal(subjectPayload({ ...row, ...saved }, { enabled: true }).restore_output, false);
  assert.equal(subjectPayload({ ...row, subject_kind: 'agent_flow' }, { enabled: true }).restore_output, true);
});

test('official settings expose only the global subject', () => {
  assert.deepEqual(agentLogSubjects([global, { ...global, subject_id: 'source' }], []), [global]);
});
