import fs from 'node:fs';
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { buildRegistryEntry, contributionPermissions } from '../build-registry-entry.mjs';

const repoRoot = path.resolve(import.meta.dirname, '..', '..');

test('published browser manifest builds a managed-service catalog entry without model metadata', () => {
  const entry = buildRegistryEntry({
    pluginDir: path.join(repoRoot, 'runtime-extensions/@taichuy/browser-obscura'),
    providerCode: 'browser-obscura', version: '0.1.1', artifacts: [],
  });
  assert.equal(entry.plugin_id, '1flowbase.browser-obscura');
  assert.equal(entry.plugin_type, 'runtime_extension');
  assert.equal(entry.protocol, 'stdio_json_multiplex_v1');
  assert.equal(entry.model_discovery_mode, 'not_applicable');
  assert.deepEqual(entry.slot_codes, []);
});

test('registry projects contribution permissions without inventing runtime slots', () => {
  for (const [providerCode, permission] of [['privacy-masking', 'privacy.policy.sync'], ['wechat-chat-channels', 'notification.receive']]) {
    const entry = buildRegistryEntry({
      pluginDir: path.join(repoRoot, 'runtime-extensions/@taichuy', providerCode),
      providerCode, version: '0.1.0', artifacts: [],
    });
    assert.equal(entry.required_permissions.filter((p) => p === permission).length, 1);
    assert.deepEqual(entry.slot_codes, []);
  }
});

test('managed-service JSON retains runtime identity without notification or authentication contributions', (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'managed-service-registry-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(path.join(root, 'manifest.yaml'), JSON.stringify({
    manifest_version: 2, plugin_id: 'browser', publisher_namespace: 'acme',
    consumption_kind: 'runtime_extension', slot_codes: [],
    managed: { module: { contributions: [{ required_permissions: ['service.execute'] }] } }, managed_service: { service_code: 'browser' },
    runtime: { protocol: 'stdio_json_multiplex_v1', entry: 'bin/browser' },
  }));
  const entry = buildRegistryEntry({ pluginDir: root, providerCode: 'browser', version: '1.0.0', repositoryRoot: root, artifacts: [] });
  assert.deepEqual(entry.required_permissions, ['service.execute']);
  assert.equal(entry.plugin_id, 'acme.browser');
  assert.equal(entry.plugin_type, 'runtime_extension');
  assert.equal(entry.protocol, 'stdio_json_multiplex_v1');
  assert.equal(entry.model_discovery_mode, 'not_applicable');
});

test('empty-slot legacy providers still require provider metadata', (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'legacy-provider-registry-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const manifest of [
    'publisher_namespace: acme\nslot_codes: []\n',
    JSON.stringify({ publisher_namespace: 'acme', slot_codes: [] }),
  ]) {
    writeFileSync(path.join(root, 'manifest.yaml'), manifest);
    assert.throws(() => buildRegistryEntry({ pluginDir: root, providerCode: 'legacy', version: '1.0.0', repositoryRoot: root, artifacts: [] }),
      /model_provider registry metadata requires provider\/legacy.yaml/);
  }
});

test('managed notifications retain runtime identity without model metadata', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'notification-registry-entry-'));
  writeFileSync(path.join(root, 'manifest.yaml'), `manifest_version: 2
plugin_id: wechat-chat-channels
publisher_namespace: 1flowbase
version: 1.0.0
display_name: WeChat notifications
consumption_kind: runtime_extension
slot_codes: []
contract_version: 1flowbase.extension-bus/v1
notification_types:
  - type_code: 1flowbase/wechat-chat-channels/private
managed:
  module: {}
runtime:
  protocol: stdio_json
  entry: bin/wechat-chat-channels
`);
  const entry = buildRegistryEntry({
    pluginDir: root, providerCode: 'wechat-chat-channels', version: '1.0.0',
    repositoryRoot: root, artifacts: [],
  });
  assert.equal(entry.plugin_type, 'runtime_extension');
  assert.equal(entry.plugin_id, '1flowbase.wechat-chat-channels');
  assert.equal(entry.protocol, 'stdio_json');
  assert.equal(entry.model_discovery_mode, 'not_applicable');
  assert.deepEqual(entry.slot_codes, []);
});

