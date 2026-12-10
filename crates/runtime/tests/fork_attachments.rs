#![cfg(unix)]
//! A fork owns copies of the attachments its copied prompts name; forks made
//! before that still show their source's images, and a share link of a thread
//! with an unreadable image is published with that image left out.
use std::path::Path;
use std::sync::Arc;

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::Engine;
use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Provider, SendThreadPromptInput};
use pockymoe_runtime::config::RuntimeConfig;
use pockymoe_runtime::db::Database;
use pockymoe_runtime::fake::FakeRuntime;
use pockymoe_runtime::publications::CreatePublication;
use pockymoe_runtime::Supervisor;
use serde_json::Value;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-image-bytes";

fn config(dir: &Path) -> RuntimeConfig {
    RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.join("workspaces"),
        database_url: dir.join("test.sqlite"),
        app_name: "test".into(),
        app_version: "0.12.0".into(),
        environment: "test".into(),
        auth_required: false,
        admin_username: None,
        admin_password: None,
        session_secret: None,
        relay_server_url: None,
        web_origin: None,
        relay_agent_token: None,
        enabled_providers: vec![Provider::Claude],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    }
}

async fn new_thread(state: &Supervisor, workspace: &str, title: &str) -> String {
    state
        .create_thread(CreateThreadInput {
            workspace_id: workspace.into(),
            title: Some(title.into()),
            provider: Some(Provider::Claude),
            agent_id: None,
            model: "fake".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap()
        .id
}

async fn send(state: &Arc<Supervisor>, id: &str, prompt: &str) {
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        state.prompt(
            id,
            SendThreadPromptInput {
                prompt: prompt.into(),
                client_request_id: None,
                model: None,
                reasoning_effort: None,
                collaboration_mode: None,
                images: vec![],
            },
        ),
    )
    .await
    .expect("prompt settled")
    .unwrap();
}

async fn user_text(state: &Supervisor, id: &str) -> String {
    let detail = state.get_thread_detail(id, None).await.unwrap();
    detail.turns[0]
        .items
        .iter()
        .find(|item| item.kind == "userMessage")
        .unwrap()
        .text
        .clone()
}

/// The published snapshot, decrypted, and how many images it left out.
async fn publish(state: &Supervisor, id: &str) -> (Value, u64) {
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32]);
    let detail = state.get_thread_detail(id, None).await.unwrap();
    let created = state
        .create_publication(
            id,
            CreatePublication {
                turn_ids: detail.turns.iter().map(|turn| turn.id.clone()).collect(),
                theme: "dark".into(),
                encryption_key: key,
            },
        )
        .await
        .expect("the link is published even when an image cannot be read");
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let sealed = &created["snapshot"];
    let iv = b64.decode(sealed["iv"].as_str().unwrap()).unwrap();
    let ciphertext = b64.decode(sealed["ciphertext"].as_str().unwrap()).unwrap();
    let plain = Aes256Gcm::new_from_slice(&[7u8; 32])
        .unwrap()
        .decrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &ciphertext,
                aad: b"pockymoe-public-link-v1",
            },
        )
        .unwrap();
    (
        serde_json::from_slice(&plain).unwrap(),
        created["omittedImages"].as_u64().unwrap(),
    )
}

