// Regenerate from the upstream app's locked npm dependencies. Native builds use the committed files.
const fs = require('node:fs');
const path = require('node:path');
const {buildSync} = require('esbuild');

function write(name, contents) {
  fs.writeFileSync(path.join(__dirname, name), contents);
}

const packages = ['react', 'react-dom', 'react-dom/client', 'react/jsx-runtime', 'clsx', 'tailwind-merge'];
const imports = packages.map((name, i) => 'import * as p' + i + ' from ' + JSON.stringify(name));
const globals = packages.map((name, i) => JSON.stringify(name) + ':p' + i);
const source = imports.join('\n') + '\nwindow.canvasPackages={' + globals.join(',') + '};window.React=p0.default;';
const runtime = buildSync({
  stdin: {contents: source, resolveDir: process.cwd()},
  bundle: true,
  minify: true,
  write: false,
  format: 'iife',
  define: {'process.env.NODE_ENV': '"production"'},
});
const wrappers = Object.fromEntries(packages.map(name => {
  const keys = Object.keys(require(name)).filter(key => key !== 'default' && /^[A-Za-z_$][\w$]*$/.test(key));
  return [name, 'const p=window.canvasPackages[' + JSON.stringify(name) + '];export default p.default??p;' +
    'export const {' + keys.join(',') + '}=p;'];
}));
write('packages.json', JSON.stringify(wrappers));

const groups = new Map();
const icons = require('lucide-react');
for (const [name, icon] of Object.entries(icons)) {
  if (icon === icons.Icon || !/^[A-Z]\w*$/.test(name) || typeof icon?.render !== 'function') continue;
  const nodes = icon.render({}, null)?.props?.iconNode;
  if (!Array.isArray(nodes)) continue;
  const key = JSON.stringify(nodes);
  const names = groups.get(key) || [];
  names.push(name);
  groups.set(key, names);
}
write('icons.txt', [...groups].map(([nodes, names]) => names.sort().join(',') + '\t' + nodes + '\n').join(''));

write('preflight.css', fs.readFileSync(require.resolve('tailwindcss/lib/css/preflight.css')));
// Tailwind 3.4 added the darkest shades after the original Encre v3 palette shipped.
const palette = require('tailwindcss/resolveConfig')({content: []}).theme.colors;
write('shades.txt', Object.entries(palette).filter(([, colors]) => colors?.[950])
  .map(([name, colors]) => name + '-950 ' + colors[950] + '\n').join(''));

const licenseFiles = {
  react: 'LICENSE', 'react-dom': 'LICENSE', scheduler: 'LICENSE', clsx: 'license',
  'tailwind-merge': 'LICENSE.md', 'lucide-react': 'LICENSE', tailwindcss: 'LICENSE',
};
const notices = Object.entries(licenseFiles).map(([name, file]) => {
  const dir = path.join(process.cwd(), 'node_modules', name);
  const {version} = JSON.parse(fs.readFileSync(path.join(dir, 'package.json')));
  return name + ' ' + version + '\n' + fs.readFileSync(path.join(dir, file), 'utf8');
}).join('\n');
write('LICENSES.txt', notices);
// Release executables embed runtime.js directly, including the complete third-party notices.
write('runtime.js', runtime.outputFiles[0].text + '\n/*!\n' + notices.replaceAll('*/', '* /') + '\n*/\n');
