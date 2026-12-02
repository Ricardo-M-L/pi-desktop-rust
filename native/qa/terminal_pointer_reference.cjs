// Drive the pinned Electron renderer while the parent independently records PTY input.
const path = require('node:path')
const readline = require('node:readline')
const { _electron: electron } = require('playwright')

async function main(home) {
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [
      path.resolve('out/main/index.js'),
      '--user-data-dir=' + path.join(home, 'profile'),
      '--lang=en-US'
    ],
    cwd: path.join(home, 'project'),
    env: process.env
  })
  try {
    const page = await app.firstWindow()
    await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
    await page.getByRole('button', { name: 'New session', exact: true }).first().click()
    const composer = page.locator('[contenteditable="true"]').last()
    await composer.click()
    await page.keyboard.press('Control+Backquote')
    const terminal = page.locator('.terminal-drawer .xterm').first()
    await terminal.click()
    await page.keyboard.type('python3 pointer_capture.py')
    await page.keyboard.press('Enter')
    const screen = terminal.locator('.xterm-screen')
    const rows = terminal.locator('.xterm-rows')
    const modifiers = new Set()
    for await (const line of readline.createInterface({ input: process.stdin })) {
      const command = JSON.parse(line)
      let result = true
      switch (command.op) {
        case 'marker':
          await rows.getByText(command.label, { exact: false }).first().waitFor({ timeout: 6000 })
          result = {
            ...await screen.boundingBox(),
            viewportWidth: await page.evaluate(() => window.innerWidth)
          }
          break
        case 'pointer':
          for (const [key, bit] of [['Control', 16], ['Alt', 8], ['Shift', 4]]) {
            if ((command.bits & bit) && !modifiers.has(key)) {
              await page.keyboard.down(key)
              modifiers.add(key)
            } else if (!(command.bits & bit) && modifiers.delete(key)) {
              await page.keyboard.up(key)
            }
          }
          if (command.kind === 'move') await page.mouse.move(command.x, command.y)
          if (command.kind === 'down' || command.kind === 'up') {
            await page.mouse[command.kind]({ button: command.detail })
          }
          if (command.kind === 'wheel') await page.mouse.wheel(0, -command.detail)
          break
        case 'composer':
          await composer.click()
          break
        case 'done':
          await page.keyboard.type('~END~')
          break
        case 'theme':
          await page.emulateMedia({ colorScheme: command.mode })
          await page.waitForFunction(mode =>
            document.documentElement.classList.contains('dark') === (mode === 'dark'), command.mode)
          break
        case 'capture':
          await page.screenshot({ path: command.path })
          break
        case 'close':
          return
        default:
          throw new Error('Unknown fixture command')
      }
      console.log('POINTER_ACK ' + JSON.stringify({ id: command.id, result }))
    }
  } finally {
    await app.evaluate(({ app }) => app.exit(0)).catch(() => {})
    await app.close().catch(() => {})
  }
}

main(process.argv[2]).catch(error => {
  console.error(error)
  process.exitCode = 1
})
