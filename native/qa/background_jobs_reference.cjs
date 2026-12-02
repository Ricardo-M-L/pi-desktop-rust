// Drive the released Electron renderer through its visible background-job controls.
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
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const { op, id, value } = JSON.parse(line)
      let result = true
      switch (op) {
        case 'pid': result = await app.evaluate(() => process.pid); break
        case 'launch':
          await page.getByRole('button', {name:'New session', exact:true}).first().click()
          await page.locator('[contenteditable="true"]').last().fill('Run the workspace build.')
          await page.keyboard.press('Enter')
          break
        case 'open':
        case 'stop':
          await page.getByTestId('statusbar-bg-tasks-trigger').click()
          await page.getByTestId((op === 'open' ? 'bg-task-open-terminal-' : 'bg-task-kill-') + value).click()
          break
        case 'marker':
          await page.locator('.terminal-drawer .xterm-rows:visible').getByText(value, {exact:false}).first().waitFor()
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