test('managed notification JSON retains catalog identity and runtime metadata', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'notification-json-registry-'));
  writeFileSync(path.join(root, 'manifest.yaml'), JSON.stringify({
    manifest_version: 2, plugin_id: 'wechat-chat-channels', publisher_namespace: '1flowbase',
    version: '1.0.0', display_name: 'WeChat notifications', consumption_kind: 'runtime_extension',
    slot_codes: [], keywords: ['wechat'], minimum_host_version: '0.5.6',
    contract_version: '1flowbase.extension-bus/v1', notification_types: [{ type_code: '1flowbase/wechat-chat-channels/private' }],
    managed: { module: {} }, runtime: { protocol: 'stdio_json_multiplex_v1', entry: 'bin/wechat-chat-channels' },
  }));
  const entry = buildRegistryEntry({ pluginDir: root, providerCode: 'wechat-chat-channels', version: '1.0.0', repositoryRoot: root, artifacts: [] });
  assert.equal(entry.plugin_id, '1flowbase.wechat-chat-channels');
  assert.equal(entry.plugin_type, 'runtime_extension');
  assert.equal(entry.protocol, 'stdio_json_multiplex_v1');
  assert.equal(entry.minimum_host_version, '0.5.6');
  assert.deepEqual(entry.keywords, ['wechat']);
});

test('buildRegistryEntry emits plugin_type, minimum_host_version and i18n_summary', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'official-registry-entry-'));
  mkdirSync(path.join(root, 'datasource'), { recursive: true });
  mkdirSync(path.join(root, 'i18n'), { recursive: true });

  writeFileSync(
    path.join(root, 'manifest.yaml'),
    [
      'manifest_version: 1',
      'publisher_namespace: acme',
      'version: 0.2.1',
      'slot_codes:',
      '  - data_source',
      'keywords:',
      '  - Search',
      'minimum_host_version: 0.3.0',
      '',
    ].join('\n')
  );
  writeFileSync(
    path.join(root, 'datasource', 'openai_compatible.yaml'),
    'source_code: openai_compatible\n'
  );
  writeFileSync(
    path.join(root, 'i18n', 'en_US.json'),
    JSON.stringify({
      plugin: {
        label: 'OpenAI-Compatible API Provider',
        description: 'English description',
      },
      provider: {
        label: 'OpenAI-Compatible API Provider',
      },
    })
  );
  writeFileSync(
    path.join(root, 'i18n', 'zh_Hans.json'),
    JSON.stringify({
      plugin: {
        label: 'OpenAI-Compatible API Provider',
        description: '中文描述',
      },
      provider: {
        label: 'OpenAI-Compatible API Provider',
      },
    })
  );

  const entry = buildRegistryEntry({
    pluginDir: root,
    providerCode: 'openai_compatible',
    version: '0.2.1',
    repositoryRoot: root,
    artifacts: [
      {
        os: 'linux',
        arch: 'amd64',
        libc: 'musl',
        rust_target: 'x86_64-unknown-linux-musl',
        download_url: 'https://example.test/linux',
        checksum: 'sha256:abc',
      },
    ],
  });

  assert.equal(entry.plugin_type, 'data_source');
  assert.equal(entry.protocol, 'data_source');
  assert.equal(entry.model_discovery_mode, 'not_applicable');
  assert.equal(entry.plugin_id, 'acme.openai_compatible');
  assert.equal(entry.publisher_namespace, 'acme');
  assert.equal(entry.manifest_locator, 'manifest.yaml');
  assert.deepEqual(entry.slot_codes, ['data_source']);
  assert.deepEqual(entry.keywords, ['Search']);
  assert.equal(entry.minimum_host_version, '0.3.0');
  assert.deepEqual(entry.i18n_summary.available_locales, ['en_US', 'zh_Hans']);
  assert.equal(entry.i18n_summary.default_locale, 'en_US');
  assert.equal(entry.i18n_summary.bundles.zh_Hans.plugin.description, '中文描述');
});

test('buildRegistryEntry derives the network egress catalog type from the runtime slot', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'official-registry-entry-'));
  mkdirSync(path.join(root, 'provider'), { recursive: true });
  writeFileSync(
    path.join(root, 'manifest.yaml'),
    [
      'publisher_namespace: 1flowbase',
      'version: 0.2.2',
      'slot_codes:',
      '  - network_egress_provider',
      '',
    ].join('\n')
  );
  writeFileSync(
    path.join(root, 'provider', 'clash-proxy.yaml'),
    'provider_code: clash-proxy\nprotocol: stdio_json_worker\n'
  );

  const entry = buildRegistryEntry({
    pluginDir: root,
    providerCode: 'clash-proxy',
    version: '0.2.2',
    repositoryRoot: root,
    artifacts: [],
  });

  assert.equal(entry.plugin_type, 'network_egress_provider');
});

