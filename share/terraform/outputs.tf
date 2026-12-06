output "ip" {
  value       = google_compute_address.ip.address
  description = "Point the domain's A record here."
}

output "url" {
  value       = "https://${var.domain}"
  description = "What docs/landing/share-config.js names as window.CEDAR_SHARE_API."
}

output "github_callback" {
  value       = "https://${var.domain}/v1/auth/github/callback"
  description = "The GitHub OAuth app's authorization callback URL."
}

output "registry" {
  value       = "${var.region}-docker.pkg.dev/${var.project}/${google_artifact_registry_repository.images.repository_id}"
  description = "Where to push the image: <registry>/cedar-share:<version>."
}

output "ssh" {
  value       = "gcloud compute ssh cedar-share --zone ${var.zone} --project ${var.project} --tunnel-through-iap"
  description = "A shell on the machine."
}
