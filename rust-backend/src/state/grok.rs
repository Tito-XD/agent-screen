//! Only roster metadata and allowlisted blob filenames are read. Never transcripts/auth.
use super::observer::{small_json, stamp};
use super::{basename, clean};
use crate::common::{number, string};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
#[derive(Clone)]
struct Blob {
    path: PathBuf,
    scope: String,
    transcript: Option<String>,
}
fn decode32(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bits = 0u32;
    let mut count = 0;
    for b in s.bytes() {
        let b = b.to_ascii_uppercase();
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | v as u32;
        count += 5;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    String::from_utf8(out).ok()
}
fn blobs(root: &Path) -> Result<Vec<Blob>> {
    if root.is_symlink() {
        bail!("Grok metadata symlink");
    }
    let paths = if root.is_dir() {
        fs::read_dir(root)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect()
    } else {
        vec![root.to_owned()]
    };
    let mut result = Vec::new();
    for path in paths {
        if path.is_symlink() || path.extension().is_none_or(|s| s != "blob") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()).and_then(decode32) else {
            continue;
        };
        let (scope, rest) = if name == "roster.last-roster" {
            ("".to_owned(), name.as_str())
        } else if let Some(tail) = name.strip_prefix("sand.client.slice.account.") {
            let Some((scope, rest)) = tail.split_once('.') else {
                continue;
            };
            if scope.is_empty() {
                continue;
            }
            (scope.to_owned(), rest)
        } else {
            continue;
        };
        let transcript = if rest == "roster.last-roster" {
            None
        } else if let Some(id) = rest.strip_prefix("transcript.replicas.") {
            if id.is_empty()
                || id.len() > 256
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                continue;
            }
            Some(id.to_owned())
        } else {
            continue;
        };
        result.push(Blob {
            path,
            scope,
            transcript,
        });
    }
    Ok(result)
}
pub fn grok_scopes(root: &Path) -> Result<Vec<String>> {
    Ok(blobs(root)?
        .into_iter()
        .map(|b| b.scope)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}
fn scoped(root: &Path, scope: Option<&str>) -> Result<(Option<String>, Vec<Blob>)> {
    let blobs = blobs(root)?;
    let scopes: BTreeSet<_> = blobs.iter().map(|b| b.scope.clone()).collect();
    let selected = if let Some(s) = scope {
        if !scopes.contains(s) {
            bail!("Grok account metadata unavailable");
        }
        Some(s.to_owned())
    } else {
        if scopes.len() > 1 {
            bail!("Select Grok account scope");
        }
        scopes.into_iter().next()
    };
    Ok((
        selected.clone(),
        blobs
            .into_iter()
            .filter(|b| selected.as_ref() == Some(&b.scope))
            .collect(),
    ))
}
fn items(path: &Path) -> Result<Vec<Value>> {
    let doc = small_json(path)?;
    let Some(rows) = doc["value"]["rows"].as_array() else {
        bail!("Grok roster schema unavailable");
    };
    Ok(rows.iter().filter(|v| v.is_object()).cloned().collect())
}
pub fn read_grok_roster(root: &Path, scope: Option<&str>) -> Result<Vec<Value>> {
    let (_, blobs) = scoped(root, scope)?;
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    for blob in blobs {
        if blob.transcript.is_some() {
            continue;
        }
        for item in items(&blob.path)? {
            if item["isRemovedFromSidebar"] == true || item["isHiddenFromSidebar"] == true {
                continue;
            }
            let Some(id) = item["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.chars().count() <= 256)
            else {
                continue;
            };
            let name = clean(&item["title"], 2048);
            let mut row = json!({"id":id,"title":if name.is_empty(){clean(&item["name"],2048)}else{name},"updated_at":stamp(&item["updatedAt"]).max(0.)});
            if let Some(location) = item["path"].as_str().filter(|s| !s.trim().is_empty()) {
                row["project"] = json!(clean(&json!(basename(location)), 96));
            }
            if map
                .get(id)
                .is_none_or(|p| number(&row["updated_at"], 0.) >= number(&p["updated_at"], 0.))
            {
                map.insert(id.to_owned(), row);
            }
        }
    }
    let mut rows: Vec<_> = map.into_values().collect();
    rows.sort_by(|a, b| {
        number(&b["updated_at"], 0.)
            .total_cmp(&number(&a["updated_at"], 0.))
            .then_with(|| string(&a["id"]).cmp(string(&b["id"])))
    });
    rows.truncate(100);
    Ok(rows)
}
pub fn grok_status_candidates(root: &Path, scope: Option<&str>) -> Result<Value> {
    let (scope, blobs) = scoped(root, scope)?;
    let mut roster = BTreeSet::new();
    let mut visible = BTreeSet::new();
    let mut transcripts = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    let mut removed = BTreeSet::new();
    for blob in blobs {
        if let Some(id) = blob.transcript {
            transcripts.insert(id);
            continue;
        }
        for item in items(&blob.path)? {
            let Some(id) = item["id"].as_str().filter(|s| {
                !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| (33..=126).contains(&b))
            }) else {
                continue;
            };
            roster.insert(id.to_owned());
            if item["isHiddenFromSidebar"] == true {
                hidden.insert(id.to_owned());
            }
            if item["isRemovedFromSidebar"] == true {
                removed.insert(id.to_owned());
            }
            if !hidden.contains(id) && !removed.contains(id) {
                visible.insert(id.to_owned());
            }
        }
    }
    let unlisted: Vec<_> = transcripts.difference(&roster).cloned().collect();
    let ids: Vec<_> = visible
        .iter()
        .chain(transcripts.difference(&visible))
        .cloned()
        .collect();
    Ok(
        json!({"account_scope":scope,"agent_ids":ids.iter().take(100).collect::<Vec<_>>(),"unlisted_ids":unlisted.iter().take(100).collect::<Vec<_>>(),"roster_count":roster.len(),"visible_roster_count":visible.len(),"transcript_filename_count":transcripts.len(),"unlisted_count":unlisted.len(),"hidden_count":hidden.len(),"removed_count":removed.len(),"candidate_count":ids.len(),"truncated":ids.len()>100}),
    )
}
pub(super) fn read_live_rows(root: &Path, cache_path: &Path, now: f64) -> (Vec<Value>, Value) {
    let mut status = json!({"authorized":false,"capability":"metadata","status":"readable"});
    let result = (|| -> Result<Vec<Value>> {
        let cache = if cache_path.exists() || cache_path.is_symlink() {
            let c = small_json(cache_path)?;
            if !c.is_object() {
                bail!("Invalid cache");
            }
            if c["authorized"] == true {
                status["authorized"] = json!(true);
                status["capability"] = json!("lifecycle");
            }
            Some(c)
        } else {
            None
        };
        let roster = read_grok_roster(root, None)?;
        let metadata: Vec<_> = roster
            .iter()
            .map(|item| {
                let mut r = item.clone();
                r["source"] = json!("grok");
                r["state"] = json!("stale");
                r["project"] = json!(string(&item["project"]));
                r["metadata_only"] = json!(true);
                r
            })
            .collect();
        if cache.as_ref().is_none_or(|c| c["authorized"] == false) {
            return Ok(metadata);
        }
        let cache = cache.unwrap();
        let checked = stamp(&cache["checked_at"]);
        if cache["authorized"] != true
            || cache["version"].as_u64() != Some(1)
            || cache["ok"] != true
            || checked <= 0.
            || !(0.0..=20.0).contains(&(now - checked))
            || cache["rows"].as_array().is_none_or(|a| a.len() > 100)
        {
            bail!("Invalid or stale status cache");
        }
        let map: BTreeMap<_, _> = roster.iter().map(|r| (string(&r["id"]), r)).collect();
        let mut rows = Vec::new();
        let mut seen = BTreeSet::new();
        for value in cache["rows"].as_array().unwrap() {
            let Some(id) = value["id"].as_str() else {
                bail!("Invalid status identity");
            };
            let mut state = string(&value["state"]);
            if !matches!(
                state,
                "working" | "question" | "error" | "done" | "idle" | "unknown"
            ) || !seen.insert(id.to_owned())
            {
                bail!("Invalid status row");
            }
            let Some(roster) = map.get(id) else {
                continue;
            };
            let mut at = stamp(&value["updated_at"]);
            if matches!(state, "done" | "error") {
                let settled = stamp(&value["settled_at"]);
                if settled > 0. {
                    at = settled;
                }
                if at <= 0. || at > now {
                    state = "stale";
                } else if now - at > 900. {
                    state = "idle";
                }
            }
            let mut row = (*roster).clone();
            row["source"] = json!("grok");
            row["state"] = json!(state);
            row["project"] = json!(string(&roster["project"]));
            row["updated_at"] = json!(if state == "stale" {
                0.
            } else if at > 0. && at <= now {
                at
            } else {
                checked
            });
            rows.push(row);
        }
        rows.extend(
            metadata
                .into_iter()
                .filter(|r| !seen.contains(string(&r["id"]))),
        );
        Ok(rows)
    })();
    match result {
        Ok(rows) => (rows, status),
        Err(_) => {
            status["status"] = json!("unavailable");
            (vec![], status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn encode32(s: &str) -> String {
        const CH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
        let (mut bits, mut count) = (0u32, 0);
        let mut out = String::new();
        for b in s.bytes() {
            bits = (bits << 8) | b as u32;
            count += 8;
            while count >= 5 {
                count -= 5;
                out.push(CH[((bits >> count) & 31) as usize] as char);
            }
            bits &= (1 << count) - 1;
        }
        if count > 0 {
            out.push(CH[((bits << (5 - count)) & 31) as usize] as char);
        }
        out
    }
    #[test]
    fn cache_requires_auth_freshness_and_explicit_settled_time() {
        let d = tempfile::tempdir().unwrap();
        let roster = d
            .path()
            .join(format!("{}.blob", encode32("roster.last-roster")));
        crate::common::write_json(
            &roster,
            &json!({"value":{"rows":[{"id":"one","title":"A title","updatedAt":1000}]}}),
        )
        .unwrap();
        let cache = d.path().join("cache.json");
        let (rows, status) = read_live_rows(d.path(), &cache, 1000.);
        assert_eq!(status["capability"], "metadata");
        assert_eq!(rows[0]["metadata_only"], true);
        crate::common::write_json(&cache,&json!({"version":1,"authorized":true,"ok":true,"checked_at":1000,"rows":[{"id":"one","state":"done"}]})).unwrap();
        let (rows, _) = read_live_rows(d.path(), &cache, 1000.);
        assert_eq!(rows[0]["state"], "stale");
        assert_eq!(rows[0]["updated_at"], 0.);
        assert!(read_live_rows(d.path(), &cache, 1021.).0.is_empty());
    }
    #[test]
    fn filenames_discover_ids_without_reading_transcripts() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join(format!(
                "{}.blob",
                encode32("sand.client.slice.account.scope.transcript.replicas.agent-1")
            )),
            "not JSON: private text",
        )
        .unwrap();
        let v = grok_status_candidates(d.path(), None).unwrap();
        assert_eq!(v["agent_ids"], json!(["agent-1"]));
        assert!(read_grok_roster(d.path(), None).unwrap().is_empty());
    }
}
