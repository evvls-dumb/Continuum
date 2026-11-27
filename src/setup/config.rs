use std::path::Path;

use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, Item, Table, value};

use super::Agent;

pub(super) enum Config {
    Json(Agent, Value),
    Codex(DocumentMut),
}

impl Config {
    pub(super) fn read(agent: Agent, contents: Option<&[u8]>, path: &Path) -> Result<Self, String> {
        let contents = contents
            .map(std::str::from_utf8)
            .transpose()
            .map_err(|_| format!("invalid UTF-8 in {path:?}"))?;
        let bad = || {
            format!(
                "invalid {} configuration in {path:?}; repair the file and retry",
                agent.name()
            )
        };
        match agent {
            Agent::Codex => {
                let document = contents
                    .map_or_else(|| Ok(DocumentMut::new()), str::parse::<DocumentMut>)
                    .map_err(|_| bad())?;
                if document
                    .get("mcp_servers")
                    .is_some_and(|v| v.as_table_like().is_none())
                {
                    return Err(bad());
                }
                Ok(Self::Codex(document))
            }
            _ => {
                let document: Value = contents
                    .map_or_else(|| Ok(json!({})), serde_json::from_str)
                    .map_err(|_| bad())?;
                if !document.is_object()
                    || document.get("mcpServers").is_some_and(|v| !v.is_object())
                {
                    return Err(bad());
                }
                Ok(Self::Json(agent, document))
            }
        }
    }

    pub(super) fn contains_registration(&self) -> bool {
        match self {
            Self::Json(_, doc) => doc
                .get("mcpServers")
                .and_then(|v| v.get("continuum"))
                .is_some(),
            Self::Codex(doc) => doc
                .get("mcp_servers")
                .and_then(Item::as_table_like)
                .and_then(|v| v.get("continuum"))
                .is_some(),
        }
    }

    pub(super) fn matches(&self, command: &str) -> bool {
        match self {
            Self::Json(agent, doc) => {
                let Some(value) = doc.get("mcpServers").and_then(|v| v.get("continuum")) else {
                    return false;
                };
                if *agent != Agent::ClaudeCode {
                    return *value == json_entry(*agent, command);
                }
                let Some(entry) = value.as_object() else {
                    return false;
                };
                entry
                    .get("type")
                    .is_none_or(|ty| ty.as_str() == Some("stdio"))
                    && entry.get("command").and_then(Value::as_str) == Some(command)
                    && entry.get("args") == Some(&json!(["serve"]))
                    && entry
                        .get("env")
                        .is_none_or(|v| v.as_object().is_some_and(serde_json::Map::is_empty))
                    && entry
                        .keys()
                        .all(|key| matches!(key.as_str(), "type" | "command" | "args" | "env"))
            }
            Self::Codex(doc) => {
                let Some(entry) = doc
                    .get("mcp_servers")
                    .and_then(Item::as_table_like)
                    .and_then(|v| v.get("continuum"))
                    .and_then(Item::as_table_like)
                else {
                    return false;
                };
                entry.get("command").and_then(Item::as_str) == Some(command)
                    && entry
                        .get("args")
                        .and_then(Item::as_array)
                        .is_some_and(|args| {
                            args.len() == 1
                                && args.get(0).and_then(toml_edit::Value::as_str) == Some("serve")
                        })
                    && entry
                        .iter()
                        .all(|(key, _)| matches!(key, "command" | "args"))
            }
        }
    }

    pub(super) fn install(&mut self, command: &str) -> Result<(), String> {
        match self {
            Self::Json(agent, doc) => doc["mcpServers"]["continuum"] = json_entry(*agent, command),
            Self::Codex(doc) => {
                if doc.get("mcp_servers").is_none() {
                    let mut table = Table::new();
                    table.set_implicit(true);
                    doc["mcp_servers"] = Item::Table(table);
                }
                let mut args = Array::new();
                args.push("serve");
                let parent = &mut doc["mcp_servers"];
                if let Some(servers) = parent.as_inline_table_mut() {
                    let mut entry = toml_edit::InlineTable::new();
                    entry.insert("command", command.into());
                    entry.insert("args", args.into());
                    servers.insert("continuum", entry.into());
                } else {
                    let servers = parent
                        .as_table_mut()
                        .ok_or("mcp_servers must be a TOML table")?;
                    let mut entry = Table::new();
                    entry.insert("command", value(command));
                    entry.insert("args", value(args));
                    servers.insert("continuum", Item::Table(entry));
                }
            }
        }
        Ok(())
    }

    pub(super) fn remove(&mut self) {
        match self {
            Self::Json(_, doc) => {
                if let Some(servers) = doc.get_mut("mcpServers").and_then(Value::as_object_mut) {
                    servers.remove("continuum");
                }
            }
            Self::Codex(doc) => {
                if let Some(servers) = doc.get_mut("mcp_servers").and_then(Item::as_table_like_mut)
                {
                    servers.remove("continuum");
                }
            }
        }
    }

    pub(super) fn to_bytes(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Json(agent, doc) => serde_json::to_string_pretty(doc)
                .map(|text| (text + "\n").into_bytes())
                .map_err(|_| format!("could not serialize {} configuration", agent.name())),
            Self::Codex(doc) => Ok(doc.to_string().into_bytes()),
        }
    }
}

fn json_entry(agent: Agent, command: &str) -> Value {
    match agent {
        Agent::ClaudeCode => json!({"type":"stdio", "command":command, "args":["serve"]}),
        Agent::Copilot => {
            json!({"type":"local", "command":command, "args":["serve"], "env":{}, "tools":["*"]})
        }
        _ => json!({"command":command, "args":["serve"]}),
    }
}
