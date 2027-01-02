//! Skills through the API: the server's skills are listed, a run is told of them, the model reads
//! one with the `skill` tool (its files go into the sandbox), and a run that names a skill has
//! its instructions from the start.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const REPORT: &str = "---\nname: monthly-report\ndescription: Build the monthly sales report from a CSV export.\nmetadata:\n  version: \"1.2.0\"\n---\n\n1. Run `python3 scripts/aggregate.py export.csv`.\n2. Lay it out as `references/layout.md` says.\n";

/// A `SKILLS_DIR` with `monthly-report` (two files), `needs-drive` (which the test server can't
/// carry out) and a folder that isn't a skill.
fn skills_dir() -> PathBuf {
    let root = std::env::temp_dir().join(format!("cedar-skills-api-{}", uuid::Uuid::new_v4()));
    let write = |rel: &str, text: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("monthly-report/SKILL.md", REPORT);
    write("monthly-report/scripts/aggregate.py", "print('totals')\n");
    write("monthly-report/references/layout.md", "# Layout\nTotals first.\n");
    write(
        "needs-drive/SKILL.md",
        "---\nname: needs-drive\ndescription: File the report in Drive.\nmetadata:\n  cedar-requires: drive\n---\nUpload it.\n",
    );
    write("broken/SKILL.md", "no frontmatter");
    root
}

async fn app(script: Vec<Step>, dir: &Path) -> TestApp {
    TestApp::with_env(script, &[("SKILLS_DIR", dir.to_str().unwrap())]).await
}

