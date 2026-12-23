# Privacy Policy

_Last updated: December 22, 2026_

**cedar does not collect any data. Period.**

This applies to the cedar server and to every cedar app: iOS, Android, desktop and the web chat.

The one place where we do keep data about people is not part of cedar: the share program on cedar's website, which you join only by signing in there. It is described below, under *The share program on the website*.

## What that means

- We don't collect, store, sell or share any personal data.
- There are no analytics, no telemetry, no crash reporting, no ads and no tracking of any kind.
- There are no accounts with us, and there is no cedar cloud service. We don't run any servers that your data passes through.

## Where your data goes

cedar is self-hosted. The apps talk only to the cedar server **you** run and pair them with. Your conversations, runs, files and settings stay on that server and on your own devices. We never see them.

To find out whether a newer version is out, the Mac and Windows app and the web chat ask GitHub, where cedar's releases are published, every few hours. The request carries the installed version and nothing about you or your conversations; GitHub sees it like any visit to a public page. The setup page (desktop) or `CHAT_UPDATE_CHECK=off` (chat server) turns it off.

Only when you click *Set up Docker for me* or *Set up Tailscale for me*, the Mac and Windows app downloads that program's installer from its maker (Docker Desktop from desktop.docker.com, Tailscale from pkgs.tailscale.com) and installs it. Like any download, the request carries nothing about you or your conversations. `scripts/cedar-stack.sh` does the same on Linux (get.docker.com, tailscale.com) when you answer yes. Docker and Tailscale are then governed by their own privacy policies.

Speech is written down only once someone chooses, in Settings, where. *On this computer* downloads the program and the model that write speech down (sherpa-onnx from PyPI, Parakeet from Hugging Face); like any download, the request carries nothing about you or your conversations. What you dictate, and any recording you attach for the agent to write down, is then written down on your own cedar server, and none leaves it. *A provider* is a company you name and have an account with: cedar then sends that provider the sound of what you dictate and of the recordings the agent writes down, and nothing else, not the rest of your conversation, your files or your memory. What the provider does with the sound is governed by its own privacy policy, not by us. Private chats have no microphone, and the agent writes no recordings down in them, while a provider is chosen. Dictated recordings are deleted as soon as they are written down.

Text is read aloud only once someone chooses, in Settings, where. *On this computer* downloads the program and the model that do it (sherpa-onnx from PyPI, Supertonic 3 from Hugging Face), again a download that carries nothing about you; the text and the sound then stay on your cedar server. *A provider* is a company you name and have an account with: when the agent has a text read aloud, or you have an answer read to you, cedar sends that provider the text to be read, and nothing else, not the rest of your conversation, your files or your memory. What the provider does with the text is governed by its own privacy policy, not by us. Private chats read nothing aloud while a provider is chosen.

Pictures are made only once someone chooses, in Settings, where. *On this computer* downloads the program and the model that make them (stable-diffusion.cpp from GitHub, Z-Image Turbo from Hugging Face), again a download that carries nothing about you; the descriptions and the pictures then stay on your cedar server. *A provider* is a company you name and have an account with: when the agent makes a picture, cedar sends that provider the description of the picture, and nothing else, not your conversation, your files or your memory. What the provider does with the description is governed by its own privacy policy, not by us. Private chats make no pictures while a provider is chosen.

Anything you choose to connect cedar to (for example your LLM server, or a third-party tool you install from the community registry) is governed by that service's own privacy policy, not by us.

You can see what that comes to. Your cedar server keeps a list of every request it sends to a service outside itself for you: which tool sent it, to which service, what was sent and what came back. Settings → External requests shows it in the web chat, the Mac and Windows app and the iPhone and Android apps, and switches off a tool you don't want sending. Passwords and keys are left out of the list, long content is cut short, entries are deleted after 30 days, and you can clear it at any time. The list stays on your server like everything else. It does not include requests to the computer cedar runs on (a model running there), or what code the agent runs in its sandbox or pages open in its browser load on their own.

## Memory

cedar can remember facts about you across conversations, such as your name, your preferences or a project you're working on, so you don't have to repeat them. **You stay in control of your memory, and it is never shared with a third party.**

- Your memory is stored only in the database of the cedar server **you** run. We never see it, and cedar never sends it to us or to anyone else.
- The only place it goes is the LLM server you configured, as part of each request, like the rest of your conversation. If that is a hosted model provider rather than your own server, its privacy policy applies to what it receives.
- cedar keeps facts, preferences and standing instructions you stated, each with the words of yours it was taken from, a note on what each conversation was about, ways of working that went well, and a short profile of you. A fact is kept only when it quotes your own words from the conversation, never something a tool, a web page, an email or a document said, and text that looks like a password, a key or a card, account or government number is refused.
- You can see all of it, the conversation each item came from, when it was last used and how it changed over time, and edit, pin, archive or delete one item or everything at any time in Settings → Memory (web chat and desktop; the iOS and Android apps list and delete) or through cedar's API (`/v1/memory`). A run's trace says exactly which memories it was shown.
- A deleted memory is removed from the database right away, with its history, and is not used again, starting with your very next message. An archived one leaves every prompt and stays until you delete it.
- You can turn memory off under Settings → Tools → Memory, and whoever runs the server can turn it off altogether (`MEMORY=off`).

## Contributing a conversation (opt-in)

cedar can let you *give* one conversation to a shared corpus used to train open-weight agent models. This is a proposal in progress (see `docs/design/contributions.md`); what exists today is described here so the first sentence of this policy stays true as it is built.

