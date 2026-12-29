//! Test doubles and a small HTTP harness shared by the integration tests.
#![allow(dead_code)]

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use cedar::api::{self, AppState};
use cedar::browser::{Browser, BrowserFactory};
use cedar::computer::{Computer, ComputerFactory};
use cedar::config::Config;
use cedar::llm::{LlmClient, LlmResponse, LlmRouter, MessageRequest};
use cedar::models::{ModelEntry, Usage};
use cedar::openshell::Denial;
use cedar::policy::Endpoint;
use cedar::sandbox::{
    check_workspace_path, ExecOutput, FileContent, Runtime, Sandbox, SandboxFactory, SandboxFatal,
    ToolRun, WorkspaceFile, WorkspaceListing, WorkspaceMissing,
};
use cedar::store::Store;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tower::ServiceExt;
use uuid::Uuid;

// -- scripted LLM ----------------------------------------------------------------------------

#[derive(Clone)]
pub enum Step {
    Reply(LlmResponse),
    /// Like `Reply`, but never consumed: every later call gets the same response.
    Repeat(LlmResponse),
    Error(&'static str),
    /// Never returns; the run has to be cancelled (or time out).
    Block,
    /// Returns once the semaphore has a permit.
    Gate(Arc<Semaphore>, LlmResponse),
    Panic,
}

#[derive(Default)]
pub struct ScriptedLlm {
    script: Mutex<VecDeque<Step>>,
    pub requests: Mutex<Vec<Value>>,
}

impl ScriptedLlm {
    pub fn new(steps: Vec<Step>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(steps.into()),
            requests: Mutex::new(vec![]),
        })
    }

    pub fn call_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// A snapshot of every request made so far (cloned, so no lock is held by the caller).
    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl LlmClient for ScriptedLlm {
    async fn create_message(&self, req: &MessageRequest<'_>) -> Result<LlmResponse> {
        self.requests.lock().unwrap().push(json!({
            "model": req.model, "system": req.system, "max_tokens": req.max_tokens,
            "reasoning_effort": req.reasoning_effort,
            "tools": req.tools, "messages": req.messages,
        }));
        let step = {
            let mut script = self.script.lock().unwrap();
            match script.front() {
                Some(Step::Repeat(r)) => Step::Reply(r.clone()),
                _ => script
                    .pop_front()
                    .ok_or_else(|| anyhow!("script exhausted"))?,
            }
        };
        match step {
            Step::Reply(r) | Step::Repeat(r) => Ok(r),
            Step::Error(m) => Err(anyhow!(m)),
            Step::Block => std::future::pending().await,
            Step::Gate(gate, r) => {
                gate.acquire().await.unwrap().forget();
                Ok(r)
            }
            Step::Panic => panic!("scripted panic"),
        }
    }
}

pub fn reply(content: Vec<Value>, stop_reason: &str) -> LlmResponse {
    LlmResponse {
        content,
        stop_reason: Some(stop_reason.into()),
        usage: Usage {
            input_tokens: 10,
            output_tokens: 5,
        },
        reasoning: None,
    }
}

pub fn text(t: &str) -> LlmResponse {
    reply(vec![json!({ "type": "text", "text": t })], "end_turn")
}

pub fn tool_use(id: &str, name: &str, input: Value) -> LlmResponse {
    reply(
        vec![json!({ "type": "tool_use", "id": id, "name": name, "input": input })],
        "tool_use",
    )
}

// -- fake sandbox ----------------------------------------------------------------------------

/// How many pages every PDF has for the fake `cedar-render-pages`.
pub const FAKE_PDF_PAGES: usize = 3;

