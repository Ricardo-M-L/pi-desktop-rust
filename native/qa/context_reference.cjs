// Compare saved and live Rust projections against the Electron app's own projection code.
const fs = require('node:fs')
const path = require('node:path')
const esbuild = require('esbuild')
const Module = require('node:module')

async function main() {
  const [file, inputs] = process.argv.slice(2)
  const { SessionManager } = await import('@earendil-works/pi-coding-agent')
  const source = esbuild.buildSync({
    entryPoints: [path.resolve(__dirname, '../../packages/shared/session-context-preview.ts')],
    bundle: true, write: false, platform: 'node', format: 'cjs',
  }).outputFiles[0].text
  const projection = new Module()
  projection._compile(source, 'context-preview.cjs')
  const { buildSessionContextPreview } = projection.exports
  const options = JSON.parse(fs.readFileSync(inputs,'utf8'))
  const output = options.map(input => {
    if (!input.messages) {
      const session = SessionManager.open(file)
      if (input.leaf === null) session.resetLeaf()
      else if (typeof input.leaf === 'string') {
        const leaf = input.leaf.startsWith('desktop-legacy/')
          ? session.getEntries()[Number(input.leaf.split('/')[1])].id : input.leaf
        session.branch(leaf)
      }
      input.sessionId = session.getSessionId()
      input.messages = session.buildSessionContext().messages
    }
    return buildSessionContextPreview({ ...input, sessionFile: input.sessionFile || file })
  })
  process.stdout.write(JSON.stringify(output))
}
main().catch(error => { console.error(error); process.exitCode=1 })
