// Exercise xterm search and the selected-output button in an isolated Electron profile.
const { _electron: electron } = require('playwright')
const path = require('node:path')
const fs = require('node:fs/promises')

async function main() {
  const [home] = process.argv.slice(2)
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [path.resolve('out/main/index.js'), '--user-data-dir=' + path.join(home, 'profile'), '--lang=en-US'],
    cwd: path.join(home, 'project'),
    env: process.env,
  })
  try {
    const page = await app.firstWindow()
    await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
    await page.getByRole('button', { name: 'New session', exact: true }).first().click()
    const editor = page.locator('[contenteditable="true"]').last()
    await editor.click()
    await page.keyboard.press('Control+Backquote')
    const drawer = page.locator('.terminal-drawer')
    const terminal = drawer.locator('.xterm').first()
    const rows = drawer.locator('.xterm-rows').first()
    const search = drawer.getByPlaceholder('Find…')

    async function printFixture(script, marker) {
      await terminal.click()
      await page.keyboard.type('sh ./' + script)
      await page.keyboard.press('Enter')
      await rows.getByText(marker, { exact: false }).waitFor()
    }

    async function selectionBoxes() {
      const boxes = drawer.locator('.xterm-selection > div')
      await boxes.first().waitFor({ state: 'visible', timeout: 3000 })
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
      return boxes.evaluateAll(nodes => nodes.map(node => {
        const rect = node.getBoundingClientRect()
        return [rect.x, rect.y, rect.width, rect.height]
      }).filter(box => box[2] && box[3]))
    }

    async function sendMatch(key, needle) {
      await search.focus()
      await search.press(key)
      const boxes = await selectionBoxes()
      await drawer.getByRole('button', { name: 'Put the selected output in the composer', exact: true }).click()
      await page.waitForFunction(value =>
        [...document.querySelectorAll('[contenteditable="true"]')].at(-1).innerText.toLowerCase().includes(value),
      needle)
      const draft = (await editor.innerText()).replace(/\n+$/, '')
      await editor.focus()
      await page.keyboard.press('Meta+a')
      await page.keyboard.press('Backspace')
      if ((await editor.innerText()).trim()) throw new Error('Draft was not cleared')
      return { draft, boxes }
    }

    await printFixture('emit-line', 'RIGHT_GUARD')
    await page.keyboard.press('Meta+f')
    await search.fill('piquery')
    const drafts = []
    for (const key of ['Enter', 'Enter', 'Shift+Enter']) {
      const match = await sendMatch(key, 'piquery')
      drafts.push(match.draft)
    }

    await printFixture('emit-wide', 'WIDE_READY')
    await search.fill('W界Q')
    const wrapped = await sendMatch('Enter', '界')
    await search.focus()
    await search.press('Enter')
    const wideSelectionBoxes = [wrapped.boxes, await selectionBoxes()]
    if (!wrapped.boxes.length || JSON.stringify(wrapped.boxes) !== JSON.stringify(wideSelectionBoxes[1])) {
      throw new Error('The hard line break gave a second match: ' + JSON.stringify(wideSelectionBoxes))
    }
    await search.press('Escape')
    await search.waitFor({ state: 'hidden' })
    await page.keyboard.type('stty size > after-find')
    await page.keyboard.press('Enter')
    const result = path.join(home, 'project', 'after-find')
    let after = ''
    const end = Date.now() + 5000
    while (!after.trim() && Date.now() < end) {
      after = await fs.readFile(result, 'utf8').catch(() => '')
      if (!after.trim()) await new Promise(resolve => setTimeout(resolve, 25))
    }
    if (!after.trim()) throw Error('Escape did not return keyboard focus to the shell')
    console.log(JSON.stringify({ drafts, wideDrafts: [wrapped.draft], wideSelectionBoxes }))
  } finally {
    await app.evaluate(({ app }) => app.exit(0)).catch(() => {})
    await app.close().catch(() => {})
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