fn system(app: &TestApp, request: usize) -> String {
    app.llm.requests()[request]["system"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn the_server_lists_its_skills_and_an_admin_sees_what_was_left_out() {
    let dir = skills_dir();
    let app = app(vec![], &dir).await;
    let (status, list) = app.get("/v1/skills", KEY_A).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["enabled"], true);
    let names: Vec<&str> = list["skills"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["monthly-report", "needs-drive"]);
    assert_eq!(list["skills"][0]["version"], "1.2.0");
    assert_eq!(list["skills"][0]["files"], json!([
        { "path": "references/layout.md", "bytes": 23 },
        { "path": "scripts/aggregate.py", "bytes": 16 },
    ]));
    assert_eq!(list["skills"][1]["requires"], json!(["drive"]));
    assert!(list.get("left_out").is_none(), "only admins see what was left out");

    let (_, one) = app.get("/v1/skills/monthly-report", KEY_A).await;
    assert!(one["instructions"].as_str().unwrap().starts_with("1. Run"), "{one}");
    let (status, _) = app.get("/v1/skills/nope", KEY_A).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let admin = TestApp::with_env(vec![], &[("SKILLS_DIR", dir.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_A)]).await;
    let (_, list) = admin.get("/v1/skills", KEY_A).await;
    assert_eq!(list["left_out"][0]["folder"], "broken");
    // The group is offered like any other.
    let (_, tools) = app.get("/v1/tools", KEY_A).await;
    let group = tools["groups"].as_array().unwrap().iter().find(|g| g["id"] == "skills").unwrap().clone();
    assert_eq!(group["available"], true);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_run_is_told_of_its_skills_and_reads_one_into_its_sandbox() {
    let dir = skills_dir();
    let app = app(
        vec![
            Step::Reply(tool_use("t1", "skill", json!({ "name": "monthly-report" }))),
            Step::Reply(tool_use("t2", "skill", json!({ "name": "monthly-report", "file": "references/layout.md" }))),
            Step::Reply(tool_use("t3", "skill", json!({ "name": "monthly-report" }))),
            Step::Reply(text("done")),
        ],
        &dir,
    )
    .await;
    let run = app.create_run(KEY_A, "make the monthly report").await;
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;

    // The note lists the skill the run can use, not the one whose tools it lacks.
    let sys = system(&app, 0);
    assert!(sys.contains("- monthly-report: Build the monthly sales report from a CSV export."), "{sys}");
    assert!(!sys.contains("needs-drive"), "{sys}");
    assert!(!sys.contains("broken"));

    // Reading it returns the instructions and where the files are, kept for reference.
    let sent = app.llm.requests()[1]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone();
    let body = sent["content"].as_str().unwrap();
    assert!(body.contains("Skill monthly-report (version 1.2.0)."), "{body}");
    assert!(body.contains("/home/agent/skills/monthly-report/"), "{body}");
    assert!(body.contains("- scripts/aggregate.py (16 bytes)"), "{body}");
    assert!(body.contains("1. Run `python3 scripts/aggregate.py export.csv`."), "{body}");
    let (_, messages) = app.get(&format!("/v1/runs/{id}/messages"), KEY_A).await;
    let stored = messages["messages"].as_array().unwrap().iter()
        .flat_map(|m| m["content"].as_array().cloned().unwrap_or_default())
        .find(|b| b["tool_use_id"] == "t1")
        .unwrap();
    assert_eq!(stored["reference"], true, "{stored}");

    // The files are in the sandbox, with a marker of the release, and copied once.
    let sandbox = app.factory.sandbox(0);
    {
        let files = sandbox.files.lock().unwrap();
        assert_eq!(files["/home/agent/skills/monthly-report/scripts/aggregate.py"], b"print('totals')\n");
        assert!(files.contains_key("/home/agent/skills/monthly-report/references/layout.md"));
        assert!(files.contains_key("/home/agent/skills/monthly-report/SKILL.md"));
        assert!(files.contains_key("/home/agent/skills/monthly-report/.cedar-skill"));
    }
    let copies = sandbox.commands.lock().unwrap().iter().filter(|c| c.starts_with("rm -rf -- '/home/agent/skills/monthly-report'")).count();
    assert_eq!(copies, 1, "the second read found the same release there");

    // One file on its own.
    let sent = app.llm.requests()[2]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone();
    assert_eq!(sent["content"], "# Layout\nTotals first.\n");

    let events = app.events(KEY_A, id, None).await;
    let loaded: Vec<&Value> = events.iter().filter(|e| e.event == "skill.loaded").map(|e| &e.data["data"]).collect();
    assert_eq!(loaded.len(), 2, "a file read is not a skill read");
    assert_eq!(*loaded[0], json!({ "name": "monthly-report", "version": "1.2.0", "how": "read" }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_run_that_names_a_skill_has_its_instructions_from_the_start_and_passes_them_on() {
    let dir = skills_dir();
    let app = app(
        vec![
            Step::Reply(tool_use("t1", "skill", json!({ "name": "monthly-report", "file": "references/layout.md" }))),
            Step::Reply(text("one")),
            Step::Reply(text("two")),
        ],
        &dir,
    )
    .await;
    let run = app
        .create_run_with(KEY_A, json!({ "prompt": "the report", "skills": ["monthly-report", "monthly-report"] }))
        .await;
    assert_eq!(run["skills"], json!(["monthly-report"]));
    let id = run["id"].as_str().unwrap();
    app.wait_status(KEY_A, id, "completed").await;
    let sys = system(&app, 0);
    assert!(sys.contains("Skills in use"), "{sys}");
    assert!(sys.contains("<skill name=\"monthly-report\">\nSkill monthly-report (version 1.2.0)."), "{sys}");
    assert!(!sys.contains("- monthly-report:"), "a named skill isn't listed again: {sys}");
    let events = app.events(KEY_A, id, None).await;
    let loaded = events.iter().find(|e| e.event == "skill.loaded").unwrap();
    assert_eq!(loaded.data["data"]["how"], "named");
    assert!(app.factory.sandbox(0).files.lock().unwrap().contains_key("/home/agent/skills/monthly-report/scripts/aggregate.py"));
    // Its files can still be read with the tool.
    let sent = app.llm.requests()[1]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone();
    assert_eq!(sent["content"], "# Layout\nTotals first.\n", "{sent}");

    // A continuation keeps the parent's skills.
    let child = app.create_run_with(KEY_A, json!({ "prompt": "again", "parent_id": id })).await;
    assert_eq!(child["skills"], json!(["monthly-report"]));
    app.wait_status(KEY_A, child["id"].as_str().unwrap(), "completed").await;
    assert!(system(&app, 2).contains("<skill name=\"monthly-report\">"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_run_may_only_name_installed_skills() {
    let dir = skills_dir();
    let app = app(vec![], &dir).await;
    for (skills, why) in [
        (json!(["nope"]), "no skill named"),
        (json!(["broken"]), "no skill named"),
        (json!(["a", "b", "c", "d", "e", "f"]), "at most 5"),
    ] {
        let (status, body) = app
            .json(Method::POST, "/v1/runs", Some(KEY_A), Some(json!({ "prompt": "x", "skills": skills })))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"]["message"].as_str().unwrap().contains(why), "{body}");
    }
    let none = TestApp::new(vec![]).await;
    let (status, body) = none
        .json(Method::POST, "/v1/runs", Some(KEY_A), Some(json!({ "prompt": "x", "skills": ["monthly-report"] })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn without_the_skills_group_a_run_hears_nothing_of_them() {
    let dir = skills_dir();
    let app = app(vec![Step::Reply(text("ok"))], &dir).await;
    let run = app.create_run_with(KEY_A, json!({ "prompt": "hi", "tools": ["web_fetch"] })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(!system(&app, 0).contains("Skills:"));
    let tools = app.llm.requests()[0]["tools"].clone();
    assert!(!tools.as_array().unwrap().iter().any(|t| t["name"] == "skill"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_example_skills_load() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/skills");
    let (skills, left_out) = cedar::skills::load_dir(&dir);
    assert!(left_out.is_empty(), "{left_out:?}");
    let report = skills.iter().find(|s| s.name == "csv-report").unwrap();
    assert!(report.description.starts_with("Turn a CSV file into a short written report"), "{}", report.description);
    let paths: Vec<&str> = report.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["references/layout.md", "scripts/profile.py"]);
    let coach = skills.iter().find(|s| s.name == "fitness-coach").unwrap();
    assert!(coach.description.starts_with("Coach the user on exercise"), "{}", coach.description);
    let paths: Vec<&str> = coach.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["references/cardio.md", "references/meditation.md", "references/programming.md"]);
}

#[tokio::test]
async fn a_skill_switched_off_is_left_out_of_its_owners_runs_unless_one_names_it() {
    let dir = skills_dir();
    let app = app(
        vec![
            Step::Reply(tool_use("t1", "skill", json!({ "name": "monthly-report" }))),
            Step::Reply(text("one")),
            Step::Reply(text("two")),
        ],
        &dir,
    )
    .await;
    let (status, body) = app
        .json(Method::PUT, "/v1/skills/monthly-report", Some(KEY_A), Some(json!({ "enabled": false })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    let (_, list) = app.get("/v1/skills", KEY_A).await;
    assert_eq!(list["skills"][0]["enabled"], false);
    // Another key's owner still has it.
    let (_, theirs) = app.get("/v1/skills", KEY_B).await;
    assert_eq!(theirs["skills"][0]["enabled"], true);
    let (status, _) = app.json(Method::PUT, "/v1/skills/nope", Some(KEY_A), Some(json!({ "enabled": false }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let run = app.create_run(KEY_A, "make the monthly report").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(!system(&app, 0).contains("monthly-report"), "an off skill isn't listed");
    let sent = app.llm.requests()[1]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone();
    assert!(sent["content"].as_str().unwrap().contains("no skill named"), "{sent}");

    // Named on a run, it is used all the same: the user chose it for this one.
    let run = app.create_run_with(KEY_A, json!({ "prompt": "now", "skills": ["monthly-report"] })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(system(&app, 2).contains("<skill name=\"monthly-report\">"));

    app.json(Method::PUT, "/v1/skills/monthly-report", Some(KEY_A), Some(json!({ "enabled": true }))).await;
    let (_, list) = app.get("/v1/skills", KEY_A).await;
    assert_eq!(list["skills"][0]["enabled"], true);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_admin_chooses_the_skills_folder_and_it_applies_at_once() {
    let dir = skills_dir();
    // No SKILLS_DIR: no skills, and a run isn't shown the tool.
    let app = TestApp::with_env(vec![Step::Reply(text("ok")), Step::Reply(text("ok"))], &[("CEDAR_ADMIN_KEYS", KEY_A)]).await;
    let (_, list) = app.get("/v1/skills", KEY_A).await;
    assert_eq!(list["enabled"], false);
    assert_eq!(list["turned_off"], false);
    assert_eq!(list["dir"], Value::Null);
    let run = app.create_run(KEY_A, "hi").await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    let tools = app.llm.requests()[0]["tools"].clone();
    assert!(!tools.as_array().unwrap().iter().any(|t| t["name"] == "skill"), "no skills, no tool");

    // Only an absolute path to a folder that exists.
    let put = |body: Value| app.json(Method::PUT, "/v1/admin/settings", Some(KEY_A), Some(body));
    let (status, err) = put(json!({ "skills_dir": "relative/skills" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    let missing = dir.join("nope");
    let (status, _) = put(json!({ "skills_dir": missing.to_str().unwrap() })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let file = dir.join("monthly-report/SKILL.md");
    let (status, _) = put(json!({ "skills_dir": file.to_str().unwrap() })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A folder chosen applies to the next list and the next run, without a restart.
    let (status, settings) = put(json!({ "skills_dir": dir.to_str().unwrap() })).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["skills_dir"], dir.to_str().unwrap());
    assert_eq!(settings["defaults"]["skills_dir"], Value::Null);
    let (_, list) = app.get("/v1/skills", KEY_A).await;
    assert_eq!(list["enabled"], true);
    assert_eq!(list["dir"], dir.to_str().unwrap());
    assert_eq!(list["skills"].as_array().unwrap().len(), 2);
    let run = app.create_run_with(KEY_A, json!({ "prompt": "the report", "skills": ["monthly-report"] })).await;
    app.wait_status(KEY_A, run["id"].as_str().unwrap(), "completed").await;
    assert!(system(&app, 1).contains("scripts/aggregate.py"), "the named skill's instructions are in the prompt");

    // null goes back to SKILLS_DIR (here: none).
    let (status, settings) = put(json!({ "skills_dir": null })).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["skills_dir"], Value::Null);
    let (_, list) = app.get("/v1/skills", KEY_A).await;
    assert_eq!(list["enabled"], false);

    // Only admins choose it.
    let (status, _) = app.json(Method::PUT, "/v1/admin/settings", Some(KEY_B), Some(json!({ "skills_dir": dir.to_str().unwrap() }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_admin_writes_a_skill_and_the_next_run_has_it() {
    let dir = skills_dir();
    let app = TestApp::with_env(
        vec![Step::Reply(text("ok"))],
        &[("SKILLS_DIR", dir.to_str().unwrap()), ("CEDAR_ADMIN_KEYS", KEY_A)],
    )
    .await;
    let new = json!({
        "name": "tidy-notes",
        "description": "Tidy meeting notes, actions first. Use after a meeting.",
        "instructions": "# Tidy notes\n\nList the actions first, each with who and when.",
    });

    // Only an admin key writes skills.
    let (status, _) = app.json(Method::POST, "/v1/admin/skills", Some(KEY_B), Some(new.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, made) = app.json(Method::POST, "/v1/admin/skills", Some(KEY_A), Some(new.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["name"], "tidy-notes");
    assert_eq!(made["enabled"], true);
    assert_eq!(made["instructions"], "# Tidy notes\n\nList the actions first, each with who and when.");
    assert!(dir.join("tidy-notes/SKILL.md").is_file());
    let (status, _) = app.json(Method::POST, "/v1/admin/skills", Some(KEY_A), Some(new)).await;
    assert_eq!(status, StatusCode::CONFLICT, "a second skill of that name");

    // Every key's list has it, and a run that names it has its instructions.
    let (_, list) = app.get("/v1/skills", KEY_B).await;
    assert!(list["skills"].as_array().unwrap().iter().any(|s| s["name"] == "tidy-notes"), "{list}");
    let run = app.create_run_with(KEY_B, json!({ "prompt": "tidy these", "skills": ["tidy-notes"] })).await;
    app.wait_status(KEY_B, run["id"].as_str().unwrap(), "completed").await;
    assert!(system(&app, 0).contains("each with who and when"));

    // Editing keeps the rest of the skill: its metadata and its files.
    let app = &app;
    let edit = |name: &str, body: Value| {
        let path = format!("/v1/admin/skills/{name}");
        async move { app.json(Method::PUT, &path, Some(KEY_A), Some(body)).await }
    };
    let (status, edited) = edit("monthly-report", json!({ "description": "The monthly report.", "instructions": "Run the script." })).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["description"], "The monthly report.");
    assert_eq!(edited["version"], "1.2.0");
    assert_eq!(edited["files"].as_array().unwrap().len(), 2);
    let (status, _) = edit("nope", json!({ "description": "d", "instructions": "i" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, err) = edit("monthly-report", json!({ "description": "", "instructions": "i" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    let (status, _) = app.json(Method::POST, "/v1/admin/skills", Some(KEY_A), Some(json!({ "name": "Not A Name", "description": "d", "instructions": "i" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Deleting moves the folder aside; the next list doesn't have it, and only an admin may.
    let (status, _) = app.json(Method::DELETE, "/v1/admin/skills/tidy-notes", Some(KEY_B), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, gone) = app.json(Method::DELETE, "/v1/admin/skills/tidy-notes", Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    assert!(dir.join(gone["kept"].as_str().unwrap()).join("SKILL.md").is_file());
    let (_, list) = app.get("/v1/skills", KEY_A).await;
    assert!(!list["skills"].as_array().unwrap().iter().any(|s| s["name"] == "tidy-notes"), "{list}");
    assert!(!list["left_out"].to_string().contains(".deleted"), "the deleted skills aren't a folder left out: {list}");
    let (status, _) = app.json(Method::DELETE, "/v1/admin/skills/tidy-notes", Some(KEY_A), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn writing_a_skill_needs_a_skills_folder() {
    let app = TestApp::with_env(vec![], &[("CEDAR_ADMIN_KEYS", KEY_A)]).await;
    let body = json!({ "name": "tidy-notes", "description": "d", "instructions": "i" });
    let (status, err) = app.json(Method::POST, "/v1/admin/skills", Some(KEY_A), Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
}
