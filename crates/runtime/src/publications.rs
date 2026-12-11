//! Explicitly published transcripts. A capability can read only the owner's
//! selected turns and turns created after publication, never a private DTO.
use crate::history::{is_substantive_answer, turn_activity, ActivityRow};
use crate::Supervisor;
use aes_gcm::{
    aead::{rand_core::RngCore, Aead, KeyInit, OsRng, Payload},
    Aes256Gcm, Nonce,
};
use anyhow::{ensure, Result};
use base64::Engine;
use pockymoe_protocol::{now_rfc3339, ThreadHistoryItemDto, ThreadTurnDto};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePublication {
    pub turn_ids: Vec<String>,
    pub theme: String,
    // Delivered only via the encrypted owner channel, never to the relay.
    pub encryption_key: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publication {
    thread_id: String,
    turn_ids: HashSet<String>,
    after_ordinal: i64,
    theme: String,
    created_at: String,
    // None is only for already-stored plaintext v1 publication capabilities.
    #[serde(default)]
    encryption_key: Option<String>,
    /// What each turn shows. `prose` (links created since the field exists): the
    /// agent's messages with tool work reduced to counts. None (older links): only
    /// the turn's last reply, so an existing link never starts publishing more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    projection: Option<String>,
}

const PROSE_PROJECTION: &str = "prose";

/// Binding removes legacy capabilities in the same transaction as the trust pin.
pub fn delete_keyless_publications(conn: &rusqlite::Connection) -> Result<()> {
    let rows = conn
        .prepare("SELECT key,value FROM kv WHERE key LIKE 'publication:%'")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (key, raw) in rows {
        let policy: Publication = serde_json::from_str(&raw)?;
        if policy.encryption_key.is_none() {
            conn.execute("DELETE FROM kv WHERE key=?1", [key])?;
        }
    }
    Ok(())
}

impl Supervisor {
    pub async fn create_publication(
        &self,
        thread: &str,
        input: CreatePublication,
    ) -> Result<Value> {
        ensure!(
            !input.turn_ids.is_empty() && input.turn_ids.len() <= 10_000,
            "Select at least one turn"
        );
        decode_key(&input.encryption_key)?;
        self.get_thread(thread)?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        let policy = self.db.with(|conn| {
            let mut stmt =
                conn.prepare("SELECT id,ordinal FROM thread_turns WHERE thread_id=?1")?;
            let rows = stmt
                .query_map([thread], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(
                input
                    .turn_ids
                    .iter()
                    .all(|id| rows.iter().any(|(known, _)| known == id)),
                "Selected turn not found"
            );
            Ok(Publication {
                thread_id: thread.into(),
                turn_ids: input.turn_ids.into_iter().collect(),
                after_ordinal: rows.iter().map(|(_, n)| *n).max().unwrap_or(0),
                theme: if input.theme == "light" {
                    "light"
                } else {
                    "dark"
                }
                .into(),
                created_at: now_rfc3339(),
                encryption_key: Some(input.encryption_key),
                projection: Some(PROSE_PROJECTION.into()),
            })
        })?;
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO kv(key,value) VALUES (?1,?2)",
                params![
                    format!("publication:{token}"),
                    serde_json::to_string(&policy)?
                ],
            )?;
            Ok(())
        })?;
        match self.build_publication(&token).await {
            // `omittedImages`: images left out because they could not be read;
            // the owner's dialog warns about them (docs/account-key-trust.md#public-links).
            Ok((snapshot, omitted)) => {
                Ok(json!({"token":token,"snapshot":snapshot,"omittedImages":omitted}))
            }
            Err(error) => {
                self.revoke_publication(&token)?;
                Err(error)
            }
        }
    }

    pub fn revoke_publication(&self, token: &str) -> Result<()> {
        uuid::Uuid::parse_str(token)?;
        self.db.with(|conn| {
            conn.execute(
                "DELETE FROM kv WHERE key=?1",
                [format!("publication:{token}")],
            )?;
            Ok(())
        })
    }

    pub async fn read_publication(&self, token: &str) -> Result<Value> {
        self.build_publication(token)
            .await
            .map(|(snapshot, _)| snapshot)
    }

    /// The published snapshot, and how many of its images could not be read.
    /// Such an image is left out of `images`, so the reader sees its attachment
    /// tile without a picture, instead of the whole link failing.
    async fn build_publication(&self, token: &str) -> Result<(Value, usize)> {
        uuid::Uuid::parse_str(token)?;
        let policy: Publication = self.db.with(|conn| {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT value FROM kv WHERE key=?1",
                    [format!("publication:{token}")],
                    |r| r.get(0),
                )
                .optional()?;
            let policy: Publication = serde_json::from_str(
                &raw.ok_or_else(|| anyhow::anyhow!("Publication not found"))?,
            )?;
            let bound: bool = conn.query_row(
                "SELECT account_key_id IS NOT NULL FROM device_owner_trust WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            ensure!(
                !bound || policy.encryption_key.is_some(),
                "Publication not found"
            );
            Ok(policy)
        })?;
        let ids = self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id,ordinal FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal",
            )?;
            let rows = stmt
                .query_map([&policy.thread_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter(|(id, n)| policy.turn_ids.contains(id) || *n > policy.after_ordinal)
                .map(|(id, _)| id)
                .collect::<Vec<_>>())
        })?;
        ensure!(ids.len() <= 10_000, "Published transcript is too large");
        // Only the visible turns are read; private turns never load.
        let selected = self
            .get_thread_turns(&policy.thread_id, crate::service::TurnSelection::Ids(&ids))
            .await?;
        let title = selected.thread.title;
        let mut turns = Vec::new();
        let mut images = serde_json::Map::new();
        let mut image_bytes = 0;
        let mut omitted = HashSet::new();
        let prose = policy.projection.as_deref() == Some(PROSE_PROJECTION);
        for crate::service::NumberedTurn { turn, .. } in selected.turns {
            let projected = if prose {
                project_prose_turn(&turn)
            } else {
                project_turn(&turn)
            };
            for message in projected["messages"].as_array().unwrap() {
                if message["role"] != "user" {
                    continue;
                }
                for tail in message["text"]
                    .as_str()
                    .unwrap_or("")
                    .split("[PHOTO ")
                    .skip(1)
                {
                    let Some((path, _)) = tail.split_once(']') else {
                        continue;
                    };
                    let path = path.trim();
                    if images.contains_key(path) || omitted.contains(path) {
                        continue;
                    }
                    let (bytes, mime) = match self.thread_image(&policy.thread_id, path) {
                        Ok(image) => image,
                        Err(error) => {
                            tracing::debug!(%error, "published image left out");
                            omitted.insert(path.to_string());
                            continue;
                        }
                    };
                    image_bytes += bytes.len();
                    ensure!(
                        image_bytes <= 10 * 1024 * 1024,
                        "Published images exceed 10 MB"
                    );
                    images.insert(
                        path.into(),
                        json!(format!(
                            "data:{mime};base64,{}",
                            base64::engine::general_purpose::STANDARD.encode(bytes)
                        )),
                    );
                }
            }
            turns.push(projected);
        }
        let mut snapshot = json!({"title":title,"createdAt":policy.created_at,"updatedAt":now_rfc3339(),"live":true,"turnCount":turns.len(),"turns":turns,"theme":policy.theme,"images":images});
        if prose {
            snapshot["projection"] = PROSE_PROJECTION.into();
        }
        ensure!(
            snapshot.to_string().len() <= 16 * 1024 * 1024,
            "Published transcript exceeds 16 MB"
        );
        let omitted = omitted.len();
        match policy.encryption_key {
            Some(key) => encrypt_snapshot(&snapshot, &key).map(|sealed| (sealed, omitted)),
            None => {
                // Binding can happen through a separate offline SQLite connection
                // while this async read is in flight.
                self.db.with(|c| {
                    let bound: bool = c.query_row("SELECT account_key_id IS NOT NULL FROM device_owner_trust WHERE singleton=1", [], |r|r.get(0))?;
                    ensure!(!bound,"Publication not found");
                    Ok(())
                })?;
                Ok((snapshot, omitted))
            }
        }
    }
}

