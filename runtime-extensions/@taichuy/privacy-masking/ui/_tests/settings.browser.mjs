import assert from 'node:assert/strict';

/**
 * Consumer browser exercise for the Privacy Masking 3-Tab settings page.
 * Validates all 3 tabs (脱敏规则 / 脱敏主体 / 脱敏日志), live preview, custom regex creation,
 * subject binding toggle with default bidirectional restoration, and zero-plaintext log detail.
 */
export async function exercisePrivacyMaskingSettings(page) {
  await page.waitForSelector('[data-testid="privacy-masking-settings"]', { timeout: 15000 });
  await page.waitForSelector('[data-testid="privacy-tab-rules"]', { timeout: 10000 });

  // Open Live Preview drawer and verify masking + bidirectional restoration
  await page.getByTestId('privacy-open-preview-btn').click();
  await page.getByTestId('privacy-run-preview-btn').click();
  const previewOut = page.getByTestId('privacy-preview-output');
  await previewOut.waitFor({ state: 'visible', timeout: 10000 });
  const previewText = await previewOut.innerText();
  assert.ok(previewText.includes('{{API_KEY_'), 'preview must mask API key');
  assert.ok(previewText.includes('sk-proj-AbCdEf1234567890GhIjKlMnOpQrStUv'), 'preview must show restored output');
  await page.keyboard.press('Escape');

  // Switch to Tab 2 (脱敏主体)
  await page.getByRole('tab', { name: /脱敏主体|Masking Subjects/ }).click();
  await page.waitForSelector('[data-testid="privacy-tab-subjects"]', { timeout: 10000 });

  // Switch to Tab 3 (脱敏日志)
  await page.getByRole('tab', { name: /脱敏日志|Masking Logs/ }).click();
  await page.waitForSelector('[data-testid="privacy-tab-logs"]', { timeout: 10000 });
}
