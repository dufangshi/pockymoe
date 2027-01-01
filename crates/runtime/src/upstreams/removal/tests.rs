use super::*;

const KEY: &str = "fixture-upstream-secret";

fn put(path: &Path, text: &str) {
    private_write(path, text.as_bytes()).unwrap();
}
fn connection(dir: &Path, name: &str, protocol: &str, policy: Option<&str>) -> Connection {
    let mut input = json!({"name":name,"protocol":protocol,"baseUrl":"https://example.invalid/v1",
        "apiKey":KEY,"model":"m1"});
    if let Some(harness) = policy {
        input["modelPolicies"][harness] = json!({"modelIds":["m1","m2"],"defaultModel":"m1"});
    }
    let saved = connections::upsert(dir, serde_json::from_value(input).unwrap()).unwrap();
    connections::get(dir, saved["id"].as_str().unwrap()).unwrap()
}
use connections::Connection;

struct Lab {
    temp: tempfile::TempDir,
    homes: Homes,
}
impl Lab {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let homes = native::HARNESSES
            .map(|harness| (harness.to_owned(), temp.path().join("homes").join(harness)))
            .into();
        Self { temp, homes }
    }
    fn dir(&self) -> PathBuf {
        self.temp.path().join("store")
    }
    fn home(&self, harness: &str) -> &Path {
        &self.homes[harness]
    }
    fn apply(&self, c: &Connection, harness: &str) {
        connections::apply_at(&self.dir(), c, harness, "m1", self.home(harness)).unwrap();
    }
    /// Every file below the lab, so a test can compare or search all of it.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        fn walk(path: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for entry in std::fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.insert(path.clone(), std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(self.temp.path(), &mut out);
        out
    }
    fn assert_forgotten(&self, c: &Connection) {
        for (path, text) in self.files() {
            assert!(
                !text.contains(&c.api_key),
                "{} keeps the key",
                path.display()
            );
            assert!(!text.contains(&c.id), "{} names it", path.display());
        }
    }
}

fn sign_in(lab: &Lab, harness: &str) {
    let root = lab.home(harness);
    match harness {
        "claude" => {
            put(
                &root.join("settings.json"),
                r#"{"model":"native","hooks":{}}"#,
            );
            put(
                &root.join(".credentials.json"),
                r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":1}}"#,
            );
        }
        "codex" => {
            put(
                &root.join("config.toml"),
                "model = \"native\"\n[mcp_servers.own]\ncommand = \"keep\"\n",
            );
            put(
                &root.join("auth.json"),
                r#"{"auth_mode":"chatgpt","tokens":{"access_token":"a","refresh_token":"r"}}"#,
            );
        }
        "gemini" => {
            put(
                &root.join("settings.json"),
                r#"{"security":{"auth":{"selectedType":"oauth-personal"}},"model":{"name":"native"}}"#,
            );
            put(
                &root.join("oauth_creds.json"),
                r#"{"access_token":"a","refresh_token":"r","expiry_date":1}"#,
            );
        }
        "grok" => {
            put(
                &root.join("config.toml"),
                "[models]\ndefault = \"native\"\n",
            );
            put(
                &root.join("auth.json"),
                r#"{"x":{"auth_mode":"oidc","key":"a","refresh_token":"r","issuer":"https://i.invalid","expires_at":"2000-01-01T00:00:00Z"}}"#,
            );
        }
        _ => {
            put(
                &root.join(".credentials.yaml"),
                "version: 1\nrefs:\n  DEEPSEEK_API_KEY: own-key\n",
            );
            put(
                &root.join("profiles/web/cordis.patch.yml"),
                "- id: acp\n  config: {provider: deepseek-official, model: native}\n- id: llm-deepseek\n  config: {baseURL: 'https://own.invalid', apiKeyEnv: DEEPSEEK_API_KEY}\n",
            );
        }
    }
}

