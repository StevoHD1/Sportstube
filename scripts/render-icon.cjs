// Renders apple/Icon/AppIcon.svg to the app icon PNGs (needs Playwright).
const { chromium } = require('playwright');
const { readFileSync } = require('node:fs');
const path = require('node:path');

const root = path.join(__dirname, '..');
const svg = readFileSync(path.join(root, 'apple/Icon/AppIcon.svg'), 'utf8');
const out = path.join(root, 'apple/SportsTube/Assets.xcassets/AppIcon.appiconset');

(async () => {
const browser = await chromium.launch();
const page = await browser.newPage();
for (const size of [16, 32, 64, 128, 256, 512, 1024]) {
  await page.setViewportSize({ width: size, height: size });
  await page.setContent(
    `<html><body style="margin:0;background:transparent">` +
    svg.replace('width="1024" height="1024"', `width="${size}" height="${size}"`) +
    `</body></html>`);
  await page.screenshot({ path: path.join(out, `icon_${size}.png`), omitBackground: true });
}
await browser.close();
})();
