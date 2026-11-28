// Start from a settled workspace. The measured interval includes enabling the panel,
// opening the first browser view, and navigating to both loopback documents.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function run() {
  const profile = process.argv[2]
  let port
  for (let attempt = 0; attempt < 300 && !port; attempt++) {
    try {
      port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0]
    } catch {
      await delay(100)
    }
  }
  if (!port) throw new Error('Missing debugging port for the isolated reference app')
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
  const input = page.getByRole('combobox', { name: /Address bar|地址栏/ })
  console.log('APP_READY')
  for await (const command of createInterface({ input: process.stdin })) {
    if (command === 'OPEN') {
      await page.evaluate(() => {
        const store = window.__piE2E.useUIStore
        store.setState({
          rightPanelPrefs: { ...store.getState().rightPanelPrefs, browser: true },
          activePanel: 'browser',
          rightPanelCollapsed: false,
          rightPanelExpandedOnNarrow: true,
          rightPanelWidth: 560,
        })
      })
      await input.waitFor({ timeout: 15000 })
      console.log('PANEL_READY')
      continue
    }
    await input.click()
    await input.press('Meta+A')
    await input.fill(command)
    if (await input.inputValue() !== command) throw new Error('Address edit did not match the requested local URL')
    await input.press('Enter')
  }
}
run().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
