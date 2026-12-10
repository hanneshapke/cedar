// Where the share page (share.html) finds its service, cedar-share (share/README.md in the
// repository). Empty until one is deployed: the page then explains the program and says it has
// not started. No trailing slash.
//
// The token numbers the page shows ("up to 8 million tokens") come from the service: its credit
// divided by its model's price (SHARE_MODEL_NAME, SHARE_MODEL_CENTS_PER_MTOK). Before the service
// answers, share.html uses the same defaults; the home page's banner (i18n/index.js, index.share.*)
// spells the numbers out, so change it there too if the model or the credit changes.
window.CEDAR_SHARE_API = 'https://share.getcedar.io';
