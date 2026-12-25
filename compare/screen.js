const { chromium } = require("playwright");

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
  await page.goto("file:///frames/screen.html");
  for (let frame = 0; frame < 480; frame += 1) {
    await page.evaluate((time) => window.at(time), frame / 30);
    await page.screenshot({ path: `/frames/${String(frame).padStart(4, "0")}.png` });
  }
  await browser.close();
})();
