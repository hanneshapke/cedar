# cedar for Android

A native Kotlin and Jetpack Compose client for [cedar-chat](../chat/README.md), the Android
counterpart of the [iOS app](../iOS/README.md). Like that app it is a thin client: it talks to
cedar-chat's `/api`, the same routes the web page uses, so your conversations, their unread state,
stars, agents and notifications are the same in the app, the iOS app and the browser.
cedar's own API key never leaves the server.

```
Android phone ──/api (Bearer CHAT_ACCESS_TOKEN)──▶ cedar-chat ──/v1──▶ cedar ──▶ model server + sandbox
      ▲                                                │
      ├──── FCM (Google Play services) ◀───────────────┤ push when a response ends
      └──── ntfy (UnifiedPush) ◀───────────────────────┘
```

## Features

The same as the iOS app:

- The conversation list as cedar-chat keeps it, with a dot and a bold title on an unread
  response and a **Needs answer** chip when the agent asked a question; pull to refresh, and
  star, rename, open on the web or delete from a long press
- Skills by slash command: a `/` starting a word in the message box lists the server's
  [skills](../chat/README.md#skills) that are on, above it; pick one or type its name. The
  `/csv-report` commands in a message, at its start or further on, are coloured in the accent colour in the box, and
  the message is sent with those skills, so the answer follows their instructions from its first step
- Private chats: the crossed-out eye in a new chat's top bar makes it a
  [private chat](../chat/README.md#private-chats), which is in no list, is not remembered, sends
  no notifications and is deleted when you leave it
- A search field at the top that finds chats and agents' runs by their title and by what was
  said in them, each shown with the passage that matched, and under them the agents, the things
  Cedar remembers and the record sets that have the words (`GET /api/search`; conversations only
  on a server from before it).
- A **Today | Chats | Starred | Agents** switch under it. Starred lists chats and agents' runs,
  most recently starred first (stars are kept by cedar-chat, so they are the same everywhere)
- **Today**: the day as a river, as the web's `/today/` page. *Now* holds what is still going or
  needs you: a risky call is allowed or denied and what an agent's run held for your OK is
  approved or discarded right there; a plan shows its steps with *Go Ahead* (changing it opens
  the chat), a question opens its chat, and a response still going says what it is doing and how
  many steps it has taken, with *Stop*. The arrows move to other days. *Earlier* lists
  the day's chats and agents' runs with their outcome in a line, and *Ahead* the agents due next
  and the ones that keep watch. The tab counts what needs you. **Ask for something** takes one
  sentence and a When: *Now* (a new chat, off the record if you like), *Later* (a date and
  time), *Every…* (daily, on weekdays or weekly) or *When something changes* (matching mail,
  before calendar events, or when your phone asks); anything but Now becomes an agent. *Work Out
  the When* has Cedar read the When out of the sentence and fill it in for you to check. Tapping
  an earlier ask opens its **outcome**: the answer headed by its gist, the files it wrote or
  changed, what it remembered (with *Forget*), the record rows it saved, the follow-up it
  suggested, what it held for approval, and its steps and sources folded under *How Cedar got
  here*; the next message is typed there and sent, and the chat opens for its response. A server
  from before Today says so on the tab
- **Agents**: prompts that run on their own, as on the web. The list groups them by what starts
  them (on a schedule, when something changes, webhooks and your devices, mail, calendar and
  files), each with its trigger in a line, what it is doing (next run, watching and when it last
  checked, waiting for calls or for your device, paused, a failing check) and how its last run
  went; **Run now**, **Pause**, **Resume**, **Edit** and **Delete** from a long press. **Activity**
  next to it lists the latest runs of all agents with what started each. Tap an agent for its
  page: the trigger, the prompt, a webhook's address, secret (shown once, when it is made or
  renewed) and a `curl` example, how the phone starts a device agent, and its runs; a run opens as
  a conversation, which carries a badge that leads back to its agent
- **New Agent**, **Edit**, and **Make Agent** in a finished chat's ⋮ menu (the server writes the
  prompt out of the conversation) open the agent form: name, prompt, and the trigger with its own
  fields: a time (daily, weekdays, weekly), once, every so often, monthly, a condition on a web
  address, a tool or a record set (with a path, a test and **Try It**, which shows what the check
  returns), new rows in a record set, a webhook, the phone itself, new mail, calendar events, or
  new files in a Google Drive folder; then the model, how to be notified, the tools its runs may
  use, and for agents that events start, how often they may run. A trigger from a newer server
  that the app doesn't know is listed and shown, and left as it is
