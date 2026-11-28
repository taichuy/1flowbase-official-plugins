import assert from 'node:assert/strict';

const fixtureModels = [
  {
    instance_id: 'same-label', display_name: 'Same-label model',
    provider_code: 'openai_compatible', protocol: 'openai_compatible',
  },
  {
    instance_id: 'case-variant', display_name: 'Case-variant model',
    provider_code: 'openai_compatible', protocol: 'OpenAI_Compatible',
  },
  {
    instance_id: 'distinct-labels', display_name: 'Distinct-label model',
    provider_code: 'openai', protocol: 'openai_chat_completions',
  },
];

async function installSettingsFixture(page) {
  const rule = { rule_id: 'builtin.api_key_prefixed', name: 'API key', kind: 'builtin', placeholder_kind: 'API_KEY', enabled: true, priority: 1 };
  const matches = ['{{API_KEY_12345678}}', '{{API_KEY_abcdef12}}'].map((placeholder) => ({
    rule_id: rule.rule_id, rule_name: rule.name, placeholder_kind: rule.placeholder_kind,
    placeholder, original_len: 40, prefix_hint: '', hit_count: 1, restored_count: 1,
    masked_snippet: `Masked: ${placeholder}`,
  }));
  const apiRoot = '/api/console/managed-services/privacy-masking/';
  await page.route(`**${apiRoot}**`, async (route) => {
    const request = route.request();
    const operation = new URL(request.url()).pathname.slice(apiRoot.length);
    let data;
    switch (`${request.method()} ${operation}`) {
      case 'GET state':
        data = { enabled: true, allowlist: [], rules: [rule], builtin_catalog: [] };
        break;
      case 'GET subjects':
        data = { model_provider_instances: fixtureModels.map((model) => ({
          ...model, status: 'active', enabled_model_ids: ['test-model'], binding: null,
        })), agent_flows: [] };
        break;
      case 'POST preview': {
        const { text } = request.postDataJSON();
        data = {
          masked_text: text.replace(/sk-proj-AbCdEf1234567890GhIjKlMnOpQrStUv/, matches[0].placeholder),
          restored_text: text, total_hits: 1, hits: [matches[0]],
        };
        break;
      }
      case 'POST logs/query':
        data = { items: [{
          log_id: 'test-log', workspace_id: 'test-workspace', subject_kind: 'model_provider_instance',
          subject_id: fixtureModels[0].instance_id, subject_name: fixtureModels[0].display_name,
          model_id: 'test-model', protocol: fixtureModels[0].protocol, restore_enabled: true,
          hit_count: 2, restored_count: 2, matched_rules: matches, created_at: '2026-11-28T00:00:00Z',
        }], next_cursor: null };
        break;
      default:
        await route.fulfill({ status: 404, json: { data: { success: false, error: { code: 'unexpected_fixture_request' } }, meta: {} } });
        return;
    }
    await route.fulfill({ json: { data: { success: true, ...data }, meta: {} } });
  });
}

export async function assertActiveTabIndicator(page) {
  const panel = page.getByTestId('privacy-masking-settings');
  const active = panel.locator('[role="tab"][aria-selected="true"]');
  const indicator = panel.locator('.ant-tabs-ink-bar');
  await active.waitFor({ state: 'visible', timeout: 5000 });
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    const [tab, line] = await Promise.all([active.boundingBox(), indicator.boundingBox()]);
    // Wait through native Tabs animation and allow subpixel rounding; locator pierces host Shadow DOM.
    if (tab && line && line.width > 0 && Math.abs(line.x - tab.x) <= 1 && Math.abs((line.x + line.width) - (tab.x + tab.width)) <= 1) {
      return;
    }
    await page.waitForTimeout(50);
  }
  throw new Error('Active tab indicator did not align with selected tab within 5000ms');
}

async function closeDrawer(page) {
  await page.keyboard.press('Escape');
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
}

async function exerciseSettingsTabs(page, withFixture) {
  await page.getByTestId('privacy-masking-settings').waitFor({ timeout: 15000 });
  await page.getByTestId('privacy-tab-rules').waitFor();
  await assertActiveTabIndicator(page);

  await page.getByTestId('privacy-add-rule-btn').click();
  await page.getByRole('dialog').waitFor();
  await closeDrawer(page);
  await page.getByRole('button', { name: /^(白名单设置|Allowlist)\s*\(/ }).click();
  await page.getByRole('dialog').waitFor();
  await closeDrawer(page);

  await page.getByTestId('privacy-open-preview-btn').click();
  await page.getByTestId('privacy-run-preview-btn').click();
  const previewOut = page.getByTestId('privacy-preview-output');
  await previewOut.waitFor({ state: 'visible', timeout: 10000 });
  const previewText = await previewOut.innerText();
  assert.ok(previewText.includes('{{API_KEY_'), 'preview must mask API key');
  assert.ok(previewText.includes('sk-proj-AbCdEf1234567890GhIjKlMnOpQrStUv'), 'preview must show restored output');
  await closeDrawer(page);

  await page.getByRole('tab', { name: /脱敏主体|Masking Subjects/ }).click();
  const subjects = page.getByTestId('privacy-tab-subjects');
  await subjects.waitFor();
  await assertActiveTabIndicator(page);
  if (withFixture) {
    for (const [name, expected] of [
      ['Same-label model', ['openai_compatible']],
      ['Case-variant model', ['openai_compatible']],
      ['Distinct-label model', ['openai', 'openai_chat_completions']],
    ]) {
      const row = subjects.getByRole('row').filter({ hasText: name });
      await row.waitFor();
      const badges = row.getByRole('cell').filter({ hasText: name }).locator('.ant-tag');
      assert.deepEqual(await badges.allTextContents(), expected, name);
    }
  }

  await page.getByRole('tab', { name: /脱敏日志|Masking Logs/ }).click();
  const logs = page.getByTestId('privacy-tab-logs');
  await logs.waitFor();
  await assertActiveTabIndicator(page);
  if (withFixture) {
    const row = logs.getByRole('row').filter({ hasText: fixtureModels[0].display_name });
    await row.waitFor();
    assert.equal(await row.getByText('API_KEY', { exact: true }).count(), 2);
    await row.getByRole('button', { name: /^(详情|Details)$/ }).click();
    await page.getByRole('dialog').getByText('{{API_KEY_abcdef12}}', { exact: true }).waitFor();
    await closeDrawer(page);
  }
}

/** Exercise all three tabs; pass fixtureUrl to use deterministic managed-service responses. */
export async function exercisePrivacyMaskingSettings(page, { fixtureUrl } = {}) {
  const consoleErrors = [], pageErrors = [];
  const onConsole = (message) => { if (message.type() === 'error') consoleErrors.push(message.text()); };
  const onPageError = (error) => pageErrors.push(error.message);
  page.on('console', onConsole);
  page.on('pageerror', onPageError);
  try {
    if (fixtureUrl) {
      await installSettingsFixture(page);
      await page.goto(fixtureUrl);
    }
    await exerciseSettingsTabs(page, Boolean(fixtureUrl));
  } finally {
    page.off('console', onConsole);
    page.off('pageerror', onPageError);
    assert.deepEqual({ consoleErrors, pageErrors }, { consoleErrors: [], pageErrors: [] });
  }
}
