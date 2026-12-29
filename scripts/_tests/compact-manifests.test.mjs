import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { hasManagedServiceOperations } from '../detect-version-releases.mjs';

for (const [plugin, count] of [['umami',208], ['google-search-console',22], ['horizon',15]]) {
  test(`${plugin}: every operation has an explicit least-privilege profile`, () => {
    const raw = fs.readFileSync(new URL(`../../runtime-extensions/@taichuy/${plugin}/manifest.yaml`, import.meta.url), 'utf8');
    if (plugin === 'umami') assert.ok(Buffer.byteLength(raw) <= 250000);
    assert.ok(raw.split("\n").every(line => Buffer.byteLength(line) < 111000));
    assert.ok(hasManagedServiceOperations(raw));
    assert.match(raw, /^icon: _assets\/icon.svg$/m);
    const version = fs.readFileSync(new URL(`../../runtime-extensions/@taichuy/${plugin}/Cargo.toml`, import.meta.url), "utf8").match(/^version = "(.+)"/m)[1];
    assert.equal(raw.match(/^version: (.*)/m)[1], version);
    assert.equal(JSON.parse(raw.match(/^managed: (.*)/m)[1]).module.module_version, version);
    const profiles = JSON.parse(raw.match(/^permission_profiles: (.*)/m)[1]);
    const ops = [...raw.matchAll(/^    - (.*)/gm)].map(m => JSON.parse(m[1]));
    assert.equal(ops.length, count);
    assert.equal(new Set(ops.map(op => op.interface_id)).size, count);
    for (const { handler, permission_profile, interface_id } of ops) {
      const expected = ['service.execute'];
      if (plugin === 'horizon') {
        // Channel settings are stored in Host credentials; even list_channels reads them.
        expected.push('credential.manage');
        if (!['settings', 'save', 'list_channels'].includes(handler)) expected.push('network.http.request');
      } else if (['hosts.list', 'accounts.list', 'accounts.get', 'sites.list', 'oauth_config.get'].includes(handler)) {
        expected.push('plugin_data.owned.read');
      } else if (plugin === 'umami') {
        const changesHosts = ['hosts.create', 'hosts.update', 'hosts.delete'].includes(handler);
        expected.push(changesHosts ? 'plugin_data.owned.write' : 'plugin_data.owned.read', 'credential.manage');
        if (handler !== 'hosts.delete') expected.push('network.http.request');
        if (handler !== 'hosts.test_draft') expected.push('ephemeral.manage');
      } else {
        // Remote GSC calls refresh credentials through a gate and update account status.
        expected.push(handler === 'oauth.start' ? 'plugin_data.owned.read' : 'plugin_data.owned.write');
        if (handler !== 'accounts.update') expected.push('credential.manage');
        if (handler !== 'oauth_config.save') expected.push('ephemeral.manage');
        if (!['oauth_config.save', 'oauth.start', 'accounts.update', 'accounts.delete'].includes(handler)) {
          expected.push('network.http.request');
          if (handler !== 'oauth.complete') expected.push('execution.gate');
        }
      }
      assert.deepEqual([...profiles[permission_profile]].sort(), expected.sort(), interface_id);
    }
  });
}

test('release detection requires an executable compact operation, not just a profile', () => {
  const raw = fs.readFileSync(new URL('../../runtime-extensions/@taichuy/horizon/manifest.yaml', import.meta.url), 'utf8');
  assert.equal(hasManagedServiceOperations(raw.replaceAll('"permission_profile":', '"unknown":')), false);
  assert.equal(hasManagedServiceOperations(raw.replaceAll('"service.execute"', '"credential.manage"')), false);
});

test('registry displays only referenced grants plus explicit contributions', async () => {
  const { contributionPermissions } = await import('../build-registry-entry.mjs');
  const raw = fs.readFileSync(new URL('../../runtime-extensions/@taichuy/umami/manifest.yaml', import.meta.url), 'utf8');
  const extra = raw.replace('permission_profiles: {', 'permission_profiles: {"unused":["service.execute","execution.gate"],');
  assert.deepEqual(contributionPermissions(extra).sort(), ['credential.manage', 'ephemeral.manage',
    'network.http.request', 'plugin_data.owned.read', 'plugin_data.owned.write', 'service.execute']);
});
