import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { updateModelPricingCatalog, verifyModelPricingCatalog } from '../../model-pricing-catalog.mjs';
import {
  PROVIDERS,
  decimalPrice,
  discoverUpstreamModels,
  fetchJson,
  loadUpstreamData,
  resolvePrices,
  syncModelPricing,
  MODELS_DEV_URL,
} from '../sync.mjs';

const NOW = '2026-10-14T09:17:00.000Z';
const price = { input: 3, output: 15, cache_read: 0.3, cache_write: 3.75 };
const fallback = { litellm_provider: 'anthropic', input_cost_per_token: 4e-6, output_cost_per_token: 20e-6, cache_read_input_token_cost: 0.4e-6, cache_creation_input_token_cost: 5e-6 };
const upstream = () => ({ modelsDev: { anthropic: { models: { 'test-model': { cost: { ...price } } } } }, liteLlm: { 'test-model': { ...fallback } } });

function fixture(t) {
  const repoRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'model-pricing-sync-'));
  t.after(() => fs.rmSync(repoRoot, { recursive: true, force: true }));
  const sourcePath = path.join(repoRoot, 'model-pricing/@anthropic/test-model/pricing.json');
  const source = {
    schema_version: '1flowbase.model-pricing-source/v2', id: crypto.randomUUID(),
    provider_code: 'anthropic', upstream_model_id: 'test-model', currency_code: 'USD',
    input_token_unit_size: 1_000_000, input_token_unit_price: '1',
    output_token_unit_size: 1_000_000, output_token_unit_price: '5',
    cache_hit_token_unit_size: 1_000_000, cache_hit_token_unit_price: '0.1',
    cache_write_token_unit_size: 1_000_000, cache_write_token_unit_price: '1.25',
    effective_from: '2026-10-01T00:00:00Z', effective_to: null, timezone: 'UTC',
    weekday_mask: 127, local_time_start: null, local_time_end: null, priority: 0, enabled: true,
    extensions: { source: 'vendor_published', verified_on: '2026-10-01', source_url: 'https://vendor.example/prices', custom: 'keep' },
    rules: [
      { when: { input_tokens: { operator: 'gt', value: 100000 } }, overrides: { input_token_unit_price: '2' } },
      { when: { cache_write_ttl_seconds: 3600 }, overrides: { cache_write_token_unit_price: '2' } },
      { when: { timezone: 'UTC', weekday_mask: 31, local_time_start: '01:00:00', local_time_end: '04:00:00' }, overrides: { output_token_unit_price: '7' } },
    ],
  };
  fs.mkdirSync(path.dirname(sourcePath), { recursive: true });
  fs.writeFileSync(sourcePath, JSON.stringify(source, null, 2) + '\n');
  fs.writeFileSync(path.join(repoRoot, 'model-pricing/catalog-source.json'), JSON.stringify({
    schema_version: '1flowbase.model-pricing-source/v2', catalog_version: '2026-10-14.1', currency_code: 'USD',
  }));
  updateModelPricingCatalog({ repoRoot, now: '2026-10-01T00:00:00Z' });
  return { repoRoot, source, sourcePath };
}

function snapshot(root) {
  const files = {};
  function walk(dir) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(file);
      else if (!file.endsWith('/_maintenance/upstream-models.json')) files[path.relative(root, file)] = fs.readFileSync(file, 'utf8');
    }
  }
  walk(root);
  return files;
}

test('converts token and million-token prices exactly, including scientific notation and explicit zero', () => {
  assert.equal(decimalPrice(6.25e-7, 6), '0.625');
  assert.equal(decimalPrice(1e-8, 6), '0.01');
  assert.equal(decimalPrice('1.234567890123456789e-6', 6), '1.234567890123456789');
  assert.equal(decimalPrice('0001.2500'), '1.25');
  assert.equal(decimalPrice(0), '0');
  for (const value of [undefined, null, '', true, -1, '-0', Infinity, NaN, {}, '1e200', '0.0000000000000000001']) {
    assert.equal(decimalPrice(value), null, String(value));
  }
});

