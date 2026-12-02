// Keep the upstream window attached until sampling ends and verify the painted xterm rows.
const fs = require('node:fs/promises')
const path = require('node:path')
const { createInterface } = require('node:readline')
const { setTimeout: delay } = require('node:timers/promises')
const { chromium } = require('playwright')

async function main(profile, finalMarker = 'PI_TERMINAL_FRAME_2048') {
  let port
  const deadline = Date.now() + 30000
  while (Date.now() < deadline && !port) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(50) }
  }
  if (!port) throw new Error('Missing isolated Electron debug endpoint')
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  await page.getByRole('button', {name:'New session', exact:true}).first().click()
  await page.locator('[contenteditable="true"]').last().click()
  const drawer = page.locator('.terminal-drawer').first()
  const terminal = drawer.locator('.xterm').first()
  const marker = drawer.locator('.xterm-rows').filter({hasText:finalMarker}).first()
  process.stdout.write('READY\n')
  for await (const line of createInterface({input:process.stdin})) {
    if (line === 'VERIFY') {
      await marker.waitFor({state:'visible'})
      const metrics = await drawer.evaluate(el => {
        const box = node => {
          const r = node.getBoundingClientRect()
          return {x:r.x,y:r.y,width:r.width,height:r.height}
        }
        const terminal = el.querySelector('.xterm')
        const row = terminal.querySelector('.xterm-rows > div')
        const screen = terminal.querySelector('.xterm-screen')
        const style = getComputedStyle(row)
        return {drawer:box(el), terminal:box(terminal), screen:box(screen), row:box(row),
          font:style.fontFamily, fontSize:style.fontSize, lineHeight:style.lineHeight,
          devicePixelRatio:window.devicePixelRatio}
      })
      if (metrics.drawer.height < 120 || metrics.row.height < 1) throw new Error('Terminal drawer is not visible')
      await fs.writeFile(path.join(profile,'measured-drawer.json'),JSON.stringify(metrics))
      process.stdout.write('VERIFIED\n')
    } else if (line === 'FINISH') {
      await terminal.click()
      await page.keyboard.type('exit')
      await page.keyboard.press('Enter')
      process.stdout.write('CLOSED\n')
      break
    } else {
      await page.keyboard.press('Control+Backquote')
      await terminal.click()
      await page.keyboard.type(line)
      await page.keyboard.press('Enter')
      await marker.waitFor({state:'visible',timeout:20000})
      process.stdout.write('RENDERED\n')
    }
  }
  await browser.close()
}
main(process.argv[2], process.argv[3]).catch(err => { console.error(err); process.exitCode=1 })
