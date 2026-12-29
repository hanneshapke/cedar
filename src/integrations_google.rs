//! Google accounts besides the main one: someone's private account next to their work one, say.
//! Each has a name its owner gave it and may be connected through an OAuth client of its own,
//! since a company's client often signs in that company's accounts only. The server's are for the
//! runs of its keys, like its main account; a user's are for theirs.

use super::*;
use crate::tools::{GoogleAccount, GoogleSignIn, MAIN_GOOGLE_ACCOUNT};

/// How many someone may have besides the main one.
const MAX_MORE: usize = 9;
const MAX_NAME_LEN: usize = 40;

/// What a client sends to connect another account (`POST /v1/google/accounts/authorize`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddGoogleAccount {
    pub redirect_uri: String,
    /// An account to sign in to again, as it is; the rest is then left out.
    pub id: Option<String>,
    /// What to call a new one.
    pub label: Option<String>,
    /// The OAuth client to connect it through; the server's when absent.
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

/// The account a sign-in is for, once it is done.
#[derive(Clone)]
pub(super) struct More {
    id: String,
    label: String,
    /// The account's own client; without one it goes through the server's.
    client: Option<(String, String)>,
}

/// What is kept (encrypted) of such an account.
#[derive(serde::Serialize, Deserialize)]
struct Kept {
    refresh_token: String,
    client_secret: Option<String>,
}

/// The scopes `granted` lacks of those the tools ask for.
pub(super) fn missing_scopes(asked: &[String], granted: &Value) -> Vec<String> {
    let granted: Vec<&str> = granted.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    asked.iter().filter(|s| s.starts_with("https://") && !granted.contains(&s.as_str())).cloned().collect()
}

impl Integrations {
    /// The further accounts of `user`, or of the server: each one's id, secret name and metadata,
    /// in the order they were added.
    async fn more_google(&self, secrets: &SecretStore, user: Option<&str>) -> Result<Vec<(String, String, Value)>> {
        let mut found = Vec::new();
        for name in secrets.names_with_prefix(secrets::GOOGLE_MORE_PREFIX).await? {
            let Some((id, owner)) = name[secrets::GOOGLE_MORE_PREFIX.len()..].split_once(':') else { continue };
            if owner != user.unwrap_or_default() {
                continue;
            }
            let id = id.to_string();
            if let Some(meta) = secrets.meta(&name).await? {
                found.push((id, name, meta));
            }
        }
        Ok(found)
    }

