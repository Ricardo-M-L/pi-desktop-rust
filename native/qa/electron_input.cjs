// Exercise the unmodified upstream composer through Playwright. The controller
// runs outside the measured Electron process tree.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline/promises')
const { chromium } = require('playwright')

async function main() {
  const profile = process.argv[2]
  const deadline = Date.now() + 45000
  let port
  while (!port && Date.now() < deadline) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(70) }
  }
  if (!port) throw new Error('No debugging port for the isolated Electron test instance')
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  const makeSession = page.locator('button[aria-label="New session"]').first()
  await makeSession.click({ timeout: 30000 })
  const editor = page.locator('[contenteditable="true"]').last()
  await editor.waitFor()
  await editor.click()
  const reader = createInterface({ input: process.stdin })
  process.stdout.write('READY\n')
  for await (const text of reader) {
    await page.keyboard.insertText(text)
    await page.keyboard.press('Enter')
    break
  }
  await page.getByText('Read PI_NATIVE_FILE_41', { exact: false }).last().waitFor({ timeout: 35000 })
  process.stdout.write('RENDERED\n')
  process.exit(0)
}
main().catch(error => { console.error(error); process.exitCode = 1 })