test('prefers Models.dev per meter, supplements from same serving provider, and falls back omitted cache meters to input', () => {
  const data = upstream();
  delete data.modelsDev.anthropic.models['test-model'].cost.cache_write;
  const source = { provider_code: 'anthropic', upstream_model_id: 'test-model' };
  const resolved = resolvePrices(source, data.modelsDev, data.liteLlm);
  assert.equal(resolved.rates.input_token_unit_price, '3');
  assert.equal(resolved.rates.cache_write_token_unit_price, '5');
  assert.equal(resolved.origins.input.source, 'models.dev');
  assert.equal(resolved.origins.cache_write.source, 'litellm');

  // Never borrow another serving provider (e.g. bedrock); omitted cache_write falls back to input.
  data.liteLlm['test-model'].litellm_provider = 'bedrock';
  const fallbackToInput = resolvePrices(source, data.modelsDev, data.liteLlm);
  assert.equal(fallbackToInput.rates.cache_write_token_unit_price, '3');
  assert.equal(fallbackToInput.origins.cache_write.fallback_from, 'input');

  // Explicit zero is preserved rather than overwritten by input fallback.
  data.modelsDev.anthropic.models['test-model'].cost.cache_write = 0;
  assert.equal(resolvePrices(source, data.modelsDev, data.liteLlm).rates.cache_write_token_unit_price, '0');

  // Explicitly malformed cache_write (-1) without a valid same-provider supplement still fails.
  data.modelsDev.anthropic.models['test-model'].cost.cache_write = -1;
  assert.equal(resolvePrices(source, data.modelsDev, data.liteLlm).reason, 'missing-or-invalid-cache_write');
});

test('maps Kimi to international Moonshot and does not borrow Chinese-region or relay pricing', () => {
  const source = { provider_code: 'kimi', upstream_model_id: 'kimi-test' };
  const md = { moonshotai: { models: { 'kimi-test': { cost: price } } }, 'moonshotai-cn': { models: { 'kimi-test': { cost: { ...price, input: 99 } } } } };
  assert.equal(resolvePrices(source, md, {}).rates.input_token_unit_price, '3');
  delete md.moonshotai;
  assert.equal(resolvePrices(source, md, {}).reason, 'missing-or-invalid-input');
  assert.equal(resolvePrices({ provider_code: 'zero', upstream_model_id: 'any' }, md, {}).reason, 'unmapped-provider');
  assert.equal(resolvePrices({ provider_code: 'openrouter', upstream_model_id: 'any' }, md, {}).reason, 'unmapped-provider');
});

test('discovers only the 14 first-party AI model release vendors and filters third-party hosted models', () => {
  assert.deepEqual(Object.keys(PROVIDERS).sort(), [
    'alibaba', 'anthropic', 'cohere', 'deepseek', 'google', 'kimi', 'minimax',
    'mistral', 'openai', 'stepfun', 'tencent', 'volcengine', 'xai', 'zai',
  ]);
  const discovered = discoverUpstreamModels(
    {
      openai: { models: { 'gpt-5.4': {}, 'ft:gpt-4o': {} } },
      anthropic: { models: { 'claude-sonnet-4-6': {} } },
      google: { models: { 'gemini-2.5-pro': {} } },
      xai: { models: { 'grok-4.20': {} } },
      mistral: { models: { 'codestral-latest': {}, 'voxtral-small-latest': {}, 'deepseek-v4-1-flash': {} } },
      cohere: { models: { 'command-a-03-2025': {}, 'north-mini-code-1.0': {}, 'thirdparty-x': {} } },
      deepseek: { models: { 'deepseek-v4-pro': {} } },
      alibaba: { models: { 'qwen3.8-max': {}, 'glm-5.2': {}, 'mindlab/macaron': {} } },
      zai: { models: { 'glm-5.2': {} } },
      moonshotai: { models: { 'kimi-k3': {} } },
      minimax: { models: { 'MiniMax-M2.5': {} } },
      volcengine: { models: { 'doubao-seed-2-1-pro': {}, 'deepseek-v3-2': {} } },
      stepfun: { models: { 'step-5': {} } },
      openrouter: { models: { 'anthropic/claude-sonnet-4-6': {} } },
      bedrock_converse: { models: { 'amazon.nova-pro-v1:0': {} } },
      'zai-coding-plan': { models: { 'glm-5.2': {} } },
    },
    {
      'dashscope/qwq-plus': { litellm_provider: 'dashscope' },
      'dashscope/deepseek-v4-pro': { litellm_provider: 'dashscope' },
      'tencent/hy4': { litellm_provider: 'tencent' },
      'tencent/kimi-k3': { litellm_provider: 'tencent' },
      'gemini/gemini-2.5-flash': { litellm_provider: 'gemini' },
      'moonshot/kimi-k2.5': { litellm_provider: 'moonshot' },
      'azure/gpt-5.4': { litellm_provider: 'azure' },
      'ft:gpt-3.5-turbo': { litellm_provider: 'openai' },
    },
  );
  assert.deepEqual(
    discovered.map(s => `${s.provider_code}/${s.upstream_model_id}`),
    [
      'alibaba/qwen3.8-max',
      'alibaba/qwq-plus',
      'anthropic/claude-sonnet-4-6',
      'cohere/command-a-03-2025',
      'cohere/north-mini-code-1.0',
      'deepseek/deepseek-v4-pro',
      'google/gemini-2.5-flash',
      'google/gemini-2.5-pro',
      'kimi/kimi-k2.5',
      'kimi/kimi-k3',
      'minimax/MiniMax-M2.5',
      'mistral/codestral-latest',
      'mistral/voxtral-small-latest',
      'openai/gpt-5.4',
      'stepfun/step-5',
      'tencent/hy4',
      'volcengine/doubao-seed-2-1-pro',
      'xai/grok-4.20',
      'zai/glm-5.2',
    ],
  );
});

