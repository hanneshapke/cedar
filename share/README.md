# cedar-share

The service behind the website's share page ([docs/landing/share.html](../docs/landing/share.html)):
someone stars Cedar on GitHub or posts about it on X and gets $1 of [Doubleword](https://www.doubleword.ai)
credit as a voucher they claim into their own Doubleword account; they invite up to five friends,
who add up to $5 more, paid in steps, each step another voucher. The website is static (GitHub Pages), so everything that has to be
trusted lives here.

The page never says dollars. It says tokens: the credit divided by the input price of one model
(`SHARE_MODEL_NAME`, `SHARE_MODEL_CENTS_PER_MTOK`), by default Gemma 4 31B, the cheapest realtime
model on Doubleword's list that Cedar suggests, at $0.12 per million input tokens (December
2026). So $1 is "up to 8 million tokens" and all $6 "up to 50 million". It is "up to" because
output tokens ($0.35 per million) and other models cost more; the page's rules say so. If
Doubleword's price changes, change the two settings, and the numbers spelled out in the home
page's banner (`index.share.*` in `docs/landing/i18n/index.js`).

```sh
cedar-share            # serve the API (and re-check every star and post every SHARE_SWEEP_MINUTES)
cedar-share sweep      # one re-check, for a scheduler (with SHARE_SWEEP_MINUTES=0)
```

## How it works

1. **Sign in with GitHub.** An OAuth app that asks for no scopes: it only says who the visitor
   is. The visitor's token is used once, to read their account, and dropped. The session is a
   random token the page keeps and sends as `Authorization: Bearer`; only its hash is stored.
