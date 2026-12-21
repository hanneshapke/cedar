//! Using a chat server on another computer (see `config::Remote`). The app then starts neither
//! server: an always-on machine runs cedar, cedar-chat and the scheduled agents, and this app is a
//! window onto it, with its notifications, like the phone apps. Switching restarts the app, since
//! the window hands the chat page its token from a script fixed when the window is built.

use crate::app::AppState;
use crate::config::Remote;
use crate::i18n::{t, tf};
use anyhow::{anyhow, bail, Result};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// What the setup page sent: the `cedar://connect` link, or the address and token typed in.
pub fn from_input(link: &str, server: &str, token: &str) -> Result<Remote> {
    if !link.trim().is_empty() {
        let (server, token) = cedar_pairing::connect::parse(link)?;
        return Ok(Remote { server, token });
    }
    if server.trim().is_empty() || token.trim().is_empty() {
        bail!(t("remote.need_input"));
    }
    Ok(Remote {
        server: cedar_pairing::connect::server_origin(server)?,
        token: token.trim().to_string(),
    })
}

/// What the chat said when it was asked (see [`check`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// It answered, and took the access token.
    Open,
    /// It is encrypted and locked (`423`): it takes nothing but an unlock (see [`unlock`]). The
    /// access token can't be checked until then, since the tokens are in the locked database.
    Locked,
}

/// Asks the chat for something only its access token may read, so a wrong address or token is
/// caught before the app switches to it.
pub async fn check(remote: &Remote) -> Result<Answer> {
    let server = remote.server.as_str();
    match ask(remote).await? {
        reqwest::StatusCode::UNAUTHORIZED => bail!(tf("remote.bad_token", &[("server", server)])),
        reqwest::StatusCode::LOCKED => Ok(Answer::Locked),
        status if status.is_success() => Ok(Answer::Open),
        status => bail!(tf(
            "remote.answered",
            &[("server", server), ("status", status.as_str())]
        )),
    }
}

/// The status the chat answers a request with the access token with; an error if it can't be
/// reached.
async fn ask(remote: &Remote) -> Result<reqwest::StatusCode> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let server = remote.server.as_str();
    let resp = client
        .get(format!("{server}/api/notifications"))
        .bearer_auth(&remote.token)
        .send()
        .await
        .map_err(|e| anyhow!("{}: {e}", tf("remote.unreachable", &[("server", server)])))?;
    Ok(resp.status())
}

/// How long the chat may take to answer an unlock: it waits there for cedar to start for real.
const UNLOCK_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the chat then has to come back as itself, unlocked.
const OPEN_TIMEOUT: Duration = Duration::from_secs(90);

/// Unlocks the chat on another computer with its password, or its recovery key
/// (`recovery_key`), as its own lock screen and the phone apps do (`POST /api/unlock`), and waits
/// until it is back unlocked and takes the access token. An error says why, in words for the page.
pub async fn unlock(remote: &Remote, secret: &str, recovery_key: bool) -> Result<()> {
    if secret.is_empty() {
        bail!(t(if recovery_key {
            "remote.need_recovery_key"
        } else {
            "remote.need_password"
        }));
    }
    let client = reqwest::Client::builder().timeout(UNLOCK_TIMEOUT).build()?;
    let server = remote.server.as_str();
    let body = if recovery_key {
        serde_json::json!({ "recovery_key": secret })
    } else {
        serde_json::json!({ "password": secret })
    };
    let resp = client
        .post(format!("{server}/api/unlock"))
        .bearer_auth(&remote.token)
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("{}: {e}", tf("remote.unreachable", &[("server", server)])))?;
    let status = resp.status();
    if !status.is_success() {
        let answer: serde_json::Value = resp.json().await.unwrap_or_default();
        let code = answer["error"]["code"].as_str().unwrap_or_default();
        if code == "wrong_credential" {
            bail!(t("remote.wrong_secret"));
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            bail!(t("remote.too_many"));
        }
        match answer["error"]["message"].as_str() {
            Some(m) if !m.is_empty() => bail!("{m}"),
            _ => bail!(tf(
                "remote.answered",
                &[("server", server), ("status", status.as_str())]
            )),
        }
    }
    // Its servers start afresh now, so it is away, or still locked, for a moment.
    let began = std::time::Instant::now();
    loop {
        match ask(remote).await {
            Ok(s) if s.is_success() => return Ok(()),
            // Open now, and it doesn't take this access token: no use waiting.
            Ok(reqwest::StatusCode::UNAUTHORIZED) => {
                bail!(tf("remote.bad_token", &[("server", server)]))
            }
            // Still locked, starting, or away while it restarts.
            _ if began.elapsed() < OPEN_TIMEOUT => tokio::time::sleep(Duration::from_secs(1)).await,
            _ => bail!(tf("remote.not_open", &[("server", server)])),
        }
    }
}