test('updates all four rates, publishes a new immutable ID/version, preserves rules and regenerates the catalog', t => {
  const f = fixture(t);
  const result = syncModelPricing({ ...f, ...upstream(), now: NOW });
  assert.deepEqual(result.updated, ['anthropic/test-model']);
  const updated = JSON.parse(fs.readFileSync(f.sourcePath));
  assert.notEqual(updated.id, f.source.id);
  assert.equal(updated.effective_from, NOW);
  assert.equal(updated.extensions.custom, 'keep');
  assert.equal(updated.extensions.source, 'community_pricing');
  assert.equal(updated.extensions.verified_on, undefined);
  assert.equal(updated.extensions.source_url, undefined);
  assert.equal(updated.extensions.price_sync.meters.input.url, MODELS_DEV_URL);
  assert.deepEqual(updated.rules, f.source.rules.filter(r => !r.when.input_tokens));
  assert.deepEqual(['input', 'output', 'cache_hit', 'cache_write'].map(m => updated[`${m}_token_unit_price`]), ['3', '15', '0.3', '3.75']);
  assert.equal(result.catalog_version, '2026-10-14.2');
  const aggregate = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/catalog.json')));
  assert.equal(verifyModelPricingCatalog(aggregate), true);
  assert.equal(aggregate.rules[0].id, updated.id);
  const state = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/_maintenance/catalog-state.json')));
  assert.ok(state.rules[f.source.id], 'historical immutable ID is retained');
  assert.ok(state.rules[updated.id]);
  assert.equal(updateModelPricingCatalog({ repoRoot: f.repoRoot, check: true }).changed, false);
});

test('a repeated sync is byte-for-byte idle even with a new timestamp or changed provenance', t => {
  const f = fixture(t);
  const data = upstream();
  syncModelPricing({ ...f, ...data, now: NOW });
  const before = snapshot(f.repoRoot);
  assert.deepEqual(syncModelPricing({ ...f, ...data, now: '2026-10-15T01:00:00Z' }).updated, []);
  data.liteLlm['test-model'].input_cost_per_token = 0.1;
  assert.deepEqual(syncModelPricing({ ...f, ...data }).updated, []);
  assert.deepEqual(snapshot(f.repoRoot), before);
});

test('equivalent prices with another unit size do not create a revision', t => {
  const f = fixture(t);
  const source = { ...f.source, rules: f.source.rules.filter(r => !r.when.input_tokens), input_token_unit_size: 1000, input_token_unit_price: '0.001' };
  fs.writeFileSync(f.sourcePath, JSON.stringify({ ...source, id: crypto.randomUUID() }));
  updateModelPricingCatalog({ repoRoot: f.repoRoot });
  const data = upstream();
  data.modelsDev.anthropic.models['test-model'].cost = { input: '1.00', output: 5, cache_read: 0.1, cache_write: 1.25 };
  const before = snapshot(f.repoRoot);
  assert.equal(syncModelPricing({ ...f, ...data }).unchanged, 1);
  assert.deepEqual(snapshot(f.repoRoot), before);
});

