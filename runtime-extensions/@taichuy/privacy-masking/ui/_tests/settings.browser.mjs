import assert from 'node:assert/strict';

export async function assertActiveTabIndicator(page) {
  await page.waitForFunction(() => {
    const panel = document.querySelector('[data-testid="privacy-masking-settings"]');
    const active = panel?.querySelector('[role="tab"][aria-selected="true"]');
    const indicator = panel?.querySelector('.ant-tabs-ink-bar');
    if (!active || !indicator) return false;
    const tab = active.getBoundingClientRect();
    const line = indicator.getBoundingClientRect();
    // Wait through native Tabs animation and allow subpixel rounding.
    return line.width > 0 && Math.abs(line.left - tab.left) <= 1 && Math.abs(line.right - tab.right) <= 1;
  }, null, { timeout: 5000 });
}

async function closeDrawer(page) {
  await page.keyboard.press('Escape');
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
}

/** Consumer browser smoke for all three tabs, the tabs' ink bar, and the rule drawers. */
export async function exercisePrivacyMaskingSettings(page) {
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
  await page.getByTestId('privacy-tab-subjects').waitFor();
  await assertActiveTabIndicator(page);

  await page.getByRole('tab', { name: /脱敏日志|Masking Logs/ }).click();
  await page.getByTestId('privacy-tab-logs').waitFor();
  await assertActiveTabIndicator(page);
}
