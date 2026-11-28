// Drive the upstream Canvas dock and verify the visible table or React workload.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function main() {
  const [profile, fixturePath] = process.argv.slice(2)
  let port
  for (let i = 0; i < 300 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(100) }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(10000)
  const workspace = page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit').first()
  await workspace.waitFor()
  const surface = JSON.parse(await fs.readFile(fixturePath, 'utf8'))
  await page.evaluate(s => localStorage.setItem('pi-desktop:canvas-state-v1',
    JSON.stringify({version:1, state:{surfaces:[s], activeSurfaceId:s.id, layoutMode:'single'}})), surface)
  await page.reload()
  await workspace.click()
  await page.waitForFunction(() => document.querySelector('.sidebar-project-hit[aria-current="location"]'))
  const input = createInterface({input:process.stdin})
  console.log('READY')
  for await (const command of input) {
    if (command !== 'CANVAS') continue
    const tab = page.locator('[data-panel-tab="canvas"] [role="tab"]').first()
    const tile = page.locator('.launchpad-tile').filter({hasText:'Canvas'}).first()
    if (await tile.isVisible()) await tile.click()
    else if (await tab.isVisible()) await tab.click()
    else {
      await page.keyboard.press('Meta+k')
      const dialog = page.getByRole('dialog')
      await dialog.getByRole('textbox').fill('Open Canvas panel')
      await dialog.getByText('Open Canvas panel', {exact:true}).click()
    }
    if (surface.kind === 'html') {
      const pane = page.locator('[data-canvas-surface-id="qa-prototype"]')
      const iframe = pane.frameLocator('iframe')
      const result = iframe.locator('#bench-button[data-verified="yes"]')
      try {
        await result.waitFor({state:'visible', timeout:8000})
        if (await result.textContent() !== 'count 1') throw new Error('Unexpected React state')
        console.log('RENDERED')
      } catch (cause) {
        const messages = await pane.innerText().catch(() => '')
        const body = await iframe.locator('body').innerText({timeout:1500}).catch(() => '')
        throw new Error('Prototype verification failed. Panel: ' + messages.slice(-900)
          + '; frame: ' + body.slice(-300), {cause})
      }
      return
    }
    const pane = page.locator('[data-canvas-surface-id="qa-table"] .uib-frame')
    const first = pane.locator('tbody tr:first-child td:first-child')
    async function verify(value) {
      await first.waitFor()
      await first.scrollIntoViewIfNeeded()
      await page.waitForFunction(value => {
        const el = document.querySelector('[data-canvas-surface-id="qa-table"] tbody tr:first-child td:first-child')
        if (el?.textContent !== value) return false
        const r = el.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && el.contains(document.elementFromPoint(r.x + r.width/2, r.y + r.height/2))
      }, value, {polling:40})
    }
    const numeric = pane.getByRole('button', {name:'Quantity'})
    await verify('PI_ROW_1009')
    await numeric.click()
    await verify('PI_ROW_0000')
    await numeric.click()
    await verify('PI_ROW_1999')
    await pane.getByRole('button', {name:'Next page'}).click()
    await verify('PI_ROW_1989')
    console.log('RENDERED')
    return
  }
}
main().then(() => process.exit(0)).catch(e => { console.error(e); process.exit(1) })
