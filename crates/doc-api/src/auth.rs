use super::*;
use std::io::{self, ErrorKind};

const PAIR_TTL_MS: u64 = 120_000;
const MAX_PENDING: usize = 10;
const MAX_PAIR_RECORDS: usize = 110;
const LAST_USED_FLUSH_MS: u64 = 60_000;

pub type PairingCallback = Arc<dyn Fn() + Send + Sync>;

/// Shared location for desktop discovery and local agent credentials.
pub fn resolve_auth_storage_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(path) = std::env::var_os("LOCALAPPDATA").filter(|p| !p.is_empty()) {
        return PathBuf::from(path).join("Json2docx");
    }
    if let Some(path) = std::env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()) {
        return PathBuf::from(path).join("Json2docx");
    }
    if let Some(path) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|p| !p.is_empty()) {
        return PathBuf::from(path).join(".local").join("share").join("Json2docx");
    }
    std::env::temp_dir().join("Json2docx")
}

/// Atomically write a local JSON file, restricting permissions on Unix.
pub fn write_private_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.create(parent)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let temp = parent.join(format!(".json2docx-auth-{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        super::replace_file(&temp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(&temp); }
    result
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredAgent {
    id: String,
    client_name: String,
    token: String,
    created_at_ms: u64,
    last_used_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TrustedAgentInfo {
    pub id: String,
    pub client_name: String,
    pub created_at_ms: u64,
    pub last_used_at_ms: Option<u64>,
    pub remembered: bool,
}

impl StoredAgent {
    fn info(&self, remembered: bool) -> TrustedAgentInfo {
        TrustedAgentInfo {
            id: self.id.clone(), client_name: self.client_name.clone(),
            created_at_ms: self.created_at_ms, last_used_at_ms: self.last_used_at_ms, remembered,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PairingDecision { AllowOnce, Trust, Deny }

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PairStatus { Pending, Approved, Denied, Expired }

#[derive(Clone, Debug, Serialize)]
pub struct PendingPairing {
    pub pair_id: String,
    pub client_name: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Serialize)]
struct Delivery {
    token: String,
    remembered: bool,
    agent_id: String,
}

struct PairRecord {
    info: PendingPairing,
    poll_secret: String,
    status: PairStatus,
    delivery: Option<Delivery>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct RuntimeInfo {
    url: String,
    port: u16,
    pid: u32,
    updated_at_ms: u64,
}

pub(super) struct AuthState {
    dir: PathBuf,
    trusted: Vec<StoredAgent>,
    session: Vec<StoredAgent>,
    pairings: Vec<PairRecord>,
    load_error: Option<String>,
    last_used_flush_ms: u64,
    runtime: Option<RuntimeInfo>,
}

fn load_trusted(dir: &Path) -> io::Result<Vec<StoredAgent>> {
    match fs::read(dir.join("trusted-agents.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| io::Error::new(ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

impl AuthState {
    pub(super) fn new(dir: PathBuf) -> Self {
        let (trusted, load_error) = match load_trusted(&dir) {
            Ok(agents) => (agents, None),
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        Self { dir, trusted, session: Vec::new(), pairings: Vec::new(), load_error, last_used_flush_ms: 0, runtime: None }
    }

    fn expire_and_prune(&mut self, now: u64) -> bool {
        let mut changed = false;
        for pair in &mut self.pairings {
            if now.saturating_sub(pair.info.created_at_ms) >= PAIR_TTL_MS
                && (pair.status == PairStatus::Pending || pair.delivery.is_some()) {
                pair.status = PairStatus::Expired;
                pair.delivery = None;
                changed = true;
            }
        }
        self.pairings.retain(|p| now.saturating_sub(p.info.created_at_ms) < PAIR_TTL_MS * 2);
        changed
    }

    fn save_trusted(&self, agents: &[StoredAgent]) -> io::Result<()> {
        if let Some(error) = &self.load_error {
            return Err(io::Error::other(format!("可信 Agent 文件无法读取: {error}")));
        }
        write_private_json(&self.dir.join("trusted-agents.json"), &agents)
    }
}

fn random_secret() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

fn constant_time_equal(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

impl DocumentStore {
    pub fn set_auth_storage_dir(&self, dir: PathBuf) -> io::Result<()> {
        let trusted = load_trusted(&dir)?;
        let mut auth = self.auth.lock().map_err(|_| io::Error::other("auth lock poisoned"))?;
        *auth = AuthState { dir, trusted, session: Vec::new(), pairings: Vec::new(), load_error: None, last_used_flush_ms: 0, runtime: None };
        Ok(())
    }

    pub fn set_pairing_callback(&self, callback: PairingCallback) {
        if let Ok(mut cb) = self.pairing_callback.write() { *cb = Some(callback); }
    }

    fn notify_pairings(&self) {
        let callback = self.pairing_callback.read().ok().and_then(|cb| cb.clone());
        if let Some(callback) = callback { callback(); }
    }

    pub fn list_pending_pairings(&self) -> Vec<PendingPairing> {
        let Ok(mut auth) = self.auth.lock() else { return Vec::new(); };
        auth.expire_and_prune(now_ms());
        auth.pairings.iter().filter(|p| p.status == PairStatus::Pending).map(|p| p.info.clone()).collect()
    }

    pub fn decide_pairing(&self, pair_id: &str, decision: PairingDecision) -> Result<(), String> {
        {
            let mut auth = self.auth.lock().map_err(|_| "授权状态不可用".to_string())?;
            auth.expire_and_prune(now_ms());
            let index = auth.pairings.iter().position(|p| p.info.pair_id == pair_id).ok_or("配对请求不存在或已过期")?;
            if auth.pairings[index].status != PairStatus::Pending { return Err("配对请求已处理或已过期".into()); }
            if decision == PairingDecision::Deny {
                auth.pairings[index].status = PairStatus::Denied;
            } else {
                let agent = StoredAgent {
                    id: uuid::Uuid::new_v4().to_string(),
                    client_name: auth.pairings[index].info.client_name.clone(),
                    token: random_secret(), created_at_ms: now_ms(), last_used_at_ms: None,
                };
                let remembered = decision == PairingDecision::Trust;
                if remembered {
                    let mut updated = auth.trusted.clone();
                    updated.push(agent.clone());
                    auth.save_trusted(&updated).map_err(|e| format!("保存可信 Agent 失败: {e}"))?;
                    auth.trusted = updated;
                } else {
                    auth.session.push(agent.clone());
                }
                auth.pairings[index].status = PairStatus::Approved;
                auth.pairings[index].delivery = Some(Delivery { token: agent.token, remembered, agent_id: agent.id });
            }
        }
        self.notify_pairings();
        Ok(())
    }

    pub fn list_trusted_agents(&self) -> Vec<TrustedAgentInfo> {
        let Ok(auth) = self.auth.lock() else { return Vec::new(); };
        auth.trusted.iter().map(|a| a.info(true)).chain(auth.session.iter().map(|a| a.info(false))).collect()
    }

    /// Issue (or reuse by exact client name) a permanent agent token stored in `trusted-agents.json`.
    pub fn ensure_persistent_agent_token(&self, client_name: &str) -> Result<(TrustedAgentInfo, String), String> {
        let clean_name: String = client_name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
        let clean_name = if clean_name.is_empty() { "默认本地 Agent (永久)".to_string() } else { clean_name };
        let mut auth = self.auth.lock().map_err(|_| "授权状态不可用".to_string())?;
        if let Some(existing) = auth.trusted.iter().find(|a| a.client_name == clean_name) {
            return Ok((existing.info(true), existing.token.clone()));
        }
        let agent = StoredAgent {
            id: uuid::Uuid::new_v4().to_string(),
            client_name: clean_name,
            token: random_secret(),
            created_at_ms: now_ms(),
            last_used_at_ms: None,
        };
        let mut updated = auth.trusted.clone();
        updated.push(agent.clone());
        auth.save_trusted(&updated).map_err(|e| format!("保存永久 Agent 令牌失败: {e}"))?;
        auth.trusted = updated;
        Ok((agent.info(true), agent.token))
    }

    pub fn revoke_trusted_agent(&self, id: &str) -> Result<(), String> {
        let mut auth = self.auth.lock().map_err(|_| "授权状态不可用".to_string())?;
        if auth.trusted.iter().any(|a| a.id == id) {
            let updated: Vec<_> = auth.trusted.iter().filter(|a| a.id != id).cloned().collect();
            auth.save_trusted(&updated).map_err(|e| format!("撤销可信 Agent 失败: {e}"))?;
            auth.trusted = updated;
        } else if auth.session.iter().any(|a| a.id == id) {
            auth.session.retain(|a| a.id != id);
        } else { return Err("Agent 不存在".into()); }
        // A revoked token must never be delivered by a later poll.
        for pair in &mut auth.pairings {
            if pair.delivery.as_ref().is_some_and(|delivery| delivery.agent_id == id) {
                pair.delivery = None;
                pair.status = PairStatus::Denied;
            }
        }
        drop(auth);
        self.notify_pairings();
        Ok(())
    }

    pub(super) fn authenticate_agent(&self, supplied: &str) -> bool {
        if supplied.is_empty() { return false; }
        if constant_time_equal(supplied, self.api_token()) { return true; }
        let Ok(mut auth) = self.auth.lock() else { return false; };
        let now = now_ms();
        if let Some(agent) = auth.trusted.iter_mut().find(|a| constant_time_equal(supplied, &a.token)) {
            agent.last_used_at_ms = Some(now);
            if now.saturating_sub(auth.last_used_flush_ms) >= LAST_USED_FLUSH_MS {
                auth.last_used_flush_ms = now;
                let _ = auth.save_trusted(&auth.trusted);
            }
            return true;
        }
        if let Some(agent) = auth.session.iter_mut().find(|a| constant_time_equal(supplied, &a.token)) {
            agent.last_used_at_ms = Some(now);
            return true;
        }
        false
    }

    pub fn write_runtime_info(&self, port: u16, url: &str, pid: u32) -> io::Result<()> {
        let mut auth = self.auth.lock().map_err(|_| io::Error::other("auth lock poisoned"))?;
        let info = RuntimeInfo { url: url.to_string(), port, pid, updated_at_ms: now_ms() };
        write_private_json(&auth.dir.join("runtime.json"), &info)?;
        auth.runtime = Some(info);
        Ok(())
    }

    pub fn remove_runtime_info(&self) -> io::Result<()> {
        let mut auth = self.auth.lock().map_err(|_| io::Error::other("auth lock poisoned"))?;
        let Some(written) = auth.runtime.take() else { return Ok(()); };
        let path = auth.dir.join("runtime.json");
        match fs::read(&path) {
            Ok(bytes) => {
                if serde_json::from_slice::<RuntimeInfo>(&bytes).ok().as_ref() == Some(&written) {
                    match fs::remove_file(path) { Err(e) if e.kind() != ErrorKind::NotFound => return Err(e), _ => {} }
                }
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub(super) struct PairRequest { client_name: Option<String> }

pub(super) async fn pair_handler(State(state): State<ApiAppState>, Json(request): Json<PairRequest>) -> Response {
    let name = request.client_name.unwrap_or_default();
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    let name = if name.trim().is_empty() { "本地 Agent".to_string() } else { name };
    let (pair_id, poll_secret) = {
        let Ok(mut auth) = state.store.auth.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        auth.expire_and_prune(now_ms());
        if auth.pairings.iter().filter(|p| p.status == PairStatus::Pending).count() >= MAX_PENDING {
            return (StatusCode::TOO_MANY_REQUESTS, "等待确认的配对请求过多").into_response();
        }
        if auth.pairings.len() >= MAX_PAIR_RECORDS {
            if let Some(index) = auth.pairings.iter().position(|p| p.status != PairStatus::Pending) { auth.pairings.remove(index); }
        }
        let pair_id = uuid::Uuid::new_v4().to_string();
        let poll_secret = random_secret();
        let created_at_ms = now_ms();
        auth.pairings.push(PairRecord {
            info: PendingPairing { pair_id: pair_id.clone(), client_name: name, created_at_ms, expires_at_ms: created_at_ms.saturating_add(PAIR_TTL_MS) },
            poll_secret: poll_secret.clone(), status: PairStatus::Pending, delivery: None,
        });
        (pair_id, poll_secret)
    };
    state.store.notify_pairings();
    Json(json!({ "pair_id": pair_id, "poll_secret": poll_secret, "status": "pending", "expires_in_sec": 120 })).into_response()
}

#[derive(Deserialize)]
pub(super) struct PollRequest { poll_secret: String }

pub(super) async fn poll_handler(State(state): State<ApiAppState>, AxumPath(pair_id): AxumPath<String>, Json(request): Json<PollRequest>) -> Response {
    let (response, changed) = {
        let Ok(mut auth) = state.store.auth.lock() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); };
        let changed = auth.expire_and_prune(now_ms());
        let Some(pair) = auth.pairings.iter_mut().find(|p| p.info.pair_id == pair_id) else { return StatusCode::NOT_FOUND.into_response(); };
        if !constant_time_equal(&request.poll_secret, &pair.poll_secret) { return StatusCode::FORBIDDEN.into_response(); }
        let mut response = json!({ "status": pair.status });
        if let Some(delivery) = pair.delivery.take() {
            response["token"] = json!(delivery.token);
            response["remembered"] = json!(delivery.remembered);
            response["agent_id"] = json!(delivery.agent_id);
        }
        (response, changed)
    };
    if changed { state.store.notify_pairings(); }
    Json(response).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt;

    fn test_store() -> (DocumentStore, PathBuf) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
            .join(format!("json2docx-auth-test-{}", uuid::Uuid::new_v4().simple()));
        let store = super::super::tests::make_store();
        store.set_auth_storage_dir(dir.clone()).unwrap();
        (store, dir)
    }

    async fn post_json(app: Router, path: &str, body: Value) -> Response {
        app.oneshot(Request::post(path).header("content-type", "application/json")
            .body(Body::from(body.to_string())).unwrap()).await.unwrap()
    }

    async fn body_json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn start_pair(app: &Router, name: &str) -> (String, String) {
        let response = post_json(app.clone(), "/api/pair", json!({"client_name": name})).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["status"], "pending");
        assert_eq!(body["expires_in_sec"], 120);
        (body["pair_id"].as_str().unwrap().into(), body["poll_secret"].as_str().unwrap().into())
    }

    async fn poll(app: &Router, id: &str, secret: &str) -> Response {
        post_json(app.clone(), &format!("/api/pair/{id}/poll"), json!({"poll_secret": secret})).await
    }

    async fn authorized(app: &Router, token: &str) -> StatusCode {
        app.clone().oneshot(Request::get("/api/doc").header("authorization", format!("Bearer {token}"))
            .body(Body::empty()).unwrap()).await.unwrap().status()
    }

    fn cleanup(dir: &Path) {
        for file in ["trusted-agents.json", "runtime.json", "mcp-client-token.json"] { let _ = fs::remove_file(dir.join(file)); }
        let _ = fs::remove_dir(dir);
    }

    #[tokio::test]
    async fn deny_wrong_secret_one_time_allow_and_origin_protection() {
        let (store, dir) = test_store();
        let events = Arc::new(AtomicUsize::new(0));
        let event_count = events.clone();
        store.set_pairing_callback(Arc::new(move || { event_count.fetch_add(1, Ordering::SeqCst); }));
        let app = build_router(store.clone(), PathBuf::from("."));
        let (id, secret) = start_pair(&app, "  Test Agent  ").await;
        assert_eq!(store.list_pending_pairings()[0].client_name, "Test Agent");
        assert_eq!(events.load(Ordering::SeqCst), 1);
        assert_eq!(poll(&app, &id, "incorrect").await.status(), StatusCode::FORBIDDEN);
        store.decide_pairing(&id, PairingDecision::Deny).unwrap();
        let denied = body_json(poll(&app, &id, &secret).await).await;
        assert_eq!(denied, json!({"status":"denied"}));
        assert_eq!(events.load(Ordering::SeqCst), 2);

        let (id, secret) = start_pair(&app, "").await;
        assert_eq!(store.list_pending_pairings()[0].client_name, "本地 Agent");
        store.decide_pairing(&id, PairingDecision::AllowOnce).unwrap();
        assert_eq!(poll(&app, &id, "wrong after approval").await.status(), StatusCode::FORBIDDEN);
        let approved = body_json(poll(&app, &id, &secret).await).await;
        assert_eq!(approved["status"], "approved");
        assert_eq!(approved["remembered"], false);
        let token = approved["token"].as_str().unwrap();
        assert_eq!(authorized(&app, token).await, StatusCode::OK);
        let second = body_json(poll(&app, &id, &secret).await).await;
        assert_eq!(second, json!({"status":"approved"}));
        assert!(!dir.join("trusted-agents.json").exists());
        let restarted = super::super::tests::make_store();
        restarted.set_auth_storage_dir(dir.clone()).unwrap();
        assert_eq!(authorized(&build_router(restarted, PathBuf::from(".")), token).await, StatusCode::UNAUTHORIZED);
        let metadata = serde_json::to_string(&store.list_trusted_agents()).unwrap();
        assert!(!metadata.contains(token));
        store.revoke_trusted_agent(approved["agent_id"].as_str().unwrap()).unwrap();
        assert_eq!(authorized(&app, token).await, StatusCode::UNAUTHORIZED);

        for path in ["/api/pair".to_string(), format!("/api/pair/{id}/poll")] {
            let response = app.clone().oneshot(Request::post(path).header("origin", "https://example.com")
                .header("content-type", "application/json").body(Body::from(json!({"poll_secret":secret}).to_string())).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        cleanup(&dir);
    }

    #[tokio::test]
    async fn trust_persists_and_revoke_invalidates_token() {
        let (store, dir) = test_store();
        let app = build_router(store.clone(), PathBuf::from("."));
        let (id, secret) = start_pair(&app, "Persistent Agent").await;
        store.decide_pairing(&id, PairingDecision::Trust).unwrap();
        let approved = body_json(poll(&app, &id, &secret).await).await;
        let token = approved["token"].as_str().unwrap();
        let agent_id = approved["agent_id"].as_str().unwrap();
        assert_eq!(approved["remembered"], true);
        let file: Value = serde_json::from_slice(&fs::read(dir.join("trusted-agents.json")).unwrap()).unwrap();
        assert_eq!(file[0]["token"], token);
        let restarted = super::super::tests::make_store();
        restarted.set_auth_storage_dir(dir.clone()).unwrap();
        let restarted_app = build_router(restarted.clone(), PathBuf::from("."));
        assert_eq!(authorized(&restarted_app, token).await, StatusCode::OK);
        assert!(restarted.list_trusted_agents()[0].last_used_at_ms.is_some());
        assert!(!serde_json::to_string(&restarted.list_trusted_agents()).unwrap().contains(token));
        restarted.revoke_trusted_agent(agent_id).unwrap();
        assert_eq!(authorized(&restarted_app, token).await, StatusCode::UNAUTHORIZED);
        let again = super::super::tests::make_store();
        again.set_auth_storage_dir(dir.clone()).unwrap();
        assert!(again.list_trusted_agents().is_empty());
        cleanup(&dir);
    }

    #[tokio::test]
    async fn queue_limit_expiry_and_revoke_before_delivery() {
        let (store, dir) = test_store();
        let app = build_router(store.clone(), PathBuf::from("."));
        let (id, secret) = start_pair(&app, &"中".repeat(100)).await;
        assert_eq!(store.list_pending_pairings()[0].client_name.chars().count(), 64);
        for _ in 1..MAX_PENDING { start_pair(&app, "Agent").await; }
        assert_eq!(post_json(app.clone(), "/api/pair", json!({})).await.status(), StatusCode::TOO_MANY_REQUESTS);
        {
            let mut auth = store.auth.lock().unwrap();
            auth.pairings[0].info.created_at_ms = now_ms().saturating_sub(PAIR_TTL_MS);
        }
        assert_eq!(body_json(poll(&app, &id, &secret).await).await["status"], "expired");
        let (approved_id, approved_secret) = start_pair(&app, "Revoked").await;
        store.decide_pairing(&approved_id, PairingDecision::AllowOnce).unwrap();
        let agent_id = store.list_trusted_agents()[0].id.clone();
        store.revoke_trusted_agent(&agent_id).unwrap();
        assert_eq!(body_json(poll(&app, &approved_id, &approved_secret).await).await, json!({"status":"denied"}));
        cleanup(&dir);
    }

    #[test]
    fn runtime_contains_no_token_and_does_not_remove_another_instance() {
        let (store, dir) = test_store();
        store.write_runtime_info(17890, "http://127.0.0.1:17890", 42).unwrap();
        let runtime: Value = serde_json::from_slice(&fs::read(dir.join("runtime.json")).unwrap()).unwrap();
        assert_eq!(runtime["port"], 17890);
        assert!(runtime.get("token").is_none());
        let other = super::super::tests::make_store();
        other.set_auth_storage_dir(dir.clone()).unwrap();
        other.write_runtime_info(17891, "http://127.0.0.1:17891", 43).unwrap();
        store.remove_runtime_info().unwrap();
        assert!(dir.join("runtime.json").exists());
        other.remove_runtime_info().unwrap();
        assert!(!dir.join("runtime.json").exists());
        cleanup(&dir);
    }

    #[tokio::test]
    async fn persistent_token_reuses_same_name_and_survives_restart() {
        let (store, dir) = test_store();
        let (info1, tok1) = store.ensure_persistent_agent_token("默认本地 Agent (永久)").unwrap();
        assert!(info1.remembered);
        let (info2, tok2) = store.ensure_persistent_agent_token("默认本地 Agent (永久)").unwrap();
        assert_eq!(info1.id, info2.id);
        assert_eq!(tok1, tok2);
        let restarted = super::super::tests::make_store();
        restarted.set_auth_storage_dir(dir.clone()).unwrap();
        assert_eq!(authorized(&build_router(restarted, PathBuf::from(".")), &tok1).await, StatusCode::OK);
        cleanup(&dir);
    }
}
