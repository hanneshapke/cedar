//! `computer`: work a desktop by looking at its screen and using its mouse and keyboard.
//!
//! The desktop runs in its own container for the run (see [`crate::computer`]); this tool checks
//! the model's request, passes it on, and returns the screenshot the driver took afterwards.
//! Positions are the model's, in the screenshot it was shown: when the server's `max_image_side`
//! is smaller than the screen, the screenshot is scaled down and positions are scaled back up
//! here, so the model never has to know.
//!
//! When the run's computer is the user's own (see [`crate::computer::Computers`]), the tool says
//! so ([`ComputerTool::native_definition`], which the agent offers in place of this tool's own),
//! has no `open` (the workspace is not on that computer), and takes the size of the screen from
//! the computer itself. Its replies also list what is on the screen to press or type into (see
//! [`crate::computer::Element`]), which a call can then name by number instead of a position.
//!
//! In a run that shows the user how (`guide`), the tool neither clicks nor types
//! ([`ComputerTool::guide_definition`]): it looks, and with `guide` shows the user one step,
//! pointing at where it happens, and waits until they have done it themselves.

use super::{Tool, ToolContext, ToolImage, ToolOutput};
use crate::computer::{ComputerSession, Element, GuideAnswer};
use crate::config::ComputerConfig;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// How long one call may take. Longer than anything the driver waits for itself (a ten second
/// `wait`, a long text typed out), so a timeout means the desktop is stuck.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
const ACTIONS: &str = "screenshot, click, move, drag, type, key, scroll, wait, or open";
const NATIVE_ACTIONS: &str = "screenshot, click, move, drag, type, key, scroll, or wait";
/// The longest instruction of one step.
const MAX_STEP_CHARS: usize = 400;

pub struct ComputerTool {
    /// The size of a container's screen in pixels; the user's own says its size when asked.
    screen: (u32, u32),
    /// Of the desktop in a container.
    description: String,
}

const NATIVE_DESCRIPTION: &str = "Work the user's own computer, the one they are sitting at, by \
     looking at its screen and using its mouse and keyboard: for something in an application \
     on their computer that no other tool can reach. This is their real computer with their \
     real files, accounts and open windows, not a sandbox: what you do there can't be taken \
     back, and the user is asked before your calls run. Do only what the user asked for. Don't \
     close or change what they have open beyond the task, and before anything that sends, \
     buys, deletes or overwrites, say what you are about to do and ask them first. If the \
     screen shows something unrelated and private, leave it alone and don't repeat it. Every \
     call returns a screenshot of the screen after the action. Positions are pixels in the \
     latest screenshot, x from its left edge and y from its top. Look before you act: start \
     with action \"screenshot\", aim at the middle of what you want to click, and check each \
     screenshot to see whether the action did what you meant before going on. Your other tools \
     (bash, the file tools) work in a separate sandbox and can't see this computer's files.";

const GUIDE_DESCRIPTION: &str = "Show the user how to do something on their own computer, the \
     one they are sitting at, one step at a time. You cannot click or type there: the user does \
     every step themselves, and you look at their screen and point. Start with action \
     \"screenshot\" to see the screen. Then give one step with action \"guide\": `text` says what \
     to do in one short sentence (\"Click Format in the menu bar\"), and `element` (a number from \
     the list under the latest screenshot) or `x`, `y`, `width` and `height` (a box in the \
     latest screenshot, in its pixels) says where, which is marked on their screen. The call \
     returns when the user says they did it or that they are stuck, with a new screenshot: check \
     in it that the step worked before you give the next one, and if it didn't, say what went \
     wrong and show the step again. One action per step; a step that only presses keys or types \
     needs no place. Stop when the task is done and say so. If the screen shows something \
     unrelated and private, leave it alone and don't repeat it. Your other tools work in a \
     separate sandbox and can't see this computer's files.";

impl ComputerTool {
    pub fn new(cfg: &ComputerConfig) -> Self {
        let net = if cfg.online() {
            "The desktop has internet access through its web browser."
        } else {
            "The desktop has no internet access."
        };
        Self {
            screen: (cfg.width, cfg.height),
            description: format!(
                "Work a desktop computer by looking at its screen and using its mouse and \
                 keyboard: for applications with windows (a spreadsheet or document in an \
                 office suite, a web browser, a file manager), when no other tool can do the \
                 job. Every call returns a screenshot of the screen after the action. Positions \
                 are pixels in the latest screenshot, x from its left edge and y from its top. \
                 Look before you act: start with action \"screenshot\", aim at the middle of \
                 what you want to click, and check each screenshot to see whether the action \
                 did what you meant before going on. The desktop keeps its windows between \
                 calls. It shares the workspace with your other tools, at /workspace: open a \
                 file there with action \"open\", and save what you want to keep there. {net}"
            ),
        }
    }
}

#[async_trait]
impl Tool for ComputerTool {
    fn name(&self) -> &str {
        "computer"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        full_schema()
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        Ok(self.call_output(ctx, input).await?.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let session = ctx
            .computer
            .as_ref()
            .ok_or_else(|| anyhow!("the computer is not available"))?;
        let native = session.native();
        if session.guide() {
            return guide(session, input, ctx.max_image_side).await;
        }
        if session.operate() {
            return operate(session, input, ctx.max_image_side).await;
        }
        if native && input["action"] == "open" {
            bail!("unknown action \"open\"; use {NATIVE_ACTIONS}");
        }
        let screen = if native { session.screen().await? } else { self.screen };
        let shown = shown_size(screen, ctx.max_image_side);
        let named = at_element(session, input, screen, shown)?;
        let mut request = request(named.as_ref().unwrap_or(input), screen, shown)?;
        if native {
            request["elements"] = json!(true);
        }
        let reply = session.call(&request, CALL_TIMEOUT).await?;
        output(session, &reply, screen, shown)
    }
}

/// `input` with the middle of the element it names as its `x` and `y`, when it names one in
/// place of a position.
fn at_element(session: &ComputerSession, input: &Value, screen: (u32, u32), shown: (u32, u32)) -> Result<Option<Value>> {
    let Some(number) = input.get("element").filter(|e| !e.is_null() && input["x"].is_null()) else {
        return Ok(None);
    };
    let element = named(session, number)?;
    let mut input = input.clone();
    input["x"] = rescale(u64::from(element.x + element.width / 2), screen.0, shown.0).into();
    input["y"] = rescale(u64::from(element.y + element.height / 2), screen.1, shown.1).into();
    Ok(Some(input))
}

/// The element of the latest screenshot's list that a call names.
fn named(session: &ComputerSession, number: &Value) -> Result<Element> {
    number
        .as_u64()
        .and_then(|n| session.element(n))
        .ok_or_else(|| anyhow!("`element` must be a number from the list under the latest screenshot; take a screenshot to see the list as it is now"))
}

/// How long an action's mark is on the screen before the action is made.
const PREVIEW: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 700 });
/// How far the pointer may be from where the last action left it without the user having moved
/// it, in the screen's units.
const POINTER_SLACK: i64 = 4;
/// The side of the box that marks an action at a position, in the screen's units.
const MARK_SIDE: u32 = 36;

