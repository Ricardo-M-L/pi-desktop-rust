// Drive the unmodified Electron UI and acknowledge a query only after its rows update.
const fs = require('node:fs/promises')
const path = require('node:path')
const {createInterface} = require('node:readline')
const {setTimeout: delay} = require('node:timers/promises')
const {chromium} = require('playwright')

async function main() {
  const [profile, expected] = process.argv.slice(2)
  let port
  for (let i = 0; i < 200 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(75) }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  try {
    const context = browser.contexts()[0]
    const page = context.pages()[0] || await context.waitForEvent('page')
    page.setDefaultTimeout(10000)
    await page.getByRole('button', {name:'Settings', exact:true}).first().click()
    await page.getByRole('navigation', {name:'Settings'}).getByRole('button', {name:'Skills', exact:true}).click()
    const field = page.getByPlaceholder('Search name, description, command, or path')
    const countRows = count => page.waitForFunction(
      expected => document.querySelectorAll('.settings-skill-row').length === expected, count)
    await countRows(Number(expected))
    await field.focus()
    const input = createInterface({input:process.stdin})
    console.log('READY')
    for await (const line of input) {
      const {query, count} = JSON.parse(line)
      await field.fill(query)
      await countRows(count)
      console.log('VISIBLE')
    }
  } finally {
    await browser.close()
  }
}
main().catch(error => {console.error(error); process.exitCode=1})