test('buildRegistryEntry derives provider distribution metadata without provider yaml', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'official-registry-entry-'));
  writeFileSync(
    path.join(root, 'manifest.yaml'),
    [
      'manifest_version: 1',
      'plugin_id: session_retry_distribution',
      'publisher_namespace: taichuy',
      'display_name: Session Retry Distribution',
      'description: Pins provider selection for a conversation.',
      'version: 1.0.0',
      'slot_codes: [provider_distribution_rule]',
      'contract_version: 1flowbase.provider-distribution-rule/v1',
      'minimum_host_version: 0.4.1',
      'runtime:',
      '  protocol: stdio_json_worker',
      '  entry: bin/session-retry-distribution',
      '',
    ].join('\n')
  );

  const entry = buildRegistryEntry({
    pluginDir: root,
    providerCode: 'session-retry-distribution',
    version: '1.0.0',
    repositoryRoot: root,
    artifacts: [{
      os: 'linux',
      arch: 'amd64',
      libc: 'musl',
      rust_target: 'x86_64-unknown-linux-musl',
      download_url: 'https://example.test/session-retry.1flowbasepkg',
      checksum: `sha256:${'a'.repeat(64)}`,
    }],
  });

  assert.equal(entry.plugin_id, 'taichuy.session_retry_distribution');
  assert.equal(entry.provider_code, 'session-retry-distribution');
  assert.equal(entry.plugin_type, 'provider_distribution_rule');
  assert.deepEqual(entry.slot_codes, ['provider_distribution_rule']);
  assert.equal(entry.contract_version, '1flowbase.provider-distribution-rule/v1');
  assert.equal(entry.protocol, 'stdio_json_worker');
  assert.equal(entry.display_name, 'Session Retry Distribution');
  assert.equal(entry.model_discovery_mode, 'not_applicable');
});

test('buildRegistryEntry prefers manifest metadata for plugin label and description', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'official-registry-entry-'));
  mkdirSync(path.join(root, 'provider'), { recursive: true });
  mkdirSync(path.join(root, 'i18n'), { recursive: true });

  writeFileSync(
    path.join(root, 'manifest.yaml'),
    [
      'plugin_type: model_provider',
      'publisher_namespace: 1flowbase',
      'version: 0.2.1',
      'metadata:',
      '  label:',
      '    en_US: Manifest Label',
      '    zh_Hans: 清单标题',
      '  description:',
      '    en_US: Manifest Description',
      '    zh_Hans: 清单描述',
      '',
    ].join('\n')
  );
  writeFileSync(
    path.join(root, 'provider', 'openai_compatible.yaml'),
    'provider_code: openai_compatible\nprotocol: openai_compatible\nmodel_discovery: hybrid\n'
  );
  writeFileSync(
    path.join(root, 'i18n', 'en_US.json'),
    JSON.stringify({
      plugin: {
        label: 'Old English Label',
        description: 'Old English Description',
      },
      provider: {
        label: 'Provider English Label',
      },
    })
  );
  writeFileSync(
    path.join(root, 'i18n', 'zh_Hans.json'),
    JSON.stringify({
      plugin: {
        label: '旧中文标题',
        description: '旧中文描述',
      },
      provider: {
        label: '供应商中文标题',
      },
    })
  );

  const entry = buildRegistryEntry({
    pluginDir: root,
    providerCode: 'openai_compatible',
    version: '0.2.1',
    repositoryRoot: root,
    artifacts: [],
  });

  assert.equal(entry.i18n_summary.bundles.en_US.plugin.label, 'Manifest Label');
  assert.equal(
    entry.i18n_summary.bundles.en_US.plugin.description,
    'Manifest Description'
  );
  assert.equal(entry.i18n_summary.bundles.zh_Hans.plugin.label, '清单标题');
  assert.equal(entry.i18n_summary.bundles.zh_Hans.plugin.description, '清单描述');
  assert.equal(entry.i18n_summary.bundles.en_US.provider.label, 'Provider English Label');
});