/// A workspace's files, shared by every sandbox that mounts it.
pub type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Commands with special meaning: `curl https://HOST/...` (on OpenShell, a connection the policy
/// refuses unless [`Sandbox::allow`] let `/usr/bin/curl` reach HOST:443), `fatal` (sandbox breaks),
/// `fail` (exit 1 with stderr),
/// `big` (output larger than the cap), the changed-files listing that follows `bash` and
/// `run_python` (it prints `changed`, one path per line), and `cedar-render-pages` (every PDF has
/// [`FAKE_PDF_PAGES`] pages, page N renders as `jpeg N`; a path containing `broken` fails), and
/// `cedar-read-document` (the text of the workspace file at its path, less the first `--from` bytes).
/// Anything else echoes `ran: <command>`.
#[derive(Default)]
pub struct FakeSandbox {
    pub files: Files,
    pub commands: Mutex<Vec<String>>,
    /// The workspace files the listing of changes reports.
    pub changed: Mutex<Vec<String>>,
    pub destroyed: AtomicBool,
    /// Paused for an idle conversation, and not resumed since.
    pub paused: AtomicBool,
    /// How many times it was resumed for a later run.
    pub resumes: AtomicUsize,
    /// Make `resume` fail, as for a container that is gone.
    pub gone: AtomicBool,
    /// The personal tool calls, in order.
    pub tool_calls: Mutex<Vec<ToolCallRecord>>,
    /// Connections refused since the last look (see `curl` in [`Sandbox::exec`]).
    pub refused: Mutex<Vec<Denial>>,
    /// What [`Sandbox::allow`] let through, in order.
    pub allowed: Mutex<Vec<Endpoint>>,
    /// Runs on OpenShell rather than Docker: the runtime saved when it was created.
    pub openshell: bool,
}

/// What a personal tool call was handed (see [`Sandbox::run_tool`]).
#[derive(Debug, Clone)]
pub struct ToolCallRecord {
    pub name: String,
    pub dir: std::path::PathBuf,
    pub entry: String,
    pub input: Value,
    pub env: Vec<(String, String)>,
    pub hosts: Vec<String>,
}

impl FakeSandbox {
    /// `mkdir -p -- 'DIR' && ffmpeg ... -i './PATH' ... 'DIR'/%05d.wav && ls -1 -- 'DIR'`, as
    /// `transcribe_audio` sends it: a workspace file that is a WAV file becomes the one part
    /// `DIR/00000.wav`; anything else is not a recording.
    fn ffmpeg(&self, command: &str) -> ExecOutput {
        let quoted = |after: &str| {
            let rest = &command[command.find(after).unwrap() + after.len()..];
            rest[..rest.find('\'').unwrap()].to_string()
        };
        let dir = quoted("mkdir -p -- '");
        let path = quoted(" -i '");
        let path = path.strip_prefix("./").unwrap_or(&path);
        let mut files = self.files.lock().unwrap();
        match files.get(path).filter(|bytes| bytes.starts_with(b"RIFF")).cloned() {
            Some(bytes) => {
                files.insert(format!("{dir}/00000.wav"), bytes);
                ExecOutput { stdout: b"00000.wav\n".to_vec(), stdout_total: 10, exit_code: Some(0), ..Default::default() }
            }
            None => {
                let err = format!("{path}: Invalid data found when processing input");
                ExecOutput { stderr_total: err.len(), stderr: err.into_bytes(), exit_code: Some(1), ..Default::default() }
            }
        }
    }

    /// `… ffmpeg … -i 'SOURCE.wav' -c:a CODEC … 'PATH'`, as cedar has speech encoded: the file is
    /// the codec's name and what the source held.
    fn encode_sound(&self, command: &str) -> ExecOutput {
        let quoted: Vec<&str> = command.split('\'').collect();
        let (source, path) = (quoted[quoted.len() - 4], quoted[quoted.len() - 2]);
        let codec = command.split(" -c:a ").nth(1).unwrap().split(' ').next().unwrap();
        let mut files = self.files.lock().unwrap();
        let wav = files.get(source).cloned().unwrap_or_else(|| panic!("{source} was not written first"));
        assert!(wav.starts_with(b"RIFF"));
        files.insert(path.strip_prefix("./").unwrap_or(path).to_string(), [codec.as_bytes(), &wav].concat());
        ExecOutput { exit_code: Some(0), ..Default::default() }
    }

    /// `cedar-read-document [--from 'N'] -- 'PATH'`: what the real command does with the text of a
    /// document and nothing of its formats. It prints the text of the workspace file, less its first N
    /// bytes, or says that N is not before the end of it.
    fn read_document(&self, command: &str, max_output: usize) -> ExecOutput {
        let quoted = |after: &str| {
            command
                .split(after)
                .nth(1)
                .map(|rest| rest[..rest.find('\'').unwrap()].to_string())
        };
        let path = quoted(" -- '").unwrap();
        let from: usize = quoted(" --from '").map_or(0, |n| n.parse().unwrap());
        let failure = |message: String| ExecOutput {
            stderr_total: message.len(),
            stderr: message.into_bytes(),
            exit_code: Some(1),
            ..Default::default()
        };
        let Some(text) = self.files.lock().unwrap().get(&path).cloned() else {
            return failure(format!("{path}: no such file"));
        };
        if from > 0 && from >= text.len() {
            return failure(format!(
                "from {from} is at or past the end of the text, which is {} bytes long",
                text.len()
            ));
        }
        let rest = &text[from..];
        ExecOutput {
            stdout: rest[..rest.len().min(max_output)].to_vec(),
            stdout_total: rest.len(),
            exit_code: Some(0),
            ..Default::default()
        }
    }

    /// `cedar-render-pages --pages N --max-side PX --out 'DIR' -- 'PATH'`, as cedar sends it.
    fn render_pages(&self, command: &str) -> ExecOutput {
        let words: Vec<&str> = command.split_whitespace().collect();
        let arg = |flag: &str| {
            let i = words.iter().position(|w| *w == flag).unwrap();
            words[i + 1].trim_matches('\'')
        };
        if command.contains("broken") {
            return ExecOutput {
                stderr: b"cannot open it as a PDF".to_vec(),
                stderr_total: 23,
                exit_code: Some(1),
                ..Default::default()
            };
        }
        let pages: usize = arg("--pages").parse().unwrap();
        let out = arg("--out");
        let mut images = Vec::new();
        for n in 1..=pages.min(FAKE_PDF_PAGES) {
            let path = format!("{out}/page-{n}.jpg");
            self.files
                .lock()
                .unwrap()
                .insert(path.clone(), format!("jpeg {n}").into_bytes());
            images.push(path);
        }
        let report = json!({ "page_count": FAKE_PDF_PAGES, "images": images }).to_string();
        ExecOutput {
            stdout_total: report.len(),
            stdout: report.into_bytes(),
            exit_code: Some(0),
            ..Default::default()
        }
    }
}

#[async_trait]
impl Sandbox for FakeSandbox {
    fn runtime(&self) -> Runtime {
        if self.openshell {
            Runtime::OpenShell
        } else {
            Runtime::Docker
        }
    }

    async fn exec(
        &self,
        command: &str,
        _timeout: Duration,
        max_output: usize,
    ) -> Result<ExecOutput> {
        self.commands.lock().unwrap().push(command.to_string());
        if let Some(url) = command.strip_prefix("curl ").filter(|_| self.openshell) {
            let host = url
                .trim_start_matches("https://")
                .split('/')
                .next()
                .unwrap_or_default()
                .to_string();
            let endpoint = Endpoint {
                binary: "/usr/bin/curl".into(),
                host: host.clone(),
                port: 443,
            };
            if self.allowed.lock().unwrap().contains(&endpoint) {
                let out = format!("fetched {host}");
                return Ok(ExecOutput {
                    stdout_total: out.len(),
                    stdout: out.into_bytes(),
                    exit_code: Some(0),
                    ..Default::default()
                });
            }
            self.refused.lock().unwrap().push(Denial {
                binary: Some("/usr/bin/curl".into()),
                host: host.clone(),
                port: 443,
                what: "connect".into(),
                reason: Some("transparent_tcp_policy_denied".into()),
                at: 0.0,
            });
            let err = format!("curl: (7) Failed to connect to {host} port 443");
            return Ok(ExecOutput {
                stderr_total: err.len(),
                stderr: err.into_bytes(),
                exit_code: Some(7),
                ..Default::default()
            });
        }
        match command {
            "fatal" => Err(SandboxFatal("wedged".into()).into()),
            "fail" => Ok(ExecOutput {
                stdout: b"partial".to_vec(),
                stderr: b"boom".to_vec(),
                stdout_total: 7,
                stderr_total: 4,
                exit_code: Some(1),
            }),
            "big" => Ok(ExecOutput {
                stdout: vec![b'x'; max_output],
                stdout_total: 100_000,
                exit_code: Some(0),
                ..Default::default()
            }),
            render if render.starts_with("cedar-render-pages ") => Ok(self.render_pages(render)),
            read if read.starts_with("cedar-read-document ") => {
                Ok(self.read_document(read, max_output))
            }
            encode if encode.contains(" -c:a lib") => Ok(self.encode_sound(encode)),
            decode if decode.contains(" ffmpeg -nostdin ") => Ok(self.ffmpeg(decode)),
            listing if listing.contains(" -newer ") => {
                let out = self.changed.lock().unwrap().join("\n");
                Ok(ExecOutput {
                    stdout_total: out.len(),
                    stdout: out.into_bytes(),
                    exit_code: Some(0),
                    ..Default::default()
                })
            }
            other => {
                let out = format!("ran: {other}");
                Ok(ExecOutput {
                    stdout_total: out.len(),
                    stdout: out.into_bytes(),
                    exit_code: Some(0),
                    ..Default::default()
                })
            }
        }
    }

    async fn read_file(&self, path: &str, max_bytes: usize) -> Result<FileContent> {
        let files = self.files.lock().unwrap();
        let bytes = files.get(path).ok_or_else(|| {
            anyhow!("head: cannot open '{path}' for reading: No such file or directory")
        })?;
        Ok(FileContent {
            bytes: bytes[..bytes.len().min(max_bytes)].to_vec(),
            truncated: bytes.len() > max_bytes,
        })
    }

    async fn write_file(&self, path: &str, content: &[u8]) -> Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.to_string(), content.to_vec());
        Ok(())
    }

    /// Echoes `tool <name>: <input>`; a tool named `failing_tool` exits 1 with stderr.
    async fn run_tool(
        &self,
        call: &ToolRun<'_>,
        _timeout: Duration,
        _max_output: usize,
    ) -> Result<ExecOutput> {
        let input: Value = serde_json::from_slice(call.input)?;
        self.tool_calls.lock().unwrap().push(ToolCallRecord {
            name: call.name.to_string(),
            dir: call.dir.to_path_buf(),
            entry: call.entry.to_string(),
            input: input.clone(),
            env: call.env.to_vec(),
            hosts: call.hosts.to_vec(),
        });
        if call.name == "failing_tool" {
            return Ok(ExecOutput {
                stderr: b"no credentials".to_vec(),
                stderr_total: 14,
                exit_code: Some(1),
                ..Default::default()
            });
        }
        let out = format!("tool {}: {input}", call.name);
        Ok(ExecOutput {
            stdout_total: out.len(),
            stdout: out.into_bytes(),
            exit_code: Some(0),
            ..Default::default()
        })
    }

    async fn denials(&self, _since: std::time::SystemTime) -> Result<Vec<Denial>> {
        Ok(std::mem::take(&mut *self.refused.lock().unwrap()))
    }

    async fn allow(&self, endpoints: &[Endpoint]) -> Result<()> {
        let mut allowed = self.allowed.lock().unwrap();
        for e in endpoints {
            if !allowed.contains(e) {
                allowed.push(e.clone());
            }
        }
        Ok(())
    }

    async fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    async fn resume(&self) -> Result<()> {
        if self.gone.load(Ordering::SeqCst) || self.destroyed.load(Ordering::SeqCst) {
            return Err(anyhow!("no such container"));
        }
        self.paused.store(false, Ordering::SeqCst);
        self.resumes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn destroy(&self) {
        self.destroyed.store(true, Ordering::SeqCst);
    }
}

