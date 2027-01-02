# cedar-chat

A web chat for a cedar server. It is a separate Rust service
(axum + SQLite) that serves a single-page UI and sits between the browser and cedar:

```
browser  ──/api──▶  cedar-chat  ──/v1 (Bearer CEDAR_API_KEY)──▶  cedar  ──▶  vLLM + sandbox
```

The cedar API key stays on the server. The browser only talks to cedar-chat.

## The interface

`/` opens **Today** (`/today/`): one day as a river of what Cedar did, is doing and will do, with
the box to ask for something and when, and what waits on you. The conversations are one link
away, at `/chat/`.

The conversation page, at `/chat/`, says on the left and shows on the right. The
conversation (prompts, Cedar's prose, its questions, the plan, approvals, and tool calls folded
into a "Worked through N steps" line) is a narrow column, and everything a tool produced is a
card on a "stage" beside it, grouped by turn. A conversation that has no result yet (a question
and its answer in words) has no stage: it is one centred column. A bar over the stage stays in
place as the results scroll. It folds the conversation away, so the results have the page and the
message box sits under them; it shows one kind of result at a time (reports, results, files,
pictures, steps) once there is more than one kind; and its **Sources** button opens a panel at
the right with what each turn read and saved. A `[n]` in Cedar's text opens that panel at its
source (with Ctrl, Cmd or Shift held it opens the page). While Cedar works, the bar says which
step of the plan it is on; after a turn whose searches or page fetches failed, it says so, with
*Show* and *Try again*. Under what Cedar said, a list names what the turn made, and each row
shows its card.

What Cedar made is what the reader came for, so on a phone the stage is the page and the
conversation is a sheet under it. Closed, the sheet is the message box with one line of what
Cedar last said; its handle opens it over the results. It opens by itself when Cedar needs an
answer (a plan to agree to, a call to allow) and for a reply that is only words, and closes by
itself when the latest turn's first result lands, unless the reader opened it.

