import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('HTTP import contract admits explicit builtin overrides without opening arbitrary fields', () => {
  const manifest = readFileSync(new URL('../manifest.yaml', import.meta.url), 'utf8');
  const operation = manifest.split('path: /api/console/managed-services/privacy-masking/policy/import\n')[1]?.split('\n    - interface_id:')[0];
  assert.ok(operation, 'policy import operation must be declared');
  const schema = JSON.parse(operation.split('\n').find((line) => line.trim().startsWith('input_schema:')).split('input_schema:')[1]);
  const body = schema.properties.body;
  assert.deepEqual(body.properties.builtin_override_ids, { type: 'array', items: { type: 'string' } });
  assert.equal(body.additionalProperties, false);
  assert.deepEqual(body.required, ['workspace_id', 'policy']);
});
