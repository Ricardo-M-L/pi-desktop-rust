// Save actual renderer preferences and collapse the project sidebar with its divider.
const assert = require('node:assert/strict')
const path = require('node:path')
const { _electron: electron } = require('playwright')

async function main(home) {
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [path.resolve('out/main/index.js'), '--user-data-dir='+path.join(home,'profile'), '--lang=en-US'],
    cwd: path.join(home,'project'), env: process.env,
  })
  try {
    const page = await app.firstWindow()
    page.setDefaultTimeout(8000)
    await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
    await page.locator(".panel-resize-edge--left").waitFor({state:"visible"})
    await page.evaluate(() => {
      const state=window.__piE2E.useUIStore.getState()
      state.setSidebarCollapsed(false)
      state.setSidebarWidth(302)
      state.setRightPanelWidth(487)
      state.setRightPanelBrowserWidth(681)
    })
    const edge = page.locator('.panel-resize-edge--left')
    await page.waitForFunction(() => {
      const zoom = Number(document.documentElement.style.zoom) || 1
      return Math.abs(document.querySelector('.shell-track-left')?.getBoundingClientRect().width/zoom-302)<1
    })
    await edge.hover()
    const grip = await edge.boundingBox()
    const shell = await page.locator('.shell-three-col').boundingBox()
    const y = grip.y+grip.height/2
    await page.mouse.move(grip.x+grip.width/2,y)
    await page.mouse.down()
    await page.waitForFunction(() => !!document.querySelector('.shell-left-dragging'))
    await page.mouse.move(shell.x+46,y,{steps:8})
    await edge.waitFor({state:'hidden'})
    await page.mouse.up()
    await page.waitForFunction(() => JSON.parse(localStorage.getItem('pi-desktop-ui')).state.sidebarWidth===302)
    const saved = await page.evaluate(() => {
      const s=JSON.parse(localStorage.getItem('pi-desktop-ui')).state
      return {collapsed:s.sidebarCollapsed,sidebar:s.sidebarWidth,stage:s.rightPanelBrowserWidth,inspector:s.rightPanelWidth}
    })
    assert.deepEqual(saved,{collapsed:true,sidebar:302,stage:681,inspector:487})
    await app.evaluate(({session})=>session.defaultSession.flushStorageData())
    console.log(JSON.stringify(saved))
  } finally {
    await app.evaluate(({app})=>app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
main(process.argv[2]).catch(error=>{console.error(error);process.exitCode=1})
