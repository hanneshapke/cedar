# Cedar for macOS and Windows

A menu bar app (a tray app on Windows) that runs cedar and cedar-chat from a single download: a
DMG for the Mac, an MSI installer for Windows. It bundles both server binaries, starts them as
child processes, pulls the sandbox image, and shows the chat UI in its window. Docker stays
outside the app, and so does the model server unless the app sets one up:

- **Docker.** Each agent run's tools execute in a container, so Docker must be installed and
  running: Docker Desktop, OrbStack, Colima, or Rancher Desktop on a Mac; Docker Desktop (with
  its WSL 2 backend) or Rancher Desktop on Windows. The sandbox is a Linux image either way. The
  app finds the `docker` command in the usual places and tells you when it can't. It can also
  install Docker Desktop itself (see [Setting Docker up on a Mac](#setting-docker-up-on-a-mac)
  and [on Windows](#setting-docker-up-on-windows), where it turns on WSL 2 too), and it starts
  Docker Desktop (on a Mac, the app the `docker` command comes from) when it isn't running.
- **The model server.** vLLM doesn't run on macOS or Windows, so the app asks for the address of
  any OpenAI-compatible server with tool calling: Ollama or LM Studio on the same computer, or a
  vLLM on another machine (a DGX Spark over Tailscale, say). It lists the server's models and you
  pick one. A hosted provider such as Baseten, Nebius or Doubleword works the same way, with an
  API key. On a computer whose GPU has the memory for it, the app can instead download
  llama.cpp and a model and run them itself (see
  [Setting a model up with llama.cpp](#setting-a-model-up-with-llamacpp)).

```
Cedar (menu bar / tray) ──┬── cedar-chat :13000 ──▶ cedar :18080 ──▶ model server (yours, or llama-server :18081)
                          │       ▲                      │
                          └── window (WKWebView / WebView2) ──▶ docker run … (one container per conversation)
```

## Installing

### macOS

1. Download `Cedar-<version>-apple-silicon.dmg` from the
   [releases page](https://github.com/hanneshapke/cedar/releases), open it, and drag Cedar to
   Applications. Releases are built for Apple Silicon only; on an Intel Mac, build it yourself
   (see below). The app is signed and notarized, so it opens without warnings.
2. If you already use Docker Desktop, OrbStack, Colima or Rancher Desktop, keep it. If not,
   Cedar's setup window can install Docker Desktop for you in step 3 (see [Setting Docker up on
   a Mac](#setting-docker-up-on-a-mac)); it asks for an administrator's password once.
3. Open Cedar. A tree appears in the menu bar and the setup window opens (see
   [Setting it up](#setting-it-up)).
4. While the window is open Cedar has a Dock icon and shows up in Command-Tab like any app. Close
   the window and it is a menu bar item again, with the servers still running. *Open Cedar* brings
   the window back, and so does opening the app again (from Spotlight, say); *Quit Cedar* (or
   Command-Q while the window is up) stops everything.

### Windows

1. If you already use Docker Desktop (with the WSL 2 backend, its default) or Rancher Desktop,
   keep it. If not, Cedar's setup window can install WSL 2 and Docker Desktop for you in step 3
   (see [Setting Docker up on Windows](#setting-docker-up-on-windows)). Either way it needs
   administrator rights once, and so does Cedar's MSI.
2. Download `Cedar-<version>-x64.msi` from the
   [releases page](https://github.com/hanneshapke/cedar/releases) and run it. It installs for all
   users of the PC into `C:\Program Files\Cedar` and adds Cedar to the Start Menu. The installer
   is not code-signed yet, so Windows SmartScreen warns the first time ("Windows protected your
   PC"): choose *More info*, then *Run anyway*. Releases are built for x64; Windows on Arm runs
   them emulated.
3. Open Cedar from the Start Menu. Its icon appears in the tray (the notification area at the
   right of the taskbar; it may be under the ^ arrow) and the setup window opens (see
   [Setting it up](#setting-it-up)).
4. While the window is open Cedar has a taskbar button. Close the window and Cedar keeps running
   in the tray, with the servers still up. Click the tray icon to bring the window back;
   right-click it for the menu, where *Quit Cedar* stops everything. Starting Cedar again from the
   Start Menu shows the running one.

A newer MSI installs over the older one and keeps your settings and conversations; they live in
your user profile (see [Where things are](#where-things-are)), which neither an upgrade nor
uninstalling touches.

### OpenShell sandboxes (optional, macOS)

By default each conversation's tools run in a Docker container. On a Mac you can run them in
[OpenShell](https://github.com/NVIDIA/OpenShell) sandboxes instead, whose network policy decides
which program may reach which host and asks in the chat before letting a blocked connection
through. The app doesn't install OpenShell; set it up once by hand, then turn it on in Settings →
Advanced settings (after unlocking Settings → Server).

Install OpenShell with its own installer, which puts its Homebrew formula in a local tap
(`nvidia/openshell`) and runs the gateway with `brew services`. Homebrew's core `openshell`
formula is only the command-line tool, without a gateway, so `brew install openshell` alone
isn't enough.

```sh
curl -LsSf https://raw.githubusercontent.com/NVIDIA/OpenShell/main/install.sh | sh
```

Then let the gateway attach the Docker volumes that hold cedar's workspaces, and put its
supervisor on Docker Desktop's bridge network (Docker Desktop has no host networking unless it is
turned on in its settings). This adds both settings to the configuration file Homebrew's service
reads: `~/.config/openshell/gateway.toml` if you have one, otherwise
`$(brew --prefix)/var/openshell/gateway.toml`. If that file has a `[openshell.drivers.docker]`
section already, it changes nothing and says so; set the two settings in that section by hand.
A file without the `[openshell]` header and `version = 2` (an empty one, say) gets them first:
without them the gateway refuses the whole file and doesn't start. Paste it into the terminal as it is: the
TOML itself is not a command, and zsh answers it with `no matches found`.

```sh
F="${XDG_CONFIG_HOME:-$HOME/.config}/openshell/gateway.toml"
[ -f "$F" ] || F="$(brew --prefix)/var/openshell/gateway.toml"
mkdir -p "$(dirname "$F")"
if ! grep -qs '^\[openshell\]' "$F"; then
  { printf '[openshell]\nversion = 2\n'; [ ! -f "$F" ] || cat "$F"; } > "$F.new" && mv "$F.new" "$F"
fi
if grep -qs '^\[openshell\.drivers\.docker\]' "$F"; then
  echo "$F already has [openshell.drivers.docker]; make sure it sets: allow_driver_config = true, supervisor_network_mode = \"bridge\""
else
  cat >> "$F" <<'EOF'

[openshell.drivers.docker]
allow_driver_config = true
supervisor_network_mode = "bridge"
EOF
fi
```

Restart the gateway and check it. It takes a few seconds to listen, so `openshell status` right
after the restart can say `Connection refused`; after the wait it should say Connected and
Authenticated:

```sh
brew services restart nvidia/openshell/openshell
sleep 5
openshell status
```

If it still says `Connection refused`, the gateway stopped. Its log says why, often a mistake in
the configuration, which `openshell-gateway config preflight --path <file>` checks:

```sh
tail -n 30 "$(brew --prefix)/var/log/openshell/openshell-gateway.err.log"
```

OpenShell needs a sandbox image whose working directory isn't `/workspace` (it mounts the
workspace volume there). The image published for Cedar 0.2.3 and earlier works in `/workspace`,
so until a release ships the new one, build it from this repository and point the app at it:
set `"sandbox_image": "cedar-sandbox:latest"` in [`config.json`](#configjson), then quit and
reopen Cedar. An image that is already there is
used as it is, not pulled. Settings → Advanced settings refuses to turn OpenShell on with the old
image, and says so.

```sh
docker build -t cedar-sandbox:latest sandbox/
```

Cedar finds the `openshell` command in Homebrew's folder (set `OPENSHELL_BIN` in cedar's
environment otherwise). OpenShell sandboxes reach PyPI and npm (read-only, only from Python and
Node.js), so the agent can `pip install` packages; set `SANDBOX_POLICY=offline` there to stop it.

**Windows** has no OpenShell support, so the switch in Settings → Advanced settings stays off
there and sandboxes run on Docker.

### Setting it up

On a first launch the setup window asks for the language, then **How do you want to use Cedar?**:

- **Run everything on this computer**: the app runs both servers here, with the steps below.
- **Connect to Cedar on another computer**: it asks for that server's address and access token
  instead (see [Using Cedar that runs on another computer](#using-cedar-that-runs-on-another-computer)).

On a first launch the app starts nothing until one is picked: it doesn't look for Docker, start
Docker Desktop or download the sandbox image, so connecting to another computer never sends you
off to install Docker. The question is asked once: not again after an answer (`run_locally` or
`remote` in [`config.json`](#configjson)). Someone who set Cedar up with an earlier version is
asked once too, after updating, with the first option worded *Keep running everything on this
computer*; their servers start as before meanwhile, so scheduled agents don't stop, and the window
shows the chat once the question is answered. Either way can be switched later on the setup page.

Running everything here, the setup window shows three steps:

- **Docker**: found and running, or what to do. *Set up Docker for me* does it (see below), and
  a Docker Desktop that isn't running is started (on a Mac, OrbStack or Rancher Desktop too, when
  the `docker` command is theirs).
- **Sandbox image**: pulled once per version from `ghcr.io/hanneshapke/cedar-sandbox`, with a
  progress bar in megabytes (the pull goes through the Docker Engine API on the current context's
  socket; when that can't be reached, or for a TCP or SSH context, `docker pull` does it and the
  bar counts layers). Tick
  *Browser tool* to also pull `cedar-browser` (a few hundred MB more) and offer the `browser`
  tool. Tick *Let Cedar use this computer* to offer the `computer` tool on this computer itself:
  a model that reads images may then look at your screen and use your mouse and keyboard, and
  asks before every step (see
  [The user's own computer](../README.md#the-users-own-computer) and its safety notes). macOS
  asks for the Screen Recording and Accessibility permissions the first time it is used. An app
  you built yourself is signed anew on every build, and macOS then no longer counts a permission
  given to the build before, though its switch still shows as on: remove Cedar from both lists
  (the − button, or `tccutil reset Accessibility io.github.hanneshapke.cedar` and the same with
  `ScreenCapture`), reopen the app and allow it again. The
  app starts cedar with this computer as the default, and also pulls `cedar-computer` (about
  1.4 GB), so the desktop in a container can be chosen instead under Settings → Advanced in the
  chat. If that pull fails, the app carries on without it and tries again at the next launch.
- **Model server**: three options, each opening its form under it. The one in use is marked.
  - *Run a model here with llama.cpp*: the app downloads llama.cpp and a model and runs them
    (see [Setting a model up with llama.cpp](#setting-a-model-up-with-llamacpp)). Greyed out
    when no GPU here has the memory for it.
  - *Use a hosted provider*: pick the provider, enter its API key, click *List models*, choose
    one, and *Save* (see [Using a hosted provider](#using-a-hosted-provider)).
  - *Use a model server you already run*: click a preset (Ollama, LM Studio, vLLM, llama.cpp,
    SGLang), which fills in the server's usual address, says under the row what that server
    needs to work with Cedar (a longer context, the tool-calling flags), and lists its models at
    once. Or type the address, add an API key if the server needs one, and click *List models*.
    Then choose a model and *Save*.

  Until one is chosen, the page marks one as *Recommended*: running a model here where the GPU
  can, a hosted provider where it cannot.

  The app registers what is chosen in cedar's model registry, which cedar keeps in its database:
  a hosted provider or a server of your own as the entry `default`, a model the app runs with
  llama.cpp as the entry `llama`. The two are independent, so llama.cpp can run beside a provider
  and each conversation picks its model. The one chosen last here is the model new chats use,
  until another is made the default in the chat's Settings.

The window switches to the chat once both servers answer and the model is registered. When Cedar is
encrypted (see [Encryption at rest](../README.md#encryption-at-rest)) it starts locked, so the
window shows the chat's lock screen as soon as the servers answer. The model is registered once the
password was entered; one the app runs with llama.cpp is loaded meanwhile, and the chat can be open
a moment before it answers.

*Open in Browser* opens the same chat in your default browser; it asks for an access token once,
which *Copy Access Token* puts on the clipboard. Only this computer can reach the servers: both
listen on 127.0.0.1. To use the chat from the iOS or Android app, share it over Tailscale (below).

To change the model server later, choose *Model Server & Setup…* from the menu; the new choice
is registered with the running cedar, so nothing restarts. The chat's own Settings → Models page
adds further models to the registry: *Add a model* there offers the same three options. Its
llama.cpp option, and *Manage…* on the model the app runs, bring the window back to this page,
where the download and *Remove* are. That option is greyed out while the app already runs a
model: the GPU's memory holds one at a time. Settings → Skills suggests `~/.cedar/skills` (beside `~/.cedar/tools`;
*Use suggested folder* makes it) and has *Choose folder…*, the system's
folder picker for the folder of [skills](../README.md#skills) cedar reads (kept by cedar as its
`skills_dir` setting, used from the next message, no restart), and *Open folder* (the suggested folder until one is chosen). Also, Settings → Server manages the web search engines and Settings → MCP servers the Google account: cedar
runs with `CEDAR_SECRET_KEY`, the chat's key is an admin key, and the app hands the chat page its
admin token, so Settings works without typing anything. A phone or a browser that connects with
the access token can add models too (cedar-chat's default, `CHAT_MODELS_ACCESS=users`); the API
keys and the Google account still need the admin token.

**Gmail and Calendar.** No environment variables: under *Google* in Settings → MCP servers, follow
the three steps (a Google Cloud project with the Google APIs and their MCP servers, a
published consent screen, an OAuth client of the kind *Desktop app* marked for an AI-powered
agent), paste the client's ID and secret or the JSON
file the console downloads, then *Connect Google*. Google sends the window back to
`http://127.0.0.1:13000/api/oauth/google/callback`, which a Desktop app client accepts as it is;
nothing to register. See [Gmail and Calendar](../README.md#gmail-and-calendar).

**Tools from the registry.** The app runs cedar with personal tools in `~/.cedar/tools`
(`TOOLS_DIR`) and the [community tool registry](../registry/README.md) in this repository
(`TOOLS_REGISTRY_URL`). Under the tool list in the chat's Settings → Tools, *Tool registry* links
to the registry on GitHub and lists its tools, with what each one asks for. *Install* copies the
tool's files from GitHub into `~/.cedar/tools/<name>`, checking each against the hash the
registry pins. cedar loads it right away, with no restart. A tool you write yourself goes in the
same folder. `TOOLS_DIR` or `TOOLS_REGISTRY_URL` in `cedar_env` (see the config file) point
elsewhere.

When a response finishes, the app can tell you with a **desktop notification**: in Notification
Center on a Mac, as a toast on Windows. Clicking it opens the conversation. The app sets this
method up in the chat's Settings → Notifications on its first start, unless another was chosen.

### Setting Docker up on a Mac

When no `docker` command is found, the Docker step offers **Set up Docker for me**. It runs these
steps and shows each one on the page:

1. **Checks the Mac.** Docker Desktop runs its containers in a virtual machine, so the Mac must
   support Apple's Hypervisor framework (`sysctl kern.hv_support`); Macs from before 2010 and Macs
   inside a VM don't, and the page says so instead of installing anything.
2. **Downloads Docker Desktop** (about 600 MB, Apple Silicon or Intel to match the Mac, even when
   Cedar runs under Rosetta) from `desktop.docker.com` into the temp folder.
3. **Asks for an administrator's password once** (on a Mac where you aren't an administrator, an
   administrator types theirs). Then, as root, it copies the disk image into a folder under
   `/private/var/tmp` that only root can write to, mounts it, checks that `Docker.app` is signed
   by Docker Inc (Developer ID team `9BNSXJN65R`), and runs Docker's own `install
   --accept-license --user=<you>`. That copies Docker Desktop into Applications and does the
   privileged setup its first start would otherwise ask for.
4. **Starts Docker Desktop**, waits for it, and carries on with the sandbox image. Nothing needs
   a restart or a new login.

The same terms apply as on Windows (below): `--accept-license` accepts the Docker Subscription
Service Agreement for you, and the page says so before you click.

The elevated part is one shell script, run with `osascript`'s `do shell script … with
administrator privileges`. It goes in as an argument rather than a file, so nothing can change it
between Cedar writing it and macOS running it. Its progress, any error and the installer's output
go to `docker-setup.log` in the logs folder.

A Docker that is installed but won't start isn't reinstalled: it may be OrbStack or Colima. Cedar
starts the app the `docker` command comes from (Docker Desktop, OrbStack, Rancher Desktop) and
waits for it; start Colima yourself (`colima start`) and click *Check again*.

### Setting Docker up on Windows

When no `docker` command is found, the Docker step offers **Set up Docker for me** (and **Repair
WSL and Docker** when Docker Desktop is installed but won't start). It runs these steps and shows
each one on the page:

1. **Checks the PC.** WSL 2 needs Windows 10 version 2004 (build 19041) or newer and
   virtualization turned on in the firmware. Neither can be fixed from Windows, so the page says
   what to do: run Windows Update, or turn on Intel VT-x / AMD-V (SVM) in the BIOS or UEFI
   settings and click *Check again*.
2. **Downloads Docker Desktop** (about 600 MB, x64 or Arm64 to match the PC) from
   `desktop.docker.com` into the temp folder.
3. **Asks Windows for permission once** (the UAC prompt; on a PC where you aren't an
   administrator, an administrator types their password). Then, elevated, it turns on the
   *Windows Subsystem for Linux* and *Virtual Machine Platform* features, runs `wsl --update`,
   checks that the installer is signed by Docker Inc, runs it with `install --quiet
   --accept-license --backend=wsl-2`, and adds your account to the `docker-users` group.
4. **Restart or sign out.** Turning on the WSL features needs a restart, and a new group
   membership a new sign-in; the page offers *Restart now* or *Sign out now*. Cedar sets itself to
   open once at the next sign-in (`HKCU\…\RunOnce`), starts Docker Desktop, waits for it, and
   carries on with the sandbox image.

`--accept-license` accepts the [Docker Subscription Service
Agreement](https://www.docker.com/legal/docker-subscription-service-agreement/) for you, and the
page says so before you click. Docker Desktop is free for personal use, education, and businesses
with fewer than 250 employees and less than $10 million in annual revenue; larger organizations
need a [paid subscription](https://www.docker.com/pricing/). There, install Docker Desktop under
your organization's subscription, or use Rancher Desktop, before opening Cedar.

The elevated part is one PowerShell script, saved as `docker-setup.ps1` in the logs folder so you
can read what ran. The elevated command carries the script's SHA-256 and runs only the text it
read and checked, so nothing can change the file in between. The script copies the installer
into a folder under `C:\Windows\Temp` that only administrators can write to before checking its
signature and running it. Its progress and any error go to `docker-setup.log` in the logs folder.

<a id="using-it-from-an-iphone-or-ipad"></a>

### Setting a model up with llama.cpp

When the app starts it looks at the computer's GPU. If one of the models below fits its memory,
the Model server step's first option, *Run a model here with llama.cpp*, opens to *Set up a model
for me*, which names the GPU, the model and the size of the download. Otherwise that option is
greyed out and the other two remain.

| GPU memory | Model | Download |
| --- | --- | --- |
| under 12 GB | not offered | |
| 12 or 16 GB | Gemma 4 12B | 7 GB |
| 20 GB | Gemma 4 26B-A4B | 15 GB |
| 24 GB and more | Qwen3.6 35B-A3B | 21 GB |
| 80 GB and more | Qwen3.5 122B-A10B | 77 GB |

Every one of them reads images as well as text: the download includes the model's vision
projector, `llama-server` loads it, and cedar is told the model takes images, so attachments
work without ticking anything. They are the ones the
[install guide](https://hanneshapke.github.io/cedar/install.html#model-title) names for each
computer; the list is `llama/src/catalog.rs`. Gemma 4 12B is a small model, the most that a 12 or
16 GB card holds beside its context: it answers, but can miss steps in longer tasks. The page says so
and keeps *Recommended* on the hosted provider there.

On a Mac the GPU shares the computer's memory and macOS lets it have about two thirds, so the
memory that counts is two thirds of the Mac's: a 32 GB Mac gets Gemma 4 26B-A4B, a Mac with 36 to
96 GB Qwen3.6 35B-A3B, a 128 GB one Qwen3.5 122B-A10B. A Mac with less than 32 GB is not offered
a setup: the model would leave macOS and Docker too little. On Windows it is the memory of the graphics card
with the most; several cards are not added up. Every one of these models is under the Apache-2.0 license.

Under the offer is **Allow experimental models**, where one fits the GPU. Experimental models are
newer ones that have not been run with Cedar for long, or whose support in llama.cpp is new
(`EXPERIMENTAL` in `llama/src/catalog.rs`). With the box ticked, the offer becomes an
experimental model, the page says what to expect of it, and *Recommended* moves to the hosted
provider. Where several fit, a list beside the box picks one; Inkling 2 Mini is the one it starts on.

| GPU memory | Experimental model | Download |
| --- | --- | --- |
| 21 to 80 GB (a Mac with 32 to 96 GB) | Inkling 2 Mini | 18 GB |
| 23.5 to 80 GB (a Mac with 36 to 96 GB) | Muse Glimmer 1.5 30B | 21.5 GB |
| 24 to 80 GB (a Mac with 36 to 96 GB) | Qwen4 35B-A3B | 33.5 GB |
| 57 GB and more (a Mac with 96 GB or more) | NemoChonk Nano | 55 GB |

Inkling 2 Mini is a looped model: half of its layers run three times for each word. Its makers
say it can get stuck in long reasoning and may delete or overwrite files without asking.
Qwen4 35B-A3B came out in December 2026 and is built like Qwen3.6 35B-A3B, with a table of
n-grams beside it: a third of the download (11.5 GB), which llama.cpp reads from disk as it needs
it and never loads, so the model asks for little more memory than Qwen3.6 does. llama.cpp has run
this design for days, and its memory at Cedar's context has been measured on a CPU only (22.5 GB),
so it is not offered on a 32 GB Mac. Inkling 2 Mini's has been worked out from its configuration,
not measured, so it is not offered on a 20 GB card.
Muse Glimmer 1.5 30B, from Meta, came out in December 2026 too. It is a dense model, which the
tested list avoids: all of it works on every word, so it answers several times slower than the
others of its size, and on a Mac without a Max or Ultra chip a long reply can run into cedar's
300 seconds. In its makers' tests it does more with fewer words of thinking than the other two.
Nobody has run it with Cedar yet, and its memory at Cedar's context has not been measured: its
files are the size of Qwen3.6 35B-A3B's, so it is offered where that one is. llama.cpp reads its
images from b13556 on; this version of Cedar installs b13559.
NemoChonk Nano (Mistral 5 Nano) is a preview Mistral published in December 2026: 95 billion
parameters, of which 7 work on each word, with images and three levels of reasoning. It is the one
experimental model still offered where Qwen3.5 122B-A10B fits, and a candidate to replace it: it
is offered from 57 GB of memory, against 81 GB (llama.cpp counts 52 GB for it at Cedar's context). It has not
replaced it because it has not been run with Cedar's llama.cpp on a GPU. `llama-server` is started
with the sampling Mistral asks for, since its file carries none and llama.cpp's own makes endless
answers more likely. It is under the Mistral 5 Ecosystem Open-Weight License, not Apache-2.0:
companies with more than $1 billion in yearly revenue, and those that sell access to the model,
need an agreement with Mistral.
Where Qwen3.5 122B-A10B fits, the smaller experimental models are not offered. The box only changes what is offered: a model
that is installed stays until you remove it.

The button does this, with each step on the page:

1. **Downloads llama.cpp.** A build of the release this version of Cedar pins, from
   `github.com/ggml-org/llama.cpp`: the Metal build on Apple Silicon; on Windows the CUDA 12
   build with NVIDIA's runtime libraries for an NVIDIA card (about 700 MB), or the Vulkan build
   for an AMD or Intel card and for an NVIDIA driver older than 551.61. Intel Macs and Windows
   on Arm are not offered a setup.
2. **Downloads the model.** Its GGUF file and its vision projector, from the `ggml-org`
   organization on Hugging Face (the largest, in three parts, from `unsloth`), pinned to a commit. *Stop the download* stops it; the button continues it later from where it
   stopped, as it does after a connection that dropped.
3. **Checks both.** Every file has its size and SHA-256 compiled into the app (`llama/assets.txt`
   and `llama/src/catalog.rs`), and one that differs is deleted, not used.
4. **Checks that llama.cpp finds the GPU** (`llama-server --list-devices`). If it finds none, the
   setup stops there and says so: on the processor alone these models answer too slowly for
   cedar, which gives up on a reply after 300 seconds. Updating the graphics driver usually
   fixes it.
5. **Starts `llama-server`** with the model, its vision projector, a context of 32,768 tokens
   and all layers on the GPU, with its `/metrics` page turned on, listening on `127.0.0.1:18081` with a key of its own, and registers it with cedar like
   any other model server. Loading the model takes from seconds to a few minutes.

The model starts with a reply limit of 8,192 tokens, a reasoning model's thinking included: cedar
gives up on a reply after 300 seconds, and that is what these models write in the time on most
GPUs. On a fast one you can raise it: in the chat, **Settings → Models**, press **Reply limit…**
on the model's row and move the slider, which goes up to 32,768 (a reply shares the context of
32,768 tokens with the conversation, so more would gain nothing). The app keeps what you set
there from one launch to the next; installing another model starts again from 8,192.

The same row says what `llama-server` reports about itself, read again every ten seconds while
the page is open: whether it is writing a reply, how many tokens per second it writes on average
since it started and how many that makes in the 300 seconds a reply may take (the number to go
by when you raise the limit), how fast it reads a prompt, how many tokens it has written, and
the fullest its context has been.

Nothing here needs an administrator's password: llama.cpp and the model go into the app's own
data folder (see [Where things are](#where-things-are)). The app starts `llama-server` with the
two servers and stops it when you quit; one that a crash of the app left running is ended the
next time the app starts. `llama-server.log` in the logs folder is its output.

*Stop* ends `llama-server`, which frees the memory the model took, and keeps what was
downloaded; *Start* loads the model again. While it is stopped, a chat that uses this model
fails (one that uses a provider or server chosen beside it goes on), and the app does not load
it when it starts: it stays stopped until *Start*.

*Remove* asks first (click it again to confirm), then stops it, deletes llama.cpp and the model, and takes its entry out of
cedar's registry.
A provider or server chosen beside it is not touched, and choosing one does not stop llama.cpp.
The app runs one model with llama.cpp at a time; to run another, remove this one first. An
update of Cedar that pins a newer llama.cpp downloads that build on its first start; the model
is kept.

### Using a hosted provider

The second option sends the agent's model calls to a provider that runs open models and charges
for what you use, so it needs no GPU: only an account there and an API key. The list has
Baseten, Nebius and Doubleword first, then Cerebras, DeepInfra, DeepSeek, Fireworks AI, Groq,
Hugging Face, Hyperbolic, Mistral, OpenRouter, SambaNova, Scaleway and Together AI, each with the
address its own documentation gives for an OpenAI-compatible client (`PROVIDERS` in
`src/models.rs`). *Other…* takes the address of any provider that is not on it. The link under
the list opens the provider's documentation, which says how to get a key.

Two things differ from a server of your own:

- **What leaves the computer.** Your conversations, the system prompt and what the agent's tools
  return are sent to the provider with every model call. The tools themselves still run in
  Docker on this computer.
- **The model list is long.** A provider lists hundreds of models, and not all of them call
  tools, which Cedar needs. *Find a model* narrows the list as you type; the provider's
  documentation says which models support tool calling (or function calling).

The key is saved like any model server's: in `config.json` (mode 0600 on a Mac, in your profile
folder on Windows) and, encrypted, in cedar's database.

Neither form asks whether the model reads images. The app looks the model up in the list of known
models (`chat/static/suggested-models.json`); for one the list does not name, cedar tries it with one
small image when it is registered, and keeps the answer while the model stays the same. The chat's
Settings → Models → *Edit* → *Advanced* can overrule it.

## Updates

A minute after it starts and then every six hours, Cedar asks the latest GitHub Release whether
there is a newer version (its `latest.json`). When there is, a banner says so at the top of the
chat and of the setup page, and the menu bar (tray) menu offers *Update to Cedar <version>…*.
**Update**:

1. downloads the release's update bundle (the app from the DMG on a Mac, the MSI on Windows) and
   checks its signature against the key built into this app; a bundle that isn't signed by the
   release workflow, or that is signed for another version than `latest.json` claims, is refused,
2. stops the servers (a response still running is stopped, which the banner says before you
   click),
3. installs it: on a Mac the app in Applications is replaced and Cedar starts again; on Windows
   the MSI runs with a progress bar, asks for administrator rights like the first install, and
   starts Cedar again when it is done.

Settings and conversations are kept, as with any upgrade. **Dismiss** hides the banner until a
later release is out. The setup page's *Updates* section checks now, and turns the checks off
(`check_updates` in `config.json`). Builds made without the release workflow's key (`cargo tauri
dev`, a build of your own) don't check at all.

The chat page in the window gets no access to the app: its banner only shows what the app tells
it, and its buttons send the window to `/__cedar-app/update/install` or `…/dismiss` on the chat's
own address, which the window catches instead of loading (`src/window.rs`).

## Using Cedar that runs on another computer

The app normally runs both servers on this computer, so scheduled agents only run while it is
awake and the app is open. If Cedar already runs on a machine that stays on (a DGX Spark set up
with [DEPLOYMENT.md](../DEPLOYMENT.md), a mini PC, or another Mac running this app with sharing
turned on), the app can be a window onto that server instead, the way the phone apps are:

```
Cedar (menu bar / tray) ── window ──HTTPS──▶ cedar-chat ──▶ cedar ──▶ model server   (the other computer)
        └── notifications ◀── /api/notifications/desktop/events ──┘
```

On a first launch, pick **Connect to Cedar on another computer** (see [Setting it
up](#setting-it-up)); later, open **Use Cedar running on another computer** at the top of the
setup page. Enter the server's address and access token, both of which the other computer's chat shows under
Settings → Phone (or its Cedar app's setup page under *iPhone, iPad & Android*). You can paste a
`cedar://connect?server=…&token=…` link instead, the one the phone apps' QR code carries
(*Copy connection link* on the chat's Settings → Phone page copies it; `scripts/cedar-stack.sh --pair` prints it). *Connect* first checks that the server answers and
accepts the token; then the app stops its own servers and tailnet sharing, saves the server as
`remote` in [`config.json`](#configjson) and restarts into it.

While it is connected:

- The app starts no servers and needs no Docker and no model server. The setup page shows only
  the server, its state, and *Open chat*, *Open in browser*, *Copy access token*, *Check again*
  and *Disconnect*. *Open Cedar* in the menu shows its chat once it answered; *Restart Services*
  checks the server again.
- When the server doesn't answer, its address is on a tailnet (`….ts.net`), and Tailscale on this
  computer isn't running or is turned off, the page offers **Start Tailscale and connect**: the
  app opens Tailscale's app (macOS and Windows) or runs `tailscale up`, waits up to 45 seconds
  for it to connect, and checks the server again. A Tailscale that is logged out is yours to
  log in.
- When the server is encrypted and locked (it restarted, or someone locked it; see
  [Encryption at rest](../README.md#encryption-at-rest)), it answers `423` and the page says so
  and asks for its password, with *Use the recovery key* as the other way in. *Unlock* sends it
  to that chat's `POST /api/unlock`, as its own lock screen and the phone apps do, waits for the
  server to start unlocked, and shows the chat. A wrong password, or too many of them, is said
  under the box. *Connect* takes a locked server too: its access token is checked once it is
  unlocked, since the tokens are in the locked database.
- Conversations, agents, memory, records, workspaces and personal tools all live on that server.
  Agents run there whether or not this computer is on.
- The app follows that server's desktop notification stream, so its responses and agents notify
  here. The chat sends to one default method; pick *Desktop notification* in its Settings →
  Notifications (or as an agent's own method) for them to show up on this computer.
- Models, tools, integrations and sharing are set up in that chat's Settings. The window doesn't
  hand it an admin token: the Settings page asks for that server's own once, as in a browser.
- The address must be HTTPS (on a tailnet, the `https://<computer>.<tailnet>.ts.net` address
  `tailscale serve` gives it), since the access token goes with every request; plain HTTP is only
  accepted for `localhost`. A model server on this computer (Ollama, LM Studio) is not reachable
  from the other one unless you expose it there yourself.
- The other server's pages get no access to the app, as the local chat's don't
  (`capabilities/default.json` grants the app's commands only to its own setup page). They can
  only ask for the update banner's *Update* and *Dismiss*, which act on this app's own, signed
  update; *Turn on sharing* is ignored.

*Disconnect* removes the setting and restarts the app, which then runs its own servers again, with
the conversations it had before. Switching either way restarts Cedar, which stops a response still
running on this computer's own servers; the window hands the chat page its token from a script
that is fixed when the window is built, so the switch takes a restart.

## Using it from an iPhone, iPad or Android phone

The [iOS app](../iOS/README.md) and the Android app connect over HTTPS only, so the setup page's
**iPhone, iPad & Android** section (*Phone Access…* in the menu) can serve the chat on your
[Tailscale](https://tailscale.com) network. Tick *Share with the phone apps over Tailscale*, or
click *Turn on sharing* on the chat's Settings → Phone page (offered once Tailscale is ready; it
sends the window to `/__cedar-app/share/on`, which the window catches like the update banner's
requests, and does the same as the switch), and the app runs
`tailscale serve --bg --https=443 http://127.0.0.1:<chat_port>`. Tailscale gets a
Let's Encrypt certificate for the computer's tailnet name and proxies
`https://<computer>.<tailnet>.ts.net` to the chat. Only devices on your tailnet can reach it, and
both servers stay on loopback.

While sharing is on, the app starts a Tailscale that isn't running when it starts itself: it opens
Tailscale's app when the CLI gets no answer (macOS and Windows; on Linux `tailscaled` is a system
service that takes root to start), runs `tailscale up` when Tailscale is turned off, and waits up
to 45 seconds for one that is still connecting, as when both start at login. The servers start
after that, so a Tailscale that never connects holds the chat up by that long. Logging in is left
to you, and the section says so.

1. Install Tailscale on the computer and log in. While it isn't installed, the section offers
   **Set up Tailscale for me** (see [Installing Tailscale from the setup
   page](#installing-tailscale-from-the-setup-page)); or install it yourself:
   - **macOS**: from [tailscale.com](https://tailscale.com/download/mac) or the Mac App Store.
     The app finds the CLI that Tailscale's *Install CLI* puts in `/usr/local/bin`, Homebrew's,
     or the binary inside `/Applications/Tailscale.app`.
   - **Windows**: from [tailscale.com](https://tailscale.com/download/windows). The app finds
     `tailscale.exe` in `C:\Program Files\Tailscale` or on `PATH`.
2. In the [admin console's DNS page](https://login.tailscale.com/admin/dns), turn on **MagicDNS**
   and **HTTPS Certificates**. Without them, the setup page explains what is missing and does not
   start sharing.
3. Tick the checkbox. Cedar restarts once, so the chat is started with the tailnet address as
   `CHAT_PUBLIC_URL` (for the links in notifications and *Connect Google*). A response still
   running when it restarts is stopped.
4. Install Tailscale on the iPhone or Android phone and log in to the same tailnet. In the Cedar
   app's Settings (iOS, or the Android app from GitHub Releases), tap **Scan QR Code** and point
   the camera at the code the setup page shows after *Show QR code*; the app fills in the address
   and token and tests the connection. Tap **Save**. Or type them in: *Copy address* and *Copy
   access token* put them on the clipboard.

### Installing Tailscale from the setup page

*Set up Tailscale for me* does step 1 up to the login, the same way the Docker setup works:

- **macOS**: downloads Tailscale's standalone app (`Tailscale-latest-macos.pkg`, the variant
  Tailscale recommends) from `pkgs.tailscale.com`. After one administrator password, as root, it
  copies the package into a folder only root can write to, checks with `pkgutil
  --check-signature` that it carries a Developer ID Installer signature from Tailscale's team
  (`W5364U7YZB`), and installs it with `installer -pkg … -target /`.
- **Windows**: looks up the current MSI for the PC's processor (x64 or Arm64) in Tailscale's
  package list (`pkgs.tailscale.com/stable/?mode=json&os=windows`) and downloads it. After one UAC
  prompt it copies it into a folder under `C:\Windows\Temp` that only administrators can write
  to, checks that it is signed by Tailscale Inc, and runs `msiexec /i … /quiet /norestart`. The
  elevated script is saved as `tailscale-setup.ps1` in the logs folder and checked against its
  hash before it runs, as for Docker.

Then Cedar opens Tailscale, and the page lists what is left, which only you can do: allow
Tailscale's VPN configuration on a Mac, log in from its menu bar (tray) icon, and turn on MagicDNS
and HTTPS Certificates (step 2). Progress and errors go to `tailscale-setup.log` in the logs
folder.

The QR code holds `cedar://connect?server=<address>&token=<access token>` (made in
`../pairing/src/connect.rs`, shared with the chat; the iOS app reads it in `ConnectionCode.swift`, the Android app the same
link). Once sharing is on, the chat's own **Settings → Phone** page shows the same code, the address
and token, and what Tailscale still needs, so it can be paired from the chat window too. It is drawn only when asked
and hidden again with *Hide QR code*, since anyone who scans it can use your Cedar.

The setting is saved, so sharing comes back on every time Cedar starts. Cedar turns the serve
off when it quits, and turns it off for good when you untick the checkbox. The phone can reach
the chat only while the computer is awake and Cedar is running. Anyone on your tailnet can open
the page, so the access token is still what protects it;
[tailnet ACLs](https://tailscale.com/kb/1018/acls) can narrow who gets through. To use another
tailnet port than 443 (when this computer already serves something there), set
`tailscale_https_port` in `config.json`.

With the address set as `CHAT_PUBLIC_URL`, *Connect Google* from a phone's browser sends Google
back to `https://<computer>.<tailnet>.ts.net/api/oauth/google/callback`, which needs a *Web
application* OAuth client with that redirect URI (or your own `CHAT_PUBLIC_URL` in `chat_env`,
which wins). Connecting from Cedar's own window keeps using the loopback address, so a *Desktop
app* client keeps working.

For push notifications on the phone, set up **iPhone push** or **Android push** in the chat's
Settings → Notifications (see [iOS/README.md](../iOS/README.md#push-notifications) and
[chat/README.md](../chat/README.md#out-of-the-app)) and choose it as the default method; the app chooses *Desktop notification* on its first start.

## Summoning Cedar with a shortcut

**Ctrl+Cmd+C** on a Mac, **Win+Alt+C** on Windows, brings Cedar up from any application, ready to
type, whether its window is closed, minimized, behind another or on another desktop. Pressed again,
it puts Cedar away as closing the window does, and gives the keyboard back to the application you
were in. The menu shows the shortcut beside *Open Cedar*.

- Cedar shows the chat, or its lock screen. Until it is set up, or while it is stopped, that is
  the setup page; a form you began there stays, even once the chat answers.
- The chat opens a new conversation, with the cursor in the message box and what was already
  written there. An answer still being written in the one you leave goes on, and is in the list.
  Today has a box of its own, and goes back to it from a search or another day.
- A summons loses nothing. A private chat, one with files attached and one in which Cedar shows
  you how stay: only the cursor moves, to the message box. With a dialog open, the lock screen up
  or a form begun, nothing moves, not even the cursor.
- The app only tells the page that Cedar was summoned; the page (`chat/static/summon.js`) knows
  what it would lose. A page that is still loading is told once it is ready, for ten seconds. The
  page of an older Cedar, on another computer, is not told: there the shortcut only brings the
  window up.
- On a Mac, however you open it, the window comes up on the desktop you are on, over an application
  in full screen too.
- So it does on Windows, unless it is open on another desktop: Windows then takes you to that one,
  and you stay there once Cedar is put away.
- In full screen, macOS keeps Cedar's window on a desktop of its own: put away, it stays there,
  and the display goes back to the application you were in (`src/front.rs`).
- On Windows, a dialog that is open, to choose a file say, goes with the window and comes back with
  it: the window is then minimized rather than closed.
- The system is asked for these keys alone (`src/shortcut.rs`), which needs no permission. While
  another application has them to itself, Cedar hears nothing and the menu doesn't show the
  shortcut. On a Mac, Cedar hears them again as soon as that application lets go of them; on
  Windows it has to ask again, which it does when it starts and when the setting is on display.
- What a press does is decided in `src/summon.rs`, which knows neither the system nor the window,
  so its tests run on any system.

**Settings → Shortcut**, in the chat, changes the keys or turns the shortcut off, which gives them
back to the other applications. While it is on display, a press doesn't put Cedar away: the page
says that Cedar heard it. It is there in the app alone, also when the chat is on another computer,
unless the Cedar there is older.

- To change the keys, click *Change the keys* and press the new ones: at least two of Ctrl, Option
  and Cmd (on Windows, Ctrl, Alt and Win), with a letter, a digit, a sign, a function key, an arrow
  or Space. With fewer, keys write, or belong to the application in front. Which may be taken is
  decided in `src/summon/keys.rs`, whose tests run on any system too. New keys work at once, and
  turn the shortcut on where it was off.
- When macOS uses the keys itself, the setting says so, and *Use them anyway* takes them; it then
  says whether Cedar hears them. macOS lists its own keys, and `keys.rs` adds the two it leaves
  out, Lock Screen and Log Out.
- On Windows, Ctrl and Alt together are AltGr. When the keys write a character that way on one of
  your keyboards, you could no longer type it: the setting says so, and *Use them anyway* takes
  them.
- Keys that another application has to itself are refused, and the old ones stay. Windows refuses
  its own the same way, so the setting can't tell whose they are. On a Mac, another application may
  use the keys but leave them to others too, and Cedar can't tell: both hear them.
- A key goes by its place, and is shown with what it writes on the keyboard in use, in the setting
  and in the menu. Windows itself goes by the letter: after a switch to a keyboard that has it
  elsewhere, the shortcut moves there with it until Cedar asks again.
- The keys are kept in this computer's [`config.json`](#configjson). Another one that opens the same
  Cedar has its own.

## Recording the screen for Actions

The chat's [Actions](../chat/README.md#actions) page turns a screen recording into steps Cedar
can follow. A browser records the screen itself; the app's window on a Mac (WKWebView) can't, so
there the app records for the page (`src/recorder.rs`):

- With more than one display connected, the page lists them by the names System Settings
  shows and you pick the one to record; with one, it records that.
- It records with macOS's ScreenCaptureKit (`src/recorder/capture.rs`): a stream of that
  display, with the pointer and your clicks shown, that the system writes into a movie file as
  it goes, until the app stops it or the time limit. It is recorded at five frames a second and
  at most 1600 pixels a side, without sound, so the file stays small. Writing the file this way
  takes macOS 15; on an older macOS the page offers to take a video file instead, as it does
  in a browser that can't record.
- While it records, Cedar's window hides, so the recording shows what you do and not Cedar (the
  recording starts 200 ms after the window is gone), and a red light appears in the menu bar. A click on the light (or **Stop Recording** in its menu)
  stops the recording, as the page's **Stop** does; the window then comes back and shows the
  recording being finished.
- macOS asks once whether Cedar may record the screen. Until Cedar is switched on under **System
  Settings → Privacy & Security → Screen & System Audio Recording**, and has been quit and opened
  again, the page says so instead of recording. The permission belongs to the app's signature:
  an ad-hoc signed build (`APPLE_SIGNING_IDENTITY=-`) loses it with every rebuild, so sign test
  builds with a real identity (`security find-identity -v -p codesigning`).
- A recording of the whole screen is megabytes a second, so the file stays with the app, which
  serves it at `cedarrec://localhost/<random token>` in ranges, like a web server; the page
  plays it from there to pick out its key frames, and only those go to cedar. The file is deleted
  when the page is done with it, or when the next recording starts.
- When no file comes of a recording, the page shows how the recorder ended and what it printed.

On Windows the window (WebView2) records like a browser, so the app does nothing there.

## Show me how

With **Show me how** chosen under **On my screen**, beside the send button, Cedar shows you how to do something
on your Mac instead of doing it: it looks at the screen, marks the next thing to click and
says the step, and you do it (cedar's [guide runs](../README.md#showing-the-user-how)). The
menu is there on a Mac, for the Cedar this app runs, with *Let Cedar use this computer* on
and a model that reads images. The app's part is in `src/guide.rs`:

- Cedar asks once whether it may look at your screen. When you allow it, Cedar's window hides
  and the application you were in comes forward.
- **The mark** is drawn in a transparent window that covers the main display, above the menu
  bar, and lets every click through to what is under it. **The panel**, bottom right, says
  the step and has **Done**, **I'm stuck** and **Stop**; a click on it does not take the
  keyboard away from the application you work in. Both are left out of screenshots and
  recordings, so Cedar sees your screen and not its own marks.
- With more than one display connected, the same menu names them as System
  Settings does, and you choose the one Cedar looks at and shows the steps on (the main one
  unless you say; the choice is remembered). Cedar sees only that display, so have the
  application you want to be shown on it.
- The steps are also listed in the conversation, with the same buttons, and stay there. When
  the reply is finished the windows go, Cedar comes back, and steps you did can be saved as an
  [action](../chat/README.md#actions).
- **Do it for me**, the other choice in the same menu, is the other way round: Cedar does each step itself
  with your mouse and keyboard while you watch (cedar's
  [operator runs](../README.md#doing-it-while-the-user-watches)). It asks once for the whole
  reply, marks each action in blue just before it makes it, and the panel has only **Stop**.
  Move the pointer and it pauses, with **Go on** in the panel; it then looks at the screen
  again before it does anything. It needs **Accessibility** as well. For something online
  Cedar first asks whether to use your own browser, where you are signed in, or to do it
  without your screen.
- **Esc twice** stops either one, in whatever application you are: the app looks at the key
  (`CGEventSourceKeyState`) while the panel is up, which needs no permission and takes no
  press away from the application it was meant for.
- It needs **Screen & System Audio Recording** to look. **Accessibility** is not needed, but
  with it Cedar reads the names of buttons and menus, so the mark lands on them; without it
  the model places the mark from the picture alone, which is less exact.

Only on a Mac so far. The transparent window and the panel that
doesn't take the keyboard use private macOS interfaces (`macOSPrivateApi` in
`tauri.conf.json`), which rules the app out of the Mac App Store. `spike-overlay/` is the
experiment that tried each of these on macOS 15 and 26; its README has what was found.

## The passphrase of memory exports

The chat's [Memory](../chat/README.md#memory) page exports what Cedar remembers as a file
encrypted with a passphrase, and imports such a file with it. In a browser you type the
passphrase each time. In the app on a Mac the export dialog offers *Keep it in this Mac's
Keychain and unlock it with Touch ID* (`src/keychain.rs`): the passphrase is saved as an item in
your login keychain that Cedar alone reads, and before the app reads it, macOS asks you to
confirm with Touch ID, an Apple Watch, or your account's password on a Mac without either. The
next export then needs one touch, and an import tries the kept passphrase before asking for
another. **Forget kept passphrase** on the Memory page removes it.

The item is not synced to iCloud or to another device, so write the passphrase down as well: a
file exported here opens on another computer, or in the iPhone app, only with the passphrase
typed there. One passphrase is kept per chat address, so the one for this Mac's Cedar is never
handed to a [Cedar on another computer](#using-cedar-that-runs-on-another-computer). The page
reaches the Keychain only through the window (`/__cedar-app/passphrase/…`, see
`src/window.rs`), as it does the screen recorder. On Windows the app keeps no passphrase and the
page asks as a browser does.

## Where things are

Tauri derives both folders from the bundle identifier, `io.github.hanneshapke.cedar`.

### macOS

| What | Where |
| --- | --- |
| Settings, including the generated keys | `~/Library/Application Support/io.github.hanneshapke.cedar/config.json` (mode 0600) |
| cedar's database (runs, conversations) | `~/Library/Application Support/io.github.hanneshapke.cedar/cedar.db` |
| cedar-chat's database (the sidebar, schedules) | `…/cedar-chat.db` |
| Logs | `~/Library/Logs/io.github.hanneshapke.cedar/cedar.log` and `cedar-chat.log` (*Open Logs Folder* in the menu) |
| llama.cpp and its model, if the app set them up | `…/llama/` and `…/models/` beside `config.json`; `llama-server.log` in the logs folder |
| The speech program and model, if [voice input](../chat/README.md#voice-input) was turned on | `…/voice/` beside `cedar.db` |
| The image program and model, if [pictures](../chat/README.md#pictures) are made on this computer | `…/images/` beside `cedar.db` |
| The app and the two servers | `/Applications/Cedar.app` (the servers are in `Contents/MacOS/`) |
| Agent workspaces | Docker volumes named `cedar-ws-*`, removed after `WORKSPACE_TTL_SECS` |

### Windows

| What | Where |
| --- | --- |
| Settings, including the generated keys | `%APPDATA%\io.github.hanneshapke.cedar\config.json` |
| cedar's database (runs, conversations) | `%APPDATA%\io.github.hanneshapke.cedar\cedar.db` |
| cedar-chat's database (the sidebar, schedules) | `%APPDATA%\io.github.hanneshapke.cedar\cedar-chat.db` |
| Logs | `%LOCALAPPDATA%\io.github.hanneshapke.cedar\logs\cedar.log` and `cedar-chat.log` (*Open Logs Folder* in the menu) |
| The Docker setup's script and log | `docker-setup.ps1` and `docker-setup.log` in the logs folder |
| llama.cpp and its model, if the app set them up | `%APPDATA%\io.github.hanneshapke.cedar\llama\` and `…\models\`; `llama-server.log` in the logs folder |
| The speech program and model, if [voice input](../chat/README.md#voice-input) was turned on | `%APPDATA%\io.github.hanneshapke.cedar\voice\` |
| The image program and model, if [pictures](../chat/README.md#pictures) are made on this computer | `%APPDATA%\io.github.hanneshapke.cedar\images\` |
| The app and the two servers | `C:\Program Files\Cedar\` (`Cedar.exe`, `cedar.exe`, `cedar-chat.exe`) |
| Agent workspaces | Docker volumes named `cedar-ws-*`, removed after `WORKSPACE_TTL_SECS` |

`%APPDATA%` is your own profile folder (`C:\Users\<you>\AppData\Roaming`), which other
non-administrator users of the PC can't read. That is what protects the keys in `config.json` on
Windows; the app sets no extra ACL on the file, unlike the 0600 mode it gives it on a Mac.

### config.json

`config.json` is plain JSON and can be edited while the app is not running:

```json
{
  "llm_base_url": "http://127.0.0.1:11434/v1",
  "llm_api_key": "",
  "llm_model": "qwen3:8b",
  "cedar_port": 18080,
  "chat_port": 13000,
  "sandbox_image": "",
  "browser_image": "",
  "computer_image": "",
  "browser": false,
  "computer": false,
  "tailscale_share": false,
  "tailscale_https_port": 443,
  "check_updates": true,
  "dismissed_update": "",
  "locale": "de-CH",
  "remote": null,
  "run_locally": true,
  "shortcut": "Ctrl+Option+Space",
  "shortcut_off": false,
  "cedar_env": { "SANDBOX_NETWORK": "bridge", "RUN_TIMEOUT_SECS": "1800" },
  "chat_env": {},
  "secrets": { "cedar_api_key": "…", "cedar_secret_key": "…", "chat_access_token": "…", "chat_admin_token": "…" }
}
```

`cedar_env` and `chat_env` are added to the servers' environment last, so any setting from the
[README](../README.md#configuration) or [chat/README.md](../chat/README.md#configuration) can be
set there. An empty `sandbox_image`, `browser_image` or `computer_image` means the published image for this app
version; set them to use an image you built yourself (`docker build -t cedar-sandbox sandbox/`).

`remote` is the chat server on another computer the app uses instead of its own, set by
*Connect* on the setup page (see [Using Cedar that runs on another computer](#using-cedar-that-runs-on-another-computer)):
`{"server": "https://spark.tail1234.ts.net", "token": "…"}`, or `null` to run the servers here.
`run_locally` records the answer *Run everything on this computer*; while it is `false` and no
`remote` is set, the setup page asks the question again, and with no model server chosen either
the app starts nothing meanwhile.

`model_source` records how the model server in `llm_base_url` was named on the setup page: `own`
or `hosted`; in a file from before the page had the options it is missing, and the address
decides. `llama` (`{"build": "macos-arm64", "model": "gemma-4-26b-a4b"}`, or `null`) names what the
app installed when it runs a model with llama.cpp, on `llama_port` (18081) with the key in
`secrets.llama_api_key`; `llama_stopped` is the page's *Stop*. It is separate from the `llm_*` fields, which may be empty beside it.

`shortcut` is the keys that [summon Cedar](#summoning-cedar-with-a-shortcut), the last one named
after its place on a US keyboard (`KeyC`, `Digit2`, `ArrowUp`); empty, they are `Ctrl+Cmd+KeyC` on
a Mac and `Win+Alt+KeyC` on Windows. `shortcut_off` turns them off.

`locale` is the language picked on the setup page, which asks for it first on a first launch and
has a Language menu at the top after that: `en`, `en-US`, `en-GB`, `de-DE`, `de-AT`, `de-CH`,
`fr-FR`, `fr-BE`, `fr-CH`, `fr-CA`, `es-ES`, `es-MX`, `es-419` or `es-US`, empty until one is
picked. The setup page, the tray menu and
the app's own messages (setup steps, its own errors, the password and permission prompts) follow
it; what Docker, Tailscale and the installers print stays as they print it. cedar gets it as
`DEFAULT_LOCALE` (for agents' runs and their notifications) the next time it starts, unless
`cedar_env` sets one. The setup page's texts are in `ui/strings.js`, the app's own in
`src/i18n.rs`; both follow [the glossary](../docs/i18n-glossary.md).

The servers always get `DOCKER_BIN` (the CLI the app found), `CEDAR_EXIT_ON_STDIN_EOF=1` (they
exit when the app goes away, so nothing is left behind after a crash or when Cedar is ended from
Task Manager), `BIND_ADDR` and `CHAT_BIND_ADDR` on loopback, and the keys from `secrets`. The model
server is not passed as environment: cedar takes models only through its admin API, which the app
calls once cedar is up (`PUT /v1/admin/models/default`).

## How it is built

`desktop/` is a [Tauri 2](https://v2.tauri.app) crate written in Rust only; the setup page is the
static HTML in `ui/`, and the chat page is whatever cedar-chat serves. It is not a member of the
workspace (Tauri needs GTK and WebKit on Linux, which the servers don't), so build it from this
directory. The `cedar` and `cedar-chat` binaries are bundled as sidecars: the bundler expects
them in `binaries/` with the target triple as a suffix (and `.exe` on Windows).

`tauri.conf.json` holds the settings for both platforms; `tauri.windows.conf.json` is merged over
it on Windows (an MSI instead of a DMG, the WebView2 installer bundled for PCs that lack it, and
the installer's upgrade code). The upgrade code is what makes a newer MSI replace an older one,
so it must never change.

### On a Mac

```sh
# From the repository root. Replace the triple with x86_64-apple-darwin for an Intel build.
T=aarch64-apple-darwin
rustup target add $T
# native-computer: the driver behind "Let Cedar use this computer" (without it that switch gives
# a desktop in a container instead).
cargo build --release -p cedar -p cedar-chat --features cedar/native-computer --target $T
install -m 0755 target/$T/release/cedar desktop/binaries/cedar-$T
install -m 0755 target/$T/release/cedar-chat desktop/binaries/cedar-chat-$T

cargo install tauri-cli --version '^2' --locked     # once
cd desktop
# Signed ad hoc ("-"), so macOS sees one app, Cedar, rather than a bare program named cedar-app:
# without it the Screen Recording and Accessibility permissions land on different entries and
# "Let Cedar use this computer" keeps asking for them.
APPLE_SIGNING_IDENTITY=- cargo tauri build --target $T --bundles dmg   # target/$T/release/bundle/dmg/Cedar_<version>_*.dmg
```

Without the Apple secrets below the bundler signs ad hoc and skips notarization, which is fine
for your own Mac: open the app once with right-click → Open. `cargo tauri dev` runs the app
against the sidecars in `binaries/` without bundling.

### On Windows

Needs the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
(*Desktop development with C++*) and [Strawberry Perl](https://strawberryperl.com/), which builds
the OpenSSL that cedar-chat links statically (Git's own Perl can't). In PowerShell:

```powershell
# From the repository root.
$T = "x86_64-pc-windows-msvc"
# The C runtime linked in, so the servers run on PCs without the Visual C++ Redistributable.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
# native-computer: the driver behind "Let Cedar use this computer".
cargo build --release -p cedar -p cedar-chat --features cedar/native-computer --target $T
Remove-Item Env:RUSTFLAGS
Copy-Item target/$T/release/cedar.exe desktop/binaries/cedar-$T.exe
Copy-Item target/$T/release/cedar-chat.exe desktop/binaries/cedar-chat-$T.exe

cargo install tauri-cli --version '^2' --locked     # once
cd desktop
cargo tauri build --target $T --bundles msi          # target/$T/release/bundle/msi/Cedar_<version>_x64_en-US.msi
```

The bundler downloads the WiX toolset it builds the MSI with on first use. `cargo tauri dev` runs
the app without an installer, but Windows shows toast notifications only for an app installed
with a Start Menu shortcut, so test those with the MSI.

### Icons

The icons in `icons/`, `app-icon.png`, `tray-icon.png`, and `tray-icon-color.png` are rendered
by `make-icons.py` (needs Pillow) from the brand assets in `docs/assets/`: `cedar-app-icon.svg`
with the margin a macOS icon carries itself (and full bleed for `icon.ico` and the Windows tray
icon), and `cedar-mark-mono.svg` as a black-on-transparent template image for the Mac's menu bar.
Rerun it after the assets change. `Info.plist` is merged into the Mac bundle's: it declares the
app a menu bar app, allows the loopback HTTP the window uses, and says why the app asks for the
microphone. `Entitlements.plist` is what the app is signed with: the microphone, for
[voice input](../chat/README.md#voice-input), which the hardened runtime withholds otherwise.

## Releasing

Releases are built by [`.github/workflows/release.yml`](../.github/workflows/release.yml) when a
pull request from a branch named `release/…` is merged into `main`.

Cedar is released as three platforms. They share `major.minor` and count patches on their own,
so a release only ships the platforms it changes: a desktop fix doesn't put an unchanged phone
app through TestFlight and review again, and `0.11.2` on the desktop next to `0.11.0` on a phone
is still the same Cedar 0.11.

| Platform | What it is | Version | Tag |
| --- | --- | --- | --- |
| `cedar` | the servers, the desktop app, the images, the landing site | `Cargo.toml`, `desktop/Cargo.toml`, `docs/landing/version.js` | `v<version>` |
| `android` | the Android app | `cedar.version` in `android/gradle.properties` | `android-v<version>` |
| `ios` | the iOS app | `MARKETING_VERSION` in `iOS/Cedar.xcodeproj` | `ios-v<version>` |

1. Bump the versions with `scripts/bump-version.sh` (it also updates the lock files):

   ```sh
   scripts/bump-version.sh               # the next patch of every platform that changed since its last release
   scripts/bump-version.sh patch cedar   # the desktop app and servers only
   scripts/bump-version.sh android ios   # both phone apps ("mobile" is short for that)
   scripts/bump-version.sh minor         # 0.10.x -> 0.11.0, always on every platform (so is major)
   ```

   Without a platform it looks at what changed since each platform's last release tag: `iOS/` for
   ios, `android/` for android, and the rest of the code for cedar (not `docs/`, `bench/`,
   `examples/`, `.github/` or Markdown files). `scripts/check-version.sh` checks the result: cedar's
   three places agree, all platforms are on the same `major.minor`, and each version is a plain
   `major.minor.patch` with major and minor up to 255 and patch up to 999, with no pre-release
   suffix like `-beta` (Windows Installer and the Android `versionCode` take nothing else).
2. Commit on the branch the script names (`release/0.10.1`, or `release/android-0.10.1` for a
   phone app alone), open a pull request to `main` and merge it. The pull request fails
   (`release-check.yml`) until the versions fit together, and its *Release check* run lists in its
   summary which platforms merging it releases.
3. The workflow releases every platform whose version has no tag yet
   (`scripts/release-plan.sh`), each as a GitHub Release of its own:
   - **cedar**: runs the tests, builds and pushes `ghcr.io/hanneshapke/cedar-sandbox:<version>`
     and `cedar-browser:<version>` for amd64 and arm64 (and `:latest`), and in jobs of its own
     `cedar-computer:<version>` (a failure there doesn't stop the release; the notes then leave
     that image out), builds the Apple Silicon
     DMG, the x64 MSI and the Linux tarballs, and creates `v<version>` with them, a
     `checksums.txt`, the signed update bundles (`Cedar-<version>-apple-silicon.app.tar.gz` and
     the MSI, each with a `.sig`) and `latest.json`, which installed apps read to find the update
     (see [Updates](#updates)).
   - **android**: builds the signed APK and creates `android-v<version>` with it.
   - **ios**: uploads the app to TestFlight, builds the unsigned IPA and creates `ios-v<version>`
     with it.

   Only `v<version>` is ever GitHub's *latest* release: the desktop and Linux updaters, the chat's
   update banner and the landing site read it. The landing site links the newest APK and IPA,
   whichever release they are in.

*Run workflow* in the Actions tab builds the platforms you choose from the current commit as
artifacts, without a tag or release, to try the pipeline. The images are pushed under the
version in `Cargo.toml` too.

The dmg and msi jobs start from Rust caches that
[`release-cache.yml`](../.github/workflows/release-cache.yml) fills on `main`: a cache saved by
the release pull request couldn't be read by the next one. It runs when a lock file or
`Cargo.toml` changes and twice a week; *Run workflow* there refreshes them by hand.

One-time setup:

- **Apple secrets.** In the repository's Actions secrets: `APPLE_CERTIFICATE` (a Developer ID
  Application certificate exported as .p12 and base64-encoded: `base64 -i cert.p12 | pbcopy`),
  `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (`Developer ID Application: Name
  (TEAMID)`, as `security find-identity -v -p codesigning` prints it), and for notarization the
  App Store Connect API key the iOS TestFlight upload uses: `ASC_KEY_ID`, `ASC_ISSUER_ID`, and
  `ASC_KEY_P8` (see [the iOS README](../iOS/README.md#testflight)). The dmg job fails up front if
  any is missing.
- **Updater key.** Generate it once on your computer with `cargo tauri signer generate -w
  ~/.tauri/cedar-updater.key` (with a password), then add the private key's contents as the
  secret `TAURI_SIGNING_PRIVATE_KEY`, the password as `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and
  the public key (the `.pub` file's contents) as the repository **variable**
  `CEDAR_UPDATER_PUBKEY` (Settings → Secrets and variables → Actions → Variables). The release
  builds the public key into the app and signs every update with the private one; the dmg and
  msi jobs fail up front without them. Keep the key safe and never change it: installed apps
  only accept updates signed with it, so a new key means everyone installs the next release by
  hand.
- **Windows signing.** Not set up yet: the MSI and `Cedar.exe` ship unsigned, so SmartScreen
  warns on first run (see [Installing](#windows)). Signing needs an Authenticode certificate or
  Azure Trusted Signing; Tauri signs during `cargo tauri build` once `bundle.windows` in
  `tauri.windows.conf.json` names one.
- **Package visibility.** The first push creates each GHCR package as private, linked to this
  repository. Make `cedar-sandbox`, `cedar-browser` and `cedar-computer` public once (the package's settings →
  Danger Zone → Change visibility), or users' pulls fail with "denied".
- **arm64 runners.** The images job uses `ubuntu-24.04-arm`, which GitHub provides for public
  repositories. For a private repository, replace the matrix with a single `ubuntu-24.04` runner
  and add `docker/setup-qemu-action` (slower, but it works).

## Troubleshooting

### On either platform

| Symptom | What to check |
| --- | --- |
| "Docker is installed but not answering" | The daemon isn't running yet. Start it and click *Check again*. |
| The image download fails with "denied" | The GHCR package is private or this version's images haven't been published yet (see above). You can also build the image yourself and set `sandbox_image` in `config.json`. |
| *List models* fails | The address needs the API path (usually `/v1`). Ollama: `http://127.0.0.1:11434/v1`, LM Studio: `http://127.0.0.1:1234/v1`. A remote server must be reachable from this computer. |
| "Cedar could not register …" | cedar checks the model server itself before keeping the entry, so the server must be running when you save and when the app starts. Start it and click *Save* again; a model registered earlier keeps working meanwhile. |
| *Run a model here with llama.cpp* is greyed out | No GPU here has 12 GB of memory (a Mac: 32 GB in all), or it is an Intel Mac or Windows on Arm. An NVIDIA card is read with `nvidia-smi`, which comes with its driver. Use one of the other two options. |
| "llama.cpp did not find the GPU" | Update the graphics driver, then *Try again*; nothing is downloaded twice. `llama-server.log` and `llama-server --list-devices` in the `llama` folder say what it sees. |
| "llama-server did not answer … within 900s" or it stops while loading | The model did not fit beside what else uses the GPU's memory. Close other programs that use it and *Check again*; `llama-server.log` has the reason. |
| A hosted provider "rejected the API key" | The key is for another provider, was revoked, or has no credit. Create a new one in the provider's console (the link under the list) and click *List models* again. |
| Runs finish instantly with tool calls printed as text | The model or server doesn't do tool calling. Pick a model that does; for vLLM see the [deployment guide](../DEPLOYMENT.md#2-make-sure-vllm-is-ready-for-cedar). |
| "port … is already in use" | Something else listens on 18080 or 13000 (or 18081, llama.cpp's). Change `cedar_port`, `chat_port` or `llama_port` in `config.json`, then *Restart Services*. |
| No notification when a response finishes | Settings → Notifications in the chat should list *Desktop notification* as set up and the default (the app sets that up on its first start, unless another method was already chosen). A response you looked at within a few seconds of it ending isn't announced. |
| iPhone, iPad & Android: "HTTPS is not enabled" or "no tailnet name" | Turn on HTTPS Certificates and MagicDNS in the Tailscale admin console's DNS page, then click *Try again*. |
| The iOS or Android app can't connect | Use the `https://…ts.net` address from the setup page, without a port; check that the phone is logged in to the same tailnet, that the computer is awake, and that `tailscale serve status` on it lists the chat port. The first connection can take a few seconds while Tailscale gets the certificate. |
| Cedar stopped with an error | *Open Logs Folder*; `cedar.log` says why. After three quick crashes the app stops retrying until *Restart Services*. |
| Cedar on another computer: "can't reach …" | The other computer must be on, serving the chat (`tailscale serve status` there lists it), and this computer on the same tailnet. Then *Check again*. With Tailscale not running or turned off on this computer, the page offers *Start Tailscale and connect* instead. |
| Cedar on another computer: "didn't accept the access token" | The server's access token changed. *Disconnect*, then connect again with the new one. |

### macOS

| Symptom | What to check |
| --- | --- |
| "No docker command was found" | Docker Desktop, OrbStack, Colima, or Rancher Desktop isn't installed, or its CLI isn't in `/usr/local/bin`, `/opt/homebrew/bin`, `~/.orbstack/bin`, `~/.rd/bin`, or `/Applications/Docker.app/Contents/Resources/bin`. |
| No notification appears | Allow notifications for Cedar in System Settings → Notifications. |
| Ctrl+Cmd+C does nothing | Settings → Shortcut, in the chat, says whether the shortcut is off or another application has it to itself. Quit that application and come back to the setting, or choose other keys there. |
| iPhone, iPad & Android: "Tailscale is not installed" | Click *Set up Tailscale for me*, or install it from tailscale.com or the Mac App Store. Running it from the menu bar is not enough if the CLI is somewhere else: choose *Install CLI* in Tailscale's settings to put `tailscale` in `/usr/local/bin`. |

### Windows

| Symptom | What to check |
| --- | --- |
| "Windows protected your PC" when installing | The MSI isn't code-signed yet. Choose *More info*, then *Run anyway*. |
| *Set up Docker for me* says virtualization is off | Turn on Intel VT-x, AMD-V or SVM ("Virtualization Technology") in the PC's BIOS or UEFI settings; reach them by pressing the key the PC shows while starting (often F2, F10, or Del) or from Settings → System → Recovery → Advanced startup. On a virtual machine, turn on nested virtualization for it. |
| *Set up Docker for me* failed | The page shows the reason; `docker-setup.log` in the logs folder has the steps that ran. Docker Desktop's own installer log is in `C:\ProgramData\DockerDesktop`. *Try again* reuses a completed download. |
| The UAC prompt never appeared | Windows may have put it behind Cedar: click the flashing shield icon in the taskbar. |
| Docker Desktop asks to update WSL on its first start | `wsl --update` can't always run before the restart that turns WSL on. Click its *Update* button, or run `wsl --update` once. |
| "No docker command was found" | Docker Desktop or Rancher Desktop isn't installed, or its CLI isn't in `C:\Program Files\Docker\Docker\resources\bin`, Rancher Desktop's `resources\resources\win32\bin`, or on `PATH`. If you installed Docker while Cedar was running, quit Cedar and start it again so it sees the new `PATH`. |
| The sandbox image won't start, or Docker says "image operating system "linux" cannot be used on this platform" | Docker Desktop is set to Windows containers. Right-click its tray icon and choose *Switch to Linux containers*; the WSL 2 backend is the default. |
| No notification appears | Allow notifications for Cedar in Settings → System → Notifications, and check that Do Not Disturb is off. Toasts only show for the installed app (from the MSI), not for `cargo tauri dev`. |
| Win+Alt+C does nothing | Settings → Shortcut, in the chat, says whether the shortcut is off, or Windows or another application has it to itself. Quit that application and come back to the setting, or choose other keys there. |
| Cedar's tray icon is missing | Windows may hide it under the ^ arrow in the notification area; drag it onto the taskbar, or turn it on in Settings → Personalization → Taskbar → Other system tray icons. |
| iPhone, iPad & Android: "Tailscale is not installed" | Click *Set up Tailscale for me*, or install it from tailscale.com/download/windows; the app looks for `C:\Program Files\Tailscale\tailscale.exe`. |
| `cedar.exe` or `cedar-chat.exe` still running after Cedar is gone | They stop within a few seconds once Cedar ends, however it ends; if one stays, its log says why. End it in Task Manager and start Cedar again. |