/// A turn as readers of a `prose` link see it (docs/account-key-trust.md#public-links):
/// prompts and every agent message with text, in order. Each message carries
/// `work`, the counts and times of the operations before it (never a command,
/// input, output, path or query). `answer` marks the replies the app keeps in
/// view (substantive ones and a finished turn's last message); `workAfter` is
/// what ran after the last message. Reasoning is left out.
fn project_prose_turn(turn: &ThreadTurnDto) -> Value {
    let published = |item: &ThreadHistoryItemDto| {
        item.kind == "userMessage" || (item.kind == "agentMessage" && !item.text.trim().is_empty())
    };
    let final_id = if turn.status == "inProgress" {
        None
    } else {
        turn.items
            .iter()
            .rfind(|i| published(i) && i.kind == "agentMessage")
            .map(|i| i.id.as_str())
    };
    // The Supervisor's own stretches, keyed by the published item after each.
    let rows: Vec<ActivityRow> = turn
        .items
        .iter()
        .map(|item| {
            let number = |key: &str| item.extra.get(key).and_then(Value::as_i64).unwrap_or(0);
            ActivityRow {
                item_id: item.id.clone(),
                kind: Some(item.kind.to_string()),
                status: item.status.as_deref().unwrap_or("").to_lowercase(),
                anchor: published(item),
                paths: None,
                changed_files: number("changedFiles"),
                added: number("addedLines"),
                removed: number("removedLines"),
                started_at: item.created_at.clone(),
                ended_at: item
                    .extra
                    .get("updatedAt")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| item.created_at.clone()),
            }
        })
        .collect();
    let mut work: std::collections::HashMap<Option<String>, Value> = turn_activity(&rows)
        .remove("segments")
        .and_then(|segments| match segments {
            Value::Array(segments) => Some(segments),
            _ => None,
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|mut segment| {
            let before = segment["before"].as_str().map(str::to_string);
            let fields = segment.as_object_mut()?;
            fields.remove("before");
            fields.remove("reasoning");
            Some((before, segment))
        })
        .collect();
    let messages: Vec<Value> = turn
        .items
        .iter()
        .filter(|item| published(item))
        .map(|item| {
            let mut message = json!({"role":if item.kind == "userMessage" {"user"} else {"assistant"},"text":item.text,"createdAt":item.created_at});
            if item.kind == "agentMessage"
                && (final_id == Some(item.id.as_str()) || is_substantive_answer(item))
            {
                message["answer"] = true.into();
            }
            // A prompt sent while the agent worked also follows work.
            if let Some(counts) = work.remove(&Some(item.id.clone())).filter(has_operations) {
                message["work"] = counts;
            }
            message
        })
        .collect();
    let mut projected = turn_meta(turn, messages);
    if let Some(after) = work.remove(&None).filter(has_operations) {
        projected["workAfter"] = after;
    }
    projected
}

