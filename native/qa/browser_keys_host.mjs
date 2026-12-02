// The isolated fixture sends keys to its own AppKit window through this private FIFO.
import { createReadStream } from 'node:fs'
import { createRequire } from 'node:module'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'
import { app, BrowserWindow, webContents } from 'electron'

const pipe = createReadStream(process.env.PI_REFERENCE_KEY_PIPE, { flags: 'r+', encoding: 'utf8' })
const post = createRequire(import.meta.url)(process.env.PI_REFERENCE_APPKIT)
const keys = {
  plus: [24, '=', 1], minus: [27, '-', 1], reset: [29, '0', 1], find: [3, 'f', 1], address: [37, 'l', 1],
  Down: [125, '\uf701', 0], Up: [126, '\uf700', 0],
  s: [1, 's', 0], h: [4, 'h', 0], o: [31, 'o', 0], r: [15, 'r', 0], e: [14, 'e', 0],
  Enter: [36, '\r', 0], 'Shift+Enter': [36, '\r', 2], Escape: [53, '\x1b', 0],
}
async function listen() {
  for await (const line of createInterface({ input: pipe })) {
    if (!Object.hasOwn(keys, line)) continue
    const win = BrowserWindow.getAllWindows()[0]
    if (!win) continue
    if (keys[line][2] === 1) {
      const page = webContents.getAllWebContents().find(w => /^http:\/\/127\.0\.0\.1:\d+\/notes$/.test(w.getURL()))
      if (!page) continue
      win.focus()
      if (!page.isFocused()) page.focus()
    } else if (line === 's' && !win.webContents.isFocused()) {
      // In a locked session, DOM focus can move before the host becomes the native first responder.
      win.webContents.focus()
    }
    post(win.getNativeWindowHandle(), ...keys[line])
  }
}
// Preserve the original app root so its preview worker and other packaged files resolve normally.
app.setAppPath(fileURLToPath(new URL('../../', import.meta.url)))
import('../../out/main/index.js').then(listen).catch(error => { console.error(error); process.exitCode = 1 })
