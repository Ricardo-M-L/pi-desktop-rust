// Use the upstream application's user-facing review controls. CDP stays in the sibling driver.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function openWorkspace(profile) {
  let port
  for (let i = 0; i < 300 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(100) }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(7000)
  const workspace = page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit').first()
  await workspace.click()
  await page.waitForFunction(() => document.querySelector('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit[aria-current="location"]'),
    undefined, { polling: 80, timeout: 12000 })
  return page
}

async function openGitReview(page) {
  const tab = page.locator('[data-panel-tab="review"] [role="tab"]').first()
  const tile = page.locator('.launchpad-tile').filter({ hasText: 'Review' }).first()
  if (await tile.isVisible()) {
    await tile.click()
  } else if (await tab.isVisible()) {
    if ((await tab.getAttribute('aria-selected')) !== 'true') await tab.click()
  } else {
    await page.keyboard.press('Meta+k')
    const palette = page.getByRole('dialog')
    await palette.getByRole('textbox').fill('Open Review panel')
    await palette.getByText('Open Review panel', { exact: true }).click()
  }
  await page.getByRole('button', { name: 'Git workspace', exact: true }).click()
}

async function main() {
  const page = await openWorkspace(process.argv[2])
  const input = createInterface({ input: process.stdin })
  console.log('READY')
  for await (const command of input) {
    if (command !== 'REVIEW') continue
    await openGitReview(page)
    async function openTarget(groupName) {
      const group = page.locator('.review-group').filter({
        has: page.locator('.review-group-header').getByText(groupName, { exact: true }),
      })
      const row = group.locator('.review-file-row[title="00-review-target.txt"]')
      await row.waitFor()
      if (await row.getAttribute('aria-expanded') !== 'true') await row.click()
      // The marker must be painted in the viewport. DOM presence alone includes collapsed/offscreen rows.
      const marker = group.getByText('PI_STAGE_A', { exact: true })
      await marker.scrollIntoViewIfNeeded()
      await page.waitForFunction(groupName => {
        const groups = [...document.querySelectorAll('.review-group')]
        const g = groups.find(el => el.querySelector('.review-group-header span')?.textContent === groupName)
        const m = [...(g?.querySelectorAll('span') || [])].find(el => el.textContent === 'PI_STAGE_A')
        if (!m) return false
        const b = m.getBoundingClientRect()
        if (b.width <= 0 || b.height <= 0) return false
        return m.contains(document.elementFromPoint(b.left + Math.min(b.width / 2, 16), b.top + b.height / 2))
      }, groupName, { polling: 80, timeout: 7000 })
      return group
    }
    const unstaged = await openTarget('Unstaged')
    await unstaged.getByRole('button', { name: 'Stage this hunk' }).first().click()
    await openTarget('Staged')
    console.log('RENDERED')
    return
  }
}
module.exports = { openWorkspace, openGitReview }
if (require.main === module) {
  main().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
}
