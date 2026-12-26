import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { splitPackage, readPackage, buildArchive, digest } from '../archive.mjs';
export function fixture(version = 2) {
  return { schema_version: '1flowbase.portable-template/v1', release: { template_id: '@test/demo', release_version: version, name: 'Demo', description: '中文', exported_from_system_version: '0.4.1', exported_at: '2026-10-03T00:00:00Z' }, pages: [{ id: 'page', tabs: [{ id: 'tab', document_payload: { title: 'Unicode 中文' }, blocks: [] }] }], applications: [{ id: 'app', flow_document: { nodes: [] }, published: { flow_document: { nodes: [1] } } }], data_models: [{ id: 'model', fields: [] }], plugins: [{ plugin_id: 'test@1.0.0' }], mcp_bundle: { manifest: { name: 'MCP' }, tools: [{ tool_id: 'strange/id..', config: { value: 1 } }], instances: [{ instance_id: 'test', bindings: [] }], connections: [{ connection_id: 'connection' }] } };
}
async function temporary(t) { const root = await fs.mkdtemp(path.join(os.tmpdir(), 'application-archive-')); t.after(() => fs.rm(root, { recursive: true, force: true })); return root; }
function zipContents(a) {
  let offset = 0; const contents = new Map();
  while (a.readUInt32LE(offset) === 0x04034b50) {
    assert.equal(a.readUInt16LE(offset + 8), 0); assert.equal(a.readUInt16LE(offset + 10), 0); assert.equal(a.readUInt16LE(offset + 12), 33);
    const size = a.readUInt32LE(offset + 18), n = a.readUInt16LE(offset + 26), extra = a.readUInt16LE(offset + 28);
    const name = a.subarray(offset + 30, offset + 30 + n).toString(); const start = offset + 30 + n + extra;
    contents.set(name, a.subarray(start, start + size)); offset = start + size;
  }
  return contents;
}
test('split source preserves entire package and deterministic ZIP, excludes local metadata', async t => {
  const root = await temporary(t), p = fixture(); const manifest = await splitPackage(p, root);
  assert.deepEqual(await readPackage(root), p);
  assert.deepEqual(manifest.files.map(x => x.path), [...manifest.files.map(x => x.path)].sort());
  await fs.writeFile(path.join(root, 'export.config.json'), '{"local":true}');
  const a = await buildArchive(root); await fs.writeFile(path.join(root, 'README.md'), 'changed'); const b = await buildArchive(root);
  assert.deepEqual(a, b);
  const contents = zipContents(a), names = [...contents.keys()];
  assert.deepEqual(names, ['manifest.json', ...manifest.files.map(x => x.path)].sort());
  assert.deepEqual(JSON.parse(contents.get('manifest.json')), manifest);
  for (const file of manifest.files) assert.equal(digest(contents.get(file.path)), file.sha256);
});
test('tampered file, traversal, unused reference, cycles and symlinks are rejected', async t => {
  const root = await temporary(t); const p = fixture();
  let manifest = await splitPackage(p, root);
  await fs.appendFile(path.join(root, manifest.files[0].path), ' ');
  await assert.rejects(readPackage(root), /hash mismatch/);
  manifest = await splitPackage(p, root); manifest.files[0].path = '../outside.json';
  await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest)); await assert.rejects(readPackage(root), /unsafe/);
  manifest = await splitPackage(p, root); manifest.package.plugins = [];
  await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest)); await assert.rejects(readPackage(root), /unreferenced/);
  manifest = await splitPackage(p, root); const entry = manifest.files.find(x => x.path === 'plugins/dependencies.json');
  const cycle = Buffer.from(JSON.stringify({ $file: entry.path })); entry.sha256 = digest(cycle);
  await fs.writeFile(path.join(root, entry.path), cycle); await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest));
  await assert.rejects(readPackage(root), /cycle/);
  manifest = await splitPackage(p, root); const file = manifest.files[0].path;
  await fs.rename(path.join(root, file), path.join(root, 'outside.json')); await fs.symlink(path.join(root, 'outside.json'), path.join(root, file));
  await assert.rejects(readPackage(root), /symlink/);
});
test('duplicate, undeclared and manifest self references are rejected', async t => {
  const root = await temporary(t);
  let manifest = await splitPackage(fixture(), root); manifest.files.push(manifest.files[0]);
  await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest)); await assert.rejects(readPackage(root), /duplicate/);
  manifest = await splitPackage(fixture(), root); manifest.package.plugins = { $file: 'missing.json' };
  await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest)); await assert.rejects(readPackage(root), /undeclared/);
  manifest.package.plugins = { $file: 'manifest.json' };
  await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest)); await assert.rejects(readPackage(root), /undeclared/);
});


