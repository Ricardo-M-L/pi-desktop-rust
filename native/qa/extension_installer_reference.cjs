// Exercise the unmodified Electron install catalog using its visible controls.
const path = require('node:path')
const readline = require('node:readline')
const { _electron: electron } = require('playwright')

async function main(home) {
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [path.resolve('out/main/index.js'), '--user-data-dir=' + path.join(home, 'profile'), '--lang=en-US'],
    cwd: path.join(home, 'project'), env: process.env,
  })
  try {
    const page = await app.firstWindow()
    page.setDefaultTimeout(9000)
    const search = page.getByTestId('adapted-extensions-search')
    for await (const line of readline.createInterface({input:process.stdin})) {
      const {op,id,value} = JSON.parse(line)
      let result = true
      if (op === 'pid') result = await app.evaluate(() => process.pid)
      else if (op === 'open' || op === 'openInventory') {
        await page.getByRole('button', {name:'Settings',exact:true}).first().click()
        await page.getByRole('button', {name:'Extensions',exact:true}).click()
        if (op === 'open') {
          await page.getByTestId('adapted-extensions-toggle').click()
          await search.waitFor({state:'visible'})
        } else {
          await page.getByRole('switch').waitFor({state:'visible'})
        }
      } else if (op === 'switch') {
        const toggle = page.getByRole('switch')
        const state = value === 'on' ? 'true' : 'false'
        if (await toggle.getAttribute('aria-checked') !== state) await toggle.click()
        await page.locator('[role="switch"][aria-checked="' + state + '"]:enabled').waitFor({state:'visible'})
      } else if (op === 'query') {
        await search.fill(value)
        await page.getByTestId('adapted-ext-install-' + value).waitFor({state:'visible'})
        if (await page.locator('[data-testid^="adapted-ext-row-"]').count() !== 1) throw new Error('Expected one matching package for '+value)
      } else if (op === 'quit') return
      else throw new Error('Unknown operation ' + op)
      console.log('POINTER_ACK ' + JSON.stringify({id,result}))
    }
  } finally {
    await app.evaluate(({app}) => app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
main(process.argv[2]).catch(error => { console.error(error);process.exitCode=1 })
