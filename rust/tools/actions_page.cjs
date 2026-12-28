// The Ask page doing an action, in a browser (run by actions_e2e.py): node actions_page.cjs <site> <token> <shots> [browser].
// Picks the mode in the chat, asks, answers its question with Allow once, and prints what it saw as JSON.
const {chromium} = require('playwright');
const [site, token, shots, browser] = process.argv.slice(2);

(async () => {
  const b = await chromium.launch(browser ? {executablePath: browser, args: ['--no-sandbox', '--disable-gpu', '--no-proxy-server']} : {});
  const saw = {errors: []};
  try {
    const page = await b.newPage({viewport: {width: 1400, height: 1000}, deviceScaleFactor: 2});
    page.on('pageerror', e => saw.errors.push(String(e)));
    await page.goto(`${site}/?token=${token}`, {waitUntil: 'networkidle'});
    await page.goto(`${site}/ask`, {waitUntil: 'networkidle'});
    await page.getByRole('button', {name: /Permission mode/}).first().click();
    await page.getByRole('option', {name: /Ask for everything/}).click();
    await page.waitForTimeout(500);
    await page.locator('[contenteditable=true]').first().click();
    await page.keyboard.type('Make a collection called Boats');
    await page.keyboard.press('Enter');
    const yes = page.getByRole('button', {name: 'Allow once'});
    await yes.first().waitFor({timeout: 30000});
    await page.waitForTimeout(500);
    await page.screenshot({path: `${shots}/ask-permission.png`});
    saw.asked = true;
    const done = page.getByText('Finished with that.');
    for (let i = 0; i < 80 && !(await done.count()); i++) {
      if (await yes.count()) {
        await yes.first().click().catch(() => {});
        saw.pressed = (saw.pressed || 0) + 1;
      }
      await page.waitForTimeout(300);
    }
    await page.waitForTimeout(700);
    await page.screenshot({path: `${shots}/ask-done.png`});
    saw.done = (await done.count()) > 0;
    saw.button = await page.getByRole('button', {name: /^Open .*Collections/}).or(page.getByRole('link', {name: /^Open .*Collections/})).count();
  } catch (e) {
    saw.failed = String(e).slice(0, 600);
    await b.contexts()[0]?.pages()[0]?.screenshot({path: `${shots}/ask-failed.png`}).catch(() => {});
  } finally {
    await b.close();
  }
  console.log(JSON.stringify(saw));
})();