test('buildRegistryEntry encodes canonical _assets/icon.svg as inline SVG data URI and rejects non-canonical icon paths', (t) => {
  const iconBytes = fs.readFileSync(
    path.join(repoRoot, 'runtime-extensions', '@taichuy', 'openai_compatible', '_assets', 'icon.svg')
  );
  const entry = buildRegistryEntry({
    pluginDir: path.join(repoRoot, 'runtime-extensions', '@taichuy', 'openai_compatible'),
    providerCode: 'openai_compatible',
    version: '0.3.53',
    artifacts: [],
  });

  assert.equal(entry.icon, `data:image/svg+xml;base64,${iconBytes.toString('base64')}`);
  assert.equal(entry.publisher_namespace, '1flowbase');
  assert.equal(entry.manifest_locator, 'runtime-extensions/@taichuy/openai_compatible/manifest.yaml');

  const invalidRoot = mkdtempSync(path.join(os.tmpdir(), 'invalid-icon-path-'));
  t.after(() => rmSync(invalidRoot, { recursive: true, force: true }));
  mkdirSync(path.join(invalidRoot, '_assets'), { recursive: true });
  mkdirSync(path.join(invalidRoot, 'provider'), { recursive: true });
  writeFileSync(path.join(invalidRoot, '_assets', 'icon.svg'), '<svg xmlns="http://www.w3.org/2000/svg"/>');
  writeFileSync(path.join(invalidRoot, 'provider', 'demo.yaml'), 'provider_code: demo\nprotocol: openai_compatible\n');
  writeFileSync(path.join(invalidRoot, 'manifest.yaml'), 'publisher_namespace: acme\nversion: 0.1.0\nicon: icon.svg\nslot_codes:\n  - model_provider\n');
  assert.throws(
    () => buildRegistryEntry({ pluginDir: invalidRoot, providerCode: 'demo', version: '0.1.0', repositoryRoot: invalidRoot, artifacts: [] }),
    /canonical path _assets\/icon\.svg/
  );
});


test('buildRegistryEntry strips Windows shell escapes from sha256 checksums', () => {
  const entry = buildRegistryEntry({
    pluginDir: path.join(repoRoot, 'runtime-extensions', '@taichuy', 'gemini'),
    providerCode: 'gemini',
    version: '0.1.4',
    artifacts: [
      {
        os: 'windows',
        arch: 'amd64',
        libc: 'msvc',
        rust_target: 'x86_64-pc-windows-msvc',
        download_url: 'https://example.test/windows',
        checksum: 'sha256:\\a077092765c25d7da3606c3252054900f3f07f6653486a682479fcd68763dd7c',
      },
    ],
  });

  assert.equal(
    entry.artifacts[0].checksum,
    'sha256:a077092765c25d7da3606c3252054900f3f07f6653486a682479fcd68763dd7c'
  );
});

test('managed GitHub authentication packages retain runtime identity without model metadata', () => {
  const pluginDir = path.join(repoRoot, 'runtime-extensions', '@taichuy', 'github-login');
  const entry = buildRegistryEntry({
    pluginDir, providerCode: 'github-login', version: '0.1.5',
    repositoryRoot: repoRoot, artifacts: [],
  });
  assert.equal(entry.plugin_id, '1flowbase.github-login');
  assert.equal(entry.minimum_host_version, '0.6.13');
  assert.equal(entry.plugin_type, 'runtime_extension');
  assert.equal(entry.protocol, 'stdio_json_multiplex_v1');
  assert.equal(entry.model_discovery_mode, 'not_applicable');
  assert.deepEqual(entry.slot_codes, []);
  assert.equal(entry.manifest_locator, 'runtime-extensions/@taichuy/github-login/manifest.yaml');
});

test('GitHub login does not require an admin to enter the host-generated callback URL', () => {
  const manifest = fs.readFileSync(path.join(repoRoot, 'runtime-extensions/@taichuy/github-login/manifest.yaml'), 'utf8');
  const fieldBlock = (key) => {
    const field = manifest.split(`      - key: ${key}\n`)[1]?.split(/\n      - key: |\n\S/u)[0];
    assert.ok(field, `missing config field: ${key}`);
    return field;
  };
  assert.doesNotMatch(fieldBlock('callback_url'), /^\s+required:\s*true\s*$/mu);
  assert.match(fieldBlock('client_id'), /^\s+required:\s*true\s*$/mu);
  assert.match(fieldBlock('client_secret'), /^\s+required:\s*true\s*$/mu);
});

