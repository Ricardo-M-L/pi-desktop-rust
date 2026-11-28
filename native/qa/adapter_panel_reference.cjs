// Drive the unmodified reference renderer in a disposable project.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function main() {
  const profile = process.argv[2]
  let port
  for (let i = 0; i < 300 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(100) }
  }
  if (!port) throw Error('The reference window did not publish its local debug port')
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(10000)
  page.on('pageerror', error => console.error('Renderer error:', error.message))
  const button = name => page.getByRole('button', { name, exact: true }).first()
  await button('Settings').waitFor()
  const project = path.resolve(profile, '../project')
  await page.getByText(path.basename(project), { exact: true }).first().click()
  const launchpad = page.locator('[data-pi-slot="right-dock-launchpad"]')
  if (await button('Expand right panel').isVisible()) await button('Expand right panel').click()
  if (!(await launchpad.isVisible())) await button('New tab').click()
  await launchpad.waitFor()
  const search = launchpad.locator('input')
  await search.fill('QA-Board')
  const board = launchpad.getByRole('button', { name: /QA-Board/ })
  try { await board.click() } catch (error) {
    const state = await page.evaluate(async (project) => {
      const panels = await window.piDesktop.invoke('ipc:rightPanels.catalog', {workspaceId: project})
      const definitions = await window.piDesktop.invoke('ipc:adapters.json.catalog', {workspaceId: project})
      return { ids: panels.catalog.map(item => item.id), errors: definitions.errors, prefs: panels.prefs }
    }, project)
    throw Error('Missing project panel in launcher: ' + JSON.stringify(state) + ' / ' + (await page.locator('body').innerText()).slice(0, 1400) + ' / ' + error.message)
  }
  const rows = page.getByRole('listitem').filter({hasText:'Initial marker'})
  await rows.first().waitFor()
  if (await rows.count() !== 500) throw Error('Expected precisely the first 500 projected items')
  const input = createInterface({input:process.stdin})
  console.log('READY')
  for await (const command of input) {
    if (command !== 'REFRESH') continue
    await button('Refresh').click()
    await page.getByText('Changed marker 0',{exact:true}).waitFor()
    console.log('REFRESHED')
    break
  }
}
main().then(()=>process.exit(0)).catch(error=> {console.error(error);process.exit(1)})
