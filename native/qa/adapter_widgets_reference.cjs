// Drive the upstream composer through the visible editor and task-list toggle.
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
    const list = page.locator('[data-pi-slot="composer-todo"]')
    const toggle = list.locator('.adapter-widget-trigger')
    const first = list.locator('.adapter-widget-item').first()
    page.setDefaultTimeout(9000)
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const { op, id, value } = JSON.parse(line)
      let result = true
      switch (op) {
        case 'pid': result = await app.evaluate(() => process.pid); break
        case 'launch':
          await page.getByRole('button', {name:'New session', exact:true}).first().click()
          await page.locator('[contenteditable="true"]').last().fill('Load the workspace checklist.')
          await page.keyboard.press('Enter')
          await toggle.waitFor()
          break
        case 'toggle':
          await toggle.click()
          await first.waitFor({state:value ? 'visible' : 'hidden'})
          if (value && !(await first.innerText()).includes('Verify package 0')) throw Error('Unexpected first task')
          break
        case 'last':
          await list.locator('li').last().scrollIntoViewIfNeeded()
          if (!(await list.locator('li').last().innerText()).includes('Verify package 511')) throw Error('Unexpected last task')
          break
        case 'quit': return
        default: throw new Error('Unknown action ' + op)
      }
      console.log('POINTER_ACK ' + JSON.stringify({ id, result }))
    }
  } finally {
    await app.evaluate(({ app }) => app.exit(0)).catch(() => {})
    await app.close().catch(() => {})
  }
}
main(process.argv[2]).catch(error => { console.error(error); process.exitCode = 1 })