2. **Star or post.** A star is looked up on GitHub (the account's recent stars, else the last
   sweep's list of stargazers). A post is checked without an X API key: X's public oEmbed
   endpoint says whether the post exists and who wrote it, and the post has to link to the share
   page with the account's own code (`share.html?r=<code>`), which is how a post is known to be
   theirs. The post's `t.co` links are resolved by reading where they redirect, never by
   following them.
3. **Credit.** The first star or post *qualifies* the account: one credit. Each payment (the
   person's own dollar, or the friends' credits a step releases) becomes one Doubleword credit
   voucher. The page shows its claim link (`https://app.doubleword.ai/redeem#code=…`); the person
   signs in to Doubleword, or signs up, and the amount lands in their own account. Nobody's
   Doubleword account is created or seen by this service.
4. **Friends.** An account has five places. A friend takes one by signing in through the
   account's link, or the account saves a place by GitHub name. A friend *counts* once they
   qualified and their star or post has stayed up for the hold.
5. **Friends pay in steps** (`SHARE_FRIEND_MILESTONES`, `3,5`): nothing for the first two
   friends who count, $3 at once with the third, $2 more with the fifth. Most inviters stop
   short of a step, which is what makes this cheaper than paying per friend.
6. **The sweep** lists the repository's stargazers and asks X about every post, again and again.
7. **Unclaimed vouchers expire.** A voucher has to be claimed within `SHARE_CLAIM_DAYS` (30).
   The sweep lists the open vouchers: one that has left the list was claimed; one past its date is
   revoked, which refunds it to the organization and returns it to the budget. Doubleword does not
   refund expired vouchers by itself, so this matters. Claimed credit is the person's and is never
   taken back.
8. **Leaving.** `DELETE /v1/me` (*Delete my data* on the page) revokes the account's unclaimed
   vouchers and deletes every row about the account, its place on anyone's list included. Credits still on hold that it would have earned its inviter are cancelled;
   paid ones stay. If Doubleword fails nothing is deleted here, and it can be tried again.

## What stops cheating

| Someone tries to | What happens |
| --- | --- |
| claim twice, or claim for both a star and a post | A credit is a row unique per (account, kind, friend); a voucher is recorded as being issued before Doubleword is asked, and if the answer is lost the sweep finds it by its amount, unique expiry and description and revokes it before issuing again, so a retry never pays twice. $1 per person and $5 for five friends: $6 is the most one account ever gets. |
| make GitHub accounts for the dollar, or as their own "friends" | An account earns (for itself or for whoever invited it) only if it is at least `SHARE_MIN_ACCOUNT_AGE_DAYS` old (30) and has a repository or a follower (`SHARE_MIN_ACTIVITY`). Organizations and bots never do. |
| invite themselves, or two people invite each other | Your own code does nothing for you, and only accounts that have not joined yet can be invited. A friend counts for one person only. |
| name people who starred already (say, from the stargazer list) | A friend named by GitHub name counts only if they star or post *after* being named, or come through the link themselves. |
| claim someone else's post, or one post for several accounts | The post has to carry the claimer's own code. A post, and an X account, serve one GitHub account. |
| star, claim, unstar | Nobody can be stopped from unstarring or deleting a post, so it is made not worth it: a star or post missing for longer than `SHARE_GRACE_HOURS` (24) is gone, and an account with nothing left standing is **revoked** for good. Its unclaimed vouchers are revoked at Doubleword and credits it had not been paid yet are cancelled. Claimed credit cannot be taken back. Starring again does not bring it back. |
| have a "friend" star, collect, then unstar | The inviter is paid only after the friend's star or post has stood for `SHARE_FRIEND_HOLD_HOURS` (72); a friend revoked before that cancels the credit. `SHARE_OWN_HOLD_HOURS` does the same for a person's own dollar (0 by default: it is paid at once). |
| drain the program | `SHARE_BUDGET_CENTS` is the most ever promised (paid and on hold together). After that the page says the round is over. |
| hammer the service, or guess at friends' names | A per-address rate limit, six star/post/friend checks a minute per account, and twenty names per account ever. |
| delete the account, join again, earn again | Deleting keeps a fingerprint (HMAC with `SHARE_SECRET`) of the GitHub account number and of the X name in `departed`: that GitHub account cannot sign in again, and the X name cannot be claimed by anyone. What the account had claimed stays counted against the budget. |
| finish someone else's sign-in | The OAuth state is signed, short-lived and tied to a cookie in the browser that started it. |

What it does **not** stop, so that it is said: a voucher claimed before an account is revoked is
kept (at most the person's own $1 if you keep the friend hold; raise `SHARE_OWN_HOLD_HOURS` to
make even that wait); a friend who unstars *after* the hold costs the
inviter nothing; and an old, real-looking GitHub account bought or borrowed for the purpose
passes the age check. The budget is the backstop for all three.

An outage never revokes anyone: if GitHub's stargazer list cannot be read no star is judged, and
when X gives no clear answer about a post nothing is decided on it.

## Setting it up

1. **GitHub OAuth app** (Settings → Developer settings → OAuth Apps): homepage the share page,
   callback `<SHARE_PUBLIC_URL>/v1/auth/github/callback`. Its id and secret also give the
   service the authenticated rate limit for its public reads.
2. **Doubleword platform key** made while the paying organization is selected, by an owner or
   admin of it: vouchers are issued from the organization's balance. Doubleword holds at most
   $10,000 in unclaimed vouchers, so keep `SHARE_BUDGET_CENTS` under that.
3. Run **one instance** with a disk for the SQLite file (`SHARE_DB`), behind HTTPS.
   [terraform/](terraform/README.md) does this on Google Cloud: a small machine, Caddy for
   HTTPS, daily snapshots, and a step-by-step guide.
4. Put the service's address in [docs/landing/share-config.js](../docs/landing/share-config.js).
   Until then the page explains the program and says it has not started.

| Variable | |
| --- | --- |
| `SHARE_SECRET` | Required, 32+ characters. Signs sign-in states and encrypts the stored voucher codes; changing it makes those unreadable. |
| `SHARE_SITE_URL` | Required. The share page, e.g. `https://hanneshapke.github.io/cedar/share.html`. |
| `SHARE_PUBLIC_URL` | Required. This service as browsers reach it. |
| `SHARE_GITHUB_CLIENT_ID`, `SHARE_GITHUB_CLIENT_SECRET` | Required. |
| `SHARE_DOUBLEWORD_KEY` | Required. The platform key. |
| `SHARE_DOUBLEWORD_URL` | `https://app.doubleword.ai/admin/api/v1` |
| `SHARE_REPO` | `hanneshapke/cedar` |
| `SHARE_DB` | `cedar-share.db` |
| `SHARE_REWARD_CENTS`, `SHARE_MAX_FRIENDS`, `SHARE_BUDGET_CENTS` | 100, 5, 50000 ($500) |
| `SHARE_FRIEND_MILESTONES` | `3,5`. Ascending, ending at `SHARE_MAX_FRIENDS`. `1,2,3,4,5` pays per friend. |
| `SHARE_CLAIM_DAYS` | 30. How long a voucher can be claimed before it is revoked. |
| `SHARE_VOUCHER_DESCRIPTION` | `Thanks for sharing Cedar!` What the voucher says; a `[cedar-share <n>]` tag is added. |
| `SHARE_MODEL_NAME`, `SHARE_MODEL_CENTS_PER_MTOK` | `Gemma 4 31B`, 12. What the page counts tokens in. |
| `SHARE_MIN_ACCOUNT_AGE_DAYS`, `SHARE_MIN_ACTIVITY` | 30, 1 |
| `SHARE_OWN_HOLD_HOURS`, `SHARE_FRIEND_HOLD_HOURS`, `SHARE_GRACE_HOURS` | 0, 72, 24 |
| `SHARE_SWEEP_MINUTES` | 360. 0 turns the built-in loop off. |
| `SHARE_IP_PER_MINUTE` | 60 |
| `SHARE_BIND_ADDR` | `127.0.0.1:8091`; `PORT` is honoured. |

### The Doubleword calls

Written from Doubleword's credit voucher guide and not yet run against the hosted service, so
check them with your platform key before launch (`src/doubleword.rs` is the only file that knows
them):

- `POST /credit-vouchers` `{count: 1, amount: "3.00", description, expires_at}` →
  `{vouchers: [{id, code}]}`. The amount leaves the organization's balance at once; the code is
  shown only this once and is stored encrypted.
- `GET /credit-vouchers?status=open&limit=1000` → `{data: [{id, amount, expires_at, description,
  status}]}`, by the sweep.
- `DELETE /credit-vouchers/{id}` revokes and refunds; `409` means it was claimed already.

Credit is not limited to the model the page names: someone can spend it on a dearer model and get
fewer tokens.

The same goes for X: the oEmbed check is tested against a recorded answer, not against X itself.
GitHub lists at most 40,000 stargazers; past that the sweep refuses to judge stars and needs
another source.

## What is stored

GitHub account id and name, when the account was made, the X name and post id given, who invited
whom, the credits, and each voucher's amount, dates, Doubleword id and code, the code encrypted. No address,
no email, no GitHub token, and nothing from Cedar itself. Besides that, the last sweep's copy of
the public stargazer list (account id and date). Of an account its owner deleted, only the two
fingerprints and the cents it had claimed (`departed`). `SHARE_SECRET` must not change once
accounts have been deleted, or their fingerprints stop matching (and the stored voucher codes stop
decrypting).

## Trying it without any account

`cargo run -p cedar-share --example demo` serves the API with GitHub, X and Doubleword faked in
memory; `examples/demo.rs` says how to point the page at it. `cargo test -p cedar-share` runs the
rules above.
