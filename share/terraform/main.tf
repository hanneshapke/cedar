# cedar-share on Google Cloud: one small machine with a disk of its own, because the service
# keeps everything in one SQLite file and must run as exactly one instance (share/README.md).
# Cloud Run, where cedar-contrib runs, has no disk that outlives an instance.
#
# The machine runs Container-Optimized OS with two containers: cedar-share, and Caddy in front
# of it for HTTPS (Caddyfile). Its data disk holds the SQLite file and Caddy's certificates and
# is snapshotted every day. Secrets live in Secret Manager and are read at start. See README.md.

terraform {
  required_version = ">= 1.6"
  required_providers {
    google = { source = "hashicorp/google", version = "~> 6.0" }
    random = { source = "hashicorp/random", version = "~> 3.0" }
  }
}

provider "google" {
  project = var.project
  region  = var.region
  zone    = var.zone
}

resource "google_project_service" "apis" {
  for_each           = toset(["compute.googleapis.com", "secretmanager.googleapis.com", "artifactregistry.googleapis.com", "logging.googleapis.com", "iap.googleapis.com"])
  service            = each.value
  disable_on_destroy = false
}

# -- the image registry ----------------------------------------------------------------------

resource "google_artifact_registry_repository" "images" {
  repository_id = "cedar-share"
  location      = var.region
  format        = "DOCKER"
  description   = "cedar-share images"
  depends_on    = [google_project_service.apis]
}

# -- the machine's identity: pull its image, read its three secrets, write logs ----------------

resource "google_service_account" "vm" {
  account_id   = "cedar-share"
  display_name = "cedar-share machine"
}

resource "google_artifact_registry_repository_iam_member" "vm_pulls" {
  repository = google_artifact_registry_repository.images.name
  location   = google_artifact_registry_repository.images.location
  role       = "roles/artifactregistry.reader"
  member     = "serviceAccount:${google_service_account.vm.email}"
}

resource "google_project_iam_member" "vm_logs" {
  project = var.project
  role    = "roles/logging.logWriter"
  member  = "serviceAccount:${google_service_account.vm.email}"
}

# -- the secrets -------------------------------------------------------------------------------
#
# share-secret signs sign-in states and encrypts the stored voucher codes. It is made here, once,
# and must never change: with another value the stored codes cannot be read.
#
# The GitHub OAuth app's secret and the Doubleword platform key are only given a place here.
# Their values are added by hand (README.md), so they are never in a variables file or in the
# Terraform state.

resource "random_password" "share_secret" {
  length  = 48
  special = false
}

resource "google_secret_manager_secret" "secrets" {
  for_each  = toset(["share-secret", "share-github-client-secret", "share-doubleword-key"])
  secret_id = each.value
  replication {
    auto {}
  }
  depends_on = [google_project_service.apis]
}

resource "google_secret_manager_secret_version" "share_secret" {
  secret      = google_secret_manager_secret.secrets["share-secret"].id
  secret_data = random_password.share_secret.result
}

resource "google_secret_manager_secret_iam_member" "vm_reads" {
  for_each  = google_secret_manager_secret.secrets
  secret_id = each.value.id
  role      = "roles/secretmanager.secretAccessor"
  member    = "serviceAccount:${google_service_account.vm.email}"
}

# -- the network: a fixed address, the web ports for everyone, SSH only through IAP ------------

resource "google_compute_address" "ip" {
  name       = "cedar-share"
  region     = var.region
  depends_on = [google_project_service.apis]
}

resource "google_compute_firewall" "web" {
  name          = "cedar-share-web"
  network       = "default"
  source_ranges = ["0.0.0.0/0"]
  target_tags   = ["cedar-share"]
  allow {
    protocol = "tcp"
    ports    = ["80", "443"]
  }
  depends_on = [google_project_service.apis]
}

resource "google_compute_firewall" "ssh" {
  name    = "cedar-share-ssh-iap"
  network = "default"
  # Identity-Aware Proxy's range: `gcloud compute ssh --tunnel-through-iap`.
  source_ranges = ["35.235.240.0/20"]
  target_tags   = ["cedar-share"]
  allow {
    protocol = "tcp"
    ports    = ["22"]
  }
  depends_on = [google_project_service.apis]
}

# -- the data disk: the SQLite file and Caddy's certificates, snapshotted daily -----------------

resource "google_compute_disk" "data" {
  name = "cedar-share-data"
  type = "pd-standard"
  size = 10
  zone = var.zone
  lifecycle {
    # The ledger of who was paid. Losing it lets everyone claim again.
    prevent_destroy = true
  }
  depends_on = [google_project_service.apis]
}

resource "google_compute_resource_policy" "daily" {
  name   = "cedar-share-daily"
  region = var.region
  snapshot_schedule_policy {
    schedule {
      daily_schedule {
        days_in_cycle = 1
        start_time    = "03:00"
      }
    }
    retention_policy {
      max_retention_days    = var.snapshot_days
      on_source_disk_delete = "KEEP_AUTO_SNAPSHOTS"
    }
  }
  depends_on = [google_project_service.apis]
}

resource "google_compute_disk_resource_policy_attachment" "daily" {
  name = google_compute_resource_policy.daily.name
  disk = google_compute_disk.data.name
  zone = var.zone
}

# -- the machine ---------------------------------------------------------------------------------

locals {
  # Everything the service is told that is not a secret. start.sh reads it from the machine's
  # metadata each time the service starts, so a change here needs a restart, not a new machine.
  env = merge({
    SHARE_BIND_ADDR        = "0.0.0.0:8091"
    SHARE_DB               = "/data/cedar-share.db"
    SHARE_SITE_URL         = var.site_url
    SHARE_PUBLIC_URL       = "https://${var.domain}"
    SHARE_REPO             = var.repo
    SHARE_GITHUB_CLIENT_ID = var.github_client_id
    SHARE_BUDGET_CENTS     = tostring(var.budget_cents)
  }, var.settings)
}

data "google_compute_image" "cos" {
  family  = "cos-stable"
  project = "cos-cloud"
}

resource "google_compute_instance" "vm" {
  name         = "cedar-share"
  machine_type = var.machine_type
  zone         = var.zone
  tags         = ["cedar-share"]

  boot_disk {
    initialize_params {
      image = data.google_compute_image.cos.self_link
      size  = 10
      type  = "pd-standard"
    }
  }

  attached_disk {
    source      = google_compute_disk.data.id
    device_name = "share-data"
  }

  network_interface {
    network = "default"
    access_config {
      nat_ip = google_compute_address.ip.address
    }
  }

  service_account {
    email  = google_service_account.vm.email
    scopes = ["cloud-platform"]
  }

  shielded_instance_config {
    enable_secure_boot = true
  }

  metadata = {
    user-data = templatefile("${path.module}/cloud-init.yaml.tftpl", {
      caddyfile   = file("${path.module}/Caddyfile")
      domain      = var.domain
      caddy_image = var.caddy_image
    })
    share-image            = var.image
    share-env              = join("\n", [for k, v in local.env : "${k}=${v}"])
    enable-oslogin         = "TRUE"
    google-logging-enabled = "true"
  }

  # A newer OS image is taken when the machine is next replaced on purpose, not on every apply.
  lifecycle {
    ignore_changes = [boot_disk[0].initialize_params[0].image]
  }

  allow_stopping_for_update = true
  depends_on                = [google_secret_manager_secret_iam_member.vm_reads, google_artifact_registry_repository_iam_member.vm_pulls]
}
