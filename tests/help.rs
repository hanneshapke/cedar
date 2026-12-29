//! `cedar_help`: Cedar's own documentation, and where a feature is set up, as a run or a client
//! gets them.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};

/// The tool's answer, called outside a run.
async fn help(app: &TestApp, input: Value) -> Value {
    let (status, body) = app
        .json(Method::POST, "/v1/tools/cedar_help/call", Some(KEY_A), Some(json!({ "input": input })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn a_question_is_answered_from_the_documentation() {
    let app = TestApp::new(vec![]).await;
    let answer = help(&app, json!({ "question": "How do I set up voice input?" })).await;
    assert_eq!(answer["is_error"], false, "{answer}");
    let answer = &answer["json"];
    let passages = answer["passages"].as_array().unwrap();
    assert!(passages.iter().any(|p| p["section"] == "Voice input"), "{passages:?}");
    assert!(passages.iter().all(|p| p["from"].as_str().is_some_and(|from| from.starts_with("Cedar"))));
    // The features it touches come with where they are set up and how they stand here.
    let features = answer["features"].as_array().unwrap();
    let voice = features.iter().find(|f| f["feature"] == "voice_input").expect("voice input is named");
    assert_eq!(voice["settings"], "Settings → Voice");
    assert_eq!(voice["state"], "off");
    assert!(answer.get("setup").is_none(), "a question alone shows no card");

    // A section is read whole, and one that isn't there is an error the model can act on.
    let section = help(&app, json!({ "section": "Voice input" })).await;
    assert!(section["json"]["section"]["text"].as_str().unwrap().contains("microphone"), "{section}");
    let missing = help(&app, json!({ "section": "Teleportation" })).await;
    assert_eq!(missing["is_error"], true);
    assert!(missing["output"].as_str().unwrap().contains("no section named"), "{missing}");

    // Without arguments: what there is to ask about.
    let all = help(&app, json!({})).await;
    assert!(all["json"]["features"].as_array().unwrap().len() > 10);
    assert!(all["json"]["sections"]["Cedar chat"].as_array().unwrap().iter().any(|s| s == "Agents"));
}

#[tokio::test]
async fn setting_something_up_is_a_card_and_changes_nothing() {
    let app = TestApp::new(vec![]).await;
    let (_, before) = app.get("/v1/speech", KEY_A).await;
    assert_eq!(before["mode"], "off");

    let answer = help(&app, json!({ "set_up": "voice_input" })).await;
    let setup = &answer["json"]["setup"];
    assert_eq!(setup["feature"], "voice_input");
    assert_eq!(setup["state"], "off");
    // One button turns it on only where this computer can run the model itself.
    let here = before["local"]["state"] != "unsupported";
    assert_eq!(setup.get("one_click").is_some(), here, "{setup}");
    assert!(answer["json"]["note"].as_str().unwrap().contains("Nothing is changed"), "{answer}");
    // The tool only said so: speech to text is as it was.
    let (_, after) = app.get("/v1/speech", KEY_A).await;
    assert_eq!(after["mode"], "off");

    // What needs a key says so, and is never one button.
    let search = help(&app, json!({ "set_up": "web_search" })).await;
    let setup = &search["json"]["setup"];
    assert_eq!(setup["state"], "off");
    assert!(setup["why"].as_str().unwrap().contains("SearXNG"), "{setup}");
    assert!(setup.get("one_click").is_none());

    // What is on is said to be on.
    let memory = help(&app, json!({ "set_up": "memory" })).await;
    assert_eq!(memory["json"]["setup"]["state"], "on");
    assert!(memory["json"]["note"].as_str().unwrap().contains("already on"));

    let unknown = help(&app, json!({ "set_up": "teleport" })).await;
    assert_eq!(unknown["is_error"], true);
}

#[tokio::test]
async fn a_run_is_offered_the_tool_and_told_when_to_use_it() {
    let app = TestApp::new(vec![
        Step::Reply(tool_use("t1", "cedar_help", json!({ "question": "make pictures", "set_up": "pictures" }))),
        Step::Reply(text("Pictures are off; the card opens their page.")),
    ])
    .await;
    let run = app.create_run(KEY_A, "Can you make pictures?").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let requests = app.llm.requests();
    assert!(requests[0]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "cedar_help"));
    assert!(requests[0]["system"].to_string().contains("look it up with cedar_help"), "{}", requests[0]["system"]);
    // One call answers the question and asks for the card.
    let result = requests[1]["messages"].to_string();
    assert!(result.contains("passages") && result.contains("setup"), "{result}");
}

#[tokio::test]
async fn help_can_be_turned_off() {
    let app = TestApp::with_env(vec![], &[("HELP", "off")]).await;
    let (_, catalog) = app.get("/v1/tools", KEY_A).await;
    let group = catalog["groups"].as_array().unwrap().iter().find(|g| g["id"] == "help").unwrap();
    assert_eq!(group["available"], false);
    assert_eq!(group["reason"], "Turned off on the server (HELP=off)");
    let (status, _) = app
        .json(Method::POST, "/v1/tools/cedar_help/call", Some(KEY_A), Some(json!({ "input": {} })))
        .await;
    assert_ne!(status, StatusCode::OK);
}
