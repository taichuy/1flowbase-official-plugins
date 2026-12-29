import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { syncProviderManifestVersions } from '../sync-provider-manifest-versions.mjs';

const asset = '_assets/mcp/manifest.json';
const digest = file => `sha256:${createHash('sha256').update(fs.readFileSync(file)).digest('hex')}`;

test('published MCP bundles match their plugin version and referenced digest', () => {
  const root = path.resolve(import.meta.dirname, '../../runtime-extensions');
  for (const org of fs.readdirSync(root).filter(name => name.startsWith('@'))) {
    for (const code of fs.readdirSync(path.join(root, org))) {
      const dir = path.join(root, org, code);
      const file = path.join(dir, asset);
      const manifest = path.join(dir, 'manifest.yaml');
      if (!fs.existsSync(manifest)) continue;
      const yaml = fs.readFileSync(manifest, 'utf8');
      if (!fs.existsSync(file) && !yaml.includes(asset)) continue;
      const bundle = JSON.parse(fs.readFileSync(file, 'utf8'));
      assert.equal(bundle.bundle_version, yaml.match(/^version: (\S+)$/m)?.[1], dir);
      if (yaml.includes(asset)) {
        const hash = yaml.split(asset)[1].match(/^["']?\s*,?\s*"?sha256"?:\s*"?(sha256:[a-f0-9]{64})/)?.[1];
        assert.equal(hash, digest(file), dir);
      }
    }
  }
});

for (const format of ['block', 'inline', 'example']) {
  test(`MCP sync across publishers: ${format}, stable bytes, unrelated hashes preserved`, t => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'bundle-sync-'));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const dir = path.join(root, 'runtime-extensions/@other/sample');
    const file = path.join(dir, asset);
    const manifest = path.join(dir, 'manifest.yaml');
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, '{"bundle_version":"1.0.0","description":"1.0.0"}\n');
    const stale = `sha256:${'a'.repeat(64)}`;
    const reference = format === 'example' ? '' : format === 'block'
      ? `template:\n  path: ${asset}\n  sha256: ${stale}`
      : `template: {"path":"${asset}","sha256":"${stale}"}`;
    fs.writeFileSync(manifest, `manifest_version: 2\nversion: 1.0.1\nother: ${stale}\n${reference}\n`);
    assert.deepEqual(syncProviderManifestVersions(root).changedFiles, [manifest]);
    assert.equal(fs.readFileSync(file, 'utf8'), '{"bundle_version":"1.0.1","description":"1.0.0"}\n');
    const yaml = fs.readFileSync(manifest, 'utf8');
    assert.ok(yaml.includes(`other: ${stale}`));
    assert.equal(yaml.includes(digest(file)), format !== 'example');
    assert.deepEqual(syncProviderManifestVersions(root).changedFiles, []);
  });
}
