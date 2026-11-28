// Exercise the upstream Settings UI using a temporary, credential-free profile.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function main() {
  const profile = process.argv[2]
  let port
  for (let i = 0; i < 300 && !port; i++) {
    try {
      port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0]
    } catch {
      await delay(100)
    }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(8000)
  const open = page.getByRole('button', { name: 'Settings', exact: true }).first()
  await open.waitFor()
  const input = createInterface({ input: process.stdin })
  console.log('READY')
  for await (const command of input) {
    if (command !== 'EDIT') continue
    await open.click()
    await page.getByText('Models', { exact: true }).first().click()
    const name = page.getByTestId('provider-name-input-qa-alpha')
    await name.fill('Renamed QA Alpha')
    const entry = page.locator('.settings-model-entry').filter({ has: page.getByText('qa-model', { exact: true }) })
    await entry.getByText('qa-model', { exact: true }).click()
    for (const [key, value] of [['contextWindow','65536'], ['maxTokens','8192']]) {
      const field = entry.getByLabel(key, { exact: true })
      await field.fill(value)
      await field.blur()
    }
    await page.getByRole('button', { name: 'Save', exact: true }).click()
    console.log('APPLIED')
    return
  }
}
main().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
