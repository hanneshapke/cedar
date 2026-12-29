'use strict';

// What a page asks the Cedar desktop app for. The page gets no access to the app: it sends the
// window to an address under /__cedar-app/, which the app catches instead of loading (see
// desktop/src/window.rs), so the page stays where it is. What came of it the app says with an
// event, or by calling the script that asked. Every UI loads this file.
//
// An address set right behind another takes its place, and the app sees only the last one. So all
// that a page asks for goes through here, one request after the other. And an address set while the
// page loads cuts that short, even one the app catches: what a page asks by itself as it opens waits
// for the end of it (`onceLoaded`). What a person clicks doesn't: they may leave the page before.

const cedarAskApp = (() => {
  /** How long the app gets to catch a request before the next one leaves. */
  const GAP_MS = 120;
  /** How long `onceLoaded` waits for the page to load: a picture from elsewhere can take minutes. */
  const LOAD_MS = 5000;
  let queue = Promise.resolve();
  const loaded = new Promise((resolve) => {
    window.addEventListener('load', resolve);
    setTimeout(resolve, LOAD_MS);
  });

  function ask(address) {
    queue = queue.then(() => new Promise((resolve) => {
      window.location.href = address;
      setTimeout(resolve, GAP_MS);
    }));
    return queue;
  }

  /**
   * Ask the app for `address`, once what was asked before is through, and with `onceLoaded` not
   * before the page has loaded. Resolves when the app has had the time to catch it. Only for what
   * the app says it can do (its `window.__CEDAR_…__` flags): anywhere else the window would leave
   * the page.
   */
  return (address, { onceLoaded = false } = {}) => (onceLoaded ? loaded.then(() => ask(address)) : ask(address));
})();
