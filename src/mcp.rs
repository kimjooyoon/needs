//! Serves the [`QUESTIONS`] as tools, by the Model Context Protocol: JSON-RPC, one message on a line.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::ask::QUESTIONS;
use crate::store::Store;
use crate::{add, answer};

pub fn serve(file: &str) -> Result<(), String> {
    let mut store = Store::new(file);
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let reply = reply(&mut store, &line.map_err(|e| e.to_string())?);
        if let Some(reply) = reply {
            writeln!(out, "{reply}").and_then(|()| out.flush()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The reply to one message. A notification, which has no id, gets none.
pub fn reply(store: &mut Store, message: &str) -> Option<Value> {
    let error = |id: &Value, code: i32, text: &str| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}});
    let Ok(message) = serde_json::from_str::<Value>(message) else {
        return Some(error(&Value::Null, -32700, "not JSON"));
    };
    let id = message.get("id")?;
    let result = match message["method"].as_str().unwrap_or("") {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "needs", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let (name, arguments) = (message["params"]["name"].as_str().unwrap_or(""), &message["params"]["arguments"]);
            let argument = arguments.as_object().and_then(|all| all.values().next()?.as_str()).unwrap_or("");
            let result =
                if name == "add" { add(store, argument) } else { store.read().and_then(|d| answer(d, name, argument)) };
            let failed = result.is_err();
            json!({"content": [{"type": "text", "text": result.unwrap_or_else(|e| e)}], "isError": failed})
        }
        _ => return Some(error(id, -32601, "no such method")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn tools() -> Vec<Value> {
    let tool = |name: &str, help: &str, argument: Option<&str>| {
        let properties = argument.map(|a| json!({a: {"type": "string"}})).unwrap_or(json!({}));
        let required: Vec<_> = argument.into_iter().collect();
        json!({"name": name, "description": help, "inputSchema": {"type": "object", "properties": properties, "required": required}})
    };
    let mut tools: Vec<_> = QUESTIONS.iter().map(|q| tool(q.name, q.help, q.argument)).collect();
    tools.push(tool("add", "add one statement: KIND NAME by WHO [from|about NAME..] [has|wants|takes|gives THING..] [cost=N] [cost<=N] [level=LEVEL] [\"TEXT\"]", Some("statement")));
    tools
}
