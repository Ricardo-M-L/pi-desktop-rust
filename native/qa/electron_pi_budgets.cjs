// Drive the original React controls in an isolated English-language Electron profile.
const fs = require('node:fs/promises')
const path = require('node:path')
const { createInterface } = require('node:readline')
const { setTimeout: delay } = require('node:timers/promises')
const { chromium } = require('playwright')

const levels = ['minimal', 'low', 'medium', 'high']

async function editBudgets(page, values) {
  await page.getByRole('button', { name: 'Settings', exact: true }).first().click()
  const navigation = page.getByRole('navigation', { name: 'Settings' })
  await navigation.getByRole('button', { name: 'Runtime', exact: true }).click()
  for (const level of levels) {
    const setting = page.getByRole('textbox', { name: 'thinkingBudgets.' + level, exact: true })
    await setting.fill(String(values[level]))
    await setting.press('Tab')
  }
  const save = page.getByRole('button', { name: 'Save', exact: true })
  await save.click()
}

async function connect(profile) {
  const deadline = Date.now() + 30000
  let port
  while (Date.now() < deadline) {
    try {
      port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0]
    } catch (error) {
      if (error.code !== 'ENOENT') throw error
    }
    if (port) break
    await delay(100)
  }
  if (!/^\d+$/.test(port || '')) throw new Error('Isolated Electron did not expose a local debug port')
  return chromium.connectOverCDP('http://127.0.0.1:' + port)
}

async function main() {
  const [profile, budgetJson] = process.argv.slice(2)
  const values = JSON.parse(budgetJson)
  if (!levels.every(level => Number.isSafeInteger(values[level]) && values[level] >= 0)) {
    throw new Error('The driver requires one non-negative integer per thinking level')
  }
  const browser = await connect(profile)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(12000)
  await page.getByRole('button', { name: 'Settings', exact: true }).first().waitFor({ state: 'visible' })
  const commands = createInterface({ input: process.stdin })
  console.log('READY')
  try {
    for await (const command of commands) {
      if (command !== 'EDIT') continue
      await editBudgets(page, values)
      console.log('APPLIED')
      return
    }
    throw new Error('Input ended before EDIT')
  } finally {
    commands.close()
  }
}

module.exports = { editBudgets }
if (require.main === module) {
  main().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
}