/// Workspaces are shared file maps, so a continuation sees the files its parent wrote.
pub struct FakeFactory {
    pub created: Mutex<Vec<(Uuid, Arc<FakeSandbox>)>>,
    pub workspaces: Mutex<HashMap<Uuid, Files>>,
    pub removed_workspaces: Mutex<Vec<Uuid>>,
    pub cleanups: AtomicUsize,
    pub healthy: AtomicBool,
    /// Make `create` fail with an error full of "internal" detail.
    pub fail_create: AtomicBool,
    /// Tool environments set up: (tool, requirements).
    pub tool_setups: Mutex<Vec<(String, Vec<String>)>>,
    pub removed_tool_envs: Mutex<Vec<String>>,
    /// The app's store, for the saved `sandbox_runtime` (on any platform: it is a fake).
    pub store: std::sync::OnceLock<Store>,
    /// Make switching to OpenShell fail, as without a gateway.
    pub openshell_down: AtomicBool,
    /// Act as with encryption on: workspaces are sealed, and OpenShell is off.
    pub sealing: AtomicBool,
    /// Files every new workspace starts with (see [`FakeFactory::seed`]).
    pub seeds: Mutex<HashMap<String, Vec<u8>>>,
    /// Workspaces sealed at the end of a run, in order.
    pub sealed: Mutex<Vec<Uuid>>,
}

