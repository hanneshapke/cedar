//! An operator's hook runs before planning or answering, independently of the model.
#![cfg(unix)]

mod common;

use axum::http::Method;
use common::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

fn hook(script: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::Builder::new()
        .prefix("cedar hook ")
        .tempdir()
        .unwrap();
    let path = dir.path().join("before-run");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    (dir, path.to_str().unwrap().into())
}

#[tokio::test]
async fn hook_context_reaches_planning_and_answering_before_any_model_call() {
    let (_dir, path) = hook(
        "cat > \"$0.input\"\nprintf '%s' '{\"additional_context\":\"consultation-receipt-7193\"}'",
    );
    let app = TestApp::with_env(
        vec![
            Step::Reply(text(r#"{"steps":["Read guidance","Answer the task"]}"#)),
            Step::Reply(text("done")),
        ],
        &[("BEFORE_RUN_HOOK", &path)],
    )
    .await;
    let (_, run) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({
                "prompt": "Plan an accessible dialog", "plan": "on"
            })),
        )
        .await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    let input: serde_json::Value =
        serde_json::from_slice(&std::fs::read(format!("{path}.input")).unwrap()).unwrap();
    assert_eq!(input["prompt"], "Plan an accessible dialog");
    assert_eq!(input["id"], id);
    assert!(
        input.get("owner").is_none(),
        "owner credentials are not hook input"
    );
    let requests = app.llm.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|r| r["system"]
        .as_str()
        .unwrap()
        .contains("consultation-receipt-7193")));
}

#[tokio::test]
async fn hook_failures_stop_before_the_model_without_exposing_stderr() {
    for script in [
        "cat >/dev/null; echo secret-diagnostic >&2; exit 7",
        "cat >/dev/null; printf 'not json'",
        "cat >/dev/null; printf '{\"additional_context\":\"'; printf '%70000s' x; printf '\"}'",
    ] {
        let (_dir, path) = hook(script);
        let app = TestApp::with_env(vec![], &[("BEFORE_RUN_HOOK", &path)]).await;
        let run = app.create_run(KEY_A, "hello").await;
        let failed = app
            .wait_status(KEY_A, run["id"].as_str().unwrap(), "failed")
            .await;
        assert!(
            failed["error"]
                .as_str()
                .unwrap()
                .contains("before-run hook"),
            "{failed}"
        );
        assert!(!failed.to_string().contains("secret-diagnostic"));
        assert_eq!(app.llm.call_count(), 0);
    }
}

#[tokio::test]
async fn hook_timeout_and_cancellation_never_reach_the_model() {
    for cancel in [false, true] {
        let (_dir, path) = hook("cat > \"$0.input\"\nexec sleep 30");
        let app = TestApp::with_env(
            vec![],
            &[
                ("BEFORE_RUN_HOOK", &path),
                ("TOOL_TIMEOUT_SECS", if cancel { "60" } else { "1" }),
            ],
        )
        .await;
        let run = app.create_run(KEY_A, "hello").await;
        let id = run["id"].as_str().unwrap();
        if cancel {
            for _ in 0..100 {
                if std::path::Path::new(&format!("{path}.input")).exists() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            app.state.manager.cancel(uuid::Uuid::parse_str(id).unwrap());
        }
        app.wait_status(KEY_A, id, if cancel { "cancelled" } else { "failed" })
            .await;
        assert_eq!(app.llm.call_count(), 0);
    }
}

#[tokio::test]
async fn private_runs_do_not_send_their_prompt_to_the_hook() {
    let (_dir, path) = hook("cat > \"$0.input\"; exit 7");
    let app = TestApp::with_env(
        vec![Step::Reply(text("done"))],
        &[("BEFORE_RUN_HOOK", &path)],
    )
    .await;
    let (_, run) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({"prompt":"private", "private":true})),
        )
        .await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed")
        .await;
    assert!(!std::path::Path::new(&format!("{path}.input")).exists());
}

#[tokio::test]
async fn continuations_run_the_hook_again_with_the_new_task() {
    let (_dir, path) = hook("cat > \"$0.input\"\nprintf 'ran\\n' >> \"$0.calls\"\nprintf '%s' '{\"additional_context\":\"fresh context\"}'");
    let app = TestApp::with_env(
        vec![Step::Reply(text("first")), Step::Reply(text("second"))],
        &[("BEFORE_RUN_HOOK", &path)],
    )
    .await;
    let first = app.create_run(KEY_A, "first task").await;
    app.wait_status(KEY_A, first["id"].as_str().unwrap(), "completed")
        .await;
    let (_, second) = app
        .json(
            Method::POST,
            "/v1/runs",
            Some(KEY_A),
            Some(json!({
                "prompt": "second task", "parent_id": first["id"]
            })),
        )
        .await;
    app.wait_status(KEY_A, second["id"].as_str().unwrap(), "completed")
        .await;
    assert_eq!(
        std::fs::read_to_string(format!("{path}.calls")).unwrap(),
        "ran\nran\n"
    );
    let input: serde_json::Value =
        serde_json::from_slice(&std::fs::read(format!("{path}.input")).unwrap()).unwrap();
    assert_eq!(input["prompt"], "second task");
    assert_eq!(input["id"], second["id"]);
}

#[tokio::test]
async fn missing_or_nonexecutable_hooks_fail_before_model_use() {
    for missing in [false, true] {
        let (_dir, path) = hook("exit 0");
        if missing {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let app = TestApp::with_env(vec![], &[("BEFORE_RUN_HOOK", &path)]).await;
        let run = app.create_run(KEY_A, "hello").await;
        let failed = app
            .wait_status(KEY_A, run["id"].as_str().unwrap(), "failed")
            .await;
        assert!(failed["error"]
            .as_str()
            .unwrap()
            .contains("before-run hook"));
        assert_eq!(app.llm.call_count(), 0);
    }
}
