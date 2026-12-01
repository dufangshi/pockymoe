use pockymoe_protocol::Mode;
use pockymoe_runtime::{Database, RuntimeConfig, Supervisor};
use serde_json::{json, Value};

#[tokio::test]
async fn unknown_historical_usage_is_repriced_without_rewriting_tokens_and_cache_survives_restart()
{
    check_historical_repricing("future-model").await;
    check_historical_repricing("future-model-abliterated-fast").await;
    check_historical_repricing(r#"["remote-codex","future-model-abliterated"]"#).await;
}

async fn check_historical_repricing(wire_model: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = RuntimeConfig::from_env().unwrap();
    config.mode = Mode::Relay;
    config.database_url = dir.path().join("pricing.sqlite");
    config.workspace_root = dir.path().join("workspaces");
    config.relay_server_url = Some("https://pricing.test".into());
    config.relay_agent_token = Some("pricing-fixture".into());
    let state = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![],
    );
    let usage=json!({"total":{"inputTokens":1000000,"cachedInputTokens":200000,"outputTokens":100000,"totalTokens":1100000},
        "priceEstimate":{"totalUsd":999}}).to_string();
    state.db.with(|c| {
        c.execute_batch("INSERT INTO workspaces(id,host_id,label,abs_path,created_at) VALUES('ws','host','Workspace','/isolated','now');
            INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status) VALUES('thread','ws','codex','Thread','now','now','idle');")?;
        c.execute("INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,token_usage_json) VALUES('turn','thread','completed','2026-01-01T00:00:00Z','2026-01-01T00:01:00Z',1,?1,?2)",[wire_model,&usage])?;
        Ok(())
    }).unwrap();
    let frame = state.model_pricing_sync(true, None).unwrap();
    assert_eq!(
        frame["models"],
        json!([pockymoe_protocol::pricing::model_id(wire_model)])
    );
    let pending = json!({"version":"pending","models":{"future-model":{"unpriced":true}}});
    state.accept_relay_model_pricing(&pending).unwrap();
    let stats = state.stats_summary("all", "UTC").unwrap();
    assert_eq!(stats["totals"]["unpricedTokens"], 1100000);
    assert!(stats["totals"]["costUsd"].is_null());
    let catalog = json!({"version":"official-v1","models":{"future-model":{"inputUsdPerMillion":2,"cachedInputUsdPerMillion":0.2,"outputUsdPerMillion":8}}});
    assert!(state.accept_relay_model_pricing(&catalog).unwrap());
    assert!(!state.accept_relay_model_pricing(&catalog).unwrap());
    let stats = state.stats_summary("all", "UTC").unwrap();
    assert_eq!(stats["totals"]["unpricedTokens"], 0);
    assert!((stats["totals"]["costUsd"].as_f64().unwrap() - 2.44).abs() < 1e-10);
    assert_eq!(stats["totals"]["tokens"], 1100000);
    if wire_model != "future-model" {
        let mut exact = catalog.clone();
        exact["version"] = json!("exact-variant");
        let id = pockymoe_protocol::pricing::model_id(wire_model);
        exact["models"][id.as_ref()] =
            json!({"inputUsdPerMillion":0,"cachedInputUsdPerMillion":0,"outputUsdPerMillion":0});
        state.accept_relay_model_pricing(&exact).unwrap();
        assert_eq!(
            state.stats_summary("all", "UTC").unwrap()["totals"]["costUsd"],
            0.0
        );
    }
    let mut revised = catalog.clone();
    revised["version"] = json!("account-override");
    revised["models"]["future-model"]["inputUsdPerMillion"] = json!(4);
    state.accept_relay_model_pricing(&revised).unwrap();
    assert!(
        (state.stats_summary("all", "UTC").unwrap()["totals"]["costUsd"]
            .as_f64()
            .unwrap()
            - 4.04)
            .abs()
            < 1e-10
    );
    state
        .db
        .with(|c| {
            let saved: String = c.query_row(
                "SELECT token_usage_json FROM thread_turns WHERE id='turn'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(saved, usage);
            Ok(())
        })
        .unwrap();
    drop(state);
    let reopened = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![],
    );
    assert_eq!(reopened.model_pricing()["version"], "account-override");
    assert_eq!(
        reopened.model_pricing_sync(false, None).unwrap()["version"],
        "account-override"
    );
    drop(reopened);
    config.relay_agent_token = Some("different-account".into());
    let moved = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![],
    );
    assert!(moved.model_pricing()["models"]["future-model"].is_null());
    let empty: Value = moved.model_pricing_sync(false, None).unwrap();
    assert!(empty["version"].is_null());
}