test('GitHub public login ships the same bilingual block as its editable source', () => {
  const dir = path.join(repoRoot, 'runtime-extensions/@taichuy/github-login');
  const source = fs.readFileSync(path.join(dir, 'ui/public-login.tsx'), 'utf8');
  const manifest = fs.readFileSync(path.join(dir, 'manifest.yaml'), 'utf8');
  const embedded = manifest.split('    default_public_ui_block: |\n')[1].split('\nmanaged:')[0];
  assert.equal(embedded.replace(/^      /gm, '').trimEnd(), source.trimEnd());
  assert.match(source, /\.github-login-en:lang\(zh\), \.github-login-zh:not\(:lang\(zh\)\) \{ display: none;/u);
  for (const [en, zh] of [
    ['Sign in with GitHub', '使用 GitHub 登录'],
    ['Back to other sign-in methods', '返回其他登录方式'],
    ['Could not start GitHub sign-in. Please try again.', '无法开始 GitHub 登录，请重试。']
  ]) {
    assert.ok(source.includes(`en="${en}" zh="${zh}"`), en);
  }
});

test('Umami inline managed contributions register as a runtime extension', () => {
  const entry = buildRegistryEntry({
    pluginDir: path.join(repoRoot, 'runtime-extensions/@taichuy/umami'),
    providerCode: 'umami', version: '0.1.10', artifacts: [],
  });
  assert.equal(entry.plugin_type, 'runtime_extension');
});

test('display permissions follow the managed module through YAML comments and indentation', () => {
  const yaml = `managed:
    module:
        contributions: # permissions
            - contribution_id: redactor
              required_permissions: ["privacy.policy.sync", service.execute] # inline
            - contribution_id: more
              required_permissions: # list
                  - 'service.execute'
                  - privacy.logs.read # audit
    execution_bindings:
        - required_permissions: [unrelated]
`;
  const expected = ['privacy.logs.read', 'privacy.policy.sync', 'service.execute'];
  assert.deepEqual(contributionPermissions(yaml), expected);
  // YAML permits a block sequence at the same indentation as its parent key.
  assert.deepEqual(contributionPermissions(yaml.replace(/^ {12}/gm, '        ')), expected);
  assert.deepEqual(contributionPermissions(yaml.replace(/^ {18}-/gm, '              -')), expected);
});

for (const [name, fields, expected] of [
  ...['runtime_extension', 'host_extension', 'capability_plugin'].map(kind => [
    `managed ${kind}`, `manifest_version: 2\nconsumption_kind: ${kind}\nmanaged:\n  module: {}`, kind,
  ]),
  ['missing kind', 'manifest_version: 2\nmanaged:\n  module: {}', /consumption_kind/],
  ['duplicate slot', 'manifest_version: 1\nslot_codes: [model_provider, model_provider]', /exactly one/],
  ['missing managed block', 'manifest_version: 2\nconsumption_kind: runtime_extension', /managed/],
  ['internal route is not a kind', 'manifest_version: 2\nconsumption_kind: managed_contributions\nmanaged:\n  module: {}', /consumption_kind/],
  ['missing slot', 'manifest_version: 1\nslot_codes: []', /exactly one/],
  ['multiple slots', 'manifest_version: 1\nslot_codes: [data_source, model_provider]', /exactly one/],
  ['unknown slot', 'manifest_version: 1\nslot_codes: [unknown]', /unsupported/],
  ['missing source definition', 'manifest_version: 1\nslot_codes: [data_source]', /datasource\/fixture.yaml/],
]) {
  test(`catalog identity: ${name}`, (t) => {
    const root = mkdtempSync(path.join(os.tmpdir(), 'catalog-route-'));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    writeFileSync(path.join(root, 'manifest.yaml'), `publisher_namespace: acme\nplugin_id: fixture\n${fields}\n`);
    const build = () => buildRegistryEntry({ pluginDir: root, repositoryRoot: root, providerCode: 'fixture', version: '1.0.0', artifacts: [] });
    if (expected instanceof RegExp) return assert.throws(build, expected);
    const entry = build();
    assert.equal(entry.plugin_id, 'acme.fixture');
    assert.equal(entry.plugin_type, expected);
    assert.equal(entry.model_discovery_mode, 'not_applicable');
  });
}

test('data source definition follows the manifest code rather than the artifact name', (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'catalog-source-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, 'datasource'));
  writeFileSync(path.join(root, 'manifest.yaml'), JSON.stringify({
    publisher_namespace: 'acme', plugin_id: 'sales_db', manifest_version: 1,
    consumption_kind: 'runtime_extension', slot_codes: ['data_source'],
  }));
  const definition = path.join(root, 'datasource', 'sales_db.yaml');
  const build = () => buildRegistryEntry({ pluginDir: root, repositoryRoot: root, providerCode: 'sales-db', version: '1.0.0', artifacts: [] });
  writeFileSync(definition, 'source_code: wrong\n');
  assert.throws(build, /source_code/);
  writeFileSync(definition, 'source_code: sales_db\n');
  assert.equal(build().plugin_id, 'acme.sales_db');
});