impl FakeFactory {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            created: Mutex::new(vec![]),
            workspaces: Mutex::default(),
            removed_workspaces: Mutex::default(),
            cleanups: AtomicUsize::new(0),
            healthy: AtomicBool::new(true),
            fail_create: AtomicBool::new(false),
            tool_setups: Mutex::default(),
            removed_tool_envs: Mutex::default(),
            store: std::sync::OnceLock::new(),
            openshell_down: AtomicBool::new(false),
            sealing: AtomicBool::new(false),
            seeds: Mutex::default(),
            sealed: Mutex::default(),
        })
    }

    /// Put a file into every workspace created from now on, as if it had been attached.
    pub fn seed(&self, path: &str, content: Vec<u8>) {
        self.seeds.lock().unwrap().insert(path.to_string(), content);
    }

    pub fn sandbox(&self, index: usize) -> Arc<FakeSandbox> {
        self.created.lock().unwrap()[index].1.clone()
    }

    fn workspace_files(&self, workspace_id: Uuid) -> Result<Files> {
        self.workspaces
            .lock()
            .unwrap()
            .get(&workspace_id)
            .cloned()
            .ok_or_else(|| WorkspaceMissing.into())
    }

    pub fn all_destroyed(&self) -> bool {
        self.created
            .lock()
            .unwrap()
            .iter()
            .all(|(_, s)| s.destroyed.load(Ordering::SeqCst))
    }
}