/// A call in a run that does it while the user watches. An action is marked on their screen
/// before it is made; if they have moved the pointer since the last one, the run pauses until
/// they say to go on, and then looks again instead of acting on a screen it hasn't seen.
async fn operate(session: &ComputerSession, input: &Value, max_image_side: u32) -> Result<ToolOutput> {
    if input["action"] == "open" {
        bail!("unknown action \"open\"; use {NATIVE_ACTIONS}");
    }
    let screen = session.looked_at_screen(CALL_TIMEOUT).await?;
    let shown = shown_size(screen, max_image_side);
    let on_display = |mut request: Value| {
        if let Some(display) = session.display() {
            request["display"] = json!(display);
        }
        request
    };
    let element = match input.get("element").filter(|e| !e.is_null() && input["x"].is_null()) {
        Some(number) => Some(named(session, number)?),
        None => None,
    };
    let placed = at_element(session, input, screen, shown)?;
    let mut call = on_display(request(placed.as_ref().unwrap_or(input), screen, shown)?);
    call["elements"] = json!(true);
    let acts = !matches!(input["action"].as_str(), Some("screenshot" | "wait"));
    let mut took_over = false;
    if acts {
        if let Some(left) = session.pointer_left() {
            let now = session.call(&on_display(json!({ "action": "pointer" })), CALL_TIMEOUT).await?;
            took_over = match (now["pointer"][0].as_i64(), now["pointer"][1].as_i64()) {
                (Some(x), Some(y)) => (x - left.0).abs() > POINTER_SLACK || (y - left.1).abs() > POINTER_SLACK,
                // It is on another display now.
                _ => true,
            };
        }
    }
    if took_over {
        session.left_pointer(&Value::Null);
        let paused = json!({ "kind": "paused", "text": "You moved the pointer, so Cedar paused.", "target": null, "screen": [screen.0, screen.1] });
        if !matches!(session.show_step(paused).await?, GuideAnswer::Done) {
            return Ok(ToolOutput {
                text: "The user took over their computer and has not said to go on. Don't use the \
                       computer again in this reply: say where you got to and what is left."
                    .into(),
                images: vec![],
                reference: false,
            });
        }
        // They may have changed what is on the screen: look again before anything is done.
        let mut look = on_display(request(&json!({ "action": "screenshot" }), screen, shown)?);
        look["elements"] = json!(true);
        let reply = session.call(&look, CALL_TIMEOUT).await?;
        let mut out = output(session, &reply, screen, shown)?;
        out.text = format!(
            "The user moved the pointer, so this action was NOT made; they have now said to go on. \
             The screenshot is their screen as it is now: decide again what to do. {}",
            out.text
        );
        return Ok(out);
    }
    if acts {
        let target = match (&element, call["x"].as_u64(), call["y"].as_u64()) {
            (Some(e), ..) => json!({ "x": e.x, "y": e.y, "width": e.width, "height": e.height }),
            (None, Some(x), Some(y)) => {
                let (x, y) = (x as u32, y as u32);
                let (left, top) = (x.saturating_sub(MARK_SIDE / 2), y.saturating_sub(MARK_SIDE / 2));
                json!({ "x": left, "y": top, "width": MARK_SIDE.min(screen.0 - left), "height": MARK_SIDE.min(screen.1 - top) })
            }
            _ => Value::Null,
        };
        let text = acting_text(input, element.as_ref().map(|e| e.label.as_str()));
        session
            .show_step(json!({ "kind": "acting", "text": text, "target": target, "screen": [screen.0, screen.1] }))
            .await?;
        tokio::time::sleep(PREVIEW).await;
    }
    let reply = session.call(&call, CALL_TIMEOUT).await?;
    if acts {
        session.left_pointer(&reply["pointer"]);
    }
    output(session, &reply, screen, shown)
}

/// What an action is called on the user's screen while it is made: "Click \"Format\"".
fn acting_text(input: &Value, label: Option<&str>) -> String {
    let brief = |text: &str| -> String {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.chars().count() > 60 { format!("{}…", line.chars().take(60).collect::<String>()) } else { line }
    };
    let on = label.filter(|l| !l.trim().is_empty()).map(|l| format!(" \"{}\"", brief(l))).unwrap_or_default();
    match input["action"].as_str().unwrap_or_default() {
        "click" => {
            let how = match (input["button"].as_str(), input["count"].as_u64()) {
                (Some("right"), _) => "Right-click",
                (Some("middle"), _) => "Middle-click",
                (_, Some(2)) => "Double-click",
                (_, Some(3)) => "Triple-click",
                _ => "Click",
            };
            format!("{how}{on}")
        }
        "move" => format!("Move the pointer{}", if on.is_empty() { String::new() } else { format!(" to{on}") }),
        "drag" => "Drag".to_string(),
        "type" => format!("Type \"{}\"", brief(input["text"].as_str().unwrap_or_default())),
        "key" => format!("Press {}", brief(input["keys"].as_str().unwrap_or_default())),
        "scroll" => format!("Scroll {}", input["direction"].as_str().unwrap_or("down")),
        other => brief(other),
    }
}

