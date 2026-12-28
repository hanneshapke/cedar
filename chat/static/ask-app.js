'use strict';

// What a page asks the Cedar desktop app for. The page gets no access to the app: it sends the
// window to an address under /__cedar-app/, which the app catches instead of loading (see
// desktop/src/window.rs), so the page stays where it is. What came of it the app says with an
// event, or by calling the script that asked. Every UI loads this file.
//
// An address set right behind another takes its place, and the app sees only the last one. So all
// that a page asks for goes through here, one request after the other. And an address set while the
// page loads cuts that short, even one the app catches: the first request waits for the end of it.

const cedarAskApp = (() => {
  /** How long the app gets to catch a request before the next one leaves. */
  const GAP_MS = 120;
  /** How long the first one waits for the page to load: a picture from elsewhere can take minutes. */
  const LOAD_MS = 5000;
  let queue = new Promise((resolve) => {
    window.addEventListener('load', resolve);
    setTimeout(resolve, LOAD_MS);
  });

  /**
   * Ask the app for `address`, once the page has loaded and what was asked before is through.
   * Resolves when the app has had the time to catch it. Only for what the app says it can do (its
   * `window.__CEDAR_…__` flags): anywhere else the window would leave the page.
   */
  return (address) => {
    queue = queue.then(() => new Promise((resolve) => {
      window.location.href = address;
      setTimeout(resolve, GAP_MS);
    }));
    return queue;
  };
})();
