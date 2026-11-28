// Exercise the original Electron renderer using normal controls and painted text.
const { createInterface } = require('node:readline')
const { openWorkspace, openGitReview } = require('./review_reference.cjs')

async function main() {
  const page = await openWorkspace(process.argv[2])
  const commands = createInterface({ input: process.stdin })
  console.log('READY')
  for await (const line of commands) {
    const { action, scope, name, marker, index, visible } = JSON.parse(line)
    const group = page.locator('.review-group').filter({
      has: page.locator('.review-group-header').getByText(scope || 'Staged', { exact: true }),
    })
    const row = group.locator('.review-file-row').filter({ hasText: name || '' })
    const file = group.locator('.review-file').filter({ has: page.locator('.review-file-row', { hasText: name || '' }) })
    if (action === 'open') {
      await openGitReview(page)
    } else if (action === 'bulk') {
      await page.getByRole('button', { name: visible ? 'Expand all' : 'Collapse all', exact: true }).click()
    } else if (action === 'row') {
      await row.click()
    } else if (action === 'verify') {
      const added = file.getByText(marker, { exact: true })
      if (visible) {
        await added.scrollIntoViewIfNeeded()
        // The marker must be painted inside the scroll viewport and hit-testable.
        await added.evaluate(element => new Promise((resolve, reject) => {
          const deadline = performance.now() + 4000
          const check = () => {
            const r = element.getBoundingClientRect()
            const hit = document.elementFromPoint(r.left + Math.min(12, r.width / 2), r.top + r.height / 2)
            if (r.width > 0 && r.height > 0 && hit && element.contains(hit)) resolve()
            else if (performance.now() > deadline) reject(Error('Diff marker is not painted: ' + element.textContent))
            else requestAnimationFrame(check)
          }
          check()
        }))
      } else {
        await added.waitFor({ state: 'detached' })
      }
    } else if (action === 'hunk') {
      await file.getByRole('button', { name: scope === 'Staged' ? 'Unstage this hunk' : 'Stage this hunk', exact: true }).nth(index - 1).click()
    } else {
      throw Error('Unexpected action ' + action)
    }
    console.log('DONE')
  }
}
main().then(() => process.exit(0)).catch(error => { console.error(error); process.exit(1) })