/// A stretch of only reasoning has nothing left to show once reasoning is dropped.
fn has_operations(segment: &Value) -> bool {
    segment.as_object().is_some_and(|fields| {
        fields
            .iter()
            .any(|(key, value)| !key.ends_with("At") && value.as_i64().unwrap_or(0) > 0)
    })
}

fn project_turn(turn: &ThreadTurnDto) -> Value {
    let final_message = if turn.status == "inProgress" {
        None
    } else {
        turn.items.iter().rfind(|i| {
            i.kind == "agentMessage"
                && i.extra.get("phase").and_then(Value::as_str) != Some("commentary")
        })
    };
    let messages: Vec<_> = turn.items.iter().filter(|i| i.kind == "userMessage" || final_message.is_some_and(|last| std::ptr::eq(*i, last))).map(|i| json!({"role":if i.kind == "userMessage" {"user"} else {"assistant"},"text":i.text,"createdAt":i.created_at})).collect();
    turn_meta(turn, messages)
}

/// Times, model and the public usage numbers of a turn, around its messages.
fn turn_meta(turn: &ThreadTurnDto, messages: Vec<Value>) -> Value {
    let usage = turn.token_usage.as_ref().map(|value| {
        let fields = ["totalTokens", "inputTokens", "cachedInputTokens", "cacheWriteInputTokens", "cacheWriteOneHourInputTokens", "outputTokens", "reasoningOutputTokens"];
        json!({"total":public_numbers(&value["total"], &fields),"last":public_numbers(&value["last"], &fields),"modelContextWindow":value["modelContextWindow"].as_u64()})
    });
    let price = turn.price_estimate.as_ref().map(|value| {
        let mut price = public_numbers(
            value,
            &[
                "inputUsd",
                "cachedInputUsd",
                "cacheWriteInputUsd",
                "outputUsd",
                "totalUsd",
            ],
        );
        for key in ["pricingModelKey", "pricingTierKey", "currency"] {
            price[key] = json!(value[key].as_str());
        }
        price
    });
    json!({"messages":messages,"startedAt":turn.started_at,"completedAt":turn.completed_at,"model":turn.model,"reasoningEffort":turn.reasoning_effort,"tokenUsage":usage,"priceEstimate":price})
}