test('selected translation entries round-trip as checksummed files without altering legacy archives', async t => {
  const root = await temporary(t);
  const legacy = fixture();
  await splitPackage(legacy, root);
  const legacyBytes = await buildArchive(root);
  const pkg = { ...legacy, schema_version: '1flowbase.portable-template/v2', i18n_entries: [
    { key: 'Reports / ../ 😀', locale: 'zh_Hans', translation: '报表' },
    { key: 'Reports / ../ 😀', locale: 'en_US', translation: 'Reports' },
    { key: 'Empty value', locale: 'zh_Hans', translation: '' },
  ] };
  const manifest = await splitPackage(pkg, root);
  assert.deepEqual(await readPackage(root), pkg);
  const entries = manifest.files.filter(x => x.path.startsWith('i18n/'));
  assert.equal(entries.length, 3);
  assert(entries.every(x => /^i18n\/[a-z_]+\/[a-f0-9]{2}\/[a-f0-9]{64}\.json$/i.test(x.path)));
  await fs.appendFile(path.join(root, entries[0].path), ' ');
  await assert.rejects(readPackage(root), /hash mismatch/);
  await splitPackage(legacy, root);
  assert.deepEqual(await buildArchive(root), legacyBytes);
  assert.equal('i18n_entries' in await readPackage(root), false);
  await assert.rejects(splitPackage({ ...legacy, i18n_entries: [pkg.i18n_entries[0], pkg.i18n_entries[0]] }, root), /duplicate path/);
  await assert.rejects(splitPackage({ ...legacy, i18n_entries: [{ key: 'A', locale: '../zh', translation: 'B' }] }, root), /invalid template translation/);
});

test('v3 portable themes survive split, ZIP and readback', async t => {
  const root = await temporary(t), extracted = await temporary(t);
  const preset = { id: 'f60612a1-bac8-48f9-a37e-f9a9f167cebe', name: '深海靛蓝', description: '', primary_color: '#4f46e5', accent_color: '#d97706', surface_tint_mode: 'auto', bg_page: null, button_style: 'solid' };
  const pkg = { ...fixture(), schema_version: '1flowbase.portable-template/v3', theme_presets: [preset] };
  const manifest = await splitPackage(pkg, root);
  assert.deepEqual(manifest.package.theme_presets, [{ $file: `themes/${preset.id}.json` }]);
  for (const [name, bytes] of zipContents(await buildArchive(root))) {
    await fs.mkdir(path.dirname(path.join(extracted, name)), { recursive: true });
    await fs.writeFile(path.join(extracted, name), bytes);
  }
  assert.deepEqual(await readPackage(extracted), pkg);
  const v4 = { ...pkg, schema_version: '1flowbase.portable-template/v4', roles: [{ code: 'reader', name: 'Reader', introduction: '', groups: [], own_application_kinds: [] }] };
  await splitPackage(v4, root);
  assert.deepEqual(await readPackage(root), v4);
  for (const version of [1, 2]) {
    const schema_version = `1flowbase.portable-template/v${version}`;
    await assert.rejects(splitPackage({ ...pkg, schema_version }, root), /require portable template v3/);
    manifest.package.schema_version = schema_version;
    await fs.writeFile(path.join(extracted, 'manifest.json'), JSON.stringify(manifest));
    await assert.rejects(readPackage(extracted), /require portable template v3/);
  }
  for (const themes of [null, {}, [null], [{ ...preset, bg_page: '#ffffff' }], [{ ...preset, is_active: true }], [{ ...preset, accent_color: 'blue' }]]) {
    await assert.rejects(splitPackage({ ...pkg, theme_presets: themes }, root), /invalid theme preset/);
  }
  const empty = await splitPackage({ ...fixture(), theme_presets: [] }, root);
  assert(!('theme_presets' in empty.package));
  assert(!empty.files.some(file => file.path.startsWith('themes/')));
});

test('v4 roles stay inline, affect ZIP digest and leave legacy bytes unchanged when empty', async t => {
  const root = await temporary(t);
  await splitPackage(fixture(), root);
  const legacy = await buildArchive(root);
  await splitPackage({ ...fixture(), roles: [] }, root);
  assert.deepEqual(await buildArchive(root), legacy);
  const role = { code: 'reader', name: 'Reader', introduction: '', groups: [], own_application_kinds: ['agent_flow'] };
  const pkg = { ...fixture(), schema_version: '1flowbase.portable-template/v4', roles: [role] };
  const manifest = await splitPackage(pkg, root);
  const bytes = await buildArchive(root);
  assert.deepEqual(JSON.parse(zipContents(bytes).get('manifest.json')).package.roles, [role]);
  assert.deepEqual(await readPackage(root), pkg);
  role.shared_application_kinds = ['agent_flow'];
  await splitPackage(pkg, root);
  assert.deepEqual((await readPackage(root)).roles, [role]);
  for (const invalid of [false, [42], ['agent_flow', 'agent_flow']]) {
    await assert.rejects(splitPackage({ ...pkg, roles: [{ ...role, shared_application_kinds: invalid }] }, root), /invalid role/);
  }
  role.name = 'Updated';
  await splitPackage(pkg, root);
  assert.notEqual(digest(await buildArchive(root)), digest(bytes));
  for (const roles of [null, {}, [null], [{ ...role, groups: {} }], [{ ...role, id: 'local' }], [{ ...role, own_application_kinds: [42] }]]) {
    await assert.rejects(splitPackage({ ...pkg, roles }, root), /invalid role/);
  }
  manifest.package.schema_version = '1flowbase.portable-template/v3';
  await fs.writeFile(path.join(root, 'manifest.json'), JSON.stringify(manifest));
  await assert.rejects(readPackage(root), /roles require portable template v4/);
});