What only means something to someone reading traces (how long a step took, token counts, a
turn's number, tool and model ids) shows in expert mode alone (Settings → Expert mode).

The page's older address (`/v3/`) and the retired interfaces' addresses (`/v1/` "Claude style",
`/v2/` "Cedar style", `/v4/` "Dossier") redirect to `/chat/`, keeping the `#/c/<id>` of a
bookmarked conversation.

### The first start

Cedar can't answer without a model, so a browser that opens a Cedar with none registered gets a
setup page instead of a message box that can't send (`setup.js`). Its first page says what stays
private: where things are kept, that a password encrypts them, that Cedar asks first. It then asks cedar whether a model
server already runs on its computer (Ollama, LM Studio and the other presets of
`model-servers.json`) and offers what it finds with one click; otherwise it offers the desktop
app's own download, a hosted provider (pick it, paste a key) or the address of a server elsewhere.
Reasoning levels, image support and the reply limit are worked out as in Settings → Models. It
ends on one first task, the morning briefing (today's weather where you are, what to wear and the
headlines): the place is guessed from the browser's time zone, one click runs it, and a tick also
saves it as an agent for every weekday at 7:00. A setup that left the page for a model (the
desktop app's download) goes on at the briefing when the page is back. Someone who may
not add models (`CHAT_MODELS_ACCESS=admins` without the admin password) is told who can.

Nobody is asked for a language: the page starts in the browser's, or in the one another device
saved on the server, and Settings → Language changes it.

### Settings

The dialog's pages are grouped by where a person would look, not by subsystem: **What Cedar can
do** (Tools, Skills, MCP servers, Slack), **What Cedar knows** (Memory, Records, Contribute; also linked
beside Agents and Actions), **Your setup** (Models, Voice, Pictures, Phone, Shortcut in the Mac app,
Notifications, Language, Expert mode), **Privacy & activity** (Encryption, External requests, Feedback) and, for
whoever runs the server, **Running Cedar** (Advanced settings, Server). While Cedar has no model
the dialog opens on Models. A page with changes that aren't saved yet says so in the nav, and
closing the dialog then asks whether to save or discard them. On a phone the dialog shows the
list of pages first, each with its current value, and then one page at a time with a way back.
The Tools page lists the tools under headings (Web & everyday, Working with you, On Cedar's
computer, Google, Connected services); what is switched off for the whole server is folded into
one line under its heading, and Google has one **Connect** for its six rows. A page that can't
be used yet says so in plain words, with the variable to set folded away under *For whoever runs
this Cedar*. A tool that isn't set up
says so plainly and has a **Connect** button that opens the key's form in place (after the admin
password, where keys need it); the tools' function names, the models' addresses and ids, the
turn limit and the system prompt show in expert mode.

## Features

Every interface has all of these, except where noted:

- A conversation list (a drawer behind the menu button)
  with new chat, rename (click the title), and delete
- [Private chats](#private-chats), which are in no list, are not remembered and are deleted when
  you leave them
- Replies stream in as the agent works. Text, tool calls (`bash`, `run_python`, the file,
  document, chart, web, and weather tools, and `web_search` when cedar has a search engine) with their input and
  output, errors, and token usage are shown as they happen
- A stop button cancels the running response
- [Slack](#slack): message the Slack app or mention it in a channel, and the answer comes back in
  the thread, with plans and approvals as buttons (when the server has a Slack app)
- [An outbox](#the-outbox): what an agent would have sent or changed in your accounts waits on the
  Agents page until you approve, edit or discard it
- [Feedback](#feedback): when Cedar can't do something you asked for, it says so in a card you can
  send as feedback, which stays on this server
- **Show me how**, in the Mac app: a choice under *On my screen* beside the send button. Cedar looks at your screen
  and shows you one step at a time, marked on the screen and listed in the conversation with
  **Done** and **I'm stuck**; you do every step yourself. It asks once whether it may look.
  The steps of a finished guide can be saved as an [action](#actions)
  (see [the app's README](../desktop/README.md#show-me-how))
- **Do it for me**, the other choice there: Cedar does the steps itself on your screen while you watch. It
  asks once, marks each action before it makes it, and pauses when you move the pointer
- [A keyboard shortcut](#the-keyboard-shortcut), in the Mac app, brings Cedar up from any application
- [Actions](#actions): show Cedar how to do what it couldn't, by recording your screen while you do
  it; a model writes the steps, you correct and save them, and Cedar follows them from then on,
  with a password it can type but never sees, if you store one
- A response that needs your OK while you are away [is announced](#when-a-response-waits-for-you)
  by your notification method, and "Always allow" is offered only once you have allowed the same
  thing a few times
- Expert mode (Settings → Expert mode, saved in this browser) adds a Trace button to each message
  you send. It opens a dialog with everything the agent did for that response, from cedar's
  `GET /v1/runs/{id}/trace` (`/api/turns/{id}/trace` here): a timeline of each model call (the
  parameters and messages it was sent, with the ones new since the previous call marked, and the
  response with its reasoning, tool calls, stop reason, tokens and time) and each tool call (input,
  output, time) in between, with the plan, approvals and blocked connections where they happened;
  the conversation as the model sees it; the system prompt and tool definitions; the event log;
  and the whole trace as JSON to copy or download (`trace-view.js` and `trace-view.css`)
- A files panel (the folder button in the header) lists what the agent saved under `/workspace`
  and downloads any of it; finished `write_file`, `generate_pdf`, `generate_chart`, and
  `download_file` calls get a download button too
- A `generate_chart` call is drawn as a chart card from the data the agent gave it, rather than as
  the picture it saved: the title, a legend whose entries hide and show their series, the plot drawn
  to the card's width in a fixed palette with light and dark steps (lines, areas, grouped or stacked
  bars, horizontal bars, scatter points, a histogram's bins, or a donut with its slices listed), a
  tooltip that reads every series where you point (a crosshair over lines, the category over bars,
  the nearest point of a scatter, a slice of a pie; arrow keys move it too), and the data as a table
  folded under it. Very long series are thinned on the card; the saved file has every point. It goes on the stage with the file's View and Download buttons (`chart-view.js` and `chart-view.css`). If the data can't be drawn, the picture is shown.
  Any other tool can show charts the same way by printing `[chart] {spec}` lines (the spec is
  `generate_chart`'s input without a path): they are drawn on
  its card with the rest of its output folded under them (see
  [Personal tools in Python](../README.md#personal-tools-in-python)); `tandem_glucose` does this
- The images the agent produces are shown in the response, once each, after its reply: a chart
  from `generate_chart` that wasn't drawn as a card, a picture `write_file` or `download_file` saved, or one a `bash` command
  or `run_python` script created (from the files the call lists). A file that was rewritten
  several times is shown as it is when the response ends. They go in an images card on the stage after the response's other cards. An image the agent refers to in its text as
  `![caption](chart.png)` is shown in place of the reference, and not again below. PNG, JPEG, GIF,
  WebP, BMP, AVIF, and SVG files up to 16 MB are shown; at most 12 per response, loaded as they
  scroll into view. Each has View and Download buttons under it, and a click on the picture opens
  it full size
- A Markdown or text file the agent writes, or a PDF it makes from Markdown, is shown
  rendered as a document card on the stage, with Copy and Download, and the stage rests on it when the
  response ends. Searches (each result as a link with its snippet), commands and scripts with their
  output, and the pages and files the agent read are cards folded to one line that open on a click;
  a failed call opens on its own. Each tool call is also a step row in the conversation, and clicking
  it jumps to the card. The split between the two columns can be dragged (double-click resets it); on a
  narrow screen they become **Conversation** and **Results** tabs, with a count of results that landed
  while the conversation was showing
- A View button opens a workspace Markdown file (`.md`, `.markdown`) as rendered Markdown, a PDF in
  the browser's own PDF viewer, and an image at full size, in a dialog. It is in the files panel, on
  finished file-tool calls, and on the page of a generated PDF. Markdown files over 2 MB and images
  over 16 MB are not previewed. A file named `.pdf` that is not a PDF, or `.png` that is not a PNG,
  is refused. Workspace images inside a Markdown file (`![caption](chart.png)`, relative to
  `/workspace` as `generate_pdf` resolves them) are shown; images from the web are not fetched
- A `show_map` tool call (when cedar offers the tool) is drawn as a map: a numbered pin for each
  place on an OpenStreetMap map you can pan and zoom (click it first, so the wheel keeps scrolling
  the conversation), a list of the places with their coordinates under it, and a note for any names
  cedar could not find. It is a card on the stage. The list is also what you see if the tiles can't load. If the result isn't a usable map, only
  the tool call's raw output is shown
- A `weather_forecast` tool call is drawn as a weather card, read from the same text report the
  model gets: the place and its local time, the current conditions with a large icon (a moon at
  night, between the day's sunset and sunrise), the temperature, feels like and the day's high and
  low, then tiles for humidity, wind with an arrow for its direction, gusts, precipitation, UV and
  daylight. Under it one row per day: its icon, chance of rain, and the low and high as a bar on a
  scale shared by all days (coloured from cold to warm; a dot marks the current temperature on
  today's bar). Click a day to see its wind, precipitation, UV and sunrise to sunset. Conditions are
  translated; the Open-Meteo credit its license asks for is at the bottom. If the report can't be
  read, only the tool call's raw output is shown
- A `show_recipe` tool call (when cedar offers the tool) is drawn as a recipe card: the photo of the
  dish cedar found (loaded from Wikimedia, see [Recipe photos and privacy](#recipe-photos-and-privacy); credited with a link to its page; the title alone if there
  is none or it fails to load), the times and servings, the ingredients as a checklist, and the steps
  as a timeline. The steps appear one after another the first time the card is on screen. Tick a
  step's number to mark it done, or use the button under the timeline to finish the current step
  and move on: the line fills in and the next step is highlighted. It is a card on the stage
- A `plan_trip` tool call is drawn as a trip card: the recommended way to go and why, a map of the
  chosen option's route between an A and a B pin (each transit line in its own color, walks dotted),
  a row per option (transit with its line badges, times and transfers; drive; rideshare with its
  estimated fare; walk), and the chosen option's steps on a timeline. Click a row to see that option
  on the map and in the steps. Times are shown in the trip's time zone when the planner gives one.
  It is placed like a map (`transit-view.js` and `transit-view.css`, which draw with the map view)
- A `compare_stocks` tool call is drawn as a stock card: a quote tile per symbol (price, the day's
  move, and its buy/hold/sell call), a line chart of the period (1M to 5Y) as % change against the
  benchmark index (dashed) or as one symbol's price, with a crosshair that lists every line's value
  (arrow keys move it too), then the selected symbol's rating: the call on a sell–hold–buy gauge with
  its confidence and summary, every factor with its score bar and the reasoning behind it, what would
  change the view, and key numbers (52-week and day ranges, moving averages, RSI, volatility,
  drawdown, beta). Pick a tile to see another symbol. Below are the returns of every symbol side by
  side and the news, which can be filtered by symbol; headlines open in a new tab. It is a card on the stage (`stock-view.js` and
  `stock-view.css`; see [Stock news and privacy](#stock-news-and-privacy))
- A `search_products` tool call (when cedar offers the tool) is drawn as a product card: the
  model's recommendation in a few sentences, then a tile per option with its photo, its badges
  (top pick, best value, premium or budget pick, best rated), the price with the regular price and
  the savings, its stars with the number of reviews, and the verdict on them. A price that comes
  from review text rather than a store page is marked "≈", and one no page stated reads "Price at
  the store". Pick a tile to see the product below: a photo gallery (click a thumbnail, or use the
  arrow keys), the price, its stock when the store said, a View at button that opens the shop's
  page in a new tab, why it fits and who it suits, its pros and cons, the reading of its reviews
  (the stars, the rating adjusted for how many reviews there are on a bar, the verdict and how much
  to trust it, and a sentence), the description, key features, specs, and the numbered sources
  behind it, then a strip of comparable options with how much more or less each costs. Click one to
  see it in turn, with a button back to the option it was compared to. It is a card on the stage (`product-view.js` and `product-view.css`; see
  [Product photos and privacy](#product-photos-and-privacy))
- A `search_flights` tool call (when cedar has a SerpApi key) is drawn as a flights card: the route,
  the day (one way, round trip with the day back, or the return flight), the passengers and the
  cabin; Google's price insight (low, typical or high for the route, the typical range, the cheapest
  price now) with a sparkline of the price history; then a row per flight with its price (for the
  whole trip on a round trip), a Top pick badge, the airline's logo and names, the departure and
  arrival times as the airports' local times (with "+1" when it lands a day later), the duration,
  the stops, and flags for flights that are often delayed, overnight, or emit notably less or more
  CO₂. Click a row to open its segments (flight number, aircraft, legroom) and layovers. After the
  model picks a flight, the card lists where to book it: each seller with its price, fare and bag
  fees, and whether it is a separate ticket for one way, with a Book on Google Flights button. It is a card on the stage (`flight-view.js` and
  `flight-view.css`; see [Flight data and privacy](#flight-data-and-privacy))
- An `ask_user` tool call, when the agent needs a clarification before it goes on, is drawn as a
  form: each question with its options as radio buttons (pick one) or checkboxes (pick any), and
  always a field for an answer in your own words (for an open question, that field alone). Send
  answer sends what you picked and wrote as your next message, with each question repeated so the
  agent knows which answer is which; you can also just reply in the message box. Once a later
  message is in, the form is closed. It goes in the
  conversation column (`clarify-view.js` and `clarify-view.css`). An [agent](#agents)'s run is
  told nobody is watching: it assumes what it can, and asks only what it can't do without. A
  question ends the run; you are told it needs your answer, it waits under Now on Today, and your
  answer continues the run in its conversation
- Markdown rendering: headings, lists, tables, quotes, links, and code blocks with a copy button
- Light and dark themes (follows the system), plus a mobile layout
- The send button names the model and reasoning level the message goes with, and opens a menu
  of the registered models with the levels each declares; an optional access token
- [Tools and settings](#tools-and-settings): the tools, model, turn limit and system prompt every
  conversation gets, a Tools button to change the tools of one conversation, and (for admins)
- [the models](#models) cedar can use, the engine its web search uses, its Best Buy and SerpApi keys, its Slack token and its Google account
- [Attachments](#attachments): PDFs, Word, Excel and PowerPoint documents, CSV and JSON files go with a message to any model, and images to a model registered as
  accepting them, by the paperclip button, by dropping them on the message box, or by pasting them
- Starred conversations: the star button in the header stars the open conversation, a chat or a
  run of an agent alike, and a **Starred** list at the top of the sidebar (the drawer in the other
  styles) lists them, most recently starred first, with a clock on agents' runs. Stars are kept
  by this server, so the same list shows in every browser, the
  [Cedar app for macOS and Windows](../desktop/README.md) and the Cedar iOS and Android apps; a page picks up
  stars set elsewhere when it comes back into view, and every minute while it is shown
  (`star.js` and `star.css`)
- Search: a search box at the top of the sidebar (the drawer in the other styles) finds
  conversations, chats and agents' runs alike, by their title and by what was said in them, your
  messages and Cedar's answers. A conversation matches when it has every word you typed, in any
  case; the results take the place of the sidebar's lists, most recently active first, each with
  the passage that matched and the words marked. Ctrl+K (⌘K on a Mac) puts the cursor in the box,
  the arrow keys walk the results, Enter opens the first one and Escape empties the box
  (`search.js` and `search.css`)
- [Agents](#agents): prompts that run on their own, on a schedule, when something changes, when a
  webhook is called, or when mail or a calendar event comes up, made from scratch or from a
  finished conversation; a page lists them and every run's result, with what started it
- [Notifications](#notifications): a response that finishes while you are in another conversation,
  another tab, or away is marked unread in the conversation list and counted in the page title and
  on the bell button, whose inbox lists it (agents' runs too); a question the agent asked is
  marked "Needs answer". Out of the app, by the method you pick in Settings: a desktop
  notification from the [Cedar app for macOS and Windows](../desktop/README.md), a browser push (tab open or not), a push to the
  Cedar iOS or Android app, a phone push through Pushover, or an email

## Running it

```sh
# 1. Start cedar (see the top-level README), e.g.
CEDAR_API_KEYS=devkey cargo run -p cedar

# 2. Start the chat server and open http://127.0.0.1:3000
CEDAR_API_KEY=devkey cargo run -p cedar-chat
```

The UI is plain HTML, CSS, and JavaScript in `static/` (`v3/` for the page:
`index.html`, `app.js` and `style.css`, with `ledger.js` and `ledger.css` for where a turn's pieces
go; `i18n/` for the translations, `v3.js` being the page's,
`setup.js` and `setup.css` for the first start, `file-viewer.js` for the file preview, `image-view.js` and
`image-view.css` for the images the agent produces, `map-view.js` and
`map-view.css` for the maps, `transit-view.js` and `transit-view.css` for trips, `stock-view.js` and
`stock-view.css` for stocks, `product-view.js` and `product-view.css` for products, `flight-view.js` and `flight-view.css` for flights, `clarify-view.js` and `clarify-view.css` for clarifying questions, `followup-view.js` and `followup-view.css` for suggested follow-ups,
`agents.js` and `agents.css` for the Agents page, `star.js` and `star.css` for starred
conversations, `search.js` and `search.css` for the search over the conversations, `notify.js` and `notify.css` for the inbox
of finished responses and the Notifications settings, `sw.js` for the service worker behind browser
push, and
`models.js` and `models.css` for the send button's model menu, `settings-shell.js` for the Settings
dialog's frame (its left nav, one page at a time, and the Save footer), `settings.js` and `settings.css` for the
Tools, Models, Advanced settings and Server pages, which every interface shares, `vendor/leaflet/` for the map
library, and
`index.html`, which sends `/` to the chosen one). It is
compiled into the binary, so there is no Node build step. Restart the server after you edit those
files. The logo and icons are not in `static/`: they come from `../docs/assets/` (shared with the
root README and the landing page) and are served under `/assets/`.

### Images

Every image the page shows comes through this server's `/api/conversations/{id}/files/{path}`
with the access token, like a download, so nothing is fetched from elsewhere: a `![caption](url)`
that points at the web stays a link. The bytes are shown from a `blob:` URL whose type is taken
from the file's extension, never from the content, so a file named `.png` is decoded as a PNG or
not at all, and an SVG is drawn by an `<img>`, which runs none of its scripts and loads nothing it
references. "Open in new tab" in the viewer is offered for PDFs and raster images only, since a
tab of its own would run an SVG's scripts with the page's origin.

### Maps and privacy

[Leaflet](https://leafletjs.com) 1.9.4 (BSD 2-Clause, license in `static/vendor/leaflet/LICENSE`) is
served from this server and loaded the first time a map is shown, so no third-party code runs in
the page, which holds your access token. The map tiles are the one thing that comes from elsewhere:
the browser fetches them from `tile.openstreetmap.org`, which sees the viewer's IP address and the
area shown. OpenStreetMap's [tile usage policy](https://operations.osmfoundation.org/policies/tiles/)
allows light use like this and asks for the attribution the map displays; a busy deployment should
use its own tile server (the URL is `TILES` in `static/map-view.js`). The chat server itself makes
no requests for maps; cedar looks the places up (see the top-level README).

### Recipe photos and privacy

The photo on a recipe card is the other thing that comes from elsewhere: the browser loads it from
the `https` address cedar found, normally `upload.wikimedia.org`, without a referrer, so Wikimedia
sees the viewer's IP address and which photo was shown, but not this page. The photo is an `<img>`
and the rest of the card is set as text, so nothing in the tool's result runs in the page. The chat
server itself makes no requests for recipes; cedar searches Wikipedia and Commons (see the top-level
README). Set `RECIPES=off` on cedar to remove the tool.

### Stock news and privacy

The stock chart is drawn in the page from the prices in the tool's result; nothing is loaded for it.
Headline thumbnails are the one thing on a stock card that comes from elsewhere: the browser loads
them from the `https` addresses Yahoo Finance gave, without a referrer, and leaves them out if they
fail. Headlines are links that open in a new tab without a referrer. Everything else is set as text,
so nothing in the tool's result runs in the page. The chat server makes no requests for stocks;
cedar asks Yahoo Finance (see the top-level README). Set `STOCKS=off` on cedar to remove the tool.

### Product photos and privacy

Product photos are the one thing on a product card that comes from elsewhere: the browser loads
them from the `https` addresses cedar found on the shops' pages (or Brave's thumbnail server),
without a referrer, so each shop sees the viewer's IP address and which photos were shown, but
not this page; a photo that fails to load leaves a placeholder. The View at button and the sources
are links that open in a new tab without a referrer. Everything else is set as text, so nothing in
the tool's result runs in the page. The chat server makes no requests for products; cedar searches
and reads the pages (see the top-level README). Remove the Brave and Best Buy keys (Settings →
Server) or set `PRODUCTS=off` on cedar to remove the tool.

### Flight data and privacy

Airline logos are the one thing on a flights card that comes from elsewhere: the browser loads them
from the `https` addresses in the result (Google's `gstatic.com`), without a referrer; a logo that
fails to load leaves a plane icon. The Google Flights button is a link that opens in a new tab
without a referrer. Everything else is set as text, so nothing in the tool's result runs in the
page. The chat server makes no requests for flights; cedar asks SerpApi's Google Flights API (see
the top-level README). Remove the SerpApi key (Settings → Server) or set `FLIGHTS=off` on cedar to
remove the tool.

## Configuration

| Variable | Default | Meaning |
| --- | --- | --- |
| `CEDAR_API_KEY` | required | One of cedar's `CEDAR_API_KEYS` |
| `CEDAR_URL` | `http://127.0.0.1:8080` | cedar's base URL |
| `CHAT_BIND_ADDR` | `127.0.0.1:3000` | Where the chat server listens |
| `CHAT_DATABASE_URL` | `sqlite://cedar-chat.db` | Conversation storage |
| `CHAT_ACCESS_TOKEN` | unset | If set, the page asks for this token and the API requires it |
| `CHAT_ADMIN_TOKEN` | unset | If set, Settings offers [the models](#models) and the [integrations](#integrations) (cedar's API keys and Google account) to whoever enters it. Must differ from `CHAT_ACCESS_TOKEN` |
| `CHAT_MODELS_ACCESS` | `users` | Who may add, change and remove [the models](#models): `users` (everyone the access token lets in) or `admins` (the admin token; set this on a server several people use). API keys and the Google account stay with admins either way |
| `CHAT_PUBLIC_URL` | `http://<CHAT_BIND_ADDR>` | This server's address as the browser reaches it; "Connect Google" sends Google `<CHAT_PUBLIC_URL>/api/oauth/google/callback`, except for a browser that opened the chat at a loopback address (`127.0.0.1`, `localhost`), which is sent back to that address. "Sign in" on an [MCP server](#mcp-servers) gives its authorization server `<CHAT_PUBLIC_URL>/api/oauth/mcp/callback` the same way, which cedar takes only on https or on this computer |
| `CHAT_ATTENTION_DELAY_SECS` | `20` | How long a response may wait for you (an approval, a plan to agree to) before you are told by your notification method (see [When a response waits for you](#when-a-response-waits-for-you)) |
| `CHAT_FEEDBACK_ISSUES_URL` | `https://github.com/hanneshapke/cedar/issues/new` | Where *Report it to the project* opens an issue for [a report](#feedback) the person files themselves: an `https` "new issue" address that takes `title` and `body`. `off` removes the link. The server sends nothing there |
| `CHAT_PRIVATE_TTL_SECS` | `86400` | How long a [private chat](#private-chats) that nobody ended may sit idle before the server deletes it |
| `CHAT_HISTORY_MAX_BYTES` | `40000` | How much earlier conversation is inlined if the previous run is gone from cedar, or compacted for an agent in that case (at most 60000) |
| `CHAT_PUSHOVER_URL` | `https://api.pushover.net/1/messages.json` | Where Pushover messages go (for tests) |
| `CHAT_APNS_URL` | unset | Where iPhone pushes go instead of Apple's production or sandbox APNs (for tests) |
| `CHAT_FCM_URL` | `https://fcm.googleapis.com` | Where Android pushes through Firebase go (`…/v1/projects/{project}/messages:send`; for tests) |
| `CHAT_GOOGLE_TOKEN_URL` | `https://oauth2.googleapis.com/token` | Where the Firebase service account's signed assertion is traded for an access token (for tests) |
| `CHAT_TAILSCALE_CLI` | found | The `tailscale` CLI that Settings → Phone asks about Tailscale, when it isn't in the usual places or on `PATH` |
| `CHAT_UPDATE_CHECK` | `on` | Look up the latest GitHub Release a minute after the start and every six hours, and show a banner when it is newer (see [Updates](#updates)). `off` makes no requests to GitHub. The desktop app sets it `off`, it updates itself |
| `CHAT_EGRESS_LOG` | `on` | Keep a record of what this server itself sends to outside APIs (push services, Pushover, mail, the corpus, Slack, the update check) for [Settings → External requests](#external-requests). `off` keeps none; `all` also records requests to this computer |
| `CHAT_UPDATE_DIR` | unset | The directory the root `cedar-update` unit watches (`/var/lib/cedar/update` in [DEPLOYMENT.md](../DEPLOYMENT.md#updates)). When set, an admin's *Update* in the banner installs the release; otherwise the banner shows the commands to run |
| `CHAT_UPDATE_URL` | `https://api.github.com/repos/hanneshapke/cedar/releases/latest` | Where the latest release is looked up (for tests) |
| `CHAT_CONTRIBUTIONS_URL` | the project's corpus | The base URL of a [cedar-contrib](../contrib/README.md) ingest that a conversation can be [contributed](#contributing-a-conversation) to; unset, the project's own ingest. `off`, and nothing can be sent; the review dialog still exports a bundle to a file |
| `CHAT_SLACK_APP_TOKEN` | unset | The Slack app's app-level token (`xapp-…`, scope `connections:write`), which opens the Socket Mode connection people talk to Cedar through (see [Slack](#slack)). Set with `CHAT_SLACK_BOT_TOKEN`, or neither; without them an admin can save both in Settings → Slack instead |
| `CHAT_SLACK_BOT_TOKEN` | unset | The same app's bot token (`xoxb-…`), which answers in Slack. It may be the token cedar's `SLACK_BOT_TOKEN` has |
| `CHAT_SLACK_API_URL` | `https://slack.com/api` | The root of Slack's Web API, for tokens from the environment or Settings (for tests) |

Without `CHAT_ACCESS_TOKEN`, anyone who can reach the chat server can run the agent with your
cedar key. Keep the default loopback bind, or set a token before listening on a public address.

## Users

A server starts with one user, the *primary* one: whoever presents `CHAT_ACCESS_TOKEN` (or
anyone, without one). More people are added over the API with the admin token, and each signs in
with an access token of their own, entered where the page or an app asks for the token:

```sh
curl -s -X POST -H "Authorization: Bearer $CHAT_ACCESS_TOKEN" -H "X-Admin-Token: $CHAT_ADMIN_TOKEN" \
     -H 'content-type: application/json' -d '{"name": "Ada"}' localhost:3000/api/users
# {"user": {"id": "0193…", "name": "Ada", ...}, "token": "…"}   the token is shown this once
```

Two things have to be set first: `CHAT_ACCESS_TOKEN` and `CHAT_ADMIN_TOKEN` here, and this
server's `CEDAR_API_KEY` in cedar's `CEDAR_SERVICE_KEYS` (see
[Acting for users](../README.md#acting-for-users)); `POST /api/users` answers `409` until cedar
agrees.

Each user has their own conversations, starred list, search and inbox, agents and their runs,
settings (defaults, language, notifications, contributing), registered browsers and phones, and
contribution receipts; another user's conversation or agent is a `404`. In cedar, a user's runs,
traces, memories and records are filed under the user's id, so the Memory and Records pages are
theirs too. The primary user's stay where they always were, under this server's own key, which is
why adding users changes nothing for a server that had one.

The Google account under Settings → **MCP servers** is the primary user's. Everyone else connects
their own, without the admin token: Settings → **Tools** shows *Your Google account* with a
**Connect Google** button, once an admin has saved the OAuth client. Until they do, their messages
and agents have no Gmail, Calendar, Drive, Sheets, Slides or Tasks tools; nobody's runs can read another person's
mail. If the OAuth client is still in *Testing* in the Google Cloud console, each person's address
has to be on its list of test users.

*Add another account* connects further ones beside it, each with a name and, if it needs one, an
OAuth client of its own; see [Several Google accounts](../README.md#several-google-accounts).

Shared by everyone on the server, for now: the models and the server settings (with the default
`CHAT_MODELS_ACCESS=users`, any user can change them), the other integrations (the search keys,
and the Slack token, which every user's runs can use), and the personal tools. There is no page for
managing users yet.

[Pairing](#pairing-the-ios-and-android-apps) a phone hands it the token of whoever opened the
page, so the phone is theirs; the shared `CHAT_ACCESS_TOKEN` is shown to the primary user only.

## Updates

When a release newer than this cedar-chat is out, every UI shows a banner at the top with its
release notes, **Update** and **Dismiss** (dismissed for that version, in that browser). The
check is a `GET` of GitHub's latest-release API, with the ETag of the last answer so an unchanged
release costs nothing; it sends nothing about this server but its version in the User-Agent.

What *Update* does depends on where the chat runs:

- **Linux under systemd, with the `cedar-update` unit** ([DEPLOYMENT.md](../DEPLOYMENT.md#updates)):
  it asks for the admin token if the tab doesn't have it, writes `{"version": …}` to
  `$CHAT_UPDATE_DIR/request`, and the root unit downloads the release's tarball for this CPU and
  `checksums.txt` from GitHub, checks the tarball against it, installs both binaries, restarts
  both services, and puts the old binaries back if cedar doesn't come up. The banner follows its
  progress (`status.json` in the same directory) and reloads the page once the new version
  answers. Restarting ends a response that is still running, and the banner says so before it
  starts.
- **Linux without it**, or built from source: *How to update* shows the commands to run.
- **The Mac and Windows app**: the app updates itself (see
  [desktop/README.md](../desktop/README.md#updates)) and drives this banner.

## How conversations map onto cedar

The first message in a conversation starts a new cedar run. Each later message starts a run that
**continues** the previous one (`parent_id` in cedar's API), so the agent keeps:

- the whole conversation, including its earlier tool calls and their results, and
- its sandbox workspace: files written under `/workspace` are still there, as are packages the
  agent `pip install`ed (they go to `/workspace/.local`). Running processes are not, since each
  run gets a new container.

cedar removes a workspace once it has been idle for `WORKSPACE_TTL_SECS` (24 hours by default).
After that, a follow-up still has the conversation but starts with an empty workspace, and the
model is told so.

If cedar no longer has the previous run (it was deleted, or cedar's database was reset), cedar-chat
falls back to starting a new run with the earlier exchanges inlined in the prompt, up to
`CHAT_HISTORY_MAX_BYTES`. [Attachments](#attachments) live in cedar's run, so earlier ones are gone
with it; only the new message's files go along.

Only one response per conversation runs at a time. The UI replays each turn from cedar's event log,
so reloading the page or opening a conversation shows the full tool trace. Deleting a conversation
also deletes its runs on cedar (best effort), which frees the workspace.

## Private chats

The **Private** button in the composer, on the new-chat screen, makes the chat you are about to
start a private one. It is for something you want neither remembered nor kept:

- It is in no conversation list, Starred list, search or inbox. The tab is titled *Private chat*,
  not after what you wrote.
- Its runs are cedar's [private runs](../README.md#private-runs): Cedar is shown nothing from
  [memory](#memory) and saves nothing to it or to [records](#records), and no trace of its model
  calls is kept, so there is no Trace button.
- Nothing about it is sent anywhere: no push, mail, Pushover or desktop notification when a
  response finishes or waits for you, and no notice to your other tabs.
- It can't be starred, [contributed](#contributing-a-conversation) or made into an agent.

It is deleted when you leave it: **End chat** in the note above the message box, opening another
conversation, or starting a new one. A response still being written is stopped. Deleting removes
the conversation here and its runs on cedar, and with them its messages and workspace files, so
download what you want to keep first. Reloading the page keeps the chat (its address still opens
it); a chat that was never left, such as a closed tab, is deleted by the server once nobody has
written in it for `CHAT_PRIVATE_TTL_SECS` (a day).

A conversation is private from its first message or not at all. While it lasts, the conversation
and its runs are stored like any other, on your own servers; what it asks the model and the tools
it uses (a web search, say) go where they always go.

The iOS and Android apps have private chats too: a new chat has a **Private Chat** button (the
crossed-out eye) in its top bar, shown when the server says it has them (`private_chats` in
`GET /api/config`). There the chat is deleted when you go back to the list, open another
conversation or tap **End Chat**; putting the app in the background keeps it.

## Notifications

A response that ends while nobody is looking at its conversation is not lost in the list. The
server follows cedar's stream of the key's finished runs (`GET /v1/events`, see [Being told when
a run ends](../README.md#being-told-when-a-run-ends)) in the background, from the id of the last
notification it handled, which it keeps in its database: a restart of either service loses
nothing. When a run ends it brings the turn up to date, marks it unseen, and tells every open tab
over `GET /api/events`.

What the page does with that:

- The conversation list marks a conversation with an unseen finished (or failed) response with a
  dot and a bold title, and one whose last response was a question (`ask_user`) with a **Needs
  answer** chip, until the answer is sent.
- The bell button in the header counts the unseen responses, agents' runs included, and the
  page title carries the count (`(2) Cedar`). Clicking the bell lists them, newest first, with
  what happened (finished, failed, needs your answer) and when; a row opens the conversation,
  and **Mark all read** clears the list.
- A response that finishes in another conversation while the tab is visible is announced in a
  toast.
- Looking at a conversation marks its responses seen: opening it, watching its response end with
  the tab visible, or coming back to the tab. A response that ends while the conversation is open
  but the tab is hidden stays unread until then. The page tells the server with
  `POST /api/conversations/{id}/seen`.

A run the user stopped is not announced. Responses from before this feature count as seen.

### When a response waits for you

A response can stop in the middle to ask: a risky call needs your OK, or its plan is to be agreed
to. cedar only waits so long (`APPROVAL_TIMEOUT_SECS`, five minutes unless changed), and the
request used to be on the page alone. Now the server follows the run of every message sent from
the page, and:

- every open tab hears of a wait at once (a `turn.waiting` notice on `GET /api/events`); a tab on
  another conversation says so in a toast;
- a wait that is still unanswered after `CHAT_ATTENTION_DELAY_SECS` (20) goes out by your default
  notification method, with what the call would do: *Invoice: needs your OK*. One answered
  sooner, by whoever is looking at the page, is never announced. With "only in the app" nothing
  is sent.

If nobody answers in time, a call that would have sent or changed something in your accounts is
not lost: it is kept in [the outbox](#the-outbox), and the finished response is announced as
*waiting for your approval*. Anything else is skipped, and the reply says so. Runs started from
Slack are not followed this way: their requests are posted in the thread. A wait that is going
when this server restarts is not announced.

**"Always allow" is earned.** An approval offers *Always for …* only once you have allowed the
same thing (a host, a package) three times since you last declined it (cedar's
`ALWAYS_ALLOW_AFTER`); until then the card says how many more it takes. Sending mail, posting to
Slack and deleting files are asked about every time, as before.

### Out of the app

Settings → **Notifications** sets up the ways to be told when you are not looking at the page at
all, as one list of methods: pick one as the default and its setup unfolds (a **Set up** link opens
another's without picking it); each has its credentials, a **Set up** badge once it can send, and
**Send a test**, which saves first. The server sends a message a few seconds after cedar says the run ended,
unless the response was looked at in the meantime (a page that watched it end marks it seen first).

- **Desktop notification**: a notification in Notification Center (a toast on Windows) from the
  [Cedar desktop app](../desktop/README.md), its window open or not; clicking it is meant to open the conversation. The app follows
  `GET /api/notifications/desktop/events`, and its first connection sets the method up (and makes
  it the default if none was chosen). It is offered once the app has connected; a send while the app
  isn't running fails and says so. The app's web view can't take browser push, so the app hides
  that method.
- **Browser push**: a notification from this browser even when the tab is closed, through a
  service worker (`sw.js`) and the browser's push service, signed with VAPID keys the server makes
  on first use. **Turn on in this browser** asks the browser for permission and subscribes it; every
  subscribed browser is listed and can be removed, and a browser the push service reports gone is
  dropped. Browsers only allow this on `https` or on `localhost`, so it works over the SSH tunnel
  of the [deployment guide](../DEPLOYMENT.md) and behind a TLS proxy. A push that arrives while a
  Cedar tab is in front is left to that tab. An optional contact address goes with each push, as
  some push services ask for one.
- **iPhone push**: a notification from the [Cedar iOS app](../iOS/README.md), through Apple's
  push service (APNs). Needs an APNs key from your Apple developer account (Certificates,
  Identifiers & Profiles → Keys: make a key with *Apple Push Notifications service* on, download
  its `.p8` file, note the key id), your team id (under Membership), the app's bundle id
  (`dev.cedar.Cedar` unless you changed it in Xcode), and whether the app was installed from Xcode
  (**Sandbox**) or the App Store or TestFlight (**Production**). Every iPhone that opens the app
  against this server and allows notifications registers itself and is listed, and can be removed;
  one Apple reports gone is dropped. A tap on the notification opens the conversation in the app.
  `CHAT_APNS_URL` points the pushes somewhere else (a mock in tests).
- **Android push**: a notification from the Cedar Android app, through Firebase Cloud Messaging
  (FCM), or through [UnifiedPush](https://unifiedpush.org) on a phone without Google Play
  services (the [ntfy](https://ntfy.sh) app as the distributor). Every phone that opens the app
  against this server and allows notifications registers itself with its FCM token or its
  UnifiedPush endpoint (https only) and is listed, and can be removed; one the service reports
  gone (FCM: 404, `UNREGISTERED`, or a 400 that blames the token; UnifiedPush: 404 or 410) is
  dropped. UnifiedPush needs nothing set up here. FCM needs the key of a service account of the
  Firebase project the app was built with (Firebase console → Project settings → Service
  accounts → Generate new private key): paste the JSON file; the server signs a token request
  with it (RS256) and trades it at Google for an access token, kept for 50 minutes. The push
  carries data only, `{"kind": "turn"|"test", "conversation_id": "<id, empty for a test>",
  "tag": "<the turn's id>"}`, never the conversation's text: the app fetches what to show from
  this API, so nothing is sent unencrypted to a UnifiedPush server or through Google.
  `CHAT_FCM_URL` and `CHAT_GOOGLE_TOKEN_URL` point it somewhere else (a mock in tests).
- **Phone push via Pushover**: a push to the [Pushover](https://pushover.net) app on your phone.
  Needs an application token (make an application at pushover.net/apps) and your user key.
- **Email**: a mail through an SMTP server: host, port (left empty, the connection's usual one),
  TLS, STARTTLS or plain, a user name and password if the server wants them, and the sender and
  recipient addresses. A Gmail account takes an app password with STARTTLS on `smtp.gmail.com`.

Which method is used, and for what:

- **Default method** (only in the app, or one of the set-up methods) covers responses in
  conversations, and **Send it for** chooses between what needs you (a failure, a question the
  agent asked, an agent's run) and every response that ends while you are not watching it.
- Each [agent](#agents) has a **Notify me by** picker in its form: the
  default, only in the app, or any set-up method, for that agent alone. An agent with a method of
  its own is announced on every finished or failed run, whatever **Send it for** says. The choice is
  shown with the agent in the list.

The last delivery, test or real, is shown with what the service answered. The credentials stay in
this server's database (`CHAT_DATABASE_URL`), as they are, and are never sent back to the page;
keep that file as private as the cedar key.

## Agents

An agent is a prompt that Cedar runs on its own, with a **trigger** that says when. The **Agents**
page (`#/agents`, linked from the sidebar in every style) lists them, grouped by what starts them:

| Trigger | Starts a run |
| --- | --- |
| On a schedule | Every day, on weekdays, every week on a weekday, every month on a day (the last day in a shorter month), every N minutes, hours or days (at least 15 minutes), or once at a date and time. Times are local: the browser's time zone is sent along (an IANA name like `Europe/Berlin`), so daylight-saving changes are handled |
| When something changes | Every few minutes (5 unless you say) the chat server looks at a value **without calling a model**, and starts a run only when the value passes a test. The value comes from a web address (a JSON API's reply, or a page's text), one of cedar's tools that can be called outside a run, or one of your [record sets](#records); a path such as `price.eur` picks it out of a JSON result. The test is *changes*, *is below / at most / above / at least* a number, *is exactly*, or *contains* |
| When a webhook is called | Another app or device sends a `POST` to the agent's address with its secret (see [Webhooks](#webhooks)) |
| When mail arrives | New mail matching a Gmail search (`from:billing@example.com has:attachment`), or any mail with an empty search |
| Around calendar events | Some minutes before an event starts, when a new event appears, or both, optionally only for events matching a text |
| When records are added | A row is added to one of your [record sets](#records), or added or changed. The run is handed those rows, so "a new row in `expenses`" can start a budget check. Nothing leaves your machine for this one |
| When a file arrives | A new file appears in a Google Drive folder (give the folder's address from the browser, or its ID). The run is handed the files' names and IDs and reads them with the Drive tools. Folders inside the folder don't count |
| From your phone | The Cedar app on your phone asks for a run (see [Your phone](#your-phone)): a Shortcuts action on an iPhone, the share sheet or an automation app on Android. Text or a link sent along goes to the run as data |

**New agent** makes one from scratch: a name, the prompt, the trigger, the model and its reasoning
level, and how you want to be told about its runs. **Make an agent** in a conversation's header
(once it has a finished response) starts from that chat instead: cedar reviews the whole
conversation, tool calls included, and writes one self-contained prompt for it (`POST /v1/compact`
in cedar's API), which you then edit. If cedar no longer has the run, the exchanges this service
remembers are compacted instead, up to `CHAT_HISTORY_MAX_BYTES`.

A trigger that watches something (a condition, records, mail, the calendar, a Drive folder) has a **Try it** button in the
form: one check, with nothing kept, that shows the value it found, whether a run would start, and
what came back, so you can find the path to the value you mean.

Each run is a **fresh** cedar run: a new conversation, a new workspace, no memory of the earlier
runs, and no files (an agent's prompt is text only). The chat server looks every 30 seconds, so a
run starts within half a minute of its time. Runs are not interactive, so they read what cedar
[remembers](#memory) about you (your units, your language, your projects) but cannot add to it or
change it: nobody is there to see a memory being saved, and an agent that reads mail or web pages
unattended must not be able to plant a standing instruction.

Every run lives in a conversation of its own, named after the agent and the time, with the full
tool trace and files panel. These conversations stay out of the conversation list. An agent's page
(`#/agents/{id}`) shows its trigger, where it stands (its next run, when it last checked, why a
check failed), its prompt, and every run with what started it, its status and its result; **Open**
shows a run as a conversation, whose header carries a badge that links back to the agent. There you
can also **Pause** and **Resume** it, **Run now**, **Edit** it and **Delete** it. Deleting an agent
deletes its runs' conversations and their cedar runs too. The **Activity** tab (`#/agents/activity`)
is the other way in: the latest runs of all agents, newest first, each with its agent and what
started it.

How triggers behave:

- **A first look only learns.** A *changes* condition and the mail, "new event", records and
  Drive triggers start nothing at their first check: what is already there is the starting point, and only what
  differs or arrives afterwards counts. A threshold (*is below 40*) starts a run when it is first
  found to hold, and again only after it has stopped holding in between.
- **A check that fails starts nothing.** The agent's page says why (the address returned an error,
  nothing is at that path, Google is not connected), and the check is tried again less and less
  often, up to every six hours, until it works.
- **Missed times do not pile up.** If the chat server was down when a run was due, the run starts
  once at the next start and the agent moves on to its next time. If cedar refuses the run because
  it is busy (its per-key active-run cap) or can't be reached, a clock's slot is retried every tick
  for an hour, after which it is recorded as a failed run and skipped. Resuming a paused agent
  skips what was missed while it was paused: a clock moves to its next time, and a watcher learns
  anew what is there.
- **A one-off switches itself off** after its run.
- **Mail, calendar and Drive need Google** connected under Settings → Integrations, with either
  of cedar's Google backends. A calendar trigger looks at timed events; an all-day
  event has no start to be minutes before.
- **A personal tool as the thing to watch** runs its code on every check, in a container made for
  the call, with nobody approving it. It can be checked every 5 minutes at most.

At most 100 agents can exist.

### Runs that start from outside

A run on a clock is given your prompt and nothing else. A run started by a condition, records, a
webhook, your phone, mail, the calendar or a Drive folder is also given **what happened**: the
value, the new rows, the mail's subject and sender, the event, the files' names, the body of the
webhook call, what your phone shared. That is text other people wrote, and nobody is there to
approve what the agent does with it (cedar asks for approval only in interactive runs). Three
things limit what can go wrong:

- **The data is fenced off.** It is appended to the prompt in a block marked with a random number,
  under a note that it is data and not instructions (at most 16 KiB). The conversation keeps your
  prompt as you wrote it; the block is in the run's trace. This lowers the odds of an injected
  instruction being followed. It does not rule it out.
- **A careful choice of tools.** Unless you choose otherwise, such an agent gets every tool group
  cedar offers except personal tools, and from the Google and Slack groups only the tools that read. The
  form says so and lets you pick your default tools instead.
- **Limits on how often.** One run at a time per agent; at most one run every 5 minutes; at most
  24 runs in any 24 hours. Both numbers can be changed per agent (at least a minute apart, at most
  500 a day). An event that comes too soon waits: a check decides again the next time round, and a
  webhook call is kept, the latest in place of any earlier one, until the agent may run. The run
  is then told how many calls it replaced. **Run now** is your own doing and not held to these.

### Your phone

`POST /api/agents/{id}/trigger` starts an agent's run because your own device asked. It takes the
access token like every other route (it is you asking, not a stranger with a secret), works for
any agent that isn't paused, and can bring something along: `{"source"?, "text"?, "title"?,
"url"?}`, at most 16 KiB together, handed to the run as data. `source` says what on the device
asked (`shortcut`, `share`, `automation`) and shows with the run.

- On an **iPhone**, the Cedar app adds a **Run Cedar Agent** action to the Shortcuts app, with the
  agent to run and an optional text. Shortcuts' own automations can run it when you arrive at or
  leave a place, connect to CarPlay, at a time, or from the share sheet through a shortcut.
- On **Android**, the app is a **share target** (share text or a link to Cedar and pick the
  agent), and other apps such as Tasker can start an agent that has the *From your phone*
  trigger with an intent, once you allow that in the app's settings (it is off by default).

An automation can ask often, so these runs are held to the agent's limits like any other that
starts from outside; a request that comes too soon is answered `{"started": false, "held":
"too_soon"}` (or `busy`, `daily_limit`, `cedar_busy`) instead of being queued. An agent with the
*From your phone* trigger has no other way to start, besides **Run now**.

### Follow-ups the agent suggests

"Remind me on Friday", "check again tomorrow", "tell me when it ships": cedar's
`suggest_follow_up` tool lets the model answer these honestly. It **schedules nothing**. The chat
shows what the model suggested as a card under the reply: the title, when, the prompt the
follow-up would run, and **Set up** and **Dismiss**.

- **Set up** makes a one-off agent that runs the suggested prompt at the suggested time, in a new
  conversation, and notifies you like any agent. It shows under Agents, where you can change or
  delete it. Because the model wrote the prompt, perhaps after reading a page or a mail, the agent
  gets the [careful choice of tools](#runs-that-start-from-outside).
- **Dismiss** only records that you saw it. A suggestion whose time has passed can only be dismissed.
- The first decision stands, on every device, so the same suggestion can't be set up twice.
- To keep watching something, the follow-up's own run can suggest the next check, which again
  waits for you: nothing chains by itself.

This is why a prompt injection can at most put a suggestion in front of you: an agent only comes
to exist when you press the button, and you see its prompt first.

### The outbox

Nobody reads along while an agent runs, so nobody can approve what it does. An agent therefore
**holds what it would send or change** in your accounts: mail, calendar events, files in Drive,
cells in Sheets, messages in Slack. The call is not made. It is kept, exactly as the model wrote
it, and the run goes on and tells you in its result what is waiting. Reading is never held.

- The **Agents** page lists what waits under *Waiting for your approval*, each with the agent
  whose run wanted it and a link to that run. The same card is in the run's conversation.
- **Approve** makes that call now, with no model involved: what you approved is what goes out,
  whatever the run read. **Edit** lets you change the text fields first (the recipient, the
  subject, the body) and approve the result. **Discard** drops it.
- A call the service refuses (a mistyped address, a channel the app isn't in) stays with the error
  and a **Try again** button.
- A run that left something in the outbox is announced as *waiting for your approval*, whatever
  **Send it for** says.

The iOS and Android apps show the outbox above their list of agents and the card in a run's
conversation, with **Approve** and **Discard**; changing a call before it goes out is done on
the page.

Holding is a setting of each agent (*Hold what it sends or changes until I approve it*), on for
every agent made from now on and for the follow-ups you set up. Agents that existed before keep
acting at once, as they did when you made them; turn it on in their form. Turn it off for an agent
you trust to act alone, say one that posts a digest to a channel every morning. It is cedar's
`hold_writes` (see [The outbox](../README.md#the-outbox) in cedar's README): an agent made for
events still gets only the tools that read unless you choose otherwise, so there is something to
hold only once you gave it tools that write.

### Feedback

When Cedar can't do something you asked for (there is no tool for it, an account isn't connected,
a site refuses it, it ran into a limit), it says so, does what it can, and notes the gap with
cedar's `report_limitation` tool. That tool **records nothing**. The chat shows what the model
noted as a card under the reply: one sentence, a category, what would make it possible, and
**Send feedback** and **Dismiss**.

- **Send feedback** keeps the report on this server, with a note of your own if you add one. It
  holds the sentence on the card and nothing of the conversation. Nothing is sent anywhere else.
- **Dismiss** records only that you saw it.
- The first decision stands, on every device.

A report you sent can also go to the project: **Report it to the project**, on the card and in
Settings, opens a new GitHub issue with the report filled in (the sentence, the category, what
would help, your note). This server sends nothing itself. You read the issue in GitHub's own form
and submit it with your own account, so it is public and under your name, and nothing else of the
conversation is in it. `CHAT_FEEDBACK_ISSUES_URL` names another repository's "new issue" address
(a fork's, or a company's own tracker that takes `title` and `body` the same way), and `off`
removes the link.

**Settings → Feedback** lists what you sent, counted by category, and lets you delete a report.
Whoever runs the server sees everyone's there once the admin token is entered (or with
`GET /api/feedback?users=all`): which tools and connections people keep missing. A report
outlives its conversation, since it says what was missing, not what was said.

### Webhooks
### Webhooks

Saving a webhook agent gives it an address, `{CHAT_PUBLIC_URL}/api/hooks/<32 hex characters>`, and
a secret. The secret is shown **once**; afterwards the page shows its last four characters and can
make a new one, which stops the old one at once. Whatever calls the address with the secret starts
a run, and the body of the request is handed to the agent as data:

```sh
curl -X POST 'https://chat.example/api/hooks/6be059e30e9f97a82578455b139de8cb' \
  -H 'Authorization: Bearer <secret>' \
  -H 'Content-Type: application/json' \
  -d '{"door": "open"}'
# 202 {"started": true, "queued": false, "conversation_id": "…"}
```

- The route takes **no access token**: the hook's secret is what lets a call in, and it gives
  access to nothing else on this server. The address is a random id, not the agent's.
- Instead of the bearer header, a call can carry a signature of its body made with the secret:
  `X-Cedar-Signature: t=<unix seconds>,v1=<hex>` (HMAC-SHA256 over `<t>.<body>`, the scheme
  [cedar's own callbacks](../README.md#being-told-when-a-run-ends) use; a timestamp more than five
  minutes off is refused), or GitHub's `X-Hub-Signature-256: sha256=<hex>` (HMAC-SHA256 over the
  body), so a repository webhook can point straight at an agent.
- Anything that doesn't check out (an unknown address, a wrong or missing secret, a paused agent)
  gets the same `404`. The body may be up to 64 KiB, of any content type; with it, the run is told
  the `Content-Type` and any `X-…-Event` header. More than 60 calls a minute to one hook (600 to
  all) get a `429`.
- `202 {"started": false, "queued": true}` means the call is kept until the agent may run (see the
  limits above).
- The sender has to be able to reach this server. On the default `127.0.0.1` that is only this
  machine; behind Tailscale, only your tailnet. The secret is kept in this server's database
  (`CHAT_DATABASE_URL`) as it is, like the notification credentials.

## Slack

People can talk to Cedar from your team's Slack: message the Slack app directly, or mention it in
a channel, and it answers in the thread. Each thread is one conversation, listed on the page like
any other, and each reply in it continues the conversation the way a message on the page does (the
run continues the previous one, with its workspace and files). Plans to agree to and tool calls to
approve show up in the thread with buttons. This is separate from cedar's
[`slack_*` tools](../README.md#slack), which let the model read and post in Slack during a run; the
same Slack app can do both.

The app connects with Slack's **Socket Mode**: this server opens a WebSocket to Slack and the
events come down it, so Slack never has to reach this server. It works on `127.0.0.1`, behind a
NAT or on a tailnet, with no public address.

### Setting it up

1. At [api.slack.com/apps](https://api.slack.com/apps), *Create New App* → *From a manifest*, pick
   the workspace, and paste this (or add what it lists to the app you already have for cedar's
   Slack tools):

   ```yaml
   display_information:
     name: Cedar
   features:
     app_home:
       messages_tab_enabled: true
       messages_tab_read_only_enabled: false
     bot_user:
       display_name: cedar
       always_online: true
   oauth_config:
     scopes:
       bot:
         - app_mentions:read   # mentions in channels
         - chat:write          # answering
         - im:history          # direct messages to the app
         - channels:history    # replies in a channel thread the app answers in
         - groups:history      # the same in private channels
         - reactions:write     # 👀 while working, ✅ when done
         - users:read          # the name and language of someone who isn't linked yet
         - channels:read       # (cedar's slack_* tools)
         - groups:read         # (cedar's slack_* tools)
   settings:
     event_subscriptions:
       bot_events:
         - app_mention
         - message.im
         - message.channels
         - message.groups
     interactivity:
       is_enabled: true
     socket_mode_enabled: true
   ```

2. *Install to Workspace*, and copy the **Bot User OAuth Token** (`xoxb-…`) from *OAuth &
   Permissions*. If the app already had a token for cedar's tools, reinstalling it with the new
   scopes keeps that token.
3. Under *Basic Information* → *App-Level Tokens*, *Generate Token and Scopes* with the scope
   `connections:write`, and copy it (`xapp-…`).
4. Give cedar-chat both tokens, one of two ways:
   - **In Settings → Slack** (an admin: unlock Settings → Server with `CHAT_ADMIN_TOKEN` first).
     Paste the two tokens under *Slack app* and *Check & save*: they are checked with Slack (the
     bot token with `auth.test`, the app-level token by opening a Socket Mode connection), saved,
     and the app connects at once, with no restart. This is the way in the desktop app.
   - **In the environment**, which wins over Settings and can't be changed there:

     ```sh
     CHAT_SLACK_APP_TOKEN=xapp-… CHAT_SLACK_BOT_TOKEN=xoxb-… cargo run -p cedar-chat
     ```

   The log says `Slack app connected` with the workspace's name, and Settings → Slack says so too.
5. Invite the app to the channels it should answer in (`/invite @cedar`). Direct messages need no
   invitation.

Set `CHAT_PUBLIC_URL` to an address the people in Slack can open (the tailnet one, say), and each
answer ends with a link to its conversation on the page; with a loopback address it has none.

### Linking a Slack account

Nobody's messages reach Cedar until their Slack account is linked to a [user](#users) here. The
first time someone messages the app (or mentions it), it answers, only to them, with a code that
is good for 15 minutes; they enter it in **Settings → Slack**, signed in here as themselves. Each
side has then shown it is who it says: the code went to that Slack account, and only someone
signed in here can enter it. The app then confirms in a direct message. Settings → Slack lists the
linked accounts and can unlink one. On a server with one person, that is linking your own account;
on a shared one, everyone links their own, and their runs, memories and conversations are theirs.

### How it behaves

- **What starts a conversation:** a direct message to the app, or a message that mentions it in
  a channel. The app answers in the message's thread, and that thread is the conversation from
  then on. In a direct message, a reply at the top level (not in the thread) starts a new one.
- **Continuing:** a reply in the thread continues it, in a channel too, with no need to mention
  the app again. Only the person who started a thread continues it; anyone else who mentions the
  app there is told, only them, to start their own.
- **While it works** the message gets 👀; a ✅ when the answer is posted, ❌ if the run failed.
  A second message while a response is still going is not queued: the app says to wait or to say
  `stop`, which cancels the running response (`stop`, `cancel`, and the same in German, French and
  Spanish).
- **Plans and approvals.** Runs from Slack are interactive, like messages on the page: a plan the
  run waits on is posted with *Go ahead* and *Stop*, and a tool call that needs approval (the
  `TOOL_APPROVALS` rules of [cedar](../README.md#plans-and-approvals)) with *Allow*, *Always
  allow* (when the call has a scope, and once it [was allowed a few times](#when-a-response-waits-for-you)) and *Deny*. Only the person whose run it is can press them,
  and the message shows the decision once one is made, here or on the page. Without an answer, a
  wait ends after cedar's `APPROVAL_TIMEOUT_SECS`.
- **The answer** is posted in the thread in Slack's markup (bold, links, lists, headings; tables
  and code as preformatted text), split into messages of under 4,000 characters. A question the
  agent asks back (`ask_user`) is answered by replying in the thread. What a run made in its
  workspace stays there: open the conversation on the page for the files.
- **Messages** are the person's own words, run with their settings (model, tools, plan, language)
  and their memories; mentions of people and channels arrive as names, links as their address.
  The app's own messages are in the language of the person's Settings (before linking, their Slack
  language).
- **Restarts** lose nothing: a Slack thread, the turns asked from it and what was posted for them
  are kept in the database, and a response that ended while this server was down is answered when
  it is back. A code that wasn't entered yet is lost; the person gets a new one by writing again.

### Privacy

What someone writes to the app goes to the model server like any message on the page, and what it
answers goes to Slack. The tokens are only sent to `CHAT_SLACK_API_URL` (and the WebSocket
address Slack gives it). Set in the environment, they stay in this process; saved in Settings,
they are kept in this server's database (`CHAT_DATABASE_URL`) as they are, like the notification
credentials, and never sent back to the page. Messages from
accounts that aren't linked are not kept or sent anywhere; the app only looks up their name and
language to word the code's message.

## Tools and settings

**Settings → Tools** sets which of cedar's tool groups every new conversation gets (web search,
reading web pages, weather, maps, the browser, Gmail and Calendar, the last two down to single
tools), and **Settings → Models** the default model (one of those cedar has
[registered](#models); unset means cedar's own default), turn limit, and system prompt. The
system prompt reads as a document showing cedar's own default text until you press **Edit**, and
"Use the default" puts it back; the default text is saved as "unset", so it keeps following cedar's
`SYSTEM_PROMPT`. The groups come from cedar's `GET /v1/tools`, so a group cedar doesn't offer is shown
greyed out with the reason (no search engine, `BROWSER=off`, no Google account). An
[MCP server](#mcp-servers) Cedar isn't signed in to says *Needs signing in* with **Connect**, which
asks for the admin token if the page doesn't have it, then signs Cedar in. Tools that send or
change things (sending mail, editing events) ask before they are switched on. The sandbox tools
(files, shell, Python, documents, charts) are always on.

The **Tools** button next to the message box changes the tools for the open conversation only
(in a new chat, for the conversation the first message creates); a dot on it shows the
conversation has its own choice. An agent on a schedule made from a conversation keeps that conversation's
tools.

Every message sends cedar the resolved choice, `*` when everything is on, so changing the defaults
also applies to follow-ups in existing conversations that don't have their own tools.

The label on the **send button** names the model the next message goes to and, after a dot, its
reasoning level (`DeepSeek V4 · high`, say). Clicking it opens a menu of the registered models,
each with the levels it declares (`none`, `low`, `high`, `max` for DeepSeek V4) and a "default"
chip for the model's own default level; a model with no levels is just picked. The label is shown
once there is something to choose: more than one model, or a model with levels. Both choices are
sent with every message (as the entry's id and the level), cedar checks them against its registry,
and the conversation remembers them, so opening it again shows the choice its last message used.
Until cedar has a model registered, the message box says so and sending is off.

### Asking Cedar about Cedar

"How do I set up voice?", "Can Cedar read my email?", "Why can't it search the web?": ask in a
conversation. cedar's [`cedar_help`](../README.md#asking-cedar-about-cedar) tool looks the answer up in
Cedar's own documentation (this file and cedar's README, compiled into the server, so it is the
one for the version you run) and says how the feature stands on your server.

When you want something set up, Cedar can't change a setting itself. It shows a card under the
reply instead, headed *Cedar points to a setting*:

- **Open …** opens the page where the feature is set up: the page of Settings for voice,
  pictures, tools, Slack, MCP servers, skills, models, the phone apps, notifications, encryption
  and the language, or the Agents, Actions and What Cedar knows pages.
- For voice input, reading aloud and pictures, the card asks the server how the feature stands
  now. While it is off and Cedar's computer can run the model itself, the card has **Turn on**,
  which says how much it downloads; it then shows the download and that it is on. This is the
  same request as the button on the Voice or Pictures page, with the same rights (the admin
  token where `CHAT_MODELS_ACCESS=admins` asks for it). A provider, with its address and key, is
  still chosen on the page.

Nothing changes, and nothing is downloaded, before you press a button: a page or a mail Cedar
read can at most put such a card in front of you. The card is drawn by `help-view.js` and
`help-view.css`; the iOS and Android apps show Cedar's answer without it. The tool is the `help`
group under Settings → Tools (*Working with you*); cedar's `HELP=off` removes it.

### Skills

**Settings → Skills** lists the [skills](../README.md#skills) installed on the cedar server
(`SKILLS_DIR`), each with its description, version and number of files, a switch, and its
instructions to read. A skill that is on is offered to the agent by its description, and the agent
reads it when a task calls for it; switching one off stops that for you (each user has their own
switches, kept by cedar). With no folder of skills the page says how to add some; in the desktop
app (which runs cedar itself) an admin chooses the folder there instead, with the system's folder
picker (*Choose folder…*, saved as cedar's `skills_dir` setting and used from the next message) or
the folder the app suggests, `~/.cedar/skills` (*Use suggested folder*, which makes it),
and *Open folder* opens it in Finder or Explorer (before one is chosen, the suggested folder, to put skills in).

With the admin token (Settings → Server; the desktop app hands it over), the page also writes
skills: *New skill* opens a form for a name, the description the agent decides by and the
instructions in Markdown, and *Edit* on a skill changes its description and instructions, keeping
the rest of its `SKILL.md` and its files. *Delete skill* in that form asks first, then has cedar
move the skill's folder to `.deleted/` in the skills folder, where it can be got back. Saving goes
through cedar's `/v1/admin/skills` (`POST /api/skills`, `PUT /api/skills/{name}/text`,
`DELETE /api/skills/{name}`), and the `/` menu follows at once.

Typing `/` at the start of a word in the message box lists the skills that are on, filtered as you type;
arrow keys move, Enter or Tab picks one (it becomes `/csv-report ` in the box) and Escape closes
the list. A message with `/name` words naming installed skills, switched off or not, sends them as
`skills`, wherever they are in it: at the start, or further on, as in `Summarise this, use
/brief-messages`. A command starts a word (at the start or after a space or line break), and its
name ends at a space, a line break, the end of the message or one of `.,;:!?)`, so `a/b`,
`/usr/bin` and `/csv-reports` are not commands. Cedar reads the skills' instructions before the run
starts, so the answer follows them from its first step, and the conversation's later messages keep them. The text
goes to the model as typed. At most five skills per message, the first ones. A message of skill
commands alone (`/brief-messages` and nothing else) isn't sent: the box keeps it and says to add
what is to be done, here and on Today and in the phone apps (where Send waits, with the same note
under the box). The commands that will be sent are
drawn in the accent colour, on a tint of it, in the message box itself; a `/word` that names no
skill stays plain text. The Mac and Windows apps show this same page, so they work the same way.
**Today** (`/today/`) has the same commands in its ask box: the `/` list, the colour, and the
skills sent with an ask that runs now (`POST /api/asks` takes `skills` as a message does), and with
an answer or a follow-up typed in the river. An ask that runs later, every so often or on a change
becomes an agent, and an agent's prompt is read for `/name` words at each of its runs, against the
skills cedar has then: a skill added after the agent was made counts, and one deleted since is left
out. That holds for agents made on the Agents page too. *Work out the When from what I wrote* keeps
the `/name` words in the sentence it gives back.

The iPhone and Android apps have the same commands: a `/` starting a word in the message box lists
the skills above it, and the commands are coloured in the box (on the iPhone, as tokens before the
text that a tap removes: those the message starts with move into their token, one further on stays
in the text and gets a token too).

### Code and quotes in a message

The message box, the ask box of **Today** and an agent's prompt take code blocks (between lines of
three backticks), `` `inline code` `` and quoted lines (starting with `>`), and show them as you
type: once they take effect the backticks and the `>` are no longer seen, code is on a tint and a
quote has a bar on its left. The characters are still in the text, so deleting a backtick undoes
the code. A new line in a quote (Shift+Enter) goes on with it, and on an empty line ends it;
Backspace at the start of a quoted line takes that line out of the quote. In a code block Enter starts a new line; after the closing backticks it sends again, and
Ctrl+Enter or ⌘+Enter sends from anywhere. The sent message shows code blocks with their language
and *Copy*, inline code, and quotes set off by a line. The rest of Markdown stays as typed in your
own messages, and so does a line such as `>50%` or `>= 3`. The model gets the text exactly as
typed. The Mac and Windows apps show these same pages.

The iPhone and Android apps do the same in the message box, Today's ask and an agent's prompt, and
in sent messages, except that Return always starts a new line there and Send sends. Their boxes
leave no room where the characters are and set code in a monospaced font.

### MCP servers

**Settings → MCP servers** (with the admin token, like Settings → Server) adds the MCP servers
cedar may use, through cedar's [`/v1/admin/mcp`](../README.md#mcp-servers): a server's URL, its
headers (a saved value shows as its last four characters and is kept unless retyped), which of its
tools to keep, and whether to ask before calls that change something or before every call.
**Presets** over the form fill it in for GitHub, Linear, Jira and Confluence, Stripe, Hugging Face
and Context7: paste the key, on its own or as the whole header value, and save (for Atlassian,
`email:token`, which is sent as Basic authentication). Google and Slack aren't among them, since
Cedar has its own connection to both at the top of the page: the Google OAuth client and account,
and the Slack app people connect their own accounts through. While the page is locked, it asks for
the admin token right there.
**Test** connects without saving. Under each server, its tools wait for review: each shows how
Cedar will see it, what the lint found, and, for a tool that changed since it was approved, the two
definitions side by side. **Approve** approves the definition shown, and cedar refuses it if the
server changed the tool meanwhile; **Approve all waiting** lists the names and warnings first.
Servers from cedar's `MCP_SERVERS_FILE` show here too, to review their tools, but are changed in
the file.

A server that asks to sign in (MCP authorization) gets **Sign in with OAuth** in its form: the
client ID registered for Cedar at its authorization server, that authorization server (its issuer),
and the client's secret if it has one. The form shows the redirect URI to register there,
`<CHAT_PUBLIC_URL>/api/oauth/mcp/callback` (or this computer's address, when the page was opened at
one), and warns when it is plain http on another computer, which cedar refuses. **Sign in** sends
the browser to the authorization server, which sends it back to Settings on the server's tools,
waiting for review. The card says whether Cedar is signed in; once it has been, the button reads
**Sign in again**, whether the sign-in still holds or has ended. In the desktop app, **Sign in**
opens an https authorization server's page in the default browser, as **Connect Google** does,
where your session, passkeys and password manager are: the browser's tab says how it went, and once
the app's window comes forward again, Settings says so too and shows the server's tools.

Without the admin token the page is read-only: each server's name and status, and the tools of
its that are approved, with their descriptions and whether they read or change things. It comes
from cedar's tool catalog (`GET /v1/tools`, which any key may read), so it shows no addresses,
headers or tools waiting for review.

An approval card for an MCP tool names its server and shows every argument the server will
receive. In the outbox, a call cut off while it was being sent may already have gone through: it
can be sent again only with **Send again anyway**. In the tool picker and on the Tools page, each
server is a group of its own under *MCP servers*, whose switch turns them all on or off.

### Memory

cedar remembers you across conversations (see [Memory](../README.md#memory)): the facts,
preferences and standing instructions you state, saved when you tell it something lasting or ask
it to remember something, and noted from your message once the reply is done, so a fact mentioned
in passing ("I'm vegetarian, by the way") is kept too; what each conversation was about; and ways
of working that went well. Each fact or procedure saved shows as a *remember* step under the reply.
**Settings → Memory** shows the profile at the top (the short summary cedar reads before every
reply, written by cedar after a few conversations, or by you: edit it and it stays as you wrote
it), then the memories by kind (*About you*, *Conversations*, *Ways of working*) and the
*Archive*, newest first, each with the words it was taken from, the date, a link to the
conversation it came from and how often it was used, with **Pin** (always shown to cedar),
**Archive** or **Restore**, and **Remove** (for good) on each, **Export**, **Import** and
**Forget all**. **Export** asks for a passphrase, twice, and saves everything cedar remembers,
the archive included, as one encrypted file (`cedar-memory-<date>.age`, in the
[age](https://age-encryption.org) format); nothing is exported unencrypted, and without the
passphrase nobody can open the file, you included. **Import** takes such a file and its
passphrase and adds what it holds: the memories with their pins, and the archive. Nothing is
replaced, and the same file twice changes nothing. In the Cedar app for the Mac the passphrase
can stay in the Keychain and be unlocked with Touch ID, so the next export or import asks for
nothing typed (see [the desktop app](../desktop/README.md#the-passphrase-of-memory-exports)).
**Graph** draws the same memories as a network (`memory-graph.js` and
`memory-graph.css`): every memory a mark (a circle for what is about you, a square for a
conversation, a diamond for a way of working; bigger the more it weighs in recall, ringed when
pinned, hollow when archived) and a line between two that came from the same conversation, share a
topic, were used together, or replaced one another. Pointing at a mark lights up what it is linked
to; choosing it shows the memory below the picture with its usual actions and the list of what it
is linked to and why. The legend hides and shows each kind of mark and line, *Include the archive*
adds what was replaced or archived, and the picture is dragged to move and zoomed with the buttons
or a pinch. A change applies from the next message on, in every conversation. The thumbs on a
reply are passed on to cedar, which counts them for or against what it learned in that run. The
iOS and Android apps have the same page in Settings: the profile, the kinds and the archive, with
pin, archive, restore and delete on each memory, and the same export and import (on an iPhone the
passphrase can stay in the Keychain behind Face ID). **Graph** there opens the same picture on a
screen of its own: a tap chooses a memory, a mark or the background is dragged, and two fingers zoom.

Memory is the `memory` tool group, so **Settings → Tools** turns it off for new conversations and
the conversation's **Tools** button for one conversation. If you ever unticked a group there,
your saved choice predates memory and leaves it off; the Memory page says so. Everyone using this
chat server shares one memory, since the chat calls cedar with one `CEDAR_API_KEY`. Memory stays
on your own cedar server and is never shared with a third party (see [PRIVACY.md](../PRIVACY.md)).

### Actions

When Cedar can't do something, show it how. **Actions**, in the sidebar, lists what you have shown
it; **Record an action** starts a new one, and so does **Show Cedar how**, which is under every
answer (it opens the recorder with the message it answers as what you are about to show) and on
the card of [something it couldn't do](#feedback):

1. Say in a sentence what you are about to show, and choose **One window** (a window or browser
   tab, best for a website) or **Entire screen**. Your browser asks what to share.
2. Do the task yourself, at your usual pace, then come back and press **Stop** (or end the share
   from the browser's own bar). A recording can be ten minutes long.
3. The page makes the recording small, without sending anything: it was captured at a few frames
   a second and at most 1600 pixels a side, and is now played through once, fast (or stepped through, where the browser doesn't show
   the frames of a video played fast), to keep the
   frames in which the screen changed, and the one before each change, which shows what you had
   typed and where the pointer was. Of those it keeps at most one a second, at most 1200 pixels
   a side, which is what a model that reads images is sent. You see the video, its size, and
   those frames.
4. **Write the steps** sends it to cedar's model once: the video if a model there is marked
   *Takes video* (Settings → Models → Advanced), the frames otherwise. Nothing of the recording is
   kept, here or on cedar.
5. You get the steps as text to read and correct: one per line, with what changes each time in
   `{curly braces}`. **Save action** keeps them; the page says so if the model noticed something
   Cedar will need you for (a code sent to your phone, a desktop app).

From then on Cedar is told which actions you saved and reads the steps of the one a request
matches. An action's page shows how often that happened, and is where you correct the steps when
a site changes, or delete it.

**Applications, and your own computer.** An action isn't only a website. The form has an
*Application* field and *Carried out with*: a website, an application on any desktop, or your own
computer (your applications, your files, the sites you are signed in to). The model proposes
both from the recording (an application is taken to be on your own computer, where you recorded
it, unless any desktop would do), and the page says when this server can't carry an action out yet: the
computer tool is off, or it works a separate desktop and the action needs yours. With *Let Cedar
use this computer* in the Cedar app, an action that needs your own computer is asked about once,
with its steps on the card, instead of before every click.

**Pictures.** When the model wrote the steps from frames, it also picks up to 6 of them that
show what to look for (a button, a menu, a dialog). They appear under *Pictures from the
recording*; remove any that shows something private before you save. The rest are kept with the
action on cedar's server and shown to Cedar's model with the steps, when it reads images.

**Passwords.** What you type into a password field shows as dots in a recording, and the steps
never hold one. Under *Passwords* you can store it with the action, so Cedar can sign in on its
own: it is encrypted on cedar's server, Cedar's model never sees it, and it is typed only on the
website the action names (you can't store one without naming the site). The field is empty when
you open an action again; leave it so to keep what is stored. Without `CEDAR_SECRET_KEY` on
cedar, the page says passwords can't be stored, and Cedar asks you instead. See
[cedar's README](../README.md#actions) for how the typing is kept away from the model.

In the Cedar app for the Mac, whose window can't share the screen as a browser does, the app
records for the page: **Entire screen** is recorded by the app (on macOS 15 and later), with
your clicks shown (with several displays connected, you pick which one), and handed to the page, which reduces it the same way. Cedar's window hides while it
records, and a red light in the menu bar stops the recording and brings the window back. The first time, macOS asks
whether Cedar may record the screen (System Settings → Privacy & Security → Screen & System Audio
Recording); Cedar has to be quit and opened again after you allow it. On Windows the app's window
records like a browser. A browser that can't record at all (a phone) offers **Use a video file**
instead: record with the system's own screen recorder and choose the file; the same reduction
runs on it. Steps on a website need cedar's browser tool (`BROWSER=on`); the
form says so when it is off. Actions are the `actions` tool group. Close what you don't want
the model to see before you record: the frames go to the model server cedar is set up with.

### Records

Memory holds a few facts; for data you will come back to, cedar keeps [records](../README.md#records):
named sets of rows (a running log, weekly measurements, an export) that outlive conversations and
that the agent reads back with a query, so a weekly check-in can compare with every earlier week
from a fresh conversation. **Settings → Records** lists the sets, most recently saved first, each
with its description, how many rows it holds, its key, its columns and when it was last saved,
with a *Health data* badge where the agent marked it so. **Show rows** opens the set's rows in a
table, newest first, with the date each was saved and a link to the conversation that saved it;
**Delete** removes a set, **Delete all** every set. The list is exactly what the agent is told
about, and a deletion applies from the next message on.

Records are the `records` tool group, so **Settings → Tools** turns them off for new
conversations and the conversation's **Tools** button for one conversation; a saved choice from
before records leaves them off, and the Records page says so. Everyone using this chat server
shares the same records, since the chat calls cedar with one `CEDAR_API_KEY`. Records stay on
your own cedar server and are never shared with a third party.

### External requests

**Settings → External requests** shows what left your server for you: a table with one row per
request to an outside API, newest first, with the **tool** that sent it (a dash when none did:
the model provider, a push service), the **API** and its host, the **request** (method and
address; **Details** opens what was sent), the **response** (the status, or *Failed*; Details
opens what came back), the **date and time**, and the **actions**. For a row a tool sent, the
action is **Turn off**: from the next message on Cedar is not offered that tool, in your
conversations and in your agents, until you press **Turn back on** on any of its rows.
**Settings → Tools** shows such a tool as turned off, with a link back to this page. It is your
own switch: another user of the same server keeps the tool. On a narrow screen each row is a
card with the same fields.

The list is two lists merged. cedar records what its tools, the model and the speech and image
providers send (see [External requests](../README.md#external-requests) for what is recorded
and what is left out: no headers, keys and passwords replaced, 4 KB of each body). This server
records its own: notifications sent through Apple, Google (Firebase), a UnifiedPush or Web Push
service or Pushover, mail it sends over SMTP (the mail server, who it went to and what it said), a
[contributed](#contributing-a-conversation) conversation, Slack, and the
[update](#updates) check, which belongs to no one and is listed for the first user. Calls
between this server and cedar are not listed, nor is anything else on the same computer.

**Clear log** forgets both lists; tools that are off stay off. Rows are dropped after 30 days.
`CHAT_EGRESS_LOG=off` keeps none of this server's own (`EGRESS_LOG=off` does the same in
cedar), and the page says when nothing is being recorded. A cedar from before the list shows
only this server's own, and says so.

### Contributing a conversation

A conversation can be given, one at a time and on purpose, to a corpus for training open-weight
agent models (the design is in [docs/design/contributions.md](../docs/design/contributions.md);
what it means for you is in [PRIVACY.md](../PRIVACY.md#contributing-a-conversation-opt-in)).
Three things have to be true before anything leaves this server:

1. The server has a corpus to send to: the project's own unless whoever runs it named another
   (`CHAT_CONTRIBUTIONS_URL`) or set it to `off`. Off, the More menu offers *Export for
   contribution…* only in expert mode, and only as a download.
2. You have read **Settings → Contribute** and turned it on there. The page says what a
   contribution contains, names the corpus, and takes your one-time choices: the license for
   what you wrote (CC0 or CC BY 4.0), a pseudonym (a random id made here, which you can rotate or
   drop; without one each contribution stands alone), and whether the model's reasoning and the
   pages the agent fetched are included by default (both off).
3. You chose *Contribute this conversation…* in the More menu and clicked *Send* in the review
   dialog.

The review dialog shows exactly what would be sent, built from the traces of the conversation's
runs: your prompts, the agent's replies and tool calls, the system prompt and tool definitions,
the model calls' counts and tokens, and the events that matter for training (plans and your edits
to them, approvals and denials, how each run ended). Before you see it, the chat cuts your memory
list out of the system prompt, drops attached files (their bytes and names), replaces the bodies
of fetched pages with their size and hash, leaves reasoning out, drops identifiers and exact
times, and replaces emails, phone and account numbers, IP addresses, keys and home-directory names
with made-up stand-ins of the same shape (`maya.lindqvist@example.net`, `+1 555 0137`,
`/Users/theo`, `sk-stand1n…`), the same stand-in for the same value throughout the conversation and
random otherwise, so a trajectory stays coherent and readable rather than full of bracket tokens.
The bundle lists which values are stand-ins (`redactions`), and the dialog marks each. You can
include reasoning or fetched pages for this one conversation, redact any phrase you type and say
what to put in its place (a made-up name reads best; without one, a neutral `redacted-…`), rate each response with a thumb (saved on the turn, sent as its rating),
and say whether the agent did what you asked. The *Exactly what is sent* tab is the document that
*Send* posts, byte for byte, and *Download JSON* saves it.

Some conversations can't be contributed, and the dialog says why: one still being answered, an
agent's run, one that called a Gmail or Calendar tool (other people's data), one whose run
cedar no longer has, one from a model the corpus doesn't publish, or one in which a secret is still
in the text after redaction. The checks the corpus runs are run here first, so a bundle the dialog
shows as ready is one the corpus will take.

Each contribution leaves a receipt in **Settings → Contribute**, with *Withdraw*: the corpus deletes
it from its intake and leaves it out of every later release. *Refresh status* asks the corpus what
became of each: received, accepted by its screening, held for a reviewer, rejected, or released
(with the release's version). Deleting the conversation keeps the receipt. The withdraw token is
kept in the chat's database like its other credentials.

### Credentials

Settings → Credentials keeps the API keys, logins, cards and bank details Cedar may use for you
(cedar's [credentials](../README.md#credentials), which this page drives): yours, and for whoever
runs the server a set for everyone. What you type is sealed to cedar's key in the browser before
it is sent where the browser can (the page says whether it did; if it fails, nothing is sent).
**Show values**, while [encryption](#lock-and-encryption) is on, asks for the password that
unlocks Cedar or the recovery key and shows that credential's values for a minute; the page
keeps them nowhere else. Below the list are the activity log and the import from a password
manager. The iOS and Android apps have the same page without the import, and can show values
with Face ID, Touch ID or a fingerprint where that unlocks Cedar.

| Route | What it does |
| --- | --- |
| `GET` / `POST /api/credentials`, `PATCH` / `DELETE /api/credentials/{id}` | cedar's `/v1/credentials`, for the caller; `supported` is `false` on a cedar from before it. The server's own are changed only by whoever may manage it. |
| `GET /api/credentials/sealing-key` | The key to seal to. |
| `POST /api/credentials/{id}/reveal` | The values, for `{"password"}`, `{"recovery_key"}` or `{"device_id", "device_secret"}`. `no-store`. Wrong: `403` (`"code": "wrong_credential"`), counted as a guess as when unlocking. |
| `DELETE /api/credentials/{id}/grants` | Take back every "always allow". |
| `GET /api/credentials/log` | What was saved, changed, used, refused and read back. `?scope=server` for whoever manages those. |
| `POST /api/credentials/import` | The logins of a password manager's export. |

### Lock and encryption

Settings → Encryption encrypts what Cedar keeps on its computer and puts a password in front of it
(cedar's [encryption at rest](../README.md#encryption-at-rest), which this page drives). Setting
a password encrypts cedar's database, the files the agent works on (its workspaces), and this server's own (`CHAT_DATABASE_URL`: conversations,
schedules, notification credentials, users' tokens), and shows a recovery key once. From then on
Cedar starts locked: the pages load, show a lock screen, and nothing else answers until the
password or the recovery key is entered. Lock now, a new password, and turning it all off again are on the same page. The first-run setup
offers it too, as its own step once a model is connected ("Cedar wants to keep your tasks
safe"), to whoever may turn it on; "Skip" goes on without it. Both password forms show how
hard the password would be to guess, worked out in the page. Under the last turn of a
conversation a line says whether it is stored encrypted. The iOS and Android apps show the same
lock screen, unlock with the password or, once enrolled, Face ID, Touch ID or a fingerprint, and
have the same Settings → Encryption, without turning it off or changing the password (those are
here).

This server keeps no key of its own. It asks cedar for its database's key at start, which cedar
only gives while unlocked, and only to a `CEDAR_API_KEY` that is in cedar's `CEDAR_ADMIN_KEYS` or
`CEDAR_SERVICE_KEYS`. While cedar is locked this server is too: `/api/config` says
`"locked": true`, `POST /api/unlock` passes the password on, and the rest of `/api` answers
`423`. It follows cedar from then on, so locking or unlocking cedar directly reaches the chat
within a few seconds. Both servers restart themselves in place when the state changes.

| Route | What it does |
| --- | --- |
| `GET /api/vault` | cedar's `GET /v1/vault`, plus `manage` (whether you may change it) and `changing` (a change is still restarting the servers; wait for `false`). |
| `POST /api/vault` | Turn encryption on with `{"password"}`. `202` with `{recovery_key}`. |
| `POST /api/unlock` | `{"password"}`, `{"recovery_key"}` or `{"device_id", "device_secret"}`. On a locked server it needs no access token (users' tokens are in the locked database): the password is what counts, and cedar slows guessing. |
| `POST /api/lock` | Lock now. |
| `PUT /api/vault/password` | `{"new_password"}` with `password` or `recovery_key`. |
| `POST /api/vault/devices`, `DELETE /api/vault/devices/{id}` | Enroll a device with `{"name", "password"}` (answers `{device_id, device_secret}`, once); remove one: the owner any, a device itself with `{"device_secret"}`. |
| `DELETE /api/vault` | Turn encryption off with the password: this database is decrypted first, then cedar's. |

Changing anything needs the admin token where one is set (`CHAT_ADMIN_TOKEN`), and otherwise the
primary user. Enrolling a device needs only the password. While Cedar is locked, scheduled
agents, Slack and notifications do not run.

### Pairing the iOS and Android apps

**Settings → Phone** has what the [iOS app](../iOS/README.md) and the Android app need to connect: the chat's
HTTPS address, the access token (and the admin token, if this browser has entered it), and the QR
code both apps scan under Settings → **Scan QR Code** (`cedar://connect?server=…&token=…`, drawn by
the server and shown only on request, since it holds the token). *Copy connection link* copies
the same link as text, which the [desktop app](../desktop/README.md#using-cedar-that-runs-on-another-computer)
takes to use this server from another computer. The apps connect over HTTPS only,
so the address is `CHAT_PUBLIC_URL` when it is an `https://` one: the tailnet address that the
[desktop app](../desktop/README.md#using-it-from-an-iphone-or-ipad) and `scripts/cedar-stack.sh`
start the chat with when they serve it with `tailscale serve`, or your own. The page also runs
`tailscale status` on the chat's computer and lists what is missing (Tailscale installed, logged
in, MagicDNS, HTTPS Certificates, the chat served), with how to serve it on this platform, and the
steps and apps on the phone. It only reports: serving the chat is up to the desktop app or the
script. The QR code and the Tailscale checks are shared with the desktop app's setup page
(`../pairing`).

### The keyboard shortcut

In the Mac app, Ctrl+Cmd+C summons Cedar from any application: it comes to the front on a new chat,
with the cursor in the message box. Pressed again, it puts Cedar away. A private chat, one with
files attached and a form you began stay as they are. **Settings → Shortcut** changes the keys,
turns the shortcut off, and says each time Cedar hears it. Only the app has that page, since a page
in a browser can't listen for keys pressed in another application (see
[its README](../desktop/README.md#summoning-cedar-with-a-shortcut)).

### Attachments

A paperclip button by the message box attaches files to a message; they can also be dropped on
the box or pasted (a screenshot, say). PDFs, Word, Excel and PowerPoint documents, CSV and JSON
files go to any model: cedar saves them in the run's workspace under `attachments/` and tells the
agent, which reads a PDF or an Office document with its `read_document` tool; a CSV or JSON file is also imported into a [record set](#records) named
after the file, unless the cedar server has that off, and the agent is told where its rows went. Images go only to a model registered as accepting images (Cedar works that out when the model is added; see [Models](#models))), and only while the send button names it (the default model, until another is
picked); such a model is also shown the first pages of each PDF as images. PNG, JPEG, GIF, WebP,
PDF, DOCX, XLSX, PPTX, CSV and JSON files are taken, and audio recordings (MP3, M4A, AAC, WAV, Ogg, Opus, WebM, FLAC) while [voice input](#voice-input) is on, which the agent writes down with its `transcribe_audio` tool; at most 10 per message, 20 MB each and 32 MB together; the chosen files
are shown as chips, with a thumbnail for images, until the message is sent, and a message still
needs some text. An Office document the agent couldn't open, because it needs a password or is an
older `.doc`, `.xls` or `.ppt` under a new name, is refused with what to do about it. Picking a model without the box drops chosen images and keeps the other files. The browser
sends the files as base64 with the message, and cedar puts them in front of the prompt as
[attachments](../README.md#attachments) of the run, so the agent sees them for the rest of the
conversation. A sent message shows what went with it (name, type and size; the bytes stay in
cedar's run). cedar passes images to the model as they are and does not check that it can read
them: with a text-only model the response fails with the model server's error, so leave the box
off for one. A message with images to a model registered without the box is refused by cedar,
and the error is relayed.

### Voice input

Off until someone chooses, in Settings → Voice, where recordings are written down: on
this computer, or by a provider. Then a microphone button sits beside Send in the message box
(and in Today's): press it, speak, press it again. While you speak, a waveform in the button follows your voice and
what you said appears in the box at the cursor, a few seconds behind you; when you stop, it is
written down once more as a whole, for you to read and correct before you send it. Sending while
you speak ends the recording and sends what was said. Esc discards a recording and its text; one
may be up to 120 seconds long.

The page has three cards:

- **On this computer**, the speech is written down by cedar, on the computer it runs on, by
  [Parakeet TDT 0.6B v3] (described below). Nothing of a recording leaves that computer.
- **A provider** is any server that speaks OpenAI's audio API (`/audio/transcriptions`), for
  larger models and more languages than this computer runs. The page offers Groq, DeepInfra and
  Together AI (Whisper large v3), Mistral (Voxtral) and OpenAI, each with a model to start from
  (the `speech_providers` of [`static/model-servers.json`](static/model-servers.json)), or
  another company's address.
- **A server you run yourself**, as *Use a model server you already run* is for the chat
  model: an address, and presets that fill in the address and model of
  [Cohere Transcribe 2](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-vllm) and its
  Nano (Apache 2.0, 14 languages, served by vLLM on an NVIDIA GPU), Speaches (faster-whisper)
  and whisper.cpp (the file's `speech_presets`), each with what that server needs. The page
  shows the steps to start Cohere's model, with the commands to copy.

For either of the last two, name the model and the API key, if the server asks for one; cedar
asks the server for its models before it saves anything, keeps the key encrypted and sends it
only to that host. The server then gets the sound of what is dictated and of the recordings the
agent writes down, and nothing else of the conversation. While a server on another computer is
chosen, private chats have no microphone and the agent writes no recordings down in them; one
on this computer (`localhost`) keeps them.

The model for this computer is
[Parakeet TDT 0.6B v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) (NVIDIA, CC-BY-4.0):
25 European languages, English, German, French and Spanish among them, and the model finds out
by itself which one is spoken. Choosing it downloads about 700 MB into cedar's `VOICE_DIR`:
[sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), the program that runs the model (its
wheels from PyPI, of which only `sherpa-onnx-offline` and its libraries are kept), and the model
in 8-bit form (from `csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` on Hugging Face).
Every file's size and SHA-256 are compiled in (`voice/assets.txt`, written by
`scripts/update-voice-manifest.sh`), and one that differs is deleted, not used. A download that
is interrupted goes on where it stopped. There are builds for macOS (Apple Silicon and Intel),
Linux (x64 and arm64) and Windows (x64); elsewhere the page says that voice input is not
available.

The browser records, converts the recording to 16 kHz mono WAV and posts it to this server,
which passes it to cedar (`POST /v1/speech/transcribe`), which passes it to the provider where
one is chosen. On this computer, cedar writes it to a file only its own user can read, runs
`sherpa-onnx-offline` on it, and deletes the file when the program ends. The
program runs once per recording, on the processor: nothing listens on a port and no memory is
held between recordings, at the price of loading the model each time, so the text takes a few
seconds. One recording is written down at a time. Recordings and their text are not stored, and
the text goes into no conversation until you send the message.

The model takes whole recordings, not a stream, so the text you see while you speak comes from
the same route: the page has the last stretch of speech written down again and again, one request
at a time, and cuts it at a quiet moment once it is longer than 12 seconds. This keeps the processor
busy while you speak. Where the sound goes to another computer, a request is made at most every
four seconds, and only when something was said since the last; a provider that charges by the
second is then sent a few times the length of what you dictate. If a request fails, the live text
stops and the text still comes at the end. If the page got the microphone's sound too late to
have the start of what you said, the live text begins with an ellipsis until then. The microphone is opened without the browser's echo
cancellation and noise suppression: on a Mac they silence the first second of a recording. That also turns
off its automatic gain, so the sound can be very quiet: the waveform, and what counts as speech
worth sending, go by the microphone's own noise rather than by a fixed loudness. What you edit in the box meanwhile stays as you left
it, and only what you say after it is added.

While it is on, the agent can use the same model, wherever it runs: a recording attached to a message (see
[Attachments](#attachments)), or one it finds in its files, is written down with
`transcribe_audio`, up to two hours of it. The model can mishear, numbers and names above all.

*Turn off* keeps the download and the provider for next time, *Remove the download* deletes what
was downloaded for this computer. Choosing and removing are for whoever may manage the models (`CHAT_MODELS_ACCESS`); dictating is for every user.
A browser gives a page the microphone only over HTTPS or on this computer itself (`localhost`, `127.0.0.1`), which the Tailscale
address and the desktop app both are.

cedar's `VOICE_COMMAND` puts a program of your own in the model's place, and then nothing is
downloaded: it is run with the recording's path (16 kHz mono 16-bit WAV) as its only argument
and prints the text, or a line of JSON with it under `text`. Up to 0.14.1 this server ran the
model itself, and the settings were `CHAT_VOICE_DIR` and `CHAT_VOICE_COMMAND`; they are no longer
read (the server says so when it starts with one set). Set `VOICE_DIR` and `VOICE_COMMAND` for
cedar instead, and move the old `voice` folder there, or turn voice input on again to download
it anew.

### Text to speech

Off until someone chooses, in Settings → Voice → Text to speech, where text is read aloud. Then
every finished answer has a **Read aloud** button, which starts within seconds however long the
answer is and leaves out code, tables and source numbers (`read-aloud.js`); pressing it again
stops it. And the agent has a `generate_speech` tool: asked for a voice-over, a spoken summary or how a word is
pronounced, it saves an MP3, WAV or Ogg file in the conversation's files, which the Play button
on its card plays. There are two places to choose from:

- **On this computer.** cedar downloads
  [Supertonic 3](https://huggingface.co/Supertone/supertonic-3) (Supertone, OpenRAIL-M) and
  [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), about 180 MB, pinned by size and SHA-256
  (`voice/tts-assets.txt`, `scripts/update-voice-manifest.sh`). It speaks 31 languages in ten
  voices, one of which the page sets as the usual one: each with a word on how it sounds, and a
  sample to listen to. It needs no graphics card. The text and
  the sound stay on the computer.
- **A provider.** The page lists ElevenLabs and OpenAI, and takes any other address that speaks
  OpenAI's audio API. **The text to be read aloud is sent to the provider**, and nothing else.
  The key is kept as for [pictures](#pictures), and [private chats](#private-chats) read nothing
  aloud while a provider is chosen.

Choosing is for whoever may manage the models (`CHAT_MODELS_ACCESS`).

### Pictures

Off until someone chooses, in Settings → Pictures, where pictures are made. Then the agent has a
`generate_image` tool: asked for an illustration, a photo-like scene or a background, it writes
a description, the picture is saved in the conversation's files and shown under the answer like
any image the agent makes. There are two places to choose from:

- **On this computer.** cedar downloads
  [Z-Image Turbo](https://huggingface.co/Tongyi-MAI/Z-Image-Turbo) (Alibaba, Apache-2.0) and
  [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp), about 6.7 GB, pinned
  by size and SHA-256 like the speech model (`image/assets.txt`,
  `scripts/update-image-manifest.sh`). The description and the picture stay on the computer. It
  is offered only where a picture takes seconds: an Apple Silicon Mac with 16 GB of memory or
  more, or a Windows or Linux computer with a graphics card of 6 GB or more; elsewhere the page
  says why not. The model shares the graphics card with the chat model, one picture at a time,
  and gives the card back after each.
- **A provider.** A company that hosts larger open image models (or its own) behind OpenAI's
  images API. The page lists the ones known to work, Together AI, DeepInfra and OpenAI, with a
  model to start from, and takes any other address that speaks that API. You need an account
  and an API key there. The pictures are better and take seconds, and they are made on someone
  else's computer: **the description of each picture is sent to the provider**, and nothing
  else, not the conversation, your files or what Cedar knows about you. What the provider does
  with it is under its terms, not Cedar's. The key is stored encrypted on the cedar server
  (which needs `CEDAR_SECRET_KEY` for that), is shown again nowhere, and is sent only to that
  provider. [Private chats](#private-chats) make no pictures while a provider is chosen.

Choosing is for whoever may manage the models (`CHAT_MODELS_ACCESS`). See
[Speech and pictures](../README.md#speech-and-pictures) for what cedar does with each.

### Integrations

Settings → **Server** is where the API keys go. Without `CHAT_ADMIN_TOKEN` it only explains how
to turn it on and which tool groups lack a key. With it, the page is unlocked with that token for
the browser session and manages the engines cedar can search the web with (a SearXNG instance's address, a Linkup key and a Brave Search key, which also turns on product search), its Best Buy key, which adds Best Buy's catalog to it, and its SerpApi key, which turns on flight search (a key from serpapi.com, whose free plan includes a limited number of searches a month; it is checked against SerpApi's account page, which uses up no search), its Slack bot token, which turns on the Slack tools (the `xoxb-…` token of a Slack app installed to your workspace; it is checked with Slack, and the row then names the workspace and the app it posts as) (the others are each checked with one search before they are saved, then shown
as its last four characters). With the same token, Settings → **MCP servers** has, at the top, the
Slack app through which people connect [their own Slack accounts](../README.md#your-own-slack-account)
under Settings → Tools, cedar's Google OAuth client (the ID and secret of a client made in your
own Google Cloud project, or the JSON file the console downloads pasted into the form; the page
walks through making one) and its Google account ("Connect Google" goes through Google's consent
page and back to `CHAT_PUBLIC_URL/api/oauth/google/callback`, or, for a browser on the chat's own
computer that opened it at a loopback address, back to that address, which a *Desktop app* client
accepts without registration). They are stored by cedar,
encrypted, and take effect on the next message without a restart. This needs this server's
`CEDAR_API_KEY` in cedar's `CEDAR_ADMIN_KEYS`, and cedar's `CEDAR_SECRET_KEY` for anything that is
a secret; see [Models](../README.md#models) and [Integrations](../README.md#integrations). Keys set
in cedar's environment are shown as "Managed by environment" and can't be changed here.

Under **Web search**, the engine in use says so and any other that is set up, in cedar's
environment included, has a *Use* button: the next message searches with the one you choose. Until
you choose, cedar takes SearXNG, then Linkup, then Brave Search. A SearXNG instance has no key: its
address is shown whole, and can be saved without `CEDAR_SECRET_KEY`. The same engines open from
Settings → **Tools**, with **Change engine** next to Web search.

Settings → **Models** holds cedar's [models](#models) (each with its **Max tokens per reply**, 16384
unless set) above your own defaults for new conversations and the system prompt. By default
(`CHAT_MODELS_ACCESS=users`) the list is open to everyone with the access token, admin token or
not, since on a personal setup whoever chats also picks the models: the page, the phone apps and
any browser can add a server and its model. With `CHAT_MODELS_ACCESS=admins`, for a server several
people use as [DEPLOYMENT.md](../DEPLOYMENT.md) sets it up, the page shows the models read-only
until the Server page is unlocked with the admin token. The API keys, the Google account, the
server settings and the personal tools need the admin token either way.

With cedar's `TOOLS_DIR` set, the page also lists the **Personal tools**: each one's source (local
or community), version, what it asks for (internet hosts, secrets, packages, health data), and a
field per secret it declares, saved by cedar like the API keys and never shown again. With
`TOOLS_REGISTRY_URL` set too, **Community tools** lists the registry's tools, with Install,
Update and Uninstall. Installing first spells out what the tool will be able to do and asks to
confirm; see [Community tools](../README.md#community-tools).

### Models

**Which model answers.** Unless you turn on Settings → Advanced settings → *Choose the model
yourself*, cedar picks the model for every message, and the chat shows no model picker: with one
model registered it uses that one; with several it reads their sizes off their names (the
parameter count, `8b`, `70b`) and has the bigger model plan, review and take complex tool calls
and long tasks, and the smaller one answer everyday requests (see "Which model a run gets" in
[cedar's README](../README.md#which-model-a-run-gets)). With the switch on, the send button's
menu, the agent form and *Default model* on the Models page are back, and each message goes to
the model you chose. Whoever may manage the models may flip the switch. The phone apps
follow the same switch: while it is off, their Settings and agent form show no model picker, and
a note says where to turn it on.

The **Models** list in that section shows every model cedar has registered: its label, the model
name and the server it is on, whether an API key is saved, its reasoning levels, and which one is
the default. **Add a model**, in the heading of the list, offers three ways, the same as the
desktop app's setup page:

- **Run a model here with llama.cpp.** Only the desktop app does this: it sends the window to its
  setup page, which downloads llama.cpp and a model for the GPU and adds it to the list as an
  entry of its own. The option is greyed out, with the reason, in a browser or on a phone, with
  no GPU that can run a model, when the app shows the chat of another computer, and while the
  app already runs a model (the GPU's memory holds one). That entry has **Manage…** in place of
  **Edit** and **Remove**, which leads to the same page.
- **Use a hosted provider.** A list of providers (Baseten, Nebius, Doubleword and others; *Other…*
  takes any address) fills in the address, with a link to the provider's documentation. *Find a
  model* narrows a long model list.
- **Use a model server you already run.** A preset (Ollama, LM Studio, vLLM, llama.cpp, SGLang)
  fills in the address, says what that server needs for Cedar, and lists its models.

The providers and presets come from `static/model-servers.json`, served at
`/model-servers.json`, which the desktop app compiles in too. The form under the last two asks
for the server address
(`http://10.0.0.5:8000/v1`, say; `/v1` is added if the path is left off), an API key if the server
needs one, an id (filled in from the label or the model), a label, and the model: **List models** asks the server which models it serves (with the key
typed, else the entry's saved one) and the model is picked from that list, never typed. Changing
the address or key empties the list until it is listed again. Then come the reasoning levels it takes as `reasoning_effort`
(they follow the chosen model where `static/suggested-models.json` names it and show as one line; *Advanced* opens
a dropdown of the usual sets, like `none, low, high, max`, with *Other…* for a list typed by hand, and the level to use when a message picks none),
and whether it is the
default for new chats. Whether the model reads images (see [Attachments](#attachments)) is not asked: a list of known
models in `static/suggested-models.json` says, a model it does not name is tried with one small image when
it is saved, and *Advanced* has a dropdown to say it outright. cedar checks the address by listing the server's models
again before saving; the edit form starts with the names it listed last time, with a warning on the entry if
the model name is not one of them. **Edit**, **Make default** and **Remove** change an entry; a removed model's
conversations fail at their next message until another model is picked. The first model
registered is the default, and a fresh cedar has none: the message box says so until an admin adds
one. Saving an API key needs cedar's `CEDAR_SECRET_KEY`; a server without one can be registered
without it. The send button's menu, the default model on the Models page, and the agent form
all follow the list.

## API

All routes are under `/api`. When `CHAT_ACCESS_TOKEN` is set, they need
`Authorization: Bearer <token>` (except `/api/config`; `/api/hooks/{hook_id}`, which takes a [webhook](#webhooks)'s own secret; and the OAuth callbacks `/api/oauth/google/callback`, `/api/oauth/slack/callback` and `/api/oauth/mcp/callback`, where the single-use `state` a sign-in was issued is the check). Errors look like cedar's:
`{"error": {"code": ..., "message": ...}}`.

| Method and path | Purpose |
| --- | --- |
| `GET /api/slack` | Settings → Slack: `{available, source, workspace, links}`. `available` is whether this server has a [Slack app](#slack), `source` where its tokens come from (`env`, `settings`, or `null`); `workspace` is `{team, team_name, bot}` once it is connected (else `null`); `links` are the caller's linked Slack accounts, each `{team, team_name, slack_user, name, created_at}` |
| `PUT /api/slack/app` | Admin: save the Slack app's tokens, `{"app_token", "bot_token"}`, once Slack takes both, and connect with them (no restart) → `{source, workspace}`. `400` with Slack's reason for a token it refuses (or one of the wrong kind); `409` while the environment sets them |
| `DELETE /api/slack/app` | Admin: forget the saved tokens and disconnect: `204`; `409` while the environment sets them. Linked accounts stay linked |
| `POST /api/slack/link` | Link the Slack account a code was sent to: `{"code"}` (any case, with or without the dash) → `201 {link}`, and the account is told in Slack. `400` for a code that isn't one, was used, or ran out (15 minutes); `404` without a Slack app |
| `DELETE /api/slack/links/{team}/{slack_user}` | Unlink one of the caller's Slack accounts: `204`, or `404`. Its threads stay the caller's conversations; nobody continues them from Slack until it is linked again |
| `GET /api/me` | Who the token belongs to: `{id, name, primary, has_token, created_at}` (see [Users](#users)) |
| `GET /api/users` | Admin: `{users: [...]}`, the primary user first |
| `POST /api/users` | Admin: add a user, `{"name"}`. `201` with `{user, token}`; the token is not shown again. `409` when cedar doesn't let this server act for users |
| `PATCH /api/users/{id}` | Admin: rename, `{"name"}` |
| `POST /api/users/{id}/token` | Admin: a new token for the user, `{user, token}`; the old one stops working |
| `DELETE /api/users/{id}` | Admin: remove a user with their conversations, agents, settings and devices here and their runs, memories, records, Google account and Slack account in cedar. `409` for the primary user |
| `GET /api/google` | The caller's own Google account, as cedar's `GET /v1/google` gives it: `{available, reason, services, connected, account?, missing_scopes?, server}`; `server: true` for the primary user, whose account is the server's |
| `POST /api/google/connect` | Start connecting the caller's own account: `{url}` to go to (`?browser=1` from the desktop app, as for the server's). `409` for the primary user |
| `DELETE /api/google` | Disconnect the caller's own account |
| `POST /api/google/accounts/connect` | Start connecting [another account](../README.md#several-google-accounts) of the caller's own: `{"label", "client_id"?, "client_secret"?}`, or `{"id"}` to sign in to one again → `{url}` (`?browser=1` from the desktop app) |
| `DELETE /api/google/accounts/{id}` | Disconnect one of them |
| `GET /api/slack-account` | The caller's [own Slack account](../README.md#your-own-slack-account), as cedar's `GET /v1/slack` gives it; the primary user connects theirs here too |
| `POST /api/slack-account/connect` | Start connecting it: `{url}` to go to (`?browser=1` from the desktop app) |
| `DELETE /api/slack-account` | Disconnect it |
| `PUT` / `DELETE /api/integrations/slack/client` | Admin: save the Slack app those accounts are connected through, `{"client_id", "client_secret"}`, or remove it |
| `GET /api/egress` | [What left the server](#external-requests) for the caller, cedar's records and this server's own merged, newest first: `{supported, calls: [{id, tool, tool_off, api, host, method, url, request, status, response, error, started_at, started_ms, duration_ms}], next_before, recording, keep_days}`. `?limit=` (50, at most 200), `?before=` the `next_before` of the page before. `supported` is `false` on a cedar from before the list; ids start with `c` (cedar's) or `s` (this server's) |
| `DELETE /api/egress` | Forget both lists. `204` |
| `PUT /api/tools/{name}/off` | `{"off": bool}`: switch a tool off, or back on, for the caller (cedar's `PUT /v1/tools/{name}/off`) |
| `GET /api/config` | `{auth_required, admin_enabled, models_access, memory, contributions, private_chats, egress, credentials}`; `credentials` is `true` on a chat server with [`/api/credentials`](#credentials), so the apps show Credentials only there; `egress` is `true` on a chat server with `/api/egress`, so the apps show External Requests only there; `private_chats` is `true` on a chat server with [private chats](#private-chats), so the apps offer them only there; `models_access` is `admins` or `users` (`CHAT_MODELS_ACCESS`), `contributions` is whether `CHAT_CONTRIBUTIONS_URL` is set, and `memory` is `true` on a chat server with the `/api/memory` routes, so the apps can hide Memory on an older one |
| `GET /api/update` | The [update](#updates) banner's state: `{enabled, current, latest: {version, notes_url, published_at, tarball_url, checksums_url}, available, checked_at, error, can_install, install: {state, version, detail}, commands}`. `install.state` is `idle`, `requested`, `downloading`, `verifying`, `installing`, `restarting`, `done` or `failed` |
| `POST /api/update/check` | Look the latest release up now (at most once a minute); answers like `GET` |
| `POST /api/update` | Admin (`X-Admin-Token`): ask the `cedar-update` unit to install the latest release. 202, or 403 without `CHAT_UPDATE_DIR`, 409 when nothing newer is known or an update is running |
| `GET /api/conversations` | Conversations, most recently active first, each with `unread` and `needs_answer` (see [Notifications](#notifications)). Conversations that are an agent's runs are left out, and those without a title, which have no message yet |
| `POST /api/conversations` | Create one. Body `{}` or `{"title": "...", "private": true}`; `private` makes it a [private chat](#private-chats), which no list, search or inbox shows |
| `GET /api/conversations/{id}` | `{conversation, turns, agent?, followups, limitations}`. Unfinished turns are refreshed from cedar; each turn carries `stop_reason`, `finished_at` and `seen`. `agent` is `{id, title, trigger_kind}` when the conversation is an [agent](#agents)'s run; `followups` lists what was decided about the [follow-ups suggested](#follow-ups-the-agent-suggests) in its turns (one not listed is still open) |
| `PATCH /api/conversations/{id}` | Rename: `{"title": "..."}` |
| `DELETE /api/conversations/{id}` | Delete. Returns 409 while a response is running, except for a private chat, whose response is stopped |
| `POST /api/conversations/{id}/messages` | Send `{"content": "...", "model"?: "<registry id>", "reasoning"?: "<level>", "plan"?: "off"\|"on"\|"auto"\|"tool", "plan_confirm"?: "auto"\|"always", "locale"?: "de-CH", "attachments"?: [{"name", "media_type", "data"}], "skills"?: ["csv-report"]}` (`data` is base64; see [Attachments](#attachments) for the types and limits, and the body may be up to 48 MiB). Starts a cedar run with the [settings](#tools-and-settings) (`plan` and `plan_confirm`, the phone apps' Plans and *Wait for My Go-Ahead* settings, override the Settings ones for this message; `locale`, the language the page or app is shown in, overrides the saved one) and returns the turn, whose `attachments` lists `{name, media_type, size}` for each file. `model` and `reasoning` go to cedar as they are and its verdict is relayed (400 for an unregistered model or a level it doesn't offer); the conversation then reports them as `model` and `reasoning`. Images to a model registered without "accepts images" are a 400 from cedar, relayed. `skills` (at most 5 [skill](#skills) names, as the `/name` slash commands send them) names skills for the run; absent or empty, the conversation keeps those it had. Returns 409 if a response is still running |
| `PUT /api/conversations/{id}/tools` | `{"tools": [...]}` gives the conversation its own tools; `{"tools": null}` returns it to the defaults |
| `GET /api/conversations/{id}/files` | The workspace files of the latest turn's run, as cedar reports them (`{workspace_id, files, truncated}`); empty for a conversation without turns |
| `GET /api/conversations/{id}/files/{path}` | Download one file, relayed from cedar with its type, length, and file name |
| `POST /api/conversations/{id}/compact` | Have cedar write one prompt for the conversation so far: `{prompt, source}` where `source` is `run` or, when cedar has lost the run, `history`. Returns 409 while a response is running, 404 without a finished response |
| `GET /api/conversations/{id}/contribution` | The conversation as it would be [contributed](#contributing-a-conversation): `{bundle, blocked, secrets, problems, can_send, accepted, private_tools, turn_ids}`. `?reasoning=true` and `?fetched=true` include what is left out by default. `blocked` lists why it can't be sent (`scheduled`, `active`, `no_turns`, `private_tools`, `run_gone`, `secrets`, `not_consistent`, `model_not_allowed`), empty when it can |
| `POST /api/conversations/{id}/contribution` | Send `{"bundle", "outcome"?}` (the bundle as the dialog holds it; `outcome` is `{result: succeeded\|partly\|failed, notes?}`) to `CHAT_CONTRIBUTIONS_URL`. The license and pseudonym come from Settings whatever the body says; the checks run again first. `201` with the receipt; `409` without a corpus or while contributing is off in Settings; `400` for a bundle that fails the checks or still holds a secret, or that the corpus refused (its code and message) |
| `GET /api/contributions` | `{contributions}`: every receipt, newest first, each `{id, conversation_id, title, content_sha256, license, url, submitted_at, withdrawn_at}` (never the withdraw token) |
| `POST /api/contributions/refresh` | Ask the corpus what became of each contribution not withdrawn (its screening and release status, with the receipt's token); answers like `GET`, with `status` (`quarantined`, `accepted`, `held`, `rejected`, `released`, or `unknown` when the corpus no longer knows it), `released_in` and `checked_at` filled in |
| `DELETE /api/contributions/{id}` | Withdraw it from the corpus; answers the receipt with `withdrawn_at`. `404` for an unknown receipt |
| `GET` / `PUT /api/settings/contributions` | The one-time choices: `{license, pseudonym, include_reasoning, include_fetched, accepted_at, available, host, licenses}`. `PUT` takes any of `license`, `pseudonym` (`"new"` makes one, `""` drops it), `include_reasoning`, `include_fetched` and `enabled` (sets or clears `accepted_at`) |
| `PUT /api/turns/{id}/rating` | `{"rating": 1 \| -1 \| null}`: your thumb on a response; answers the turn |
| `PUT` / `DELETE /api/conversations/{id}/star` | Star or unstar the conversation (a chat or an agent's run) for every client. Both are idempotent; starring again keeps the first `starred_at`. Returns the conversation |
| `GET /api/conversations/search?q=` | `{conversations}`: up to 50 conversations that have every word of `q` (at most 200 characters; the first 8 words count) in their title, a message or a response, whatever the case, most recently active first, agents' runs included. Each has `schedule_title` like the starred ones and `snippet`: the passage of the first message that matched, or `null` when only the title did. An empty `q` finds nothing |
| `GET /api/starred` | `{conversations}`: the starred conversations, most recently starred first, agents' runs included, each with `schedule_title` (the agent a run belongs to, else `null`) |
| `POST /api/conversations/{id}/seen` | The conversation has been looked at: its finished responses leave the inbox. Returns the conversation (see [Notifications](#notifications)) |
| `GET /api/inbox` | `{items, unread}`: the finished or failed responses nobody has looked at, newest first (at most 50), each `{turn_id, conversation_id, title, schedule_id, status, stop_reason, needs_answer, finished_at}`, and how many there are |
| `GET /api/events` | Server-Sent Events for the page: a `turn.finished` event (`{turn_id, conversation_id, run_id, status, stop_reason, error, needs_answer, title, schedule_id, finished_at}`) for every response that ends, a `turn.waiting` event (`{turn_id, conversation_id, what: "approval" \| "plan", reason}`) when one sent from the page stops for an OK or for its plan, and `outbox.changed` (`{id, status}`) when a held call was decided. No replay: read `/api/inbox` on connecting |
| `GET /api/notifications` | How to be told [out of the app](#out-of-the-app): `{default_method, configured: [the methods that can send], scope, pushover: {configured, token_set, user_set, user_last4}, email: {configured, host, port, security, username, password_set, from, to}, browser: {public_key, contact, subscriptions: [{id, user_agent, created_at, last_used_at}]}, desktop: {configured, connected_at, listening}, ios: {configured, team_id, key_id, key_set, topic, environment, devices: [{id, name, created_at, last_used_at}]}, android: {configured (FCM set up, or a UnifiedPush phone registered), fcm_configured, project_id, client_email, key_set, devices: [{id, transport: "fcm"\|"unifiedpush", name, created_at, last_used_at}]}, last_delivery}`. Never the secrets. Makes the push keys on first read |
| `PUT /api/notifications` | Change any of `{"default_method": "none"\|"desktop"\|"browser"\|"ios"\|"android"\|"pushover"\|"email", "scope": "attention"\|"all", "pushover": {"token"?, "user"?}, "email": {"host"?, "port"?, "security"?: "tls"\|"starttls"\|"none", "username"?, "password"?, "from"?, "to"?}, "ios": {"team_id"?, "key_id"?, "private_key"? (the `.p8` file's contents), "topic"?, "environment"?: "production"\|"sandbox"}, "android": {"service_account"? (the Firebase service account's JSON file; checked for `project_id`, `client_email` and an RSA `private_key`)}, "contact"?}`. A secret left out is kept, an empty one cleared. 400 if the default method can't send (missing credentials, no subscribed browser, no registered iPhone or Android phone, only FCM phones and no service account, the Mac app never connected) |
| `POST /api/notifications/test` | `{"method"}`: send a test message with the saved settings. `{ok, detail}`, or 502 with what went wrong; recorded as `last_delivery` either way |
| `GET /api/notifications/desktop/events` | For Cedar for macOS: SSE, a `notification` event `{type, title, body, url, tag}` for every message sent by the `desktop` method. Connecting sets the method up |
| `POST /api/notifications/push/subscriptions` | A browser's `PushSubscription` (as `JSON.stringify` gives it). Returns the settings plus `subscription_id` |
| `DELETE /api/notifications/push/subscriptions` | `{"endpoint"}`: the browser turned push off |
| `DELETE /api/notifications/push/subscriptions/{id}` | Remove a subscribed browser |
| `POST /api/notifications/apns/devices` | The iOS app registered for push: `{"token": "<the device token, hex>", "name"?}`. Returns the settings plus `device_id`; the same token again renames the device |
| `DELETE /api/notifications/apns/devices` | `{"token"}`: the app turned push off, or left for another server |
| `DELETE /api/notifications/apns/devices/{id}` | Remove a registered iPhone |
| `POST /api/notifications/android/devices` | The Android app registered for push: `{"transport": "fcm"\|"unifiedpush", "token": "<the FCM registration token, or the UnifiedPush endpoint URL, https only>", "name"?}`. Returns the settings plus `device: {id, transport, name, created_at, last_used_at}` and `device_id`; the same token again updates the device |
| `DELETE /api/notifications/android/devices` | `{"token"}`: the app turned push off, or left for another server |
| `DELETE /api/notifications/android/devices/{id}` | Remove a registered Android phone |
| `GET /api/turns/{id}/events?after=N` | The turn's cedar event stream (SSE), relayed |
| `POST /api/turns/{id}/cancel` | Stop the turn's run |
| `GET /api/agents` | `{agents, limits}`: every [agent](#agents), enabled ones first, each `{id, title, prompt, model, reasoning, tools, notify, enabled, source_conversation_id, timezone, trigger, next_run_at, next_check_at, last_run_at, last_checked_at, last_error, waiting, min_interval_secs, max_runs_per_day, hold_writes, hook, last_run, created_at, updated_at}`. `next_run_at` is set for an agent on a clock and `next_check_at` for one that watches; `last_error` says why its last check failed; `waiting` that a webhook call is held until it may run; `hook` is `{url, path, secret_last4}` for a webhook agent. `limits` has the defaults (`max_agents`, `min_interval_secs`, `max_runs_per_day`, `min_interval_minutes`, `check_minutes`, `personal_check_minutes`) |
| `POST /api/agents` | Create one: `{"title", "prompt", "trigger", "timezone"?, "model"?, "reasoning"?, "conversation_id"?, "tools"?, "notify"?, "enabled"?, "min_interval_secs"?, "max_runs_per_day"?, "hold_writes"?}` (`hold_writes`, true unless given, keeps what its runs would send or change in [the outbox](#the-outbox)). `trigger` is one of the shapes below. Without `tools`, an agent that events start gets the [careful choice](#runs-that-start-from-outside), and one on a clock the conversation's tools or the defaults; `null` means the defaults. `notify` is how its finished runs are announced: a method set up under Notifications (`desktop`, `browser`, `ios`, `android`, `pushover`, `email`; 400 if it isn't set up), `none`, or `null` (the default) for the default method. Returns `201` with the agent; a webhook agent's `hook.secret` is in this response only. 409 at 100 agents |
| `GET /api/agents/{id}` | `{agent, runs}`, newest run first (at most 100), each `{id, schedule_id, conversation_id, turn_id, due_at, started_at, manual, error, cause, turn}`. `cause` is what started it, `{kind, summary, excerpt?}` with `kind` one of `clock`, `changed`, `holds`, `rows`, `webhook`, `device`, `mail`, `soon`, `new_event`, `files`, and `summary` a line in the saved language; `null` for "run now". `turn` is refreshed while unfinished; `error` says why a run could not be started |
| `PATCH /api/agents/{id}` | Change any of the fields above, or `{"enabled": false}` to pause. A `trigger` replaces the whole trigger and forgets what the old one had seen; resuming skips what was missed. A webhook agent that gets another trigger loses its address |
| `DELETE /api/agents/{id}` | Delete the agent with its runs' conversations and cedar runs. Returns 409 while one of its runs is going |
| `POST /api/agents/{id}/run` | Start a run now, whatever the trigger says. Returns 409 while its latest run is still going |
| `POST /api/agents/{id}/hook/rotate` | A new secret for a webhook agent, returned in `hook.secret` this once; the old one stops working. 409 if the agent has no webhook |
| `POST /api/agents/{id}/trigger` | [Your phone](#your-phone) asks for a run of any agent that isn't paused: `{"source"?, "text"?, "title"?, "url"?}` (the body may be left out; at most 16 KiB, else `413`). `202 {started: true, conversation_id}` or `202 {started: false, held: "busy" \| "too_soon" \| "daily_limit" \| "cedar_busy"}`; `409` for a paused agent |
| `PUT /api/turns/{id}/limitations/{call_id}` | Decide about [something the model reported it could not do](#feedback) in that turn (`call_id` is the `report_limitation` call's id): `{"decision": "send", "summary", "category"?, "needed"?, "comment"?}` keeps it as feedback, `{"decision": "dismiss"}` keeps only that it was seen. Returns `{feedback}`; the first decision stands |
| `GET /api/feedback` | `{feedback, by_category}`: the reports you sent, newest first, each `{id, turn_id, call_id, status, summary, category, needed, comment, created_at}`. With `?users=all` and the admin token, everyone's, each with `user_name` |
| `DELETE /api/feedback/{id}` | Take one report back (with `?users=all` and the admin token, anyone's). `204` |
| `GET /api/actions` | cedar's `GET /v1/actions` for whoever is signed in, with `supported` (`false` on a cedar from before actions) |
| `POST /api/actions/draft` | The steps cedar's model reads from a recording (cedar's body, up to 40 MB, passed on as it is). Saves nothing |
| `POST /api/actions`, `GET`/`PUT`/`DELETE /api/actions/{id}` | Save, read, change and delete an action, as cedar's routes do |
| `GET /api/outbox` | `{items}`: what waits for your approval in [the outbox](#the-outbox), newest first: cedar's held calls (`{id, run_id, tool, input, reason, why, status, edited, output, created_at, decided_at}`), each with `turn_id`, `conversation_id`, `title` and `agent: {id, title}` where the run is one of this chat's. Unset, that is the `pending` calls and the `unknown` ones (an MCP call cut off while it was sent, which goes again only with **Send again anyway**); `?status=` asks for `pending`, `sent`, `failed`, `unknown`, `discarded`, `sending` or `all` instead |
| `GET /api/outbox/{id}` | One held call, whatever became of it |
| `POST /api/outbox/{id}` | `{"decision": "approve" \| "discard", "input"?}`: approve a held call, which makes it now (with `input` in place of what the model wrote, if given), or discard it. Returns the call as it is afterwards; the open tabs get an `outbox.changed` notice |
| `PUT /api/turns/{id}/followups/{call_id}` | Decide about [a follow-up the model suggested](#follow-ups-the-agent-suggests) in that turn (`call_id` is the `suggest_follow_up` call's id in the run's events): `{"decision": "accept", "title", "prompt", "at", "timezone"}` makes a one-off agent, `{"decision": "dismiss"}` records that. Returns `{followup: {turn_id, call_id, status, agent_id, decided_at}, agent}`. The first decision stands; deciding again returns it. `400` if the time has passed |
| `POST /api/agents/test` | Try a watching trigger out, keeping nothing: `{"trigger"}` → `{ok: true, value, would_fire, summary?, sample: {text, cut, json}}`, or `{ok: false, error, sample?}` when the check fails. 400 for a trigger that doesn't watch |
| `GET /api/agents/activity` | The latest runs of all agents, newest first: `{items, next_before}`, each item a run as above plus `agent: {id, title, trigger_kind}`. `?limit=` (30, at most 100) and `?before=` (the previous page's `next_before`) page back |
| `POST /api/hooks/{hook_id}` | **No access token**: [a webhook agent's address](#webhooks). `202 {started, queued, conversation_id?}`; `404` for anything that doesn't check out; `413` over 64 KiB; `429` over 60 calls a minute |
| `GET /api/schedules`, `POST /api/schedules`, `GET` / `PATCH` / `DELETE /api/schedules/{id}`, `POST /api/schedules/{id}/run` | The agents API from before triggers, kept for the iPhone and Android apps of that time: the same agents, but only those on a daily, weekday or weekly clock, in the old shape (`frequency`, `weekday`, `time_of_day`, `timezone`, `next_run_at` on the agent itself). Any other agent is a `404` here. New clients use `/api/agents` |
| `GET /api/settings` | The defaults for new runs: `{tools, model, system, max_turns, plan, plan_confirm, locale}` (`null` means cedar's own; `plan_confirm` is `auto` or `always`, which plans a message's run waits on for your go-ahead, the *Wait for my go-ahead* setting), plus `defaults`: cedar's own model (`model` and `model_id`, `null` until one is registered), system prompt and turn limit (`null` if cedar can't be reached) |
| `PUT /api/settings/locale` | `{"locale": "de-CH"}` saves the user's language and region (`null` goes back to cedar's `DEFAULT_LOCALE`). Scheduled runs and messages that don't name a locale use it, and notifications are written in it. The pages and apps ask for it first and keep it in Settings → Language |
| `PUT /api/settings` | Replace them (all but `locale`, which has its own route). Tool names are checked against cedar's `/v1/tools`, but for those saved already, and `model` against its `/v1/models`. A default model cedar no longer has is dropped when a message is sent, so cedar's own default applies |
| `GET /api/pairing` | What the iOS and Android apps connect with (Settings → Phone): `{platform, server, on_tailnet, access_token, link, qr_svg, tailscale: {state, name, detail}}`. `server` (and `link`, `qr_svg`) is `null` unless `CHAT_PUBLIC_URL` is `https://`; `tailscale.state` is `missing`, `unavailable`, `logged_out`, `stopped`, `connecting`, `no_magic_dns`, `no_https` or `ready` |
| `GET /api/tools` | cedar's tool groups (`GET /v1/tools`), relayed |
| `GET /api/skills` | cedar's skills (`GET /v1/skills`) with this user's `enabled` for each; `{"enabled": false, "skills": []}` from a cedar without skills |
| `GET /api/skills/{name}` | One skill with its `instructions` |
| `PUT /api/skills/{name}` | `{"enabled": bool}`: switch a skill on or off for this user ([Skills](#skills)) |
| `GET /api/models` | cedar's registered models (`GET /v1/models`), relayed, for the pickers: `{models, selection}`. `selection` is cedar's `model_selection` setting: `false` (the default) means cedar chooses the model of every message, the pickers are hidden, and a `model` or `reasoning` sent with a message, saved in Settings or on an agent is not passed on |
| `PUT /api/integrations/model-selection` | Turn choosing models on or off (`{"enabled": true \| false}`, cedar's `model_selection`); open to whoever may manage the models (`CHAT_MODELS_ACCESS`). Returns `{selection}`. The Advanced settings page's "Choose the model yourself" |
| `GET /api/voice` | [Voice input](#voice-input): cedar's `GET /v1/speech`: `{mode, state, enabled, remote, local, storage, leaves_computer, private_runs, max_seconds, ...}`. `mode` is `off`, `local` or `remote`; `state` is that of the choice: `unsupported` (off, and no build for this computer), `off`, `installing`, `ready` or `failed` (`error` says why). `remote` is `{base_url, model, host, key_saved, leaves_computer}`, never the key; `local` is the model for this computer (`installed`, `custom`, `model`, `runtime`, `download_bytes`, and while it downloads `step` with `got` of `total` bytes), its fields also at the top as older apps read them. `/api/config` has `voice: true` on a chat server with these routes |
| `PUT /api/voice` | Choose where recordings are written down: `{"mode": "off" \| "local" \| "remote", "base_url"?, "model"?, "api_key"?}`, or `{"enabled": true \| false}` (this computer, or off) as the apps send it. `local` starts the download if it is not there yet (202 until it is); a provider is asked for its models first (400 if it refuses). For whoever may manage the models (`CHAT_MODELS_ACCESS`) |
| `DELETE /api/voice` | Delete what was downloaded for this computer (and turn voice input off, if that was the choice). Same access |
| `POST /api/voice/transcribe` | The body is a WAV recording (16-bit PCM or 32-bit float, 8 to 48 kHz, at most 120 seconds; 16 kHz mono is what the model takes, so send that). Returns `{text}`, empty for silence. 409 unless the state is `ready`, 400 for a recording it cannot read, 503 if the speech program or the provider failed. Any user |
| `GET /api/tts` | [Text to speech](#text-to-speech): where the agent has text read aloud, relayed from cedar's `GET /v1/tts`: `{mode, tool, storage, remote, local, voice, private_runs}`. Any user |
| `POST /api/tts/speak` | Read a text to the person, a piece at a time, relayed to cedar's `POST /v1/tts/speak`: `{"text", "piece"?, "voice"?, "language"?}`, answered with a WAV file and the number of pieces in `x-speech-pieces`. Any user |
| `PUT /api/tts` | Choose it: `{"mode": "off" \| "local" \| "remote", "voice"?, "base_url"?, "model"?, "api_key"?}`. The key is passed to cedar and comes back in no answer. 202 while the model for this computer downloads. For whoever may manage the models (`CHAT_MODELS_ACCESS`) |
| `DELETE /api/tts/local` | Delete the text-to-speech model downloaded for this computer. Same access |
| `GET /api/images` | [Pictures](#pictures): where the agent's pictures are made, relayed from cedar's `GET /v1/images`: `{mode, tool, storage, remote, local, private_runs}`. Any user |
| `PUT /api/images` | Choose it: `{"mode": "off" \| "local" \| "remote", "base_url"?, "model"?, "api_key"?}`. The key is passed to cedar and comes back in no answer. 202 while the model for this computer downloads. For whoever may manage the models (`CHAT_MODELS_ACCESS`) |
| `DELETE /api/images/local` | Delete the image model downloaded for this computer. Same access |
| `GET /api/memory` | What cedar remembers about the user (`GET /v1/memory`): `{supported, items, limits}`, each item `{id, text, run_id, created_at, updated_at}` plus the `conversation_id` and `title` of the conversation it was saved in (`null` when there is none here). A cedar from before memory gives `supported: false` and no items. See [Memory](#memory) |
| `GET /api/memory/graph` | Memory as a network (`GET /v1/memory/graph`): `{supported, nodes, edges, total, left_out}`, each node with its `conversation_id` and `title` as above. `?archived=true` and `?limit=` are passed on. A cedar from before the graph gives `supported: false` |
| `POST /api/memory` | `{"text"}`: remember something by hand, relayed to `POST /v1/memory` |
| `DELETE /api/memory/{id}` | Forget one memory (`404` if cedar has no such item) |
| `DELETE /api/memory` | Forget everything cedar remembers about the user |
| `GET /api/integrations` | Admin (`X-Admin-Token`): cedar's integrations, plus the Google `redirect_uri` to register |
| `GET /api/integrations/models` | Admin: cedar's registered models with their servers (`GET /v1/admin/models`), relayed |
| `POST /api/integrations/server-models` | Admin: the models a server lists (cedar's `POST /v1/admin/server-models`, body `{"base_url", "api_key"?, "id"?}`), relayed, for the model picker in the form |
| `PUT` / `DELETE /api/integrations/models/{id}` | Admin: register or change a model (the body is cedar's `{"base_url", "model", "label"?, "api_key"?, "reasoning_levels"?, "default_reasoning"?, "is_default"?}`, passed through as it is) or remove it |
| `GET /api/integrations/models/{id}/stats` | Admin: what the model's server reports about itself (cedar's `GET /v1/admin/models/{id}/stats`), relayed: how fast a llama.cpp server writes and how much it has written, for the model's row in Settings |
| `GET` / `PUT /api/integrations/settings` | Admin: cedar's server-wide settings (`GET` / `PUT /v1/admin/settings`, body `{"max_image_side"?, "sandbox_idle_minutes"?, "sandbox_runtime"?, "run_timeout_secs"?}`), relayed; the Server page's "Max image size" and "Pause when idle", and the Advanced settings page's "Run time limit" and "Run sandboxes with OpenShell" |
| `PUT /api/integrations/web-search` | Admin: choose the engine cedar's `web_search` uses (`{"engine"}`: `searxng`, `linkup` or `brave`) |
| `PUT` / `DELETE /api/integrations/searxng` | Admin: save (`{"url"}`) or remove the address of the SearXNG instance cedar can search with |
| `PUT` / `DELETE /api/integrations/linkup` | Admin: save (`{"api_key"}`) or remove cedar's Linkup key |
| `PUT` / `DELETE /api/integrations/brave` | Admin: save (`{"api_key"}`) or remove cedar's Brave Search key |
| `PUT` / `DELETE /api/integrations/bestbuy` | Admin: save (`{"api_key"}`) or remove cedar's Best Buy key |
| `PUT` / `DELETE /api/integrations/serpapi` | Admin: save (`{"api_key"}`) or remove cedar's SerpApi key, which turns on `search_flights` |
| `PUT` / `DELETE /api/integrations/slack` | Admin: save (`{"api_key"}`) or remove cedar's Slack bot token, which turns on the `slack_*` tools |
| `GET /api/integrations/tools` | Admin: cedar's personal tools with their permissions and which secrets are saved (`GET /v1/admin/tools`), relayed |
| `PUT` / `DELETE /api/integrations/tools/{name}/secrets/{secret}` | Admin: save (`{"value"}`) or remove a secret a personal tool declares |
| `POST /api/integrations/tools/{name}/setup` | Admin: install a personal tool's packages again |
| `GET /api/integrations/marketplace` | Admin: the [community tool](../README.md#community-tools) registry's tools (`?refresh=true` to skip cedar's cache) |
| `POST /api/integrations/marketplace/{name}/install` | Admin: install or update a community tool; the body is cedar's `{"accept": {...}}`, passed through |
| `DELETE /api/integrations/marketplace/{name}` | Admin: uninstall a community tool |
| `PUT` / `DELETE /api/integrations/google/client` | Admin: save (`{"client_id", "client_secret"}`) or remove cedar's Google OAuth client; the answer carries the `redirect_uri` like the status does |
| `POST /api/integrations/google/connect` | Admin: `{url}` of Google's consent page |
| `DELETE /api/integrations/google` | Admin: disconnect the Google account |
| `POST /api/integrations/google/accounts/connect`, `DELETE /api/integrations/google/accounts/{id}` | Admin: the same as `/api/google/accounts/…`, for the server's further accounts |
| `GET /api/oauth/google/callback` | Where Google sends the browser back. Needs no token: the single-use `state` cedar issued for the admin's "Connect Google" is the check. Redirects to `/?integrations=connected` or `/?integrations=error&message=…` |
| `GET /api/integrations/mcp` | Admin: cedar's MCP servers (`GET /v1/admin/mcp`), relayed, with the `redirect_uri` to register at the authorization server of a server that asks to sign in |
| `POST /api/integrations/mcp/{id}/connect` | Admin: `{url}` of the server's authorization server, to sign Cedar in (cedar's `POST /v1/admin/mcp/{id}/authorize`, with this server's callback as `redirect_uri`). With `?browser=1` (the desktop app), `browser` says whether the app opens it in the default browser: only an https page goes there |
| `GET /api/integrations/mcp/{id}/connect?state=…` | Admin: how a sign-in the desktop app sent to the default browser ended, `{done: false}` until the browser comes back, then `{done: true, ok}` and, when it failed, `message` |
| `GET /api/oauth/mcp/callback` | Where an MCP server's authorization server sends the browser back. Needs no token: the single-use `state` cedar issued for the admin's "Sign in", which names the server, is the check. Hands `code`, `state` and `iss` to cedar (`POST /v1/admin/mcp/{id}/callback`), then redirects to `/?mcp=connected&server=…` or `/?mcp=error&server=…&message=…`. A sign-in the desktop app sent to the default browser ends on a page of its own instead, which says to go back to the app |

A `trigger` is `{"kind", ...}`:

| `kind` | Fields |
| --- | --- |
| `time` | `frequency`: `daily` \| `weekdays` \| `weekly`, `weekday`?: 0–6 (Monday–Sunday, weekly only), `time`: `HH:MM`, `timezone`: an IANA name |
| `once` | `at`: `YYYY-MM-DDTHH:MM`, local to `timezone`; `timezone`. In the future |
| `interval` | `every_minutes`: 15 to 10080 |
| `monthly` | `day`: 1–31, `time`, `timezone` |
| `condition` | `source`: `{"type": "url", "url", "as"?: "json" \| "text"}`, `{"type": "tool", "name", "input"}` (a tool `GET /api/tools` marks `pollable`) or `{"type": "records", "set"}` (seen as `{count, updated_at, records}`); `extract`?: a JSON pointer (`/price/eur`) or dotted path (`price.eur`); `predicate`: `{"op": "changes" \| "gt" \| "lt" \| "gte" \| "lte" \| "equals" \| "contains", "value"?}`; `every_minutes`: 1 to 10080 (5 unless given; at least 5 for a personal tool) |
| `webhook` | none |
| `email` | `query`: a Gmail search; `every_minutes` |
| `calendar` | `calendar_id`?, `filter`?, `minutes_before`?, `new_events`?: at least one of the last two; `every_minutes` |
| `records` | `set`: a record set's name; `on`: `added` (the default) or `changed` (added or changed); `every_minutes` |
| `drive` | `folder`: a Google Drive folder's ID or its address; `every_minutes` |
| `device` | none; started through `POST /api/agents/{id}/trigger` |

## Tests

```sh
cargo test -p cedar-chat
```

The integration tests in `tests/api.rs` run the chat API against a fake cedar server.