    /// Their sign-ins, for the tools. One that can't be read, or whose client is gone, is left out.
    pub(super) async fn more_google_sign_ins(&self, user: Option<&str>, server: Option<&GoogleClientConfig>) -> Result<Vec<GoogleSignIn>> {
        let Some(secrets) = &self.secrets else { return Ok(Vec::new()) };
        let mut sign_ins = Vec::new();
        for (_, name, meta) in self.more_google(secrets, user).await? {
            let kept = secrets.get(&name).await.and_then(|v| Ok(v.map(|v| serde_json::from_str::<Kept>(&v)).transpose()?));
            let kept = match kept {
                Ok(Some(kept)) => kept,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "ignoring a further Google account");
                    continue;
                }
            };
            let client = match (meta["client_id"].as_str(), kept.client_secret) {
                (Some(id), Some(secret)) => self.cfg.google.client(id.to_string(), secret),
                _ => match server {
                    Some(client) => client.clone(),
                    None => continue,
                },
            };
            let account = GoogleAccount {
                label: meta["label"].as_str().unwrap_or_default().to_string(),
                address: meta["account"].as_str().map(String::from),
            };
            sign_ins.push(GoogleSignIn { account, client, refresh_token: kept.refresh_token });
        }
        Ok(sign_ins)
    }

    /// Their status: `[{id, label, account, client_id, missing_scopes}]`; `client_id` is `null` for
    /// one that goes through the server's client. Never a secret.
    pub(super) async fn more_google_status(&self, user: Option<&str>) -> Result<Vec<Value>> {
        let Some(secrets) = &self.secrets else { return Ok(Vec::new()) };
        Ok(self
            .more_google(secrets, user)
            .await?
            .into_iter()
            .map(|(id, _, meta)| {
                json!({
                    "id": id,
                    "label": meta["label"],
                    "account": meta["account"],
                    "client_id": meta["client_id"],
                    "missing_scopes": missing_scopes(&self.cfg.google.scopes, &meta["scopes"]),
                })
            })
            .collect())
    }

    /// Whether another account can be connected here at all, if need be with a client of its own.
    pub(super) fn takes_more_google(&self) -> bool {
        self.secrets.is_some() && !self.google_services().is_empty()
    }

    /// The address of the main account of `user`, or of the server.
    async fn main_google_address(&self, secrets: &SecretStore, user: Option<&str>) -> Result<Option<String>> {
        let name = user.map_or_else(|| secrets::GOOGLE_REFRESH_TOKEN.to_string(), secrets::google_refresh_token_of);
        Ok(secrets.meta(&name).await?.and_then(|m| m["account"].as_str().map(String::from)))
    }

    /// Start connecting another Google account of `user`, or of the server, which an admin does:
    /// the URL to send the browser to. A client of its own is checked with Google first.
    pub async fn google_authorize_more(&self, add: AddGoogleAccount, user: Option<&str>) -> Result<String, AppError> {
        if self.google_services().is_empty() {
            return Err(AppError::Conflict("Gmail and Calendar are off on the server (GMAIL, CALENDAR)".into()));
        }
        let secrets = self.writable(false)?;
        let known = self.more_google(secrets, user).await?;
        if let Some(id) = add.id {
            if add.label.is_some() || add.client_id.is_some() || add.client_secret.is_some() {
                return Err(AppError::BadRequest("an account that is signed in to again keeps its label and client; send only its id".into()));
            }
            let (id, name, meta) =
                known.into_iter().find(|(known, ..)| *known == id).ok_or(AppError::NotFound("no such Google account"))?;
            let kept: Option<Kept> = secrets.get(&name).await?.and_then(|v| serde_json::from_str(&v).ok());
            let client = meta["client_id"].as_str().map(String::from).zip(kept.and_then(|k| k.client_secret));
            if meta["client_id"].is_string() && client.is_none() {
                return Err(AppError::Conflict("this account's OAuth client can't be read any more; disconnect it and add it again".into()));
            }
            let label = meta["label"].as_str().unwrap_or_default().to_string();
            return self.start_more(&add.redirect_uri, user, More { id, label, client });
        }

        let label = add.label.as_deref().unwrap_or_default().trim().to_string();
        if label.is_empty() || label.chars().count() > MAX_NAME_LEN || label.chars().any(|c| c.is_control() || c == '"') {
            return Err(AppError::BadRequest(format!("label must be 1 to {MAX_NAME_LEN} characters, without quotes")));
        }
        if known.len() >= MAX_MORE {
            return Err(AppError::Conflict(format!("at most {} Google accounts can be connected", MAX_MORE + 1)));
        }
        let same = |other: &str| other.to_lowercase() == label.to_lowercase();
        let main = self.main_google_address(secrets, user).await?;
        if same(MAIN_GOOGLE_ACCOUNT)
            || main.as_deref().is_some_and(same)
            || known.iter().any(|(.., m)| [&m["label"], &m["account"]].iter().any(|v| v.as_str().is_some_and(same)))
        {
            return Err(AppError::Conflict(format!("a Google account is called {label:?} already")));
        }
        let given = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let client = match (given(add.client_id), given(add.client_secret)) {
            (None, None) => None,
            (Some(id), Some(secret)) => {
                super::check_client_shape(&id, &secret)?;
                self.check_google_client(&id, &secret).await?;
                Some((id, secret))
            }
            _ => return Err(AppError::BadRequest("client_id and client_secret go together".into())),
        };
        self.start_more(&add.redirect_uri, user, More { id: uuid::Uuid::now_v7().simple().to_string(), label, client })
    }

    fn start_more(&self, redirect_uri: &str, user: Option<&str>, more: More) -> Result<String, AppError> {
        let oauth = self.client_of(&more)?;
        self.start_google_sign_in(&oauth, redirect_uri, user, Some(more))
    }

    pub(super) fn client_of(&self, more: &More) -> Result<Arc<GoogleClientConfig>, AppError> {
        match &more.client {
            Some((id, secret)) => Ok(Arc::new(self.cfg.google.client(id.clone(), secret.clone()))),
            None => self.connectable_client(),
        }
    }

    /// Keep the account a sign-in ended with.
    pub(super) async fn save_more(&self, secrets: &SecretStore, user: Option<&str>, more: More, refresh_token: String, account: Option<&str>, scopes: &[&str]) -> Result<(), AppError> {
        // Google's page offers every account the browser knows, so the one picked may be here already.
        let known = self.more_google(secrets, user).await?;
        let others = || known.iter().filter(|(id, ..)| *id != more.id).map(|(.., meta)| meta);
        if let Some(address) = account {
            let main = self.main_google_address(secrets, user).await?;
            if main.as_deref() == Some(address) || others().any(|m| m["account"] == address) {
                return Err(AppError::Conflict(format!("{address} is connected already; pick another account on Google's page")));
            }
        }
        if others().any(|m| m["label"].as_str().is_some_and(|l| l.to_lowercase() == more.label.to_lowercase())) {
            return Err(AppError::Conflict(format!("a Google account is called {:?} already", more.label)));
        }
        let kept = Kept { refresh_token, client_secret: more.client.as_ref().map(|(_, secret)| secret.clone()) };
        let meta = json!({
            "label": more.label,
            "account": account,
            "scopes": scopes,
            "client_id": more.client.map(|(id, _)| id),
        });
        let kept = serde_json::to_string(&kept).map_err(anyhow::Error::from)?;
        secrets.put(&secrets::google_more(&more.id, user), &kept, &meta).await?;
        self.google_changed(user).await?;
        tracing::info!(user, "a further Google account connected");
        Ok(())
    }

    /// Disconnect one of them.
    pub async fn remove_more_google(&self, id: &str, user: Option<&str>) -> Result<(), AppError> {
        let secrets = self.writable(false)?;
        let _guard = self.changing.lock().await;
        // Looked up rather than put together from `id`, which is the caller's.
        let known = self.more_google(secrets, user).await?;
        let (_, name, _) = known.into_iter().find(|(known, ..)| known == id).ok_or(AppError::NotFound("no such Google account"))?;
        secrets.delete(&name).await?;
        self.google_changed(user).await?;
        tracing::info!(user, "a further Google account disconnected");
        Ok(())
    }

    async fn google_changed(&self, user: Option<&str>) -> Result<()> {
        match user {
            Some(user) => {
                self.forget_account_tools(Some(user));
                Ok(())
            }
            None => self.reload().await,
        }
    }

    /// The server's client is gone or another: the further accounts connected through it go too.
    /// Those with a client of their own stay.
    pub(super) async fn forget_more_google(&self, secrets: &SecretStore) -> Result<()> {
        for name in secrets.names_with_prefix(secrets::GOOGLE_MORE_PREFIX).await? {
            if secrets.meta(&name).await?.is_some_and(|m| m["client_id"].is_null()) {
                secrets.delete(&name).await?;
                tracing::info!("a further Google account disconnected: the OAuth client changed");
            }
        }
        Ok(())
    }
}