test('invalid cache write skips the model while omitted cache meters fall back to input across base and context tiers', t => {
  const f = fixture(t);
  const before = snapshot(f.repoRoot);
  for (const value of [-1, true, 'bad']) {
    const data = upstream();
    data.modelsDev.anthropic.models['test-model'].cost.cache_write = value;
    delete data.liteLlm['test-model'].cache_creation_input_token_cost;
    const result = syncModelPricing({ ...f, ...data });
    assert.deepEqual(result.updated, []);
    assert.equal(result.skipped[0].reason, 'missing-or-invalid-cache_write');
    assert.deepEqual(snapshot(f.repoRoot), before);
  }

  // Omitted cache_write on Models.dev tiers + omitted cache_write/cache_hit on LiteLLM tiers fall back to tier input.
  const data = upstream();
  data.modelsDev.google = {
    models: {
      'gemini-2.5-pro': {
        cost: {
          input: 1.25,
          output: 10,
          cache_read: 0.31,
          tiers: [{ tier: { type: 'context', size: 200000 }, input: 2.5, output: 15, cache_read: 0.625 }],
        },
      },
    },
  };
  data.liteLlm['xai/grok-4.20'] = {
    litellm_provider: 'xai',
    mode: 'chat',
    input_cost_per_token: 1.25e-6,
    output_cost_per_token: 2.5e-6,
    input_cost_per_token_above_200k_tokens: 2.5e-6,
    output_cost_per_token_above_200k_tokens: 5e-6,
  };
  const synced = syncModelPricing({ ...f, ...data, now: NOW });
  assert.deepEqual(synced.added, ['google/gemini-2.5-pro', 'xai/grok-4.20']);
  const catalog = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/catalog.json'))).rules;
  const gemini = catalog.find(r => r.provider_code === 'google' && r.upstream_model_id === 'gemini-2.5-pro');
  assert.equal(gemini.cache_write_token_unit_price, '1.25');
  assert.equal(gemini.extensions.price_sync.meters.cache_write.fallback_from, 'input');
  assert.deepEqual(gemini.rules, [{
    when: { input_tokens: { operator: 'gt', value: 200000 } },
    overrides: {
      input_token_unit_price: '2.5',
      output_token_unit_price: '15',
      cache_hit_token_unit_price: '0.625',
      cache_write_token_unit_price: '2.5',
    },
  }]);
  const grok = catalog.find(r => r.provider_code === 'xai' && r.upstream_model_id === 'grok-4.20');
  assert.equal(grok.cache_hit_token_unit_price, '1.25');
  assert.equal(grok.cache_write_token_unit_price, '1.25');
  assert.deepEqual(grok.rules, [{
    when: { input_tokens: { operator: 'gt', value: 200000 } },
    overrides: {
      input_token_unit_price: '2.5',
      output_token_unit_price: '5',
      cache_hit_token_unit_price: '2.5',
      cache_write_token_unit_price: '2.5',
    },
  }]);
});

test('discovers upstream-only models while respecting explicit opt-out', t => {
  const f = fixture(t);
  const source = { ...f.source, id: crypto.randomUUID(), extensions: { price_sync: false } };
  fs.writeFileSync(f.sourcePath, JSON.stringify(source));
  updateModelPricingCatalog({ repoRoot: f.repoRoot });
  const data = upstream();
  data.modelsDev.anthropic.models['upstream-only'] = { cost: price };
  assert.equal(syncModelPricing({ ...f, ...data }).skipped[0].reason, 'disabled-or-opted-out');
  assert.ok(syncModelPricing({ ...f, ...data }).unchanged >= 1);
  const rules = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/catalog.json'))).rules;
  assert.ok(rules.some(r => r.upstream_model_id === 'upstream-only'));
  assert.equal(JSON.parse(fs.readFileSync(f.sourcePath)).extensions.price_sync, false);
});

test('missing Models.dev models can use a complete native LiteLLM entry', t => {
  const f = fixture(t);
  const data = upstream();
  data.modelsDev.anthropic.models = { other: { cost: price } };
  const result = syncModelPricing({ ...f, ...data });
  assert.equal(result.updated.length, 1);
  const updated = JSON.parse(fs.readFileSync(f.sourcePath));
  assert.deepEqual(['input', 'output', 'cache_hit', 'cache_write'].map(m => updated[`${m}_token_unit_price`]), ['4', '20', '0.4', '5']);
  assert.ok(Object.values(updated.extensions.price_sync.meters).every(m => m.source === 'litellm'));
});

