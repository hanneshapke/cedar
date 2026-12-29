//! Several Google accounts for one person: a work account and a private one, each signed in to
//! through an OAuth client of its own. The tools stay the same; each takes an `account`, which the
//! model has to name, so what is read or sent says from which account.

use super::{Effects, Tool, ToolContext, ToolOutput};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

/// The input every Google tool takes while more than one account is connected.
pub const ACCOUNT: &str = "account";
/// What the main account is called when Google didn't say its address.
pub const MAIN: &str = "main";

/// A connected Google account, as the model and the user know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleAccount {
    /// What its owner calls it; the main account goes by its address.
    pub label: String,
    pub address: Option<String>,
}

impl GoogleAccount {
    /// The account connected first, which isn't given a name.
    pub fn main(address: Option<String>) -> Self {
        Self { label: address.clone().unwrap_or_else(|| MAIN.into()), address }
    }

    fn is(&self, name: &str) -> bool {
        let name = name.trim().to_lowercase();
        self.label.to_lowercase() == name || self.address.as_ref().is_some_and(|a| a.to_lowercase() == name)
    }
}

impl std::fmt::Display for GoogleAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.address {
            Some(address) if *address != self.label => write!(f, "\"{}\" ({address})", self.label),
            _ => write!(f, "\"{}\"", self.label),
        }
    }
}

/// Someone's accounts, more than one; the first is the main one.
#[derive(Debug, PartialEq, Eq)]
pub struct GoogleAccounts(Vec<GoogleAccount>);

impl GoogleAccounts {
    pub fn new(accounts: Vec<GoogleAccount>) -> Self {
        Self(accounts)
    }

    /// `"jane@corp.com", "Personal" (jane@gmail.com)`.
    pub fn list(&self) -> String {
        self.0.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", ")
    }

    /// A tool's input schema with the account to use.
    pub fn schema(&self, mut schema: Value) -> Value {
        let labels: Vec<&str> = self.0.iter().map(|a| a.label.as_str()).collect();
        let account = json!({
            "type": "string",
            "enum": labels,
            "description": format!("The user's Google account to use, one of {}. IDs from one account only work with that account.", self.list()),
        });
        if let Some(schema) = schema.as_object_mut() {
            let properties = schema.entry("properties").or_insert_with(|| json!({}));
            if let Some(properties) = properties.as_object_mut() {
                properties.insert(ACCOUNT.into(), account);
            }
            let required = schema.entry("required").or_insert_with(|| json!([]));
            if let Some(required) = required.as_array_mut() {
                required.push(json!(ACCOUNT));
            }
        }
        schema
    }

    /// Which account a call is for, and its input without that. A call that names none, made
    /// before there were several (a trigger's, say), reads from the main one; it never changes
    /// anything, as nobody could have seen in whose name.
    pub fn pick(&self, input: &Value, writes: bool) -> Result<(usize, Value)> {
        let mut input = input.clone();
        let named = input.as_object_mut().and_then(|o| o.remove(ACCOUNT)).unwrap_or(Value::Null);
        let at = match &named {
            Value::Null if writes => bail!("say which Google account this is for in `account`: one of {}", self.list()),
            Value::Null => 0,
            Value::String(name) => match self.0.iter().position(|a| a.is(name)) {
                Some(at) => at,
                None => bail!("no Google account {name:?} is connected; `account` is one of {}", self.list()),
            },
            _ => bail!("`account` is one of {}", self.list()),
        };
        Ok((at, input))
    }

    /// What a failure in account `at` starts with.
    pub fn context(&self, at: usize) -> String {
        format!("in the Google account {}", self.0[at])
    }
}

/// One of cedar's own Google tools, over each of the accounts.
pub struct ForAccounts {
    accounts: Arc<GoogleAccounts>,
    /// The same tool signed in to each account, in their order.
    tools: Vec<Arc<dyn Tool>>,
}

impl ForAccounts {
    /// `per_account`: the same tools in the same order for each account.
    pub fn merge(accounts: &Arc<GoogleAccounts>, per_account: Vec<Vec<Arc<dyn Tool>>>) -> Vec<Arc<dyn Tool>> {
        let count = per_account.first().map_or(0, Vec::len);
        (0..count)
            .map(|i| {
                let tools = per_account.iter().map(|tools| tools[i].clone()).collect();
                Arc::new(Self { accounts: accounts.clone(), tools }) as Arc<dyn Tool>
            })
            .collect()
    }
}

#[async_trait]
impl Tool for ForAccounts {
    fn name(&self) -> &str {
        self.tools[0].name()
    }

    fn description(&self) -> &str {
        self.tools[0].description()
    }

    fn schema(&self) -> Value {
        self.accounts.schema(self.tools[0].schema())
    }

    fn effects(&self) -> Effects {
        self.tools[0].effects()
    }

    fn pollable(&self) -> bool {
        self.tools[0].pollable()
    }

    fn holdable(&self) -> bool {
        self.tools[0].holdable()
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        self.call_output(ctx, input).await.map(|o| o.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let (at, input) = self.accounts.pick(input, self.effects().is_write())?;
        self.tools[at].call_output(ctx, &input).await.with_context(|| self.accounts.context(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts() -> GoogleAccounts {
        GoogleAccounts::new(vec![
            GoogleAccount::main(Some("jane@corp.com".into())),
            GoogleAccount { label: "Personal".into(), address: Some("jane@gmail.com".into()) },
        ])
    }

    #[test]
    fn a_tool_asks_for_the_account() {
        let schema = accounts().schema(json!({ "type": "object", "properties": { "q": {} }, "required": ["q"] }));
        assert_eq!(schema["properties"]["account"]["enum"], json!(["jane@corp.com", "Personal"]));
        assert_eq!(schema["required"], json!(["q", "account"]));
        let said = schema["properties"]["account"]["description"].as_str().unwrap();
        assert!(said.contains("\"jane@corp.com\", \"Personal\" (jane@gmail.com)"), "{said}");
        // One without inputs of its own gets both.
        assert_eq!(accounts().schema(json!({ "type": "object" }))["required"], json!(["account"]));
    }

    #[test]
    fn a_call_goes_to_the_account_it_names() {
        let a = accounts();
        for (name, at) in [("jane@corp.com", 0), ("personal", 1), ("Jane@Gmail.com", 1), (" Personal ", 1)] {
            let (picked, input) = a.pick(&json!({ "q": "x", "account": name }), true).unwrap();
            assert_eq!((picked, input), (at, json!({ "q": "x" })), "{name}");
        }
        // Reading without a name is the main account's; writing needs one.
        assert_eq!(a.pick(&json!({ "q": "x" }), false).unwrap().0, 0);
        assert!(a.pick(&json!({ "q": "x" }), true).unwrap_err().to_string().contains("which Google account"));
        assert!(a.pick(&json!({ "account": "Work" }), false).unwrap_err().to_string().contains("\"Personal\""));
        assert!(a.pick(&json!({ "account": 1 }), false).is_err());
    }

    #[test]
    fn an_account_without_an_address_still_has_a_name() {
        assert_eq!(GoogleAccount::main(None).to_string(), "\"main\"");
    }
}
