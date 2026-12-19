'use strict';
const assert = require('node:assert/strict');

async function verifySessionReturn({page, url, reviewer, admin, fill, click}) {
  const marker = 'Черновик для повторного входа';
  const other = await page.browserContext().newPage();
  try {
    async function signOutInOtherTab() {
      await other.bringToFront();
      await other.goto(url, {waitUntil:'domcontentloaded'});
      await other.waitForSelector('#networkLogoutBtn:not([hidden])');
      await click(other, '#networkLogoutBtn');
      await other.waitForSelector('#networkLoginModal.open');
      await page.bringToFront();
      await page.waitForSelector('#networkLoginModal.open');
      await page.waitForFunction(() => [...document.querySelector('#networkLoginUser').options].some(option => Number(option.value) > 0));
      assert.equal(await page.$eval('#projectName', input => input.value), '');
    }
    async function signIn(user) {
      await fill(page, '#networkEnterprise', '*');
      await fill(page, '#networkLoginUser', String(user.id));
      await fill(page, '#networkLoginPin', '837492');
      await click(page, '#networkLoginBtn');
      await page.waitForFunction(() => !document.getElementById('networkLoginModal').classList.contains('open') && !document.getElementById('networkLogoutBtn').hidden, {polling:100});
    }
    await page.bringToFront();
    await click(page, '#registryTab');
    await fill(page, '#projectName', marker);
    await signOutInOtherTab();
    await signIn(reviewer);
    assert.equal(await page.$eval('#projectName', input => input.value), marker);
    await signOutInOtherTab();
    await signIn(admin);
    assert.equal(await page.$eval('#projectName', input => input.value), '');
    assert.equal(await page.$eval('#sessionEnterprise', el => el.textContent), 'Предприятие не назначено');
  } finally {
    await other.close();
  }
}
module.exports = {verifySessionReturn};
