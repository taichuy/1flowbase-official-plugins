import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = file => readFileSync(new URL(`../${file}`, import.meta.url), 'utf8');
test('manifest and network descriptor agree on the SDK transport and unchanged egress ABI', () => {
  for (const file of ['manifest.yaml', 'provider/clash-proxy.yaml']) {
    assert.match(read(file), /^ *protocol: stdio_json_multiplex_v1$/m);
    assert.match(read(file), /^contract_version: 1flowbase.network_egress_provider\/v1$/m);
  }
  assert.match(read('src/main.rs'), /--network-egress-config-file/);
  assert.match(read('Cargo.toml'), /^runtime-extension-sdk = /m);
  const lib = read('src/lib.rs');
  assert.match(lib, /runtime_extension_sdk::serve\(/);
  assert.doesNotMatch(lib, /std::io::std(in|out)\(|BufReader/);
});
