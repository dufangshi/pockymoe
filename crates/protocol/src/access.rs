//! Pure shared route, grant merge, and WebSocket authorization rules.
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct EffectiveAccess {
    pub kind: &'static str,
    pub grant_id: Option<String>,
    pub share_id: Option<String>,
    pub scope: String,
    pub thread_id: Option<String>,
    pub thread_access: String,
    pub workspace_access: String,
    pub workspace_id: Option<String>,
    pub workspace_scope: Option<String>,
    pub workspace_ids: Vec<String>,
    pub can_create_threads: bool,
    /// The project whose attachment gave this access (`org::project_access`);
    /// after a merge, a project among the rows that matched. `None` for the
    /// owner, shares and grants.
    pub project_id: Option<String>,
    /// Explicitly granted terminal/shell access for an org-level device member.
    /// Defaults to `false` (including on `owner_access()`, where `kind == "owner"`
    /// already authorizes every route, so cloned/mutated non-owner rows fail closed).
    /// Ordinary shares, grants and project attachments always keep this `false`.
    pub allow_terminal: bool,
    /// The grantee keeps their own profile on this device (sign-ins, git
    /// identity, keys; docs/account-key-trust.md#grant-values). Only a device
    /// or workspace grant with `own_profile_shape` carries it; after a merge,
    /// any matching row that carries it. Never the owner (whose profile is
    /// implicit), a share or a project row.
    pub own_profile: bool,
}

/// The values a share or grant stores. The relay refuses anything else when a
/// row is created or edited, and a device refuses it in a signed grant; a
/// missing field takes its documented default at the caller, never a typo.
pub fn thread_access_value(value: &str) -> Option<&'static str> {
    match value {
        "read" => Some("read"),
        "control" => Some("control"),
        _ => None,
    }
}

pub fn workspace_access_value(value: &str) -> Option<&'static str> {
    match value {
        "none" => Some("none"),
        "read" => Some("read"),
        "write" => Some("write"),
        _ => None,
    }
}

pub fn grant_scope_value(value: &str) -> Option<&'static str> {
    match value {
        "thread" => Some("thread"),
        "workspace" => Some("workspace"),
        "device" => Some("device"),
        _ => None,
    }
}

pub fn workspace_scope_value(value: &str) -> Option<&'static str> {
    match value {
        "all" => Some("all"),
        "selected" => Some("selected"),
        _ => None,
    }
}

/// Device collections, search and thread creation have no selected-workspace
/// projection, so a device grant must cover all workspaces. Both the relay and
/// the device refuse the other combination rather than widen it to every
/// workspace, also for rows stored before this check.
pub fn supported_grant_shape(scope: &str, workspace_scope: &str) -> bool {
    scope != "device" || workspace_scope == "all"
}

/// A grant may give its recipient their own profile only when it already lets
/// them start and drive conversations: a `workspace` or `device` scope with
/// `threadAccess: control` and `canCreateThreads`. Thread shares never can.
/// Both the relay and the device refuse `ownProfile` on any other grant, and
/// ignore it on a row stored without this check.
pub fn own_profile_shape(scope: &str, thread_access: &str, can_create_threads: bool) -> bool {
    matches!(scope, "workspace" | "device") && thread_access == "control" && can_create_threads
}

/// The caller-scoped profile routes (`/api/profile` and below). A route class
/// of its own: the generic ACL refuses them for every share or grant, and the
/// relay forwards them only for the owner and an `own_profile` grantee.
pub fn profile_route(path: &str) -> bool {
    let pathname = path.split('?').next().unwrap_or(path);
    pathname == "/api/profile" || pathname.starts_with("/api/profile/")
}

pub fn owner_access() -> EffectiveAccess {
    EffectiveAccess {
        kind: "owner",
        grant_id: None,
        share_id: None,
        scope: "owner".to_string(),
        thread_id: None,
        thread_access: "control".to_string(),
        workspace_access: "write".to_string(),
        workspace_id: None,
        workspace_scope: None,
        workspace_ids: Vec::new(),
        can_create_threads: true,
        project_id: None,
        allow_terminal: false,
        own_profile: false,
    }
}

pub fn resource_id_from_path(path: &str, resource: &str) -> Option<String> {
    let path = path.split('?').next().unwrap_or(path);
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    while let Some(segment) = segments.next() {
        if segment == resource {
            let id = segments.next()?;
            if matches!(id, "start" | "import")
                || (resource == "threads" && id == "import-candidates")
            {
                return None;
            }
            // The device's router percent-decodes path parameters, so the ACL
            // must name the same resource the handler will act on.
            return Some(percent_decode_segment(id));
        }
    }
    None
}