#[async_trait]
impl SandboxFactory for FakeFactory {
    async fn create(&self, run_id: Uuid, workspace_id: Uuid) -> Result<Arc<dyn Sandbox>> {
        if self.fail_create.load(Ordering::SeqCst) {
            return Err(anyhow!(
                "dial unix /Users/someone/.docker/run/docker.sock: connect: no such file"
            ));
        }
        let files = self
            .workspaces
            .lock()
            .unwrap()
            .entry(workspace_id)
            .or_default()
            .clone();
        for (path, content) in self.seeds.lock().unwrap().iter() {
            files.lock().unwrap().entry(path.clone()).or_insert_with(|| content.clone());
        }
        let sandbox = Arc::new(FakeSandbox {
            files,
            openshell: self.runtime().await == Runtime::OpenShell,
            ..Default::default()
        });
        self.created.lock().unwrap().push((run_id, sandbox.clone()));
        Ok(sandbox)
    }

    async fn seal_workspace(&self, workspace_id: Uuid) -> Result<()> {
        self.sealed.lock().unwrap().push(workspace_id);
        Ok(())
    }

    async fn cleanup_orphans(&self) -> Result<usize> {
        self.cleanups.fetch_add(1, Ordering::SeqCst);
        Ok(0)
    }

    async fn remove_workspace(&self, workspace_id: Uuid) -> Result<()> {
        self.workspaces.lock().unwrap().remove(&workspace_id);
        self.removed_workspaces.lock().unwrap().push(workspace_id);
        Ok(())
    }

    async fn list_workspaces(&self) -> Result<Vec<Uuid>> {
        Ok(self.workspaces.lock().unwrap().keys().copied().collect())
    }

