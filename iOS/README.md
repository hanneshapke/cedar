# cedar for iOS

A native SwiftUI client for [cedar-chat](../chat/README.md); [android/](../android/README.md) is the same client for Android. The app is a thin client: it talks
to cedar-chat's `/api`, the same routes the web page uses, so your conversations, their unread
state, agents, tool and model settings, and notifications are the same in the app and
in the browser. cedar's own API key never leaves the server.

```
iPhone  ──/api (Bearer CHAT_ACCESS_TOKEN)──▶  cedar-chat  ──/v1──▶  cedar  ──▶  vLLM + sandbox
```

## Features

- The conversation list as cedar-chat keeps it, with a dot and a bold title on an unread
  response and a **Needs answer** chip when the agent asked a question; pull to refresh,
  rename, delete, and open on the web
- Replies stream in as the agent works: the model's reasoning (folded), text, tool calls with
  their input, output, duration and sources, token usage and cost
- The agent's images (charts, pictures it saved or drew) shown under the reply, with sharing; tap
  one to see it full screen and zoom in. Every other file it wrote (PDF, Markdown, CSV, code…)
  is listed under the reply and opens with a tap, without going through the Files sheet
- The conversation's workspace files from the folder button in the chat's toolbar, with their
  sizes: images and PDFs open in a viewer (pinch to zoom, share), Markdown is rendered as in the
  chat, and anything else opens in Quick Look (text, CSV, code, SVG, Office documents), all with
  sharing
- Clarifying questions (`ask_user`) as a form: pick options, add your own words, send
- What Cedar could not do (`report_limitation`) as a card under the reply, with **Send Feedback**
  (kept on your server, with a note if you add one) and **Dismiss Report**; nothing is recorded
  until you send it
