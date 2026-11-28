// Feed a synthetic MediaStream into the upstream dictation UI and real MediaRecorder.
const fs = require('node:fs/promises')
const path = require('node:path')
const { setTimeout: delay } = require('node:timers/promises')
const { createInterface } = require('node:readline')
const { chromium } = require('playwright')

async function main() {
  const [profile, duration, audioFile] = process.argv.slice(2)
  let port
  for (let i = 0; i < 300 && !port; i++) {
    try { port = (await fs.readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0] }
    catch { await delay(100) }
  }
  const browser = await chromium.connectOverCDP('http://127.0.0.1:' + port)
  const context = browser.contexts()[0]
  const page = context.pages()[0] || await context.waitForEvent('page')
  page.setDefaultTimeout(10000)
  await page.locator('.sidebar-project-row[data-workspace$="/project"] .sidebar-project-hit').first().click()
  const mic=page.locator('[data-pi-slot="composer-voice-btn"]').last()
  await mic.waitFor({state:'visible'})
  await page.waitForFunction(()=>!document.querySelector('[data-pi-slot="composer-voice-btn"]').disabled)
  const encoded = (await fs.readFile(audioFile)).toString('base64')
  await page.evaluate(async base64 => {
    const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0))
    const ctx = new AudioContext({ sampleRate: 48000 })
    const buffer = await ctx.decodeAudioData(bytes.buffer)
    // Provide only a generated stream. The upstream MediaRecorder and transport remain active.
    navigator.mediaDevices.getUserMedia = async constraints => {
      if (!constraints.audio || constraints.video) throw new Error('Expected microphone-only input')
      await ctx.resume()
      const source = ctx.createBufferSource()
      source.buffer = buffer
      source.loop = true
      const destination = ctx.createMediaStreamDestination()
      source.connect(destination)
      source.start()
      return destination.stream
    }
  }, encoded)
  const input=createInterface({input:process.stdin})
  console.log('READY')
  for await (const command of input) {
    if(command!=='RECORD')continue
    await mic.focus()
    await page.keyboard.press('Enter')
    try { await page.locator('.composer-voice-mic-wrap.is-recording').waitFor({timeout:6000}) }
    catch(e){ console.error('voice startup',await mic.getAttribute('title'), await page.locator('body').innerText().then(t=>t.slice(-1200)));throw e }
    await delay(Number(duration)*1000)
    await mic.focus()
    await page.keyboard.press('Enter')
    await page.waitForFunction(()=>document.querySelector('[data-pi-slot="composer-input"]')?.textContent?.trim()==='local transcript')
    console.log('TRANSCRIBED')
    return
  }
}
main().then(()=>process.exit(0)).catch(e=>{console.error(e);process.exit(1)})
