//! Deleting a connection that harnesses still use. Every edit is computed
//! before the first write; a private journal undoes a half-finished deletion
//! after an error or a crash.
use super::*;
use anyhow::ensure;

pub type Homes = BTreeMap<String, PathBuf>;

/// One harness setting that depends on the connection.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dependency {
    /// `default`, `group`, `threadSource` or `route` (a route DSH keeps for
    /// threads that started on an earlier default).
    pub kind: &'static str,
    pub harness: String,
    /// What deleting does: `restoreNative`, `removeSource` or `removeRoute`.
    pub action: &'static str,
    /// The native default needs a sign-in before the harness works again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sign_in_required: bool,
    /// Models the harness loses, by upstream id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub connection_id: String,
    pub name: String,
    pub revision: String,
    pub dependencies: Vec<Dependency>,
    /// Providers DSH threads name in their model when they use this connection.
    #[serde(skip)]
    pub dsh_providers: Vec<String>,
}

impl Plan {
    pub fn harnesses_reset(&self) -> impl Iterator<Item = &str> {
        self.dependencies
            .iter()
            .filter(|dependency| dependency.kind == "default")
            .map(|dependency| dependency.harness.as_str())
    }
    /// Whether anything but a leftover DSH route uses the connection.
    pub fn in_use(&self) -> bool {
        self.dependencies
            .iter()
            .any(|dependency| dependency.kind != "route")
    }
}

/// Planned file contents, with what each file held when it was first read.
#[derive(Default)]
struct Edits {
    before: BTreeMap<PathBuf, Option<String>>,
    after: Vec<(PathBuf, String)>,
}

impl Edits {
    fn observe(&mut self, path: &Path) -> Result<()> {
        if !self.before.contains_key(path) {
            self.before.insert(path.to_owned(), read(path)?);
        }
        Ok(())
    }
    /// What the file will hold, counting the edits planned so far.
    fn text(&mut self, path: &Path) -> Result<Option<String>> {
        self.observe(path)?;
        Ok(self
            .after
            .iter()
            .find(|(edited, _)| edited == path)
            .map(|(_, text)| text.clone())
            .or_else(|| self.before[path].clone()))
    }
    fn set(&mut self, path: PathBuf, text: String) -> Result<()> {
        self.observe(&path)?;
        self.after.retain(|(edited, _)| *edited != path);
        self.after.push((path, text));
        Ok(())
    }
}

/// What deleting the connection would change. Fails when a harness's native
/// default cannot be restored, so nothing is deleted halfway.
pub fn plan(dir: &Path, id: &str, homes: &Homes) -> Result<Plan> {
    Ok(prepare(dir, id, homes)?.0)
}

/// Deletes the connection and everything in its plan. The caller holds the
/// upstream gate and has stopped the harnesses it resets.
pub fn execute(dir: &Path, id: &str, homes: &Homes) -> Result<Plan> {
    execute_with(dir, id, homes, |_| Ok(()))
}

fn execute_with(
    dir: &Path,
    id: &str,
    homes: &Homes,
    after_commit: impl FnMut(usize) -> Result<()>,
) -> Result<Plan> {
    recover(dir)?;
    let (plan, edits) = prepare(dir, id, homes)?;
    commit(dir, edits, after_commit)?;
    Ok(plan)
}

