import assert from 'node:assert/strict';

const apiRoot = '/api/console/managed-services/privacy-masking/';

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
  const flow = { application_id: 'flow-candidate', name: 'Candidate flow', status: 'published' };
  const bindings = new Map();
  let revision = 0, publishedRevision = 0;
  const publication = () => ({ saved: revision > 0, pending: revision !== publishedRevision, revision, published_revision: publishedRevision });
  const save = () => {
    revision++;
    if (revision > 1) publishedRevision = revision;
    return publication();
  };
  await page.route(`**${apiRoot}**`, async (route) => {
    const request = route.request();
    const operation = new URL(request.url()).pathname.slice(apiRoot.length);
    const key = operation.startsWith('subjects/') && operation.slice('subjects/'.length);
    let data;
    if (key && request.method() === 'PUT') {
      const [subject_kind, subject_id] = key.split('/');
      const { create_only, ...patch } = request.postDataJSON();
      assert.equal(Boolean(create_only), !bindings.has(key), 'new subjects must not overwrite existing bindings');
      const binding = { binding_id: key, subject_kind, subject_id, ...bindings.get(key), ...patch };
      bindings.set(key, binding);
      return route.fulfill({ json: { data: { success: true, binding, publication: save() }, meta: {} } });
    }
    if (key && request.method() === 'DELETE') {
      bindings.delete(key);
      return route.fulfill({ json: { data: { success: true, publication: save() }, meta: {} } });
    }
    switch (`${request.method()} ${operation}`) {
      case 'GET state':
        data = { enabled: true, allowlist: [], rules: [rule], builtin_catalog: [], publication: publication() };
        break;
      case 'POST publication/retry':
        assert.equal(revision - publishedRevision, 1, 'retry must publish the edit already saved by the fixture');
        publishedRevision = revision;
        data = { publication: publication(), sync: { policy_version: 1, enabled_rule_count: 1, active_subject_count: bindings.size } };
        break;
      case 'GET subjects': {
        const candidates = new URL(request.url()).searchParams.get('view') === 'candidates';
        const models = fixtureModels.map((model) => ({
          ...model, status: 'active', enabled_model_ids: ['test-model'],
          binding: bindings.get(`model_provider_instance/${model.instance_id}`) ?? null,
        }));
        const flows = [{ ...flow, binding: bindings.get(`agent_flow/${flow.application_id}`) ?? null }];
        data = {
          model_provider_instances: models.filter(({ binding }) => !binding === candidates),
          agent_flows: flows.filter(({ binding }) => !binding === candidates),
        };
        break;
      }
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
  const panel = page.getByTestId('privacy-masking-settings');
  await panel.waitFor({ timeout: 15000 });
  await page.getByTestId('privacy-tab-rules').waitFor();
  assert.equal(await panel.locator('[role="tab"] .ant-badge').count(), 0, 'tabs must not render count badges');
  await assertActiveTabIndicator(page);

  await page.getByTestId('privacy-add-rule-btn').click();
  await page.getByRole('dialog').waitFor();
  await closeDrawer(page);
  await page.getByRole('button', { name: /^(白名单|Allowlist)(\s*\(\d+\))?$/ }).click();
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
    const empty = subjects.getByText(/暂无脱敏主体绑定|No masking subject bindings/);
    const add = subjects.getByRole('button', { name: /新建主体|Add Masking Subject/ });
    const typeFilter = subjects.getByRole('combobox', { name: /主体类型|Subject Kind/ });
    await typeFilter.waitFor();
    const columns = subjects.getByRole('button', { name: /列设置|Columns/ });
    const [filterBox, columnsBox] = await Promise.all([typeFilter.boundingBox(), columns.boundingBox()]);
    assert.ok(filterBox && columnsBox && Math.abs(filterBox.y - columnsBox.y) < 10 && columnsBox.x > filterBox.x,
      'subject kind filter sits beside column settings');
    const dialog = page.getByRole('dialog');
    const pick = dialog.getByRole('combobox', { name: /选择主体|Select Subject/ });
    const save = dialog.getByRole('button', { name: /保存并同步|Save/ });
    await empty.waitFor();
    await add.click();
    await pick.fill('Same-label');
    await page.getByRole('option', { name: /Same-label model/ }).waitFor({ state: 'attached' });
    await pick.press('Enter');
    const waitForOperation = (method, operation) => page.waitForResponse((response) => (
      response.request().method() === method && new URL(response.url()).pathname === `${apiRoot}${operation}`
    ));
    const [saveResponse] = await Promise.all([
      waitForOperation('PUT', 'subjects/model_provider_instance/same-label'),
      save.click(),
    ]);
    assert.ok(saveResponse.ok());
    const pendingPublication = (await saveResponse.json()).data.publication;
    assert.deepEqual(pendingPublication, { saved: true, pending: true, revision: 1, published_revision: 0 });
    await dialog.waitFor({ state: 'hidden' });
    const status = panel.getByRole('status').filter({ hasText: /已保存，未生效|Saved, not yet applied/ });
    const syncText = /已生效|Applied/;
    const successMessages = page.locator('[class*="-message-success"]');
    const toast = successMessages.filter({ hasText: syncText });
    const retry = panel.getByRole('button', { name: /重试发布|Retry publication/ });
    await status.waitFor();
    await retry.waitFor();
    assert.equal(await successMessages.count(), 0, 'a saved but unpublished edit must not show a success toast');
    await subjects.getByRole('row').filter({ hasText: 'Same-label model' }).waitFor();

    const [stateResponse] = await Promise.all([
      waitForOperation('GET', 'state'),
      page.reload({ waitUntil: 'domcontentloaded' }),
    ]);
    assert.ok(stateResponse.ok());
    assert.deepEqual((await stateResponse.json()).data.publication, pendingPublication);
    await status.waitFor();
    await page.getByRole('tab', { name: /脱敏主体|Masking Subjects/ }).click();
    await subjects.getByRole('row').filter({ hasText: 'Same-label model' }).waitFor();

    const [retryResponse] = await Promise.all([
      waitForOperation('POST', 'publication/retry'),
      retry.click(),
    ]);
    assert.ok(retryResponse.ok());
    assert.deepEqual(retryResponse.request().postDataJSON(), {});
    assert.deepEqual((await retryResponse.json()).data.publication, {
      saved: true, pending: false,
      revision: pendingPublication.revision, published_revision: pendingPublication.revision,
    });
    await status.waitFor({ state: 'hidden' });
    await retry.waitFor({ state: 'hidden' });
    await toast.waitFor();
    assert.equal(await panel.getByRole('alert').filter({ hasText: syncText }).count(), 0);
    await toast.waitFor({ state: 'hidden' });
    const row = subjects.getByRole('row').filter({ hasText: 'Same-label model' });
    await row.getByText('openai_compatible', { exact: true }).waitFor();
    const enabled = row.getByRole('switch').first();
    await enabled.click();
    await row.getByRole('switch', { checked: false }).waitFor();

    await add.click();
    await pick.fill('Same-label');
    await page.getByText(/没有可添加的主体|No subjects available to add/).waitFor();
    await dialog.getByRole("button", { name: /^(Close|关闭)$/i }).click();
    await dialog.waitFor({ state: "hidden" });
    await row.getByRole('button', { name: /配置|Configure/ }).click();
    await dialog.getByRole('button', { name: /清除绑定|Clear Binding/ }).click();
    const confirm = page.getByRole('button', { name: /^(确\s*定|OK)$/ }).last();
    await confirm.click();
    await dialog.waitFor({ state: 'hidden' });
    await empty.waitFor();
    await add.click();
    await pick.fill('Same-label');
    await page.getByRole('option', { name: /Same-label model/ }).waitFor({ state: 'attached' });
    await pick.fill('Candidate flow');
    await page.getByRole('option', { name: /Candidate flow/ }).waitFor({ state: 'attached' });
    await pick.press('Enter');
    await save.click();
    await dialog.waitFor({ state: 'hidden' });
    await subjects.getByRole('row').filter({ hasText: 'Candidate flow' }).waitFor();
    await add.click();
    await pick.fill('Same-label');
    await page.getByRole('option', { name: /Same-label model/ }).waitFor({ state: 'attached' });
    await pick.press('Enter');
    await save.click();
    await dialog.waitFor({ state: 'hidden' });
    const flowRow = subjects.getByRole('row').filter({ hasText: 'Candidate flow' });
    const table = subjects.getByRole('table');
    await table.getByRole('row').filter({ hasText: 'Same-label model' }).waitFor();
    await flowRow.waitFor();
    assert.equal(await table.count(), 1);
    const chooseType = async (label) => {
      await typeFilter.click();
      await page.locator('[class*="-select-item-option-content"]').getByText(label, { exact: true }).click();
    };
    await chooseType(/^(模型实例|Model Instances)$/);
    await flowRow.waitFor({ state: 'hidden' });
    await row.waitFor();
    await chooseType(/^(主体类型：全部|Subject Kind：All)$/);
    await flowRow.waitFor();
    await row.waitFor();
  }

  await page.getByRole('tab', { name: /脱敏日志|Masking Logs/ }).click();
  const logs = page.getByTestId('privacy-tab-logs');
  await logs.waitFor();
  await assertActiveTabIndicator(page);
  if (withFixture) {
    await logs.getByText(fixtureModels[0].display_name, { exact: true }).waitFor();
    assert.equal(await logs.getByText('API_KEY', { exact: true }).count(), 2);
    await logs.getByRole('button', { name: /^(详情|Details)$/ }).first().click();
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