fn protocol(harness: &str) -> &'static str {
    match harness {
        "claude" => "anthropic",
        "gemini" => "gemini",
        "deepseek" => "openai_chat",
        _ => "openai_responses",
    }
}

#[test]
fn a_default_returns_to_the_native_sign_in_and_leaves_no_key_behind() {
    for harness in native::HARNESSES {
        let lab = Lab::new();
        let dir = lab.dir();
        sign_in(&lab, harness);
        let c = connection(&dir, "Shared", protocol(harness), None);
        connections::set_agent_access(&dir, &c.id, true).unwrap();
        lab.apply(&c, harness);
        let planned = plan(&dir, &c.id, &lab.homes).unwrap();
        assert_eq!(planned.dependencies.len(), 1, "{harness}");
        let dependency = &planned.dependencies[0];
        assert_eq!(
            (dependency.kind, dependency.harness.as_str()),
            ("default", harness)
        );
        assert!(!dependency.sign_in_required, "{harness}");
        // Planning wrote nothing.
        assert!(connections::binding(&dir, harness).unwrap().is_some());

        execute(&dir, &c.id, &lab.homes).unwrap();
        lab.assert_forgotten(&c);
        assert!(connections::binding(&dir, harness).unwrap().is_none());
        let status = native::inventory_at(&dir, &lab.homes).unwrap();
        assert_eq!(status[harness]["available"], true, "{harness}");
        assert_eq!(status[harness]["active"], true, "{harness}");
        let text: String = lab
            .files()
            .into_iter()
            .filter(|(path, _)| path.starts_with(lab.home(harness)))
            .map(|(_, text)| text)
            .collect();
        assert!(text.contains("native"), "{harness}");
    }
}

#[test]
fn a_default_without_a_sign_in_says_so() {
    for harness in native::HARNESSES {
        let lab = Lab::new();
        let dir = lab.dir();
        let c = connection(&dir, "Shared", protocol(harness), None);
        lab.apply(&c, harness);
        let done = execute(&dir, &c.id, &lab.homes).unwrap();
        assert!(done.dependencies[0].sign_in_required, "{harness}");
        lab.assert_forgotten(&c);
        let status = native::inventory_at(&dir, &lab.homes).unwrap();
        assert_eq!(status[harness]["available"], false, "{harness}");
    }
}

#[test]
fn an_account_signed_in_after_applying_is_kept() {
    let lab = Lab::new();
    let dir = lab.dir();
    let c = connection(&dir, "Shared", "openai_responses", None);
    lab.apply(&c, "codex");
    put(
        &lab.home("codex").join("auth.json"),
        r#"{"auth_mode":"chatgpt","tokens":{"access_token":"new","refresh_token":"new-refresh"}}"#,
    );
    let done = execute(&dir, &c.id, &lab.homes).unwrap();
    assert!(!done.dependencies[0].sign_in_required);
    let auth = std::fs::read_to_string(lab.home("codex").join("auth.json")).unwrap();
    assert!(auth.contains("new-refresh"));
}

#[test]
fn a_grouped_source_leaves_alone_and_the_default_stays() {
    let lab = Lab::new();
    let dir = lab.dir();
    let primary = connection(&dir, "Primary", "anthropic", Some("claude"));
    let member = connection(&dir, "Member", "anthropic", Some("claude"));
    let other = connection(&dir, "Other", "anthropic", Some("claude"));
    connections::apply_selection(
        &dir,
        &primary,
        "claude",
        "",
        lab.home("claude"),
        &json!({}),
        Some(policy::Group {
            base_url: "http://127.0.0.1:1/api/harness-models/claude".into(),
            members: vec![member.clone(), other.clone()],
        }),
    )
    .unwrap();
    // The user picked one of the member's models inside Claude.
    let settings = lab.home("claude").join("settings.json");
    let mut doc = json_doc(&settings).unwrap();
    doc["model"] = json!(policy::routed_id(&member.id, "m2"));
    put(&settings, &doc.to_string());

    let done = execute(&dir, &member.id, &lab.homes).unwrap();
    assert_eq!(done.dependencies.len(), 1);
    assert_eq!(done.dependencies[0].kind, "group");
    assert_eq!(done.dependencies[0].models, ["m1", "m2"]);
    let binding = connections::binding(&dir, "claude").unwrap().unwrap();
    assert_eq!(binding.connection_id, primary.id);
    assert_eq!(
        binding.sources.keys().collect::<BTreeSet<_>>(),
        BTreeSet::from([&primary.id, &other.id])
    );
    let profile = active_profile(&dir, "claude").unwrap().unwrap();
    assert_eq!(profile.models.len(), 4);
    let kept = policy::routed_id(&other.id, "m2");
    connections::applied_route(&dir, &profile, &kept).unwrap();
    for text in lab.files().values() {
        assert!(!text.contains(&member.id));
    }
}

