# Deploying cedar-share on Google Cloud

One small machine with a disk of its own. cedar-share keeps everything in one SQLite file and
must run as exactly one instance ([share/README.md](../README.md)), so it does not go on Cloud
Run, where cedar-contrib runs: an instance there has no disk that outlives it.

| File | |
| --- | --- |
| `main.tf` | The machine (Container-Optimized OS, `e2-micro`), its fixed address and firewall, its data disk with daily snapshots, the image registry, and three secrets. |
| `cloud-init.yaml.tftpl` | What the machine does at boot: mounts the data disk and starts two containers, cedar-share and Caddy. |
| `Caddyfile` | HTTPS in front of the service. Caddy gets and renews the certificate itself. No access log. |
| `variables.tf`, `terraform.tfvars.example` | The settings. |

What ends up where:

- **On the data disk** (`/mnt/disks/share-data`, kept when the machine is replaced, snapshotted
  daily for 14 days): `db/cedar-share.db`, and Caddy's certificates.
- **In Secret Manager**: `share-secret` (made by Terraform; signs sign-ins and encrypts the
  stored voucher codes), `share-github-client-secret` and `share-doubleword-key` (you add their
  values by hand, so they are never in a file or in the Terraform state).
- **In the machine's metadata**: the image to run and every setting that is not a secret.

## Before you start

- A Google Cloud project with billing, and `gcloud`, `terraform` (1.6 or newer) and `docker` on
  your computer. `gcloud auth login` and `gcloud auth application-default login`.
- A hostname you can set a DNS record for, e.g. `share.example.org`.
- The Doubleword platform key, made at Doubleword while the paying organization is selected
  (only its owners and admins can issue vouchers; a key made under your personal account
  cannot). Vouchers are paid from that organization's balance, so it needs at least
  `budget_cents` on it, and Doubleword holds at most $10,000 in unclaimed vouchers.

## First deployment

All commands from the repository root unless they say otherwise.

**1. Settings.**

```sh
cd share/terraform
cp terraform.tfvars.example terraform.tfvars    # ignored by git
```

(To test from a local copy of the page first, start from `local-test.tfvars.example` instead: it
points the service at `http://localhost:8000/share.html` and speeds up its clocks.)

Set `project`, `domain` and `image` (the version you are about to build, at
`<region>-docker.pkg.dev/<project>/cedar-share/cedar-share:<version>`). Leave `github_client_id`
as a placeholder for now and `budget_cents` at 500.

**2. The registry, the address and the places for the secrets.** Not the machine yet: it has no
image to run.

```sh
terraform init
terraform apply \
  -target=google_artifact_registry_repository.images \
  -target=google_compute_address.ip \
  -target=google_secret_manager_secret_version.share_secret \
  -target=google_secret_manager_secret.secrets
terraform output
```

**3. DNS.** Point an A record for the domain at the `ip` output. Caddy can only get a
certificate once the name resolves here.

**4. The GitHub OAuth app.** On GitHub: Settings → Developer settings → OAuth Apps → New.
Homepage: the share page. Authorization callback URL: the `github_callback` output
(`https://<domain>/v1/auth/github/callback`). Put the client id in `terraform.tfvars`, and
generate a client secret for the next step.

**5. The two secrets.** Each command reads the value from your keyboard; end with Enter, then
Ctrl-D. Nothing is echoed into your shell history.

```sh
gcloud secrets versions add share-github-client-secret --project <project> --data-file=-
gcloud secrets versions add share-doubleword-key       --project <project> --data-file=-
```

A trailing newline is fine; anything else you type becomes part of the secret.

**6. The image.** From the repository root:

```sh
gcloud auth configure-docker <region>-docker.pkg.dev
docker build --platform linux/amd64 -f share/Dockerfile -t <image> .
docker push <image>
```

**7. Everything else.**

```sh
cd share/terraform
terraform apply
```

**8. Check it.** The machine needs a minute or two to boot, pull and get its certificate.

```sh
curl https://<domain>/healthz          # ok
curl https://<domain>/v1/campaign      # the program's numbers
```