/// A call in a run that shows the user how: look, or show one step and wait for them to do it.
async fn guide(session: &ComputerSession, input: &Value, max_image_side: u32) -> Result<ToolOutput> {
    let screen = session.looked_at_screen(CALL_TIMEOUT).await?;
    let shown = shown_size(screen, max_image_side);
    let mut look = request(&json!({ "action": "screenshot" }), screen, shown)?;
    look["elements"] = json!(true);
    if let Some(display) = session.display() {
        look["display"] = json!(display);
    }
    let said = match input["action"].as_str() {
        Some("screenshot") => None,
        Some("guide") => {
            let step = step(session, input, screen, shown)?;
            Some(session.show_step(step).await?)
        }
        _ => bail!(
            "you are showing the user how, so you can only look (action \"screenshot\") and show \
             them a step (action \"guide\"); they do every step themselves"
        ),
    };
    let reply = session.call(&look, CALL_TIMEOUT).await?;
    let mut out = output(session, &reply, screen, shown)?;
    let said = match said {
        None => return Ok(out),
        Some(GuideAnswer::Done) => "The user says they did this step. Check in the screenshot whether it \
             worked before you give the next step."
            .to_string(),
        Some(GuideAnswer::Stuck(None)) => "The user says they are stuck on this step. Look at the screenshot, \
             then explain the step another way or point at it more exactly."
            .to_string(),
        Some(GuideAnswer::Stuck(Some(why))) => format!(
            "The user says they are stuck on this step: {why:?}. Look at the screenshot, then \
             explain the step another way or point at it more exactly."
        ),
        Some(GuideAnswer::Unanswered) => "The user has not answered this step. Don't show another one: say \
             in your answer where you got to, so they can pick it up when they are back."
            .to_string(),
    };
    out.text = format!("{said} {}", out.text);
    Ok(out)
}

/// The step a `guide` call shows: its instruction, and where on the screen it happens, in the
/// screen's units (the model gave the place in the screenshot's pixels, or named an element).
fn step(session: &ComputerSession, input: &Value, screen: (u32, u32), shown: (u32, u32)) -> Result<Value> {
    let text: String = input["text"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| anyhow!("guide needs `text`: what the user should do, in one short sentence"))?
        .chars()
        .take(MAX_STEP_CHARS)
        .collect();
    let target = if !input["element"].is_null() {
        let e = named(session, &input["element"])?;
        json!({ "x": e.x, "y": e.y, "width": e.width, "height": e.height })
    } else if ["x", "y", "width", "height"].iter().all(|k| input[*k].is_null()) {
        Value::Null
    } else {
        let side = |name: &str, max: u32| -> Result<u32> {
            input[name]
                .as_u64()
                .filter(|n| *n <= u64::from(max))
                .map(|n| n as u32)
                .ok_or_else(|| anyhow!("guide's place needs `x`, `y`, `width` and `height`, whole numbers inside the screenshot ({}x{} pixels)", shown.0, shown.1))
        };
        let (x, y) = (side("x", shown.0 - 1)?, side("y", shown.1 - 1)?);
        let (width, height) = (side("width", shown.0 - x)?.max(1), side("height", shown.1 - y)?.max(1));
        // A box's corners, each turned into the screen's units.
        let (left, top) = (rescale(x.into(), shown.0, screen.0), rescale(y.into(), shown.1, screen.1));
        let right = rescale(u64::from(x + width - 1), shown.0, screen.0);
        let bottom = rescale(u64::from(y + height - 1), shown.1, screen.1);
        json!({ "x": left, "y": top, "width": right - left + 1, "height": bottom - top + 1 })
    };
    Ok(json!({ "text": text, "target": target, "screen": [screen.0, screen.1] }))
}

impl ComputerTool {
    /// The tool as a run is offered it when its computer is the user's own: said to be that, and
    /// without `open`, since there is no workspace on that computer to open a file from.
    pub fn native_definition() -> Value {
        let mut schema = full_schema();
        if let Some(properties) = schema["properties"].as_object_mut() {
            properties.remove("path");
        }
        let action = &mut schema["properties"]["action"];
        if let Some(actions) = action["enum"].as_array_mut() {
            actions.retain(|a| a != "open");
        }
        let described = action["description"].as_str().unwrap_or_default();
        let cut = described.find(" open:").unwrap_or(described.len());
        action["description"] = json!(format!(
            "{} key: also cmd+c and the like on a Mac.",
            &described[..cut]
        ));
        schema["properties"]["element"] = json!({ "type": "integer", "minimum": 1,
            "description": "click, move, scroll: instead of `x` and `y`, the number of an element in the list under the latest screenshot; its middle is used." });
        schema["properties"]["saved_action"] = json!({ "type": "string",
            "description": "The name of the saved action this call carries out a step of, when it does. The user is then asked once for the whole action instead of before every call." });
        json!({ "name": "computer", "description": NATIVE_DESCRIPTION, "input_schema": schema })
    }
}

impl ComputerTool {
    /// The tool as a run that shows the user how is offered it: it looks and points, and the
    /// user does every step.
    pub fn guide_definition() -> Value {
        json!({ "name": "computer", "description": GUIDE_DESCRIPTION, "input_schema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["screenshot", "guide"],
                            "description": "screenshot: only look. guide: show the user one step, wait until they did it, and look again." },
                "text": { "type": "string", "description": "guide: what the user should do now, in one short sentence in their language." },
                "element": { "type": "integer", "minimum": 1, "description": "guide: where, as the number of an element in the list under the latest screenshot. Prefer this to a box when the list has what you mean." },
                "x": { "type": "integer", "minimum": 0, "description": "guide: where, as a box in the latest screenshot: its left edge in pixels." },
                "y": { "type": "integer", "minimum": 0, "description": "guide: the box's top edge." },
                "width": { "type": "integer", "minimum": 1, "description": "guide: the box's width." },
                "height": { "type": "integer", "minimum": 1, "description": "guide: the box's height." }
            },
            "required": ["action"] } })
    }
}