fn public_numbers(source: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|key| {
                source[*key]
                    .as_f64()
                    .filter(|n| *n >= 0.0)
                    .map(|n| ((*key).into(), json!(n)))
            })
            .collect(),
    )
}

const PUBLIC_LINK_AAD: &[u8] = b"pockymoe-public-link-v1";

fn decode_key(key: &str) -> Result<Vec<u8>> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(key)
        .map_err(|_| anyhow::anyhow!("Invalid public link encryption key"))?;
    ensure!(bytes.len() == 32, "Invalid public link encryption key");
    Ok(bytes)
}

// Encrypt the entire projection, including title, theme and embedded images.
// Each read gets a fresh IV; AES-GCM's appended tag and base64url encoding match
// browser WebCrypto. The URL fragment contains the key, never the relay request.
fn encrypt_snapshot(snapshot: &Value, key: &str) -> Result<Value> {
    let cipher = Aes256Gcm::new_from_slice(&decode_key(key)?)
        .map_err(|_| anyhow::anyhow!("Invalid public link encryption key"))?;
    let mut iv = [0u8; 12];
    OsRng.fill_bytes(&mut iv);
    let plaintext = serde_json::to_vec(snapshot)?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &plaintext,
                aad: PUBLIC_LINK_AAD,
            },
        )
        .map_err(|_| anyhow::anyhow!("Unable to encrypt public transcript"))?;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    Ok(json!({"version":2,"iv":b64.encode(iv),"ciphertext":b64.encode(ciphertext)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_crypto_uses_webcrypto_envelope_and_authenticates_every_field() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/public-link-v2.json"))
                .unwrap();
        let key = fixture["key"].as_str().unwrap();
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let cipher = Aes256Gcm::new_from_slice(&decode_key(key).unwrap()).unwrap();
        let decrypt = |envelope: &Value, aad: &[u8]| {
            let iv = b64.decode(envelope["iv"].as_str().unwrap()).unwrap();
            let ciphertext = b64
                .decode(envelope["ciphertext"].as_str().unwrap())
                .unwrap();
            cipher.decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &ciphertext,
                    aad,
                },
            )
        };
        assert_eq!(
            serde_json::from_slice::<Value>(
                &decrypt(&fixture["envelope"], PUBLIC_LINK_AAD).unwrap()
            )
            .unwrap(),
            fixture["snapshot"]
        );
        let encrypted = encrypt_snapshot(&fixture["snapshot"], key).unwrap();
        assert_eq!(encrypted.as_object().unwrap().len(), 3);
        assert_eq!(
            serde_json::from_slice::<Value>(&decrypt(&encrypted, PUBLIC_LINK_AAD).unwrap())
                .unwrap(),
            fixture["snapshot"]
        );
        assert!(decrypt(&encrypted, b"wrong domain").is_err());
        let mut tampered = encrypted;
        let mut bytes = b64
            .decode(tampered["ciphertext"].as_str().unwrap())
            .unwrap();
        bytes[0] ^= 1;
        tampered["ciphertext"] = json!(b64.encode(bytes));
        assert!(decrypt(&tampered, PUBLIC_LINK_AAD).is_err());
        for invalid in ["", "bad+/=", "AA"] {
            assert!(decode_key(invalid).is_err());
        }
    }
}