#[test]
fn a_codex_group_gets_a_new_catalog_without_the_source() {
    let lab = Lab::new();
    let dir = lab.dir();
    let root = lab.home("codex").to_owned();
    let primary = connection(&dir, "Primary", "openai_responses", None);
    let member = connection(&dir, "Member", "openai_responses", Some("codex"));
    lab.apply(&primary, "codex");
    // What applying a group writes, without needing an installed Codex.
    let (kept, gone) = (
        policy::routed_id(&primary.id, "m1"),
        policy::routed_id(&member.id, "m1"),
    );
    let catalog = root.join("pockymoe-models-old.json");
    put(
        &catalog,
        &json!({"models":[{"slug":kept},{"slug":gone}]}).to_string(),
    );
    let mut store = load(&dir).unwrap();
    store.profiles[0].curated = true;
    store.profiles[0].model = kept.clone();
    store.profiles[0].models =
        serde_json::from_value(json!([{"id":kept,"name":"a"},{"id":gone,"name":"b"}])).unwrap();
    store.profiles[0].settings_config = json!({"model_catalog_json":catalog});
    save(&dir, &store).unwrap();
    let path = dir.join("connections.json");
    let mut doc = json_doc(&path).unwrap();
    doc["bindings"]["codex"]["sources"] =
        json!({&primary.id: primary.revision, &member.id: member.revision});
    put(&path, &doc.to_string());
    let config = root.join("config.toml");
    let mut toml = toml_doc(&config).unwrap();
    toml["model"] = value(&kept);
    toml["model_catalog_json"] = value(catalog.to_string_lossy().into_owned());
    put(&config, &toml.to_string());

    execute(&dir, &member.id, &lab.homes).unwrap();
    let toml = toml_doc(&config).unwrap();
    let new = toml["model_catalog_json"].as_str().unwrap();
    assert_ne!(Path::new(new), catalog);
    let text = std::fs::read_to_string(new).unwrap();
    assert!(text.contains(&kept) && !text.contains(&gone));
    assert_eq!(toml["model"].as_str(), Some(kept.as_str()));
    let profile = active_profile(&dir, "codex").unwrap().unwrap();
    assert_eq!(profile.settings_config["model_catalog_json"], new);

    // A catalog that cannot be rewritten stops the deletion before any change.
    let primary_only = connection(&dir, "Again", "openai_responses", Some("codex"));
    let mut doc = json_doc(&path).unwrap();
    doc["bindings"]["codex"]["sources"][&primary_only.id] = json!(primary_only.revision);
    put(&path, &doc.to_string());
    std::fs::remove_file(new).unwrap();
    let before = lab.files();
    assert!(execute(&dir, &primary_only.id, &lab.homes).is_err());
    assert_eq!(lab.files(), before);
}

