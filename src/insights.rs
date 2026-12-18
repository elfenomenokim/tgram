//! Local-only analysis and retention. No session or network lookups here.
use crate::{
    Error, Result,
    cli::Request,
    peer::{Info, Policy},
};
use libsql::{Connection, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn pattern(text: &str) -> Result<regex_lite::Regex> {
    regex_lite::RegexBuilder::new(text)
        .size_limit(1 << 20)
        .build()
        .map_err(|_| Error::new("invalid_regex", "Invalid or oversized regular expression."))
}

pub async fn aggregate(
    db: &Connection,
    policy: &Policy,
    a: &Request<'_>,
    chat: Option<i64>,
) -> Result<Value> {
    let timeline = a.name == "timeline";
    let width = if a.opt("by") == Some("hour") { 13 } else { 10 };
    let key = if timeline {
        format!("substr(json_extract(payload,'$.time'),1,{width})")
    } else {
        "cast(json_extract(payload,'$.sender_id') AS TEXT)".into()
    };
    let mut rows = db
        .query(
            &format!(
                "SELECT meta,{key} AS bucket,count(*) FROM messages
        JOIN rooms ON room=rooms.id WHERE (?1 IS NULL OR room=?1) AND bucket IS NOT NULL
        GROUP BY room,bucket"
            ),
            params![chat],
        )
        .await?;
    let mut groups = BTreeMap::new();
    while let Some(r) = rows.next().await? {
        let info: Info = serde_json::from_str(r.get_str(0)?).map_err(|_| Error::usage())?;
        if policy.check(&info, false).is_ok() {
            *groups.entry(r.get::<String>(1)?).or_insert(0i64) += r.get::<i64>(2)?;
        }
    }
    if timeline {
        let mut buckets = groups
            .into_iter()
            .rev()
            .take(a.limit)
            .map(|(period, count)| json!({"period":period,"count":count}))
            .collect::<Vec<_>>();
        buckets.reverse();
        Ok(json!({"timeline":buckets,"timezone":"UTC","by":a.opt("by")}))
    } else {
        let mut sorted = groups.into_iter().collect::<Vec<_>>();
        sorted.sort_by_key(|v| std::cmp::Reverse(v.1));
        let senders = sorted
            .into_iter()
            .take(a.limit)
            .map(|(id, count)| json!({"sender_id":id.parse::<i64>().ok(),"count":count}))
            .collect::<Vec<_>>();
        Ok(json!({"senders":senders}))
    }
}

// Prune whole rows and the trigram index in one transaction. Retain the
// forward cursor but let an explicit backfill reach the pruned range again.
pub async fn retain(
    db: &Connection,
    policy: &Policy,
    chat: Option<i64>,
    keep: i64,
    preview: bool,
) -> Result<Value> {
    let tx = db.transaction().await?;
    let mut selected = tx
        .query(
            "SELECT meta,count(mid) FROM rooms JOIN messages ON rooms.id=room
        WHERE (?1 IS NULL OR room=?1) GROUP BY room HAVING count(mid)>?2",
            params![chat, keep],
        )
        .await?;
    let mut targets = vec![];
    while let Some(r) = selected.next().await? {
        let info: Info = serde_json::from_str(r.get_str(0)?).map_err(|_| Error::usage())?;
        if policy.check(&info, false).is_ok() {
            targets.push((info.id, r.get::<i64>(1)? - keep))
        }
    }
    drop(selected);
    let mut affected = 0;
    for (id, n) in &targets {
        affected += *n;
        if !preview {
            let removed = tx
                .execute(
                    "DELETE FROM messages WHERE room=?1 AND mid IN
                (SELECT mid FROM messages WHERE room=?1 ORDER BY mid ASC LIMIT ?2)",
                    params![*id, *n],
                )
                .await?;
            if removed != n.unsigned_abs() {
                return Err(Error::new(
                    "archive_changed",
                    "Inspect the archive before pruning.",
                ));
            }
            tx.execute("INSERT INTO history_edge VALUES(?1,(SELECT min(mid) FROM messages WHERE room=?1),0)
                ON CONFLICT(room) DO UPDATE SET first_id=excluded.first_id,exhausted=0",[*id]).await?;
        }
    }
    if preview {
        tx.rollback().await?
    } else {
        tx.commit().await?
    }
    Ok(json!({"dry_run":preview,"keep":keep,"affected":affected,"rooms":targets.len()}))
}