- The outbox: what an agent's run would have sent or changed in your accounts and held instead
  (see [The outbox](../chat/README.md#the-outbox)), above the list of agents and as a card in the
  run's conversation, with **Approve** and **Discard**. Approving sends it exactly as shown;
  to change it first, use the web UI. The agent form has the switch that holds an agent's writes
- Follow-up suggestions (`suggest_follow_up`) as a card under the reply: what Cedar would do
  later and when, in your time zone, with the prompt folded. **Set Up** makes it a one-off agent,
  **Dismiss Suggestion** drops it; nothing is scheduled until you set it up. A card that was
  decided, here or on another device, says so, and one that was set up opens its agent. A
  suggestion whose time has passed can only be dismissed
- Plans to agree to and tool calls to allow or deny, when the server asks (`TOOL_APPROVALS`); a
  plan Cedar chose to make partway through (`propose_plan`) is marked as such
- A Plan Approval setting for your messages, whether Cedar shows a plan first: the server's, when Cedar thinks it helps, for longer
  requests, always, or never. With it, *Wait for My Go-Ahead*: the server's, when
  there is something to decide, or for every plan
- Charts from `generate_chart` as native Swift Charts cards, drawn from the call's data: a legend
  that hides and shows series, touch to read the values, and the data as a table
- Maps, recipes, routes, stock comparisons, product searches and the weather as native cards:
  Apple Maps with numbered pins and route lines (tap for full screen), a recipe checklist with
  steps to tick off, stock charts with ratings, returns and news, product tiles with photos,
  prices, the reading of their reviews and comparable options to step through, and a weather
  card with the current conditions (SF Symbols icons, a moon at night), tiles for humidity, wind
  and daylight, and a row per day with a low-to-high temperature bar that opens to its details,
  read from the same report the model gets
- Follow-ups continue the conversation; a stop button cancels the running response
- Attach PDFs and Word, Excel and PowerPoint files (`.docx`, `.xlsx`, `.pptx`), for any model,
  and photos or images (models registered as multimodal) to a message from the plus button: the
  camera (*Take Photo*, on a device that has one), the photo library or Files. An ask on Today
  that runs now takes the same files. A photo you take, and photos in a type cedar doesn't take
  such as HEIC, are sent as JPEG; the limits are the server's (10 files, 20 MB each, 32 MB in
  all). A file's chip says what it is (PDF, DOCX, XLSX or PPTX). Any other format, an old `.doc`
  or an `.odt` for one, is refused in the app, which names the formats it takes, and so is an
  Office file with a password, with what to do about it. When the server refuses a message because
  of a file (a cedar from before Office files, for one), the app shows its reason and keeps what
  you wrote and the files, to send again
- Skills by slash command: a `/` starting a word in the message box lists the server's
  [skills](../chat/README.md#skills) that are on, above it; pick one, or type `/csv-report` and a
  space, and it becomes a token in the accent colour before your text (tap it to remove it). A
  `/csv-report` further on in the text stays where it is and gets a token too. The
  message is sent with those skills, so the answer follows their instructions from its first step
- Private chats: the crossed-out eye in a new chat's top bar makes it a
  [private chat](../chat/README.md#private-chats), which is in no list, is not remembered, sends
  no notifications and is deleted when you leave it
- Starred conversations: star a chat or an agent's run with the star in the chat's toolbar, a
  swipe or a long press, and find them under **Starred** in the sidebar's switch, most recently
  starred first. Stars are kept by cedar-chat, so they are the same here, on the web and in the
  desktop app
- Search: the search field over the list finds chats and agents' runs by their title and by
  what was said in them, on the server (`GET /api/conversations/search`), and shows each with the
  passage that matched; under them, the agents, memories and record sets that have the words
  (`GET /api/search`, on a server that has it)
- Today, as on the web's `/today/`: the first segment of the sidebar's switch shows one day as a
  river. **Now** is what is still going or waits on you, counted on the switch: a risky call is
  allowed or denied right there, a plan is shown with its steps and agreed to with **Go ahead**,
  what an agent held for your OK is approved or discarded, and a question opens its
  conversation; a response still going says what it is doing and how many steps it has taken.
  **Earlier** is what Cedar did today, each with its
  outcome in a line; **Ahead** is the agents due next and the ones that keep watch (tap one for
  its detail). **Ask for Something** asks with a When: **Now** (a conversation, off the record
  if you choose), **Later** (once, at a time), **Every…** (daily, on weekdays or weekly) or
  **When something changes** (matching mail, before calendar events, or when your phone asks);
  anything but Now becomes an agent. **Work Out the When** has Cedar read the When out of the
  sentence and fill it in for you to check. The arrows over the river move to other days, which
  show what happened or is due then; Now and asking are today's
- An ask's outcome (tap it under Earlier): what was asked, the gist as the headline, the answer,
  and what it left behind: the files it wrote or changed, what it remembered (with **Forget**),
  the record rows it saved, the follow-up it suggested and what it held for your OK, with its
  steps and sources folded under **How Cedar got here**. **Keep going from here** sends the next
  message from there and opens the conversation, where the reply streams
- Agents, as on the web: a **Today | Chats | Starred | Agents** switch at the top of the sidebar, and
  under Agents an **Agents | Activity** switch. Agents lists every agent under what starts it
  (on a schedule, when something changes, webhooks and devices, mail, calendar and files) with
  its trigger in a line, where it stands (next run, watching, waiting for calls, waiting for your
  device, paused, check failing) and its last result; **Run Now**, **Pause**/**Resume**, **Edit** and **Delete** from a swipe or a long
  press. Activity lists the latest runs of all agents with what started each; tap one to open
  its conversation
- An agent's detail (tap it): its trigger, prompt and settings, its runs with what started each,
  and for a webhook agent the address, the secret (shown once, when it is made or replaced,
  with a copy button), **New Secret** and a `curl` example
- Make and change agents in the app: **+** in the Agents list, or **Make Agent** in a finished
  chat's toolbar (the server writes the prompt from the conversation). The form covers every
  trigger: daily or weekly, once, every so often, monthly, a condition on a web address, a tool
  or a record set (with **Try It** to check it once and find the path to a value), new or
  changed rows of a record set, a webhook, your device, new mail, calendar events, and new files
  in a Google Drive folder (its address or ID); and the model, notification method, limits and
  tools of its runs. Everything that watches something can be tried out with **Try It**. A trigger from a newer server that the app doesn't know is shown as it is and left alone
- A conversation that is an agent's run carries a badge with the agent's title; tap it for the
  agent
- A **Run Cedar Agent** action in the Shortcuts app (and Siri): pick an agent, optionally pass
  it text, and it starts a run now and says whether it started or why it is held back. It works
  for any agent that isn't paused; an agent with the **When your device asks** trigger is one
  that nothing else starts. Run it from one of the Shortcuts app's own automations to start an
  agent when you arrive at or leave a place, or when the iPhone connects to CarPlay (see
  [Shortcuts](#shortcuts))
- Live notices: a response that ends in another conversation marks it unread at once
- iPhone push notifications when a response ends while you are away (see below)
- A model and reasoning level picked from what cedar has registered
- Settings → Memory: what Cedar remembers about you across conversations (see
  [Memory](../README.md#memory)), newest first, with when each fact was saved and a tap to open
  the conversation it came from. Swipe to delete one, or **Delete All**; deletions apply at once.
  The menu's **Export…** saves everything as one file encrypted with a passphrase
  (`cedar-memory-<date>.age`), through the Files sheet, and **Import…** brings such a file back.
  The passphrase can stay in the Keychain, readable only after Face ID, Touch ID or the passcode
  and never synced off the device, so the next export or import needs no typing; **Forget Saved
  Passphrase** removes it. **Graph** draws the same memories as a network, as the web does: a
  mark for every memory (a circle for what is about you, a square for a conversation, a diamond
  for a way of working; bigger the more it weighs in recall, ringed when pinned, hollow when
  archived) and a line between two that came from the same conversation, share a topic, were used
  together or replaced one another. Tap a mark to light up what it is linked to and see the
  memory under the picture, with its actions and the list of what it is linked to and why; drag
  a mark or the background, pinch to zoom, and hide a kind of mark or line with the buttons
  above. **Include the archive** adds what was replaced or archived.
  Shown only when the server has memory (`memory` in `GET /api/config`)
- Settings → Records: the data Cedar keeps for you across conversations (see
  [Records](../README.md#records)), one row per set with its description, size, key and columns,
  most recently saved first; a tap opens the set's rows, newest first, each with when it was saved
  and a tap to open the conversation it came from. Swipe to delete a set, or **Delete All**;
  deletions apply at once. Shown only when the server has records (`records` in `GET /api/config`)
- Settings → Credentials: the API keys, logins, cards and bank details Cedar may use for
  you (see [Credentials](../README.md#credentials)), yours and the server's: add, change and
  delete them, say where and how each may be used, and read the activity log. **Show values**
  (while encryption is on) asks for the Face ID or Touch ID that unlocks Cedar, its
  password or the recovery key, and shows
  them for a minute. From iOS 26 on, what you type is encrypted on the phone to the
  server's key before it is sent; before that the page says it isn't. Importing from a password manager is in the
  browser. Shown only when the server has credentials (`credentials` in `GET /api/config`)
- Settings → External Requests: what Cedar sent to services outside your server (see
  [External requests](../chat/README.md#external-requests)), newest first, each with the tool
  that sent it (if one did), the API and its host, the request, how it ended and when; a tap
  opens what was sent and what came back. Swipe a row, or use the button on its screen, to
  **Turn Off** the tool for your conversations and agents or **Turn Back On**; **Clear** forgets
  the list. Shown only when the server has the list (`egress` in `GET /api/config`)
- Markdown rendering: headings, lists, quotes, tables, and code blocks with a copy button
- Connecting by scanning the QR code the chat's Settings → Phone page, the Cedar desktop app or
  `scripts/cedar-stack.sh --pair` shows
- iPhone, iPad and iPhone Duo layouts, light and dark mode: one column on a phone or the folded
  outer display, the list beside the conversation on an iPad or the unfolded inner display, with
  the divider on the fold (see [iPhone Duo](#iphone-duo))
- A feature tour on first launch, after the language: seven pages, first how it stays private
  (kept on your computer, encrypted, asks first), then what it does, each a
  picture of the app drawn from the theme (`Cedar/Features/Onboarding`); Settings → About shows
  it again
- **The lock**: on a Cedar whose data is encrypted at rest (see
  [Lock and encryption](../chat/README.md#lock-and-encryption)), a lock screen covers the app
  until the password is entered, here or anywhere else. After a password unlock the app offers
  **Face ID** (or Touch ID): the server enrolls this iPhone as a device, and its secret goes into
  the Keychain behind `.biometryCurrentSet`, on this device only and only while a passcode is
  set, so adding a face or a finger asks for the password again. **Settings → Encryption** shows
  whether the data is stored encrypted, turns Face ID unlock on and off (the server forgets the
  device too), locks now and turns encryption on, with the recovery key shown once (the owner
  only; turning it off and a new password are in the browser). Shown only when the server has it
  (`vault` in `GET /api/config`). On the phone, server answers are not kept in the HTTP cache on
  disk, opened workspace files get complete file protection, and both go when Cedar locks
- English, German, French and Spanish, picked on first launch or under Settings → App → Language (see
  [Languages](#languages))

## Requirements

- Xcode 16 or newer (the project uses folder-synchronized groups)
- iOS 17 or newer
- A cedar-chat server the device can reach over HTTPS (for example through `tailscale serve`),
  and its `CHAT_ACCESS_TOKEN` if one is set

## Running it

1. Start cedar and cedar-chat (see the [top-level README](../README.md) and
   [chat/README.md](../chat/README.md)), set `CHAT_ACCESS_TOKEN`, and serve the chat over HTTPS.
   The app only connects over HTTPS (iOS App Transport Security, with no exception). The
   simplest way is Tailscale: the [Mac app](../desktop/README.md#using-it-from-an-iphone-or-ipad)
   does it with one checkbox, `scripts/cedar-stack.sh` runs `tailscale serve` for you, and
   [DEPLOYMENT.md](../DEPLOYMENT.md#over-https-with-tailscale-the-ios-app) shows the steps for a
   systemd install. The server URL is then `https://<machine>.<tailnet>.ts.net`.
2. Open `iOS/Cedar.xcodeproj` in Xcode, choose the **Cedar** scheme, and run it. To run on a
   device, pick your team under *Signing & Capabilities*.
3. On first launch, pick a language and flip through the tour (or skip it), then enter the server URL and the access token in Settings and tap
   **Test Connection** (or return from the token field): it says what it found and lists the models. With the Cedar Mac app or the stack script, tap **Scan QR Code** instead and scan the code
   under *iPhone & iPad → Show QR code*, or the one `scripts/cedar-stack.sh --pair` prints on
   Linux: it fills in both and tests the connection (it asks for the camera once). The models cedar has registered appear in the picker once it answers.

The access token is stored in the Keychain. Everything else is stored in `UserDefaults`.

cedar-chat itself speaks plain HTTP, so put it behind something that terminates TLS with a
certificate the phone trusts: `tailscale serve`, or a reverse proxy such as Caddy with a Let's
Encrypt certificate. Anyone with the access token can run the agent, so keep the token secret
even on a private tailnet.

## Push notifications

Pushes come from cedar-chat, which already decides what is worth telling you about (Settings →
Notifications in the web UI: failures, questions and agents' runs, or every response that
ends while nobody is watching). To get them on the phone:

1. In your Apple developer account, under *Certificates, Identifiers & Profiles → Keys*, make a
   key with *Apple Push Notifications service (APNs)* enabled and download its `.p8` file; note
   the key id, and your team id (under *Membership*). The app's bundle id (`dev.cedar.Cedar`,
   or what you changed it to) needs the Push Notifications capability, which Xcode adds when
   you run the app with your team.
2. In the web UI, Settings → **Notifications** → **iPhone push**: paste the key, the key id and
   the team id, check the bundle id, pick **Sandbox** for an app installed from Xcode or
   **Production** for TestFlight or the App Store, and save. Choose it as the default method or
   for an agent.
3. Open the app and allow notifications when asked (or tap **Allow Notifications** in its
   Settings). The phone registers itself with the server and appears in the web UI's list of
   iPhones, where it can be removed. Changing the server in the app moves the registration.

A tap on a notification opens its conversation. One that arrives while that conversation is
open is not shown; the response is already in front of you.

`Config/Cedar.entitlements` holds the `aps-environment` entitlement; Xcode turns `development`
into `production` for distribution builds.

## Shortcuts

`Cedar/Intents/RunAgentIntent.swift` is an App Intent in the app itself (no extension, no extra
entitlement, no location permission). It lists the server's agents for its **Agent** parameter
and calls `POST /api/agents/{id}/trigger` with `source: "shortcut"` and the text it was handed,
which goes to the run as data. It reads the server's address and the Keychain's token the way the
app does, so it works while the app isn't open (after the phone was unlocked once since it
started). The answer is spoken or shown: the agent started, or it is held back because its last
run is still going, it ran a moment ago, its runs for the day are used up or Cedar is busy; a run
that is held back is not queued. A paused agent says so.

The app watches nothing itself. Arriving, leaving, CarPlay, a time of day, an NFC tag: make a
personal automation in the Shortcuts app and have it run the action.

The action's name, description and parameters are in `Localizable.xcstrings` like the rest of the
app's text. The phrase for Siri ("Run an agent in cedar") is English only for now: phrases are
translated in a String Catalog of their own, `AppShortcuts.xcstrings`, which Xcode creates.

## Layout

| Path | Contents |
| --- | --- |
| `Cedar/App` | The app entry point, the root split view and how it takes a foldable's canvas (`FoldLayout`), `AppModel` (settings, the conversation list, the inbox count, the live notices, open chats) and `PushRegistrar` (APNs) |
| `Cedar/Models` | The `/api` types, the event-to-transcript reducer (text, reasoning, plans, approvals, tool calls, questions, follow-up suggestions, images), and a Markdown block parser |
| `Cedar/Networking` | `ChatClient` for `/api`, and the Server-Sent Events parser |
| `Cedar/Storage` | Settings, Keychain access, and the Mac app's connection code (`cedar://connect?server=…&token=…`) |
| `Cedar/Features` | SwiftUI screens: conversation list, chat (turns, questions, approvals, follow-up suggestions, images), agents (list, detail, form), and settings (with the QR scanner and the first launch's language picker) |
| `Cedar/Intents` | The Run Cedar Agent action for the Shortcuts app |
| `Cedar/Localization` | The offered languages, the picked one (`LanguageStore`), and `L10n` for text built outside SwiftUI views |
| `Cedar/Localizable.xcstrings`, `Cedar/InfoPlist.xcstrings` | The String Catalogs: the app's text and the permission prompts, in German, French and Spanish |
| `CedarTests` | Unit tests for the API types, the reducer, the SSE parser, Markdown, the connection code, the languages, and the fold layout |
| `Config/Cedar.entitlements` | Push notifications |

## iPhone Duo

iPhone Duo folds like a book: closed, its outer display is a phone's, compact in width; open, its
inner display is nearly square and regular in both width and height, like an iPad's, with the
fold down its middle. iOS moves the app from one display to the other when the phone is folded or
unfolded, as a resize of the same window, so the app is designed around the canvas it is given,
never the device: it reads size classes and the root view's size, not `UIScreen`, the model name
or the orientation. The same code serves an iPhone, an iPad, a window on either, and both faces
of a Duo.

What the app does on each canvas:

- **Compact width** (any iPhone, the folded outer display): the split view collapses to one
  column, the conversation list or a conversation, as it always has.
- **Regular width** (an iPad, the unfolded inner display, a wide window): the list and the
  conversation side by side, `.balanced`, so the list never slides over the conversation.
- **Nearly square and regular** (the unfolded inner display): the divider is pinned to the
  canvas's centre line, where the fold is, so neither the list nor the conversation is cut by the
  crease (`FoldLayout.splitsAtCrease`). An iPad is 4:3 or longer and keeps the system's sidebar
  width.
- **Folding and unfolding keep your place.** The open chats live in `AppModel`, so a streaming
  response carries on across the change. Which column a compact canvas shows follows the
  selection: a conversation opened on the inner display is what the outer display shows after
  folding, and clearing the selection goes back to the list.
- **Compact height** (either display held sideways): the composer grows to three lines instead of
  eight, so the conversation stays in view above the keyboard.
- The phone may be held either way up once it is open, so upside-down portrait is allowed on
  iPhone as it is on iPad.

Left for the fold APIs in the iOS 27.1 SDK: when the open phone is held sideways the fold is
horizontal and the one-column-each split no longer matches it (the composer sits in the lower
half, which suits a half-folded, laptop-like posture), and the app does not yet read the hinge's
angle or exact position. The Duo simulator ships with Xcode 27.1; CI tests on the iPhone 17
simulator, which the layout code's unit tests (`FoldLayoutTests`) cover for the canvas sizes.

## How it talks to the server

- `GET /api/conversations` is the list; `GET /api/conversations/{id}` the turns of one.
- A message is `POST /api/conversations/{id}/messages` (a new chat first creates the
  conversation). The model and reasoning level are the app's settings; tools, the turn limit
  and the system prompt are the server's.
- Each turn is rebuilt by replaying its event stream (`GET /api/turns/{id}/events`). A running
  turn is followed live; the stream reconnects from the last event it saw.
- A `423` from any request, or `"locked": true` in `GET /api/config`, brings up the lock screen;
  it unlocks with `POST /api/unlock` (`{"password"}` or `{"device_id", "device_secret"}`) and
  follows `GET /api/config` until the servers are back. Face ID enrolls with
  `POST /api/vault/devices` and stops with `DELETE /api/vault/devices/{id}` (`{"device_secret"}`);
  Settings reads `GET /api/vault`, and locks with `POST /api/lock` and turns it on with
  `POST /api/vault`.
- `GET /api/events` is followed for as long as the app runs: a `turn.finished` notice refreshes
  the list and the open chat. The inbox count comes from `GET /api/inbox`.
- Opening a conversation, or watching its response end with the app in front, calls
  `POST /api/conversations/{id}/seen`, as the web page does.
- Plans and approvals answer through `POST /api/turns/{id}/plan` and
  `POST /api/turns/{id}/approvals/{approval_id}`; a clarifying question is answered with an
  ordinary message in the same text form the web page sends.
- Today is `GET /api/timeline` (with the device's time zone), read with every refresh of the
  list and every 20 seconds while it shows; an outcome is `GET /api/turns/{id}/outcome`, read
  again every 3 seconds while its response is still going; asking with a When is
  `POST /api/asks`, which answers the new conversation or the agent it made, and
  `POST /api/asks/draft` reads the When out of a sentence without making anything. Another day
  is the same `GET /api/timeline` with `day`; a plan is agreed to with `POST /api/turns/{id}/plan`.
- Images are fetched from `GET /api/conversations/{id}/files/{path}` with the access token.
- The device token goes to `POST /api/notifications/apns/devices`.
- Agents are `GET /api/agents` (the list and the server's limits), `GET /api/agents/{id}` (one
  with its runs), `POST`, `PATCH` and `DELETE` for making, changing (and pausing) and deleting,
  `POST /api/agents/{id}/run`, `POST /api/agents/{id}/hook/rotate`, `POST /api/agents/test`
  for Try It, and `GET /api/agents/activity` for the feed. The form's pickers read
  `GET /api/tools`, `GET /api/records`, `GET /api/models` and `GET /api/notifications`, and
  Make Agent calls `POST /api/conversations/{id}/compact`. A change leaves the trigger out
  unless the form changed it (sending one makes the server forget what the old one had seen);
  the device's time zone always goes along
- The Shortcuts action asks for a run with `POST /api/agents/{id}/trigger`
  (`{source: "shortcut", text}`); the answer says whether it started or why it is held back.
- A follow-up suggestion is the result of a `suggest_follow_up` tool call in a turn's events;
  Set Up and Dismiss send `PUT /api/turns/{turn_id}/followups/{call_id}` (the tool call's id),
  accepting with the suggestion's title, prompt and time as the tool gave them and the device's
  time zone. Decisions already made come with `GET /api/conversations/{id}` as `followups`.
- Settings → Memory reads `GET /api/memory` and deletes with `DELETE /api/memory/{id}` and
  `DELETE /api/memory`. It exports with `POST /api/memory/export` (`{passphrase}`; the answer is
  the encrypted file) and imports with `POST /api/memory/import` (`{encrypted, passphrase}`; a
  wrong passphrase is a 400). The server encrypts; the app keeps only the passphrase
  (`Storage/BackupPassphrase.swift`: a Keychain item under `.userPresence`). Graph reads
  `GET /api/memory/graph` (`?archived=true` with the archive) and lays it out as the web's
  `memory-graph.js` does (`Models/MemoryGraph.swift`), so the picture is the same everywhere; a
  404, or `supported: false`, is a server from before the graph. A server whose `GET /api/config` has no `memory` flag, or that answers
  `/api/memory` with 404, is older than memory, and the section is hidden or says so.
- Settings → Records reads `GET /api/records`, a set's rows with `GET /api/records/{name}`, and
  deletes with `DELETE /api/records/{name}` and `DELETE /api/records`; the `records` flag in
  `GET /api/config`, or a 404, hides the section or says the server is older than records.
- Settings → Credentials reads `GET /api/credentials`, saves with `POST` and
  `PATCH /api/credentials/{id}`, reads back with `POST …/reveal` and shows
  `GET /api/credentials/log`. `Networking/Sealing.swift` seals the secrets to
  `GET /api/credentials/sealing-key` (HPKE with X-Wing from CryptoKit, iOS 26); if that fails,
  nothing is sent. The `credentials` flag in `GET /api/config`, or a 404, hides the section or
  says the server is older.
- Settings → External Requests reads `GET /api/egress` (`before` pages back), clears with
  `DELETE /api/egress` and switches a tool with `PUT /api/tools/{name}/off`; the `egress` flag
  in `GET /api/config` shows the section.
- Every message carries the interface language as `locale` (`de-CH`); a language picked in the
  app also goes to `PUT /api/settings/locale` (`null` for Automatic), so agents' runs and
  notifications follow it. Before a server is set up, it is sent once one is.

## Languages

The app is in English, German, French and Spanish. A new install asks first, before the server's
settings, starting on the device's language; Settings → Language changes it at once, or sets it to
**Automatic** to follow the device. The offered locales are `en`, `en-US`, `en-GB`, `de-DE`,
`de-AT`, `de-CH`, `fr-FR`, `fr-BE`, `fr-CH`, `fr-CA`, `es-ES`, `es-MX`, `es-419` and `es-US`: the
language picks the text, the region the formats of dates, numbers and prices. A device language
whose region isn't offered starts on the language's main variant: `de-LU` on `de-DE`, and Spanish
from elsewhere (`es-AR`) on `es-419`. Swiss German has its own text only where German writes ß
(`de-CH` in the catalog, with ss); everything else falls back to German. Likewise the Spanish
(`es`) is neutral Latin American (*computadora*, *celular*), and Spain has its own text (`es-ES`)
only for the keys where its words differ (*coche*, *móvil*, *Ajustes* for the system's Settings
app); everything else falls back to `es`. What the system draws (the photo picker, permission
prompts) follows on the next launch.

- The root view sets SwiftUI's `locale` to the picked language, so `Text("…")`, `Button("…")` and
  the like look themselves up in it. Text built elsewhere (models, errors, labels kept in a
  `String`) goes through `L10n.string("…")` or `L10n.format("… %@", value)`, which read the
  compiled catalog's `.lproj` for the picked language (`de-CH`, then `de`, then English;
  `es-ES`, then `es`).
- Format numbers and dates with `.locale(L10n.locale)`, never a fixed locale or the device's.

To add text, write it in English in the code. A SwiftUI string literal is added to
`Cedar/Localizable.xcstrings` by Xcode when it builds; one passed to `L10n` has to be added by
hand, as a manually managed string (Xcode can't find it in the code). Give every key a German,
a French and a Spanish translation, following [the glossary](../docs/i18n-glossary.md) (German
*du*, French *vous*, a no-break space before `:` `;` `?` `!` in French, Spanish *tú* with `¿` `¡`
and «así»), a `de-CH` one where the German has ß, and an `es-ES` one only where Spain says it
differently. Permission prompts are in `Cedar/InfoPlist.xcstrings`.

## Tests

Run them in Xcode with ⌘U, or from the command line:

```sh
cd iOS
xcodebuild test -project Cedar.xcodeproj -scheme Cedar \
  -destination 'platform=iOS Simulator,name=iPhone 17'
```

### Continuous integration

`.github/workflows/ios.yml` runs the same tests on GitHub's Xcode 27 runner for every pull request and
push to main that touches `iOS/`, and on request (Actions → iOS → Run workflow). It builds the
app for the iPhone 17 simulator and runs the unit tests against it, then builds for a device
unsigned, which checks the entitlements and the device SDK. When a run fails, the `.xcresult`
is kept as an artifact for a week and opens in Xcode.

### TestFlight

`.github/workflows/testflight.yml` (Actions → TestFlight → Run workflow) archives the app signed
for distribution and uploads it to App Store Connect, where it shows up under TestFlight once
processed. It needs these repository secrets:

| Secret | What it is |
| --- | --- |
| `IOS_DIST_CERT_P12`, `IOS_DIST_CERT_PASSWORD` | An Apple Distribution certificate exported as .p12, base64-encoded, and its password |
| `IOS_PROFILE` | An App Store provisioning profile for `dev.cedar.Cedar` named `Cedar App Store`, base64-encoded |
| `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_P8` | An App Store Connect API key (App Manager role) that uploads the build |
| `KEYCHAIN_PASSWORD` | Any random string, for the runner's temporary keychain |

The app record for `dev.cedar.Cedar` must exist in App Store Connect before the first upload.

- **Releases.** `release.yml` calls this workflow when a release bumps the iOS version, so an
  unchanged app is not uploaded again. `MARKETING_VERSION` in the project is the app's version:
  it shares `major.minor` with the `Cargo.toml` version and counts its own patches, and is
  released under the tag `ios-v<version>`. `scripts/bump-version.sh ios` bumps it (see
  [Releasing](../desktop/README.md#releasing)).
- **Build number.** The workflow sets `CURRENT_PROJECT_VERSION` to the UTC time of the build
  (`YYYYMMDD.HHMMSS`), so every upload is higher than the last, from a release or a manual run.
- **Export compliance.** The app declares `ITSAppUsesNonExemptEncryption = NO` (it only uses
  HTTPS), so builds don't wait on the encryption question.
- **Push.** TestFlight builds use the production APNs environment, so set the server's iPhone
  push setting to **Production** (see [Push notifications](#push-notifications)).

### Sideloading

`.github/workflows/ipa.yml` (Actions → IPA → Run workflow) builds the app as an unsigned IPA,
`Cedar-<version>-ios.ipa`, kept as the run's `ipa-ios` artifact; `release.yml` calls it for every
release that bumps the iOS version and attaches the IPA to the GitHub Release `ios-v<version>`. It needs no secrets. Install it with
[SideStore](https://sidestore.io) or AltStore, which sign it on the phone with your own Apple ID.
The simplest way is to add the project's source, `https://hanneshapke.github.io/cedar/sidestore.json`,
under **Sources → +**: it lists every release's IPA, so SideStore offers updates too (see
[docs/sidestore](../docs/sidestore/README.md)). What changes when the app is sideloaded:

- **No push.** The IPA carries no entitlements, so the sideloaded app doesn't register for iPhone
  push (free Apple IDs can't have the capability anyway). Conversations, the inbox and live
  notices work as usual while the app is open.
- **Weekly refresh.** With a free Apple ID the app is signed for 7 days and counts towards its
  3 active apps; SideStore refreshes it in the background or when you tap **Refresh**.
- **Bundle id.** SideStore may append your team id to `dev.cedar.Cedar`; the app doesn't depend
  on it. The access token is in that install's Keychain, so a fresh install asks for it again.

The run's summary lists the IPA's bundle id, version, build number, minimum iOS version, size,
SHA-256 and MD5, and the IPA comes with `Cedar-<version>-ios.source.json`, its entry in the
source.

## Limitations

- Events arrive per model turn and per tool call, not per token, so text appears a turn at a
  time.
- Document cards open on the web rather than being drawn in the app, as does a map, recipe,
  route or stock card whose result the app can't read.
- The server's settings (tools, integrations, notification methods) are managed in the web UI.
- iOS suspends network connections in the background. When you return to the app, running
  responses reconnect and catch up from the event log, and the list is refreshed.
