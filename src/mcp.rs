//! One JSON-RPC message per line. Expose structured reads, not arbitrary argv.
use crate::{Error, Result, cli, emit, finish, output, run};
use clap::ArgMatches;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead},
    process::ExitCode,
};

const TOOLS: &[(&str, &str, &[&str])] = &[
    ("chats", "List permitted conversations", &[]),
    ("unread", "List unread chats", &[]),
    (
        "read",
        "Read recent messages without marking them read",
        &["peer"],
    ),
    (
        "search",
        "Search messages in one conversation",
        &["peer", "query"],
    ),
    ("message", "Get one message by ID", &["peer", "id"]),
    ("find", "Search the local archive", &["query"]),
    ("topics", "List forum topics", &["peer"]),
    (
        "preview",
        "Validate a message locally; never sends",
        &["peer", "text"],
    ),
];
fn list() -> Value {
    let tools=TOOLS.iter().map(|(name,description,required)|{
        let mut fields=json!({});
        for &k in *required{fields[k]=if k=="id"{json!({"type":"integer","minimum":1})}else{json!({"type":"string"})};}
        if !matches!(*name,"message"|"preview"){fields["limit"]=json!({"type":"integer","minimum":1,"maximum":100});}
        json!({"name":name,"description":description,"annotations":{"readOnlyHint":true},
            "inputSchema":{"type":"object","properties":fields,"required":required,"additionalProperties":false}})
    }).collect::<Vec<_>>();
    json!({"tools":tools})
}
fn arguments(p: &Value) -> Result<ArgMatches> {
    let (name, _, required) = TOOLS
        .iter()
        .find(|t| t.0 == p["name"])
        .ok_or_else(Error::usage)?;
    let args = &p["arguments"];
    let mut argv = vec!["tgram".to_owned(), "--read-only".into()];
    if *name == "preview" {
        argv.extend(["send".into(), "--dry-run".into()]);
    } else {
        argv.push(name.to_string());
    }
    if !args["limit"].is_null() {
        argv.extend([
            "--limit".into(),
            args["limit"].as_u64().ok_or_else(Error::usage)?.to_string(),
        ]);
    }
    if !required.is_empty() {
        argv.push("--".into());
    }
    for &key in *required {
        if key == "id" {
            argv.push(args[key].as_u64().ok_or_else(Error::usage)?.to_string());
        } else {
            argv.push(args[key].as_str().ok_or_else(Error::usage)?.to_owned());
        }
    }
    cli::cli()
        .try_get_matches_from(argv)
        .map_err(|_| Error::usage())
}
async fn call(p: &Value, server: &ArgMatches) -> Value {
    let mut result = json!({"ok":false});
    let r = match arguments(p) {
        Ok(m) => run(&m, server, &mut result).await,
        Err(e) => Err(e),
    };
    let mut result = finish(result, r);
    output::project(&mut result, server);
    json!({"content":[{"type":"text","text":result.to_string()}],"isError":result["ok"]!=true})
}
async fn rpc(line: &str, server: &ArgMatches) -> Option<Value> {
    let Ok(req) = serde_json::from_str::<Value>(line) else {
        return Some(
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
        );
    };
    let id = req.get("id")?;
    let result = match req["method"].as_str() {
        Some("initialize") => json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},
            "serverInfo":{"name":"tgram","version":env!("CARGO_PKG_VERSION")}}),
        Some("ping") => json!({}),
        Some("tools/list") => list(),
        Some("tools/call") => call(&req["params"], server).await,
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
pub async fn serve(root: &ArgMatches) -> ExitCode {
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else {
            return ExitCode::FAILURE;
        };
        if let Some(r) = rpc(&line, root).await
            && emit(&r).is_err()
        {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

#[test]
fn tools_cannot_override_profile_or_run_commands() {
    for name in ["watch", "login", "send", "export", "download", "delete"] {
        assert!(arguments(&json!({"name":name})).is_err());
    }
    for name in ["chats", "unread"] {
        assert!(arguments(&json!({"name":name,"arguments":{"limit":1}})).is_ok());
    }
    let m = arguments(&json!({"name":"read","arguments":{"peer":"--config"}})).unwrap();
    assert!(m.get_flag("read-only"));
    assert!(m.get_one::<String>("config").is_none());
}
