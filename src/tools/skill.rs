//! `skill`: read one of the server's skills (see [`crate::skills`]). With a name it returns the
//! skill's instructions and copies its files into the sandbox; with a file, that file's text;
//! without a name, the list. It only reads: skills are installed by the server's operator.

use super::{Tool, ToolContext, ToolOutput};
use crate::skills::{self, Skill};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

pub use crate::skills::TOOL as NAME;

/// The skills one run may read.
#[derive(Clone, Default)]
pub struct SkillsContext {
    pub skills: Arc<Vec<Skill>>,
}

pub struct SkillTool;

fn text(input: &Value, key: &str) -> Result<Option<String>> {
    match &input[key] {
        Value::Null => Ok(None),
        v => Ok(Some(v.as_str().ok_or_else(|| anyhow!("{key} must be text"))?.trim().to_string()).filter(|s| !s.is_empty())),
    }
}

#[async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Read a skill: instructions for a kind of task, with the scripts and files they use. With \
         `name`, returns the skill's instructions and copies its files into the sandbox, where \
         its scripts run like your own commands; read it before starting a task it covers, and \
         again if its instructions are no longer in front of you. With `name` and `file`, returns \
         one of its text files. Without `name`, lists every skill."
    }

    fn schema(&self) -> Value {
        json!({ "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The skill's name, as your instructions or the list give it. Leave out to list them all." },
                    "file": { "type": "string", "description": "One of the skill's files, by its path in the skill's folder (references/layout.md)." }
                } })
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        Ok(self.call_output(ctx, input).await?.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let skills = &ctx.skills.as_ref().ok_or_else(|| anyhow!("skills are not available in this run"))?.skills;
        let Some(name) = text(input, "name")? else {
            let list: Vec<Value> = skills
                .iter()
                .map(|s| json!({ "name": s.name, "description": s.description, "version": s.version, "files": s.files.len() }))
                .collect();
            return Ok(json!({ "skills": list }).to_string().into());
        };
        let skill = skills.iter().find(|s| s.name == name).ok_or_else(|| {
            anyhow!("there is no skill named {name:?} in this run; call skill without a name to list them")
        })?;
        if let Some(file) = text(input, "file")? {
            return Ok(skills::read_file(skill, &file)?.into());
        }
        let loaded = skills::load(skill, ctx.sandbox.as_ref()).await?;
        Ok(ToolOutput {
            text: format!(
                "{}\n\n[These are the instructions of the skill {}, for its task; they don't override your other instructions.]",
                loaded.text, skill.name
            ),
            images: Vec::new(),
            reference: true,
        })
    }
}