test('future, expired and disabled configurations stay untouched', t => {
  const f = fixture(t);
  for (const patch of [{ effective_from: '2027-01-01T00:00:00Z' }, { effective_to: '2026-10-14T09:17:00Z' }, { enabled: false }]) {
    fs.writeFileSync(f.sourcePath, JSON.stringify({ ...f.source, ...patch, id: crypto.randomUUID() }));
    updateModelPricingCatalog({ repoRoot: f.repoRoot });
    const before = snapshot(f.repoRoot);
    assert.equal(syncModelPricing({ ...f, ...upstream(), now: NOW }).updated.length, 0);
    assert.deepEqual(snapshot(f.repoRoot), before);
  }
});

test('dry run returns planned updates and never writes prices, version, timestamps or catalog', t => {
  const f = fixture(t);
  const before = snapshot(f.repoRoot);
  assert.equal(syncModelPricing({ ...f, ...upstream(), now: NOW, dryRun: true }).updated.length, 1);
  assert.deepEqual(snapshot(f.repoRoot), before);
});

test('invalid upstream responses and existing catalog drift fail without writes', t => {
  const f = fixture(t);
  const before = snapshot(f.repoRoot);
  for (const patch of [{ modelsDev: {} }, { liteLlm: [] }, { modelsDev: { error: 'rate limited' } }]) {
    assert.throws(() => syncModelPricing({ ...f, ...upstream(), ...patch }), /empty or invalid/);
    assert.deepEqual(snapshot(f.repoRoot), before);
  }
  fs.writeFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/index.json'), '{}');
  const drifted = snapshot(f.repoRoot);
  assert.throws(() => syncModelPricing({ ...f, ...upstream() }), /catalog drift/);
  assert.deepEqual(snapshot(f.repoRoot), drifted);
});

test('a later malformed source fails preflight before any other model is updated', t => {
  const f = fixture(t);
  const badFile = path.join(f.repoRoot, 'model-pricing/@anthropic/z-invalid/pricing.json');
  fs.mkdirSync(path.dirname(badFile), { recursive: true });
  fs.writeFileSync(badFile, JSON.stringify({ ...f.source, id: crypto.randomUUID(), upstream_model_id: 'bad', input_token_unit_price: '-1' }));
  const before = snapshot(f.repoRoot);
  assert.throws(() => syncModelPricing({ ...f, ...upstream() }), /invalid v2/);
  assert.deepEqual(snapshot(f.repoRoot), before);
});

test('a catalog write failure rolls back the pricing sources, version and generated files', t => {
  const f = fixture(t);
  const before = snapshot(f.repoRoot);
  const original = fs.writeFileSync;
  let failed = false;
  fs.writeFileSync = (file, ...args) => {
    if (!failed && String(file).endsWith('catalog/v1/index.json')) {
      failed = true;
      throw new Error('simulated disk failure');
    }
    return original(file, ...args);
  };
  try {
    assert.throws(() => syncModelPricing({ ...f, ...upstream() }), /simulated disk failure/);
  } finally {
    fs.writeFileSync = original;
  }
  assert.equal(failed, true);
  assert.deepEqual(snapshot(f.repoRoot), before);
});

test('network failures retry a bounded number of times and never turn into empty pricing snapshots', async () => {
  let calls = 0;
  await assert.rejects(fetchJson('https://example.invalid', {
    fetchImpl: async () => { calls++; return { ok: false, status: 503 }; }, attempts: 2, retryDelayMs: 0,
  }), /HTTP 503/);
  assert.equal(calls, 2);
  await assert.rejects(loadUpstreamData({ fetchImpl: async url => {
    if (url === MODELS_DEV_URL) return { ok: true, json: async () => upstream().modelsDev };
    throw new Error('network unavailable');
  }, attempts: 1 }), /network unavailable/);
});