#[test]
fn thread_sources_and_dsh_routes_go_without_touching_other_defaults() {
    let lab = Lab::new();
    let dir = lab.dir();
    let gone = connection(&dir, "Gone", "openai_chat", None);
    let mut kept = connection(&dir, "Kept", "openai_chat", None);
    kept.api_key = "another-secret".into();
    let saved = connections::upsert(&dir, kept).unwrap();
    let kept = connections::get(&dir, saved["id"].as_str().unwrap()).unwrap();
    lab.apply(&gone, "deepseek");
    lab.apply(&kept, "deepseek");
    let planned = plan(&dir, &gone.id, &lab.homes).unwrap();
    assert!(!planned.in_use());
    assert_eq!(planned.dependencies[0].kind, "route");
    assert_eq!(planned.dependencies[0].models, ["m1"]);
    assert_eq!(planned.dsh_providers.len(), 1);
    execute(&dir, &gone.id, &lab.homes).unwrap();
    lab.assert_forgotten(&gone);
    let patch = std::fs::read_to_string(lab.home("deepseek").join("profiles/web/cordis.patch.yml"))
        .unwrap();
    let active = active_profile(&dir, "deepseek").unwrap().unwrap();
    assert!(patch.contains(&dsh::provider_id(&active)));
    assert_eq!(
        connections::binding(&dir, "deepseek")
            .unwrap()
            .unwrap()
            .connection_id,
        kept.id
    );

    let source = connection(&dir, "Source", "openai_responses", None);
    connections::set_thread_sources(
        &dir,
        "codex",
        &BTreeMap::new(),
        BTreeMap::from([(source.id.clone(), source.revision.clone())]),
    )
    .unwrap();
    let done = execute(&dir, &source.id, &lab.homes).unwrap();
    assert_eq!(done.dependencies[0].kind, "threadSource");
    assert!(connections::thread_sources_of(&dir, "codex")
        .unwrap()
        .is_empty());
    lab.assert_forgotten(&source);
}

#[test]
fn every_failed_or_interrupted_step_puts_all_files_back() {
    let lab = Lab::new();
    let dir = lab.dir();
    sign_in(&lab, "codex");
    sign_in(&lab, "claude");
    let c = {
        let mut c = connection(&dir, "Shared", "openai_responses", None);
        c.catalog = Some(connections::Catalog {
            protocols: vec!["openai_responses".into(), "anthropic".into()],
            ..Default::default()
        });
        let catalog = c.catalog.clone().unwrap();
        connections::set_catalog(&dir, &c.id, &c.revision, catalog).unwrap();
        c
    };
    lab.apply(&c, "codex");
    lab.apply(&c, "claude");
    let before = lab.files();
    let mut steps = 0;
    for fail_at in 0.. {
        let result = execute_with(&dir, &c.id, &lab.homes, |step| {
            ensure!(step != fail_at, "injected");
            Ok(())
        });
        if result.is_ok() {
            steps = fail_at;
            break;
        }
        assert_eq!(lab.files(), before, "step {fail_at}");
    }
    assert!(steps >= 5, "{steps}");
    lab.assert_forgotten(&c);

    // The process died after the first write: the next start undoes it.
    let lab = Lab::new();
    let dir = lab.dir();
    let (a, b) = (dir.join("a.json"), dir.join("b.json"));
    put(&a, "new a");
    put(&b, "old b");
    let entries = vec![
        Entry {
            path: a.clone(),
            before: Some("old a".into()),
            after: "new a".into(),
        },
        Entry {
            path: b.clone(),
            before: Some("old b".into()),
            after: "new b".into(),
        },
    ];
    put(&journal(&dir), &serde_json::to_string(&entries).unwrap());
    recover(&dir).unwrap();
    assert_eq!(read(&a).unwrap().unwrap(), "old a");
    // It died after the last write: the deletion stands.
    put(&a, "new a");
    put(&b, "new b");
    put(&journal(&dir), &serde_json::to_string(&entries).unwrap());
    connections::migrate(&dir).unwrap();
    assert_eq!(read(&a).unwrap().unwrap(), "new a");
    assert!(!journal(&dir).exists());
}