    async fn list_workspace_files(&self, workspace_id: Uuid) -> Result<WorkspaceListing> {
        let files = self.workspace_files(workspace_id)?;
        let files = files.lock().unwrap();
        let mut files: Vec<WorkspaceFile> = files
            .iter()
            .map(|(path, bytes)| WorkspaceFile {
                path: path.clone(),
                size: bytes.len() as u64,
                modified_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(WorkspaceListing {
            files,
            truncated: false,
        })
    }

    async fn read_workspace_file(
        &self,
        workspace_id: Uuid,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<FileContent>> {
        check_workspace_path(path)?;
        let files = self.workspace_files(workspace_id)?;
        let files = files.lock().unwrap();
        Ok(files.get(path).map(|bytes| FileContent {
            bytes: bytes[..bytes.len().min(max_bytes)].to_vec(),
            truncated: bytes.len() > max_bytes,
        }))
    }

    async fn health(&self) -> Result<()> {
        if self.healthy.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(anyhow!("docker is down"))
        }
    }

    async fn runtime(&self) -> Runtime {
        match self.store.get() {
            Some(store) => cedar::sandbox::saved_runtime(store)
                .await
                .unwrap()
                .unwrap_or(Runtime::Docker),
            None => Runtime::Docker,
        }
    }

    fn sealing(&self) -> bool {
        self.sealing.load(Ordering::SeqCst)
    }

    async fn check_runtime(&self, runtime: Runtime) -> Result<()> {
        if runtime == Runtime::OpenShell && self.openshell_down.load(Ordering::SeqCst) {
            return Err(anyhow!("the OpenShell gateway is not answering"));
        }
        Ok(())
    }

    async fn setup_tool(&self, name: &str, requirements: &[String]) -> Result<String> {
        self.tool_setups
            .lock()
            .unwrap()
            .push((name.to_string(), requirements.to_vec()));
        Ok("Successfully installed".into())
    }

    async fn remove_tool_env(&self, name: &str) -> Result<()> {
        self.removed_tool_envs
            .lock()
            .unwrap()
            .push(name.to_string());
        Ok(())
    }
}

// -- fake browser ----------------------------------------------------------------------------

/// Answers every request with a page whose text echoes the request, so tests can see what
/// reached the browser. A click on ref 99 fails like the driver does for a stale ref.
#[derive(Default)]
pub struct FakeBrowser {
    pub requests: Mutex<Vec<Value>>,
}

#[async_trait]
impl Browser for FakeBrowser {
    async fn call(&self, request: &Value, _timeout: Duration) -> Result<Value> {
        self.requests.lock().unwrap().push(request.clone());
        if request["ref"] == 99 {
            return Err(anyhow!(
                "[99] is not on the current page; take a snapshot to see what is"
            ));
        }
        Ok(json!({
            "url": "https://example.com/listing",
            "title": "A listing",
            "status": 200,
            "text": format!("# A listing\n[1] button \"Show all reviews\"\nlast request: {request}"),
            "visible_chars": 40,
        }))
    }
}

#[derive(Default)]
pub struct FakeBrowserFactory {
    pub created: Mutex<Vec<(Uuid, Arc<FakeBrowser>)>>,
    pub destroyed: Mutex<Vec<Uuid>>,
    pub cleanups: AtomicUsize,
    pub unhealthy: AtomicBool,
}

impl FakeBrowserFactory {
    pub fn browser(&self, index: usize) -> Arc<FakeBrowser> {
        self.created.lock().unwrap()[index].1.clone()
    }
}

#[async_trait]
impl BrowserFactory for FakeBrowserFactory {
    async fn create(&self, run_id: Uuid) -> Result<Arc<dyn Browser>> {
        let browser = Arc::new(FakeBrowser::default());
        self.created.lock().unwrap().push((run_id, browser.clone()));
        Ok(browser)
    }

    async fn destroy(&self, run_id: Uuid) {
        self.destroyed.lock().unwrap().push(run_id);
    }

    async fn cleanup_orphans(&self) -> Result<usize> {
        self.cleanups.fetch_add(1, Ordering::SeqCst);
        Ok(0)
    }

    async fn health(&self) -> Result<()> {
        if self.unhealthy.load(Ordering::SeqCst) {
            Err(anyhow!("browser image is missing"))
        } else {
            Ok(())
        }
    }
}

// -- fake computer ---------------------------------------------------------------------------

/// A 1280x800 screen that answers every request with the same small screenshot and records
/// what reached it. A click at x = 13 fails like the driver does.
#[derive(Default)]
pub struct FakeComputer {
    pub requests: Mutex<Vec<Value>>,
}

/// The base64 the fake screen's screenshot is made of.
pub const FAKE_SCREENSHOT: &str = "c2NyZWVu";

#[async_trait]
impl Computer for FakeComputer {
    fn screen(&self) -> (u32, u32) {
        (1280, 800)
    }

    async fn call(&self, request: &Value, _timeout: Duration) -> Result<Value> {
        self.requests.lock().unwrap().push(request.clone());
        if request["x"] == 13 {
            return Err(anyhow!("xdotool: the pointer could not be moved"));
        }
        Ok(json!({
            "image": FAKE_SCREENSHOT,
            "media_type": "image/png",
            "width": request["width"].as_u64().unwrap_or(1280),
            "height": request["height"].as_u64().unwrap_or(800),
            "screen": [1280, 800],
            "pointer": [request["x"].as_u64().unwrap_or(640), request["y"].as_u64().unwrap_or(400)],
            "window": "Untitled 1 - LibreOffice Calc",
        }))
    }
}

#[derive(Default)]
pub struct FakeComputerFactory {
    /// The run and the workspace each computer was started for.
    pub created: Mutex<Vec<(Uuid, Uuid, Arc<FakeComputer>)>>,
    pub destroyed: Mutex<Vec<Uuid>>,
    pub cleanups: AtomicUsize,
    pub unhealthy: AtomicBool,
}

impl FakeComputerFactory {
    pub fn computer(&self, index: usize) -> Arc<FakeComputer> {
        self.created.lock().unwrap()[index].2.clone()
    }
}

#[async_trait]
impl ComputerFactory for FakeComputerFactory {
    async fn create(&self, run_id: Uuid, workspace_id: Uuid) -> Result<Arc<dyn Computer>> {
        let computer = Arc::new(FakeComputer::default());
        self.created
            .lock()
            .unwrap()
            .push((run_id, workspace_id, computer.clone()));
        Ok(computer)
    }

    async fn destroy(&self, run_id: Uuid) {
        self.destroyed.lock().unwrap().push(run_id);
    }

    async fn cleanup_orphans(&self) -> Result<usize> {
        self.cleanups.fetch_add(1, Ordering::SeqCst);
        Ok(0)
    }

    async fn health(&self) -> Result<()> {
        if self.unhealthy.load(Ordering::SeqCst) {
            Err(anyhow!("computer image is missing"))
        } else {
            Ok(())
        }
    }
}

// -- HTTP harness ----------------------------------------------------------------------------

pub const KEY_A: &str = "key-a";
pub const KEY_B: &str = "key-b";
/// The one registered model of a test app: the scripted client answers for it. Its reasoning
/// levels let tests ask for one.
pub const TEST_MODEL: &str = "test-model";
pub const TEST_MODEL_LEVELS: [&str; 3] = ["none", "low", "high"];

/// Register a model (without a server check) so runs can name it. `TEST_MODEL` takes images
/// and PDFs, so the attachment tests can send some; any other takes none.
pub async fn register_model(store: &Store, id: &str, name: &str, levels: &[&str]) -> ModelEntry {
    let now = chrono::Utc::now();
    store
        .upsert_model(&ModelEntry {
            id: id.into(),
            label: id.into(),
            model: name.into(),
            base_url: format!("http://{id}.test/v1"),
            reasoning_levels: levels.iter().map(|l| l.to_string()).collect(),
            default_reasoning: None,
            multimodal: id == TEST_MODEL,
            video: false,
            max_tokens: cedar::models::DEFAULT_MAX_TOKENS,
            context_window: None,
            is_default: false,
            price: None,
            position: 0,
            listed_models: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap()
}

#[derive(Clone)]
pub struct TestApp {
    pub state: AppState,
    pub router: Router,
    pub llm: Arc<ScriptedLlm>,
    pub factory: Arc<FakeFactory>,
    pub browsers: Arc<FakeBrowserFactory>,
    pub computers: Arc<FakeComputerFactory>,
}

#[derive(Debug, Clone)]
pub struct SseEvent {
    pub id: i64,
    pub event: String,
    pub data: Value,
}

/// A server nobody runs: connections are refused at once.
const NOBODY: &str = "http://127.0.0.1:1/mcp";

pub fn test_config(extra: &[(&str, &str)]) -> Config {
    let mut env: HashMap<String, String> = [
        ("CEDAR_API_KEYS", "key-a,key-b"),
        ("MAX_ACTIVE_RUNS_PER_KEY", "10"),
        ("MAX_TURNS_CAP", "10"),
        // A desktop in a container unless a test says otherwise, whatever this build can drive.
        ("COMPUTER_RUNTIME", "docker"),
        // Off here, so a scripted reply isn't spent on them; tests/memory.rs turns them on.
        ("MEMORY_EXTRACT", "off"),
        ("MEMORY_EXPERIENCE", "off"),
        ("MEMORY_CONSOLIDATE", "off"),
        // Google's MCP servers are down unless a test stands in for them (tests/mcp.rs).
        ("GMAIL_MCP_URL", NOBODY),
        ("CALENDAR_MCP_URL", NOBODY),
        ("DRIVE_MCP_URL", NOBODY),
        ("SHEETS_MCP_URL", NOBODY),
        ("SLIDES_MCP_URL", NOBODY),
        ("TASKS_MCP_URL", NOBODY),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Config::from_lookup(|k| env.get(k).cloned()).unwrap()
}

impl TestApp {
    pub async fn new(script: Vec<Step>) -> Self {
        Self::with_env(script, &[]).await
    }

    pub async fn with_env(script: Vec<Step>, extra: &[(&str, &str)]) -> Self {
        let store = Store::connect_memory().await.unwrap();
        Self::build(store, ScriptedLlm::new(script), FakeFactory::new(), extra).await
    }

    /// An app over `store` whose model `test-model` (registered if it isn't yet) is answered by
    /// the scripted client. The registry is loaded, as `main.rs` does.
    pub async fn build(
        store: Store,
        llm: Arc<ScriptedLlm>,
        factory: Arc<FakeFactory>,
        extra: &[(&str, &str)],
    ) -> Self {
        if store.get_model(TEST_MODEL).await.unwrap().is_none() {
            register_model(&store, TEST_MODEL, TEST_MODEL, &TEST_MODEL_LEVELS).await;
        }
        let _ = factory.store.set(store.clone());
        let clients = Arc::new(LlmRouter::new());
        clients.set(TEST_MODEL, llm.clone());
        let browsers = Arc::new(FakeBrowserFactory::default());
        let computers = Arc::new(FakeComputerFactory::default());
        let state = AppState::with_containers(
            test_config(extra),
            store,
            clients,
            factory.clone(),
            browsers.clone(),
            // The one fake stands in for both: desktops in containers and the user's own
            // computer (`computer_runtime` says which a run gets).
            computers.clone(),
            Some(computers.clone()),
        )
        .unwrap();
        state.integrations.reload().await.unwrap();
        // As `main` does: deliver webhooks in the background.
        state.webhooks.start();
        let router = api::router(state.clone());
        Self {
            state,
            router,
            llm,
            factory,
            browsers,
            computers,
        }
    }

    /// Run the sandboxes of later runs on OpenShell, as an admin does in Settings → Advanced.
    pub async fn use_openshell(&self) {
        cedar::sandbox::set_runtime(&self.state.store, Some(Runtime::OpenShell))
            .await
            .unwrap();
    }

    /// Register another model that the scripted client answers for.
    pub async fn register(&self, id: &str, name: &str, levels: &[&str]) {
        register_model(&self.state.store, id, name, levels).await;
        self.state.llm.set(id, self.llm.clone());
        self.state.integrations.reload().await.unwrap();
    }

    pub async fn call(
        &self,
        method: Method,
        uri: &str,
        key: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, axum::http::HeaderMap, String) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(key) = key {
            req = req.header("authorization", format!("Bearer {key}"));
        }
        let body = match body {
            Some(v) => {
                req = req.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let resp = self
            .router
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let (parts, body) = resp.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (
            parts.status,
            parts.headers,
            String::from_utf8(bytes.to_vec()).unwrap(),
        )
    }

    pub async fn json(
        &self,
        method: Method,
        uri: &str,
        key: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, _, text) = self.call(method, uri, key, body).await;
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))
        };
        (status, value)
    }

    pub async fn get(&self, uri: &str, key: &str) -> (StatusCode, Value) {
        self.json(Method::GET, uri, Some(key), None).await
    }

    pub async fn create_run(&self, key: &str, prompt: &str) -> Value {
        self.create_run_with(key, json!({ "prompt": prompt })).await
    }

    pub async fn create_run_with(&self, key: &str, body: Value) -> Value {
        let (status, run) = self
            .json(Method::POST, "/v1/runs", Some(key), Some(body))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{run}");
        run
    }

    /// Poll until the run's status is `want`, panicking after 5 seconds.
    pub async fn wait_status(&self, key: &str, id: &str, want: &str) -> Value {
        let mut last = Value::Null;
        for _ in 0..500 {
            let (status, run) = self.get(&format!("/v1/runs/{id}"), key).await;
            assert_eq!(status, StatusCode::OK, "{run}");
            if run["status"] == want {
                return run;
            }
            last = run;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("run {id} never reached {want}; last seen: {last}");
    }

    /// Poll until what the completed run learned has been noted, and return the run.
    pub async fn wait_noted(&self, key: &str, id: &str) -> Value {
        for _ in 0..500 {
            let run = self.wait_status(key, id, "completed").await;
            if run["noting"] == false {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("run {id} is still being noted");
    }

    /// Read a run's SSE stream to its end. `last_event_id` is sent as the `Last-Event-ID` header.
    pub async fn events(&self, key: &str, id: &str, last_event_id: Option<i64>) -> Vec<SseEvent> {
        let mut req = Request::builder()
            .uri(format!("/v1/runs/{id}/events"))
            .header("authorization", format!("Bearer {key}"));
        if let Some(n) = last_event_id {
            req = req.header("last-event-id", n.to_string());
        }
        let resp = self
            .router
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()["content-type"], "text/event-stream");
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        parse_sse(std::str::from_utf8(&bytes).unwrap())
    }
}

/// An SSE response read incrementally, so a test can observe events while a run is still going.
pub struct LiveStream {
    body: Body,
    buf: String,
}

impl LiveStream {
    pub async fn open(app: &TestApp, key: &str, id: &str, last_event_id: Option<i64>) -> Self {
        Self::open_uri(app, key, &format!("/v1/runs/{id}/events"), last_event_id).await
    }

    /// Any SSE route (`/v1/events` for the key's finished runs).
    pub async fn open_uri(app: &TestApp, key: &str, uri: &str, last_event_id: Option<i64>) -> Self {
        let mut req = Request::builder()
            .uri(uri)
            .header("authorization", format!("Bearer {key}"));
        if let Some(n) = last_event_id {
            req = req.header("last-event-id", n.to_string());
        }
        let resp = app
            .router
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        Self {
            body: resp.into_body(),
            buf: String::new(),
        }
    }

    /// The next event, or `None` once the server has closed the stream.
    pub async fn next_event(&mut self) -> Option<SseEvent> {
        loop {
            while let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                // Keep-alive comments don't parse into events; skip them.
                if let Some(event) = parse_sse(&block).pop() {
                    return Some(event);
                }
            }
            let frame = self.body.frame().await?.expect("stream error");
            if let Ok(data) = frame.into_data() {
                self.buf.push_str(std::str::from_utf8(&data).unwrap());
            }
        }
    }
}

pub fn parse_sse(raw: &str) -> Vec<SseEvent> {
    raw.split("\n\n")
        .filter_map(|block| {
            let (mut id, mut event, mut data) = (None, None, None);
            for line in block.lines() {
                if let Some(v) = line.strip_prefix("id:") {
                    id = Some(v.trim().parse().unwrap());
                } else if let Some(v) = line.strip_prefix("event:") {
                    event = Some(v.trim().to_string());
                } else if let Some(v) = line.strip_prefix("data:") {
                    data = Some(serde_json::from_str(v.trim()).unwrap());
                }
            }
            Some(SseEvent {
                id: id?,
                event: event?,
                data: data?,
            })
        })
        .collect()
}

pub fn kinds(events: &[SseEvent]) -> Vec<&str> {
    events.iter().map(|e| e.event.as_str()).collect()
}