- **From the phone**: Cedar is in the share sheet for text and links. Share something, pick an
  agent that is switched on (the ones with the trigger **From your phone** come first), and it is
  handed what you shared; the screen says whether a run started, with a way to open it, or why
  not. Other apps can start a device agent too, once you allow it: see
  [Starting an agent from another app](#starting-an-agent-from-another-app)
- **Feedback**: when Cedar could not do something (`report_limitation`), a card under the reply
  says what and offers **Send Feedback** (kept on your server, with a note if you add one) and
  **Dismiss**; nothing is recorded until you send it
- **The outbox**: what an agent's run would have sent or changed in your accounts and held
  instead (see [The outbox](../chat/README.md#the-outbox)) is listed above the agents and shown
  as a card in the run's conversation, with **Approve** and **Discard**. Approving sends it
  exactly as shown; to change it first, use the web UI. The agent form has the switch that holds
  an agent's writes
- **Follow-ups**: when Cedar suggests checking something again later (`suggest_follow_up`), the
  suggestion is a card under the reply with its time in the phone's time zone and its prompt
  folded: **Set Up** makes a one-off agent of it, **Dismiss** drops it, and nothing is scheduled
  before that. A card decided on any device says so, and one that was set up leads to its agent
- Replies stream in as the agent works: the model's reasoning (folded), text, tool calls with
  their input, output, duration and sources, token usage and cost; a stop button cancels
- A Plan Approval setting for your messages, whether Cedar shows a plan first: the server's, when
  Cedar thinks it helps, for longer requests, always, or never; a plan Cedar chose to make partway
  through (`propose_plan`) is marked as such. With it, *Wait for My Go-Ahead*: the server's, when
  there is something to decide, or for every plan
- Clarifying questions (`ask_user`) as a form; plans to agree to and tool calls to allow or deny
- The agent's images under the reply, with the Android share sheet; tap one to see it full
  screen and zoom in. Every other file it wrote (PDF, Markdown, CSV, code…) is listed under the
  reply and opens with a tap, without going through the Files screen
- The conversation's workspace files from the folder button in the chat's top bar, with their
  sizes: images and PDFs open in a viewer (pinch to zoom, share), Markdown is rendered as in the
  chat, and anything else is handed to an app on the phone that shows it, all with sharing
- A feature tour on first launch, after the language: seven pages, first how it stays private
  (kept on your computer, encrypted, asks first), then what it does, each
  a picture of the app drawn from the theme (`ui/OnboardingTour.kt`, `ui/TourIllustrations.kt`);
  Settings → About shows it again
- Cards drawn natively: charts (legend that hides series, touch to read values, the data as a
  table), maps on **OpenStreetMap** (numbered pins, route lines, full screen when tapped, OSM's
  attribution), recipes to tick off, routes with each leg, stock comparisons with ratings, returns
  and news, product searches, and the weather (current conditions, tiles for humidity, wind and
  daylight, a row per day with a low-to-high temperature bar that opens to its details). Anything
  the app can't draw opens on the web
- Attach PDFs and Word, Excel and PowerPoint files (`.docx`, `.xlsx`, `.pptx`; any model) and photos
  (models registered as multimodal) from the plus button: the camera app (*Take Photo*, which asks
  for the camera permission), the photo picker or a file. A document's chip says what it is (PDF,
  DOCX, XLSX, PPTX); a file whose app gives no type, or only `application/octet-stream`, is known by
  its extension. Photos in a type cedar doesn't take, such as HEIC, are sent as JPEG; any other format
  (`.doc`, `.xls`, OpenDocument…) is refused in the app, which names the ones it takes, and so is an
  Office document with a password, with what to do about it. The limits are the server's (10 files,
  20 MB each, 32 MB in all), and so is the last word: when it turns a file down, its message is shown
  and what you wrote is kept
- Markdown: headings, lists, quotes, tables, code blocks with a copy button
- Live notices while the app is in front, and push notifications when a response ends while you
  are away, through Google's FCM or through ntfy (UnifiedPush) without Google
- Connecting by scanning the QR code the chat's **Settings → Phone** page, the Cedar desktop app
  or `scripts/cedar-stack.sh --pair` shows, or by opening a `cedar://connect` link
- Phone layout, and list and chat side by side on tablets, foldables and in landscape; light and
  dark theme
- **Settings → Memory**: what Cedar remembers about you across conversations (see
  [Memory](../README.md#memory)), newest first; tap a fact to open the conversation it came from,
  long-press to delete it, or **Delete all** in the menu. Deletions apply at once. The menu's
  **Export…** asks for a passphrase and saves everything as one encrypted file
  (`cedar-memory-<date>.age`) where you choose; **Import…** opens such a file and asks for its
  passphrase. **Graph** draws the same memories as a network, as the web does: a mark for every
  memory (a circle for what is about you, a square for a conversation, a diamond for a way of
  working; bigger the more it weighs in recall, ringed when pinned, hollow when archived) and a
  line between two that came from the same conversation, share a topic, were used together or
  replaced one another. Tap a mark to light up what it is linked to and see the memory under the
  picture, with its actions and the list of what it is linked to and why; drag a mark or the
  background, pinch to zoom, and hide a kind of mark or line with the chips above. **Include the
  archive** adds what was replaced or archived. Shown only when the server has memory (`memory`
  in `GET /api/config`)
- **Settings → Records**: the data Cedar keeps for you across conversations (see
  [Records](../README.md#records)), one row per set with its description, size, key and columns,
  most recently saved first; tap a set to see its rows, newest first, each with when it was saved
  and a tap to open the conversation it came from; long-press a set to delete it, or **Delete
  all**. Deletions apply at once. Shown only when the server has records (`records` in
  `GET /api/config`)
- **Settings → Credentials**: the API keys, logins, cards and bank details Cedar may use for
  you (see [Credentials](../README.md#credentials)), yours and the server's: add, change and
  delete them, say where and how each may be used, and read the activity log. **Show values**
  (while encryption is on) asks for the fingerprint or face that unlocks Cedar, its
  password or the recovery key, and shows
  them for a minute. What you type is encrypted on the phone to the server's key before it
  is sent. Importing from a password manager is in the
  browser. Shown only when the server has credentials (`credentials` in `GET /api/config`)
- **Settings → External Requests**: what Cedar sent to services outside your server (see
  [External requests](../chat/README.md#external-requests)), newest first, each with the tool
  that sent it (if one did), the API and its host, the request, how it ended and when; tap one
  to read what was sent and what came back; **Turn Off** stops Cedar from using that tool in
  your conversations and agents, **Turn Back On** gives it back, and **Clear** forgets the list.
  Shown only when the server has the list (`egress` in `GET /api/config`)
- **The lock**: on a Cedar whose data is encrypted at rest (see
  [Lock and encryption](../chat/README.md#lock-and-encryption)), a lock screen covers the app
  until the password is entered, here or anywhere else. After a password unlock the app offers
  the **fingerprint or face** (strong biometrics only): the server enrolls this phone as a device,
  and its secret is sealed with an Android Keystore key that needs a biometric check for every use
  and ends when a fingerprint or face is added (`storage/DeviceUnlock.kt`). **Settings →
  Encryption** shows whether the data is stored encrypted, turns biometric unlock on and off (the
  server forgets the phone too), locks now and turns encryption on, with the recovery key shown
  once (the owner only; turning it off and a new password are in the browser). Shown only when
  the server has it (`vault` in `GET /api/config`). Workspace files opened on the phone are
  removed when Cedar locks
- English, German, French and Spanish (see [Languages](#languages))

## Requirements

- Android 8.0 (API 26) or newer
- A cedar-chat server the phone can reach over **HTTPS** (for example through `tailscale serve`),
  and its `CHAT_ACCESS_TOKEN` if one is set. The app refuses plain `http://` addresses, as the iOS
  app does: an access token should not travel in the clear

## Installing

Cedar is not on Google Play yet (it is planned for the coming months). Until then, install the APK
from a computer over USB with `adb`.

1. On a computer, open the newest *Cedar for Android* release under
   [GitHub Releases](https://github.com/hanneshapke/cedar/releases) (the
   [landing page](https://hanneshapke.github.io/cedar/) links it) and download
   `Cedar-<version>-android.apk`. The app's last version number counts its own fixes, so it can
   differ from the desktop's: every 0.10.x app works with every 0.10.x server.
2. Install it with `adb install Cedar-<version>-android.apk`.
   [Installing Cedar on Android with ADB](../docs/developer_stories/cedar-on-android-with-adb.md)
   walks through it, from getting `adb` to allowing the computer on the phone. Later releases
   install over it with `adb install -r` and keep your settings; they are signed with the same key.
3. Serve the chat over HTTPS. The simplest way is Tailscale: the [desktop app](../desktop/README.md)
   does it with one checkbox, `scripts/cedar-stack.sh` runs `tailscale serve` for you, and
   [DEPLOYMENT.md](../DEPLOYMENT.md#over-https-with-tailscale-the-ios-and-android-apps) shows the
   steps for a systemd install. Install Tailscale on the phone too and log into the same tailnet.
4. Open Cedar, tap **Scan QR Code** in Settings and scan the code under **Settings → Phone** in
   the chat (or the desktop app's, or the one `cedar-stack.sh --pair` prints). It fills in the
   server and the token and tests the connection. Or type them in and tap **Test Connection**.

The access token is stored encrypted with a key in the Android Keystore; everything else in the
app's preferences.

## Languages

The app speaks English, German (informal *du*; Swiss German writes *ss* for *ß*), French (formal
*vous*) and Spanish (informal *tú*; neutral Latin American, with Spain's own words where they
clearly differ), following [the glossary](../docs/i18n-glossary.md). The language is the first thing a new
install asks, with the phone's preselected when the app speaks it; **Settings → Language** changes it
at once, or sets it to **Automatic** to follow the phone. On Android 13 and newer it is also the
app's language in the system settings (`res/xml/locales_config.xml`).

Each message carries the locale (`"locale": "de-CH"`; for Automatic the phone's when it is English,
German, French or Spanish, else `en`), so the agent answers in it, and the app tells the server
(`PUT /api/settings/locale`, once connected) so that agents' runs and notifications follow it too.
Dates, times, numbers and prices are written the locale's way.

The text is in `app/src/main/res/values*/strings.xml`: `values` is English and the source,
`values-de`, `values-fr` and `values-es` the translations, `values-de-rCH` holds only the German
strings with an *ß*, written with *ss*, and `values-es-rES` only the Spanish strings Spain words
differently (*móvil* for *celular*, *coche* for *auto*). Spanish is offered for Spain, Mexico, Latin
America (`es-419`) and the US; a phone set to another Spanish region gets `es-419` preselected. A
new string goes into all four; product names, the server's messages
and the model's text are not translated. The locale logic (the offered locales, the effective one,
the request body) is in `core` (`Locales.kt`) and tested there. The app is an `AppCompatActivity` so
that `AppCompatDelegate.setApplicationLocales` can switch it; before Android 13 AppCompat stores the
choice itself (`AppLocalesMetadataHolderService` in the manifest).

## Push notifications

cedar-chat decides what is worth telling you about (Settings → Notifications in the web UI:
failures, questions and agents' runs, or every response that ends while nobody is watching).
Choose **Android push** as the method there. The push itself carries only which conversation
finished; the app then fetches the title and text from your server and shows the notification, so
neither Google nor an ntfy server sees what was said. A tap opens the conversation; nothing is shown
for the conversation that is open.

The app picks how pushes reach it, and you can switch in its Settings:

### ntfy (UnifiedPush), without Google

For phones without Google Play services (GrapheneOS, LineageOS, …) or if you'd rather not route
pushes through Google. Nothing to set up on the server.

1. Install the [ntfy app](https://ntfy.sh/docs/subscribe/phone/) (F-Droid or Google Play). It
   uses ntfy.sh unless you point it at your own ntfy server in its settings.
2. In Cedar's Settings choose **ntfy / UnifiedPush** and tap **Allow Notifications**. The app
   registers with ntfy, gets an endpoint (an unguessable topic URL) and sends it to cedar-chat.
3. **Send a Test** checks the whole way.

cedar-chat only pushes to `https://` endpoints and forgets a phone whose endpoint answers 404 or
410. An ntfy.sh topic is protected only by its unguessable name, which is why the payload holds
nothing but ids.

### Google (FCM)

The most reliable delivery under Android's battery limits, on phones with Google Play services.
FCM needs a Firebase project shared by the app and the server:

1. In the [Firebase console](https://console.firebase.google.com), create a project and add an
   Android app with the package name `dev.cedar.cedar`. Download its `google-services.json`.
2. Build the app with that file in `android/app/` (see [Building it yourself](#building-it-yourself)),
   or, for the published APK, store it as the repository secret `ANDROID_GOOGLE_SERVICES_JSON`.
3. In the Firebase console, *Project settings → Service accounts → Generate new private key*, and
   paste the downloaded JSON into the web UI under Settings → Notifications → **Android push**.
4. In the app, choose **Google (FCM)** and tap **Allow Notifications**.

The published APK's FCM only works with the server key of the project it was built with. If you
run your own server and want FCM, build the APK with your own `google-services.json`; otherwise use
ntfy, which needs nothing.

Switching transport in the app moves the registration: the old device disappears from the web UI's
list of Android phones, where phones can also be removed.

## Building it yourself

You need JDK 17 or newer and the Android SDK (Android Studio brings one; the command-line tools do
too). Then:

```sh
cd android
./build-apk.sh            # a debug APK: android/app/build/outputs/apk/debug/
./build-apk.sh install    # build it and install it on the phone adb sees
./build-apk.sh release    # a release APK, signed with your keystore if one is configured
./build-apk.sh test       # only the core module's unit tests
```

The script checks for the JDK, finds the SDK (`ANDROID_HOME`, `ANDROID_SDK_ROOT`,
`local.properties` or the usual install folders) and runs the core module's tests first. Put a
`google-services.json` in `android/app/` to build with FCM; without it the app uses ntfy only.

To sign a release APK, make a keystore once and keep it (an installed app only updates from an APK
signed with the same key):

```sh
keytool -genkeypair -v -keystore cedar.jks -alias cedar -keyalg RSA -keysize 4096 -validity 10000
export CEDAR_KEYSTORE=$PWD/cedar.jks CEDAR_KEY_ALIAS=cedar
export CEDAR_KEYSTORE_PASSWORD=… CEDAR_KEY_PASSWORD=…
./build-apk.sh release
```

or write `storeFile`, `storePassword`, `keyAlias` and `keyPassword` into `android/keystore.properties`
(ignored by git). The version is `cedar.version` in `android/gradle.properties` (or
`-Pcedar.version=…`); `versionCode` is `major·1 000 000 + minor·1 000 + patch`. It shares
`major.minor` with the desktop app and counts its own patches; `scripts/bump-version.sh android`
bumps it (see [Releasing](../desktop/README.md#releasing)).

You can also open `android/` in Android Studio and run the `app` configuration.

## Starting an agent from another app

An automation app (Tasker, MacroDroid, Automate) can start an agent that has the trigger **From
your phone**, and hand it a text. It is off until you turn on **Allow other apps to start agents**
(Settings → App, or the agent's page), because any app on the phone can send the request. The
agent's page shows everything to copy. The request is a broadcast, sent to Cedar's package:

| | |
| --- | --- |
| Action | `dev.cedar.action.RUN_AGENT` |
| Package | `dev.cedar.cedar` |
| Extra `agent_id` | The agent's ID (text, required) |
| Extra `text` | Text the run is handed as data (optional, at most 16 KiB) |

```sh
adb shell am broadcast -a dev.cedar.action.RUN_AGENT -p dev.cedar.cedar \
  --es agent_id 3f2b8c1e-5d4a-4f6b-9c7d-0a1b2c3d4e5f --es text "The door opened"
```

Cedar asks the server with its own saved address and token (`POST /api/agents/{id}/trigger`,
`source: "automation"`) and says in a toast how it went. A sender that asks for a result (an
ordered broadcast) gets one word and nothing else: `started`, `held:<reason>` (`busy`, `too_soon`,
`daily_limit`, `cedar_busy`), `refused:off`, `refused:agent_id`, `refused:not_a_device_agent`,
`refused:too_large`, `refused:not_connected` or `error`. Only agents with that trigger can be
started this way: they run with a careful choice of tools, and what another app sends is text the
agent reads without anyone approving its tool calls.

## Layout

| Path | Contents |
| --- | --- |
| `core/` | Plain Kotlin, no Android: the `/api` types, Today (`Today.kt`: the river, an ask's outcome, and the ask's draft with its When), agents and their triggers (`Agents.kt`: the shapes, what an agent is doing, the form's draft and its checks, what a device hands an agent, follow-up decisions), the event-to-transcript reducer, the cards' parsers, the Markdown block parser, the attachment rules, the connection code, the locales, the SSE parser and the OkHttp client. Builds and tests without the Android SDK |
| `core/src/test` | Unit tests ported from `iOS/CedarTests`, plus the client against a mock server |
| `app/…/AppModel.kt`, `ChatModel.kt` | App state (settings, the lists, the inbox count, live notices, open chats) and one conversation's turns, streams and follow-up decisions, as the iOS app's models |
| `app/…/ShareActivity.kt`, `AgentIntentReceiver.kt` | The share sheet's entry (its screen is `ui/ShareScreen.kt`) and the broadcast other apps send to start an agent |
| `app/…/ui/` | Compose screens: root (list and chat side by side when wide), list (chats, starred, agents and their activity), an agent's page and the agent form, chat (turns, questions, approvals, suggested follow-ups, images, workspace files and the PDF/image viewer, composer), the share sheet's screen, settings (with the QR scanner), cards |
| `app/…/push/` | `PushManager` (FCM or UnifiedPush, registration with the server), the two services, and `Notifier`, which fetches the text and shows the notification |
| `app/…/storage/` | Settings, with the token encrypted by an Android Keystore key |
| `app/…/Language.kt`, `ui/Text.kt` | The app's language (AppCompat per-app locales) and the app's words for what `core` names by key |
| `app/src/main/res/values*/` | The strings: English (source), German, French, Spanish, Swiss German (ß → ss), Spain's Spanish (only where it differs) |
| `build-apk.sh` | Build an APK locally |

## How it talks to the server

As the iOS app (see its README): `GET /api/conversations`, `GET /api/conversations/{id}`,
`POST /api/conversations/{id}/messages`, each turn rebuilt from `GET /api/turns/{id}/events` and
followed live (reconnecting from the last event), `GET /api/events` while in front,
`POST /api/conversations/{id}/seen`, stars (`PUT`/`DELETE /api/conversations/{id}/star`,
`GET /api/starred`), search (`GET /api/conversations/search`), agents (`GET`/`POST /api/agents`, `GET`/`PATCH`/`DELETE /api/agents/{id}`,
`POST /api/agents/{id}/run`, `POST /api/agents/{id}/trigger` (from the share sheet and from other
apps), `POST /api/agents/{id}/hook/rotate`, `POST /api/agents/test`,
`GET /api/agents/activity`; for the form, `GET /api/tools`, `GET /api/records`,
`GET /api/notifications` and `POST /api/conversations/{id}/compact`), follow-ups
(`PUT /api/turns/{id}/followups/{call_id}`, and `followups` of a conversation), plans and approvals, files, and the
language (`PUT /api/settings/locale`, and `locale` with each message), Today (`GET /api/timeline`,
`GET /api/turns/{id}/outcome`, `POST /api/asks`, `POST /api/asks/draft`; a 404 means an older server), and memory
(`GET /api/memory`, `DELETE /api/memory/{id}`, `DELETE /api/memory`, `POST /api/memory/export`, `POST /api/memory/import`; a 404 means an older server; the graph is `GET /api/memory/graph`,
laid out in `core`'s `MemoryGraph.kt` as the web's `memory-graph.js` does, and a 404 or `supported: false` there means a server from before it).
Records come from `GET /api/records`, a set's rows from `GET /api/records/{name}`, and go with
`DELETE /api/records/{name}` and `DELETE /api/records` (a 404 means an older server).
Credentials come from `GET /api/credentials`, are saved with `POST` and
`PATCH /api/credentials/{id}`, sealed to `GET /api/credentials/sealing-key` by `core`'s
`Sealing.kt` (HPKE with X-Wing from Conscrypt, which the app brings along since no Android
version it runs on can be relied on to have ML-KEM), read back with `POST …/reveal`, and their log is
`GET /api/credentials/log` (a 404 means an older server).
External requests come from `GET /api/egress` (`before` pages back), are cleared with
`DELETE /api/egress`, and a tool is switched with `PUT /api/tools/{name}/off`.
The push token or endpoint goes to `POST /api/notifications/android/devices`. The lock as on
iOS: a `423` or `"locked": true` in `GET /api/config` shows the lock screen, `POST /api/unlock`
opens it, `POST`/`DELETE /api/vault/devices` enroll and remove the phone, and Settings uses
`GET`/`POST /api/vault` and `POST /api/lock`.

## Continuous integration

`.github/workflows/android.yml` runs the core tests, Android lint and a debug build for every push
and pull request that touches `android/`, and keeps the debug APK as an artifact for a week
(Actions → Android → the run → Artifacts). When a release bumps the Android version, the release
workflow builds the signed APK and publishes it with its checksum as the GitHub Release
`android-v<version>`. It needs these repository secrets:

| Secret | What it is |
| --- | --- |
| `ANDROID_KEYSTORE` | The release keystore (`.jks`), base64-encoded (`base64 -w0 cedar.jks`) |
| `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` | Its password, the key's alias and the key's password |
| `ANDROID_GOOGLE_SERVICES_JSON` | Optional: the Firebase project's `google-services.json`, for FCM |

## Limitations

- Events arrive per model turn and per tool call, not per token, so text appears a turn at a time.
- Document cards open on the web, as does a card whose result the app can't read.
- The server's settings (models, integrations, notification methods) are changed in the web UI.
- The app starts no agent by place or by what the phone is connected to: it asks for no location
  permission. An automation app that can tell can send the broadcast above.
- Android cuts network connections in the background. When you return to the app, running
  responses reconnect and catch up from the event log, and the list is refreshed. Push
  notifications cover the time away.
