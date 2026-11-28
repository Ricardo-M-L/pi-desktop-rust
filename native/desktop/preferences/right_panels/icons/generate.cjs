// Regenerate from the locked original renderer packages with node generate.cjs.
const fs = require('node:fs');
const path = require('node:path');
const React = require('react');
const { renderToStaticMarkup } = require('react-dom/server');
const { buildSync } = require('esbuild');
const Module = require('node:module');
const sharp = require('sharp');
const source = path.resolve(__dirname, '../../../../../src/renderer/src/components/icons');
function rendererModule(file) {
  const filename = path.join(source, file);
  const { outputFiles } = buildSync({
    entryPoints: [filename], bundle: true, write: false, platform: 'node',
    format: 'cjs', jsx: 'automatic', mainFields: ['module', 'main'],
    external: ['react', 'react/*', 'react-dom', 'react-dom/*'],
  });
  const compiled = new Module(filename, module);
  compiled.paths = module.paths;
  compiled._compile(outputFiles[0].text, filename);
  return compiled.exports;
}

async function generate() {
  const { LEGACY_ICON_ALIASES } = rendererModule('icon-names.ts');
  const names = [...new Set(Object.values(LEGACY_ICON_ALIASES))].sort();
  const cells = 12;
  const cell = 32;
  const aliases = Object.entries(LEGACY_ICON_ALIASES).map(([alias, name]) => [alias.toLowerCase(), names.indexOf(name)]);
  aliases.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  fs.writeFileSync(path.join(__dirname, 'indices.rs'), '&[\n' +
    aliases.map(([alias, index]) => '    ("' + alias + '", ' + index + '),\n').join('') + ']\n');
  for (const theme of ['phosphor', 'lucide', 'fluent', 'hugeicons', 'iconoir']) {
    const icons = rendererModule('themes/' + theme + '.tsx')[theme + 'Icons'];
    const markup = names.map((name, i) => {
      const props = theme === 'fluent' ? {} : { strokeWidth: 1.65 };
      if (theme === 'phosphor') props.weight = 'regular';
      const svg = renderToStaticMarkup(React.createElement(icons[name], { ...props, color: 'white', width: 32, height: 32 }));
      return '<g transform="translate(' + ((i % cells) * cell) + ' ' + (Math.floor(i / cells) * cell) + ')">' + svg + '</g>';
    });
    const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + cells * cell + '" height="' +
      Math.ceil(names.length / cells) * cell + '" color="white">' + markup.join('') + '</svg>';
    // The rail tints its icons to the active theme foreground at draw time.
    await sharp(Buffer.from(svg)).png({ palette: true, colours: 128 }).toFile(path.join(__dirname, theme + '.png'));
  }
}
generate().catch(error => { console.error(error); process.exitCode = 1; });
