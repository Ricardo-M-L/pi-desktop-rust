// Drive the upstream Review gutter, editor chip and loopback assistant reply in the actual window.
const assert = require('node:assert/strict')
const { createInterface } = require('node:readline')
const { openWorkspace, openGitReview } = require('./review_reference.cjs')

const file = 'review files/合并 notes.txt'
const name = '合并 notes.txt'
const receipt = 'PI_REVIEW_LINE_RECEIPT'

async function main() {
  const page = await openWorkspace(process.argv[2])
  await openGitReview(page)
  const editor = page.locator('[data-composer-root] .rich-input:visible').first()
  const row = page.locator('.review-file-row').filter({ has: page.getByText(name, { exact: true }) })
  await row.click()
  const newLine = page.locator('[class~="group/line"]').filter({ has: page.getByText('added-only-line', { exact: true }) })
  const add = newLine.locator('.line-gutter-add')
  await newLine.hover()
  await add.waitFor({ state: 'visible' })
  await editor.click()
  assert.equal((await editor.textContent()).replace(/\u200b/g, '').trim(), '')
  const chip = editor.locator('.rich-attachment-chip--line-ref')
  const commands = createInterface({ input: process.stdin })
  console.log('READY')
  for await (const line of commands) {
    if (line !== 'RUN' && JSON.parse(line).action !== 'run') throw Error('Expected RUN')
    await page.keyboard.insertText('左侧 RIGHT')
    async function beforeRight() {
      for (let i = 0; i < 'RIGHT'.length; i++) await page.keyboard.press('ArrowLeft')
    }
    async function insert() {
      await newLine.hover()
      await add.click()
      await chip.waitFor({ state: 'visible' })
      assert.equal(await chip.getAttribute('data-attachment-path'), file)
      assert.equal(await chip.getAttribute('data-attachment-line'), '3')
      assert.equal(await chip.locator('.rich-attachment-name').textContent(), name + ':3')
    }
    await beforeRight()
    await insert()
    await chip.hover()
    await chip.locator('.rich-attachment-remove').click()
    await chip.waitFor({ state: 'detached' })
    await editor.click()
    await page.keyboard.press('End')
    await beforeRight()
    await insert()
    await editor.press('Enter')
    await page.getByText(receipt, { exact: true }).last().waitFor({ state: 'visible' })
    console.log('DONE')
  }
}

main().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