#[tokio::test]
async fn forks_own_their_attachments_and_old_forks_show_their_lineage_only() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    let db = Database::open(&cfg.database_url).unwrap();
    let state = Arc::new(Supervisor::new(
        cfg,
        db,
        vec![Arc::new(
            FakeRuntime::new(Provider::Claude).with_slow_turn(std::time::Duration::from_millis(1)),
        )],
    ));
    let ws_path = dir.path().join("proj");
    std::fs::create_dir_all(&ws_path).unwrap();
    let ws = state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(ws_path.to_string_lossy().into()),
            git_url: None,
            label: Some("proj".into()),
        })
        .unwrap();
    let source = new_thread(&state, &ws.id, "source").await;
    let unrelated = new_thread(&state, &ws.id, "unrelated").await;
    let source_dir = ws_path.join(".temp/threads").join(&source);
    let unrelated_dir = ws_path.join(".temp/threads").join(&unrelated);
    std::fs::create_dir_all(source_dir.join("incoming/u1")).unwrap();
    std::fs::create_dir_all(&unrelated_dir).unwrap();
    std::fs::write(source_dir.join("image-0123abcd.png"), PNG).unwrap();
    std::fs::write(source_dir.join("other-0123abcd.png"), PNG).unwrap();
    std::fs::write(source_dir.join("incoming/u1/notes.txt"), "notes").unwrap();
    std::fs::write(unrelated_dir.join("secret-0123abcd.png"), PNG).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        unrelated_dir.join("secret-0123abcd.png"),
        source_dir.join("link-0123abcd.png"),
    )
    .unwrap();
    let photo = format!("./.temp/threads/{source}/image-0123abcd.png");
    let file = format!("./.temp/threads/{source}/incoming/u1/notes.txt");
    let link = format!("./.temp/threads/{source}/link-0123abcd.png");
    send(
        &state,
        &source,
        &format!("look [PHOTO {photo}] and [FILE {file}] and [PHOTO {link}]"),
    )
    .await;

    // 1. A new fork gets its own copies and its prompt names them.
    let fork = state.fork_thread(&source).await.unwrap().id;
    let text = user_text(&state, &fork).await;
    let own_photo = format!("./.temp/threads/{fork}/image-0123abcd.png");
    let own_file = format!("./.temp/threads/{fork}/incoming/u1/notes.txt");
    assert!(text.contains(&format!("[PHOTO {own_photo}]")), "{text}");
    assert!(text.contains(&format!("[FILE {own_file}]")), "{text}");
    // The link leads out of the source's lineage, so it is neither copied nor renamed.
    assert!(text.contains(&format!("[PHOTO {link}]")), "{text}");
    assert!(!ws_path
        .join(".temp/threads")
        .join(&fork)
        .join("link-0123abcd.png")
        .exists());
    assert_eq!(state.thread_image(&fork, &own_photo).unwrap().0, PNG);
    assert_eq!(
        std::fs::read_to_string(ws_path.join(own_file.trim_start_matches("./"))).unwrap(),
        "notes"
    );
    let display: String = state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT display_prompt FROM thread_turns WHERE thread_id=?1",
                [&fork],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert!(display.contains(&own_photo), "{display}");

    // 2. A fork made before copies existed still names the source's files:
    // they are served for it, while the rest of the source's directory, a link
    // out of it and an unrelated thread naming the same path are refused.
    let legacy = state.fork_thread(&source).await.unwrap().id;
    state
        .db
        .with(|c| {
            for table in [
                "thread_history_items SET item_json=replace(item_json",
                "thread_turns SET display_prompt=replace(display_prompt",
            ] {
                c.execute(
                    &format!("UPDATE {table}, ?2, ?3) WHERE thread_id=?1"),
                    [
                        &legacy,
                        &format!(".temp/threads/{legacy}/"),
                        &format!(".temp/threads/{source}/"),
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();
    assert!(user_text(&state, &legacy).await.contains(&photo));
    assert_eq!(state.thread_image(&legacy, &photo).unwrap().0, PNG);
    assert!(state.open_thread_image(&legacy, &photo).is_ok());
    let not_named = format!("./.temp/threads/{source}/other-0123abcd.png");
    assert!(state.thread_image(&legacy, &not_named).is_err());
    assert!(state.thread_image(&legacy, &link).is_err());
    send(&state, &unrelated, &format!("borrow [PHOTO {photo}]")).await;
    let refused = state.thread_image(&unrelated, &photo).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("not an attachment of this thread"),
        "{refused}"
    );

    // 3. Sharing: readable images are embedded, the rest left out and counted.
    let (snapshot, omitted) = publish(&state, &legacy).await;
    assert!(snapshot["images"][&photo]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,"));
    assert!(snapshot["images"].get(&link).is_none());
    assert_eq!(omitted, 1, "the link out of the lineage is left out");
    let (_, omitted) = publish(&state, &unrelated).await;
    assert_eq!(omitted, 1);

    // 4. Deleting the source: the fork's own copies stay readable; the old
    // fork's lineage is gone, so its share leaves those images out.
    state.delete_thread(&source).unwrap();
    assert_eq!(state.thread_image(&fork, &own_photo).unwrap().0, PNG);
    assert!(state.thread_image(&legacy, &photo).is_err());
    let (snapshot, omitted) = publish(&state, &legacy).await;
    assert_eq!(omitted, 2);
    assert!(snapshot["images"].as_object().unwrap().is_empty());
    let (snapshot, omitted) = publish(&state, &fork).await;
    assert_eq!(omitted, 1);
    assert!(snapshot["images"][&own_photo].is_string());
}
