// Exercise the original xterm UI in a private profile prepared by terminal_restart.py.
const fs = require('node:fs/promises')
const path = require('node:path')
const { _electron: electron } = require('playwright')

async function main() {
  const [home] = process.argv.slice(2)
  const project = path.join(home, 'project')
  const profile = path.join(home, 'profile')
  const app = await electron.launch({
    executablePath: require('electron'),
    args: [path.resolve('out/main/index.js'), '--user-data-dir=' + profile, '--lang=en-US'],
    env: process.env,
    cwd: project,
  })
  try {
    const page = await app.firstWindow()
    await page.waitForFunction(() => Boolean(window.__piE2E?.useUIStore))
    await page.locator('button[aria-label="New session"]').first().click()
    await page.locator('[contenteditable="true"]').last().click()
    const drawer = page.locator('.terminal-drawer')
    const rows = drawer.locator('.xterm-rows')
    const terminals = drawer.locator('.xterm')
    async function write(command) {
      await page.keyboard.type(command)
      await page.keyboard.press('Enter')
    }
    await page.keyboard.press('Control+Backquote')
    try {
      await terminals.first().click({timeout:12000})
    } catch (err) {
      throw new Error('Could not open original terminal: ' + (await page.locator('body').innerText()).slice(-1000), {cause:err})
    }
    await write("printf 'KEEP_%s\\n' SIBLING; echo $$ > first-pid")
    await rows.first().getByText('KEEP_SIBLING', {exact:false}).waitFor()
    await drawer.getByRole('button', {name:'Split right', exact:true}).click()
    await page.getByRole('menuitem').first().click()
    await terminals.nth(1).click()
    await write("printf 'KEEP_%s\\n' FINAL; exit 37")
    const exited = drawer.getByText('Process exited (37) · Press Enter to restart', {exact:true})
    await exited.waitFor()
    await rows.nth(1).getByText('KEEP_FINAL', {exact:false}).waitFor()
    await page.keyboard.type('touch unexpected')
    await terminals.first().click()
    await write("echo $$ > still-running-pid; printf 'STILL_%s\\n' LIVE")
    await rows.first().getByText('STILL_LIVE', {exact:false}).waitFor()
    await terminals.nth(1).click()
    await page.keyboard.press('Enter')
    await exited.waitFor({state:'hidden'})
    await write("echo $$ > restarted-pid; printf 'NEW_%s\\n' SHELL")
    await rows.nth(1).getByText('NEW_SHELL', {exact:false}).waitFor()
    if ((await rows.nth(1).innerText()).includes('KEEP_FINAL')) throw new Error('Old output survived restart')
    if (await rows.count() !== 2) throw new Error('Split was lost')
    const pid = async name => (await fs.readFile(path.join(project,name),'utf8')).trim()
    if (await pid('first-pid') !== await pid('still-running-pid')) throw new Error('Sibling shell changed')
    const starts = (await fs.readFile(path.join(home,'shell-starts'),'utf8')).trim().split('\n')
    if (starts.length !== 3 || new Set(starts).size !== 3 || starts[2] !== await pid('restarted-pid')) throw new Error('Incorrect shell starts')
    if (await fs.access(path.join(project,'unexpected')).then(()=>true,()=>false)) throw new Error('Exited input reached shell')
    console.log(JSON.stringify({exitMessage: 'Process exited (37) · Press Enter to restart', shellStarts:3, retainedText:'KEEP_FINAL', restartedText:'NEW_SHELL', siblingPidUnchanged:true, workspaceVerified:true, exitedInputDiscarded:true}))
  } finally {
    await app.evaluate(({app}) => app.exit(0)).catch(() => {})
    await app.close().catch(() => {})
  }
}
main().catch(error => { console.error(error); process.exitCode=1 })