fn prepare(dir: &Path, id: &str, homes: &Homes) -> Result<(Plan, Edits)> {
    let mut edits = Edits::default();
    let (profiles_path, connections_path) =
        (dir.join("profiles.json"), dir.join("connections.json"));
    edits.observe(&profiles_path)?;
    edits.observe(&connections_path)?;
    let uses = connections::uses(dir, id)?;
    let mut store = load(dir)?;
    let home = |harness: &str| {
        homes
            .get(harness)
            .cloned()
            .unwrap_or_else(|| super::home(harness))
    };
    let consumers: Vec<Profile> = store
        .profiles
        .iter()
        .filter(|profile| uses.consumers.contains(&profile.id))
        .cloned()
        .collect();
    let mut dependencies = Vec::new();

    for harness in &uses.defaults {
        let root = home(harness);
        let (files, ready) = native::fall_back(&mut store, harness, &root)
            .with_context(|| format!("The native default of {harness} cannot be restored"))?;
        for (path, text) in files {
            edits.set(path, text)?;
        }
        dependencies.push(Dependency {
            kind: "default",
            harness: harness.clone(),
            action: "restoreNative",
            sign_in_required: !ready,
            models: Vec::new(),
        });
    }
    for harness in &uses.groups {
        let models = leave_group(&mut store, &mut edits, harness, id, &home(harness))?;
        dependencies.push(Dependency {
            kind: "group",
            harness: harness.clone(),
            action: "removeSource",
            sign_in_required: false,
            models,
        });
    }
    for harness in &uses.thread_sources {
        dependencies.push(Dependency {
            kind: "threadSource",
            harness: harness.clone(),
            action: "removeSource",
            sign_in_required: false,
            models: connections::thread_connection(dir, harness, id)
                .and_then(|connection| thread_sources::selection(&connection, harness))
                .map(|rules| rules.model_ids)
                .unwrap_or_default(),
        });
    }
    let dsh: Vec<&Profile> = consumers
        .iter()
        .filter(|profile| profile.harness == "deepseek")
        .collect();
    let mut dsh_providers = Vec::new();
    if !dsh.is_empty() {
        if let Some((models, mut providers)) =
            leave_dsh(&mut store, &mut edits, &dsh, &home("deepseek"))?
        {
            if uses.defaults.contains("deepseek") {
                // Its own edit above already took the official entry back.
                providers.extend(dsh.iter().map(|profile| dsh::selected_provider(profile)));
            } else {
                dependencies.push(Dependency {
                    kind: "route",
                    harness: "deepseek".into(),
                    action: "removeRoute",
                    sign_in_required: false,
                    models: models.into_iter().collect(),
                });
            }
            dsh_providers = providers.into_iter().collect();
        }
    }

    store
        .profiles
        .retain(|profile| !uses.consumers.contains(&profile.id));
    store
        .backups
        .retain(|backup| !uses.backups.contains(&backup.id));
    edits.set(profiles_path, serde_json::to_string_pretty(&store)?)?;
    edits.set(
        connections_path,
        connections::without_connection(dir, id, &uses)?,
    )?;
    let plan = Plan {
        connection_id: id.to_owned(),
        name: uses.name,
        revision: uses.revision,
        dependencies,
        dsh_providers,
    };
    Ok((plan, edits))
}

/// Takes one source out of a harness's model group; its default and the other
/// sources stay as they are. Returns the models that go.
fn leave_group(
    store: &mut Store,
    edits: &mut Edits,
    harness: &str,
    id: &str,
    root: &Path,
) -> Result<Vec<String>> {
    let active = store
        .active
        .get(harness)
        .cloned()
        .context("No active group")?;
    let profile = store
        .profiles
        .iter_mut()
        .find(|profile| profile.id == active)
        .context("No active group")?;
    let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut profile.models)
        .into_iter()
        .partition(|model| policy::is_from_source(&model.id, id));
    profile.models = kept;
    let gone_model = |value: Option<&str>| value.is_some_and(|m| policy::is_from_source(m, id));
    match harness {
        "codex" => {
            let path = root.join("config.toml");
            edits.observe(&path)?;
            let mut doc = toml_doc(&path)?;
            let mut changed = false;
            if gone_model(doc.get("model").and_then(|v| v.as_str())) {
                doc["model"] = value(&profile.model);
                changed = true;
            }
            let catalog = doc
                .get("model_catalog_json")
                .and_then(|v| v.as_str())
                .filter(|path| policy::is_catalog_file(path))
                .map(str::to_owned);
            if let Some(old) = catalog {
                let content = read(Path::new(&old))?.context("The Codex model catalog is gone")?;
                let (new, content) = policy::catalog_without_source(root, &content, id)?;
                let new_name = new.to_string_lossy().into_owned();
                edits.set(new, content)?;
                if profile.settings_config["model_catalog_json"] == old.as_str() {
                    profile.settings_config["model_catalog_json"] = json!(new_name);
                }
                doc["model_catalog_json"] = value(new_name);
                changed = true;
            }
            if changed {
                edits.set(path, doc.to_string())?;
            }
        }
        "claude" => {
            let path = root.join("settings.json");
            edits.observe(&path)?;
            let mut doc = json_doc(&path)?;
            let mut changed = false;
            if gone_model(doc["model"].as_str()) {
                doc.as_object_mut().unwrap().remove("model");
                changed = true;
            }
            for key in ["ANTHROPIC_MODEL", "CLAUDE_CODE_SUBAGENT_MODEL"] {
                if gone_model(doc.pointer(&format!("/env/{key}")).and_then(Value::as_str)) {
                    doc["env"][key] = json!(profile.model);
                    changed = true;
                }
            }
            if changed {
                edits.set(path, serde_json::to_string_pretty(&doc)?)?;
            }
        }
        _ => bail!("Unsupported model group"),
    }
    Ok(gone
        .iter()
        .map(|model| policy::wire_id(&model.id).to_owned())
        .collect())
}

