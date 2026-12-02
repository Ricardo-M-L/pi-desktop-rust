// Start from a settled workspace. The measured interval includes enabling the panel,
// opening the first browser view, and navigating to both loopback documents.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function run() {
  const profile = process.argv[2]
  let port
  for (let attempt = 0; attempt < 300 && !port; attempt++) {
    try {
      port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0]
    } catch {
      await delay(100)
    }
  }
  if (!port) throw new Error('Missing debugging port for the isolated reference app')
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
  const input = page.getByRole('combobox', { name: /Address bar|地址栏/ })
  console.log('APP_READY')
  for await (const command of createInterface({ input: process.stdin })) {
    if (command === 'OPEN') {
      await page.waitForFunction(() => window.__piE2E.useUIStore.getState().rightPanelCatalog.some(p => p.id === 'browser'),
        undefined, {polling: 30, timeout: 15000})
      await page.evaluate(() => {
        const store = window.__piE2E.useUIStore
        store.setState({
          rightPanelPrefs: { ...store.getState().rightPanelPrefs, browser: true },
          activePanel: 'browser',
          rightPanelCollapsed: false,
          rightPanelExpandedOnNarrow: true,
          rightPanelWidth: 560,
        })
      })
      await input.waitFor({ timeout: 15000 })
      console.log('PANEL_READY')
      continue
    }
    if (command === 'ANNOTATION_VIEWPORT') {
      await page.evaluate(() => localStorage.setItem('pi-browser-viewport-v1',
        JSON.stringify({kind:'fixed',width:480,height:320})))
      console.log('VIEWPORT_READY')
      continue
    }
    if (command === 'ANNOTATION_READY') {
      await page.locator('[data-browser-viewport]').evaluate(el => {
        const {width,height} = el.getBoundingClientRect()
        if (width !== 480 || height !== 320) throw new Error('Unexpected viewport ' + width + ' × ' + height)
      })
      console.log('PAGE_READY')
      continue
    }
    if (command === 'ADDRESS_FIXTURE') {
      const rows = JSON.parse(await fs.readFile(process.env.PI_ADDRESS_VISITS,'utf8'))
      await page.evaluate(rows => localStorage.setItem('pi-browser-history-v1', JSON.stringify(rows)),rows)
      console.log('ADDRESS_SEEDED')
      continue
    }
    if (command === 'ADDRESS_CHOOSE') {
      const press = key => fs.writeFile(process.env.PI_REFERENCE_KEY_PIPE,key+'\n')
      await press('address')
      await page.waitForFunction(() => {
        const el = document.activeElement
        return el?.getAttribute('role') === 'combobox' && el.value.length > 0 &&
          el.selectionStart === 0 && el.selectionEnd === el.value.length
      },undefined,{polling:20,timeout:5000})
      for (const ch of 'shore') { await press(ch); await delay(50) }
      const options = page.locator('#browser-address-suggestions [role="option"]')
      await page.waitForFunction(() => document.querySelector('[role="combobox"]')?.value==='shore' &&
        document.querySelectorAll('#browser-address-suggestions [role="option"]').length===8,undefined,{polling:20})
      const labels=await options.allTextContents()
      for (const [key,index] of [['Up',7],['Down',0],['Down',1]]) {
        await press(key)
        await page.waitForFunction(n => document.querySelectorAll('#browser-address-suggestions [role="option"]')[n]
          ?.getAttribute('aria-selected')==='true',index,{polling:15,timeout:4500})
      }
      await press('Enter')
      await options.first().waitFor({state:'hidden'})
      console.log('ADDRESS_CHOSEN '+JSON.stringify(labels))
      continue
    }
    if (command === 'BROWSER_KEYS') {
      const children = () => browser.contexts().flatMap(c => c.pages())
      const child = children().find(p => /^http:\/\/127\.0\.0\.1:\d+\/notes$/.test(p.url()))
      if (!child) throw new Error('Missing local browser page: '+children().map(p=>p.url()))
      const baseline = await child.evaluate(() => innerWidth)
      const cssWidths = []
      const zooms = []
      await child.locator('body').click({position:{x:10,y:10}})
      const press = key => fs.writeFile(process.env.PI_REFERENCE_KEY_PIPE,key+'\n')
      for (const [chord, factor] of [['plus',1.1],['plus',1.25],['minus',1.1],['reset',1]]) {
        const start = performance.now()
        await press(chord)
        try {
          await child.waitForFunction(([w,z])=>Math.abs(innerWidth-w/z)<=2,[baseline,factor],{timeout:4500})
        } catch {
          throw new Error('Electron page zoom '+chord+' started at '+baseline+' CSS pixels and reached '+await child.evaluate(()=>innerWidth)+' for '+factor)
        }
        cssWidths.push(await child.evaluate(()=>innerWidth))
        zooms.push(factor)
        await delay(Math.max(0,120-(performance.now()-start)))
      }
      await press('find')
      const find = page.getByRole('textbox',{name:'Find in page',exact:true})
      try {
        await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label')==='Find in page',undefined,{timeout:5000,polling:40})
      } catch {
        const focus = await page.evaluate(() => [document.activeElement?.tagName,document.activeElement?.getAttribute('aria-label')])
        throw new Error('Electron Find focus '+JSON.stringify(focus)+' and field visible '+await find.isVisible())
      }
      for (const ch of 'shore') {
        await press(ch)
        await delay(50)
      }
      const matches = []
      for (const [key, ordinal] of [[null,1],['Enter',2],['Shift+Enter',1]]) {
        if (key) await press(key)
        try {
          await page.getByText(ordinal+'/2',{exact:true}).waitFor({timeout:4000})
        } catch (err) {
          throw new Error('Find expected '+ordinal+'/2 for shore, field contains '+JSON.stringify(await find.inputValue()),{cause:err})
        }
        matches.push([ordinal,2])
      }
      await press('Escape')
      await find.waitFor({state:'hidden'})
      console.log('BROWSER_KEYS '+JSON.stringify({zooms,cssWidths,matches}))
      continue
    }
    if (command === 'SHELL_DIVIDERS') {
      const edge = page.locator('.panel-resize-edge--right')
      const panel = page.locator('.shell-track-right')
      const widths = []
      for (const goal of [650,540,620]) {
        const bounds = await panel.boundingBox()
        const handle = await edge.boundingBox()
        const right = bounds.x + bounds.width
        const y = handle.y + handle.height / 2
        await page.mouse.move(handle.x + handle.width/2, y)
        await page.mouse.down()
        await page.waitForFunction(() => !!document.querySelector('[data-browser-resizing="true"]'),undefined,{timeout:4000})
        const moves = []
        for (let i=1; i<=5; i++) {
          const next = Math.round(bounds.width+(goal-bounds.width)*i/5)
          await page.mouse.move(right-next,y)
          await delay(50)
          const displayed = Math.round((await panel.boundingBox()).width)
          if (Math.abs(displayed-next)>1) throw new Error('Missed divider position '+next+' at '+displayed)
          moves.push(displayed)
        }
        await page.mouse.up()
        await page.waitForFunction(w => JSON.parse(localStorage.getItem('pi-desktop-ui')).state.rightPanelBrowserWidth===w &&
          !document.querySelector('[data-browser-resizing="true"]'),goal,{timeout:4000})
        widths.push(moves)
      }
      console.log('RESIZED '+JSON.stringify(widths))
      continue
    }
    if (command === 'ANNOTATION_EXPORT') {
      await page.evaluate(() => {
        window.addEventListener('pi-desktop:composer-attach-files', e => {
          window.__qaAnnotationReceipt = e.detail
        }, {once:true})
      })
      await page.getByRole('button', {name:/^Annotate \(/}).click()
      const layer = page.locator('[data-annotation-layer]')
      await layer.waitFor()
      const box = await layer.boundingBox()
      await page.mouse.move(box.x + 96, box.y + 90)
      await page.mouse.down()
      await page.mouse.move(box.x + 312, box.y + 154, {steps:3})
      await page.mouse.up()
      const note = page.getByRole('textbox', {name:'What should change here?'})
      await note.fill('Check heading spacing')
      await note.press('Enter')
      await page.getByRole('button', {name:'Insert into composer'}).click()
      await layer.waitFor({state:'hidden'})
      const receipt = await page.waitForFunction(() => {
        const el = [...document.querySelectorAll('[contenteditable="true"],textarea')].find(
          x => (x.innerText || x.value || '').includes('Check heading spacing'))
        const value = window.__qaAnnotationReceipt
        if (el && value?.files?.length === 1) return {text:value.text, path:value.files[0].path}
      })
      console.log('ANNOTATION_SAVED ' + JSON.stringify(await receipt.jsonValue()))
      continue
    }
    if (command === 'SHARE_COMPOSER' || command === 'SHARE_EXPANDED') {
      const receipts = []
      const stageWidths = []
      const viewport = page.locator('[data-browser-viewport]')
      if (command === 'SHARE_EXPANDED') {
        stageWidths.push(await viewport.evaluate(el => el.parentElement.clientWidth))
        await page.getByRole('button',{name:/expand.*chat/i}).click()
        await page.waitForFunction(w => document.querySelector('[data-browser-viewport]')?.parentElement.clientWidth > w+140, stageWidths[0],{timeout:4000})
        stageWidths.push(await viewport.evaluate(el => el.parentElement.clientWidth))
      }
      for (const label of ['Selected text','Page content','Screenshot','Console & network errors']) {
        await page.evaluate(() => {
          window.__qaShareReceipt = null
          window.addEventListener('pi-desktop:composer-attach-files', e => {window.__qaShareReceipt=e.detail}, {once:true})
        })
        await page.getByRole('button', {name:'Send to chat',exact:true}).click()
        await page.getByRole('menuitem', {name:new RegExp('^'+label)}).click()
        const value = await page.waitForFunction(() => window.__qaShareReceipt)
        receipts.push(await value.jsonValue())
        if (command === 'SHARE_EXPANDED' && label === 'Selected text') {
          await page.waitForFunction(w => Math.abs(document.querySelector('[data-browser-viewport]')?.parentElement.clientWidth - w)<=2, stageWidths[0],{timeout:4000})
          stageWidths.push(await viewport.evaluate(el => el.parentElement.clientWidth))
        }
      }
      await page.waitForFunction(() => [...document.querySelectorAll('[contenteditable="true"],textarea')].some(
        e => (e.innerText || e.value || '').includes('Water warning')))
      console.log('SHARED ' + JSON.stringify({stageWidths,captions:receipts.map(x=>x.text),
        markdown:receipts[1].files[0].path, image:receipts[2].files[0].path}))
      continue
    }
    if (command === 'TAB_NEW') {
      await page.getByTitle(/^New tab \(.*T\)$/).click()
      await page.getByRole('tablist', {name: 'Tabs', exact: true}).getByRole('tab', {name: 'New tab', exact: true}).waitFor()
      console.log('TAB_OK')
      continue
    }
    if (command.startsWith('TAB_WAIT_AUTO ')) {
      const name = command.slice('TAB_WAIT_AUTO '.length)
      const tab = page.getByRole('tablist', {name: 'Tabs', exact: true}).getByRole('tab', {name, exact: true})
      await tab.evaluate(element => new Promise((resolve, reject) => {
        const row = element.parentElement
        const observer = new MutationObserver(check)
        function check() {
          if (row.classList.contains('opacity-60')) {
            clearTimeout(timer)
            observer.disconnect()
            resolve()
          }
        }
        const timer = setTimeout(() => { observer.disconnect(); reject(new Error('Idle tab still awake')) }, 18 * 60 * 1000)
        observer.observe(row, {attributes:true, attributeFilter:['class']})
        check()
      }))
      console.log('AUTO_SLEEP')
      continue
    }
    if (command.startsWith('TAB_SLEEP ') || command.startsWith('TAB_FOCUS ')) {
      const [action, title] = command.split(' ')
      const tablist = page.getByRole('tablist', {name: 'Tabs', exact: true})
      const tab = tablist.getByRole('tab', {name: title, exact: true})
      if (action === 'TAB_SLEEP') {
        await tab.click({button: 'right'})
        await page.getByRole('menuitem', {name: 'Sleep tab (free memory)', exact: true}).click()
        await tab.locator('xpath=..').and(page.locator('.opacity-60')).waitFor({timeout: 5000})
      } else {
        await tab.click()
        await tablist.getByRole('tab', {name: title, exact: true, selected: true}).waitFor()
      }
      console.log('TAB_OK')
      continue
    }
    if (command === 'DOWNLOADS_OPEN' || command === 'DOWNLOADS_CLOSE') {
      const menu = page.getByRole('menu', {name: 'Downloads', exact: true})
      if (command === 'DOWNLOADS_OPEN') {
        await page.getByRole('button', { name: 'Downloads', exact: true }).click()
      } else {
        // The original menu puts a dismissal layer above its toolbar button.
        await menu.locator('..').locator('div.fixed.inset-0').click({position:{x:24,y:110}})
      }
      await menu.waitFor({state: command === 'DOWNLOADS_OPEN' ? 'visible' : 'hidden'})
      console.log('MENU_OK')
      continue
    }
    if (command === 'DOWNLOADS_PRESENT') {
      await page.getByRole('menu', {name: 'Downloads'}).getByText('history-11.bin', {exact:true}).waitFor()
      console.log('ROW_OK')
      continue
    }
    if (command === 'DOWNLOADS_CLEAR') {
      const menu = page.getByRole('menu', {name: 'Downloads'})
      await menu.getByRole('button', {name:'Clear finished'}).click()
      await menu.getByText('No downloads yet', {exact:true}).waitFor()
      console.log('CLEARED')
      continue
    }
    await input.click()
    await input.press('Meta+A')
    await input.fill(command)
    if (await input.inputValue() !== command) throw new Error('Address edit did not match the requested local URL')
    await input.press('Enter')
  }
}
run().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
