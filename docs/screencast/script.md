# Cedar: an introduction (script)

Running time 4:30.0. Times are from `timeline.json` of the take in `cedar-intro.mp4`.
Each scene is at least as long as its narration at about 150 words a minute, so the voice fits when each
clip starts with its scene.

| # | Scene | Starts | Ends | Narration |
| --- | --- | ---: | ---: | ---: |
| 1 | Title card | 0:00.4 | 0:09.4 | 19 words, about 8 s |
| 2 | First start | 0:09.4 | 0:22.4 | 29 words, about 12 s |
| 3 | Adding a model | 0:22.4 | 0:50.5 | 65 words, about 27 s |
| 4 | Giving it a task | 0:50.5 | 1:06.9 | 33 words, about 13 s |
| 5 | The plan | 1:06.9 | 1:22.8 | 33 words, about 13 s |
| 6 | Working in a sealed box | 1:22.8 | 1:46.9 | 53 words, about 22 s |
| 7 | The result | 1:46.9 | 2:12.5 | 34 words, about 14 s |
| 8 | Asking first | 2:12.5 | 2:28.0 | 35 words, about 14 s |
| 9 | Memory | 2:28.0 | 2:50.2 | 35 words, about 14 s |
| 10 | A switch for every ability | 2:50.2 | 3:05.1 | 22 words, about 9 s |
| 11 | From conversation to agent | 3:05.1 | 3:37.9 | 42 words, about 17 s |
| 12 | Today | 3:37.9 | 4:17.4 | 68 words, about 28 s |
| 13 | Closing card | 4:17.4 | 4:30.0 | 28 words, about 11 s |

## 1. Title card (0:00.4 to 0:09.4)

**On screen.** Title card: the Cedar mark, "Your own assistant. Runs at home, answers to you."

**Narration.** This is Cedar: an open source assistant that runs on your own computer, and does real work for you.

## 2. First start (0:09.4 to 0:22.4)

**On screen.** Cedar opens for the first time, in the browser's language. "Getting Cedar ready" checks for a model server on this computer; "Found vLLM" shows its one model and Use this model.

**Narration.** The first time you open it, Cedar needs one thing: a model to think with. It looks for one already running on this computer, and here it finds vLLM.

## 3. Adding a model (0:22.4 to 0:50.5)

**On screen.** Use something else: the cards for a model service with a key and a model running somewhere else. Back; Use this model; "Cedar is ready" with the morning briefing: where you are, a tick for every weekday at 7, Brief me now; the pointer passes over them, then Skip, I'll write my own opens the chat.

**Narration.** Cedar isn't tied to one AI company. Choose Use something else, and you can paste a key from a hosted provider, or connect a model running on another computer. The Cedar app for Mac and Windows can also download a model and run it for you with llama.cpp. Here, vLLM is just right. One click, and Cedar is ready, with a morning briefing to start on.

## 4. Giving it a task (0:50.5 to 1:06.9)

**On screen.** Back on the welcome page. household-spending-2026.csv is attached and the request is typed.

**Narration.** Now for a task. I'll attach a year of household spending, and ask Cedar to work out where the money goes, chart it, and write a one-page summary with three ways to save.

## 5. The plan (1:06.9 to 1:22.8)

**On screen.** The request is sent. The plan card appears with five steps; the pointer passes over the steps, a remove button, Add a step, then clicks "Looks good, start".

**Narration.** Cedar doesn't just start. For a bigger task, it shows you its plan first. You can reword a step, remove one, or add your own. When it looks right, tell it to start.

## 6. Working in a sealed box (1:22.8 to 1:46.9)

**On screen.** The status line reads Working. On the right a Python step lands, then the chart card, then the PDF. The plan shows 5/5 done. The Python step is opened: the code and what it printed.

**Narration.** The work happens in a sealed box: a container of its own, with the network off, that can't see the rest of your computer. Cedar runs the numbers in Python, draws the chart, and writes the PDF. Each step stays in the conversation, so you can open it and see exactly what ran.

## 7. The result (1:46.9 to 2:12.5)

**On screen.** The chart card: the pointer moves across the months and the tooltip lists every category. Then the PDF summary scrolls by: the table and the three ways to save. The conversation scrolls to Cedar's answer.

**Narration.** The chart is interactive: point at a month to read every category. The finished summary sits on the right, with the three suggestions, ready to download. And the short version is in the conversation.

## 8. Asking first (2:12.5 to 2:28.0)

**On screen.** A follow-up is typed: delete the original CSV. A "Needs your OK · delete files" card shows the command. Allow once. Cedar reports the file is gone.

**Narration.** Some things Cedar won't do on its own. Ask it to delete a file, and it stops and asks first. Downloads, installs and sending email work the same way. Nothing risky happens without your OK.

## 9. Memory (2:28.0 to 2:50.2)

**On screen.** "Remember that we want to keep our spending under 2,800 euros a month." Cedar notes it. Settings → Memory shows the remembered preference with Pin, Archive and Remove.

**Narration.** Cedar also remembers what you ask it to. Under Settings, Memory, you see everything it has kept about you. Pin it, archive it, or remove it for good. It stays on your own Cedar server.

## 10. A switch for every ability (2:50.2 to 3:05.1)

**On screen.** Settings → Tools. The pointer runs down the switches: web pages, weather, maps, directions; Stocks & markets is switched off.

**Narration.** Every ability has a switch. Reading web pages, weather, maps, directions, stocks. Turn on what Cedar may reach. Everything else stays off.

## 11. From conversation to agent (3:05.1 to 3:37.9)

**On screen.** The "Make an agent from this chat" button. The New agent page with the prompt written from the conversation; it is named "Monthly spending check"; the pointer passes over what can start it; How often is set to Every month; Create agent. The agent's page shows its next run.

**Narration.** And when a conversation did its job, turn it into an agent. Cedar writes the prompt from the conversation. You choose what starts it: a schedule, a change it watches for, new mail, a file arriving. This one will run every month.

## 12. Today (3:37.9 to 4:17.4)

**On screen.** Back to the conversation, New, and the Today link. Today opens on Now: the spending task under Earlier, each turn with its outcome in one line, and the monthly agent under Standing asks. The task is opened: the answer, its files. Back on Today, a sentence is typed, Every… On weekdays at 7:00 is picked, and Make it standing; the new agent appears under Standing asks.

**Narration.** Everything comes together on Today, where Cedar opens. Earlier lists what it did, each with its outcome in a line. Open one, and you get the answer, the files it made and what it remembered, not a transcript. And every ask has a When: now, later, every weekday at seven, or when something changes. Anything but now becomes a standing ask, an agent that runs on its own.

## 13. Closing card (4:17.4 to 4:30.0)

**On screen.** Closing card: the Cedar mark, the tagline, Mac · Windows · Linux · iPhone · Android, github.com/hanneshapke/cedar.

**Narration.** Cedar is free and open source. It runs on Mac, Windows and Linux, with apps for iPhone and Android. Your own assistant. Runs at home, answers to you.
