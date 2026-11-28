// Prepare the same self-contained HTML workload before either measured application starts.
const fs = require('node:fs')
const path = require('node:path')
const esbuild = require('esbuild')
const postcss = require('postcss')
const tailwind = require('tailwindcss')

async function bundle() {
  const surface = JSON.parse(fs.readFileSync(0, 'utf8'))
  const directory = process.argv[2]
  const { code, files } = surface.payload
  fs.writeFileSync(path.join(directory, 'App.tsx'), code)
  for (const [name, contents] of Object.entries(files)) {
    // The fixture consists of flat modules in a disposable source directory.
    if (path.basename(name) !== name) throw new Error('Unexpected fixture module path')
    fs.writeFileSync(path.join(directory, name), contents)
  }
  const entry = [
    "import React from 'react'",
    "import {createRoot} from 'react-dom/client'",
    "import App from './App'",
    "createRoot(document.getElementById('root')).render(<App/>)",
  ].join(';')
  const result = await esbuild.build({
    stdin: { contents: entry, resolveDir: directory, loader: 'tsx' },
    nodePaths: [path.join(process.cwd(), 'node_modules')],
    format: 'iife',
    jsx: 'automatic',
    minify: true,
    bundle: true,
    write: false,
    define: { 'process.env.NODE_ENV': '"production"' },
  })
  const content = [code, ...Object.values(files)].map(raw => ({ raw, extension: 'tsx' }))
  const styles = await postcss([
    tailwind({ content, darkMode: 'class', corePlugins: { preflight: false } }),
  ]).process('@tailwind utilities;', { from: undefined })
  const js = result.outputFiles[0].text.replace(/<\/script/gi, '<\\/script')
  const preflight = fs.readFileSync(require.resolve('tailwindcss/lib/css/preflight.css'), 'utf8')
  surface.payload = {
    mode: 'html',
    tailwind: false,
    css: preflight + '\n' + styles.css,
    html: '<div id="root"></div><script>' + js + '</script>',
  }
  process.stdout.write(JSON.stringify(surface))
}

bundle().catch(error => {
  console.error(error)
  process.exitCode = 1
})
