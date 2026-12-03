const fs = require('node:fs')
const path = require('node:path')
const readline = require('node:readline')
const { _electron: electron } = require('playwright')

async function run(home) {
  const app = await electron.launch({
    executablePath: require('electron'), cwd:path.join(home,'project'), env:process.env,
    args:[path.resolve('out/main/index.js'),'--user-data-dir='+path.join(home,'profile'),'--lang=en-US'],
  })
  try {
    const page=await app.firstWindow()
    page.setDefaultTimeout(6500)
    await page.getByRole('button',{name:'Settings',exact:true}).first().waitFor()
    await page.waitForFunction(()=>Boolean(window.__piE2E?.useUIStore))
    const dialog=page.getByRole('dialog',{name:'Command palette'})
    const search=dialog.getByPlaceholder('Type a command…')
    const rows=dialog.getByRole('option')
    for await (const line of readline.createInterface({input:process.stdin})) {
      const {op,id,key,text,binding,panel}=JSON.parse(line)
      let result=true
      if (op==='pid') result=await app.evaluate(()=>process.pid)
      else if (op==='workspace') {
        const project=path.join(home,'project'), file=fs.readFileSync(path.join(home,'session-path'),'utf8')
        await page.evaluate(p=>window.__piE2E.ipcClient.invoke('workspace.open',{path:p,awaitWorker:false}),project)
        for(let i=0;i<3;i++){
          await page.evaluate(({project,file})=>window.dispatchEvent(new CustomEvent('pi-desktop:open-session',{
            detail:{workspaceId:project,sessionFile:file}})),{project,file})
          if(await page.waitForFunction(f=>window.__piE2E.useUIStore.getState().historySessionFile===f,file,{timeout:2000}).catch(()=>null)) break
          if(i===2) throw Error('Could not select saved session')
        }
      } else if (op==='palette') {
        await page.keyboard.press(key||'Meta+k')
        await search.waitFor()
        await page.waitForFunction(()=>document.activeElement?.getAttribute('aria-autocomplete')==='list')
      } else if (op==='rows'){
        result=await rows.evaluateAll(list=>list.map(r=>({label:r.querySelector('button span')?.textContent||'',
          active:r.getAttribute('aria-selected')==='true'})))
      } else if (op==='query'){
        await search.fill(text)
      } else if (op==='press'){
        await page.keyboard.press(key)
      } else if (op==='panel'){
        await dialog.waitFor({state:'hidden'})
        await page.waitForFunction(p=>window.__piE2E.useUIStore.getState().activePanel===p,panel)
      } else if (op==='exercise'){
        await page.keyboard.press('Meta+k'); await search.waitFor()
        await search.fill('status')
        await rows.filter({hasText:'Open Run panel'}).waitFor()
        await page.keyboard.press('Enter');await dialog.waitFor({state:'hidden'})
        await page.waitForFunction(()=>window.__piE2E.useUIStore.getState().activePanel==='run')
      } else if (op==='help'){
        await page.getByRole('dialog',{name:'Keyboard shortcuts'}).waitFor()
      } else if(op==='record'){
        const button=page.getByRole('button',{name:binding,exact:true})
        await button.click();await page.keyboard.press(key)
      } else if(op==='saved'){
        result=await page.evaluate(()=>JSON.parse(localStorage.getItem('pi-desktop:shortcut-bindings')))
      } else if(op==='quit')return
      else throw Error('Unknown command '+op)
      console.log('POINTER_ACK '+JSON.stringify({id,result}))
    }
  } finally {
    await app.evaluate(({app})=>app.exit(0)).catch(()=>{})
    await app.close().catch(()=>{})
  }
}
run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1})
