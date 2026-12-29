use pockymoe_protocol::{ModelOptionDto, ReasoningEffortOptionDto};
use serde_json::{json, Value};

/// Grok's completion is a per-prompt snapshot. Its input already includes cache
/// reads and its output already includes reasoning, unlike ACP Usage counters.
pub fn billing_usage(update: &Value) -> Option<Value> {
    let body = update.get("update").unwrap_or(update);
    if body["sessionUpdate"] == "response_completed" {
        let usage = body.get("usage")?;
        let mut tokens = crate::usage::Tokens::parse(usage)?;
        tokens.reasoning_output_tokens = usage["reasoning_tokens"].as_u64().unwrap_or(0);
        return Some(
            json!({"total":tokens,"last":tokens,"lastScope":"request","reportKind":"delta","reportId":body.get("signature"),"source":"grokTurn"}),
        );
    }
    let usage = if body["sessionUpdate"] == "turn_completed" {
        body.get("usage")?
    } else {
        update.pointer("/_meta/usage")?
    };
    let input = usage["inputTokens"].as_u64()?;
    let output = usage["outputTokens"].as_u64()?;
    let tokens = json!({
        "inputTokens": input, "outputTokens": output,
        "totalTokens": input.saturating_add(output),
        "cachedInputTokens": usage["cachedReadTokens"].as_u64().unwrap_or(0),
        "cacheWriteInputTokens": usage["cacheCreationTokens"].as_u64().unwrap_or(0),
        "reasoningOutputTokens": usage["reasoningTokens"].as_u64().unwrap_or(0),
    });
    Some(
        json!({"total": tokens, "last": tokens, "lastScope": "turn", "cumulative": false, "source": "grokTurn", "model": update.pointer("/_meta/modelId")}),
    )
}

use super::adapter::{HarnessProjection, SessionSettingOp};

pub fn normalize_acp_effort(value: Option<&str>) -> Option<String> {
    crate::upstreams::normalize_effort(value?).filter(|effort| effort != "persistent")
}

pub fn project_session(response: &Value) -> Option<HarnessProjection> {
    let models = response.get("models")?;
    let available = models.get("availableModels")?.as_array()?;
    let current_id = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut projected = Vec::new();
    for (index, model) in available.iter().enumerate() {
        let model_id = model.get("modelId").and_then(Value::as_str)?;
        let managed = available.iter().any(|m| {
            m["modelId"]
                .as_str()
                .is_some_and(|id| id.starts_with("remote-codex/"))
        });
        if managed {
            if model_id == "remote-codex"
                || model_id.starts_with("remote-codex/")
                || !available
                    .iter()
                    .any(|m| m["modelId"] == format!("remote-codex/{model_id}"))
            {
                continue;
            }
        }
        let public_id = model_id.strip_prefix("remote-codex/").unwrap_or(model_id);
        let meta = model.get("_meta").cloned().unwrap_or(json!({}));
        let efforts = grok_efforts(&meta);
        let declared_default = meta
            .get("reasoningEfforts")
            .and_then(Value::as_array)
            .and_then(|entries| {
                entries.iter().find(|entry| {
                    entry
                        .get("default")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                })
            })
            .and_then(|entry| {
                normalize_acp_effort(
                    entry
                        .get("value")
                        .and_then(Value::as_str)
                        .or_else(|| entry.get("id").and_then(Value::as_str)),
                )
            });
        // Grok reports the restored session's current effort in reasoningEffort;
        // the marked catalog default must win when resolving Auto.
        let default_effort = declared_default
            .filter(|value| efforts.iter().any(|e| e.reasoning_effort == *value))
            .or_else(|| {
                normalize_acp_effort(meta.get("reasoningEffort").and_then(Value::as_str))
                    .filter(|value| efforts.iter().any(|e| e.reasoning_effort == *value))
            });
        projected.push(ModelOptionDto {
            id: public_id.to_string(),
            model: public_id.to_string(),
            display_name: model
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(model_id)
                .to_string(),
            description: model
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            is_default: current_id.as_deref() == Some(model_id)
                || (current_id.is_none() && index == 0),
            hidden: false,
            supported_reasoning_efforts: efforts,
            default_reasoning_effort: default_effort,
            input: vec![],
            context_window: None,
            auto_approval: None,
            selection_kind: Some("model".into()),
            acp_agent: None,
        });
    }
    if projected.is_empty() {
        return None;
    }
    let current_id =
        current_id.map(|id| id.strip_prefix("remote-codex/").unwrap_or(&id).to_owned());
    let selected = projected
        .iter()
        .find(|model| current_id.as_deref() == Some(model.model.as_str()))
        .or(projected.first())?;
    Some(HarnessProjection {
        state: models.clone(),
        models: projected.clone(),
        model: current_id.or_else(|| Some(selected.model.clone())),
        reasoning_effort: selected.default_reasoning_effort.clone(),
    })
}

