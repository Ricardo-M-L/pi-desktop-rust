// Drive the original renderer and observe the byte stream in its actual PTY child.
const fs = require('node:fs/promises')
const path = require('node:path')
const { _electron: electron } = require('playwright')

async function main(home) {
  const project = path.join(home, 'project')
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [path.resolve('out/main/index.js'), '--user-data-dir=' + path.join(home, 'profile'), '--lang=en-US'],
    cwd: project, env: process.env,
  })
  try {
    const page = await app.firstWindow()
    const rows = page.locator('.terminal-drawer .xterm-rows').first()
    await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
    await page.getByRole('button', { name:'New session', exact:true }).first().click()
    await page.locator('[contenteditable="true"]').last().click()
    await page.keyboard.press('Control+Backquote')
    await page.locator('.terminal-drawer .xterm').first().click()
    await page.keyboard.type('python3 key_capture.py')
    await page.keyboard.press('Enter')
    const line = n => `KEY_ROW_${String(n).padStart(4, '0')}_END`
    const visible = async (index, present = true) => {
      await rows.getByText(line(index), {exact:false}).waitFor({state:present ? 'visible' : 'hidden', timeout:7000})
    }
    await rows.getByText('KEY_ROW_', {exact:false}).first().waitFor()
    const size = JSON.parse(await fs.readFile(path.join(project, 'ready.json'),'utf8'))
    const edge = size.total - size.rows + 1
    await visible(size.total-1)
    await page.keyboard.press('Shift+PageUp')
    await visible(edge)
    await visible(edge+1,false)
    await visible(edge-size.rows+1)
    await visible(edge-size.rows,false)
    await page.keyboard.press('Shift+PageDown')
    await visible(size.total-1)
    const cases = JSON.parse(await fs.readFile(path.join(project,'cases.json'),'utf8'))
    // One keypress per case. The Python verifier reads the raw child output independently.
    for (const item of cases) {
      await page.keyboard.press(item.web)
      if (item.application) await rows.getByText('APPLICATION_CURSOR_ON', {exact:false}).waitFor()
    }
    // A final ASCII key lets the parent distinguish dropped keys from pending PTY input.
    await page.keyboard.type('~DONE~')
    await rows.getByText('KEY_CAPTURE_DONE', {exact:false}).waitFor()
    console.log(JSON.stringify({rows:size.rows, page_moved_exact_rows:size.rows-1}))
  } finally {
    await app.evaluate(({app})=>app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
main(process.argv[2]).catch(error => { console.error(error); process.exitCode=1 })
