// The upstream paste handler consumes this in-memory ClipboardEvent. It never uses a system paste shortcut.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function main() {
  const [profile, fixture, caption, reply] = process.argv.slice(2)
  let port
  for (let i = 0; i < 300 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(100) }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(12000)
  await page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit').first().click()
  await page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit[aria-current="location"]').waitFor()
  const editor = page.locator('[contenteditable="true"]').last()
  await editor.click()
  const data = await page.evaluateHandle(({ html, caption }) => {
    const clipboard = new DataTransfer()
    clipboard.setData('text/html', html)
    clipboard.setData('text/plain', caption)
    return clipboard
  }, { html: await fs.readFile(fixture, 'utf8'), caption })
  const commands = createInterface({ input: process.stdin })
  console.log('READY')
  for await (const command of commands) {
    if (command !== 'PASTE') continue
    await editor.evaluate((el, clipboardData) => {
      const event = new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData })
      el.dispatchEvent(event)
      if (!event.defaultPrevented) throw new Error('The upstream paste handler did not consume the fixture')
    }, data)
    await data.dispose()
    await page.waitForFunction(caption => {
      const editor = document.activeElement
      return editor?.isContentEditable && editor.textContent.includes(caption)
        && editor.querySelector('[data-attachment-kind="image"][data-attachment-path]')
    }, caption, { polling: 40 })
    await editor.press('Enter')
    const result = page.getByText(reply, { exact: true }).last()
    await result.waitFor()
    await page.waitForFunction(reply => {
      const text = [...document.querySelectorAll('p, span, div')].find(el => !el.children.length && el.textContent === reply)
      if (!text) return false
      const r = text.getBoundingClientRect()
      return r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight
        && r.right > 0 && r.left < innerWidth
    }, reply, { polling: 40 })
    console.log('RENDERED')
    return
  }
}
main().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
