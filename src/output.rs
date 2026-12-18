use crate::{Result, emit};
use clap::ArgMatches;
use serde_json::Value;
use std::io::{self, Write};

pub fn project(v: &mut Value, flags: &ArgMatches) {
    let fields = flags.get_one::<String>("fields");
    let mut remaining = flags
        .get_one::<usize>("max-text")
        .copied()
        .unwrap_or(usize::MAX);
    if fields.is_none() && remaining == usize::MAX {
        return;
    }
    let mut truncated = false;
    let mut select = |row: &mut Value, receipt: bool| {
        let Some(obj) = row.as_object_mut() else {
            return;
        };
        if let Some(names) = fields {
            obj.retain(|k, _| {
                names.split(',').any(|name| name.trim() == k)
                    || matches!(k.as_str(), "scheduled" | "scheduled_id" | "scheduled_at")
                    || receipt && matches!(k.as_str(), "id" | "chat_id" | "kind")
            });
        }
        if let Some(Value::String(s)) = obj.get_mut("text") {
            if let Some((end, _)) = s.char_indices().nth(remaining) {
                s.truncate(end);
                truncated = true;
            }
            remaining = remaining.saturating_sub(s.chars().count());
        }
    };
    for name in [
        "messages", "message", "sent", "readback", "chats", "members", "contacts", "topics",
        "account",
    ] {
        if let Some(data) = v.get_mut(name) {
            let receipt = matches!(name, "sent" | "readback");
            if let Some(list) = data.as_array_mut() {
                for row in list {
                    select(row, receipt);
                }
            } else {
                select(data, receipt);
            }
        }
    }
    if truncated {
        v["truncated"] = true.into();
    }
}
// YAML 1.2 accepts JSON scalars. Keep strings quoted, including date-like
// values, IDs with leading zeros and multiline or untrusted message text.
fn write_yaml(w: &mut impl Write, v: &Value, indent: usize) -> io::Result<()> {
    let mut entry = |key: &str, val: &Value| -> io::Result<()> {
        write!(w, "{:indent$}{key}", "")?;
        if val.as_array().is_some_and(|a| !a.is_empty())
            || val.as_object().is_some_and(|o| !o.is_empty())
        {
            writeln!(w)?;
            write_yaml(w, val, indent + 2)
        } else {
            writeln!(w, " {val}")
        }
    };
    match v {
        Value::Object(map) if !map.is_empty() => {
            for (k, v) in map {
                entry(&format!("{}:", Value::String(k.clone())), v)?
            }
        }
        Value::Array(list) if !list.is_empty() => {
            for v in list {
                entry("-", v)?
            }
        }
        _ => writeln!(w, "{:indent$}{v}", "")?,
    }
    Ok(())
}
pub fn yaml(v: &Value) -> Result<()> {
    let mut w = io::stdout().lock();
    writeln!(w, "---")?;
    write_yaml(&mut w, v, 0)?;
    Ok(())
}
pub(crate) fn plain(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
pub fn display(v: &Value, json: bool) -> Result<()> {
    if json || v["ok"] != true {
        return emit(v);
    }
    let mut out = io::stdout().lock();
    if let Some(n) = v["scanned"].as_u64() {
        writeln!(out, "Scanned: {n}  History exhausted: {}", v["exhausted"])?;
    }
    if let Some(coverage) = v["coverage"].as_array() {
        for chat in coverage {
            writeln!(
                out,
                "Chat {}: {} archived, IDs {}..{}, older history exhausted: {}",
                chat["chat_id"],
                chat["count"],
                chat["oldest_id"],
                chat["newest_id"],
                chat["older_exhausted"]
            )?;
        }
    }
    for name in ["messages", "chats", "members", "contacts", "topics", "sent"] {
        if let Some(rows) = v[name].as_array().filter(|r| !r.is_empty()) {
            for r in rows {
                let name = r["name"]
                    .as_str()
                    .or_else(|| r["sender_name"].as_str())
                    .or_else(|| r["title"].as_str())
                    .unwrap_or("");
                let content = r["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| r["media_type"].as_str())
                    .unwrap_or("");
                let count = r["unread"]
                    .as_u64()
                    .map(|n| format!("  {n} unread"))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "{}  {}  {}  {}{}",
                    r["scheduled_id"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| r["id"].to_string()),
                    r["scheduled_at"]
                        .as_str()
                        .or_else(|| r["time"].as_str())
                        .unwrap_or(""),
                    plain(name),
                    plain(content),
                    count
                )?;
            }
            if let Some(status) = v["delivery"].as_str() {
                writeln!(out, "Delivery: {status}")?;
            }
            return Ok(());
        }
    }
    if v["messages"].is_array() && (v["scanned"].is_number() || v["coverage"].is_array()) {
        writeln!(out, "No matches.")?;
    } else if v["dry_run"] == true && (v["args"].is_array() || v["affected"].is_number()) {
        writeln!(out, "{v:#}")?;
    } else if v["dry_run"] == true {
        writeln!(
            out,
            "Preview only · {} · {} text(s) · no connection",
            plain(v["peer"].as_str().unwrap_or("account")),
            v["messages"].as_u64().unwrap_or_default()
        )?;
    } else {
        writeln!(out, "{v:#}")?;
    }
    Ok(())
}
#[test]
fn unicode_budget_and_receipts() {
    let m = crate::cli::cli()
        .try_get_matches_from(["tgram", "read", "me", "--fields", "text", "--max-text", "3"])
        .unwrap();
    let mut result = serde_json::json!({"messages":[{"text":"한글","id":1},{"text":"🙂a","id":2}],"sent":[{"id":3,"text":"x"}]});
    project(&mut result, &m);
    assert_eq!(result["messages"][1]["text"], "🙂");
    assert_eq!(result["sent"][0]["id"], 3);
    assert!(result["messages"][0].get("id").is_none());
    assert_eq!(result["truncated"], true);
}

#[test]
fn yaml_quotes_strings_and_preserves_sequences() {
    let mut data = vec![];
    write_yaml(
        &mut data,
        &serde_json::json!({"a":["001","yes","x\ny"],"ok":true}),
        0,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(data).unwrap(),
        "\"a\":\n  - \"001\"\n  - \"yes\"\n  - \"x\\ny\"\n\"ok\": true\n"
    );
}