/// `%XX` sequences decoded, as a path parameter extractor does; anything else
/// is kept. Invalid UTF-8 is replaced, so it never names a real ID.
fn percent_decode_segment(segment: &str) -> String {
    if !segment.contains('%') {
        return segment.to_string();
    }
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn relay_target_allowed(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    path == "/healthz" || path.starts_with("/api/") || path == "/api"
}

/// Relay bootstrap exceptions only: browser registration, revocation pushes and
/// org-state pushes, whose certificates and signatures the device verifies
/// itself. Callers must first establish a live share, grant or project
/// membership on the target device.
pub fn grantee_registration_allowed(method: &str, path: &str, encrypted: bool) -> bool {
    let path = path.split('?').next();
    encrypted
        && matches!(
            (method, path),
            ("POST", Some("/api/transport/browser"))
                | ("PUT", Some("/api/transport/revocations"))
                | ("PUT", Some("/api/transport/org-state"))
        )
}

/// Routes whose request body is a secret (a pasted host token, an imported
/// SSH private key), the owner's and a personal profile's. A browser sends
/// them only inside the encrypted device envelope; the Relay refuses a plain
/// request to them before reading its body, and the device refuses a plain
/// relayed one again (docs/source-control.md, docs/device-profiles.md).
pub fn sealed_body_route(path: &str) -> bool {
    matches!(
        path.split('?').next(),
        Some(
            "/api/source-control/github-token"
                | "/api/source-control/ssh-key/import"
                | "/api/profile/github-token"
                | "/api/profile/ssh-key/import"
        )
    )
}

/// Read-only previews of host files a conversation links to outside its workspace
/// (`/api/threads/{id}/linked-files/*`). A whole-device grant with workspace
/// write access needs no workspace boundary, so it reads them like the owner.
pub fn linked_files_allowed(access: &EffectiveAccess) -> bool {
    access.kind == "owner" || (access.scope == "device" && access.workspace_access == "write")
}

/// Terminal and shell routes: a thread's shell sessions (`/api/threads/{id}/shell`,
/// the relay's `/transport/shell-scope` probe), `/api/shells/*`, and any
/// `terminal` plugin. They belong to the device owner only, whatever a share or
/// grant allows; the WebSocket `shell.*` messages follow the same rule
/// (`client_message_allowed`).
pub fn terminal_route(path: &str) -> bool {
    let pathname = path.split('?').next().unwrap_or(path);
    let segments: Vec<&str> = pathname
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    match segments.as_slice() {
        ["api", "shells", ..] => true,
        ["api", "threads", _, "shell", ..] => true,
        ["api", "threads", _, "transport", "shell-scope", ..] => true,
        ["api", "workspaces", _, "terminal" | "terminals" | "shell", ..] => true,
        // One-off shell commands (`/bin/sh -c`) and their output.
        ["api", "threads", _, "commands", ..] => true,
        // A plugin's web panel serves its own local application, such as an
        // editor with an integrated terminal (docs/vscode.md).
        ["api", "threads", _, "plugins", _, "panels", ..] => true,
        ["api", "threads", _, "plugins", plugin, ..] | ["api", "plugins", plugin, ..] => {
            plugin_is_terminal(plugin)
        }
        _ => false,
    }
}

fn plugin_is_terminal(plugin: &str) -> bool {
    let plugin = plugin.to_ascii_lowercase();
    plugin
        .rsplit(['.', '/', ':'])
        .next()
        .is_some_and(|name| matches!(name, "terminal" | "shell" | "pty"))
}

/// The thread collection inside one workspace: `GET` lists its conversations,
/// `POST` starts one there. A workspace share needs no file access for them.
fn workspace_threads_allowed(access: &EffectiveAccess, method: &str) -> bool {
    match method {
        "GET" => matches!(access.thread_access.as_str(), "read" | "control"),
        "POST" => access.thread_access == "control" && access.can_create_threads,
        _ => false,
    }
}

/// Terminal/shell routes allowed for a non-owner ONLY when `access.allow_terminal`
/// is explicitly true (an active `OrgDeviceRecord` + `OrgDevicePolicyRecord` both
/// grant `allowTerminal: true`) AND `access.thread_access == "control"`.
/// Harness sign-in shells, web panels, and terminal plugins remain owner-only.
fn shared_terminal_path_allowed(access: &EffectiveAccess, method: &str, pathname: &str) -> bool {
    let segments: Vec<&str> = pathname
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    match segments.as_slice() {
        ["api", "shells", "sign-in", ..] => false,
        ["api", "threads", _, "plugins", ..] | ["api", "plugins", ..] => false,
        ["api", "shells"] => method == "GET" && access.scope == "device",
        ["api", "shells", _] => {
            matches!(method, "GET" | "PATCH")
                && (access.scope == "device"
                    || (access.scope == "workspace" && access.thread_id.is_some()))
        }
        ["api", "shells", _, "terminate"] => {
            method == "POST"
                && (access.scope == "device"
                    || (access.scope == "workspace" && access.thread_id.is_some()))
        }
        ["api", "threads", thread_id, "shell", ..]
        | ["api", "threads", thread_id, "commands", ..] => {
            (access.scope == "device" || access.thread_id.as_deref() == Some(*thread_id))
                && matches!(method, "GET" | "POST" | "PATCH" | "DELETE")
        }
        ["api", "threads", thread_id, "transport", "shell-scope"] => {
            method == "GET"
                && (access.scope == "device" || access.thread_id.as_deref() == Some(*thread_id))
        }
        ["api", "workspaces", workspace_id, "terminal" | "terminals" | "shell", ..] => {
            (access.scope == "device" || access.workspace_id.as_deref() == Some(*workspace_id))
                && matches!(method, "GET" | "POST" | "PATCH" | "DELETE")
        }
        _ => false,
    }
}

pub fn access_allows(access: &EffectiveAccess, method: &str, path: &str) -> bool {
    if access.kind == "mcp" {
        return path.split('?').next() == Some("/mcp")
            && matches!(method, "GET" | "POST" | "DELETE");
    }
    if access.kind == "owner" {
        return true;
    }
    let pathname = path.split('?').next().unwrap_or(path);
    // Host APIs spend the owner's sign-in, including private repository reads.
    if pathname.starts_with("/api/source-control/")
        || pathname.contains("/source-control/")
        || pathname.ends_with("/pull-requests")
    {
        return false;
    }
    // Ordinary shares, grants and project attachments never reach a terminal;
    // org-level device members reach terminal routes only when both the owner's
    // ceiling and the admin policy explicitly grant `allowTerminal: true` with control.
    if terminal_route(pathname) {
        if !access.allow_terminal || access.thread_access != "control" {
            return false;
        }
        return shared_terminal_path_allowed(access, method, pathname);
    }
    // Portable history and harness credentials stay owner-only, including previews.
    // A new thread in its own worktree creates a branch and a checkout on the
    // device: the owner's, never a share's.
    if pathname == "/api/threads/start-worktree" {
        return false;
    }
    if pathname.ends_with("/harness")
        || pathname.ends_with("/harness/switch")
        || pathname.ends_with("/harness/preview")
        || pathname.ends_with("/harness/fork")
        || pathname == "/api/harness-handoff/settings"
        || pathname.starts_with("/api/management/")
    {
        return false;
    }
    if shared_runtime_metadata_allowed(method, pathname) {
        return true;
    }
    let thread_id = resource_id_from_path(path, "threads");
    let workspace_id = resource_id_from_path(path, "workspaces");

    if pathname == "/api/threads/start" {
        return access.scope == "device"
            && access.can_create_threads
            && access.thread_access == "control"
            && method == "POST";
    }
    // Workspace search may initiate encryption before any thread request. A
    // device conversation reader already has /api/transport/key permission;
    // this alias publishes the same signed descriptor, never workspace files.
    if method == "GET"
        && access.scope == "device"
        && matches!(access.thread_access.as_str(), "read" | "control")
        && workspace_id
            .as_ref()
            .is_some_and(|id| pathname == format!("/api/workspaces/{id}/transport/key"))
    {
        return true;
    }
    // A workspace filesystem grant (including one attached to a thread share)
    // does not grant access to conversations in that workspace. Global search
    // follows the existing device-wide thread collection permission only.
    if pathname == "/api/search"
        || workspace_id
            .as_ref()
            .is_some_and(|id| pathname == format!("/api/workspaces/{id}/search"))
    {
        return method == "GET"
            && access.scope == "device"
            && matches!(access.thread_access.as_str(), "read" | "control");
    }
    if let Some(thread_id) = thread_id {
        if access.scope != "device" && access.thread_id.as_deref() != Some(thread_id.as_str()) {
            return false;
        }
        if pathname == format!("/api/threads/{thread_id}/working-context")
            || pathname
                .strip_prefix(&format!("/api/threads/{thread_id}/git/"))
                .is_some_and(|action| {
                    matches!(action, "status" | "diff" | "commits" | "branches" | "graph")
                })
        {
            return method == "GET" && linked_files_allowed(access);
        }
        if pathname.starts_with(&format!("/api/threads/{thread_id}/git/"))
            || pathname == format!("/api/threads/{thread_id}/rewind")
        {
            return false;
        }
        if pathname
            .strip_prefix(&format!("/api/threads/{thread_id}/linked-files/"))
            .is_some_and(|action| matches!(action, "stat" | "preview" | "raw"))
        {
            return method == "GET" && linked_files_allowed(access);
        }
        // File names below the thread's directory, for the composer's `@` list:
        // only for a caller who may list the workspace's files. The device
        // checks the directory as well (`file_search::search_files`).
        if pathname == format!("/api/threads/{thread_id}/files/search") {
            return method == "GET" && access.workspace_access != "none";
        }
        return shared_thread_path_allowed(
            method,
            pathname,
            &thread_id,
            access.thread_access == "control",
        );
    }
    if let Some(workspace_id) = workspace_id {
        let workspace_matches = access.scope == "device"
            || access.workspace_id.as_deref() == Some(workspace_id.as_str())
            || (access.workspace_scope.as_deref() == Some("selected")
                && access.workspace_ids.iter().any(|id| id == &workspace_id));
        if !workspace_matches {
            return false;
        }
        let suffix = pathname
            .strip_prefix(&format!("/api/workspaces/{workspace_id}"))
            .unwrap_or("/invalid");
        // Conversations of a shared workspace: listing them and starting new ones
        // there. A thread share's workspace never lists its other conversations.
        if suffix == "/threads" {
            return matches!(access.scope.as_str(), "workspace" | "device")
                && workspace_threads_allowed(access, method);
        }
        // The workspace record and the device's signed transport key, which the
        // browser fetches before its first workspace request.
        if access.scope == "workspace" && method == "GET" && matches!(suffix, "" | "/transport/key")
        {
            return true;
        }
        if access.workspace_access == "none" {
            return false;
        }
        return shared_workspace_path_allowed(
            method,
            pathname,
            &workspace_id,
            access.workspace_access == "write",
        );
    }
    // Harness processes and their release policy list every thread's title.
    if access.scope == "device" && method == "PUT" && pathname == "/api/harness-resources/settings"
    {
        return access.thread_access == "control";
    }
    access.scope == "device"
        && method == "GET"
        // Collection pages cannot use a thread/workspace-scoped handshake before
        // they have loaded the collection. This publishes only the device's signed
        // recipient key; each subsequent request still goes through this ACL.
        && matches!(
            pathname,
            "/api/threads"
                | "/api/workspaces"
                | "/api/transport/key"
                | "/api/device/metrics"
                | "/api/device/processes"
                | "/api/harness-resources/settings"
        )
}

pub fn shared_runtime_metadata_allowed(method: &str, pathname: &str) -> bool {
    if method != "GET" {
        return false;
    }
    if matches!(pathname, "/api/agent-runtimes" | "/api/plugins") {
        return true;
    }
    let segments: Vec<&str> = pathname
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    segments.len() == 4
        && segments[0] == "api"
        && segments[1] == "agent-runtimes"
        && matches!(segments[3], "status" | "models" | "agents" | "harness")
}

pub fn shared_thread_path_allowed(
    method: &str,
    pathname: &str,
    thread_id: &str,
    control: bool,
) -> bool {
    let base = format!("/api/threads/{thread_id}");
    let Some(suffix) = pathname.strip_prefix(&base) else {
        return false;
    };
    if !suffix.is_empty() && !suffix.starts_with('/') {
        return false;
    }
    let automation: Vec<&str> = suffix.split('/').filter(|s| !s.is_empty()).collect();
    if automation.first() == Some(&"automations") {
        return match (method, automation.as_slice()) {
            ("GET", ["automations"])
            | ("GET", ["automations", _])
            | ("GET", ["automations", _, "runs"]) => true,
            ("POST", ["automations"])
            | ("POST", ["automations", "preview"])
            | ("POST", ["automations", _, "pause" | "resume" | "cancel" | "run"]) => control,
            _ => false,
        };
    }
    if automation.first() == Some(&"plugins") {
        return match (method, automation.as_slice()) {
            ("GET", ["plugins"]) => true,
            ("GET" | "PUT", ["plugins", _, "settings"]) => control,
            _ => false,
        };
    }
    if automation.first() == Some(&"uploads") {
        // A large prompt attachment, sent before the prompt that refers to it.
        return match (method, automation.as_slice()) {
            ("POST", ["uploads"])
            | ("GET" | "PUT" | "DELETE", ["uploads", _])
            | ("POST", ["uploads", _, "complete"]) => control,
            _ => false,
        };
    }
    if automation.first() == Some(&"commands") {
        // Shell commands and their output are terminal use (`terminal_route`).
        return false;
    }
    if method == "GET" && suffix.starts_with("/transport/stream/") {
        return true;
    }
    if method == "GET" {
        if matches!(
            suffix,
            "" | "/transport/key"
                | "/export-turns"
                | "/exports/pdf"
                | "/assets/image"
                | "/goal"
                | "/skills"
                // "/mcp-servers" is owner only: it lists the owner's MCP
                // servers and account connectors by name.
                | "/hooks"
                | "/models"
                | "/group"
                | "/watches"
                | "/search"
                | "/summary"
                | "/context"
                | "/context/steps"
        ) {
            return true;
        }
        let parts: Vec<&str> = suffix.split('/').filter(|part| !part.is_empty()).collect();
        if parts.first() == Some(&"subagents") && matches!(parts.len(), 1 | 2) {
            return true;
        }
        if parts.len() == 3 && matches!(parts[0], "items" | "turns") && parts[2] == "detail" {
            return true;
        }
        return control && matches!(suffix, "/fork-turns" | "/capabilities");
    }
    if method == "POST" && suffix == "/transport/session" {
        return true;
    }
    if !control {
        return false;
    }
    match method {
        "PATCH" => matches!(suffix, "/goal" | "/settings"),
        "DELETE" => suffix == "/goal",
        "PUT" => matches!(suffix, "/hooks" | "/usage-limit"),
        "POST" => {
            if matches!(
                suffix,
                "/goal"
                    | "/resume"
                    | "/prompt"
                    | "/interrupt"
                    | "/release"
                    | "/compact"
                    | "/fork"
                    | "/hooks"
                    | "/hooks/trust"
                    | "/hooks/untrust"
            ) {
                return true;
            }
            let parts: Vec<&str> = suffix.split('/').filter(|part| !part.is_empty()).collect();
            parts.len() == 3
                && ((parts[0] == "requests" && parts[2] == "respond")
                    || (parts[0] == "pending-steers" && matches!(parts[2], "steer" | "resume")))
        }
        _ => false,
    }
}

pub fn shared_workspace_path_allowed(
    method: &str,
    pathname: &str,
    workspace_id: &str,
    write: bool,
) -> bool {
    let base = format!("/api/workspaces/{workspace_id}");
    let Some(suffix) = pathname.strip_prefix(&base) else {
        return false;
    };
    if !suffix.is_empty() && !suffix.starts_with('/') {
        return false;
    }
    if method == "GET" && suffix.starts_with("/transport/stream/") {
        return true;
    }
    if method == "GET" {
        if matches!(
            suffix,
            "" | "/transport/key"
                | "/files/tree"
                | "/files/preview"
                | "/files/capabilities"
                | "/files/document"
                | "/files/raw"
                | "/files/download"
                | "/artifacts"
        ) {
            return true;
        }
        let parts: Vec<&str> = suffix.split('/').filter(|part| !part.is_empty()).collect();
        return (write && parts.len() == 3 && parts[0] == "files" && parts[1] == "operations")
            || (parts.len() == 2 && parts[0] == "artifacts")
            || (parts.len() == 3 && parts[0] == "artifacts" && parts[2] == "download");
    }
    write
        && matches!(method, "POST" | "PUT" | "PATCH" | "DELETE")
        && matches!(
            suffix,
            "/files" | "/files/upload" | "/files/move" | "/files/save"
        )
}

/// Inputs are live rows in priority order; lineage matching is resolved locally.
pub fn merge_access(
    owner: bool,
    share: Option<EffectiveAccess>,
    matching: &[EffectiveAccess],
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
) -> Option<EffectiveAccess> {
    if owner {
        return Some(owner_access());
    }
    if let Some(share) = share {
        if workspace_id.is_none_or(|id| {
            share.workspace_id.as_deref() == Some(id) && share.workspace_access != "none"
        }) {
            // A workspace route that a workspace or device grant also covers
            // takes the grants' scope, so a thread share in the same workspace
            // does not hide its conversations; the share adds only its file access.
            if thread_id.is_none() && workspace_id.is_some() && !matching.is_empty() {
                let mut merged = merge_access(false, None, matching, thread_id, workspace_id)?;
                if rank_workspace_access(&share.workspace_access)
                    > rank_workspace_access(&merged.workspace_access)
                {
                    merged.workspace_access = share.workspace_access;
                }
                return Some(merged);
            }
            return Some(share);
        }
    }
    let representative = matching.first()?.clone();
    let merged_scope = if matching.iter().any(|grant| grant.scope == "device") {
        "device"
    } else if matching.iter().any(|grant| grant.scope == "workspace") {
        "workspace"
    } else {
        "thread"
    };
    let thread_access = if matching
        .iter()
        .any(|grant| grant.thread_access == "control")
    {
        "control"
    } else {
        "read"
    };
    let workspace_access = matching
        .iter()
        .map(|grant| grant.workspace_access.as_str())
        .max_by_key(|access| rank_workspace_access(access))
        .unwrap_or("none");
    let mut merged = representative;
    merged.scope = merged_scope.to_string();
    // A workspace grant reaches a thread through the thread's workspace; the
    // merged access names that thread like a thread share does.
    merged.thread_id = match merged_scope {
        "thread" => thread_id.map(str::to_string).or(merged.thread_id),
        "workspace" => thread_id.map(str::to_string),
        _ => None,
    };
    merged.thread_access = thread_access.to_string();
    merged.workspace_access = workspace_access.to_string();
    merged.workspace_id = if merged_scope == "workspace" {
        workspace_id.map(str::to_string).or(merged.workspace_id)
    } else {
        None
    };
    merged.can_create_threads = matching.iter().any(|grant| grant.can_create_threads);
    merged.project_id = matching.iter().find_map(|grant| grant.project_id.clone());
    // Terminal access never widens through a merge: only a row whose own scope
    // is the merged scope can carry it, so a workspace-scoped terminal grant next
    // to a device-wide read share does not open every shell on the device.
    merged.allow_terminal = matching.iter().any(|grant| {
        grant.allow_terminal && grant.thread_access == "control" && grant.scope == merged_scope
    });
    merged.own_profile = matching.iter().any(|grant| grant.own_profile);
    Some(merged)
}

fn rank_workspace_access(access: &str) -> u8 {
    match access {
        "write" => 2,
        "read" => 1,
        _ => 0,
    }
}

pub fn grant_matches(
    grant: &EffectiveAccess,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
    lineage: &[String],
) -> bool {
    grant_matches_in(grant, thread_id, workspace_id, lineage, &[])
}

/// `thread_workspaces` lists the workspace of the requested thread, then those
/// of its ancestors (nearest first), from the caller's own storage. A workspace
/// grant covers every conversation there, including agent threads its
/// conversations started elsewhere (up to three levels, like a thread share),
/// and the workspace's own routes whatever its file access; `access_allows`
/// decides which of those routes need file access.
pub fn grant_matches_in(
    grant: &EffectiveAccess,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
    lineage: &[String],
    thread_workspaces: &[String],
) -> bool {
    match grant.scope.as_str() {
        "device" => {
            supported_grant_shape("device", grant.workspace_scope.as_deref().unwrap_or("all"))
                && (workspace_id.is_none() || grant.workspace_access != "none")
        }
        "thread" => thread_id.is_some_and(|id| {
            grant.thread_id.as_deref().is_some_and(|parent| {
                parent == id || lineage.iter().take(3).any(|ancestor| ancestor == parent)
            })
        }),
        "workspace" => grant.workspace_id.as_deref().is_some_and(|granted| {
            if thread_id.is_some() {
                thread_workspaces.iter().take(4).any(|id| id == granted)
            } else {
                workspace_id == Some(granted)
            }
        }),
        _ => false,
    }
}

/// Resolve live rows, newest shares first and newest grants first within each scope.
/// The caller supplies ancestors from its own storage, nearest ancestor first.
pub fn effective_access_from_rows(
    owner: bool,
    shares: &[EffectiveAccess],
    grants: &[EffectiveAccess],
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
    lineage: &[String],
) -> Option<EffectiveAccess> {
    effective_access_from_rows_in(owner, shares, grants, thread_id, workspace_id, lineage, &[])
}

/// `effective_access_from_rows` with the requested thread's workspaces
/// (`grant_matches_in`), so workspace grants reach that workspace's threads.
pub fn effective_access_from_rows_in(
    owner: bool,
    shares: &[EffectiveAccess],
    grants: &[EffectiveAccess],
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
    lineage: &[String],
    thread_workspaces: &[String],
) -> Option<EffectiveAccess> {
    if owner {
        return Some(owner_access());
    }
    let share = shares
        .iter()
        .find(|share| {
            if let Some(thread) = thread_id {
                share.thread_id.as_deref().is_some_and(|parent| {
                    parent == thread || lineage.iter().take(3).any(|id| id == parent)
                })
            } else {
                workspace_id.is_some_and(|id| {
                    share.workspace_id.as_deref() == Some(id) && share.workspace_access != "none"
                })
            }
        })
        .map(|share| {
            let mut share = share.clone();
            if let Some(thread) = thread_id {
                share.thread_id = Some(thread.into());
            }
            share
        });
    let mut matching: Vec<_> = grants
        .iter()
        .filter(|g| grant_matches_in(g, thread_id, workspace_id, lineage, thread_workspaces))
        .cloned()
        .collect();
    matching.sort_by_key(|g| {
        std::cmp::Reverse(match g.scope.as_str() {
            "device" => 3,
            "workspace" => 2,
            _ => 1,
        })
    });
    merge_access(false, share, &matching, thread_id, workspace_id)
}

/// WebSocket messages a browser may send. Terminal messages (`shell.*`) belong
/// to the owner, or an org-level device member with `allow_terminal` and
/// `control`. A recipient with `own_profile` may send them too, for the
/// sign-in terminal of their own profile only: the Relay lets them through and
/// the device checks each one against the terminal it names
/// (docs/device-profiles.md#sign-in-terminal).
pub fn client_message_allowed(access: &EffectiveAccess, kind: &str) -> bool {
    matches!(
        kind,
        "supervisor.ping"
            | "thread.view"
            | "shell.attach"
            | "shell.detach"
            | "shell.input"
            | "shell.resize"
            | "shell.clear"
    ) && (matches!(kind, "supervisor.ping" | "thread.view")
        || access.kind == "owner"
        || (access.allow_terminal && access.thread_access == "control")
        || access.own_profile)
}

pub fn outbound_event_in_scope(
    configured_thread: Option<&str>,
    attached_shell: Option<&str>,
    event: &Value,
) -> bool {
    let control = matches!(
        event["type"].as_str(),
        Some("supervisor.connected" | "supervisor.pong")
    );
    let attached = attached_shell.is_some_and(|id| event["shellId"].as_str() == Some(id));
    configured_thread.is_none_or(|id| control || attached || event["threadId"].as_str() == Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn shared(scope: &str, thread_access: &str, workspace_access: &str) -> EffectiveAccess {
        EffectiveAccess {
            kind: "shared",
            scope: scope.into(),
            thread_access: thread_access.into(),
            workspace_access: workspace_access.into(),
            thread_id: Some("root".into()),
            workspace_id: Some("workspace".into()),
            workspace_scope: Some(if scope == "device" { "all" } else { "selected" }.into()),
            workspace_ids: vec![],
            grant_id: Some("grant".into()),
            share_id: None,
            can_create_threads: false,
            project_id: None,
            allow_terminal: false,
            own_profile: false,
        }
    }
    fn workspace_grant(thread_access: &str, workspace_access: &str) -> EffectiveAccess {
        EffectiveAccess {
            thread_id: None,
            workspace_id: Some("ws".into()),
            ..shared("workspace", thread_access, workspace_access)
        }
    }

    #[test]
    fn web_panels_are_owner_only_whatever_a_share_allows() {
        let route = "/api/threads/root/plugins/pockymoe.vscode/panels/editor/open";
        assert!(access_allows(&owner_access(), "POST", route));
        for access in [
            shared("thread", "read", "none"),
            shared("thread", "control", "write"),
            shared("device", "control", "write"),
            workspace_grant("control", "write"),
        ] {
            assert!(
                !access_allows(&access, "POST", route),
                "{} {}",
                access.scope,
                access.thread_access
            );
        }
        // Installing or removing the editor is the owner's too.
        assert!(!access_allows(
            &shared("device", "control", "write"),
            "POST",
            "/api/plugins/pockymoe.vscode/actions/install"
        ));
        // Reading which plugins the thread has, for rendering, stays shared.
        assert!(access_allows(
            &shared("thread", "read", "none"),
            "GET",
            "/api/threads/root/plugins"
        ));
    }

    #[test]
    fn dsh_harness_and_console_are_owner_only() {
        let routes = [
            "/api/threads/root/harness",
            "/api/management/harnesses/deepseek/console",
            "/api/management/harnesses/antigravity/settings",
        ];
        let guest = EffectiveAccess {
            kind: "share".into(),
            ..shared("thread", "read", "none")
        };
        let mut device_member = shared("device", "control", "write");
        device_member.can_create_threads = true;
        let mut workspace_member = workspace_grant("control", "write");
        workspace_member.can_create_threads = true;
        for route in routes {
            assert!(access_allows(&owner_access(), "POST", route));
            assert!(access_allows(&owner_access(), "PATCH", route));
            for access in [
                shared("thread", "read", "none"),
                shared("thread", "control", "write"),
                device_member.clone(),
                workspace_member.clone(),
                shared("peer", "control", "write"),
                guest.clone(),
            ] {
                for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
                    assert!(
                        !access_allows(&access, method, route),
                        "expected {route} {method} refused for kind={} scope={} thread={}",
                        access.kind,
                        access.scope,
                        access.thread_access
                    );
                }
            }
        }
    }

    #[test]
    fn worktree_thread_creation_is_owner_only() {
        let mut device = shared("device", "control", "write");
        device.can_create_threads = true;
        assert!(access_allows(&device, "POST", "/api/threads/start"));
        let mut workspace = workspace_grant("control", "write");
        workspace.can_create_threads = true;
        for access in [
            device,
            workspace,
            shared("thread", "control", "write"),
            shared("peer", "control", "write"),
        ] {
            for method in ["GET", "POST", "PUT", "DELETE"] {
                assert!(
                    !access_allows(&access, method, "/api/threads/start-worktree"),
                    "{} {method}",
                    access.scope
                );
            }
        }
    }

    #[test]
    fn harness_handoff_is_owner_only() {
        for method in ["GET", "PUT"] {
            assert!(access_allows(
                &owner_access(),
                method,
                "/api/harness-handoff/settings"
            ));
            for scope in ["thread", "workspace", "device"] {
                assert!(!access_allows(
                    &shared(scope, "control", "write"),
                    method,
                    "/api/harness-handoff/settings"
                ));
            }
        }
        for suffix in ["switch", "preview", "fork"] {
            let path = format!("/api/threads/root/harness/{suffix}");
            assert!(access_allows(&owner_access(), "POST", &path));
            for scope in ["thread", "workspace", "device"] {
                assert!(!access_allows(
                    &shared(scope, "control", "write"),
                    "POST",
                    &path
                ));
            }
        }
    }

    #[test]
    fn workspace_grants_reach_the_conversations_in_their_workspace() {
        let grant = workspace_grant("read", "none");
        let here = ["ws".to_string()];
        // Its own workspace, or an ancestor's within three levels.
        assert!(grant_matches_in(&grant, Some("t"), None, &[], &here));
        assert!(grant_matches_in(
            &grant,
            Some("child"),
            None,
            &[],
            &["elsewhere".into(), "ws".into()]
        ));
        assert!(!grant_matches_in(
            &grant,
            Some("deep"),
            None,
            &[],
            &["a".into(), "b".into(), "c".into(), "d".into(), "ws".into()]
        ));
        assert!(!grant_matches_in(
            &grant,
            Some("t"),
            None,
            &[],
            &["other".into()]
        ));
        // Without the device's report a thread is never in a shared workspace.
        assert!(!grant_matches(&grant, Some("t"), None, &[]));
        // Its workspace routes match whatever the file access; other workspaces never.
        assert!(grant_matches_in(&grant, None, Some("ws"), &[], &[]));
        assert!(!grant_matches_in(&grant, None, Some("other"), &[], &[]));
        assert!(!grant_matches_in(&grant, None, None, &[], &[]));

        let access = effective_access_from_rows_in(
            false,
            &[],
            std::slice::from_ref(&grant),
            Some("t"),
            None,
            &[],
            &here,
        )
        .unwrap();
        assert_eq!(access.scope, "workspace");
        assert_eq!(access.thread_id.as_deref(), Some("t"));
        assert_eq!(access.workspace_id.as_deref(), Some("ws"));
        assert!(access_allows(&access, "GET", "/api/threads/t"));
        assert!(access_allows(&access, "GET", "/api/threads/t/summary"));
        assert!(access_allows(
            &access,
            "GET",
            "/api/threads/t/export-turns?view=outline"
        ));
        assert!(!access_allows(&access, "POST", "/api/threads/t/prompt"));
        assert!(!access_allows(&access, "GET", "/api/threads/other"));
        let control = effective_access_from_rows_in(
            false,
            &[],
            &[workspace_grant("control", "none")],
            Some("t"),
            None,
            &[],
            &here,
        )
        .unwrap();
        assert!(access_allows(&control, "POST", "/api/threads/t/prompt"));
        assert!(access_allows(
            &control,
            "POST",
            "/api/threads/t/pending-steers/p/steer"
        ));
        assert!(
            effective_access_from_rows_in(false, &[], &[grant], Some("t"), None, &[], &[])
                .is_none()
        );
    }

    #[test]
    fn workspace_shares_list_and_start_threads_only_in_their_workspace() {
        let list = "/api/workspaces/ws/threads";
        let read = workspace_grant("read", "none");
        assert!(access_allows(&read, "GET", list));
        assert!(access_allows(
            &read,
            "GET",
            "/api/workspaces/ws/threads?includeAgentThreads=true"
        ));
        assert!(access_allows(&read, "GET", "/api/workspaces/ws"));
        assert!(access_allows(
            &read,
            "GET",
            "/api/workspaces/ws/transport/key?challenge=x"
        ));
        assert!(!access_allows(&read, "POST", list));
        assert!(!access_allows(
            &read,
            "GET",
            "/api/workspaces/other/threads"
        ));
        assert!(!access_allows(&read, "GET", "/api/workspaces/other"));
        let mut control = workspace_grant("control", "none");
        assert!(!access_allows(&control, "POST", list));
        control.can_create_threads = true;
        assert!(access_allows(&control, "POST", list));
        assert!(!access_allows(
            &control,
            "POST",
            "/api/workspaces/other/threads"
        ));
        for method in ["PUT", "PATCH", "DELETE"] {
            assert!(!access_allows(&control, method, list));
        }
        // Creating threads anywhere else, and the device's thread collection, stay closed.
        for (method, path) in [
            ("POST", "/api/threads/start"),
            ("GET", "/api/threads"),
            ("GET", "/api/threads?workspaceId=ws"),
            ("GET", "/api/workspaces"),
            ("GET", "/api/search"),
            ("GET", "/api/workspaces/ws/search"),
            ("GET", "/api/device/metrics"),
            ("PATCH", "/api/workspaces/ws"),
            ("DELETE", "/api/workspaces/ws"),
        ] {
            assert!(!access_allows(&control, method, path), "{method} {path}");
        }
        // A thread share's workspace gives files at most, never its other conversations.
        let mut thread = shared("thread", "control", "write");
        thread.workspace_id = Some("ws".into());
        thread.can_create_threads = true;
        assert!(!access_allows(&thread, "GET", list));
        assert!(!access_allows(&thread, "POST", list));
        // The whole device lists any workspace's threads.
        assert!(access_allows(
            &shared("device", "read", "read"),
            "GET",
            list
        ));
    }

    #[test]
    fn file_names_of_a_thread_follow_the_workspace_file_access() {
        let path = "/api/threads/root/files/search?q=cart&limit=20";
        for thread_access in ["read", "control"] {
            let mut access = shared("thread", thread_access, "none");
            access.thread_id = Some("root".into());
            assert!(!access_allows(&access, "GET", path));
            for workspace_access in ["read", "write"] {
                access.workspace_access = workspace_access.into();
                assert!(access_allows(&access, "GET", path));
                assert!(!access_allows(&access, "POST", path));
                assert!(!access_allows(
                    &access,
                    "GET",
                    "/api/threads/other/files/search?q="
                ));
                assert!(!access_allows(&access, "GET", "/api/threads/root/files"));
            }
        }
        assert!(access_allows(&owner_access(), "GET", path));
    }

    #[test]
    fn shares_never_list_the_owners_mcp_servers() {
        for access in [
            shared("thread", "read", "none"),
            shared("thread", "control", "none"),
        ] {
            assert!(!access_allows(
                &access,
                "GET",
                "/api/threads/root/mcp-servers"
            ));
            assert!(access_allows(&access, "GET", "/api/threads/root/skills"));
        }
    }

    #[test]
    fn workspace_files_follow_the_workspace_share_file_access() {
        for (file_access, read, write) in [
            ("none", false, false),
            ("read", true, false),
            ("write", true, true),
        ] {
            let access = workspace_grant("control", file_access);
            for path in [
                "/api/workspaces/ws/files/tree",
                "/api/workspaces/ws/files/raw?path=a",
                "/api/workspaces/ws/files/download?path=a",
            ] {
                assert_eq!(
                    access_allows(&access, "GET", path),
                    read,
                    "{file_access} {path}"
                );
            }
            for (method, path) in [
                ("POST", "/api/workspaces/ws/files/save"),
                ("PUT", "/api/workspaces/ws/files"),
                ("POST", "/api/workspaces/ws/files/upload"),
                ("PATCH", "/api/workspaces/ws/files/move"),
            ] {
                assert_eq!(
                    access_allows(&access, method, path),
                    write,
                    "{file_access} {path}"
                );
            }
            assert!(!access_allows(
                &access,
                "GET",
                "/api/workspaces/other/files/tree"
            ));
            // Files outside the workspace, even ones a conversation links to.
            assert!(!access_allows(
                &EffectiveAccess {
                    thread_id: Some("t".into()),
                    ..access.clone()
                },
                "GET",
                "/api/threads/t/linked-files/raw?path=%2Fetc%2Fpasswd"
            ));
        }
    }

    #[test]
    fn a_thread_share_does_not_hide_a_workspace_share_of_the_same_workspace() {
        let mut share = shared("thread", "control", "write");
        share.share_id = Some("share".into());
        share.grant_id = None;
        share.workspace_id = Some("ws".into());
        let grant = workspace_grant("read", "read");
        let access = effective_access_from_rows_in(
            false,
            &[share.clone()],
            std::slice::from_ref(&grant),
            None,
            Some("ws"),
            &[],
            &[],
        )
        .unwrap();
        assert_eq!(access.scope, "workspace");
        assert_eq!(access.thread_access, "read");
        assert_eq!(access.workspace_access, "write");
        assert!(access_allows(&access, "GET", "/api/workspaces/ws/threads"));
        assert!(access_allows(
            &access,
            "POST",
            "/api/workspaces/ws/files/save"
        ));
        // The shared thread itself keeps the share's own permissions.
        let thread = effective_access_from_rows_in(
            false,
            &[share],
            &[grant],
            Some("root"),
            None,
            &[],
            &["ws".into()],
        )
        .unwrap();
        assert_eq!(thread.scope, "thread");
        assert_eq!(thread.thread_access, "control");
    }

    #[test]
    fn no_share_or_grant_reaches_a_terminal() {
        let routes = [
            ("GET", "/api/threads/root/shell"),
            ("POST", "/api/threads/root/shell"),
            ("GET", "/api/threads/root/transport/shell-scope"),
            ("PATCH", "/api/shells/s1"),
            ("POST", "/api/shells/s1/terminate"),
            ("POST", "/api/threads/root/commands"),
            ("GET", "/api/threads/root/commands/c1"),
            (
                "GET",
                "/api/threads/root/plugins/remote-codex.terminal/settings",
            ),
            (
                "PUT",
                "/api/threads/root/plugins/remote-codex.terminal/settings",
            ),
            ("GET", "/api/plugins/remote-codex.terminal"),
            ("PATCH", "/api/plugins/remote-codex.terminal"),
        ];
        for (method, path) in routes {
            assert!(terminal_route(path), "{path}");
            assert!(access_allows(&owner_access(), method, path), "{path}");
            for scope in ["thread", "workspace", "device"] {
                for level in ["read", "control"] {
                    let mut access = shared(scope, level, "write");
                    access.can_create_threads = true;
                    assert!(
                        !access_allows(&access, method, path),
                        "{scope} {level} {method} {path}"
                    );
                }
            }
        }
        for path in [
            "/api/threads/root/plugins",
            "/api/threads/root/plugins/pockymoe.content-quality/settings",
            "/api/threads/root/summary",
            "/api/plugins",
        ] {
            assert!(!terminal_route(path), "{path}");
        }
    }

    #[test]
    fn org_device_allow_terminal_unlocks_shells_within_scope_while_keeping_sign_in_and_panels_owner_only(
    ) {
        let mut device = shared("device", "control", "write");
        device.allow_terminal = true;
        for (method, path) in [
            ("GET", "/api/threads/root/shell"),
            ("POST", "/api/threads/root/shell"),
            ("GET", "/api/threads/root/transport/shell-scope"),
            ("PATCH", "/api/shells/s1"),
            ("POST", "/api/shells/s1/terminate"),
            ("POST", "/api/threads/root/commands"),
            ("GET", "/api/workspaces/ws/shell"),
        ] {
            assert!(access_allows(&device, method, path), "{method} {path}");
        }
        for kind in [
            "shell.attach",
            "shell.input",
            "shell.resize",
            "shell.detach",
            "shell.clear",
        ] {
            assert!(client_message_allowed(&device, kind), "{kind}");
        }
        // Sign-in shells, web panels, and terminal plugins stay owner-only even with allow_terminal.
        for (method, path) in [
            ("POST", "/api/shells/sign-in"),
            (
                "POST",
                "/api/threads/root/plugins/pockymoe.vscode/panels/editor/open",
            ),
            (
                "GET",
                "/api/threads/root/plugins/remote-codex.terminal/settings",
            ),
            ("PATCH", "/api/plugins/remote-codex.terminal"),
        ] {
            assert!(!access_allows(&device, method, path), "{method} {path}");
        }
        // Read-only with allow_terminal still refuses terminal routes and WS shell messages.
        let mut read_only = shared("device", "read", "read");
        read_only.allow_terminal = true;
        assert!(!access_allows(
            &read_only,
            "POST",
            "/api/threads/root/shell"
        ));
        assert!(!client_message_allowed(&read_only, "shell.attach"));
        // Workspace-scoped allow_terminal stays inside its workspace / matched thread.
        let mut ws = workspace_grant("control", "write");
        ws.allow_terminal = true;
        ws.thread_id = Some("root".into());
        assert!(access_allows(&ws, "POST", "/api/threads/root/shell"));
        assert!(!access_allows(&ws, "POST", "/api/threads/other/shell"));
        assert!(access_allows(&ws, "GET", "/api/workspaces/ws/shell"));
        assert!(!access_allows(&ws, "GET", "/api/workspaces/other/shell"));
        // Merging a normal grant with an allow_terminal grant preserves allow_terminal.
        let plain = shared("device", "control", "write");
        let merged = merge_access(false, None, &[plain, device], Some("root"), None).unwrap();
        assert!(merged.allow_terminal);
        // A workspace-scoped terminal row next to a device-wide share does not
        // turn into device-wide terminal access.
        let device_read = shared("device", "read", "read");
        let merged = merge_access(false, None, &[device_read, ws], Some("root"), None).unwrap();
        assert_eq!(merged.scope, "device");
        assert!(!merged.allow_terminal);
        assert!(!access_allows(&merged, "GET", "/api/shells"));
    }

    #[test]
    fn literal_thread_routes_do_not_become_thread_ids() {
        for literal in ["start", "import", "import-candidates"] {
            let path = format!("/api/threads/{literal}");
            assert!(resource_id_from_path(&path, "threads").is_none());
            assert!(resource_id_from_path(&format!("{path}?view=all"), "threads").is_none());
            for level in ["read", "control"] {
                assert!(!access_allows(
                    &shared("device", level, "write"),
                    "GET",
                    &path
                ));
            }
            assert!(access_allows(&owner_access(), "GET", &path));
        }
        assert_eq!(
            resource_id_from_path("/api/threads/root/history", "threads").as_deref(),
            Some("root")
        );
    }
    #[test]
    fn linked_host_files_need_the_whole_device_with_workspace_write() {
        let path = "/api/threads/root/linked-files/preview?path=%2Fdata%2Fclip.mp4";
        for action in ["stat", "preview", "raw"] {
            let path = format!("/api/threads/root/linked-files/{action}?path=%2Fdata%2Fclip.mp4");
            assert!(
                access_allows(&shared("device", "read", "write"), "GET", &path),
                "{action}"
            );
            assert!(access_allows(&owner_access(), "GET", &path));
        }
        for access in [
            shared("device", "control", "read"),
            shared("device", "control", "none"),
            shared("thread", "control", "write"),
            shared("workspace", "control", "write"),
        ] {
            assert!(!access_allows(&access, "GET", path), "{access:?}");
        }
        let device = shared("device", "control", "write");
        assert!(!access_allows(&device, "POST", path));
        assert!(!access_allows(
            &device,
            "GET",
            "/api/threads/root/linked-files/delete?path=x"
        ));
    }

    #[test]
    fn worktree_git_reads_keep_external_files_out_of_workspace_shares() {
        for path in [
            "/api/threads/root/working-context",
            "/api/threads/root/git/status?workingCopyId=outside",
            "/api/threads/root/git/diff",
            "/api/threads/root/git/commits",
            "/api/threads/root/git/graph",
        ] {
            assert!(access_allows(&owner_access(), "GET", path));
            assert!(access_allows(
                &shared("device", "read", "write"),
                "GET",
                path
            ));
            for access in [
                shared("thread", "control", "write"),
                shared("workspace", "control", "write"),
                shared("device", "control", "read"),
            ] {
                assert!(!access_allows(&access, "GET", path), "{path}");
            }
            assert!(!access_allows(
                &shared("device", "control", "write"),
                "POST",
                path
            ));
        }
        assert!(!access_allows(
            &shared("device", "read", "write"),
            "GET",
            "/api/threads/root/git/arbitrary"
        ));
    }
    #[test]
    fn git_writes_and_rewind_are_owner_only() {
        for action in [
            "stage",
            "unstage",
            "discard",
            "commit",
            "commitMessage",
            "branchCreate",
            "checkout",
            "fetch",
            "pull",
            "push",
            "stashPush",
            "stashPop",
            "textSettings",
        ] {
            let path = format!("/api/threads/root/git/{action}");
            assert!(access_allows(&owner_access(), "POST", &path));
            for scope in ["device", "thread", "workspace"] {
                assert!(!access_allows(
                    &shared(scope, "control", "write"),
                    "POST",
                    &path
                ));
            }
        }
        for path in [
            "/api/threads/root/rewind",
            "/api/threads/root/git/textSettings",
            "/api/threads/root/git/stashes",
        ] {
            for method in ["GET", "POST"] {
                assert!(access_allows(&owner_access(), method, path));
                for scope in ["device", "thread", "workspace"] {
                    assert!(!access_allows(
                        &shared(scope, "control", "write"),
                        method,
                        path
                    ));
                }
            }
        }
    }
    #[test]
    fn grantee_registration_exception_is_encrypted_post_to_one_exact_endpoint() {
        for path in ["/api/transport/browser", "/api/transport/browser?view=full"] {
            assert!(grantee_registration_allowed("POST", path, true));
            assert!(!grantee_registration_allowed("POST", path, false));
            for method in ["GET", "PUT", "PATCH", "DELETE"] {
                assert!(!grantee_registration_allowed(method, path, true));
            }
        }
        for path in [
            "/api/transport/revocations",
            "/api/transport/revocations?all=1",
            "/api/transport/org-state",
        ] {
            assert!(grantee_registration_allowed("PUT", path, true));
            assert!(!grantee_registration_allowed("PUT", path, false));
            for method in ["GET", "POST", "PATCH", "DELETE"] {
                assert!(!grantee_registration_allowed(method, path, true));
            }
        }
        for path in [
            "/api/transport/browser/",
            "/api/transport/browser/extra",
            "/api/transport/revocations/extra",
            "/api/transport/org-state/extra",
            "/api/transport/project-attachments",
            "/api/transport/session",
            "/api/transport/key",
            "/api/transport/trust",
            "/api/transport/pair",
            "/api/transport/grants",
        ] {
            assert!(!grantee_registration_allowed("POST", path, true), "{path}");
        }
    }

    #[test]
    fn merge_preserves_owner_then_share_then_highest_grant_access() {
        let read = shared("thread", "read", "none");
        let mut device = shared("device", "control", "write");
        device.can_create_threads = true;
        assert_eq!(
            merge_access(
                true,
                Some(read.clone()),
                &[device.clone()],
                Some("child"),
                None
            )
            .unwrap()
            .kind,
            "owner"
        );
        assert_eq!(
            merge_access(
                false,
                Some(read.clone()),
                &[device.clone()],
                Some("child"),
                None
            )
            .unwrap()
            .scope,
            "thread"
        );
        // A share with no filesystem access does not mask a matching workspace grant.
        let merged = merge_access(
            false,
            Some(read.clone()),
            &[device.clone()],
            None,
            Some("workspace"),
        )
        .unwrap();
        assert_eq!(merged.scope, "device");
        assert_eq!(merged.workspace_access, "write");
        let merged =
            merge_access(false, None, &[read.clone(), device], Some("child"), None).unwrap();
        assert_eq!(merged.scope, "device");
        assert_eq!(merged.thread_access, "control");
        assert!(merged.can_create_threads);
        assert!(merged.thread_id.is_none());
        let merged = merge_access(false, None, &[read], Some("child"), None).unwrap();
        assert_eq!(merged.thread_id.as_deref(), Some("child"));
        assert!(merge_access(false, None, &[], None, None).is_none());
    }
    #[test]
    fn own_profile_needs_a_workspace_or_device_grant_that_starts_conversations() {
        for scope in ["workspace", "device"] {
            assert!(own_profile_shape(scope, "control", true), "{scope}");
            assert!(!own_profile_shape(scope, "control", false), "{scope}");
            assert!(!own_profile_shape(scope, "read", true), "{scope}");
        }
        assert!(!own_profile_shape("thread", "control", true));
        assert!(!own_profile_shape("owner", "control", true));
        assert!(!own_profile_shape("Device", "control", true));
    }

    #[test]
    fn merge_carries_own_profile_from_any_matching_grant_only() {
        assert!(!owner_access().own_profile);
        let mut profile = shared("device", "control", "write");
        profile.can_create_threads = true;
        profile.own_profile = true;
        let read = shared("thread", "read", "none");
        // The representative row is the thread grant; the flag still merges in.
        let merged = merge_access(
            false,
            None,
            &[read.clone(), profile.clone()],
            Some("child"),
            None,
        )
        .unwrap();
        assert!(merged.own_profile);
        assert!(
            !merge_access(
                false,
                None,
                std::slice::from_ref(&read),
                Some("child"),
                None
            )
            .unwrap()
            .own_profile
        );
        // The owner has no person profile; a share that answers alone never carries one.
        assert!(
            !merge_access(true, None, &[profile.clone()], None, None)
                .unwrap()
                .own_profile
        );
        assert!(
            !merge_access(
                false,
                Some(read.clone()),
                &[profile.clone()],
                Some("child"),
                None
            )
            .unwrap()
            .own_profile
        );
        // A workspace grant with its own profile reaches only its workspace.
        let mut workspace = workspace_grant("control", "write");
        workspace.can_create_threads = true;
        workspace.own_profile = true;
        let rows = [workspace];
        let inside = effective_access_from_rows_in(
            false,
            &[],
            &rows,
            Some("t"),
            None,
            &[],
            &["ws".to_string()],
        )
        .unwrap();
        assert!(inside.own_profile);
        assert!(effective_access_from_rows_in(
            false,
            &[],
            &rows,
            Some("t"),
            None,
            &[],
            &["other".to_string()],
        )
        .is_none_or(|access| !access.own_profile));
    }

    #[test]
    fn resource_ids_are_decoded_like_the_device_router_decodes_them() {
        assert_eq!(
            resource_id_from_path("/api/threads/%62ob%2Dthread/prompt", "threads").as_deref(),
            Some("bob-thread")
        );
        assert_eq!(
            resource_id_from_path("/api/threads/plain/prompt?x=%41", "threads").as_deref(),
            Some("plain")
        );
        for (raw, decoded) in [("a%", "a%"), ("a%4", "a%4"), ("a%zz", "a%zz"), ("%2F", "/")] {
            assert_eq!(
                resource_id_from_path(&format!("/api/threads/{raw}"), "threads").as_deref(),
                Some(decoded),
                "{raw}"
            );
        }
        // An encoded path never matches a grant's own thread path.
        let mut grant = shared("thread", "control", "none");
        grant.thread_id = Some("root".into());
        assert!(!access_allows(&grant, "POST", "/api/threads/%72oot/prompt"));
    }

    #[test]
    fn profile_routes_are_their_own_class() {
        for path in [
            "/api/profile",
            "/api/profile/git-state",
            "/api/profile/sign-in?x=1",
        ] {
            assert!(profile_route(path), "{path}");
            assert!(!terminal_route(path), "{path}");
            assert!(access_allows(&owner_access(), "GET", path), "{path}");
            // The generic ACL refuses them for every grant, with or without the
            // flag; the relay and the device authorize them as a route class.
            let mut profile = shared("device", "control", "write");
            profile.can_create_threads = true;
            profile.own_profile = true;
            assert!(!access_allows(&profile, "GET", path), "{path}");
        }
        for path in [
            "/api/profiles",
            "/api/profile-x",
            "/api/threads/t/profile",
            "/profile",
        ] {
            assert!(!profile_route(path), "{path}");
        }
    }

    #[test]
    fn row_matching_uses_only_three_provided_ancestors_and_scope() {
        let grant = shared("thread", "read", "none");
        let inherited = effective_access_from_rows(
            false,
            &[grant.clone()],
            &[],
            Some("child"),
            None,
            &["root".into()],
        )
        .unwrap();
        assert_eq!(inherited.thread_id.as_deref(), Some("child"));
        assert!(
            effective_access_from_rows(false, &[grant.clone()], &[], Some("root"), None, &[])
                .is_some()
        );
        assert!(
            effective_access_from_rows(false, &[grant.clone()], &[], Some("other"), None, &[])
                .is_none()
        );

        assert!(grant_matches(&grant, Some("root"), None, &[]));
        assert!(grant_matches(&grant, Some("child"), None, &["root".into()]));
        assert!(!grant_matches(
            &grant,
            Some("child"),
            None,
            &["a".into(), "b".into(), "c".into(), "root".into()]
        ));
        assert!(!grant_matches(&grant, None, Some("workspace"), &[]));
        assert!(grant_matches(
            &shared("workspace", "read", "write"),
            None,
            Some("workspace"),
            &[]
        ));
        assert!(!grant_matches(
            &shared("workspace", "read", "write"),
            Some("root"),
            None,
            &[]
        ));
        assert!(grant_matches(
            &shared("device", "read", "none"),
            Some("root"),
            None,
            &[]
        ));
        assert!(!grant_matches(
            &shared("device", "read", "none"),
            None,
            Some("workspace"),
            &[]
        ));
    }
    #[test]
    fn harness_processes_and_settings_follow_device_metrics_access() {
        let thread = shared("thread", "control", "write");
        let workspace = shared("workspace", "control", "write");
        let device_read = shared("device", "read", "none");
        let device_control = shared("device", "control", "none");
        for path in ["/api/device/processes", "/api/harness-resources/settings"] {
            assert!(!access_allows(&thread, "GET", path), "{path}");
            assert!(!access_allows(&workspace, "GET", path), "{path}");
            assert!(access_allows(&device_read, "GET", path), "{path}");
        }
        let settings = "/api/harness-resources/settings";
        assert!(!access_allows(&thread, "PUT", settings));
        assert!(!access_allows(&device_read, "PUT", settings));
        assert!(access_allows(&device_control, "PUT", settings));
        assert!(!access_allows(
            &device_control,
            "POST",
            "/api/device/processes"
        ));
        // Release is a control action on the thread, like interrupt.
        assert!(access_allows(&thread, "POST", "/api/threads/root/release"));
        assert!(!access_allows(
            &shared("thread", "read", "read"),
            "POST",
            "/api/threads/root/release"
        ));
        assert!(!access_allows(
            &thread,
            "POST",
            "/api/threads/other/release"
        ));
    }

    #[test]
    fn plugin_settings_and_manual_actions_remain_owner_routes() {
        for (method, path) in [
            ("GET", "/api/plugins/pockymoe.content-quality/settings"),
            ("PUT", "/api/plugins/pockymoe.content-quality/settings"),
            (
                "POST",
                "/api/threads/root/plugins/pockymoe.content-quality/actions/reviewDocument",
            ),
            // Installed plugins clone and run code: owner only, on every route.
            ("POST", "/api/plugins/install"),
            ("POST", "/api/plugins/owner.tool/update"),
            ("POST", "/api/plugins/owner.tool/actions/status"),
            ("GET", "/api/plugins/owner.tool/runs"),
            ("DELETE", "/api/plugins/owner.tool"),
        ] {
            assert!(access_allows(&owner_access(), method, path));
            for scope in ["thread", "workspace", "device"] {
                assert!(!access_allows(
                    &shared(scope, "control", "write"),
                    method,
                    path
                ));
            }
        }
    }

    #[test]
    fn thread_plugin_scope_descriptors_are_readable_but_settings_require_control() {
        for scope in ["thread", "device"] {
            let read = shared(scope, "read", "none");
            let control = shared(scope, "control", "none");
            assert!(access_allows(&read, "GET", "/api/threads/root/plugins"));
            for method in ["GET", "PUT"] {
                let path = "/api/threads/root/plugins/pockymoe.content-quality/settings";
                assert!(!access_allows(&read, method, path));
                assert!(access_allows(&control, method, path));
                if scope == "thread" {
                    assert!(!access_allows(
                        &control,
                        method,
                        "/api/threads/other/plugins/pockymoe.content-quality/settings"
                    ));
                }
            }
            for path in [
                "/api/threads/root/plugins/p/settings/extra",
                "/api/threads/root/plugins/p/arbitrary",
                "/api/plugins/p/settings",
            ] {
                assert!(!access_allows(&control, "GET", path));
                assert!(!access_allows(&control, "PUT", path));
            }
        }
    }

    #[test]
    fn native_upstream_management_stays_owner_only() {
        let routes = [
            ("GET", "/api/management/connections"),
            ("POST", "/api/management/upstreams/native/claude/activate"),
            ("POST", "/api/management/upstreams/native/codex/activate"),
        ];
        for (method, path) in routes {
            assert!(access_allows(&owner_access(), method, path));
            for scope in ["device", "thread"] {
                for permission in ["read", "control"] {
                    assert!(
                        !access_allows(&shared(scope, permission, "write"), method, path),
                        "{scope} {permission} {method} {path}"
                    );
                }
            }
        }
    }

    #[test]
    fn read_control_workspace_search_and_owner_routes_share_one_allowlist() {
        let read = shared("thread", "read", "read");
        for path in [
            "/api/threads/root",
            "/api/threads/root/search",
            "/api/workspaces/workspace/files/raw",
        ] {
            assert!(access_allows(&read, "GET", path), "{path}");
        }
        for (method, path) in [
            ("POST", "/api/threads/root/prompt"),
            ("POST", "/api/workspaces/workspace/files/save"),
            ("GET", "/api/threads/other"),
            ("GET", "/api/search"),
            ("GET", "/api/transport/grants"),
            ("GET", "/api/device/metrics"),
        ] {
            assert!(!access_allows(&read, method, path), "{path}");
        }
        let control = shared("thread", "control", "write");
        assert!(access_allows(&control, "POST", "/api/threads/root/prompt"));
        assert!(access_allows(
            &control,
            "POST",
            "/api/workspaces/workspace/files/save"
        ));
        let device = shared("device", "read", "none");
        for path in [
            "/api/search",
            "/api/workspaces/any/search",
            "/api/device/metrics",
        ] {
            assert!(access_allows(&device, "GET", path));
        }
        assert!(!access_allows(
            &device,
            "GET",
            "/api/workspaces/any/files/raw"
        ));
        let owner = EffectiveAccess {
            kind: "owner",
            ..read.clone()
        };
        assert!(client_message_allowed(&read, "supervisor.ping"));
        // Viewer reports are transport control messages. The Supervisor checks
        // every listed thread and ignores read-only viewers for harness retention.
        assert!(client_message_allowed(&read, "thread.view"));
        assert!(client_message_allowed(&control, "thread.view"));
        assert!(client_message_allowed(&owner, "thread.view"));
        // Terminals are the owner's only, even for control access.
        for kind in [
            "shell.attach",
            "shell.input",
            "shell.resize",
            "shell.detach",
            "shell.clear",
        ] {
            assert!(!client_message_allowed(&read, kind));
            assert!(!client_message_allowed(&control, kind));
            assert!(!client_message_allowed(
                &shared("device", "control", "write"),
                kind
            ));
            assert!(client_message_allowed(&owner, kind));
            // A profile holder's messages pass to the device, which allows
            // only their own profile's sign-in terminal.
            let mut holder = shared("device", "control", "write");
            holder.can_create_threads = true;
            holder.own_profile = true;
            assert!(client_message_allowed(&holder, kind));
        }
        assert!(!client_message_allowed(&control, "thread.prompt"));
        let mut holder = shared("device", "control", "write");
        holder.own_profile = true;
        assert!(!client_message_allowed(&holder, "thread.prompt"));
        assert!(outbound_event_in_scope(
            Some("root"),
            None,
            &json!({"type":"supervisor.pong"})
        ));
        assert!(outbound_event_in_scope(
            Some("root"),
            None,
            &json!({"type":"thread.updated","threadId":"root"})
        ));
        assert!(!outbound_event_in_scope(
            Some("root"),
            None,
            &json!({"type":"thread.updated","threadId":"other"})
        ));
    }

    #[test]
    fn grant_values_are_closed_sets_and_a_device_grant_covers_all_workspaces() {
        assert_eq!(thread_access_value("read"), Some("read"));
        assert_eq!(thread_access_value("control"), Some("control"));
        for typo in ["Read", "reed", "", "write"] {
            assert_eq!(thread_access_value(typo), None, "{typo}");
        }
        assert_eq!(workspace_access_value("write"), Some("write"));
        assert_eq!(workspace_access_value("all"), None);
        assert_eq!(grant_scope_value("device"), Some("device"));
        assert_eq!(grant_scope_value("devices"), None);
        assert_eq!(workspace_scope_value("selected"), Some("selected"));
        assert_eq!(workspace_scope_value("some"), None);
        assert!(supported_grant_shape("device", "all"));
        assert!(!supported_grant_shape("device", "selected"));
        assert!(supported_grant_shape("workspace", "selected"));
        // A stored device grant over selected workspaces matches nothing.
        let mut device = shared("device", "control", "write");
        assert!(grant_matches_in(&device, None, Some("ws"), &[], &[]));
        device.workspace_scope = Some("selected".into());
        device.workspace_ids = vec!["ws".into()];
        assert!(!grant_matches_in(&device, None, Some("ws"), &[], &[]));
        assert!(!grant_matches_in(&device, Some("t"), None, &[], &[]));
        assert!(!grant_matches_in(&device, None, None, &[], &[]));
    }
}

#[cfg(test)]
mod source_control_access_tests {
    use super::*;
    #[test]
    fn secret_bodies_are_sealed_routes() {
        for path in [
            "/api/source-control/github-token",
            "/api/source-control/github-token?x=1",
            "/api/source-control/ssh-key/import",
            "/api/source-control/ssh-key/import?replace=1",
            "/api/profile/github-token",
            "/api/profile/ssh-key/import",
            "/api/profile/ssh-key/import?replace=1",
        ] {
            assert!(sealed_body_route(path), "{path}");
        }
        for path in [
            "/api/source-control/ssh-key",
            "/api/source-control/git-state",
            "/api/source-control/ssh-key/import/x",
            "/api/profile/ssh-key",
            "/api/profile/identity",
            "/api/profile/sign-in",
        ] {
            assert!(!sealed_body_route(path), "{path}");
        }
    }
    #[test]
    fn source_control_endpoints_are_owner_only_for_every_verb() {
        for path in [
            "/api/source-control/settings",
            "/api/source-control/scan",
            "/api/source-control/clone",
            "/api/source-control/jobs/fixture",
            "/api/threads/root/pull-requests",
            "/api/threads/root/source-control/show",
            "/api/threads/root/source-control/merge",
            "/api/threads/root/source-control/watch",
            "/api/threads/root/source-control/link",
            "/api/threads/root/source-control/unlink",
            "/api/threads/root/source-control/list",
            "/api/threads/root/source-control/create",
            "/api/threads/root/source-control/update",
            "/api/threads/root/source-control/comment",
            "/api/threads/root/source-control/checks",
            "/api/threads/root/source-control/reviews",
            "/api/threads/root/source-control/comments",
            "/api/threads/root/source-control/files",
            "/api/threads/root/source-control/commits",
            "/api/threads/root/source-control/ready",
            "/api/threads/root/source-control/autoMerge",
            "/api/threads/root/source-control/unwatch",
            "/api/threads/root/source-control/watchStatus",
            "/api/threads/root/source-control/workOn",
            "/api/threads/root/source-control/generate",
            "/api/threads/root/source-control/publish",
            "/api/threads/root/source-control/cleanup",
            "/api/threads/root/source-control/removeWorktree",
            "/api/threads/root/source-control/review",
            "/api/source-control/pull-requests/detail",
            "/api/source-control/pull-requests/files",
            "/api/source-control/pull-requests/draftSave",
            "/api/source-control/pull-requests/submit",
            "/api/source-control/pull-requests/viewed",
            "/api/source-control/pull-requests/merge",
            "/api/source-control/pull-requests/guide",
            "/api/source-control/pull-requests/workOn",
            "/api/source-control/ssh-key/import",
        ] {
            for method in ["GET", "POST", "PUT", "DELETE"] {
                assert!(access_allows(&owner_access(), method, path));
                for scope in ["device", "workspace", "thread"] {
                    let mut share = owner_access();
                    share.kind = "share";
                    share.scope = scope.into();
                    share.thread_id = Some("root".into());
                    assert!(!access_allows(&share, method, path), "{method} {path}");
                }
            }
        }
    }
}
