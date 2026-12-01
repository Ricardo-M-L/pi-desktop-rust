// Exercise the upstream UI with actual pointer and keyboard input. The controller
// is a sibling process outside both measured application trees.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline/promises')
const { chromium } = require('playwright')

async function main() {
  const [profile, scenario = 'turn', stylesheet] = process.argv.slice(2)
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
  if (scenario === 'mobile-turn') {
    const [project, port, link] = process.argv.slice(4)
    await page.waitForFunction(() => typeof window.piDesktop?.invoke === 'function')
    const pairing = await page.evaluate(async ({ project, port }) => {
      const invoke = (name, value) => window.piDesktop.invoke('ipc:remote.' + name, value)
      await invoke('setPort', { port: Number(port) })
      await invoke('setProjects', { projects: [project] })
      const status = await invoke('setEnabled', { enabled: true })
      if (!status.listening || !status.pairing?.link) throw new Error('Pairing unavailable')
      return status.pairing.link
    }, { project, port })
    await fs.writeFile(link, pairing, {mode: 0o600})
    await browser.close()
    return
  }
  if (stylesheet) {
    const css = (await fs.readFile(stylesheet, 'utf8')).trim()
    await page.waitForFunction(text => document.getElementById('pi-custom-snippets')?.textContent.includes(text), css)
  }
  if (scenario === 'history') {
    const entry = page.locator('[data-session-file]').filter({hasText: 'PI_HISTORY_0001'}).locator('button').first()
    const toggle = page.locator('.sidebar-project-row[data-workspace$="/project"] button[aria-expanded]').first()
    await toggle.waitFor({timeout:30000})
    if ((await toggle.getAttribute('aria-expanded')) === 'false') await toggle.click()
    await entry.waitFor({timeout:30000})
    const input = createInterface({input:process.stdin})
    process.stdout.write('READY\n')
    for await (const line of input) {if (line === 'HISTORY') break}
    await entry.click()
    const rail = page.locator('[data-timeline-scrubber]')
    const visible = (marker) => page.waitForFunction((target) => {
      const viewport = document.querySelector('.timeline-scroll-with-dock-pane')
      if (!viewport) return false
      const clip = viewport.getBoundingClientRect()
      return [...viewport.querySelectorAll('[data-item-id]')].some(node => {
        if (!node.textContent.includes(target)) return false
        const box = node.getBoundingClientRect()
        return box.bottom > clip.top && box.top < clip.bottom
      })
    }, marker, {timeout:35000})
    await visible('PI_HISTORY_1000')
    await rail.waitFor()
    const max = Number(await rail.getAttribute('aria-valuemax'))
    const initialTurn = 1001-max
    for (let turn = 999; turn >= 993; turn--) {
      const mark = await rail.locator('.timeline-scrubber-mark').nth(turn-initialTurn).boundingBox()
      const box = await rail.boundingBox()
      await page.mouse.click(box.x + box.width/2, mark.y+mark.height/2)
      const marker = 'PI_HISTORY_' + String(turn).padStart(4,'0')
      await visible(marker)
    }
    const b = await rail.boundingBox()
    await page.mouse.click(b.x + b.width/2, b.y+b.height-4)
    await visible('PI_HISTORY_1000')
    process.stdout.write('RENDERED\n')
    process.exit(0)
  }
  const makeSession = page.locator('button[aria-label="New session"]').first()
  await makeSession.click({ timeout: 30000 })
  const editor = page.locator('[contenteditable="true"]').last()
  await editor.waitFor()
  await editor.click()
  const reader = createInterface({ input: process.stdin })
  process.stdout.write('READY\n')
  for await (const text of reader) {
    if (scenario === 'terminal') {
      await page.keyboard.press('Control+Backquote')
      const terminal = page.locator('.terminal-drawer .xterm').first()
      await terminal.click()
      await page.keyboard.type(text)
    } else {
      await page.keyboard.insertText(text)
    }
    await page.keyboard.press('Enter')
    break
  }
  if (scenario === 'terminal') {
    await page.locator('.terminal-drawer .xterm-rows').filter({ hasText: 'PI_TERMINAL_FRAME_2048' }).first().waitFor({ timeout: 35000 })
  } else {
    await page.getByText('Read PI_NATIVE_FILE_41', { exact: false }).last().waitFor({ timeout: 35000 })
  }
  process.stdout.write('RENDERED\n')
  process.exit(0)
}
main().catch(error => { console.error(error); process.exit(1) })
