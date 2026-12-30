// Draws the known icons for rust/images/data/icons.bin: each meaning in names.txt from three open sets, as PNGs named
// `<meaning>.<set>.<theme>.png`. Then: `cargo run --release --example icon_prints make DRAWINGS ../images/data/icons.bin`
// in rust/ml.
//
//   npm pack lucide-static@1.96.0 @material-design-icons/svg@0.14.15 @phosphor-icons/core@2.1.1   (unpack each)
//   node draw.js FOLDER_WITH_THE_THREE OUT
//
// names.txt: meaning | Lucide's name | Material's name | Phosphor's name.
const fs = require('fs');
const path = require('path');
const {chromium} = require('playwright');

const [from, out] = process.argv.slice(2);
const lucide = n => path.join(from, 'lucide-static-1.96.0/package/icons', `${n}.svg`);
const material = (kind, n) => path.join(from, 'material-design-icons-svg-0.14.15/package', kind, `${n}.svg`);
const phosphor = (kind, n) => path.join(from, 'phosphor-icons-core-2.1.1/package/assets', kind, `${n}${kind === 'regular' ? '' : '-' + kind}.svg`);

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({deviceScaleFactor: 2});
  fs.mkdirSync(out, {recursive: true});
  for (const line of fs.readFileSync(path.join(__dirname, 'names.txt'), 'utf8').trim().split('\n')) {
    const [name, l, m, p] = line.split('|');
    const sets = {
      lucide: lucide(l), matfill: material('filled', m), matout: material('outlined', m), matround: material('round', m),
      phreg: phosphor('regular', p), phfill: phosphor('fill', p), phbold: phosphor('bold', p)
    };
    for (const [set, file] of Object.entries(sets)) {
      const svg = fs.readFileSync(file, 'utf8').replace(/<\?xml.*?\?>/, '').replace(/<!--.*?-->/gs, '');
      const [ground, ink] = ['#f6f6f6', '#4a4a4a'];
      await page.setContent(`<style>svg{width:20px;height:20px}</style><div id="x" style="width:32px;height:32px;display:grid;place-items:center;color:${ink};fill:${ink};background:${ground}">${svg}</div>`);
      await page.locator('#x').screenshot({path: path.join(out, `${name.replace(/ /g, '_')}.${set}.l.png`)});
    }
  }
  await browser.close();
})();
