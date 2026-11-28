// Inspect the unmodified reference Settings window using its disposable loopback CDP endpoint.
const fs = require('node:fs/promises')
const path = require('node:path')
const {setTimeout: delay} = require('node:timers/promises')
const {chromium} = require('playwright')

async function main() {
  const [profile, screenshot] = process.argv.slice(2)
  let port
  for (let i = 0; i < 200 && !port; i++) {
    try {port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0]}
    catch {await delay(75)}
  }
  if (!port) throw new Error('Reference did not open its local test endpoint')
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(10000)
  await page.getByRole('button', {name:'Settings',exact:true}).first().click()
  const nav = page.getByRole('navigation', {name:'Settings'})
  const search=nav.getByRole('searchbox')
  const width=(await nav.boundingBox()).width
  for(const group of ['App','Agent','Resources']) await nav.getByText(group,{exact:true}).waitFor()
  await search.fill('PI_NO_SETTINGS_472')
  await page.getByText('No matching settings',{exact:true}).waitFor()
  await search.fill('prompts')
  await nav.getByRole('button',{name:'Prompts',exact:true}).click()
  await page.getByRole('heading',{name:'Prompts & Context',exact:true}).waitFor()
  const editor = page.getByText('Select an item on the left to edit',{exact:true})
  const bounds = await editor.evaluate(el => {
    const pane = el.getBoundingClientRect()
    const list = el.previousElementSibling.getBoundingClientRect()
    return {columns: pane.x > list.x + 100, catalog_width: list.width}
  })
  if (screenshot) await page.screenshot({path:screenshot})
  await search.fill('')
  await page.getByRole('button',{name:'Back',exact:true}).click()
  await page.getByRole('button',{name:'Settings',exact:true}).first().waitFor()
  console.log(JSON.stringify({rail_width:width,...bounds,groups:3,no_matches:true,prompts:true,back:true}))
  await browser.close()
}
main().catch(error=>{console.error(error);process.exitCode=1})
