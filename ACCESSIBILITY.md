# Accessibility

Cedar should work for everybody, with a keyboard, a screen reader, large text or a magnified
screen. The target for the web chat and the iPhone and Android apps is
[WCAG 2.1](https://www.w3.org/TR/WCAG21/) level AA, the standard usually meant when software is
asked to be "ADA compliant".

This page says where Cedar stands. It is not a certificate: no outside auditor has tested Cedar.

## Something doesn't work for you?

[Open an issue](https://github.com/hanneshapke/cedar/issues/new) and say what you wanted to do, on
which page or screen, and with which browser or device and assistive technology. Issues are public,
so leave out anything private.

## What is there

- **Keyboard.** The web chat is made to be used without a mouse, and shows what has the focus. An open dialog or drawer keeps the focus until it is closed.
- **Screen readers.** All three apps say when Cedar has answered, needs an OK or an answer, or
  could not finish. The steps in between are not read out. In the web chat each message is an
  article named by who wrote it.
- **Charts** that Cedar draws come with their data as a table.
- **Contrast.** Text has at least 4.5:1; the edges of fields, and switches, at least 3:1.
- **Zoom and text size.** The web chat works at 400% zoom. The apps follow the system's text size.
- **Motion.** The system's setting for less motion is followed.

## What is known to be missing

- The apps and the web chat have not been gone through from start to end with VoiceOver, TalkBack
  or NVDA by somebody who relies on them.
- The web chat's result cards (flights, products, stocks, maps and so on) are not covered by the
  automatic check below.
- Maps are pictures to a screen reader. The places on them are listed beside them.
- What Cedar writes, such as PDFs and pictures, is made by a model and may lack headings or
  descriptions.

## How it is checked

CI runs [`chat/a11y/check.js`](chat/a11y/check.js) on every change to the web chat: [axe](https://github.com/dequelabs/axe-core)
over its pages, light and dark, and tests for what axe can't see (what is announced, where the
focus goes, 400% zoom). To run it, start cedar and cedar-chat, then:

```sh
cd chat/a11y && npm ci && npx playwright install chromium && node check.js
```

An automatic check finds only part of the problems. Before a release, do one task from start to
end, on the web with the keyboard alone and in each app with its screen reader: ask for something,
allow a step Cedar asks about, and read the answer.