#[test]
fn heartbeat_price_version_uses_memory_after_catalog_load_and_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = RuntimeConfig::from_env().unwrap();
    config.mode = Mode::Relay;
    config.database_url = dir.path().join("pricing.sqlite");
    config.workspace_root = dir.path().join("workspaces");
    let state = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![],
    );
    assert!(state.model_pricing_sync(false, None).unwrap()["version"].is_null());
    state
        .accept_relay_model_pricing(&json!({"version":"one","models":{}}))
        .unwrap();
    state
        .accept_relay_model_pricing(&json!({"version":"two","models":{}}))
        .unwrap();
    // Removing the backing table proves heartbeats do not query the stored blob.
    state
        .db
        .with(|c| {
            c.execute_batch("DROP TABLE kv")?;
            Ok(())
        })
        .unwrap();
    for _ in 0..100 {
        assert_eq!(
            state.model_pricing_sync(false, None).unwrap()["version"],
            "two"
        );
    }
}

#[test]
fn stale_relay_catalog_forces_daily_refresh_merges_bundled_fallback_and_prices_on_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = RuntimeConfig::from_env().unwrap();
    config.mode = Mode::Relay;
    config.database_url = dir.path().join("stale.sqlite");
    config.workspace_root = dir.path().join("workspaces");
    config.relay_server_url = Some("https://pricing.test".into());
    config.relay_agent_token = Some("stale-fixture".into());

    let db = Database::open(&config.database_url).unwrap();
    let usage = json!({
        "total": {"inputTokens": 1000000, "cachedInputTokens": 0, "outputTokens": 100000},
        "last": {"inputTokens": 1000000, "outputTokens": 100000}
    })
    .to_string();
    db.with(|c| {
        c.execute_batch(
            "INSERT INTO workspaces(id,host_id,label,abs_path,created_at) VALUES('ws','host','Workspace','/isolated','now');
             INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status) VALUES('thread','ws','codex','Thread','now','now','idle');",
        )?;
        c.execute(
            "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json)
             VALUES('turn-unlisted','thread','completed','2026-11-30T10:00:00Z','2026-11-30T10:01:00Z',1,'future-gpt-7',NULL,NULL,?1)",
            [&usage],
        )?;
        c.execute(
            "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json)
             VALUES('turn-astra','thread','completed','2026-11-30T10:02:00Z','2026-11-30T10:03:00Z',2,'gpt-6.2-astra',NULL,NULL,?1)",
            [&usage],
        )?;
        Ok(())
    })
    .unwrap();

    // 1. No Relay catalog yet: stale=true, sync omits version, bundled gpt-6.2-astra is priced,
    //    unlisted model reports `noCatalog`.
    let state = Supervisor::new(config.clone(), db, vec![]);
    assert!(state.model_pricing_is_stale());
    assert!(state.model_pricing_sync(false, None).unwrap()["version"].is_null());
    let summary_no_cat = state.stats_summary("all", "UTC").unwrap();
    assert_eq!(
        summary_no_cat["coverage"]["pricingCatalogSource"],
        "bundled"
    );
    assert_eq!(summary_no_cat["coverage"]["pricingCatalogStale"], true);
    let find_model = |summary: &Value, id: &str| {
        summary["byModel"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["model"] == id)
            .unwrap()
            .clone()
    };
    let astra_offline = find_model(&summary_no_cat, "gpt-6.2-astra");
    assert_eq!(astra_offline["unpricedTokens"], 0);
    assert!(astra_offline["unpricedReason"].is_null());
    // 1M input (>272k context tier: $16/M) + 100k output ($60/M) = $22.00
    assert!((astra_offline["costUsd"].as_f64().unwrap() - 22.0).abs() < 1e-9);
    let future_no_cat = find_model(&summary_no_cat, "future-gpt-7");
    assert_eq!(future_no_cat["unpricedTokens"], 1100000);
    assert_eq!(future_no_cat["unpricedReason"], "noCatalog");
    assert_eq!(future_no_cat["unpricedReasons"], json!(["noCatalog"]));

    // 2. Seed an old cached Relay snapshot (48h old) that predates `future-gpt-7` and
    //    marks `gpt-6.2-astra` as `unpriced: true`, then reopen Supervisor.
    let stale_at = (chrono::Utc::now() - chrono::Duration::hours(48)).to_rfc3339();
    let old_snapshot = json!({
        "version": "old-v1",
        "syncedAt": stale_at,
        "source": "litellm",
        "models": {
            "gpt-6.2-astra": {"unpriced": true}
        }
    });
    // Persist directly to kv using accept + overwrite receivedAt to simulate an older binary's cache.
    state.accept_relay_model_pricing(&old_snapshot).unwrap();
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE kv SET value=?1 WHERE key LIKE 'relay_model_pricing:%'",
                [old_snapshot.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    drop(state);

    let reopened = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![],
    );
    assert!(
        reopened.model_pricing_is_stale(),
        "48h-old cached Relay snapshot must be considered stale"
    );
    assert!(
        reopened.model_pricing_sync(false, None).unwrap()["version"].is_null(),
        "stale Relay snapshot must force a refresh by sending version=null"
    );
    let summary_stale = reopened.stats_summary("all", "UTC").unwrap();
    assert_eq!(summary_stale["coverage"]["pricingCatalogSource"], "relay");
    assert_eq!(summary_stale["coverage"]["pricingCatalogStale"], true);
    // Bundled gpt-6.2-astra must not be hidden by old Relay `unpriced: true`.
    assert_eq!(
        find_model(&summary_stale, "gpt-6.2-astra")["unpricedTokens"],
        0
    );
    // Unlisted model with a synced Relay catalog reports `unknownModel`.
    assert_eq!(
        find_model(&summary_stale, "future-gpt-7")["unpricedReason"],
        "unknownModel"
    );

    // 3. Reconnect/refresh delivers fresh Relay snapshot containing `future-gpt-7`:
    //    staleness clears and historical turn is immediately priced on read.
    let fresh = json!({
        "version": "fresh-v2",
        "syncedAt": chrono::Utc::now().to_rfc3339(),
        "source": "litellm",
        "models": {
            "future-gpt-7": {
                "inputUsdPerMillion": 3.0,
                "cachedInputUsdPerMillion": 0.3,
                "outputUsdPerMillion": 15.0
            }
        }
    });
    assert!(reopened.accept_relay_model_pricing(&fresh).unwrap());
    assert!(!reopened.model_pricing_is_stale());
    assert_eq!(
        reopened.model_pricing_sync(false, None).unwrap()["version"],
        "fresh-v2"
    );
    // After 25 hours, daily refresh marks it stale again.
    assert!(reopened.model_pricing_is_stale_at(chrono::Utc::now() + chrono::Duration::hours(25)));
    let summary_fresh = reopened.stats_summary("all", "UTC").unwrap();
    assert_eq!(summary_fresh["coverage"]["pricingCatalogStale"], false);
    let future_priced = find_model(&summary_fresh, "future-gpt-7");
    assert_eq!(future_priced["unpricedTokens"], 0);
    assert!(future_priced["unpricedReason"].is_null());
    assert_eq!(future_priced["unpricedReasons"], json!([]));
    assert!((future_priced["costUsd"].as_f64().unwrap() - 4.5).abs() < 1e-9);
}
