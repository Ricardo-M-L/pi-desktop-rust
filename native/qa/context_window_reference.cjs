const fs = require('node:fs')
const path = require('node:path')
const readline = require('node:readline')
const { _electron: electron } = require('playwright')

async function main(home) {
  const app = await electron.launch({
    executablePath: require('electron'), args: [path.resolve('out/main/index.js'),
      '--user-data-dir='+path.join(home,'profile'),'--lang=en-US'],
    cwd:path.join(home,'project'),env:process.env,
  })
  try {
    const page = await app.firstWindow()
    page.setDefaultTimeout(7000)
    await page.waitForFunction(()=>Boolean(window.__piE2E?.useUIStore))
    const rows=page.locator('.context-segment-row')
    for await (const line of readline.createInterface({input:process.stdin})) {
      const {op,id,open} = JSON.parse(line)
      let result=true
      if (op==='pid') result=await app.evaluate(()=>process.pid)
      else if (op==='open') {
        const file=fs.readFileSync(path.join(home,'session-path'),'utf8')
        const project=path.join(home,'project')
        await page.waitForFunction(()=>window.__piE2E.useUIStore.getState().rightPanelCatalog.some(p=>p.id==='context'))
        await page.evaluate(project=>window.__piE2E.ipcClient.invoke('workspace.open',{path:project,awaitWorker:false}),project)
        for (let attempt=0;attempt<3;attempt++) {
          await page.evaluate(({file,project})=>{
            window.dispatchEvent(new CustomEvent('pi-desktop:open-session',{
              detail:{workspaceId:project,sessionFile:file},
            }))
          },{file,project})
          const selected=await page.waitForFunction(file=>window.__piE2E.useUIStore.getState().historySessionFile===file,file,
            {timeout:2200}).catch(()=>null)
          if (selected) break
          if (attempt===2) throw Error('Could not open the saved reference session')
        }
        await page.evaluate(()=>{
          const s=window.__piE2E.useUIStore.getState()
          s.setActivePanel('context')
          s.revealRightPanel()
        })
        await rows.first().waitFor()
        result=await rows.count()
      } else if (op==='toggle') {
        const row=rows.nth(4)
        if (!(await row.innerText()).includes('read')) throw Error('Wrong segment')
        await row.click()
        await page.getByTestId('context-message-body').waitFor({state:open?'visible':'hidden'})
      } else if (op==='refresh') {
        await page.getByTitle('Refresh',{exact:true}).last().click()
        await page.waitForFunction(()=>document.querySelectorAll('.context-segment-row').length===1007)
      } else if (op==='quit') return
      else throw Error('Unknown action '+op)
      console.log('POINTER_ACK '+JSON.stringify({id,result}))
    }
  } finally {
    await app.evaluate(({app})=>app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
main(process.argv[2]).catch(error=>{console.error(error);process.exitCode=1})
