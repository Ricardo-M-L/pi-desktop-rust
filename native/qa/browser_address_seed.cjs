// Write the existing Electron history format in an actual isolated Chromium profile.
const fs = require('node:fs/promises')
const path = require('node:path')
const { _electron: electron } = require('playwright')

async function main(home) {
  const entries = JSON.parse(await fs.readFile(path.join(home, 'visits.json'), 'utf8'))
  const app = await electron.launch({
    executablePath: require('electron'), args: [path.resolve('out/main/index.js'),
      '--user-data-dir='+path.join(home,'profile'), '--lang=en-US'],
    cwd: path.join(home,'project'), env: process.env,
  })
  try {
    const page = await app.firstWindow()
    page.setDefaultTimeout(8000)
    await page.waitForFunction(() => window.__piE2E?.useUIStore.getState().rightPanelCatalog.some(p=>p.id==='browser'))
    await page.locator('.panel-resize-edge--left').waitFor({state:'visible'})
    await page.evaluate(entries => {
      localStorage.setItem('pi-browser-history-v1', JSON.stringify(entries))
      const store = window.__piE2E.useUIStore
      store.setState({rightPanelPrefs:{...store.getState().rightPanelPrefs,browser:true},
        activePanel:'browser',rightPanelCollapsed:false,rightPanelExpandedOnNarrow:true,rightPanelWidth:560})
    }, entries)
    const address = page.getByRole('combobox',{name:/Address bar|地址栏/})
    try { await address.fill('shore') } catch (err) {
      const buttons=await page.getByRole('button').evaluateAll(nodes=>nodes.map(b=>b.getAttribute('aria-label')||b.title).filter(Boolean))
      throw new Error('Reference browser controls '+JSON.stringify(buttons),{cause:err})
    }
    const options = page.getByRole('option')
    await options.nth(7).waitFor({timeout:6000})
    const labels = await options.allTextContents()
    await address.press('ArrowUp')
    if (await options.nth(7).getAttribute('aria-selected') !== 'true') throw Error('Expected selection to wrap')
    await address.press('Escape')
    console.log(JSON.stringify({entries:entries.length,options:labels}))
  } finally { await app.close() }
}
main(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1})