fn full_schema() -> Value {
    {
        json!({ "type": "object",
                "properties": {
                    "action": { "type": "string",
                                "enum": ["screenshot", "click", "move", "drag", "type", "key", "scroll", "wait", "open"],
                                "description": "screenshot: only look. click: click at `x`,`y`. move: move the pointer to `x`,`y`. drag: press the left button at `x`,`y` and release it at `to_x`,`to_y`. type: type `text` into whatever has the keyboard (click the field first). key: press `keys`. scroll: turn the mouse wheel, at `x`,`y` if given. wait: wait `seconds` for the screen to catch up. open: open the workspace file `path` with its application." },
                    "x": { "type": "integer", "minimum": 0, "description": "click, move, drag, scroll: pixels from the left edge of the screenshot." },
                    "y": { "type": "integer", "minimum": 0, "description": "click, move, drag, scroll: pixels from the top of the screenshot." },
                    "to_x": { "type": "integer", "minimum": 0, "description": "drag: where to release, from the left edge." },
                    "to_y": { "type": "integer", "minimum": 0, "description": "drag: where to release, from the top." },
                    "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "click: default left." },
                    "count": { "type": "integer", "minimum": 1, "maximum": 3, "description": "click: 2 for a double click, 3 for a triple click (default 1)." },
                    "text": { "type": "string", "description": "type: the text; a newline presses Enter." },
                    "keys": { "type": "string", "description": "key: a key or combination by its X name, like Return, Escape, Tab, BackSpace, Delete, Page_Down, ctrl+s, ctrl+shift+t or alt+F4; several are pressed in turn when separated by spaces." },
                    "direction": { "type": "string", "enum": ["down", "up", "left", "right"], "description": "scroll: default down." },
                    "amount": { "type": "integer", "minimum": 1, "maximum": 30, "description": "scroll: notches of the wheel (default 3)." },
                    "seconds": { "type": "number", "minimum": 0, "maximum": 10, "description": "wait: default 1." },
                    "path": { "type": "string", "description": "open: the file, relative to the workspace." }
                },
                "required": ["action"] })
    }

}

/// The size the screenshot is shown at: the screen's, scaled down to fit `max_side`.
fn shown_size(screen: (u32, u32), max_side: u32) -> (u32, u32) {
    let longer = screen.0.max(screen.1);
    if longer <= max_side {
        return screen;
    }
    let scale = |side: u32| ((u64::from(side) * u64::from(max_side)) / u64::from(longer)).max(16) as u32;
    (scale(screen.0), scale(screen.1))
}

/// A position in a picture `from` pixels long as the middle of the same pixel in one `to` long.
fn rescale(at: u64, from: u32, to: u32) -> u64 {
    if from == to {
        return at;
    }
    ((2 * at + 1) * u64::from(to) / (2 * u64::from(from))).min(u64::from(to) - 1)
}

/// The request for the driver, holding only what `input`'s action takes, with positions turned
/// from the screenshot's pixels into the screen's.
fn request(input: &Value, screen: (u32, u32), shown: (u32, u32)) -> Result<Value> {
    let action = input["action"]
        .as_str()
        .ok_or_else(|| anyhow!("missing action"))?;
    let mut req = Map::new();
    req.insert("action".into(), action.into());
    let coordinate = |name: &str, shown: u32, screen: u32| -> Result<Value> {
        let at = input[name].as_u64().filter(|at| *at < u64::from(shown)).ok_or_else(|| {
            anyhow!("{action} needs `{name}`, a whole number from 0 to {} (the screenshot is {shown} pixels along it)", shown - 1)
        })?;
        Ok(rescale(at, shown, screen).into())
    };
    let point = |req: &mut Map<String, Value>, x: &str, y: &str| -> Result<()> {
        req.insert(x.into(), coordinate(x, shown.0, screen.0)?);
        req.insert(y.into(), coordinate(y, shown.1, screen.1)?);
        Ok(())
    };
    let within = |name: &str, low: u64, high: u64, default: u64| -> Result<u64> {
        match &input[name] {
            Value::Null => Ok(default),
            v => v
                .as_u64()
                .filter(|n| (low..=high).contains(n))
                .ok_or_else(|| anyhow!("`{name}` must be a whole number from {low} to {high}")),
        }
    };
    let one_of = |name: &str, choices: &[&str]| -> Result<String> {
        match &input[name] {
            Value::Null => Ok(choices[0].to_string()),
            v => v
                .as_str()
                .filter(|c| choices.contains(c))
                .map(String::from)
                .ok_or_else(|| anyhow!("`{name}` must be one of: {}", choices.join(", "))),
        }
    };
    match action {
        "screenshot" => {}
        "click" => {
            point(&mut req, "x", "y")?;
            req.insert("button".into(), one_of("button", &["left", "right", "middle"])?.into());
            req.insert("count".into(), within("count", 1, 3, 1)?.into());
        }
        "move" => point(&mut req, "x", "y")?,
        "drag" => {
            point(&mut req, "x", "y")?;
            point(&mut req, "to_x", "to_y")?;
        }
        "type" => {
            let text = input["text"]
                .as_str()
                .filter(|t| !t.is_empty())
                .ok_or_else(|| anyhow!("type needs `text`"))?;
            req.insert("text".into(), text.into());
        }
        "key" => {
            let keys = input["keys"]
                .as_str()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .ok_or_else(|| anyhow!("key needs `keys`, like Return or ctrl+s"))?;
            req.insert("keys".into(), keys.into());
        }
        "scroll" => {
            if !input["x"].is_null() || !input["y"].is_null() {
                point(&mut req, "x", "y")?;
            }
            let direction = one_of("direction", &["down", "up", "left", "right"])?;
            req.insert("direction".into(), direction.into());
            req.insert("amount".into(), within("amount", 1, 30, 3)?.into());
        }
        "wait" => {
            let seconds = match &input["seconds"] {
                Value::Null => 1.0,
                v => v
                    .as_f64()
                    .filter(|s| (0.0..=10.0).contains(s))
                    .ok_or_else(|| anyhow!("`seconds` must be a number from 0 to 10"))?,
            };
            req.insert("seconds".into(), seconds.into());
        }
        "open" => {
            let path = input["path"]
                .as_str()
                .map(|p| p.trim().trim_start_matches("/workspace/"))
                .filter(|p| !p.is_empty())
                .ok_or_else(|| anyhow!("open needs `path`, a file in the workspace"))?;
            crate::sandbox::check_workspace_path(path)?;
            req.insert("path".into(), path.into());
        }
        other => bail!("unknown action {other:?}; use {ACTIONS}"),
    }
    if shown != screen {
        req.insert("width".into(), shown.0.into());
        req.insert("height".into(), shown.1.into());
    }
    Ok(Value::Object(req))
}