- **Nothing is sent unless you send it.** Your cedar-chat server knows one corpus, the project's own, unless whoever runs it named another or turned the feature off (`CHAT_CONTRIBUTIONS_URL`); knowing it sends nothing. You choose, once, in Settings → Contribute, whether to contribute at all, a license and whether to use a random pseudonym. After that, every contribution is one conversation, chosen by you, after a page that shows exactly what will leave your server. There is no "share everything" switch, no background collection, and no reminders.
- **What a contribution contains.** Your prompts, the agent's replies and tool calls, the system prompt and tool definitions it ran with, how the run ended, and the outcome you reported. Before you see it, cedar-chat removes attachments' contents and names, your memory list, run and key identifiers, timestamps (keeping the day), and your region (keeping the language), and replaces emails, phone and account numbers, IP addresses, keys and home-directory names with made-up stand-ins of the same shape (an address at example.com, a 555 number, a documentation IP address, an invented name), the same stand-in for the same value within that conversation and never derived from the value. The contribution lists which values are stand-ins. Conversations that used your Gmail or Calendar, or a health tool, cannot be contributed at all.
- **Redaction is best effort.** The scan catches what has a shape. A fact stated in your own words is not caught; the review page is where you read for that, and it lets you redact more and restore what the scan got wrong.
- **No identity.** A contribution carries no account, email, key, device or address of yours. Its pseudonym, if you chose one, is a random id generated on your server that you can rotate or drop. The corpus operator sees the connection like any web server does and commits in its own policy not to keep request logs.
- **You can withdraw.** Your server keeps a receipt for each contribution, with a token only it knows, and Settings → Contribute lets you withdraw one. A withdrawn contribution is deleted from the corpus's intake and left out of every later release; a release already published is an immutable snapshot and cannot be recalled from people who downloaded it.
- **Licensing.** You license what you wrote under the license you chose (CC0 or CC BY 4.0). The agent's replies are the output of the model your server ran; the corpus publishes only models whose terms allow it.

## The share program on the website (opt-in)

cedar's website has a page where you can star cedar on GitHub or post about it, get inference credit at Doubleword (a model provider) for it, and invite friends. It is separate from cedar itself: the cedar server and the apps never contact it, and nothing from your conversations ever reaches it. It keeps data only about people who sign in on that page and the friends they name, and, to check stars, a copy of GitHub's public list of who starred cedar (account number and date), replaced at every check.

- **What it stores about you.** The number and name of your GitHub account, the date it was created, and whether it was old and used enough to take part (its repositories and followers are counted once for that and the counts are not kept). If you give it a post: your name on X and the post's number. Whether your star and your post are still there. Who invited you and whom you invited, the credits you were given, and the claim links made for them, encrypted until they are claimed or taken back.
- **Friends you name.** If you save a place for a friend by their GitHub name, the number and name of their GitHub account are stored with yours before they have joined. Taking them off your list deletes that.
- **What it does not store.** No email address and no password. No access to your GitHub account: signing in asks GitHub for no permissions, and the token GitHub issues is used once, to read who you are, and then discarded. No IP addresses and no log of requests; the limit on requests per address is counted in memory, for a minute.
- **In your browser.** The page keeps your session, and until you sign in the code of the person whose link brought you, in your browser's storage for the site. Signing in sets one cookie for ten minutes. There are no analytics and no tracking.
- **Who else is involved.** GitHub, to sign you in and to see whether your star is there, which is public. X, which is asked about the post you gave, as anyone could ask. Doubleword, which makes a voucher for each credit you earn; no account is made for you there and nothing about you is sent to it. You claim a voucher with a link into your own Doubleword account, under Doubleword's privacy policy, and what you do with the credit is not seen by us. The service itself runs on a server the project rents from Google Cloud. Nothing is sold, and nothing is shared beyond this.
- **How long, and how to leave.** The record is kept while the program runs. You can delete it at any time on the share page, with *Delete my data*: links you have not claimed are taken back, credit you have claimed stays in your Doubleword account, and everything above goes, your place on anyone's list included. Kept are two fingerprints, made with a secret key from your GitHub account number and from your X name, which do not contain either, and the amount you had claimed: they stop the same accounts from earning again and keep the budget right. That GitHub account cannot join again. If you can no longer sign in, open an issue at the address under Contact, or reach the maintainer through their GitHub profile.

## Device permissions

The apps ask for a few permissions, used only on your device and only for the following:

- **Camera** – to scan the QR code that pairs the app with your cedar server, and to take a photo when you choose *Take Photo* to attach one to a message. The scanner's images are never stored or sent anywhere; a photo you take goes only to your own cedar server, with the message, and is not saved to your photo library.
- **Local network / internet** – to reach your own cedar server.
- **Microphone** (Mac and Windows app, web chat) – only if voice input is turned on and you press the microphone button, to record what you dictate. The recording goes to your own cedar server, and to the speech provider if one was chosen in Settings, piece by piece while you speak and once as a whole when you stop, and is deleted once it is written down.
- **Notifications** (Android) – to tell you when a run finishes.

## Children

Because we collect no data, we collect no data from children either. The share program needs a GitHub account, which GitHub gives only to people aged 13 and over.

## Changes

If this policy ever changes, the update will be published in this file in the repository.

## Contact

Questions? Open an issue at https://github.com/hanneshapke/cedar/issues.