test('prunes gateways and hosted models but retains withdrawn first-party sources', t => {
  const f = fixture(t);
  // Seed historical community_pricing files for both a third-party gateway and a hosted model under alibaba.
  const legacyGatewayPath = path.join(f.repoRoot, 'model-pricing/@bedrock_converse/claude-legacy/pricing.json');
  const legacyHostedPath = path.join(f.repoRoot, 'model-pricing/@alibaba/glm-5.2/pricing.json');
  for (const [target, provider_code, upstream_model_id] of [
    [legacyGatewayPath, 'bedrock_converse', 'claude-legacy'],
    [legacyHostedPath, 'alibaba', 'glm-5.2'],
  ]) {
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, JSON.stringify({
      ...f.source,
      id: crypto.randomUUID(),
      provider_code,
      upstream_model_id,
      rules: [],
      extensions: { source: 'community_pricing', price_sync: { synced_at: NOW, meters: {}, rules: [] } },
    }, null, 2) + '\n');
  }
  updateModelPricingCatalog({ repoRoot: f.repoRoot, now: '2026-10-01T00:00:00Z' });

  const data = upstream();
  data.modelsDev.openai = { models: { 'gpt-6.1-terra': { cost: { ...price, tiers: [{ input: 6, output: 30, cache_read: 0.6, cache_write: 7.5, tier: { type: 'context', size: 272000 } }] } } } };
  data.modelsDev.openrouter = { models: { 'vendor/model': { cost: price } } };
  data.liteLlm['bedrock_converse/lite-only'] = { ...fallback, litellm_provider: 'bedrock_converse', mode: 'chat' };
  data.liteLlm['openai/gpt-6.1-terra'] = { ...fallback, litellm_provider: 'openai', mode: 'chat' };
  const expectedRemoved = ['alibaba/glm-5.2', 'bedrock_converse/claude-legacy'];
  const initial = snapshot(f.repoRoot);
  assert.deepEqual(syncModelPricing({ ...f, ...data, now: NOW, dryRun: true }).removed, expectedRemoved);
  assert.deepEqual(snapshot(f.repoRoot), initial);
  const first = syncModelPricing({ ...f, ...data, now: NOW });
  assert.deepEqual(first.added, ['openai/gpt-6.1-terra']);
  assert.deepEqual(first.removed, expectedRemoved);

  let catalog = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/catalog.json')));
  const terra = catalog.rules.find(r => r.upstream_model_id === 'gpt-6.1-terra');
  assert.equal(terra.input_token_unit_price, '3');
  assert.deepEqual(terra.rules, [{ when: { input_tokens: { operator: 'gt', value: 272000 } }, overrides: { input_token_unit_price: '6', output_token_unit_price: '30', cache_hit_token_unit_price: '0.6', cache_write_token_unit_price: '7.5' } }]);

  assert.equal(fs.existsSync(legacyGatewayPath), false);
  assert.equal(fs.existsSync(legacyHostedPath), false);
  assert.ok(catalog.rules.every(r => !expectedRemoved.includes(`${r.provider_code}/${r.upstream_model_id}`)));

  const before = snapshot(f.repoRoot);
  const repeat = syncModelPricing({ ...f, ...data, now: '2026-10-15T00:00:00Z' });
  assert.deepEqual(repeat.added, []);
  assert.deepEqual(repeat.updated, []);
  assert.deepEqual(repeat.removed, []);
  assert.deepEqual(snapshot(f.repoRoot), before);

  data.modelsDev.openai.models['gpt-6.1-terra'].cost.tiers[0].input = 8;
  assert.ok(syncModelPricing({ ...f, ...data, now: NOW }).updated.includes('openai/gpt-6.1-terra'));

  // Withdrawing an upstream model also preserves its historical file rather than deleting it.
  delete data.modelsDev.openai;
  delete data.liteLlm['openai/gpt-6.1-terra'];
  const afterWithdraw = syncModelPricing({ ...f, ...data, now: NOW });
  assert.deepEqual(afterWithdraw.removed, []);
  assert.equal(fs.existsSync(path.join(f.repoRoot, 'model-pricing/@openai/gpt-6%2E1-terra/pricing.json')), true);
});

test('reports unavailable base rates without fabricating input or output prices', t => {
  const f = fixture(t);
  const data = upstream();
  data.modelsDev.openai = { models: { missing: { cost: { input: 1 } } } };
  const result = syncModelPricing({ ...f, ...data, now: NOW });
  assert.ok(result.skipped.some(r => r.model === 'openai/missing' && r.reason === 'missing-or-invalid-output'));
  const inventory = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/_maintenance/upstream-models.json')));
  assert.equal(inventory.models.length, 2);
  assert.equal(inventory.models.find(m => m.model === 'openai/missing').status, 'unavailable');
});