/// Removes the routes and keys DSH keeps for these profiles, here and in the
/// backups that stay. Returns the model and provider ids that go, or None when
/// its files no longer mention them.
fn leave_dsh(
    store: &mut Store,
    edits: &mut Edits,
    profiles: &[&Profile],
    root: &Path,
) -> Result<Option<(BTreeSet<String>, BTreeSet<String>)>> {
    let official = native::dsh_official(store, root);
    let credentials = root.join(".credentials.yaml");
    let patches = dsh::patch_paths(root);
    let mut found: Option<(BTreeSet<String>, BTreeSet<String>)> = None;
    for path in &patches {
        let Some(text) = edits.text(path)? else {
            continue;
        };
        if let Some(removed) = dsh::without_profiles(&text, profiles, &official)? {
            edits.set(path.clone(), removed.text)?;
            let (models, providers) = found.get_or_insert_with(Default::default);
            models.extend(removed.models);
            providers.extend(removed.providers);
        }
    }
    if let Some(text) = edits.text(&credentials)? {
        if let Some(text) = dsh::without_credentials(&text, profiles)? {
            edits.set(credentials.clone(), text)?;
            found.get_or_insert_with(Default::default);
        }
    }
    for file in store
        .backups
        .iter_mut()
        .filter(|backup| backup.harness == "deepseek")
        .flat_map(|backup| backup.files.iter_mut())
    {
        let Some(text) = &file.content else { continue };
        // A backup that cannot be read cannot be cleaned; it stays as it is.
        let cleaned = if file.path == credentials {
            dsh::without_credentials(text, profiles).unwrap_or(None)
        } else {
            dsh::without_profiles(text, profiles, &official)
                .unwrap_or(None)
                .map(|removed| removed.text)
        };
        if cleaned.is_some() {
            file.content = cleaned;
        }
    }
    Ok(found)
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    before: Option<String>,
    after: String,
}

fn journal(dir: &Path) -> PathBuf {
    dir.join("removal-journal.json")
}

fn commit(
    dir: &Path,
    edits: Edits,
    mut after_commit: impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let Edits { before, after } = edits;
    let entries: Vec<Entry> = after
        .into_iter()
        .map(|(path, after)| Entry {
            before: before[&path].clone(),
            path,
            after,
        })
        .filter(|entry| entry.before.as_deref() != Some(entry.after.as_str()))
        .collect();
    for (path, expected) in &before {
        ensure!(read(path)? == *expected, "{}", write_engine::CONFLICT);
    }
    let staged = entries
        .iter()
        .map(|entry| write_engine::stage(&entry.path, entry.after.as_bytes()))
        .collect::<Result<Vec<_>>>()?;
    private_write(&journal(dir), &serde_json::to_vec(&entries)?)?;
    let result = (|| -> Result<()> {
        for (i, (entry, file)) in entries.iter().zip(staged).enumerate() {
            write_engine::commit(file, &entry.path, entry.before.as_deref())?;
            after_commit(i)?;
        }
        Ok(())
    })();
    if result.is_err() {
        // A failed rollback keeps the journal for the next start.
        roll_back(&entries)?;
    }
    std::fs::remove_file(journal(dir))?;
    result
}

/// Undoes only our own writes; a later change by someone else stays.
fn roll_back(entries: &[Entry]) -> Result<()> {
    for entry in entries.iter().rev() {
        if read(&entry.path)?.as_deref() != Some(entry.after.as_str()) {
            continue;
        }
        match &entry.before {
            Some(text) => private_write(&entry.path, text.as_bytes())?,
            None => std::fs::remove_file(&entry.path)?,
        }
    }
    Ok(())
}

/// Finishes or undoes a deletion a crash interrupted. Cheap when there is none.
pub fn recover(dir: &Path) -> Result<()> {
    let Some(text) = read(&journal(dir))? else {
        return Ok(());
    };
    let entries: Vec<Entry> =
        serde_json::from_str(&text).context("The interrupted deletion's journal is unreadable")?;
    let mut complete = true;
    for entry in &entries {
        complete &= read(&entry.path)?.as_deref() == Some(entry.after.as_str());
    }
    if !complete {
        roll_back(&entries)?;
    }
    std::fs::remove_file(journal(dir))?;
    Ok(())
}

#[cfg(test)]
mod tests;
