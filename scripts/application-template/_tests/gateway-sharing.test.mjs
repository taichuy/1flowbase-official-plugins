import test from 'node:test';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { readPackage } from '../archive.mjs';

const directory = fileURLToPath(new URL('../../../applications-demo/@taichuy/gateway-demo/', import.meta.url));

test('Gateway admin shares in one click and only changes the selected Agent Flow', async () => {
  const template = await readPackage(directory);
  const source = template.pages.flatMap(p => p.tabs).flatMap(t => t.blocks)
    .find(b => b.source_code?.includes('function AdminGateway(')).source_code;
  for (const [locale, expected] of [['zh_Hans', '共享'], ['en_US', 'Shared']]) {
    const entries = template.i18n_entries.filter(e => e.locale === locale);
    assert.equal(entries.find(e => e.key === 'Shared')?.translation, expected);
    for (const key of ['Share with everyone', 'Check role permissions',
      'Refresh to check sharing.']) {
      assert.ok(entries.find(e => e.key === key)?.translation);
    }
  }
  assert.ok(source.includes("title: t('Shared')") && source.includes('<Switch') && !source.includes('ShareDialog'));
  assert.ok(!source.includes('application-scope'));
  assert.ok(source.includes('app.shared'));
  const toggle = Function(source.slice(source.indexOf('async function saveSharing('), source.indexOf('function AdminGateway(')) + '\nreturn saveSharing')();
  const calls = [];
  const api = { put: async (path, options) => { calls.push([path, options]); return options.body; } };
  for (const shared of [true, false]) {
    assert.equal(await toggle(api, 'app-id', shared), shared);
    assert.deepEqual(calls.splice(0), [['/api/console/applications/{id}/sharing', {
      path: { id: 'app-id' }, body: { shared }
    }]]);
  }
  await assert.rejects(toggle({ put: async () => ({}) }, 'app-id', true));
});