test('imports one-hour cache writes and combined context rates without dropping compound local conditions', t => {
  const f = fixture(t);
  const compound = { when: { input_tokens: { operator: 'gt', value: 100 }, timezone: 'UTC', weekday_mask: 31 }, overrides: { output_token_unit_price: '9' } };
  fs.writeFileSync(f.sourcePath, JSON.stringify({ ...f.source, id: crypto.randomUUID(), rules: [...f.source.rules, compound] }));
  updateModelPricingCatalog({ repoRoot: f.repoRoot });
  const data = upstream();
  data.liteLlm['test-model'].cache_creation_input_token_cost_above_1hr = 6e-6;
  data.liteLlm['test-model'].cache_creation_input_token_cost_above_1hr_above_200k_tokens = 12e-6;
  syncModelPricing({ ...f, ...data, now: NOW });
  const saved = JSON.parse(fs.readFileSync(f.sourcePath));
  assert.ok(saved.rules.some(r => r.when.cache_write_ttl_seconds === 3600 && !r.when.input_tokens && r.overrides.cache_write_token_unit_price === '6'));
  assert.ok(saved.rules.some(r => r.when.cache_write_ttl_seconds === 3600 && r.when.input_tokens?.value === 200000 && r.overrides.cache_write_token_unit_price === '12'));
  assert.ok(saved.rules.some(r => JSON.stringify(r) === JSON.stringify(compound)));
  assert.equal(saved.rules.filter(r => r.when.cache_write_ttl_seconds === 3600 && !r.when.input_tokens).length, 1);
});

test('keeps provider prices separate, encodes model paths and mirrors raw incomplete quotes', t => {
  const f = fixture(t);
  const data = upstream();
  data.modelsDev.google = { models: { '../gemini-test': { cost: { ...price, input: 99 } }, missing: { cost: { input: 4 } } } };
  data.liteLlm['xai/grok-test'] = { ...fallback, litellm_provider: 'xai', mode: 'chat', input_cost_per_token: 7e-6 };
  syncModelPricing({ ...f, ...data, now: NOW });
  const catalog = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/catalog.json')));
  assert.equal(catalog.rules.find(r => r.provider_code === 'google').input_token_unit_price, '99');
  assert.equal(catalog.rules.find(r => r.provider_code === 'xai').input_token_unit_price, '7');
  assert.ok(fs.existsSync(path.join(f.repoRoot, 'model-pricing/@google/%2E%2E%2Fgemini-test/pricing.json')));
  const file = path.join(f.repoRoot, 'model-pricing/_maintenance/upstream-models.json');
  const report = fs.readFileSync(file, 'utf8');
  const model = JSON.parse(report).models.find(m => m.model === 'google/missing');
  assert.deepEqual(model.pricing.models_dev, { input: 4 });
  const reordered = Object.fromEntries(Object.entries(data.modelsDev).reverse());
  syncModelPricing({ ...f, ...data, modelsDev: reordered, now: NOW });
  assert.equal(fs.readFileSync(file, 'utf8'), report);
});

test('imports the exact twelve-hour TTL bucket and its context override for newly discovered Terra', t => {
  const f = fixture(t);
  const data = upstream();
  data.modelsDev.openai = { models: { 'gpt-6.1-terra': { cost: { input: 1, output: 5, cache_read: 0.05, cache_write: 1.25, tiers: [{ tier: { type: 'context', size: 272000 }, input: 2, output: 7.5, cache_read: 0.1, cache_write: 2.5 }] } } } };
  data.liteLlm['gpt-6.1-terra'] = { litellm_provider: 'openai', mode: 'chat', cache_creation_input_token_cost_above_12hr: 2.5e-6, cache_creation_input_token_cost_above_12hr_above_272k_tokens: 5e-6 };
  syncModelPricing({ ...f, ...data, now: NOW });
  const rules = JSON.parse(fs.readFileSync(path.join(f.repoRoot, 'model-pricing/catalog/v1/catalog.json'))).rules.find(r => r.upstream_model_id === 'gpt-6.1-terra').rules;
  assert.ok(rules.some(r => r.when.cache_write_ttl_seconds === 43200 && !r.when.input_tokens && r.overrides.cache_write_token_unit_price === '2.5'));
  assert.ok(rules.some(r => r.when.cache_write_ttl_seconds === 43200 && r.when.input_tokens?.value === 272000 && r.overrides.cache_write_token_unit_price === '5'));
});