/// The tool result: the screenshot, and in words what a screenshot doesn't say outright.
fn output(session: &ComputerSession, reply: &Value, screen: (u32, u32), shown: (u32, u32)) -> Result<ToolOutput> {
    let native = session.native();
    let data = reply["image"]
        .as_str()
        .filter(|d| !d.is_empty())
        .ok_or_else(|| anyhow!("the computer sent no screenshot"))?;
    let media_type = reply["media_type"].as_str().unwrap_or("image/png");
    let mut text = format!(
        "The screen after the action is in the screenshot ({}x{} pixels).",
        shown.0, shown.1
    );
    if let (Some(x), Some(y)) = (reply["pointer"][0].as_u64(), reply["pointer"][1].as_u64()) {
        text.push_str(&format!(
            " The pointer is at ({}, {}).",
            rescale(x.min(u64::from(screen.0) - 1), screen.0, shown.0),
            rescale(y.min(u64::from(screen.1) - 1), screen.1, shown.1)
        ));
    }
    match reply["window"].as_str().filter(|w| !w.trim().is_empty()) {
        Some(window) => {
            let title: String = window.chars().take(120).collect();
            text.push_str(&format!(" The window with the keyboard is {title:?}."));
        }
        // The user's own computer doesn't say which window that is.
        None if native => {}
        None => text.push_str(" No window has the keyboard."),
    }
    // What the computer says is on the screen, for the next call to name by number.
    let elements = Element::from_reply(reply, screen);
    if !elements.is_empty() {
        text.push_str(" What is on the screen to press or type into, each with its number for `element` and its box in the screenshot (left, top, width x height):");
        for (i, e) in elements.iter().enumerate() {
            let (left, top) = (rescale(e.x.into(), screen.0, shown.0), rescale(e.y.into(), screen.1, shown.1));
            let right = rescale(u64::from(e.x + e.width - 1), screen.0, shown.0);
            let bottom = rescale(u64::from(e.y + e.height - 1), screen.1, shown.1);
            text.push_str(&format!("\n{} {} {:?} ({left}, {top}, {}x{})", i + 1, e.role, e.label, right - left + 1, bottom - top + 1));
        }
    }
    session.saw(elements);
    Ok(ToolOutput {
        text,
        images: vec![ToolImage {
            media_type: media_type.to_string(),
            data: data.to_string(),
            reference: false,
        }],
        reference: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SCREEN: (u32, u32) = (1280, 800);

    /// A computer that answers every call with a screenshot and two elements, and remembers
    /// what it was asked.
    #[derive(Default)]
    struct Fake {
        asked: std::sync::Mutex<Vec<Value>>,
        /// Where the pointer is, when the computer says.
        pointer: std::sync::Mutex<Value>,
    }

    #[async_trait]
    impl crate::computer::Computer for Fake {
        async fn call(&self, request: &Value, _: Duration) -> Result<Value> {
            self.asked.lock().unwrap().push(request.clone());
            // A second display, smaller than the main one.
            if request["action"] == "info" {
                return Ok(json!({ "screen": [1024, 768] }));
            }
            let pointer = self.pointer.lock().unwrap().clone();
            if request["action"] == "pointer" {
                return Ok(json!({ "pointer": pointer }));
            }
            Ok(json!({ "image": "aGk=", "media_type": "image/jpeg", "pointer": pointer, "elements": [
                { "role": "button", "label": "Save", "x": 100, "y": 200, "width": 80, "height": 24 },
                { "role": "menu bar item", "label": "Format", "x": 300, "y": 0, "width": 60, "height": 22 },
                // Off the screen, so not listed.
                { "role": "button", "label": "Gone", "x": 1270, "y": 0, "width": 60, "height": 22 },
            ] }))
        }

        fn screen(&self) -> (u32, u32) {
            SCREEN
        }
    }

    #[async_trait]
    impl crate::computer::ComputerFactory for Arc<Fake> {
        async fn create(&self, _: uuid::Uuid, _: uuid::Uuid) -> Result<Arc<dyn crate::computer::Computer>> {
            Ok(self.clone())
        }
        async fn destroy(&self, _: uuid::Uuid) {}
        async fn cleanup_orphans(&self) -> Result<usize> {
            Ok(0)
        }
        async fn health(&self) -> Result<()> {
            Ok(())
        }
    }

    /// The user, answering every step the same way and remembering the steps.
    struct User {
        says: GuideAnswer,
        shown: std::sync::Mutex<Vec<Value>>,
    }

    #[async_trait]
    impl crate::computer::Guide for User {
        async fn step(&self, step: Value) -> Result<GuideAnswer> {
            self.shown.lock().unwrap().push(step);
            Ok(self.says.clone())
        }
    }

    fn session_on(fake: &Arc<Fake>, native: bool) -> ComputerSession {
        let session = ComputerSession::new(Arc::new(fake.clone()), uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        if native { session.on_the_users_computer() } else { session }
    }

    fn session(native: bool) -> ComputerSession {
        session_on(&Arc::default(), native)
    }

    #[tokio::test]
    async fn a_guide_run_only_looks_and_shows_steps() {
        let fake = Arc::new(Fake::default());
        let session = session_on(&fake, true).as_guide();
        let user = Arc::new(User { says: GuideAnswer::Done, shown: Default::default() });
        session.guide_through(user.clone());

        // It may not act, and the computer never hears of the attempt.
        for action in ["click", "type", "key", "drag", "scroll", "move", "wait", "open"] {
            let err = guide(&session, &json!({ "action": action, "x": 1, "y": 1, "text": "x", "keys": "a" }), 4096)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("they do every step themselves"), "{err}");
        }
        assert!(fake.asked.lock().unwrap().is_empty());

        // Looking lists what is on the screen.
        let looked = guide(&session, &json!({ "action": "screenshot" }), 4096).await.unwrap();
        assert!(looked.text.contains("\n1 button \"Save\" (100, 200, 80x24)"), "{}", looked.text);
        assert!(looked.text.contains("\n2 menu bar item \"Format\" (300, 0, 60x22)"), "{}", looked.text);
        assert!(!looked.text.contains("Gone"), "{}", looked.text);
        assert_eq!(fake.asked.lock().unwrap()[0], json!({ "action": "screenshot", "elements": true }));

        // A step names an element or gives a box, is shown to the user, and ends with a new look.
        let out = guide(&session, &json!({ "action": "guide", "text": " Click Format ", "element": 2 }), 4096)
            .await
            .unwrap();
        assert!(out.text.starts_with("The user says they did this step."), "{}", out.text);
        assert_eq!(out.images.len(), 1);
        guide(&session, &json!({ "action": "guide", "text": "Click here", "x": 10, "y": 20, "width": 30, "height": 40 }), 4096)
            .await
            .unwrap();
        guide(&session, &json!({ "action": "guide", "text": "Press cmd+s" }), 4096).await.unwrap();
        let shown = user.shown.lock().unwrap().clone();
        assert_eq!(shown[0], json!({ "text": "Click Format", "screen": [1280, 800],
                                     "target": { "x": 300, "y": 0, "width": 60, "height": 22 } }));
        assert_eq!(shown[1]["target"], json!({ "x": 10, "y": 20, "width": 30, "height": 40 }));
        assert_eq!(shown[2]["target"], Value::Null);
        // Every call it made of the computer was a look.
        assert!(fake.asked.lock().unwrap().iter().all(|r| r["action"] == "screenshot"));

        // What can't be shown is refused before the user sees anything.
        for (input, why) in [
            (json!({ "action": "guide" }), "needs `text`"),
            (json!({ "action": "guide", "text": "x", "element": 9 }), "from the list"),
            (json!({ "action": "guide", "text": "x", "x": 10, "y": 20 }), "`width` and `height`"),
            (json!({ "action": "guide", "text": "x", "x": 1270, "y": 20, "width": 30, "height": 10 }), "inside the screenshot"),
        ] {
            let err = guide(&session, &input, 4096).await.unwrap_err();
            assert!(err.to_string().contains(why), "{input}: {err}");
        }
        assert_eq!(user.shown.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_step_is_placed_on_the_screen_and_being_stuck_is_passed_on() {
        let fake = Arc::new(Fake::default());
        let session = session_on(&fake, true).as_guide();
        let user = Arc::new(User { says: GuideAnswer::Stuck(Some("there is no such menu".into())), shown: Default::default() });
        session.guide_through(user.clone());
        // The model sees the screen at half its size; the mark is in the screen's own units.
        let out = guide(&session, &json!({ "action": "guide", "text": "Click it", "x": 100, "y": 50, "width": 20, "height": 10 }), 640)
            .await
            .unwrap();
        assert!(out.text.starts_with("The user says they are stuck on this step: \"there is no such menu\"."), "{}", out.text);
        assert_eq!(user.shown.lock().unwrap()[0]["target"], json!({ "x": 201, "y": 101, "width": 39, "height": 19 }));
        // And the list gives the elements where the model sees them.
        assert!(out.text.contains("\n1 button \"Save\" (50, 100, 40x12)"), "{}", out.text);
        assert_eq!(fake.asked.lock().unwrap()[0], json!({ "action": "screenshot", "elements": true, "width": 640, "height": 400 }));
    }

    #[tokio::test]
    async fn an_operator_run_marks_each_action_first_and_pauses_when_the_user_takes_over() {
        let fake = Arc::new(Fake::default());
        *fake.pointer.lock().unwrap() = json!([330, 11]);
        let session = session_on(&fake, true).as_operator();
        let user = Arc::new(User { says: GuideAnswer::Done, shown: Default::default() });
        session.guide_through(user.clone());
        let actions = |fake: &Fake| -> Vec<String> {
            fake.asked.lock().unwrap().iter().map(|r| r["action"].as_str().unwrap().to_string()).collect()
        };

        // Looking shows nothing; an action is marked where it will be made, then made.
        operate(&session, &json!({ "action": "screenshot" }), 4096).await.unwrap();
        assert!(user.shown.lock().unwrap().is_empty());
        operate(&session, &json!({ "action": "click", "element": 2 }), 4096).await.unwrap();
        assert_eq!(
            user.shown.lock().unwrap()[0],
            json!({ "kind": "acting", "text": "Click \"Format\"", "screen": [1280, 800],
                    "target": { "x": 300, "y": 0, "width": 60, "height": 22 } })
        );
        assert_eq!(actions(&fake), ["screenshot", "click"]);
        assert_eq!(fake.asked.lock().unwrap()[1]["x"], 330);

        // The pointer is where the click left it: the next action goes ahead, marked at its place.
        operate(&session, &json!({ "action": "click", "x": 10, "y": 790, "count": 2 }), 4096).await.unwrap();
        assert_eq!(actions(&fake), ["screenshot", "click", "pointer", "click"]);
        let shown = user.shown.lock().unwrap().clone();
        assert_eq!((&shown[1]["kind"], &shown[1]["text"]), (&json!("acting"), &json!("Double-click")));
        assert_eq!(shown[1]["target"], json!({ "x": 0, "y": 772, "width": 36, "height": 28 }));

        // The user moves the pointer: the run pauses, and once they say go on it looks again
        // instead of making the action.
        *fake.pointer.lock().unwrap() = json!([700, 400]);
        let out = operate(&session, &json!({ "action": "type", "text": "hello" }), 4096).await.unwrap();
        assert!(out.text.starts_with("The user moved the pointer, so this action was NOT made"), "{}", out.text);
        assert_eq!(user.shown.lock().unwrap()[2]["kind"], "paused");
        assert_eq!(actions(&fake)[4..], ["pointer", "screenshot"]);
        // Having looked, it acts again without pausing a second time.
        operate(&session, &json!({ "action": "type", "text": "hello" }), 4096).await.unwrap();
        assert_eq!(actions(&fake)[6..], ["type"]);
        assert_eq!(user.shown.lock().unwrap()[3]["text"], "Type \"hello\"");
    }

    #[tokio::test]
    async fn an_operator_run_stops_when_the_user_took_over_and_does_not_say_to_go_on() {
        let fake = Arc::new(Fake::default());
        *fake.pointer.lock().unwrap() = json!([5, 5]);
        let session = session_on(&fake, true).as_operator();
        session.guide_through(Arc::new(User { says: GuideAnswer::Unanswered, shown: Default::default() }));
        operate(&session, &json!({ "action": "key", "keys": "Return" }), 4096).await.unwrap();
        *fake.pointer.lock().unwrap() = Value::Null; // on another display now
        let out = operate(&session, &json!({ "action": "key", "keys": "Return" }), 4096).await.unwrap();
        assert!(out.text.starts_with("The user took over their computer"), "{}", out.text);
        assert!(out.images.is_empty());
        let asked: Vec<_> = fake.asked.lock().unwrap().iter().map(|r| r["action"].clone()).collect();
        assert_eq!(asked, ["key", "pointer"], "nothing is done or looked at after they took over");
    }

    #[tokio::test]
    async fn a_guide_run_looks_at_the_display_its_user_chose() {
        let fake = Arc::new(Fake::default());
        let session = session_on(&fake, true).as_guide().on_display(Some(7));
        let user = Arc::new(User { says: GuideAnswer::Done, shown: Default::default() });
        session.guide_through(user.clone());
        guide(&session, &json!({ "action": "screenshot" }), 4096).await.unwrap();
        guide(&session, &json!({ "action": "guide", "text": "Click Save", "x": 1000, "y": 700, "width": 20, "height": 20 }), 4096)
            .await
            .unwrap();
        // The display is asked about once, every look names it, and a step is placed on it.
        assert_eq!(
            *fake.asked.lock().unwrap(),
            [
                json!({ "action": "info", "display": 7 }),
                json!({ "action": "screenshot", "elements": true, "display": 7 }),
                json!({ "action": "screenshot", "elements": true, "display": 7 }),
            ]
        );
        assert_eq!(user.shown.lock().unwrap()[0]["screen"], json!([1024, 768]));
        // A place past that display's edge is refused, though the main one is larger.
        let err = guide(&session, &json!({ "action": "guide", "text": "x", "x": 1100, "y": 10, "width": 20, "height": 20 }), 4096)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("1024x768"), "{err}");
    }

    #[tokio::test]
    async fn a_call_can_name_an_element_instead_of_a_position() {
        let session = session(true);
        assert!(at_element(&session, &json!({ "action": "click", "element": 1 }), SCREEN, SCREEN).is_err());
        output(&session, &json!({ "image": "aGk=", "elements": [
            { "role": "button", "label": "Save", "x": 100, "y": 200, "width": 80, "height": 24 } ] }), SCREEN, SCREEN)
            .unwrap();
        let named = at_element(&session, &json!({ "action": "click", "element": 1 }), SCREEN, SCREEN).unwrap().unwrap();
        assert_eq!((named["x"].as_u64(), named["y"].as_u64()), (Some(140), Some(212)));
        // A position given wins, and no element named changes nothing.
        assert!(at_element(&session, &json!({ "action": "click", "element": 1, "x": 5, "y": 6 }), SCREEN, SCREEN).unwrap().is_none());
        assert!(at_element(&session, &json!({ "action": "click", "x": 5, "y": 6 }), SCREEN, SCREEN).unwrap().is_none());
        // Its definition says so, and the guide's offers nothing that acts.
        assert!(ComputerTool::native_definition()["input_schema"]["properties"].get("element").is_some());
        let guide = ComputerTool::guide_definition();
        assert_eq!(guide["input_schema"]["properties"]["action"]["enum"], json!(["screenshot", "guide"]));
        assert!(guide["description"].as_str().unwrap().contains("You cannot click or type there"));
    }

    fn req(input: Value) -> Value {
        request(&input, SCREEN, SCREEN).unwrap()
    }

    #[test]
    fn requests_carry_only_what_their_action_takes() {
        assert_eq!(
            req(json!({ "action": "screenshot", "x": 3, "text": "x" })),
            json!({ "action": "screenshot" })
        );
        assert_eq!(
            req(json!({ "action": "click", "x": 640, "y": 400 })),
            json!({ "action": "click", "x": 640, "y": 400, "button": "left", "count": 1 })
        );
        assert_eq!(
            req(json!({ "action": "click", "x": 0, "y": 799, "button": "right", "count": 2 })),
            json!({ "action": "click", "x": 0, "y": 799, "button": "right", "count": 2 })
        );
        assert_eq!(
            req(json!({ "action": "drag", "x": 1, "y": 2, "to_x": 3, "to_y": 4 })),
            json!({ "action": "drag", "x": 1, "y": 2, "to_x": 3, "to_y": 4 })
        );
        assert_eq!(
            req(json!({ "action": "type", "text": "Hood River\n" })),
            json!({ "action": "type", "text": "Hood River\n" })
        );
        assert_eq!(
            req(json!({ "action": "key", "keys": " ctrl+s " })),
            json!({ "action": "key", "keys": "ctrl+s" })
        );
        assert_eq!(
            req(json!({ "action": "scroll" })),
            json!({ "action": "scroll", "direction": "down", "amount": 3 })
        );
        assert_eq!(
            req(json!({ "action": "scroll", "x": 5, "y": 6, "direction": "up", "amount": 10 })),
            json!({ "action": "scroll", "x": 5, "y": 6, "direction": "up", "amount": 10 })
        );
        assert_eq!(req(json!({ "action": "wait" })), json!({ "action": "wait", "seconds": 1.0 }));
        assert_eq!(
            req(json!({ "action": "open", "path": "/workspace/out/report.ods" })),
            json!({ "action": "open", "path": "out/report.ods" })
        );
    }

    #[test]
    fn bad_requests_are_explained() {
        for (input, expected) in [
            (json!({}), "missing action"),
            (json!({ "action": "evaluate" }), "unknown action"),
            (json!({ "action": "click" }), "needs `x`"),
            (json!({ "action": "click", "x": 10 }), "needs `y`"),
            (json!({ "action": "click", "x": 1280, "y": 10 }), "from 0 to 1279"),
            (json!({ "action": "click", "x": 10, "y": -1 }), "needs `y`"),
            (json!({ "action": "click", "x": "10", "y": 1 }), "needs `x`"),
            (json!({ "action": "click", "x": 1, "y": 1, "button": "back" }), "`button`"),
            (json!({ "action": "click", "x": 1, "y": 1, "count": 4 }), "`count`"),
            (json!({ "action": "drag", "x": 1, "y": 1 }), "needs `to_x`"),
            (json!({ "action": "type" }), "needs `text`"),
            (json!({ "action": "key", "keys": " " }), "needs `keys`"),
            (json!({ "action": "scroll", "direction": "sideways" }), "`direction`"),
            (json!({ "action": "scroll", "x": 5 }), "needs `y`"),
            (json!({ "action": "wait", "seconds": 60 }), "`seconds`"),
            (json!({ "action": "open" }), "needs `path`"),
            (json!({ "action": "open", "path": "../etc/passwd" }), "`..`"),
            (json!({ "action": "open", "path": "/etc/passwd" }), "relative"),
        ] {
            let err = request(&input, SCREEN, SCREEN).unwrap_err().to_string();
            assert!(err.contains(expected), "{input}: {err}");
        }
    }

    #[test]
    fn a_screenshot_scaled_down_keeps_positions_right() {
        assert_eq!(shown_size(SCREEN, 1568), SCREEN);
        assert_eq!(shown_size(SCREEN, 1280), SCREEN);
        let shown = shown_size(SCREEN, 640);
        assert_eq!(shown, (640, 400));

        // The model points at the screenshot; the driver is told where that is on the screen
        // and how large a screenshot to send back.
        let r = request(&json!({ "action": "click", "x": 320, "y": 200 }), SCREEN, shown).unwrap();
        assert_eq!((r["x"].as_u64(), r["y"].as_u64()), (Some(641), Some(401)));
        assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(640), Some(400)));
        let corner = request(&json!({ "action": "move", "x": 639, "y": 399 }), SCREEN, shown).unwrap();
        assert_eq!((corner["x"].as_u64(), corner["y"].as_u64()), (Some(1279), Some(799)));
        let err = request(&json!({ "action": "move", "x": 640, "y": 0 }), SCREEN, shown).unwrap_err();
        assert!(err.to_string().contains("from 0 to 639"), "{err}");

        // And the pointer is reported where the model sees it.
        let reply = json!({ "image": "aGk=", "pointer": [641, 401], "window": null });
        let out = output(&session(false), &reply, SCREEN, shown).unwrap();
        assert!(out.text.contains("(640x400 pixels)"), "{}", out.text);
        assert!(out.text.contains("The pointer is at (320, 200)."), "{}", out.text);
    }

    #[test]
    fn the_result_is_the_screenshot_with_what_it_does_not_say() {
        let reply = json!({
            "image": "aGk=", "media_type": "image/png", "width": 1280, "height": 800,
            "screen": [1280, 800], "pointer": [640, 400], "window": "report.ods - LibreOffice Calc",
        });
        let out = output(&session(false), &reply, SCREEN, SCREEN).unwrap();
        assert_eq!(
            out.text,
            "The screen after the action is in the screenshot (1280x800 pixels). The pointer is \
             at (640, 400). The window with the keyboard is \"report.ods - LibreOffice Calc\"."
        );
        assert_eq!(
            out.images,
            [ToolImage { media_type: "image/png".into(), data: "aGk=".into(), reference: false }]
        );

        let bare = output(&session(false), &json!({ "image": "aGk=" }), SCREEN, SCREEN).unwrap();
        assert!(bare.text.ends_with("No window has the keyboard."), "{}", bare.text);
        let err = output(&session(false), &json!({ "pointer": [1, 1] }), SCREEN, SCREEN).unwrap_err();
        assert_eq!(err.to_string(), "the computer sent no screenshot");
    }

    #[test]
    fn the_description_says_whether_the_desktop_is_online() {
        let mut cfg = ComputerConfig {
            enabled: true,
            runtime: crate::config::ComputerRuntime::Docker,
            docker_bin: "docker".into(),
            image: "computer:1".into(),
            network: "bridge".into(),
            memory: "2g".into(),
            cpus: "2".into(),
            width: 1280,
            height: 800,
        };
        assert!(ComputerTool::new(&cfg).description().contains("has internet access"));
        cfg.network = "none".into();
        assert!(ComputerTool::new(&cfg).description().contains("has no internet access"));

        // The user's own computer is described as what it is, and has no workspace to open from.
        let docker = ComputerTool::new(&cfg).schema();
        assert!(docker["properties"]["action"]["enum"].as_array().unwrap().contains(&json!("open")));
        let native = ComputerTool::native_definition();
        assert_eq!(native["name"], "computer");
        let description = native["description"].as_str().unwrap();
        assert!(description.contains("their real computer"), "{description}");
        let schema = &native["input_schema"];
        let action = &schema["properties"]["action"];
        assert!(!action["enum"].as_array().unwrap().contains(&json!("open")));
        assert!(!action["description"].as_str().unwrap().contains("open:"), "{action}");
        assert!(schema["properties"].get("path").is_none());
        let bare = output(&session(true), &json!({ "image": "aGk=" }), SCREEN, SCREEN).unwrap();
        assert!(bare.text.ends_with("pixels)."), "{}", bare.text);
    }
}
