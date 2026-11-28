// Resize the original drawer through its visible separator and flush Chromium localStorage.
const assert = require('node:assert/strict')
const path = require('node:path')
const fs = require('node:fs/promises')
const { _electron: electron } = require('playwright')

async function main(home) {
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [path.resolve('out/main/index.js'), '--user-data-dir=' + path.join(home,'profile'), '--lang=en-US'],
    cwd: path.join(home, 'project'), env: process.env,
  })
  try {
    const page = await app.firstWindow()
    page.setDefaultTimeout(8000)
    await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
    await page.getByRole('button', {name:'New session',exact:true}).first().click()
    await page.locator('[contenteditable="true"]').last().click()
    await page.keyboard.press('Control+Backquote')
    const drawer = page.locator('.terminal-drawer')
    const separator = drawer.getByRole('separator', {name:/resize/i})
    const grid = async filename => {
      const output = path.join(home, 'project', filename)
      await fs.rm(output, {force: true})
      await drawer.locator('.xterm').first().click()
      await page.keyboard.type('stty size > ' + filename)
      await page.keyboard.press('Enter')
      for (let i = 0; i < 100; i++) {
        const value = await fs.readFile(output, 'utf8').catch(() => '')
        const dimensions = /^(\d+) (\d+)\s*$/.exec(value)
        if (dimensions) return { rows: Number(dimensions[1]), columns: Number(dimensions[2]) }
        await new Promise(resolve => setTimeout(resolve, 25))
      }
      throw Error('PTY size was unavailable')
    }
    const defaultGrid = await grid('upstream-default')
    const rect = await separator.boundingBox()
    assert(rect)
    const before = await drawer.evaluate(el => ({
      logicalHeight: parseFloat(getComputedStyle(el).height), rowHeight: el.querySelector('.xterm-rows > div')?.getBoundingClientRect().height, viewport: el.querySelector('.xterm-viewport')?.getBoundingClientRect().height, zoom: Number(document.documentElement.style.zoom) || 1,
    }))
    const metrics = await drawer.evaluate(el => {
      const row = el.querySelector('.xterm-rows > div');
      const context = new OffscreenCanvas(20,20).getContext('2d');
      const css = getComputedStyle(row);
      context.font = css.fontSize + ' ' + css.fontFamily;
      const sample = context.measureText('W');
      return {font:context.font, width:sample.width, ascent:sample.fontBoundingBoxAscent,
              descent:sample.fontBoundingBoxDescent, dpr:window.devicePixelRatio, loaded:document.fonts.check('12.5px "Geist Mono"'),
              drawerWidth:el.getBoundingClientRect().width, screenWidth:el.querySelector('.xterm-screen').getBoundingClientRect().width};
    });
    const layout = () => drawer.evaluate(el => ({
      height:el.getBoundingClientRect().height, width:el.getBoundingClientRect().width,
      screenWidth:el.querySelector('.xterm-screen').getBoundingClientRect().width,
      cellHeight:el.querySelector('.xterm-rows > div').getBoundingClientRect().height,
      terminalHeight:el.querySelector('.xterm').parentElement.getBoundingClientRect().height,
    }))
    if (process.argv[3] === '--reopen') {
      console.log(JSON.stringify({grid:defaultGrid, layout:await layout()}))
      return
    }
    if (process.argv[3] === '--resize-to') {
      const target = Number(process.argv[4])
      assert(Number.isInteger(target) && target >= 120)
      const x = rect.x + rect.width / 2, y = rect.y + rect.height / 2
      await page.mouse.move(x, y)
      await page.mouse.down()
      await page.mouse.move(x, y + (before.logicalHeight - target) * before.zoom, { steps: 8 })
      await page.mouse.up()
      await page.waitForFunction(h => Number(localStorage.getItem('pi-desktop:terminal-height:v1')) === h, target)
      const after = await grid('upstream-same-drag')
      await app.evaluate(({session}) => session.defaultSession.flushStorageData())
      console.log(JSON.stringify({ initial: defaultGrid, grid: after, layout: await layout() }))
      return
    }
    assert(Math.abs(before.logicalHeight - 280) <= 1, JSON.stringify(before))
    const x = rect.x + rect.width/2, y = rect.y + rect.height/2
    await page.mouse.move(x,y)
    await page.mouse.down()
    await page.mouse.move(x,y - 104*before.zoom,{steps:8})
    await page.mouse.up()
    const storeKey = 'pi-desktop:terminal-height:v1'
    await page.waitForFunction(key => Number(localStorage.getItem(key)) > 380, storeKey,{timeout:7000}).catch(async err => {throw Error(JSON.stringify({before,rect,actual:await page.evaluate(key=>localStorage.getItem(key),storeKey)}),{cause:err})})
    const saved = Number(await page.evaluate(key=>localStorage.getItem(key),storeKey))
    assert(Math.abs(saved - 384) <= 2)
    const sidebar = page.locator('.panel-resize-edge--left')
    const edge = await sidebar.boundingBox()
    assert(edge)
    const left = edge.x + edge.width / 2, top = edge.y + edge.height / 2
    await page.mouse.move(left,top)
    await page.mouse.down()
    await page.mouse.move(left+44*before.zoom,top,{steps:6})
    await page.mouse.up()
    const getSidebar = () => JSON.parse(localStorage.getItem('pi-desktop-ui')).state.sidebarWidth
    await page.waitForFunction(() => JSON.parse(localStorage.getItem('pi-desktop-ui')).state.sidebarWidth >= 300,undefined,{timeout:5000})
    const sidebarWidth = await page.evaluate(getSidebar)
    const resizedGrid = await grid('upstream-resized')
    await app.evaluate(({session})=>session.defaultSession.flushStorageData())
    console.log(JSON.stringify({defaultHeight:280, savedHeight:saved, sidebarWidth, defaultGrid, resizedGrid, resizedLayout:await layout(), ...before, metrics}))
  } finally {
    await app.evaluate(({app})=>app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
main(process.argv[2]).catch(error=>{ console.error(error); process.exitCode=1 })
