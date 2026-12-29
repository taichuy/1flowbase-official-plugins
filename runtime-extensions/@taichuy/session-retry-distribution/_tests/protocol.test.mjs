import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = file => readFileSync(new URL(`../${file}`, import.meta.url), 'utf8');
test('affinity uses the multiplex emitter, not an uncorrelated stdio exchange', () => {
  const manifest = read('manifest.yaml');
  assert.match(manifest, /^  protocol: stdio_json_multiplex_v1$/m);
  assert.match(manifest, /capabilities: \[runtime_host_call\/v1\]/);
  assert.match(manifest, /rule_version: 1\.0\.0/);
  assert.match(read('Cargo.toml'), /^runtime-extension-sdk = /m);
  const main = read('src/main.rs');
  assert.match(main, /runtime_extension_sdk::serve\(/);
  assert.match(main, /\.plugin_data\(/);
  assert.doesNotMatch(main, /HostFrame|host_result|\.callback\(|\.read_line\(|io::stdin/);
});
