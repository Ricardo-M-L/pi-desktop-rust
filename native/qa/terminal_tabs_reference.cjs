// Drive only the visible controls of the original Electron renderer.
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
    page.setDefaultTimeout(7000)
    await page.getByRole('button', { name: 'New session', exact: true }).first().click()
    await page.locator('[contenteditable="true"]').last().click()
    await page.keyboard.press('Control+Backquote')
    const drawer = page.locator('.terminal-drawer:visible')
    const headers = drawer.locator('.terminal-pane-header:visible')
    await drawer.locator('.xterm:visible').first().click()
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const { op, id, n, value } = JSON.parse(line)
      const tab = () => drawer.getByRole('tab').nth(n - 1)
      const header = () => headers.nth(n - 1)
      let result = true
      switch (op) {
        case 'pid':
          result = await app.evaluate(() => process.pid)
          break
        case 'marker':
          await drawer.locator('.xterm-rows:visible').nth(n - 1).getByText(value, {exact:false}).first().waitFor()
          break
        case 'split':
        case 'new':
          await drawer.getByRole('button', { name: op === 'split' ? 'Split right' : 'New terminal', exact: true }).click()
          await page.getByRole('menuitem').filter({ hasText: 'bash' }).first().click()
          break
        case 'tab':
          await tab().getByText('bash', { exact: false }).first().click()
          break
        case 'close-tab':
          await tab().hover()
          await tab().getByRole('button', { name: 'Close terminal', exact: true }).click()
          break
        case 'middle':
          await tab().click({ button: 'middle' })
          break
        case 'header':
          await header().locator('span').first().click()
          break
        case 'close-pane':
          await header().hover()
          await header().getByRole('button', { name: 'Close pane', exact: true }).click()
          break
        case 'resize': {
          const divider = drawer.getByRole('separator', { name: 'Resize panes' }).nth(n - 1)
          const box = await divider.boundingBox()
          const x = box.x + box.width / 2, y = box.y + box.height / 2
          await page.mouse.move(x, y)
          await page.mouse.down()
          await page.mouse.move(x + value, y, { steps: 8 })
          await page.mouse.up()
          break
        }
        case 'widths':
          result = await headers.evaluateAll(rows => rows.map(row => row.getBoundingClientRect().width))
          break
        case 'type': {
          // Removing a focused DOM button can leave Chromium's focus on the document.
          // Read the renderer's selected pane and record any click needed before typing.
          const focused = await page.locator('.xterm-helper-textarea:focus:visible').count() > 0
          if (!focused) {
            const activeHeader = drawer.locator('.terminal-pane-header[data-active]:visible')
            const activeGrid = await activeHeader.count()
              ? activeHeader.locator('..').locator('.xterm')
              : drawer.locator('.xterm:visible')
            await activeGrid.click()
          }
          await page.keyboard.type(value)
          await page.keyboard.press('Enter')
          result = focused
          break
        }
        case 'theme':
          await page.emulateMedia({ colorScheme: value })
          await page.waitForFunction(mode => document.documentElement.classList.contains('dark') === (mode === 'dark'), value)
          break
        case 'capture':
          await page.screenshot({ path: value })
          break
        case 'hidden':
          await page.locator('.terminal-drawer[aria-hidden="false"]').waitFor({ state: 'hidden' })
          break
        case 'quit':
          return
        default:
          throw new Error('Unknown tabs fixture action ' + op)
      }
      console.log('POINTER_ACK ' + JSON.stringify({ id, result }))
    }
  } finally {
    await app.evaluate(({ app }) => app.exit(0)).catch(() => {})
    await app.close().catch(() => {})
  }
}
main(process.argv[2]).catch(error => { console.error(error); process.exitCode = 1 })
