// Keep the upstream Electron download directory inside this run's disposable home.
const path = require('node:path')
const fs = require('node:fs')
const destination = path.join(process.env.HOME, 'Downloads')
fs.mkdirSync(destination, {recursive: true})
require('electron').app.setPath('downloads', destination)
require('../../out/main/index.js')