/// Switches to `remote` (`None`: back to the servers on this computer) and restarts into it. The
/// servers this app started and the tailnet sharing are stopped first, as for an update.
pub async fn switch(app: AppHandle, remote: Option<Remote>) -> Result<()> {
    let state = app.state::<AppState>();
    // A locked server is taken too: it is unlocked on the page once the app is connected.
    if let Some(r) = &remote {
        check(r).await?;
    }
    // Disconnecting is a choice to run here, so the first question isn't asked again.
    let local = remote.is_none();
    state.update_config(|c| {
        c.remote = remote;
        c.run_locally |= local;
    })?;
    state.supervisor.stop().await;
    state.stop_share().await;
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_or_an_address_and_token() {
        let link = cedar_pairing::connect::link("https://spark.t.ts.net", "tok");
        assert_eq!(
            from_input(&link, "ignored", "").unwrap(),
            Remote {
                server: "https://spark.t.ts.net".into(),
                token: "tok".into()
            }
        );
        assert_eq!(
            from_input(" ", "https://spark.t.ts.net/", " tok ").unwrap(),
            Remote {
                server: "https://spark.t.ts.net".into(),
                token: "tok".into()
            }
        );
        assert!(from_input("", "https://spark.t.ts.net", "").is_err());
        assert!(from_input("", "", "tok").is_err());
        assert!(from_input("", "http://spark.local:3000", "tok").is_err());
    }

    /// A server on loopback that answers every request with `status`, and the address it is at.
    async fn answering(status: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn the_check_says_what_is_wrong() {
        let remote = |server: String| Remote {
            server,
            token: "tok".into(),
        };
        assert_eq!(
            check(&remote(answering("200 OK").await)).await.unwrap(),
            Answer::Open
        );
        assert_eq!(
            check(&remote(answering("423 Locked").await)).await.unwrap(),
            Answer::Locked
        );
        let e = check(&remote(answering("401 Unauthorized").await))
            .await
            .unwrap_err();
        assert!(
            e.to_string().contains("didn't accept the access token"),
            "{e}"
        );
        let e = check(&remote(answering("404 Not Found").await))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("answered 404"), "{e}");
        // Nothing listens there once the listener is dropped.
        let gone = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", l.local_addr().unwrap())
        };
        let e = check(&remote(gone)).await.unwrap_err();
        assert!(e.to_string().contains("can't reach"), "{e}");
    }

    /// A chat that is locked until `POST /api/unlock` brings the password `open sesame`; wrong
    /// ones it answers as the chat does. Then it takes the access token `tok`.
    async fn locked_chat() -> String {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let open = Arc::new(AtomicBool::new(false));
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = if req.starts_with("POST /api/unlock") {
                    if req.contains(r#"{"password":"open sesame"}"#) {
                        open.store(true, Ordering::SeqCst);
                        (
                            "202 Accepted",
                            r#"{"enabled":true,"locked":false,"starting":true}"#,
                        )
                    } else {
                        (
                            "403 Forbidden",
                            r#"{"error":{"code":"wrong_credential","message":"wrong"}}"#,
                        )
                    }
                } else if !open.load(Ordering::SeqCst) {
                    (
                        "423 Locked",
                        r#"{"error":{"code":"locked","message":"locked"}}"#,
                    )
                } else if req.contains("Bearer tok\r\n") {
                    ("200 OK", "[]")
                } else {
                    ("401 Unauthorized", "{}")
                };
                let reply = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_locked_chat_is_unlocked_with_its_password() {
        let remote = Remote {
            server: locked_chat().await,
            token: "tok".into(),
        };
        assert_eq!(check(&remote).await.unwrap(), Answer::Locked);
        let e = unlock(&remote, "", false).await.unwrap_err();
        assert!(e.to_string().contains("enter the password"), "{e}");
        let e = unlock(&remote, "guess", false).await.unwrap_err();
        assert!(e.to_string().contains("does not unlock"), "{e}");
        assert_eq!(check(&remote).await.unwrap(), Answer::Locked);
        unlock(&remote, "open sesame", false).await.unwrap();
        assert_eq!(check(&remote).await.unwrap(), Answer::Open);
        // Open, and this token isn't one of its own.
        let stranger = Remote {
            token: "other".into(),
            ..remote
        };
        let e = check(&stranger).await.unwrap_err();
        assert!(
            e.to_string().contains("didn't accept the access token"),
            "{e}"
        );
    }
}