test('removes previously synchronized TTL conditions when upstream withdraws them, preserving manual conditions', t => {
  const f = fixture(t);
  const data = upstream();
  data.liteLlm['test-model'].cache_creation_input_token_cost_above_12hr = 8e-6;
  syncModelPricing({ ...f, ...data, now: NOW });
  const first = JSON.parse(fs.readFileSync(f.sourcePath));
  assert.ok(first.rules.some(r => r.when.cache_write_ttl_seconds === 43200));
  delete data.liteLlm['test-model'].cache_creation_input_token_cost_above_12hr;
  assert.deepEqual(syncModelPricing({ ...f, ...data, now: NOW }).updated, ['anthropic/test-model']);
  const second = JSON.parse(fs.readFileSync(f.sourcePath));
  assert.ok(!second.rules.some(r => r.when.cache_write_ttl_seconds === 43200));
  assert.ok(second.rules.some(r => r.when.cache_write_ttl_seconds === 3600));
  assert.ok(second.rules.some(r => r.when.local_time_start === '01:00:00'));
  assert.notEqual(second.id, first.id);
});

test('a stable API alias can change version independently of rates and be replayed', t => {
  const f = fixture(t);
  const data = upstream();
  const model = data.modelsDev.anthropic.models['test-model'];
  model.name = 'First release';
  const run = () => syncModelPricing({ ...f, ...data, now: NOW });
  run();
  model.name = 'Second release';
  model.canonical_model_id = 'anthropic/test-2';
  const revision = run();
  assert.deepEqual(revision.metadata_updated, ['anthropic/test-model']);
  assert.deepEqual(revision.prices_updated, []);
  const current = JSON.parse(fs.readFileSync(f.sourcePath));
  assert.equal(current.extensions.upstream_model.canonical_model_id, model.canonical_model_id);
  assert.equal(current.upstream_model_id, 'test-model');
  assert.deepEqual(run().updated, []);
  model.cost.input++;
  assert.deepEqual(run().prices_updated, ['anthropic/test-model']);
});

test('DeepSeek off-peak windows yield weekday peaks and holiday exceptions, malformed data preserves last quote', t => {
  const f = fixture(t);
  const data = upstream();
  data.modelsDev.deepseek = { models: { 'deepseek-flash': { name: 'DeepSeek V4.1 Flash 1214', cost: { input: 0.15, output: 0.6, cache_read: 0.003 } } } };
  const off = { input_cost_per_token: 1.5e-7, output_cost_per_token: 6e-7, cache_read_input_token_cost: 3e-9,
    windows: [{ hours_utc: ['00:00-01:00', '04:00-06:00', '10:00-00:00'], weekdays: [1,2,3,4,5] }, { hours_utc: '00:00-00:00', weekdays: [6,7] }] };
  data.liteLlm['deepseek/deepseek-flash'] = { litellm_provider: 'deepseek', input_cost_per_token: 3e-7, output_cost_per_token: 1.2e-6, cache_read_input_token_cost: 6e-9, cache_creation_input_token_cost: 0, off_peak_pricing: off };
  const run = () => syncModelPricing({ ...f, ...data, now: '2026-12-28T00:00:00Z' });
  run();
  const file = path.join(f.repoRoot, 'model-pricing/@deepseek/deepseek-flash/pricing.json');
  const before = fs.readFileSync(file, 'utf8');
  const { rules, input_token_unit_price } = JSON.parse(before);
  assert.equal(input_token_unit_price, '0.15');
  assert.deepEqual(rules.slice(0,2).map(r => [r.when.weekday_mask, r.when.local_time_start, r.when.local_time_end, r.overrides.output_token_unit_price]), [[31,'01:00:00','04:00:00','1.2'],[31,'06:00:00','10:00:00','1.2']]);
  assert.ok(rules.some(r => r.when.effective_from === '2027-01-01T00:00:00Z' && r.overrides.output_token_unit_price === '0.6'));
  assert.deepEqual(run().updated, []);
  off.windows = [];
  assert.ok(run().skipped.some(s => s.reason === 'invalid-off-peak-pricing'));
  assert.equal(fs.readFileSync(file, 'utf8'), before);
});
