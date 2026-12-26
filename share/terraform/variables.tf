variable "project" {
  type        = string
  description = "The Google Cloud project id."
}

variable "region" {
  type        = string
  default     = "europe-west1"
  description = "Where the machine, its disk and the image registry live. (An e2-micro is in Google's free tier only in us-west1, us-central1 and us-east1.)"
}

variable "zone" {
  type        = string
  default     = "europe-west1-b"
  description = "The zone in that region."
}

variable "machine_type" {
  type        = string
  default     = "e2-micro"
  description = "The service and Caddy together need well under 1 GB."
}

variable "domain" {
  type        = string
  description = "The hostname the service answers on, e.g. share.example.org. Point its A record at the `ip` output; Caddy gets the certificate."
}

variable "image" {
  type        = string
  description = "The cedar-share image to run, e.g. europe-west1-docker.pkg.dev/<project>/cedar-share/cedar-share:0.14.1."
}

variable "site_url" {
  type        = string
  default     = "https://hanneshapke.github.io/cedar/share.html"
  description = "Where the share page is (SHARE_SITE_URL)."
}

variable "repo" {
  type        = string
  default     = "hanneshapke/cedar"
  description = "The repository to star (SHARE_REPO)."
}

variable "github_client_id" {
  type        = string
  description = "The GitHub OAuth app's client id. Its secret is not a variable: add it to the share-github-client-secret secret (README.md)."
}

variable "budget_cents" {
  type        = number
  default     = 500
  description = "The most the program ever gives (SHARE_BUDGET_CENTS). Start small, raise it once the real services have been seen to work."
}

variable "settings" {
  type        = map(string)
  default     = {}
  description = "Any other SHARE_* setting from share/README.md, e.g. { SHARE_FRIEND_HOLD_HOURS = \"72\" }. Not for secrets."
}

variable "caddy_image" {
  type        = string
  default     = "caddy:2"
  description = "The Caddy image that terminates HTTPS."
}

variable "snapshot_days" {
  type        = number
  default     = 14
  description = "How many daily snapshots of the data disk are kept."
}