If that does not answer, look at the machine ([When something is wrong](#when-something-is-wrong)).

**9. Try the whole thing with real accounts, before anyone else can.** The Doubleword, X and
GitHub calls have only been run against stand-ins (share/README.md), so this is their first
real run. Open the share page from a checkout with the service's address set:

```sh
# docs/landing/share-config.js, not committed yet:  window.CEDAR_SHARE_API = 'https://<domain>';
python3 -m http.server 8000 -d docs/landing
```

For this test only, the service has to accept that origin: put
`settings = { SHARE_SITE_URL = "http://localhost:8000/share.html" }` in `terraform.tfvars`,
apply and restart ([Changing a setting](#changing-a-setting)). Then at
http://localhost:8000/share.html:

1. Sign in with GitHub. You come back signed in.
2. Star the repository, press the check. A claim link appears; at Doubleword the organization
   has an open $1 voucher described `Thanks for sharing Cedar! [cedar-share 1]`.
3. Open the link, sign in to Doubleword (with an account that is not in the paying organization,
   to see it as a visitor would), and claim. Within one sweep the page shows it as claimed.
4. Post on X with your link, paste the post's address. It counts. (This is the check that X
   answers from a data-centre address.)
5. Unstar and delete the post. To see the revocation without waiting a day, put
   `SHARE_GRACE_HOURS = "0"` and `SHARE_SWEEP_MINUTES = "1"` in `settings`, apply and restart:
   within two or three minutes the page says your credit was stopped. A voucher you had not
   claimed is now revoked at Doubleword and its amount back on the organization; one you had
   claimed stays yours. (Don't run `cedar-share sweep` by hand beside the
   running service: only one process may work on the database.)

Take the `SHARE_SITE_URL`, `SHARE_GRACE_HOURS` and `SHARE_SWEEP_MINUTES` overrides out again,
apply, restart. The account you tested with stays revoked; use another one later, or start
from an empty database (stop the service, delete `/mnt/disks/share-data/db/cedar-share.db*`,
start it).

**10. Open it.** Raise `budget_cents`, apply, restart. Then commit `docs/landing/share-config.js`
with the service's address (the `url` output). When that reaches `main`, the page stops saying
the program has not started.

## A new version

```sh
docker build --platform linux/amd64 -f share/Dockerfile -t <new image> . && docker push <new image>
# terraform.tfvars: image = "<new image>"
cd share/terraform && terraform apply
gcloud compute ssh cedar-share --zone <zone> --tunnel-through-iap -- sudo systemctl restart cedar-share
```

The apply only changes the machine's metadata; the restart is what pulls and runs the new
image. People are signed out of nothing: sessions are in the database.

## Changing a setting

`budget_cents`, or anything in `settings` (every `SHARE_*` variable of share/README.md):
change `terraform.tfvars`, `terraform apply`, then the same restart as above. A changed
`domain` or `Caddyfile` changes the boot configuration, which the machine reads when it boots:
`gcloud compute instances reset cedar-share --zone <zone>` after the apply.

A new Doubleword key or GitHub client secret: `gcloud secrets versions add …` as in step 5, then
restart. **Never** add a version to `share-secret`.

## When something is wrong

```sh
gcloud compute ssh cedar-share --zone <zone> --tunnel-through-iap     # the `ssh` output
sudo systemctl status share-setup cedar-share share-caddy
sudo journalctl -u cedar-share -n 100        # also in Cloud Logging
sudo journalctl -u share-caddy -n 100
```

- **cedar-share restarts every 15 seconds**: its log says which setting or secret is missing.
  A secret without a value (step 5) shows as a failed start before any log line of the service.
- **No certificate**: the A record does not point at the machine yet, or ports 80 and 443 are
  not reaching it. Caddy keeps trying.
- **Sign-in comes back with an error**: the OAuth app's callback URL is not exactly the
  `github_callback` output, or the client secret is wrong.
- **The page says it cannot reach the service**: `SHARE_SITE_URL` (`site_url`) is not where the
  page is actually served from, so the browser refuses the answer.

The service's own log has errors and sweep summaries, never a request or an address.

## Backups and restoring

The data disk is snapshotted every night and 14 snapshots are kept. To go back to one: stop the
machine, create a disk from the snapshot, swap it in for `cedar-share-data` (same name, same
zone), start the machine.

A restore loses what happened after the snapshot, and that needs care. People who joined since
are unknown again and can claim a second time. And vouchers issued after the snapshot are unknown to it: they stay open at Doubleword, their
people still have the links, and the service will issue those payments again. After a restore,
list the open vouchers at Doubleword and revoke those whose `[cedar-share <number>]` is higher
than the highest voucher number in the database; any claimed since are paid twice, which only
the budget absorbs.

`terraform destroy` stops at the data disk on purpose (`prevent_destroy`): it is the record of
who was paid.

## What it costs

An `e2-micro` with two 10 GB standard disks, a fixed address and the snapshots is a few dollars
a month in `europe-west1`. In `us-west1`, `us-central1` or `us-east1` the machine and 30 GB of
disk fall under Google's free tier; set `region` and `zone` if that matters more than where the
data sits.

## What was checked

`terraform validate` and `caddy validate` pass, and the boot configuration renders to valid
YAML with scripts that parse. It has not been applied to a real project, so expect the first
`terraform apply` and the first boot to be where anything missed shows up.
