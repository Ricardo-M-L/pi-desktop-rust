// Drive the reference composer's ordinary keyboard path in its visible Electron window.
const fs = require('node:fs/promises')
const path = require('node:path')
const { createInterface } = require('node:readline')
const { setTimeout: delay } = require('node:timers/promises')
const { chromium } = require('playwright')

async function main() {
  const [profile, prompt, reply] = process.argv.slice(2)
  let port
  for (let i = 0; i < 240 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(75) }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  try {
    const context = browser.contexts()[0]
    const page = context.pages()[0] || await context.waitForEvent('page')
    page.setDefaultTimeout(12000)
    const project = page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit').first()
    await project.click()
    await page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit[aria-current="location"]').waitFor()
    const editor = page.locator('[contenteditable="true"]').last()
    await editor.click()
    const input = createInterface({input:process.stdin})
    console.log('READY')
    for await (const command of input) {
      if (command !== 'SEND') continue
      await page.keyboard.insertText(prompt)
      await editor.press('Enter')
      const result = page.getByText(reply, {exact:true}).last()
      await result.waitFor({state:'visible'})
      await page.waitForFunction(text => Array.from(document.querySelectorAll('p,span,div')).some(el => {
        if (el.children.length || el.textContent !== text) return false
        const r = el.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight
      }), reply)
      console.log('VISIBLE')
    }
  } finally {
    await browser.close()
  }
}
main().catch(error => { console.error(error); process.exitCode = 1 })
