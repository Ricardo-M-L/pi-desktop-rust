// Resize the original drawer through its visible separator and flush Chromium localStorage.
const assert = require('node:assert/strict')
const path = require('node:path')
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
    await app.evaluate(({session})=>session.defaultSession.flushStorageData())
    console.log(JSON.stringify({defaultHeight:280, savedHeight:saved, ...before, metrics}))
  } finally {
    await app.evaluate(({app})=>app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
main(process.argv[2]).catch(error=>{ console.error(error); process.exitCode=1 })