pub fn apply_model(model: &str, state: &Value) -> SessionSettingOp {
    let model = if model == "remote-codex" {
        state["availableModels"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["modelId"] == "remote-codex"))
            .and_then(|row| row["name"].as_str())
            .unwrap_or(model)
    } else {
        model
    };
    let model = model.strip_prefix("remote-codex/").unwrap_or(model);
    SessionSettingOp::SetModel {
        model_id: model.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn effort_setting_uses_string_config_value_and_auto_resets_default() {
        let state = json!({"currentModelId":"build","availableModels":[{"modelId":"build","_meta":{
            "reasoningEffort":"low","reasoningEfforts":[{"value":"low"},{"value":"high","default":true}]
        }}]});
        for (input, expected) in [("low", "low"), ("high", "high"), ("auto", "high")] {
            assert!(
                matches!(apply_reasoning(input, &state), Some(SessionSettingOp::SetConfig { config_id, value }) if config_id == "reasoning_effort" && value == expected)
            );
        }
        assert!(apply_reasoning("xhigh", &state).is_none());
        assert!(apply_reasoning("bogus", &state).is_none());
    }
    #[test]
    fn managed_catalog_uses_native_ids_and_preserves_advertised_effort() {
        let state = json!({"currentModelId":"remote-codex/model-b","availableModels":[
            {"modelId":"builtin","name":"Built in"},
            {"modelId":"remote-codex","name":"model-a"},
            {"modelId":"model-a","name":"model-a"},
            {"modelId":"model-b","name":"model-b","_meta":{"reasoningEfforts":[{"value":"high","default":true}]}},
            {"modelId":"remote-codex/model-a","name":"model-a"},
            {"modelId":"remote-codex/model-b","name":"model-b"}
        ]});
        let projected = project_session(&json!({"models":state})).unwrap();
        assert_eq!(
            projected
                .models
                .iter()
                .map(|m| m.model.as_str())
                .collect::<Vec<_>>(),
            ["model-a", "model-b"]
        );
        assert_eq!(projected.model.as_deref(), Some("model-b"));
        assert!(
            matches!(apply_model("model-b", &state), SessionSettingOp::SetModel{model_id} if model_id == "model-b")
        );
        assert!(
            matches!(apply_model("remote-codex", &state), SessionSettingOp::SetModel{model_id} if model_id == "model-a")
        );
        assert_eq!(
            projected.models[1].supported_reasoning_efforts[0].reasoning_effort,
            "high"
        );
    }
}

pub fn apply_reasoning(effort: &str, state: &Value) -> Option<SessionSettingOp> {
    let wanted = resolve_effort(effort, state)?;
    let current_id = state.get("currentModelId").and_then(Value::as_str);
    let models = state.get("availableModels")?.as_array()?;
    let model = models
        .iter()
        .find(|entry| entry.get("modelId").and_then(Value::as_str) == current_id)
        .or(models.first())?;
    let selected = model
        .get("_meta")
        .and_then(|meta| meta.get("reasoningEfforts"))
        .and_then(Value::as_array)?
        .iter()
        .find(|entry| {
            normalize_acp_effort(
                entry
                    .get("value")
                    .and_then(Value::as_str)
                    .or_else(|| entry.get("id").and_then(Value::as_str)),
            )
            .as_deref()
                == Some(wanted.as_str())
        })?;
    let value = selected
        .get("value")
        .and_then(Value::as_str)
        .or_else(|| selected.get("id").and_then(Value::as_str))?;
    Some(SessionSettingOp::SetConfig {
        config_id: "reasoning_effort".into(),
        value: value.into(),
    })
}

pub fn resolve_effort(effort: &str, state: &Value) -> Option<String> {
    if effort != "auto" {
        return normalize_acp_effort(Some(effort));
    }
    let projected = project_session(&json!({"models": state}))?;
    projected
        .models
        .iter()
        .find(|m| Some(&m.model) == projected.model.as_ref())?
        .default_reasoning_effort
        .clone()
}

fn grok_efforts(meta: &Value) -> Vec<ReasoningEffortOptionDto> {
    if meta.get("supportsReasoningEffort").and_then(Value::as_bool) == Some(false) {
        return vec![];
    }
    meta.get("reasoningEfforts")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let raw = entry
                        .get("value")
                        .and_then(Value::as_str)
                        .or_else(|| entry.get("id").and_then(Value::as_str))?;
                    Some(ReasoningEffortOptionDto {
                        reasoning_effort: normalize_acp_effort(Some(raw))?,
                        description: entry
                            .get("description")
                            .and_then(Value::as_str)
                            .or_else(|| entry.get("label").and_then(Value::as_str))
                            .unwrap_or(raw)
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Grok Build reports current context occupancy on session/update's outer
/// metadata. Nested `_meta.usage.totalTokens` is cumulative billing, not context.
pub fn context_usage(update: &Value, state: &Value) -> Option<Value> {
    let used = update.pointer("/_meta/totalTokens")?.as_u64()?;
    let model_id = state.get("currentModelId")?.as_str()?;
    let model = state
        .get("availableModels")?
        .as_array()?
        .iter()
        .find(|model| model.get("modelId").and_then(Value::as_str) == Some(model_id))?;
    let size = model.pointer("/_meta/totalContextTokens")?.as_u64()?;
    (size > 0).then(|| json!({"used":used,"size":size}))
}
