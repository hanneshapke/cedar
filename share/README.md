# cedar-share

The service behind the website's share page ([docs/landing/share.html](../docs/landing/share.html)):
someone stars Cedar on GitHub or posts about it on X and gets a [Doubleword](https://www.doubleword.ai)
API key with $1 of credit on it; they invite up to five friends, who add up to $5 more to that
same key, paid in steps. The website is static (GitHub Pages), so everything that has to be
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
3. **Credit.** The first star or post *qualifies* the account: one credit. The service creates a
   Doubleword user (`cedar-gh-<github id>`), one API key for it, and a credit transaction. Later
   credits go to the same user, so the same key.
4. **Friends.** An account has five places. A friend takes one by signing in through the
   account's link, or the account saves a place by GitHub name. A friend *counts* once they
   qualified and their star or post has stayed up for the hold.
5. **Friends pay in steps** (`SHARE_FRIEND_MILESTONES`, `3,5`): nothing for the first two
   friends who count, $3 at once with the third, $2 more with the fifth. Most inviters stop
   short of a step, which is what makes this cheaper than paying per friend.
6. **The sweep** lists the repository's stargazers and asks X about every post, again and again.
7. **Unused credit expires.** `SHARE_EXPIRE_DAYS` (30) after an account's last payment, the sweep
   takes back whatever is left on its balance and returns it to the budget. The key stays, and a
   later payment (a step reached) starts the time again.
8. **Leaving.** `DELETE /v1/me` (*Delete my data* on the page) deletes the key and the Doubleword
   user, takes back unused credit, and deletes every row about the account, its place on anyone's
   list included. Credits still on hold that it would have earned its inviter are cancelled;
   paid ones stay. If Doubleword fails nothing is deleted here, and it can be tried again.

## What stops cheating

| Someone tries to | What happens |
| --- | --- |
| claim twice, or claim for both a star and a post | A credit is a row unique per (account, kind, friend); Doubleword's `source_id` is unique too, so a retried grant lands once. $1 per person and $5 for five friends: $6 is the most one account ever gets. |
| make GitHub accounts for the dollar, or as their own "friends" | An account earns (for itself or for whoever invited it) only if it is at least `SHARE_MIN_ACCOUNT_AGE_DAYS` old (30) and has a repository or a follower (`SHARE_MIN_ACTIVITY`). Organizations and bots never do. |
| invite themselves, or two people invite each other | Your own code does nothing for you, and only accounts that have not joined yet can be invited. A friend counts for one person only. |
| name people who starred already (say, from the stargazer list) | A friend named by GitHub name counts only if they star or post *after* being named, or come through the link themselves. |
| claim someone else's post, or one post for several accounts | The post has to carry the claimer's own code. A post, and an X account, serve one GitHub account. |
| star, take the key, unstar | Nobody can be stopped from unstarring or deleting a post, so it is made not worth it: a star or post missing for longer than `SHARE_GRACE_HOURS` (24) is gone, and an account with nothing left standing is **revoked** for good. Its key is deleted at Doubleword, what is left of its credit is removed, and credits it had not been paid yet are cancelled. Starring again does not bring it back. |
| have a "friend" star, collect, then unstar | The inviter is paid only after the friend's star or post has stood for `SHARE_FRIEND_HOLD_HOURS` (72); a friend revoked before that cancels the credit. `SHARE_OWN_HOLD_HOURS` does the same for a person's own dollar (0 by default: it is paid at once). |
| drain the program | `SHARE_BUDGET_CENTS` is the most ever promised (paid and on hold together). After that the page says the round is over. |
| hammer the service, or guess at friends' names | A per-address rate limit, six star/post/friend checks a minute per account, and twenty names per account ever. |
| delete the account, join again, earn again | Deleting keeps a fingerprint (HMAC with `SHARE_SECRET`) of the GitHub account number and of the X name in `departed`: that GitHub account cannot sign in again, and the X name cannot be claimed by anyone. What the account had spent stays counted against the budget. |
| finish someone else's sign-in | The OAuth state is signed, short-lived and tied to a cookie in the browser that started it. |

What it does **not** stop, so that it is said: credit spent before a key is revoked is spent (at
most the person's own $1 if you keep the holds); a friend who unstars *after* the hold costs the
inviter nothing; and an old, real-looking GitHub account bought or borrowed for the purpose
passes the age check. The budget is the backstop for all three.

An outage never revokes anyone: if GitHub's stargazer list cannot be read no star is judged, and
when X gives no clear answer about a post nothing is decided on it.

## Setting it up

1. **GitHub OAuth app** (Settings → Developer settings → OAuth Apps): homepage the share page,
   callback `<SHARE_PUBLIC_URL>/v1/auth/github/callback`. Its id and secret also give the
   service the authenticated rate limit for its public reads.
2. **Doubleword platform key** that may create users, API keys and credit transactions.
3. Run **one instance** with a disk for the SQLite file (`SHARE_DB`), behind HTTPS.
   [terraform/](terraform/README.md) does this on Google Cloud: a small machine, Caddy for
   HTTPS, daily snapshots, and a step-by-step guide.
4. Put the service's address in [docs/landing/share-config.js](../docs/landing/share-config.js).
   Until then the page explains the program and says it has not started.

| Variable | |
| --- | --- |
| `SHARE_SECRET` | Required, 32+ characters. Signs sign-in states and encrypts the stored API keys; changing it makes those unreadable. |
| `SHARE_SITE_URL` | Required. The share page, e.g. `https://hanneshapke.github.io/cedar/share.html`. |
| `SHARE_PUBLIC_URL` | Required. This service as browsers reach it. |
| `SHARE_GITHUB_CLIENT_ID`, `SHARE_GITHUB_CLIENT_SECRET` | Required. |
| `SHARE_DOUBLEWORD_KEY` | Required. The platform key. |
| `SHARE_DOUBLEWORD_URL` | `https://app.doubleword.ai/admin/api/v1` |
| `SHARE_DOUBLEWORD_EMAIL_DOMAIN` | `share.cedar.invalid`. Doubleword users need an address; theirs is `gh-<id>@<domain>`. Nobody's real address is asked for. |
| `SHARE_REPO` | `hanneshapke/cedar` |
| `SHARE_DB` | `cedar-share.db` |
| `SHARE_REWARD_CENTS`, `SHARE_MAX_FRIENDS`, `SHARE_BUDGET_CENTS` | 100, 5, 50000 ($500) |
| `SHARE_FRIEND_MILESTONES` | `3,5`. Ascending, ending at `SHARE_MAX_FRIENDS`. `1,2,3,4,5` pays per friend. |
| `SHARE_EXPIRE_DAYS` | 30. 0: unused credit is never taken back. |
| `SHARE_MODEL_NAME`, `SHARE_MODEL_CENTS_PER_MTOK` | `Gemma 4 31B`, 12. What the page counts tokens in. |
| `SHARE_MIN_ACCOUNT_AGE_DAYS`, `SHARE_MIN_ACTIVITY` | 30, 1 |
| `SHARE_OWN_HOLD_HOURS`, `SHARE_FRIEND_HOLD_HOURS`, `SHARE_GRACE_HOURS` | 0, 72, 24 |
| `SHARE_SWEEP_MINUTES` | 360. 0 turns the built-in loop off. |
| `SHARE_IP_PER_MINUTE` | 60 |
| `SHARE_BIND_ADDR` | `127.0.0.1:8091`; `PORT` is honoured. |

### The Doubleword calls

Written against the Control Layer's management API as its source (`dwctl`) defines it, and not
yet run against the hosted service, so check them with your platform key before launch
(`src/doubleword.rs` is the only file that knows them):

- `POST /users` `{username, email, display_name, roles: ["StandardUser"]}`
- `POST /users/{id}/api-keys` `{name, description, purpose: "realtime"}` → `{id, key}`
- `POST /transactions` `{user_id, transaction_type: "admin_grant", amount: "1.00", source_id}`
- on expiry and revocation: `GET /transactions?user_id=&limit=1` for the balance and an
  `admin_removal` of what is left; on revocation also `DELETE /users/{id}/api-keys/{key_id}`.
- when someone deletes their account: the key, the balance as above, then `DELETE /users/{id}`
  (Doubleword keeps the user's row, with its name and email scrubbed).

The key is not limited to the model the page names: someone can spend the credit on a dearer
model and get fewer tokens. If Doubleword lets a key be limited to one model, that belongs here.

The same goes for X: the oEmbed check is tested against a recorded answer, not against X itself.
GitHub lists at most 40,000 stargazers; past that the sweep refuses to judge stars and needs
another source.

## What is stored

GitHub account id and name, when the account was made, the X name and post id given, who invited
whom, the credits, the Doubleword user and key ids, and the key itself, encrypted. No address,
no email, no GitHub token, and nothing from Cedar itself. Besides that, the last sweep's copy of
the public stargazer list (account id and date). Of an account its owner deleted, only the two
fingerprints and the cents it had spent (`departed`). `SHARE_SECRET` must not change once
accounts have been deleted, or their fingerprints stop matching (and the stored keys stop
decrypting).

## Trying it without any account

`cargo run -p cedar-share --example demo` serves the API with GitHub, X and Doubleword faked in
memory; `examples/demo.rs` says how to point the page at it. `cargo test -p cedar-share` runs the
rules above.
