//! Desktop lifecycle and pairing for the loopback MCP endpoint.
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cadcraft_mcp::{Backend, PROTOCOL_VERSION, Server, gateway::NativeGateway, local_policy};
use cadcraft_ui_egui::{ControlRequest, PendingReply, control::ControlWake};
use cadcraft_ui_egui::{i18n, tf, tl};
use serde_json::{Value, json};

use crate::mcp_credentials::{self, Action};

const SETTINGS: &str = "axialcad-native-mcp";
const DEFAULT_PORT: u16 = 7978;
const DEFAULT_EXPORT_FOLDER: &str = "axialCAD-export";
const MAX_STL_NAME_ATTEMPTS: u64 = 100_000;
/// How often a name taken just before the write is replaced by the next one.
const MAX_STL_NAME_RACES: u32 = 16;
/// Long enough for a stopped OAuth bridge to exit and free its port.
/// Most writes whose outcome is remembered; as many as operation ids are accepted.
const MAX_OUTCOMES: usize = 4096;
const OAUTH_RESTART_DELAY: Duration = Duration::from_secs(2);
const TOOLS: &[&str] = &[
    "execute",
    "inspect_drawing",
    "list_commands",
    "query_entities",
    "find_text",
    "render",
    "screenshot",
    "ui_inspect",
    "pack_catalog",
    "export_stl",
    "export_3mf",
];

type CredentialResult = Result<Option<String>, String>;
type CredentialRunner = Arc<dyn Fn(Action, &str) -> CredentialResult + Send + Sync>;

/// Outcome of a credential job. Lookups fall back to the legacy per-version
/// profile (the config directory path) when the stable channel profile misses,
/// and copy the found credential into the stable profile so it survives future
/// version or worktree changes. The legacy item is never modified or deleted.
struct CredentialOutcome {
    result: CredentialResult,
    migrated_from_legacy: bool,
    migration_error: Option<String>,
}

struct PendingCredentialJob {
    kind: CredentialJob,
    service_gen: u64,
    remote_gen: u64,
    oauth_gen: u64,
    rx: Receiver<CredentialOutcome>,
}

struct PendingCheck {
    service_gen: u64,
    rx: Receiver<Result<(), String>>,
}

pub(crate) struct Panel {
    enabled: bool,
    autostart: bool,
    edit: bool,
    destructive: bool,
    /// Manually chosen folder. Empty means that the computed default is in use.
    export_directory: String,
    pending_export_folder: Option<std::sync::mpsc::Receiver<Option<String>>>,
    port: u16,
    guide: bool,
    remember: bool,
    secret_service: bool,
    profile: String,
    legacy_profile: String,
    oauth_state_dir: Option<PathBuf>,
    oauth_adopt_legacy_key: bool,
    remote_enabled: bool,
    tunnel_id: String,
    remote_api_key: String,
    remember_remote_key: bool,
    tunnel: Option<crate::mcp_tunnel::TunnelProcess>,
    tunnel_status: String,
    oauth_bridge_enabled: bool,
    oauth_bridge_port: u16,
    oauth_public_url: String,
    oauth_allowed_user: String,
    oauth_client_id: String,
    oauth_client_secret: String,
    remember_oauth_secret: bool,
    /// Callback addresses of other AI clients the user allowed. Only this panel changes them:
    /// it is deliberately not a command, so a connected AI can't let another one in.
    oauth_extra_redirects: Vec<String>,
    /// What is typed in the field that adds one.
    oauth_redirect_input: String,
    oauth_redirect_notice: &'static str,
    /// When to start the bridge again after the list changed.
    oauth_restart_at: Option<Instant>,
    oauth_bridge: Option<crate::mcp_oauth_bridge::OAuthBridgeProcess>,
    oauth_bridge_status: String,
    oauth_recovery: bool,
    service_generation: u64,
    remote_generation: u64,
    oauth_generation: u64,
    credential_job: Option<PendingCredentialJob>,
    clear_pairing_pending: bool,
    clear_oauth_secret_pending: bool,
    pairing_recovery: bool,
    credential_runner: CredentialRunner,
    #[cfg(test)]
    oauth_python_override: Option<PathBuf>,
    #[cfg(test)]
    oauth_script_override: Option<String>,
    gateway: Option<NativeGateway>,
    permission: Arc<AtomicBool>,
    backend: LocalBackend,
    notice: String,
    check: Option<PendingCheck>,
    tutorial: crate::mcp_tutorial::TutorialState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CredentialJob {
    Load,
    Store,
    Clear,
    LoadTunnel,
    StoreTunnel,
    LoadOAuthBridge,
    StoreOAuthBridge,
    ClearOAuthBridge,
}

/// Full Secret Service profile for a job kind under a base profile.
fn credential_profile(base: &str, kind: &CredentialJob) -> String {
    match kind {
        CredentialJob::LoadTunnel | CredentialJob::StoreTunnel => format!("{base}:openai-tunnel-runtime"),
        CredentialJob::LoadOAuthBridge | CredentialJob::StoreOAuthBridge | CredentialJob::ClearOAuthBridge => {
            format!("{base}:oauth-bridge-github")
        }
        CredentialJob::Load | CredentialJob::Store | CredentialJob::Clear => base.to_string(),
    }
}

/// Profiles a job runs against: the stable channel profile first; for lookups
/// only, the legacy per-version profile of this same instance as a migration
/// source. Store and Clear never touch the legacy profile.
fn credential_profiles(base: &str, legacy_base: &str, kind: &CredentialJob, is_lookup: bool) -> Vec<String> {
    let mut profiles = vec![credential_profile(base, kind)];
    if is_lookup && !legacy_base.is_empty() {
        let legacy = credential_profile(legacy_base, kind);
        if legacy != profiles[0] {
            profiles.push(legacy);
        }
    }
    profiles
}

/// Runs one credential job against the stable profile, falling back to the legacy
/// per-version profiles for lookups and copying any legacy hit into the stable
/// profile (migration). Store and Clear only ever touch the stable profile.
fn run_credential_job(runner: &CredentialRunner, action: Action, profiles: &[String]) -> CredentialOutcome {
    let mut outcome = CredentialOutcome { result: runner(action, &profiles[0]), migrated_from_legacy: false, migration_error: None };
    if profiles.len() > 1 && matches!(outcome.result, Ok(None)) {
        for legacy in &profiles[1..] {
            match runner(Action::Lookup, legacy) {
                Ok(Some(secret)) => {
                    outcome.result = Ok(Some(secret));
                    outcome.migrated_from_legacy = true;
                    break;
                }
                Ok(None) => {}
                Err(error) => {
                    outcome.result = Err(error);
                    break;
                }
            }
        }
    }
    if outcome.migrated_from_legacy
        && let Ok(Some(secret)) = &outcome.result
        && let Err(error) = runner(Action::Store(secret.clone()), &profiles[0])
    {
        outcome.migration_error = Some(error);
    }
    outcome
}

impl Panel {
    pub(crate) fn load(storage: Option<&dyn eframe::Storage>, tx: SyncSender<ControlRequest>, wake: ControlWake) -> Self {
        Self::load_with(
            Self::migrated_panel_config(storage),
            storage,
            tx,
            wake,
            mcp_credentials::available(),
            crate::mcp_state::keyring_profile(),
            crate::config_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            crate::mcp_state::oauth_state_dir(),
            crate::mcp_state::legacy_store_present(),
            Arc::new(mcp_credentials::run),
            default_export_directory(),
        )
    }

    /// One-time migration of the MCP panel configuration (OAuth client id,
    /// bridge flags, ports, allowed user) from the legacy shared eframe
    /// storage.
    ///
    /// Channel-scoped instances keep their eframe storage in the channel state
    /// dir; on the first run that file does not exist yet, while the
    /// registration created by earlier versions lives in the default app-id
    /// storage that all instances used to share. Migration runs only while the
    /// instance storage file does not exist and only when the legacy config
    /// holds an OAuth client id that the current config lacks. After the first
    /// save the instance file exists and the legacy storage is never consulted
    /// again, so deliberately cleared credentials stay cleared. Best-effort
    /// and read-only: any failure falls back to the current config unchanged,
    /// and the legacy file is never modified.
    fn migrated_panel_config(storage: Option<&dyn eframe::Storage>) -> Option<Value> {
        let instance_file_missing = crate::mcp_state::eframe_storage_path().is_some_and(|path| !path.exists());
        if !instance_file_missing {
            return None;
        }
        let current = storage.and_then(|s| s.get_string(SETTINGS)).and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let current_has_client =
            current.as_ref().and_then(|cfg| cfg.get("oauth_client_id")).and_then(Value::as_str).is_some_and(|id| !id.trim().is_empty());
        Self::migration_candidate(current_has_client, crate::mcp_state::legacy_panel_settings(SETTINGS, crate::APP_ID))
    }

    /// Pure decision core of [`migrated_panel_config`]: migrate only when the
    /// current config has no OAuth client id and the legacy config has one.
    /// Once the instance storage exists, `migrated_panel_config` never runs,
    /// so credentials the user deliberately cleared are never resurrected.
    fn migration_candidate(current_has_client_id: bool, legacy: Option<Value>) -> Option<Value> {
        if current_has_client_id {
            return None;
        }
        legacy.filter(|cfg| cfg.get("oauth_client_id").and_then(Value::as_str).is_some_and(|id| !id.trim().is_empty()))
    }

    fn load_with(
        config_override: Option<Value>,
        storage: Option<&dyn eframe::Storage>,
        tx: SyncSender<ControlRequest>,
        wake: ControlWake,
        secret_service: bool,
        profile: String,
        legacy_profile: String,
        oauth_state_dir: Option<PathBuf>,
        oauth_adopt_legacy_key: bool,
        credential_runner: CredentialRunner,
        default_export_directory: Option<PathBuf>,
    ) -> Self {
        let config: Value = config_override
            .unwrap_or_else(|| storage.and_then(|s| s.get_string(SETTINGS)).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default());
        let flag = |name| config.get(name).and_then(Value::as_bool).unwrap_or(false);
        let permission = Arc::new(AtomicBool::new(false));
        let export_directory = config.get("export_directory").and_then(Value::as_str).unwrap_or_default().to_owned();
        let export_state =
            ExportDirectory { selected: (!export_directory.is_empty()).then(|| PathBuf::from(&export_directory)), default: default_export_directory };
        let backend = LocalBackend {
            tx,
            wake,
            edit: false,
            destructive: false,
            export_directory: Arc::new(Mutex::new(export_state)),
            stl_export_lock: Arc::default(),
            stl_export_lock_held: false,
            permission: Arc::clone(&permission),
            operation: None,
            outcomes: Arc::default(),
        };
        let mut panel = Self {
            enabled: flag("enabled"),
            autostart: flag("autostart"),
            edit: flag("edit"),
            destructive: flag("destructive"),
            export_directory,
            pending_export_folder: None,
            port: config.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).unwrap_or(DEFAULT_PORT),
            guide: false,
            remember: flag("remember"),
            secret_service,
            profile,
            legacy_profile,
            oauth_state_dir,
            oauth_adopt_legacy_key,
            remote_enabled: flag("remote_enabled"),
            tunnel_id: config.get("tunnel_id").and_then(Value::as_str).unwrap_or_default().to_owned(),
            remote_api_key: String::new(),
            remember_remote_key: flag("remember_remote_key"),
            tunnel: None,
            tunnel_status: "Remote access is not configured.".into(),
            oauth_bridge_enabled: flag("oauth_bridge_enabled"),
            oauth_bridge_port: config
                .get("oauth_bridge_port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p != 0)
                .unwrap_or(crate::mcp_oauth_bridge::DEFAULT_BRIDGE_PORT),
            oauth_public_url: config
                .get("oauth_public_url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(crate::mcp_oauth_bridge::DEFAULT_PUBLIC_URL)
                .to_owned(),
            oauth_allowed_user: config
                .get("oauth_allowed_user")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(crate::mcp_oauth_bridge::DEFAULT_ALLOWED_USER)
                .to_owned(),
            oauth_client_id: config.get("oauth_client_id").and_then(Value::as_str).unwrap_or_default().to_owned(),
            oauth_client_secret: String::new(),
            remember_oauth_secret: flag("remember_oauth_secret"),
            oauth_extra_redirects: config
                .get("oauth_extra_redirects")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| crate::mcp_oauth_bridge::parse_redirect_uri(v.as_str()?))
                .take(crate::mcp_oauth_bridge::MAX_EXTRA_REDIRECTS)
                .collect(),
            oauth_redirect_input: String::new(),
            oauth_redirect_notice: "",
            oauth_restart_at: None,
            oauth_bridge: None,
            oauth_bridge_status: "OAuth bridge is turned off.".into(),
            oauth_recovery: false,
            service_generation: 1,
            remote_generation: 1,
            oauth_generation: 1,
            credential_job: None,
            clear_pairing_pending: false,
            clear_oauth_secret_pending: false,
            pairing_recovery: false,
            credential_runner,
            #[cfg(test)]
            oauth_python_override: None,
            #[cfg(test)]
            oauth_script_override: None,
            gateway: None,
            permission,
            backend,
            notice: String::new(),
            check: None,
            tutorial: crate::mcp_tutorial::TutorialState::load_from_config(&config),
        };
        if panel.remote_enabled {
            panel.enabled = true;
        }
        if panel.enabled && panel.autostart {
            panel.start();
        }
        panel
    }

    fn settings_json(&self) -> Value {
        json!({
            "enabled":self.enabled,
            "autostart":self.autostart,
            "edit":self.edit,
            "destructive":self.destructive,
            "export_directory":self.export_directory,
            "port":self.port,
            "remember":self.remember,
            "remote_enabled":self.remote_enabled,
            "tunnel_id":self.tunnel_id,
            "remember_remote_key":self.remember_remote_key,
            "oauth_bridge_enabled":self.oauth_bridge_enabled,
            "oauth_bridge_port":self.oauth_bridge_port,
            "oauth_public_url":self.oauth_public_url,
            "oauth_allowed_user":self.oauth_allowed_user,
            "oauth_client_id":self.oauth_client_id,
            "remember_oauth_secret":self.remember_oauth_secret,
            "oauth_extra_redirects":self.oauth_extra_redirects,
            "tutorial_welcome_seen":self.tutorial.welcome_seen,
            "tutorial_completed":self.tutorial.completed
        })
    }

    pub(crate) fn save(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string(SETTINGS, self.settings_json().to_string());
    }

    fn is_running(&self) -> bool {
        self.gateway.as_ref().is_some_and(NativeGateway::is_running)
    }

    fn can_revoke(&self) -> bool {
        self.is_running()
            || self.remember
            || self.credential_job.as_ref().is_some_and(|job| matches!(job.kind, CredentialJob::Load | CredentialJob::Store))
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if enabled {
            self.start();
        } else {
            self.remote_enabled = false;
            self.oauth_bridge_enabled = false;
            self.pairing_recovery = false;
            self.oauth_recovery = false;
            self.stop();
        }
    }

    pub(crate) fn set_oauth_bridge_enabled(&mut self, enabled: bool) {
        self.oauth_bridge_enabled = enabled;
        self.oauth_recovery = false;
        if enabled {
            self.enabled = true;
            if !self.is_running() {
                self.start();
            } else {
                self.start_oauth_bridge();
            }
        } else {
            self.stop_oauth_bridge();
            self.oauth_bridge_status = "OAuth bridge is turned off.".into();
        }
    }

    pub(crate) fn clear_oauth_secret(&mut self) {
        self.stop_oauth_bridge();
        self.oauth_client_secret.clear();
        self.remember_oauth_secret = false;
        self.oauth_recovery = false;
        self.oauth_generation = self.oauth_generation.wrapping_add(1);
        if self.credential_job.is_none() {
            let _ = self.start_credential_job(CredentialJob::ClearOAuthBridge, Action::Clear);
        } else {
            self.clear_oauth_secret_pending = true;
        }
    }

    pub(crate) fn set_remote_enabled(&mut self, enabled: bool) {
        self.remote_enabled = enabled;
        if enabled {
            self.enabled = true;
            if !self.is_running() {
                self.start();
            } else {
                self.start_remote();
            }
        } else {
            self.stop_remote();
            self.tunnel_status = "Remote access is turned off.".into();
        }
    }

    pub(crate) fn revoke_pairing(&mut self) {
        let store_in_flight = self.credential_job.as_ref().is_some_and(|job| job.kind == CredentialJob::Store);
        self.stop();
        self.pairing_recovery = false;
        let had_saved = self.remember || store_in_flight;
        self.remember = false;
        if had_saved {
            if self.credential_job.is_none() {
                let _ = self.start_credential_job(CredentialJob::Clear, Action::Clear);
            } else {
                self.clear_pairing_pending = true;
            }
        }
        self.notice = "The previous pairing key can no longer access the active server.".into();
    }

    pub(crate) fn use_temporary_pairing(&mut self) {
        if !self.enabled {
            return;
        }
        self.remember = false;
        self.pairing_recovery = false;
        self.bind(None);
    }

    fn start(&mut self) {
        if !self.enabled || self.is_running() {
            return;
        }
        self.pairing_recovery = false;
        if self.remember {
            if self.start_credential_job(CredentialJob::Load, Action::Lookup) {
                self.notice = "Loading saved pairing from Secret Service…".into();
            } else {
                self.pairing_recovery = true;
            }
        } else {
            self.bind(None);
        }
    }

    fn bind(&mut self, token: Option<String>) {
        self.stop();
        let permission = Arc::new(AtomicBool::new(true));
        let backend = LocalBackend { edit: self.edit, destructive: self.destructive, permission: Arc::clone(&permission), ..self.backend.clone() };
        let export_error = if self.edit { self.prepare_export_directory().err() } else { None };
        let operations = Mutex::new(HashSet::new());
        match NativeGateway::start_paired(self.port, token, Arc::new(move |message| dispatch(&backend, &operations, message))) {
            Ok(gateway) => {
                self.permission = permission;
                self.gateway = Some(gateway);
                self.pairing_recovery = false;
                self.notice = export_error.unwrap_or_default();
                if self.remote_enabled {
                    self.start_remote();
                }
                if self.oauth_bridge_enabled {
                    self.start_oauth_bridge();
                }
            }
            Err(error) => {
                self.gateway = None;
                self.notice = error;
                if self.remember {
                    self.pairing_recovery = true;
                }
            }
        }
    }

    fn prepare_export_directory(&self) -> Result<(), String> {
        let state = self.backend.export_directory.lock().map_err(|_| "STL export folder state unavailable".to_string())?.clone();
        prepare_export_directory_for_state(&state, self.edit)
    }

    pub(crate) fn stop(&mut self) {
        self.service_generation = self.service_generation.wrapping_add(1);
        self.stop_remote();
        self.stop_oauth_bridge();
        self.permission.store(false, Ordering::Release);
        self.gateway = None;
        self.check = None;
        if self.notice == "Loading saved pairing from Secret Service…" {
            self.notice.clear();
        }
    }

    fn set_credential_status(&mut self, kind: CredentialJob, message: impl Into<String>) {
        let message = message.into();
        match kind {
            CredentialJob::LoadTunnel | CredentialJob::StoreTunnel => self.tunnel_status = message,
            CredentialJob::LoadOAuthBridge | CredentialJob::StoreOAuthBridge | CredentialJob::ClearOAuthBridge => {
                self.oauth_bridge_status = message;
            }
            CredentialJob::Load | CredentialJob::Store | CredentialJob::Clear => self.notice = message,
        }
    }

    fn start_credential_job(&mut self, kind: CredentialJob, action: Action) -> bool {
        if self.credential_job.is_some() {
            self.set_credential_status(kind, "Another credential operation is already in progress.");
            return false;
        }
        if !self.secret_service || self.profile.is_empty() {
            let unavailable = match kind {
                CredentialJob::LoadTunnel | CredentialJob::StoreTunnel => "Secret Service is unavailable. Enter a runtime key for this session.",
                CredentialJob::LoadOAuthBridge | CredentialJob::StoreOAuthBridge | CredentialJob::ClearOAuthBridge => {
                    "Secret Service is unavailable. Retry after unlocking it, or enter the OAuth secret for this session."
                }
                CredentialJob::Load | CredentialJob::Store | CredentialJob::Clear => {
                    "Secret Service is unavailable. Retry after unlocking it, or use a temporary pairing."
                }
            };
            self.set_credential_status(kind, unavailable);
            return false;
        }
        let profiles = credential_profiles(&self.profile, &self.legacy_profile, &kind, matches!(action, Action::Lookup));
        let wake = Arc::clone(&self.backend.wake);
        let runner = Arc::clone(&self.credential_runner);
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new().name("cadcraft-mcp-credentials".into()).spawn(move || {
            let outcome = run_credential_job(&runner, action, &profiles);
            let _ = tx.send(outcome);
            wake();
        }) {
            Ok(_) => {
                self.credential_job = Some(PendingCredentialJob {
                    kind,
                    service_gen: self.service_generation,
                    remote_gen: self.remote_generation,
                    oauth_gen: self.oauth_generation,
                    rx,
                });
                true
            }
            Err(error) => {
                self.set_credential_status(kind, error.to_string());
                false
            }
        }
    }

    pub(crate) fn poll(&mut self, storage: Option<&mut (dyn eframe::Storage + 'static)>) -> Option<Duration> {
        self.poll_at(Instant::now(), storage)
    }

    pub(crate) fn poll_at(&mut self, now: Instant, storage: Option<&mut (dyn eframe::Storage + 'static)>) -> Option<Duration> {
        let mut persist = false;

        if let Some(job) = &self.credential_job {
            match job.rx.try_recv() {
                Ok(outcome) => {
                    let kind = job.kind;
                    let service_gen = job.service_gen;
                    let remote_gen = job.remote_gen;
                    let oauth_gen = job.oauth_gen;
                    self.credential_job = None;
                    let service_current = service_gen == self.service_generation;
                    let remote_current = service_current && remote_gen == self.remote_generation;
                    let oauth_current = oauth_gen == self.oauth_generation;
                    let CredentialOutcome { result, migrated_from_legacy, migration_error } = outcome;
                    match (kind, result) {
                        (CredentialJob::Load, Ok(Some(token))) if service_current && self.enabled && self.remember && !self.is_running() => {
                            self.bind(Some(token));
                        }
                        (CredentialJob::Load, Ok(None)) if service_current && self.enabled && self.remember && !self.is_running() => {
                            self.pairing_recovery = true;
                            self.notice = "No saved pairing was found in Secret Service. Retry or use a temporary pairing.".into();
                        }
                        (CredentialJob::Load, Err(error)) if service_current && self.enabled && self.remember && !self.is_running() => {
                            self.pairing_recovery = true;
                            self.notice = error;
                        }
                        (CredentialJob::Store, Ok(_)) if service_current && self.enabled && self.is_running() => {
                            self.remember = true;
                            self.pairing_recovery = false;
                            self.notice = "Pairing saved in Secret Service.".into();
                            persist = true;
                        }
                        (CredentialJob::Store, Err(error)) if service_current && self.enabled => {
                            self.notice = error;
                        }
                        (CredentialJob::Clear, Ok(_)) => {
                            self.remember = false;
                            self.pairing_recovery = false;
                            self.notice = "Saved pairing removed.".into();
                            persist = true;
                        }
                        (CredentialJob::Clear, Err(error)) => {
                            self.notice = error;
                        }
                        (CredentialJob::LoadTunnel, Ok(Some(key))) if remote_current && self.enabled && self.remote_enabled && self.is_running() => {
                            self.remote_api_key = key;
                            self.start_remote_with_key();
                        }
                        (CredentialJob::LoadTunnel, Ok(None)) if remote_current && self.enabled && self.remote_enabled => {
                            self.tunnel_status = "No saved OpenAI runtime key was found in Secret Service.".into();
                        }
                        (CredentialJob::LoadTunnel, Err(error)) if remote_current && self.enabled && self.remote_enabled => {
                            self.tunnel_status = error;
                        }
                        (CredentialJob::StoreTunnel, Ok(_)) if remote_current && self.enabled && self.remote_enabled && self.is_running() => {
                            self.remember_remote_key = true;
                            self.tunnel_status = "OpenAI runtime key saved in Secret Service.".into();
                            persist = true;
                            self.start_remote_with_key();
                        }
                        (CredentialJob::StoreTunnel, Err(error)) if remote_current && self.enabled && self.remote_enabled => {
                            self.tunnel_status = error;
                        }
                        (CredentialJob::LoadOAuthBridge, Ok(Some(secret)))
                            if service_current && oauth_current && self.enabled && self.oauth_bridge_enabled && self.is_running() =>
                        {
                            self.oauth_client_secret = secret;
                            self.oauth_recovery = false;
                            self.start_oauth_bridge_with_secret();
                        }
                        (CredentialJob::LoadOAuthBridge, Ok(None))
                            if service_current && oauth_current && self.enabled && self.oauth_bridge_enabled =>
                        {
                            self.oauth_recovery = true;
                            self.oauth_bridge_status = "No saved GitHub OAuth secret was found in Secret Service.".into();
                        }
                        (CredentialJob::LoadOAuthBridge, Err(error))
                            if service_current && oauth_current && self.enabled && self.oauth_bridge_enabled =>
                        {
                            self.oauth_recovery = true;
                            self.oauth_bridge_status = error;
                        }
                        (CredentialJob::StoreOAuthBridge, Ok(_)) if oauth_current => {
                            self.remember_oauth_secret = true;
                            self.oauth_recovery = false;
                            self.oauth_bridge_status = "GitHub OAuth secret saved in Secret Service.".into();
                            persist = true;
                            if service_current && self.enabled && self.oauth_bridge_enabled && self.is_running() && self.oauth_bridge.is_none() {
                                self.start_oauth_bridge_with_secret();
                            }
                        }
                        (CredentialJob::StoreOAuthBridge, Err(error)) if oauth_current => {
                            self.oauth_bridge_status = error;
                        }
                        (CredentialJob::ClearOAuthBridge, Ok(_)) => {
                            self.remember_oauth_secret = false;
                            self.oauth_recovery = false;
                            self.oauth_bridge_status = "Saved GitHub OAuth secret removed.".into();
                            persist = true;
                        }
                        (CredentialJob::ClearOAuthBridge, Err(error)) => {
                            self.oauth_bridge_status = error;
                        }
                        _ => {}
                    }
                    if service_current
                        && migrated_from_legacy
                        && let Some(error) = migration_error
                    {
                        self.set_credential_status(
                            kind,
                            format!("Saved credentials were found in the legacy per-version profile but could not be copied to the persistent profile: {error}"),
                        );
                    }
                    self.run_pending_clear_jobs();
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let kind = job.kind;
                    let service_gen = job.service_gen;
                    let remote_gen = job.remote_gen;
                    let oauth_gen = job.oauth_gen;
                    self.credential_job = None;
                    let service_current = service_gen == self.service_generation;
                    let remote_current = service_current && remote_gen == self.remote_generation;
                    let oauth_current = oauth_gen == self.oauth_generation;
                    match kind {
                        CredentialJob::Load if service_current && self.enabled && self.remember && !self.is_running() => {
                            self.pairing_recovery = true;
                            self.notice = "Loading the saved pairing ended unexpectedly. Retry or use a temporary pairing.".into();
                        }
                        CredentialJob::Store if service_current && self.enabled => {
                            self.notice = "Saving the pairing ended unexpectedly.".into();
                        }
                        CredentialJob::Clear => {
                            self.notice = "Removing the saved pairing ended unexpectedly.".into();
                        }
                        CredentialJob::LoadTunnel | CredentialJob::StoreTunnel if remote_current && self.enabled && self.remote_enabled => {
                            self.tunnel_status = "The OpenAI runtime key operation ended unexpectedly.".into();
                        }
                        CredentialJob::LoadOAuthBridge if service_current && oauth_current && self.enabled && self.oauth_bridge_enabled => {
                            self.oauth_recovery = true;
                            self.oauth_bridge_status = "The OAuth secret operation ended unexpectedly.".into();
                        }
                        CredentialJob::StoreOAuthBridge if oauth_current => {
                            self.oauth_bridge_status = "The OAuth secret operation ended unexpectedly.".into();
                        }
                        CredentialJob::ClearOAuthBridge => {
                            self.oauth_bridge_status = "Removing the saved OAuth secret ended unexpectedly.".into();
                        }
                        _ => {}
                    }
                    self.run_pending_clear_jobs();
                }
            }
        }

        let mut next_wake = None;
        if self.tunnel.is_some() && !self.is_running() {
            self.stop_remote();
            self.tunnel_status = "The local MCP server is not running.".into();
        }
        if let Some(tunnel) = &mut self.tunnel {
            let polled = tunnel.poll_at(now);
            next_wake = polled.next_wake;
            match polled.state {
                crate::mcp_tunnel::State::Starting => {
                    self.tunnel_status = "Tunnel process is running; checking local readiness (/readyz)…".into();
                }
                crate::mcp_tunnel::State::LocalReady => {
                    self.tunnel_status =
                        "Tunnel process is running and local readiness (/readyz) succeeded. This does not confirm external AI access.".into();
                }
                crate::mcp_tunnel::State::Delayed(message) => self.tunnel_status = message,
                crate::mcp_tunnel::State::Unhealthy(message) => self.tunnel_status = message,
                crate::mcp_tunnel::State::Stopped(error) => {
                    self.tunnel = None;
                    self.tunnel_status = error;
                    next_wake = None;
                }
            }
        }

        if let Some(at) = self.oauth_restart_at {
            if now >= at {
                self.oauth_restart_at = None;
                self.start_oauth_bridge();
            } else {
                next_wake = combine_wake(next_wake, Some(at - now));
            }
        }
        if self.oauth_bridge.is_some() && !self.is_running() {
            self.stop_oauth_bridge();
            self.oauth_bridge_status = "The local MCP server is not running.".into();
        }
        if let Some(bridge) = &mut self.oauth_bridge {
            let polled = bridge.poll_at(now);
            let bridge_wake = match polled.state {
                crate::mcp_oauth_bridge::State::Starting => {
                    self.oauth_bridge_status = format!("OAuth bridge is starting on 127.0.0.1:{}…", self.oauth_bridge_port);
                    polled.next_wake
                }
                crate::mcp_oauth_bridge::State::LocalReady => {
                    self.oauth_bridge_status = format!(
                        "OAuth bridge is listening on 127.0.0.1:{} for this session. Local OAuth metadata matched; external AI access is not verified.",
                        self.oauth_bridge_port
                    );
                    polled.next_wake
                }
                crate::mcp_oauth_bridge::State::Delayed(message)
                | crate::mcp_oauth_bridge::State::Unhealthy(message)
                | crate::mcp_oauth_bridge::State::PortConflict(message) => {
                    self.oauth_bridge_status = message;
                    polled.next_wake
                }
                crate::mcp_oauth_bridge::State::Stopped(error) => {
                    self.oauth_bridge = None;
                    self.oauth_bridge_status = error;
                    None
                }
            };
            next_wake = combine_wake(next_wake, bridge_wake);
        }

        if let Some(pending) = &self.check {
            match pending.rx.try_recv() {
                Ok(result) => {
                    let check_gen = pending.service_gen;
                    self.check = None;
                    if check_gen == self.service_generation && self.is_running() {
                        self.notice = result.err().unwrap_or_else(|| {
                            "Local check succeeded (initialize, tools/list, and inspect_drawing on 127.0.0.1). This does not verify external AI connectivity."
                                .into()
                        });
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let check_gen = pending.service_gen;
                    self.check = None;
                    if check_gen == self.service_generation && self.is_running() {
                        self.notice = "Local connection check ended unexpectedly.".into();
                    }
                }
            }
        }

        if persist && let Some(storage) = storage {
            self.save(storage);
            storage.flush();
        }
        next_wake
    }

    fn run_pending_clear_jobs(&mut self) {
        if self.credential_job.is_some() {
            return;
        }
        if self.clear_pairing_pending {
            self.clear_pairing_pending = false;
            let _ = self.start_credential_job(CredentialJob::Clear, Action::Clear);
        } else if self.clear_oauth_secret_pending {
            self.clear_oauth_secret_pending = false;
            let _ = self.start_credential_job(CredentialJob::ClearOAuthBridge, Action::Clear);
        }
    }

    fn start_remote(&mut self) {
        if !self.remote_enabled || self.tunnel.is_some() {
            return;
        }
        if !self.is_running() {
            self.tunnel_status = "Start the local MCP server before connecting the remote tunnel.".into();
            self.start();
            return;
        }
        if !crate::mcp_tunnel::valid_tunnel_id(&self.tunnel_id) {
            self.tunnel_status = "Enter a valid OpenAI tunnel ID.".into();
            return;
        }
        if !self.remote_api_key.is_empty() {
            self.start_remote_with_key();
        } else if self.remember_remote_key {
            if self.start_credential_job(CredentialJob::LoadTunnel, Action::Lookup) {
                self.tunnel_status = "Loading the saved OpenAI runtime key…".into();
            }
        } else {
            self.tunnel_status = "Enter a runtime key or save one in Secret Service.".into();
        }
    }

    fn start_remote_with_key(&mut self) {
        if self.tunnel.is_some() || !self.remote_enabled {
            return;
        }
        let Some(gateway) = self.gateway.as_ref().filter(|gateway| gateway.is_running()) else {
            self.tunnel_status = "The local MCP server is not running.".into();
            return;
        };
        self.remote_generation = self.remote_generation.wrapping_add(1);
        match crate::mcp_tunnel::TunnelProcess::start(
            &self.tunnel_id,
            &self.remote_api_key,
            gateway.port(),
            gateway.token(),
            Arc::clone(&self.backend.wake),
        ) {
            Ok(tunnel) => {
                self.tunnel = Some(tunnel);
                self.tunnel_status = "Tunnel process is running; checking local readiness (/readyz)…".into();
            }
            Err(error) => self.tunnel_status = error,
        }
    }

    fn stop_remote(&mut self) {
        self.remote_generation = self.remote_generation.wrapping_add(1);
        self.tunnel = None;
        if self.remote_enabled {
            self.tunnel_status = "Remote tunnel stopped.".into();
        }
    }

    fn start_oauth_bridge(&mut self) {
        if !self.oauth_bridge_enabled || self.oauth_bridge.is_some() {
            return;
        }
        if !self.is_running() {
            self.oauth_bridge_status = "Start the local MCP server before starting the OAuth bridge.".into();
            self.start();
            return;
        }
        if self.oauth_client_id.trim().is_empty() {
            self.oauth_bridge_status = "Enter the GitHub OAuth client ID.".into();
            return;
        }
        if !crate::mcp_oauth_bridge::valid_public_url(&self.oauth_public_url) {
            self.oauth_bridge_status = "Enter a valid HTTPS public URL for the OAuth bridge.".into();
            return;
        }
        if !crate::mcp_oauth_bridge::valid_allowed_user(&self.oauth_allowed_user) {
            self.oauth_bridge_status = "Enter a valid GitHub login for OAuth access.".into();
            return;
        }
        if !self.oauth_client_secret.is_empty() {
            self.start_oauth_bridge_with_secret();
        } else if self.remember_oauth_secret {
            if self.start_credential_job(CredentialJob::LoadOAuthBridge, Action::Lookup) {
                self.oauth_bridge_status = "Loading saved OAuth secret from Secret Service…".into();
            } else {
                self.oauth_recovery = true;
            }
        } else {
            self.oauth_bridge_status = "Enter the GitHub OAuth client secret or save it in Secret Service.".into();
        }
    }

    fn start_oauth_bridge_with_secret(&mut self) {
        if self.oauth_bridge.is_some() || !self.oauth_bridge_enabled {
            return;
        }
        let Some(gateway) = self.gateway.as_ref().filter(|gateway| gateway.is_running()) else {
            self.oauth_bridge_status = "The local MCP server is not running.".into();
            return;
        };
        if let Some(dir) = &self.oauth_state_dir
            && let Err(error) = crate::mcp_state::ensure_oauth_state_dir(dir)
        {
            self.oauth_bridge_status = error;
            return;
        }
        let config = crate::mcp_oauth_bridge::BridgeConfig {
            mcp_port: gateway.port(),
            pairing_token: gateway.token().to_string(),
            listen_port: self.oauth_bridge_port,
            public_url: self.oauth_public_url.trim().to_owned(),
            allowed_user: self.oauth_allowed_user.trim().to_owned(),
            client_id: self.oauth_client_id.trim().to_owned(),
            client_secret: self.oauth_client_secret.clone(),
            oauth_state_dir: self.oauth_state_dir.as_ref().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default(),
            adopt_legacy_key: self.oauth_adopt_legacy_key,
            extra_redirect_uris: self.oauth_extra_redirects.clone(),
        };
        self.oauth_generation = self.oauth_generation.wrapping_add(1);
        let result = {
            #[cfg(test)]
            {
                if let (Some(py), Some(script)) = (&self.oauth_python_override, &self.oauth_script_override) {
                    crate::mcp_oauth_bridge::OAuthBridgeProcess::start_with(config, py, script, None, Arc::clone(&self.backend.wake))
                } else {
                    crate::mcp_oauth_bridge::OAuthBridgeProcess::start(config, Arc::clone(&self.backend.wake))
                }
            }
            #[cfg(not(test))]
            {
                crate::mcp_oauth_bridge::OAuthBridgeProcess::start(config, Arc::clone(&self.backend.wake))
            }
        };
        match result {
            Ok(bridge) => {
                self.oauth_bridge = Some(bridge);
                self.oauth_recovery = false;
                self.oauth_bridge_status = format!("OAuth bridge is starting on 127.0.0.1:{}…", self.oauth_bridge_port);
            }
            Err(error) => {
                self.oauth_bridge_status = error;
            }
        }
    }

    /// Allow the client whose callback address (or refusal message) was pasted.
    fn allow_redirect(&mut self) {
        let Some(uri) = crate::mcp_oauth_bridge::parse_redirect_uri(&self.oauth_redirect_input) else {
            self.oauth_redirect_notice = "Paste the full callback address (https://…) or the whole error message of the client.";
            return;
        };
        if self.oauth_extra_redirects.contains(&uri) {
            self.oauth_redirect_notice = "That address is already allowed.";
            return;
        }
        if self.oauth_extra_redirects.len() >= crate::mcp_oauth_bridge::MAX_EXTRA_REDIRECTS {
            self.oauth_redirect_notice = "Remove an address before adding another.";
            return;
        }
        self.oauth_extra_redirects.push(uri);
        self.oauth_redirect_input.clear();
        self.oauth_redirect_notice = "Allowed. Connect again from the client.";
        self.apply_redirects();
    }

    fn remove_redirect(&mut self, index: usize) {
        if index < self.oauth_extra_redirects.len() {
            self.oauth_extra_redirects.remove(index);
            self.oauth_redirect_notice = "";
            self.apply_redirects();
        }
    }

    /// The bridge reads the list when it starts: restart a running one, once the old process has
    /// let go of the port.
    fn apply_redirects(&mut self) {
        if self.oauth_bridge.is_some() {
            self.stop_oauth_bridge();
            self.oauth_restart_at = Some(Instant::now() + OAUTH_RESTART_DELAY);
        }
    }

    fn stop_oauth_bridge(&mut self) {
        self.oauth_restart_at = None;
        self.oauth_generation = self.oauth_generation.wrapping_add(1);
        self.oauth_bridge = None;
        if self.oauth_bridge_enabled {
            self.oauth_bridge_status = "OAuth bridge stopped.".into();
        }
    }

    fn verify(&mut self) {
        let Some(gateway) = self.gateway.as_ref().filter(|gateway| gateway.is_running()) else { return };
        if self.check.is_some() {
            return;
        }
        let port = gateway.port();
        let token = gateway.token().to_string();
        let service_gen = self.service_generation;
        let wake = Arc::clone(&self.backend.wake);
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new().name("cadcraft-mcp-check".into()).spawn(move || {
            let _ = tx.send(probe(port, &token));
            wake();
        }) {
            Ok(_) => self.check = Some(PendingCheck { service_gen, rx }),
            Err(error) => self.notice = error.to_string(),
        }
    }

    pub(crate) fn show(&mut self, app: &mut cadcraft_ui_egui::CadApp, ctx: &egui::Context, storage: Option<&mut (dyn eframe::Storage + 'static)>) {
        if app.ui.dialog.as_deref() != Some("mcp") {
            return;
        }
        let before = self.settings_json();
        let mut open = true;
        egui::Window::new("MCP").open(&mut open).default_width(430.0).show(ctx, |ui| {
            crate::mcp_tutorial::show_welcome_banner(ui, &mut self.tutorial);
            let mut enabled = self.enabled;
            if ui.checkbox(&mut enabled, tl!("Enable local MCP")).changed() {
                self.set_enabled(enabled);
            }
            ui.add_enabled_ui(self.enabled, |ui| {
                ui.checkbox(&mut self.autostart, tl!("Start with axialCAD"));
                let running = self.is_running();
                ui.horizontal(|ui| {
                    ui.label(tl!("Port"));
                    ui.add_enabled(!running, egui::DragValue::new(&mut self.port).range(0..=u16::MAX));
                    ui.label(tl!("0 = automatic"));
                });
                if ui.checkbox(&mut self.edit, tl!("Allow drawing edits")).changed() && running {
                    self.stop();
                    self.start();
                }
                if ui.checkbox(&mut self.destructive, tl!("Allow destructive operations")).changed() && running {
                    self.stop();
                    self.start();
                }
                ui.horizontal(|ui| {
                    let start_label = if self.pairing_recovery || !self.notice.is_empty() { tl!("Retry") } else { tl!("Start") };
                    if ui.add_enabled(!running && self.credential_job.is_none(), egui::Button::new(start_label)).clicked() {
                        self.start();
                    }
                    if ui.add_enabled(running, egui::Button::new(tl!("Stop"))).clicked() {
                        self.stop();
                    }
                    if ui.add_enabled(running && self.credential_job.is_none(), egui::Button::new(tl!("Restart"))).clicked() {
                        self.stop();
                        self.start();
                    }
                    if ui.add_enabled(self.can_revoke(), egui::Button::new(tl!("Revoke pairing"))).clicked() {
                        self.revoke_pairing();
                    }
                });
                if !running && self.pairing_recovery && self.remember && self.credential_job.is_none()
                    && ui.button(tl!("Use temporary pairing")).clicked()
                {
                    self.use_temporary_pairing();
                }
                if !running {
                    let status = if self.credential_job.as_ref().is_some_and(|job| job.kind == CredentialJob::Load) {
                        tl!("Loading saved pairing from Secret Service…")
                    } else {
                        tl!("Local server is not running")
                    };
                    ui.label(status);
                }
            });
            if let Some(gateway) = &self.gateway {
                let url = format!("http://127.0.0.1:{}/mcp", gateway.port());
                ui.label(if gateway.is_running() { tl!("Local server running") } else { tl!("The server has stopped") });
                ui.label(tf!("Active requests · {count}", count = gateway.active_requests()));
                ui.monospace(&url);
                let mut verify = false;
                ui.horizontal(|ui| {
                    if ui.button(tl!("Copy URL")).clicked() {
                        ctx.copy_text(url);
                    }
                    if ui.button(tl!("Copy pairing key")).clicked() {
                        ctx.copy_text(gateway.token().to_string());
                    }
                    if ui.add_enabled(self.check.is_none(), egui::Button::new(tl!("Test local connection"))).clicked() {
                        verify = true;
                    }
                });
                if verify {
                    self.verify();
                }
            }
            if !self.remember && self.secret_service && self.credential_job.is_none()
                && let Some(gateway) = &self.gateway
                && ui.button(tl!("Save pairing in Secret Service")).clicked()
            {
                let _ = self.start_credential_job(CredentialJob::Store, Action::Store(gateway.token().to_string()));
            }
            if self.remember {
                ui.label(tl!("Pairing is stored in Secret Service."));
            }
            ui.separator();
            if let Some(rx) = self.pending_export_folder.take() {
                match rx.try_recv() {
                    Ok(Some(path)) => {
                        self.export_directory = path.clone();
                        if let Ok(mut state) = self.backend.export_directory.lock() {
                            state.selected = Some(PathBuf::from(path));
                        }
                    }
                    Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        self.pending_export_folder = Some(rx);
                    }
                }
            }
            let export_location = self
                .backend
                .export_directory
                .lock()
                .ok()
                .map(|state| (state.requested_path().map(|path| path.to_string_lossy().into_owned()), state.is_default()))
                .unwrap_or((None, false));
            let open_folder_path = export_location.0.clone();
            ui.horizontal(|ui| {
                ui.label(tl!("STL export folder"));
                if ui.button(tl!("Change folder")).clicked() && self.pending_export_folder.is_none() {
                    let title = tl!("Choose STL export folder").to_owned();
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let picked = rfd::FileDialog::new().set_title(title).pick_folder().map(|p| p.to_string_lossy().into_owned());
                        let _ = tx.send(picked);
                    });
                    self.pending_export_folder = Some(rx);
                }
                if ui.add_enabled(open_folder_path.is_some(), egui::Button::new(tl!("Open folder"))).clicked()
                    && let Some(path) = open_folder_path.as_deref()
                    && let Err(error) = open_folder(Path::new(path))
                {
                    self.notice = error;
                }
                if ui.button(tl!("Use default folder")).clicked() {
                    self.export_directory.clear();
                    if let Ok(mut state) = self.backend.export_directory.lock() {
                        state.selected = None;
                    }
                    if self.edit && self.is_running()
                        && let Err(error) = self.prepare_export_directory()
                    {
                        self.notice = error;
                    }
                }
            });
            match export_location.0 {
                Some(path) if export_location.1 => {
                    ui.label(tl!("Default STL export folder"));
                    ui.monospace(path);
                }
                Some(path) => {
                    ui.label(tl!("Chosen STL export folder"));
                    ui.monospace(path);
                }
                None => {
                    ui.label(tl!("STL export folder is unavailable."));
                }
            }
            ui.separator();
            ui.collapsing(tl!("Remote access · ChatGPT"), |ui| {
                let mut remote_enabled = self.remote_enabled;
                if ui.checkbox(&mut remote_enabled, tl!("Enable OpenAI Secure MCP Tunnel")).changed() {
                    self.set_remote_enabled(remote_enabled);
                }
                ui.label(tl!("Remote access stays off until you enable it. The tunnel makes an outbound connection; it does not publish axialCAD ports."));
                ui.horizontal(|ui| {
                    ui.label(tl!("OpenAI tunnel ID"));
                    if ui.text_edit_singleline(&mut self.tunnel_id).changed() {
                        self.remote_generation = self.remote_generation.wrapping_add(1);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tl!("Runtime API key"));
                    ui.add(egui::TextEdit::singleline(&mut self.remote_api_key).password(true));
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.secret_service && !self.remote_api_key.is_empty() && self.credential_job.is_none(), egui::Button::new(tl!("Save key securely")))
                        .clicked()
                    {
                        let _ = self.start_credential_job(CredentialJob::StoreTunnel, Action::Store(self.remote_api_key.clone()));
                    }
                    if ui
                        .add_enabled(self.remote_enabled && self.tunnel.is_none() && self.credential_job.is_none(), egui::Button::new(tl!("Start remote tunnel")))
                        .clicked()
                    {
                        self.start_remote();
                    }
                    if ui.add_enabled(self.tunnel.is_some(), egui::Button::new(tl!("Stop remote tunnel"))).clicked() {
                        self.stop_remote();
                    }
                });
                if !self.secret_service {
                    ui.label(tl!("Secret Service is unavailable. The key can be used for this session only and will not be saved to a file."));
                }
                ui.label(i18n::t(&self.tunnel_status));
                ui.hyperlink_to(tl!("Open OpenAI tunnel settings"), "https://platform.openai.com/settings/organization/tunnels");
                ui.hyperlink_to(tl!("Download the official tunnel client"), crate::mcp_tunnel::release_url());
                if self.remote_enabled || self.guide {
                    ui.label(tl!("Setup: create or select a tunnel and a runtime key with Tunnels Read and Use access. Enter both here, then start the tunnel."));
                    ui.label(tl!("In ChatGPT, add a custom MCP server, choose Connection: Tunnel, select the same tunnel and choose No authentication. The tunnel client forwards axialCAD's local pairing header."));
                    ui.label(tl!("OpenAI workspace access controls govern who can use that tunnel. axialCAD stays on loopback; the old OAuth bridge is not changed."));
                }
            });
            ui.collapsing(tl!("Remote access · OAuth bridge (127.0.0.1)"), |ui| {
                let mut oauth_enabled = self.oauth_bridge_enabled;
                if ui.checkbox(&mut oauth_enabled, tl!("Enable local OAuth bridge")).changed() {
                    self.set_oauth_bridge_enabled(oauth_enabled);
                }
                ui.label(tl!("Starts only after you enable it. Forwards external OAuth requests to the active local MCP endpoint using a fresh session pairing key."));
                let bridge_running = self.oauth_bridge.is_some();
                ui.horizontal(|ui| {
                    ui.label(tl!("Bridge port"));
                    ui.add_enabled(!bridge_running, egui::DragValue::new(&mut self.oauth_bridge_port).range(1..=u16::MAX));
                });
                ui.horizontal(|ui| {
                    ui.label(tl!("Public OAuth URL"));
                    if ui.add_enabled(!bridge_running, egui::TextEdit::singleline(&mut self.oauth_public_url)).changed() {
                        self.oauth_generation = self.oauth_generation.wrapping_add(1);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tl!("Allowed GitHub user"));
                    if ui.add_enabled(!bridge_running, egui::TextEdit::singleline(&mut self.oauth_allowed_user)).changed() {
                        self.oauth_generation = self.oauth_generation.wrapping_add(1);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tl!("GitHub OAuth client ID"));
                    if ui.add_enabled(!bridge_running, egui::TextEdit::singleline(&mut self.oauth_client_id)).changed() {
                        self.oauth_generation = self.oauth_generation.wrapping_add(1);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tl!("GitHub OAuth client secret"));
                    ui.add(egui::TextEdit::singleline(&mut self.oauth_client_secret).password(true));
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.secret_service && !self.oauth_client_secret.is_empty() && self.credential_job.is_none(),
                            egui::Button::new(tl!("Save OAuth secret")),
                        )
                        .clicked()
                    {
                        let _ = self.start_credential_job(CredentialJob::StoreOAuthBridge, Action::Store(self.oauth_client_secret.clone()));
                    }
                    let start_oauth_label = if self.oauth_recovery { tl!("Retry") } else { tl!("Start OAuth bridge") };
                    if ui
                        .add_enabled(self.oauth_bridge_enabled && !bridge_running && self.credential_job.is_none(), egui::Button::new(start_oauth_label))
                        .clicked()
                    {
                        self.oauth_recovery = false;
                        self.start_oauth_bridge();
                    }
                    if ui.add_enabled(bridge_running, egui::Button::new(tl!("Stop OAuth bridge"))).clicked() {
                        self.stop_oauth_bridge();
                    }
                    if ui
                        .add_enabled(self.remember_oauth_secret || !self.oauth_client_secret.is_empty(), egui::Button::new(tl!("Clear saved OAuth secret")))
                        .clicked()
                    {
                        self.clear_oauth_secret();
                    }
                });
                if self.remember_oauth_secret {
                    ui.label(tl!("GitHub OAuth secret is stored in Secret Service."));
                } else if !self.secret_service {
                    ui.label(tl!("Secret Service is unavailable. The OAuth secret is kept for this session only and will not be saved to a file."));
                }
                ui.label(i18n::t(&self.oauth_bridge_status));
                ui.separator();
                ui.label(tl!("Other AI clients"));
                ui.label(tl!("ChatGPT, Claude, Mistral and Perplexity are already allowed. To add another one, paste its callback address or the error it shows when connecting."));
                let mut add = false;
                ui.horizontal(|ui| {
                    let field = ui.add(egui::TextEdit::singleline(&mut self.oauth_redirect_input).hint_text("https://…"));
                    add = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    add |= ui.add_enabled(!self.oauth_redirect_input.trim().is_empty(), egui::Button::new(tl!("Allow client"))).clicked();
                });
                if add {
                    self.allow_redirect();
                }
                let mut remove = None;
                for (index, uri) in self.oauth_extra_redirects.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(tl!("Remove")).clicked() {
                            remove = Some(index);
                        }
                        ui.monospace(uri);
                    });
                }
                if let Some(index) = remove {
                    self.remove_redirect(index);
                }
                if !self.oauth_redirect_notice.is_empty() {
                    ui.label(i18n::t(self.oauth_redirect_notice));
                }
            });
            if !self.notice.is_empty() {
                ui.label(i18n::t(&self.notice));
            }
            ui.collapsing(tl!("Tools and commands"), |ui| {
                ui.label(TOOLS.join(", "));
                for rule in local_policy::command_rules()
                    .into_iter()
                    .flatten()
                    .filter(|rule| local_policy::allowed_with(self.edit, self.destructive, &rule.command))
                {
                    ui.monospace(&rule.command);
                }
            });
            ui.horizontal(|ui| {
                if ui.button(if self.guide { tl!("Close setup guide") } else { tl!("Setup guide") }).clicked() {
                    self.guide = !self.guide;
                }
                if ui.button(tl!("Connection tutorial")).clicked() {
                    self.tutorial.reopen();
                }
            });
            if self.guide {
                ui.label(tl!("MCP lets a compatible client inspect the drawing. Enable editing only for clients you trust."));
                ui.label(tl!("Enable the local server to start it. In your client, choose Streamable HTTP, paste the URL and set Authorization: Bearer with the copied key."));
                ui.label(tl!("Select Test local connection to verify loopback responses. Revoke pairing stops the server and invalidates the key. To keep the pairing across restarts, save the key in Secret Service when available."));
                ui.label(tl!("Cloud services need an HTTPS endpoint with remote authentication. This server listens on this computer only."));
            }
        });
        let tutorial_info = crate::mcp_tutorial::TutorialContext {
            running: self.is_running(),
            port: self.gateway.as_ref().map_or(self.port, NativeGateway::port),
            token: self.gateway.as_ref().map(NativeGateway::token),
            edit: self.edit,
            destructive: self.destructive,
            check_in_flight: self.check.is_some(),
            notice: &self.notice,
        };
        let tutorial_actions = crate::mcp_tutorial::show_tutorial_window(ctx, &mut self.tutorial, &tutorial_info);
        if tutorial_actions.verify_local {
            self.verify();
        }
        if !open {
            app.ui.dialog = None;
        }
        if before != self.settings_json()
            && let Some(storage) = storage
        {
            self.save(storage);
            storage.flush();
        }
    }
}

fn combine_wake(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

#[derive(Clone)]
struct LocalBackend {
    tx: SyncSender<ControlRequest>,
    wake: ControlWake,
    edit: bool,
    destructive: bool,
    export_directory: Arc<Mutex<ExportDirectory>>,
    /// Serializes filename selection and export so concurrent MCP calls cannot choose one path.
    stl_export_lock: Arc<Mutex<()>>,
    /// Set only on the internal clone while the dispatch already holds `stl_export_lock`.
    stl_export_lock_held: bool,
    permission: Arc<AtomicBool>,
    /// `operationId` of the write this copy is carrying out.
    operation: Option<String>,
    outcomes: Arc<Mutex<HashMap<String, Outcome>>>,
}

/// What became of a write, by `operationId`.
enum Outcome {
    /// Sent, and its caller is still waiting for it.
    Waiting,
    /// It outlived the caller's wait and had not finished when last asked.
    Running(PendingReply),
    Finished(Value),
}

/// The `operation_status` answer for `id`. It never waits, nor asks the window for anything.
fn operation_status(outcomes: &Mutex<HashMap<String, Outcome>>, id: &str) -> Value {
    let Ok(mut outcomes) = outcomes.lock() else { return json!({"status": "unknown"}) };
    let Some(outcome) = outcomes.get_mut(id) else { return json!({"status": "unknown"}) };
    if let Outcome::Running(pending) = outcome {
        match pending.late() {
            Some(reply) => *outcome = Outcome::Finished(reply),
            None => return json!({"status": "running"}),
        }
    }
    match outcome {
        Outcome::Finished(reply) if reply["ok"] == true => json!({"status": "done", "result": reply["result"]}),
        Outcome::Finished(reply) => json!({"status": "failed", "error": reply["error"], "state": reply["state"]}),
        Outcome::Waiting | Outcome::Running(_) => json!({"status": "running"}),
    }
}

impl LocalBackend {
    /// Remember what has become of the write this copy carries out, if it is one.
    fn record(&self, outcome: Outcome) {
        if let Some(id) = &self.operation
            && let Ok(mut outcomes) = self.outcomes.lock()
            && (outcomes.len() < MAX_OUTCOMES || outcomes.contains_key(id))
        {
            outcomes.insert(id.clone(), outcome);
        }
    }
}

impl Backend for LocalBackend {
    fn call(&mut self, method: &str, mut params: Value) -> Result<Value, String> {
        let is_stl_export = method == "engine.execute" && params.get("command").and_then(Value::as_str).and_then(print_format).is_some();
        let _stl_export_guard = if is_stl_export && !self.stl_export_lock_held {
            Some(self.stl_export_lock.lock().map_err(|_| "STL export lock unavailable".to_string())?)
        } else {
            None
        };
        if !self.permission.load(Ordering::Acquire) {
            return Err("MCP access revoked".into());
        }
        match method {
            "drawing.inspect" | "engine.commands" | "ui.inspect" | "ui.render" | "ui.screenshot" => {}
            "engine.execute" => {
                let command = params.get("command").and_then(Value::as_str).ok_or("Missing command")?;
                if let Some(extension) = print_format(command) {
                    if !self.edit {
                        return Err("Drawing edits must be enabled before exporting a file".into());
                    }
                    // MCP always uses create-only publication, even if a client supplies false.
                    if let Some(object) = params.get_mut("params").and_then(Value::as_object_mut) {
                        object.insert("no_overwrite".into(), Value::Bool(true));
                    }
                    validate_safe_export_path(&params["params"], extension, &self.export_directory, self.edit)?;
                } else if !matches!(command, "entities" | "texts") {
                    local_policy::validate_with(self.edit, self.destructive, command, &params["params"])?;
                }
            }
            _ => return Err("Method is outside the desktop MCP policy".into()),
        }
        let measuring = params["command"] == "query.metrics";
        let (request, pending) = ControlRequest::new(method, params);
        // Known before it is sent: it can be asked about while this call still waits.
        self.record(Outcome::Waiting);
        if self.tx.try_send(request.with_permission(Arc::clone(&self.permission))).is_err() {
            self.record(Outcome::Finished(json!({"ok": false, "error": "Desktop control queue unavailable", "state": "not-run"})));
            return Err("Desktop control queue unavailable".into());
        }
        (self.wake)();
        let (reply, running) = pending.wait_or_keep(Duration::from_secs(60));
        let mut hint = String::new();
        match running {
            Some(pending) => {
                if let Some(id) = &self.operation {
                    hint = format!("; it may still be running: ask operation_status (or execute operation.status) with operationId {id}");
                } else if measuring {
                    hint = "; it keeps calculating and the result is kept: ask again".into();
                }
                self.record(Outcome::Running(pending));
            }
            None => self.record(Outcome::Finished(reply.clone())),
        }
        if reply["ok"] != true {
            return Err(format!(
                "{} ({}){hint}",
                reply["error"].as_str().unwrap_or("Control request failed"),
                reply["state"].as_str().unwrap_or("error")
            ));
        }
        let mut result = reply["result"].clone();
        if method == "engine.commands"
            && let Some(commands) = result.as_array_mut()
        {
            commands.retain(|c| c["id"].as_str().is_some_and(|id| local_policy::allowed_with(self.edit, self.destructive, id)));
        }
        Ok(result)
    }

    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "Built-in desktop loopback".into()
    }
}

#[derive(Clone, Debug, Default)]
struct ExportDirectory {
    /// The folder chosen by the user. `None` means the computed default.
    selected: Option<PathBuf>,
    /// Computed at startup; it is never persisted as a manual choice.
    default: Option<PathBuf>,
}

impl ExportDirectory {
    fn is_default(&self) -> bool {
        self.selected.is_none()
    }

    fn requested_path(&self) -> Option<&Path> {
        self.selected.as_deref().or(self.default.as_deref())
    }
}

fn default_export_directory() -> Option<PathBuf> {
    let documents = system_documents_dir();
    let data = axialcad_data_dir();
    default_export_directory_from(documents.as_deref(), data.as_deref())
}

/// The application data directory is the fallback when the system documents
/// directory is unavailable. Honor explicit profile overrides as well.
fn axialcad_data_dir() -> Option<PathBuf> {
    for name in ["AXIALCAD_CONFIG_DIR", "CADCRAFT_CONFIG_DIR"] {
        if let Some(path) = std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from) {
            return Some(path);
        }
    }
    eframe::storage_dir(crate::APP_ID).or_else(crate::config_dir)
}

fn default_export_directory_from(documents: Option<&Path>, data: Option<&Path>) -> Option<PathBuf> {
    let base = documents.filter(|path| path.is_dir()).or(data)?;
    let base = if base.is_absolute() { base.to_path_buf() } else { std::env::current_dir().ok()?.join(base) };
    Some(base.join(DEFAULT_EXPORT_FOLDER))
}

#[cfg(target_os = "windows")]
fn system_documents_dir() -> Option<PathBuf> {
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", "[Environment]::GetFolderPath('MyDocuments')"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let path = stdout.lines().rev().find(|line| !line.trim().is_empty())?.trim();
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

#[cfg(target_os = "macos")]
fn system_documents_dir() -> Option<PathBuf> {
    let output = std::process::Command::new("osascript").args(["-e", "POSIX path of (path to documents folder)"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(stdout.trim());
    path.is_absolute().then_some(path)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn system_documents_dir() -> Option<PathBuf> {
    xdg_documents_dir()
}

/// Read the XDG documents directory without assuming a localized folder name.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn xdg_documents_dir() -> Option<PathBuf> {
    // Flatpak may expose the host documents directory through the document
    // portal instead of the sandbox's own XDG configuration.
    if let Some(path) = std::env::var_os("XDG_DOCUMENTS_DIR").filter(|value| !value.is_empty()).map(PathBuf::from)
        && path.is_absolute()
        && path.is_dir()
    {
        return Some(path);
    }
    if std::env::var_os("FLATPAK_ID").is_some() {
        let portal = PathBuf::from("/run/host/user-documents");
        if portal.is_dir() {
            return Some(portal);
        }
    }
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty()).map(PathBuf::from)?;
    if !home.is_absolute() {
        return None;
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let contents = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    xdg_documents_dir_from(&contents, &home)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn xdg_documents_dir_from(contents: &str, home: &Path) -> Option<PathBuf> {
    contents.lines().find_map(|line| {
        let line = line.trim();
        if line.starts_with('#') {
            return None;
        }
        let (key, value) = line.split_once('=')?;
        if key.trim() != "XDG_DOCUMENTS_DIR" {
            return None;
        }
        let value = parse_xdg_directory_value(value.trim())?;
        let path = expand_xdg_home(&value, home)?;
        path.is_absolute().then_some(path)
    })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn parse_xdg_directory_value(raw: &str) -> Option<String> {
    let inner = if let Some(rest) = raw.strip_prefix('"') { rest.strip_suffix('"')? } else { raw };
    let mut value = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            value.push(chars.next()?);
        } else {
            value.push(ch);
        }
    }
    Some(value)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn expand_xdg_home(value: &str, home: &Path) -> Option<PathBuf> {
    if value == "$HOME" || value == "${HOME}" {
        return Some(home.to_path_buf());
    }
    if let Some(rest) = value.strip_prefix("$HOME/").or_else(|| value.strip_prefix("${HOME}/")) {
        return Some(home.join(rest));
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn prepare_export_directory_for_state(state: &ExportDirectory, edit: bool) -> Result<(), String> {
    if !edit || !state.is_default() {
        return Ok(());
    }
    resolve_export_directory(state, true).map(|_| ())
}

/// Resolve the active folder. Only the computed default may be created; a
/// manually chosen folder is never recreated or silently replaced.
fn resolve_export_directory(state: &ExportDirectory, create_default: bool) -> Result<PathBuf, String> {
    if let Some(selected) = &state.selected {
        return resolve_chosen_export_directory(selected);
    }
    let default = state.default.as_ref().ok_or_else(|| "Cannot determine the default STL export folder".to_string())?;
    resolve_default_export_directory(default, create_default)
}

fn resolve_chosen_export_directory(path: &Path) -> Result<PathBuf, String> {
    match path.canonicalize() {
        Ok(resolved) if resolved.is_dir() => Ok(resolved),
        Ok(_) => Err(format!("STL export folder is not a directory: {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(format!("STL export folder does not exist: {}", path.display())),
        Err(error) => Err(format!("Cannot access STL export folder {}: {error}", path.display())),
    }
}

fn resolve_default_export_directory(path: &Path, create: bool) -> Result<PathBuf, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => check_default_export_directory(path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !create {
                return Err(format!("Default STL export folder does not exist: {}", path.display()));
            }
            std::fs::create_dir_all(path).map_err(|error| format!("Cannot create default STL export folder {}: {error}", path.display()))?;
            check_default_export_directory(path)?;
        }
        Err(error) => return Err(format!("Cannot inspect default STL export folder {}: {error}", path.display())),
    }
    let resolved = path.canonicalize().map_err(|error| format!("Cannot resolve default STL export folder {}: {error}", path.display()))?;
    if !resolved.is_dir() {
        return Err(format!("Default STL export folder is not a directory: {}", path.display()));
    }
    Ok(resolved)
}

fn check_default_export_directory(path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("Default STL export folder does not exist: {}", path.display())
        } else {
            format!("Cannot inspect default STL export folder {}: {error}", path.display())
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err(format!("Default STL export folder must not be a symbolic link: {}", path.display()));
    }
    if !metadata.is_dir() {
        return Err(format!("Default STL export folder is not a directory: {}", path.display()));
    }
    Ok(())
}

fn open_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!("STL export folder is unavailable: {}", path.display()));
    }
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer.exe");
        command.arg(path);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    command.spawn().map(|_| ()).map_err(|error| format!("Cannot open STL export folder {}: {error}", path.display()))
}

/// The file extension of an export command that writes a file for 3D printing.
fn print_format(command: &str) -> Option<&'static str> {
    match command {
        "export.stl" => Some("stl"),
        "export.3mf" => Some("3mf"),
        _ => None,
    }
}

/// Choose the first unused export name. `symlink_metadata` also treats dangling symlinks,
/// directories and other existing entries as occupied, so none can be replaced accidentally.
fn available_export_path(directory: &Path, name: &str, extension: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.len() > 48 || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
        return Err("STL export name must use 1–48 letters, digits, hyphens or underscores".into());
    }
    for index in 1..=MAX_STL_NAME_ATTEMPTS {
        let filename = if index == 1 { format!("{name}.{extension}") } else { format!("{name}-{index}.{extension}") };
        let candidate = directory.join(filename);
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(format!("Cannot inspect STL export destination {}: {error}", candidate.display())),
        }
    }
    Err(format!("Cannot allocate an STL filename for {name}: too many existing files"))
}

fn validate_safe_export_path(params: &Value, extension: &str, export_directory: &Mutex<ExportDirectory>, create_default: bool) -> Result<(), String> {
    let output = params.get("path").and_then(Value::as_str).ok_or("STL export path is missing")?;
    let output = Path::new(output);
    if !output.is_absolute() {
        return Err("STL export path must be inside the active export folder".into());
    }
    let state = export_directory.lock().map_err(|_| "STL export folder state unavailable")?.clone();
    let selected = resolve_export_directory(&state, create_default)?;
    let parent = output.parent().ok_or("STL export path has no parent folder")?.canonicalize().map_err(|_| "STL export folder is unavailable")?;
    if parent != selected {
        return Err("STL exports are restricted to the active export folder".into());
    }
    let filename = output.file_name().and_then(|name| name.to_str()).ok_or("STL export filename is invalid")?;
    let Some(stem) = filename.strip_suffix(extension).and_then(|rest| rest.strip_suffix('.')) else {
        return Err(format!("Export filename must end in .{extension}"));
    };
    if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
        return Err("STL export filename is invalid".into());
    }
    match std::fs::symlink_metadata(output) {
        Ok(_) => return Err(format!("STL export refuses to overwrite: {}", cadcraft_engine::FILE_EXISTS)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("Cannot inspect the STL export destination".into()),
    }
    Ok(())
}

fn dispatch(backend: &LocalBackend, operations: &Mutex<HashSet<String>>, message: Value) -> Option<Value> {
    let invalid = |error| Some(json!({"jsonrpc":"2.0","id": message["id"], "error":{"code":-32602,"message":error}}));
    if message["method"] == "tools/call" {
        let tool = message["params"]["name"].as_str().unwrap_or_default();
        let args = &message["params"]["arguments"];
        // Also through `execute`, for clients still holding a tool list without `operation_status`.
        if tool == "execute" && args["command"] == "operation.status" {
            let Some(id) = args["params"]["operationId"].as_str() else { return invalid("params.operationId is required") };
            return Some(tool_reply(message["id"].clone(), operation_status(&backend.outcomes, id), false));
        }
        if tool == "operation_status" {
            let Some(id) = args.get("operationId").and_then(Value::as_str) else { return invalid("operationId is required") };
            return Some(tool_reply(message["id"].clone(), operation_status(&backend.outcomes, id), false));
        }
        if tool == "pack_catalog" {
            let pack = args.get("pack").and_then(Value::as_str);
            if pack.is_some_and(|pack| !local_policy::PACKS.iter().any(|(_, id)| *id == pack)) {
                return invalid("Unknown command pack");
            }
            let mut catalog = match local_policy::catalog(pack, backend.edit, backend.destructive) {
                Ok(catalog) => catalog,
                Err(error) => return invalid(error),
            };
            if let Some(commands) = catalog["commands"].as_array_mut() {
                commands.retain(|entry| entry["command"].as_str().is_some_and(|id| cadcraft_engine::find_command(id).is_some()));
            }
            return Some(tool_reply(message["id"].clone(), catalog, false));
        }
        if let Some(extension @ ("stl" | "3mf")) = tool.strip_prefix("export_") {
            let Some(values) = args.as_object() else { return invalid("Export arguments must be an object") };
            const OPTIONS: [&str; 6] = ["tolerance_mm", "quality", "mode", "drop_to_bed", "dry_run", "unit"];
            if values.keys().any(|key| !matches!(key.as_str(), "handles" | "name" | "operationId") && !OPTIONS.contains(&key.as_str())) {
                return invalid("Parameters outside the export tool contract");
            }
            if !backend.edit {
                return invalid("Drawing edits must be enabled before STL export");
            }
            let Some(handles) = args.get("handles").and_then(Value::as_array).filter(|handles| !handles.is_empty() && handles.len() <= 4096) else {
                return invalid("STL export needs between 1 and 4096 solid handles");
            };
            if handles.iter().any(|handle| {
                handle.as_str().is_none_or(|value| value.is_empty() || value.len() > 16 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            }) {
                return invalid("STL export handles must be hexadecimal entity handles");
            }
            let name = args.get("name").and_then(Value::as_str).unwrap_or("axialcad");
            if name.is_empty() || name.len() > 48 || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
                return invalid("STL export name must use 1–48 letters, digits, hyphens or underscores");
            }
            if args.get("tolerance_mm").is_some_and(|v| !v.as_f64().is_some_and(|t| (0.01..=1.0).contains(&t))) {
                return invalid("Export tolerance must be between 0.01 and 1 mm");
            }
            let one_of = |key: &str, allowed: [&str; 3]| args.get(key).is_none_or(|v| v.as_str().is_some_and(|v| allowed.contains(&v)));
            if !one_of("quality", ["draft", "normal", "fine"]) || !one_of("mode", ["together", "merge", "separate"]) {
                return invalid("`quality` must be draft, normal or fine; `mode` together, merge or separate");
            }
            if args.get("unit").is_some_and(|v| !v.as_str().is_some_and(|v| ["mm", "cm", "m", "in", "ft"].contains(&v))) {
                return invalid("`unit` must be mm, cm, m, in or ft");
            }
            if ["drop_to_bed", "dry_run"].iter().any(|key| args.get(key).is_some_and(|v| !v.is_boolean())) {
                return invalid("`drop_to_bed` and `dry_run` must be true or false");
            }
            if let Err(error) = claim_operation(operations, args.get("operationId").and_then(Value::as_str)) {
                return invalid(error);
            }
            let _stl_export_guard = match backend.stl_export_lock.lock() {
                Ok(guard) => guard,
                Err(_) => return invalid("STL export lock unavailable"),
            };
            let state = match backend.export_directory.lock() {
                Ok(state) => state.clone(),
                Err(_) => return invalid("STL export folder state unavailable"),
            };
            let directory = match resolve_export_directory(&state, true) {
                Ok(directory) => directory,
                Err(error) => return invalid(error.as_str()),
            };
            let mut call_backend = backend.clone();
            call_backend.stl_export_lock_held = true;
            call_backend.operation = args.get("operationId").and_then(Value::as_str).map(str::to_owned);
            // Something outside axialCAD can take the name between choosing and writing it: the
            // write refuses, and the next free name is tried.
            let mut taken = 0;
            return Some(loop {
                let output = match available_export_path(&directory, name, extension) {
                    Ok(output) => output,
                    Err(error) => return invalid(error.as_str()),
                };
                let output_path = output.to_string_lossy().into_owned();
                // The drawing's own units apply unless `unit` says otherwise; the file is in millimetres.
                let mut params = json!({"handles":handles, "path":output_path.clone(), "save_units":false});
                if let Some(object) = params.as_object_mut() {
                    for key in OPTIONS {
                        if let Some(value) = args.get(key) {
                            object.insert(key.into(), value.clone());
                        }
                    }
                }
                match call_backend.call("engine.execute", json!({"command":format!("export.{extension}"),"params":params})) {
                    Ok(mut result) => {
                        // A dry run writes nothing, and a separate export names its own files.
                        if let Some(object) = result.as_object_mut()
                            && object.get("dry_run") != Some(&Value::Bool(true))
                            && !object.contains_key("files")
                        {
                            object.insert("path".into(), json!(output_path));
                        }
                        break tool_reply(message["id"].clone(), result, false);
                    }
                    Err(error) if error.contains(cadcraft_engine::FILE_EXISTS) && taken < MAX_STL_NAME_RACES => taken += 1,
                    Err(error) => break tool_reply(message["id"].clone(), json!({"error":error}), true),
                }
            });
        }
        if let Some(pack) = pack_for_tool(tool) {
            let command = args.get("command").and_then(Value::as_str).unwrap_or_default();
            let empty_params = Value::Null;
            let params = args.get("params").unwrap_or(&empty_params);
            if let Err(error) = local_policy::validate_with(backend.edit, backend.destructive, command, params) {
                return invalid(error);
            }
            if operation_needed(command)
                && let Err(error) = claim_operation(operations, args.get("operationId").and_then(Value::as_str))
            {
                return invalid(error);
            }
            if local_policy::command_rules().ok().is_none_or(|rules| !rules.iter().any(|rule| rule.pack == pack && rule.command == command)) {
                return invalid("Command is outside this pack");
            }
            let mut call_backend = backend.clone();
            call_backend.operation = operation_needed(command).then(|| args.get("operationId").and_then(Value::as_str).map(str::to_owned)).flatten();
            return Some(match call_backend.call("engine.execute", json!({"command":command,"params":params})) {
                Ok(result) => tool_reply(message["id"].clone(), result, false),
                Err(error) => tool_reply(message["id"].clone(), json!({"error":error}), true),
            });
        }
        if !TOOLS.contains(&tool) {
            return invalid("Tool is outside the desktop MCP policy");
        }
        if matches!(tool, "render" | "screenshot") && args.get("path").is_some_and(|path| !path.is_null()) {
            return invalid("File paths are not available through desktop MCP");
        }
        if tool == "execute" {
            let command = args["command"].as_str().unwrap_or_default();
            if let Err(error) = local_policy::validate_with(backend.edit, backend.destructive, command, &args["params"]) {
                return invalid(error);
            }
            if operation_needed(command)
                && let Err(error) = claim_operation(operations, args["operationId"].as_str())
            {
                return invalid(error);
            }
        }
    }
    let listing = message["method"] == "tools/list";
    let mut call_backend = backend.clone();
    if message["method"] == "tools/call" && message["params"]["name"] == "execute" {
        let args = &message["params"]["arguments"];
        if args["command"].as_str().is_some_and(operation_needed) {
            call_backend.operation = args["operationId"].as_str().map(str::to_owned);
        }
    }
    let mut reply = Server::new(Box::new(call_backend)).handle(message)?;
    if listing && let Some(tools) = reply["result"]["tools"].as_array_mut() {
        tools.retain(|tool| tool["name"].as_str().is_some_and(|name| TOOLS.contains(&name)));
        for tool in tools.iter_mut().filter(|tool| matches!(tool["name"].as_str(), Some("render" | "screenshot"))) {
            if let Some(properties) = tool["inputSchema"]["properties"].as_object_mut() {
                properties.remove("path");
            }
        }
        if let Some(execute) = tools.iter_mut().find(|t| t["name"] == "execute") {
            let commands = local_policy::command_rules()
                .into_iter()
                .flatten()
                .filter(|rule| local_policy::allowed_with(backend.edit, backend.destructive, &rule.command))
                .filter(|rule| cadcraft_engine::find_command(&rule.command).is_some())
                .map(|rule| rule.command.as_str())
                .chain(["operation.status"]);
            execute["description"] = json!(
                "Execute an admitted axialCAD command by id with JSON params (see list_commands or pack_catalog for parameter docs). Mutating commands require a unique operationId (16-64 chars). Multi-operand 3D booleans in one call: union {handles:[\"A\",\"B\",\"C\"]}, intersect {handles:[...]}, subtract {from:[\"A\"], remove:[\"B\",\"C\"]}. When chaining solid booleans to build a model, pass delete_operands:true so only the result remains (the default false keeps every operand and accumulates redundant mega-solids). To export for 3D printing use the dedicated export_3mf or export_stl tools (tools/list), not the export commands. To ask how a timed-out write ended, send command operation.status with params {operationId: the one it was sent with}."
            );
            execute["inputSchema"]["properties"]["command"]["enum"] = json!(commands.collect::<Vec<_>>());
            execute["inputSchema"]["properties"]["operationId"] = json!({"type":"string","minLength":16,"maxLength":64});
        }
        for (tool_name, pack) in local_policy::PACKS {
            let commands = local_policy::command_rules()
                .into_iter()
                .flatten()
                .filter(|rule| rule.pack == *pack && local_policy::allowed_with(backend.edit, backend.destructive, &rule.command))
                .filter(|rule| cadcraft_engine::find_command(&rule.command).is_some())
                .map(|rule| rule.command.as_str())
                .collect::<Vec<_>>();
            tools.push(json!({
                "name":tool_name,
                "description":format!("Execute one reviewed {pack} command. Use pack_catalog to discover its accepted parameters and required fields. Mutating calls require a unique operationId."),
                "inputSchema":{
                    "type":"object",
                    "properties":{
                        "command":{"type":"string","enum":commands},
                        "params":{"type":"object","additionalProperties":true},
                        "operationId":{"type":"string","minLength":16,"maxLength":64}
                    },
                    "required":["command","params"]
                },
                "annotations":if *pack=="inspect" {
                    json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false})
                } else {
                    json!({"readOnlyHint":false,"destructiveHint":*pack=="modify" || *pack=="solid" || *pack=="workspace","openWorldHint":false})
                }
            }));
        }
        tools.push(json!({
            "name":"pack_catalog",
            "description":"List admitted commands in the eight reviewed packs with command-specific accepted parameters, required-field alternatives, and access level.",
            "inputSchema":{"type":"object","properties":{"pack":{"type":"string","enum":local_policy::PACKS.iter().map(|(_, pack)| *pack).collect::<Vec<_>>()}}},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }));
        tools.push(json!({
            "name":"operation_status",
            "description":"Ask how a write ended, by the operationId it was sent with: running, done (with its result), failed or unknown. Use it after a timeout instead of sending the command again.",
            "inputSchema":{"type":"object","properties":{"operationId":{"type":"string","minLength":16,"maxLength":64}},"required":["operationId"]},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }));
        // Always listed so MCP clients can discover STL export. The default
        // folder is computed by the desktop; MCP clients cannot choose it.
        let options = json!({
            "handles":{"type":"array","minItems":1,"maxItems":4096,"items":{"type":"string"}},
            "name":{"type":"string","minLength":1,"maxLength":48},
            "quality":{"type":"string","enum":["draft","normal","fine"]},
            "mode":{"type":"string","enum":["together","merge","separate"]},
            "drop_to_bed":{"type":"boolean"},
            "dry_run":{"type":"boolean"},
            "unit":{"type":"string","enum":["mm","cm","m","in","ft"],"description":"The drawing's unit, only needed when the drawing has none."},
            "tolerance_mm":{"type":"number","minimum":0.01,"maximum":1},
            "operationId":{"type":"string","minLength":16,"maxLength":64}
        });
        for (tool, format) in [("export_3mf", "3MF (preferred for 3D printing)"), ("export_stl", "STL (only for software that can't read 3MF)")] {
            tools.push(json!({
                "name":tool,
                "description":format!("Export solid handles as {format}, in millimetres, into the default axialCAD-export folder in the system documents folder, or into the folder chosen in axialCAD's MCP panel. The default is created when drawing edits are enabled and recreated if deleted; a missing chosen folder returns an error with its path. The filename is name, then name-2, name-3 and so on when those names are occupied; existing files are never overwritten, and the full created path is returned. Solids that touch or overlap need `mode`: merge (boolean union), separate (one file each, listed in `files`) or together. Parts stand on Z=0 in the file unless drop_to_bed is false. dry_run reports triangles and size and writes nothing. Requires drawing edits enabled. MCP clients cannot choose or change the folder."),
                "inputSchema":{"type":"object", "properties":options.clone(), "required":["handles","operationId"]},
                "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}
            }));
        }
    }
    Some(reply)
}

fn pack_for_tool(tool: &str) -> Option<&'static str> {
    local_policy::PACKS.iter().find_map(|(name, pack)| (*name == tool).then_some(*pack))
}

fn operation_needed(command: &str) -> bool {
    !matches!(local_policy::permission(command), Some(local_policy::Permission::Read))
}

fn claim_operation(operations: &Mutex<HashSet<String>>, operation_id: Option<&str>) -> Result<(), &'static str> {
    let nonce = operation_id
        .filter(|value| (16..=64).contains(&value.len()) && value.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_')));
    let Some(nonce) = nonce else {
        return Err(
            "Writes require a unique operationId of 16-64 ASCII letters, digits, hyphens or underscores (e.g. a long random string); short or missing IDs are rejected",
        );
    };
    let mut seen = operations.lock().map_err(|_| "Operation history unavailable")?;
    if seen.len() >= 4096 || !seen.insert(nonce.to_owned()) {
        return Err("Operation already submitted or operation history is full");
    }
    Ok(())
}

fn tool_reply(id: Value, result: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".into());
    json!({
        "jsonrpc":"2.0",
        "id":id,
        "result":{
            "content":[{"type":"text","text":text}],
            "structuredContent":result,
            "isError":is_error
        }
    })
}

fn post_local_mcp(port: u16, token: &str, body: &str) -> Result<(u16, Vec<u8>), String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|_| "Could not connect to the local MCP server.".to_string())?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|_| "Could not configure timeouts for the local MCP check.".to_string())?;
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(|_| "Could not send the local MCP check request.".to_string())?;
    let mut response = Vec::new();
    BufReader::new(stream).take(1024 * 1024).read_to_end(&mut response).map_err(|_| "Could not read the local MCP server response.".to_string())?;
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").ok_or("Incomplete local HTTP response.")?;
    let (headers, rest) = response.split_at(split);
    let status_line = std::str::from_utf8(headers).ok().and_then(|text| text.lines().next()).ok_or("Invalid local HTTP status line.")?;
    let status = status_line.split_whitespace().nth(1).and_then(|code| code.parse::<u16>().ok()).ok_or("Invalid local HTTP status code.")?;
    Ok((status, rest[4..].to_vec()))
}

fn probe(port: u16, token: &str) -> Result<(), String> {
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "axialcad-local-check", "version": env!("CARGO_PKG_VERSION")}
        }
    })
    .to_string();
    let (status, body) = post_local_mcp(port, token, &init_body)?;
    if status == 401 || status == 403 {
        return Err(format!("Local authentication failed (HTTP {status})."));
    }
    if status != 200 {
        return Err(format!("Local initialize check failed (HTTP {status})."));
    }
    let init: Value = serde_json::from_slice(&body).map_err(|_| "Invalid MCP initialize response.")?;
    if !init["result"]["protocolVersion"].as_str().is_some_and(|version| !version.is_empty()) {
        return Err("Local MCP server did not complete initialization.".into());
    }

    let initialized_body = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let (status, _) = post_local_mcp(port, token, initialized_body)?;
    if !matches!(status, 200 | 202 | 204) {
        return Err(format!("Local initialized notification failed (HTTP {status})."));
    }

    let list_body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
    let (status, body) = post_local_mcp(port, token, list_body)?;
    if status != 200 {
        return Err(format!("Local tools/list check failed (HTTP {status})."));
    }
    let listed: Value = serde_json::from_slice(&body).map_err(|_| "Invalid MCP tools/list response.")?;
    if !listed["result"]["tools"].as_array().is_some_and(|tools| !tools.is_empty()) {
        return Err("Local MCP server returned an empty tool list.".into());
    }

    let inspect_body = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect_drawing","arguments":{"entities":false}}}"#;
    let (status, body) = post_local_mcp(port, token, inspect_body)?;
    if status != 200 {
        return Err(format!("Local inspect_drawing check failed (HTTP {status})."));
    }
    let response: Value = serde_json::from_slice(&body).map_err(|_| "Invalid MCP response.")?;
    if response["result"].is_object() && response["result"]["isError"] != true {
        Ok(())
    } else {
        Err("Local server responded, but could not inspect the active drawing.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_migration_candidate_only_when_current_lacks_client_id() {
        let with_id = || json!({"oauth_client_id": "abc123", "remember_oauth_secret": true});
        let without_id = || json!({"oauth_client_id": "", "enabled": true});
        // Current config already has a client id: never migrate over it.
        assert!(Panel::migration_candidate(true, Some(with_id())).is_none());
        // No legacy config: nothing to migrate.
        assert!(Panel::migration_candidate(false, None).is_none());
        // Legacy config without a client id: nothing valuable to migrate.
        assert!(Panel::migration_candidate(false, Some(without_id())).is_none());
        // Legacy with a client id and current without one: migrate.
        let migrated = Panel::migration_candidate(false, Some(with_id())).expect("migrate");
        assert_eq!(migrated["oauth_client_id"], "abc123");
        assert_eq!(migrated["remember_oauth_secret"], true);
    }

    fn execute(command: &str, params: Value) -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"execute","arguments":{"command":command,"params":params,"operationId":"unique-operation-1"}
        }})
    }

    #[test]
    fn a_write_that_outlived_its_wait_can_be_asked_about() {
        let outcomes = Mutex::new(HashMap::new());
        let (request, pending) = ControlRequest::new("engine.execute", json!({}));
        assert!(request.begin());
        let (first, running) = pending.wait_or_keep(Duration::from_millis(1));
        assert_eq!(first["state"], "may-have-run");
        outcomes.lock().unwrap().insert("op".to_string(), Outcome::Running(running.unwrap()));
        assert_eq!(operation_status(&outcomes, "op")["status"], "running");
        request.reply.send(json!({"ok": true, "result": {"handle": "2A"}})).unwrap();
        for _ in 0..2 {
            assert_eq!(operation_status(&outcomes, "op"), json!({"status": "done", "result": {"handle": "2A"}}));
        }
        assert_eq!(operation_status(&outcomes, "other")["status"], "unknown");

        // The same answer through `execute`, which a client with an old tool list still has.
        let (tx, _rx) = mpsc::sync_channel(1);
        let backend = LocalBackend {
            tx,
            wake: Arc::new(|| {}),
            edit: false,
            destructive: false,
            export_directory: Arc::default(),
            stl_export_lock: Arc::default(),
            stl_export_lock_held: false,
            permission: Arc::new(AtomicBool::new(true)),
            operation: None,
            outcomes: Arc::new(outcomes),
        };
        let ask = execute("operation.status", json!({"operationId": "op"}));
        let reply = dispatch(&backend, &Mutex::new(HashSet::new()), ask).unwrap();
        assert_eq!(reply["result"]["structuredContent"]["status"], "done", "{reply}");
    }

    /// Process ids of the kernel helpers this test process started.
    #[cfg(target_os = "linux")]
    fn helpers() -> HashSet<u32> {
        let me = std::process::id().to_string();
        std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| {
                let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
                let Some((name, rest)) = stat.rsplit_once(") ") else { return false };
                name.ends_with("(occt-helper") && rest.split(' ').nth(1) == Some(me.as_str())
            })
            .collect()
    }

    /// The kernel helper dies in the middle of a boolean asked for over MCP.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_helper_killed_during_a_boolean_fails_it_cleanly_and_the_next_one_works() {
        use cadcraft_ui_egui::{CadApp, Services};
        let (tx, rx) = mpsc::sync_channel(8);
        let wake: ControlWake = Arc::new(|| {});
        let mut app = CadApp::new(cadcraft_engine::Session::new(), Services::default()).with_control(rx, Arc::clone(&wake));
        let plate = app.run("solid.box", json!({"origin": [0, 0, 0], "size": [800, 800, 20]})).unwrap()["handle"].clone();
        let tools: Vec<Value> = (0..200)
            .map(|i| {
                let center = [20 + 40 * (i % 20), 40 + 80 * (i / 20), -10];
                app.run("solid.cylinder", json!({"center": center, "radius": 12, "height": 40})).unwrap()["handle"].clone()
            })
            .collect();
        let backend = LocalBackend {
            tx,
            wake,
            edit: true,
            destructive: true,
            export_directory: Arc::default(),
            stl_export_lock: Arc::default(),
            stl_export_lock_held: false,
            permission: Arc::new(AtomicBool::new(true)),
            operation: None,
            outcomes: Arc::default(),
        };
        let operations = Arc::new(Mutex::new(HashSet::new()));
        let document = app.session.state().unwrap().doc.clone();
        let undo_depth = app.session.undo_depth();
        let ctx = egui::Context::default();

        let subtract = |id: &str| {
            let message = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute","arguments":{
                "command":"subtract","params":{"from":[plate],"remove":tools},"operationId":id}}});
            let (backend, operations) = (backend.clone(), Arc::clone(&operations));
            std::thread::spawn(move || dispatch(&backend, &operations, message).unwrap()["result"].clone())
        };
        let status = |id: &str| {
            let message = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"operation_status","arguments":{"operationId":id}}});
            dispatch(&backend, &operations, message).unwrap()["result"]["structuredContent"].clone()
        };

        let before = helpers();
        let first = subtract("killed-operation-0001");
        let started = Instant::now();
        let victim = loop {
            app.logic(&ctx);
            if let Some(pid) = helpers().difference(&before).next().copied() {
                break pid;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "the calculation never got its own helper");
            std::thread::sleep(Duration::from_millis(5));
        };
        // Well into the calculation, which takes seconds.
        while started.elapsed() < Duration::from_secs(1) {
            app.logic(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(status("killed-operation-0001")["status"], "running");
        assert!(!first.is_finished(), "it finished before it could be killed");
        assert!(std::process::Command::new("kill").args(["-KILL", &victim.to_string()]).status().unwrap().success());

        while !first.is_finished() {
            app.logic(&ctx);
            assert!(started.elapsed() < Duration::from_secs(30), "no answer after the helper died");
            std::thread::sleep(Duration::from_millis(5));
        }
        let reply = first.join().unwrap();
        assert_eq!(reply["isError"], true, "{reply}");
        let failed = status("killed-operation-0001");
        assert_eq!(failed["status"], "failed", "{failed}");
        assert!(failed["error"].as_str().is_some_and(|e| e.contains("occt helper")), "{failed}");
        assert!(Arc::ptr_eq(&document, &app.session.state().unwrap().doc), "the drawing was touched");
        assert_eq!(app.session.undo_depth(), undo_depth);

        let second = subtract("following-operation-02");
        let restarted = Instant::now();
        while !second.is_finished() {
            app.logic(&ctx);
            assert!(restarted.elapsed() < Duration::from_secs(60), "the next boolean never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        let reply = second.join().unwrap();
        assert_ne!(reply["isError"], true, "{reply}");
        assert_eq!(status("following-operation-02")["status"], "done");
        assert_eq!(app.session.doc().unwrap().entity_count(), 1);
    }

    #[derive(Default)]
    struct Storage(Option<String>);
    impl eframe::Storage for Storage {
        fn get_string(&self, _: &str) -> Option<String> {
            self.0.clone()
        }
        fn set_string(&mut self, _: &str, value: String) {
            self.0 = Some(value);
        }
        fn remove_string(&mut self, _: &str) {
            self.0 = None;
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn disabled_default_and_autostart_releases_port_without_persisting_secret() {
        let (tx, _rx) = mpsc::sync_channel(4);
        let wake: ControlWake = Arc::new(|| {});
        let mut storage = Storage::default();
        assert!(Panel::load(Some(&storage), tx.clone(), Arc::clone(&wake)).gateway.is_none());
        storage.0 = Some(json!({"enabled":true, "autostart":true, "port":0}).to_string());
        let mut panel = Panel::load(Some(&storage), tx.clone(), Arc::clone(&wake));
        let gateway = panel.gateway.as_ref().unwrap();
        let port = gateway.port();
        let token = gateway.token().to_string();
        panel.save(&mut storage);
        assert!(!storage.0.as_ref().unwrap().contains(&token));
        panel.stop();
        assert!(!panel.permission.load(Ordering::Acquire));
        assert_port_released(port);
        let reopened = Panel::load(Some(&storage), tx, wake);
        assert_ne!(reopened.gateway.as_ref().unwrap().token(), token);
    }

    #[test]
    fn local_permissions_and_single_submission() {
        let (tx, rx) = mpsc::sync_channel(4);
        let backend = LocalBackend {
            tx,
            wake: Arc::new(|| {}),
            edit: false,
            destructive: false,
            export_directory: Arc::default(),
            stl_export_lock: Arc::default(),
            stl_export_lock_held: false,
            permission: Arc::new(AtomicBool::new(true)),
            operation: None,
            outcomes: Arc::default(),
        };
        let operations = Mutex::new(HashSet::new());
        let point = execute("point", json!({"at":[0,0]}));
        assert!(dispatch(&backend, &operations, point.clone()).unwrap()["error"].is_object());
        let backend = LocalBackend { edit: true, ..backend };
        for request in [
            execute("open", json!({"path":"some.dxf"})),
            execute("point", json!({"at":[0,0],"path":"some.dxf"})),
            execute("view", json!({"option":"delete","name":"*"})),
        ] {
            assert!(dispatch(&backend, &operations, request).unwrap()["error"].is_object());
        }
        let worker = std::thread::spawn(move || {
            let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(req.begin());
            assert_eq!(req.params["command"], "point");
            req.reply.send(json!({"ok":true,"result":{}})).unwrap();
            assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        });
        assert!(dispatch(&backend, &operations, point.clone()).unwrap()["result"].is_object());
        assert!(dispatch(&backend, &operations, point).unwrap()["error"].is_object());
        worker.join().unwrap();
    }

    fn export_test_root(tag: &str) -> PathBuf {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("axialcad-mcp-export-{tag}-{}-{sequence}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn stl_backend(tx: mpsc::SyncSender<ControlRequest>, edit: bool, state: ExportDirectory) -> LocalBackend {
        LocalBackend {
            tx,
            wake: Arc::new(|| {}),
            edit,
            destructive: false,
            export_directory: Arc::new(Mutex::new(state)),
            stl_export_lock: Arc::default(),
            stl_export_lock_held: false,
            permission: Arc::new(AtomicBool::new(true)),
            operation: None,
            outcomes: Arc::default(),
        }
    }

    fn stl_request(operation_id: &str) -> Value {
        stl_request_named(operation_id, "axialcad")
    }

    fn stl_request_named(operation_id: &str, name: &str) -> Value {
        json!({
            "jsonrpc":"2.0",
            "id":2,
            "method":"tools/call",
            "params":{
                "name":"export_stl",
                "arguments":{"handles":["10"],"name":name,"operationId":operation_id}
            }
        })
    }

    fn export_with_mock_backend(backend: &LocalBackend, rx: mpsc::Receiver<ControlRequest>, operation_id: &str, name: &str) -> (Value, PathBuf) {
        let operations = Mutex::new(HashSet::new());
        let content = operation_id.to_owned();
        let worker = std::thread::spawn(move || {
            let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(request.begin());
            assert_eq!(request.params["command"], "export.stl");
            assert_eq!(request.params["params"]["no_overwrite"], true);
            let output = PathBuf::from(request.params["params"]["path"].as_str().unwrap());
            std::fs::write(&output, content.as_bytes()).unwrap();
            request.reply.send(json!({"ok":true,"result":{"status":"ok"}})).unwrap();
            output
        });
        let response = dispatch(backend, &operations, stl_request_named(operation_id, name)).unwrap();
        let output = worker.join().unwrap();
        (response, output)
    }

    #[test]
    fn stl_exports_are_confined_to_the_chosen_folder_and_never_overwrite() {
        let root = export_test_root("confined");
        let selected = root.join("selected");
        std::fs::create_dir_all(&selected).unwrap();
        let state = ExportDirectory { selected: Some(selected.clone()), default: Some(root.join("default")) };
        let directory = Arc::new(Mutex::new(state));
        let output = selected.join("axialcad-random.stl");
        assert!(validate_safe_export_path(&json!({"path":output}), "stl", &directory, true).is_ok());
        assert!(validate_safe_export_path(&json!({"path":root.join("outside.stl")}), "stl", &directory, true).is_err());
        std::fs::write(&output, b"existing").unwrap();
        assert!(validate_safe_export_path(&json!({"path":output}), "stl", &directory, true).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_tool_uses_the_chosen_folder_and_returns_the_full_path() {
        let root = export_test_root("chosen-tool");
        let selected = root.join("selected");
        std::fs::create_dir_all(&selected).unwrap();
        let state = ExportDirectory { selected: Some(selected.clone()), default: Some(root.join("default")) };
        let (tx, rx) = mpsc::sync_channel(4);
        let backend = stl_backend(tx, true, state);
        let operations = Mutex::new(HashSet::new());
        let listing = dispatch(&backend, &operations, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
        let tool = listing["result"]["tools"].as_array().unwrap().iter().find(|tool| tool["name"] == "export_stl").unwrap();
        assert!(tool["description"].as_str().unwrap().contains("full created path"));
        let (response, output) = export_with_mock_backend(&backend, rx, "0123456789abcdef", "axialcad");
        let selected = selected.canonicalize().unwrap();
        assert_eq!(output.parent(), Some(selected.as_path()));
        assert_eq!(output.extension().and_then(|extension| extension.to_str()), Some("stl"));
        assert_eq!(output.file_name().and_then(|name| name.to_str()), Some("axialcad.stl"));
        assert_eq!(response["result"]["structuredContent"]["status"], "ok");
        assert_eq!(response["result"]["structuredContent"]["path"], json!(output.to_string_lossy()));
        assert!(!root.join("default").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_tool_uses_sequential_short_names_without_overwriting() {
        let root = export_test_root("sequential-names");
        let selected = root.join("selected");
        std::fs::create_dir_all(&selected).unwrap();
        let state = ExportDirectory { selected: Some(selected.clone()), default: Some(root.join("default")) };
        let expected = ["part.stl", "part-2.stl", "part-3.stl"];
        for (index, filename) in expected.iter().enumerate() {
            let operation_id = format!("sequential-operation-{index}");
            let (tx, rx) = mpsc::sync_channel(4);
            let backend = stl_backend(tx, true, state.clone());
            let (response, output) = export_with_mock_backend(&backend, rx, &operation_id, "part");
            assert_eq!(output.file_name().and_then(|name| name.to_str()), Some(*filename));
            assert_eq!(response["result"]["structuredContent"]["path"], json!(output.to_string_lossy()));
            assert_eq!(std::fs::read(&output).unwrap(), operation_id.as_bytes());
        }
        for (index, filename) in expected.iter().enumerate() {
            assert_eq!(std::fs::read(selected.join(filename)).unwrap(), format!("sequential-operation-{index}").as_bytes());
        }

        // Directories and symbolic links are occupied entries too, not names to replace.
        std::fs::create_dir(selected.join("part-4.stl")).unwrap();
        std::fs::write(root.join("target"), b"target").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("target"), selected.join("part-5.stl")).unwrap();
        let next = if cfg!(unix) { "part-6.stl" } else { "part-5.stl" };
        let operation_id = "sequential-operation-occupied";
        let (tx, rx) = mpsc::sync_channel(4);
        let backend = stl_backend(tx, true, state);
        let (_response, output) = export_with_mock_backend(&backend, rx, operation_id, "part");
        assert_eq!(output.file_name().and_then(|name| name.to_str()), Some(next));
        assert!(selected.join("part-4.stl").is_dir());
        #[cfg(unix)]
        assert!(std::fs::symlink_metadata(selected.join("part-5.stl")).unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_tool_takes_the_next_name_when_one_appears_before_the_write() {
        let root = export_test_root("name-race");
        let selected = root.join("selected");
        std::fs::create_dir_all(&selected).unwrap();
        let state = ExportDirectory { selected: Some(selected.clone()), default: Some(root.join("default")) };
        let (tx, rx) = mpsc::sync_channel(4);
        let backend = stl_backend(tx, true, state);
        let worker = std::thread::spawn(move || {
            for taken in [true, false] {
                let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(request.begin());
                let output = PathBuf::from(request.params["params"]["path"].as_str().unwrap());
                if taken {
                    std::fs::write(&output, b"theirs").unwrap();
                    let error = format!("{}: {}", output.display(), cadcraft_engine::FILE_EXISTS);
                    request.reply.send(json!({"ok":false,"error":error})).unwrap();
                } else {
                    std::fs::write(&output, b"ours").unwrap();
                    request.reply.send(json!({"ok":true,"result":{"status":"ok"}})).unwrap();
                }
            }
        });
        let response = dispatch(&backend, &Mutex::new(HashSet::new()), stl_request_named("name-race-operation", "part")).unwrap();
        worker.join().unwrap();
        assert_eq!(response["result"]["structuredContent"]["path"], json!(selected.join("part-2.stl").to_string_lossy()));
        assert_eq!(std::fs::read(selected.join("part.stl")).unwrap(), b"theirs");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_3mf_tool_writes_into_the_same_folder_with_the_printing_options() {
        let root = export_test_root("threemf-tool");
        let selected = root.join("selected");
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::write(selected.join("part.3mf"), b"mine").unwrap();
        let state = ExportDirectory { selected: Some(selected.clone()), default: Some(root.join("default")) };
        let (tx, rx) = mpsc::sync_channel(4);
        let backend = stl_backend(tx, true, state);
        let worker = std::thread::spawn(move || {
            let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(request.begin());
            assert_eq!(request.params["command"], "export.3mf");
            let params = request.params["params"].clone();
            request.reply.send(json!({"ok":true,"result":{"status":"ok"}})).unwrap();
            params
        });
        let mut call = stl_request_named("threemf-operation-1", "part");
        call["params"]["name"] = json!("export_3mf");
        call["params"]["arguments"]["mode"] = json!("merge");
        call["params"]["arguments"]["unit"] = json!("in");
        let response = dispatch(&backend, &Mutex::new(HashSet::new()), call.clone()).unwrap();
        let params = worker.join().unwrap();
        assert_eq!(params["path"], json!(selected.join("part-2.3mf").to_string_lossy()));
        assert_eq!((&params["mode"], &params["unit"], &params["no_overwrite"]), (&json!("merge"), &json!("in"), &json!(true)));
        assert_eq!(response["result"]["structuredContent"]["path"], params["path"]);

        call["params"]["arguments"]["operationId"] = json!("threemf-operation-2");
        call["params"]["arguments"]["mode"] = json!("../elsewhere");
        let refused = dispatch(&backend, &Mutex::new(HashSet::new()), call).unwrap();
        assert!(refused["error"]["message"].as_str().unwrap().contains("mode"), "{refused}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_default_folder_requires_edits_and_is_recreated_for_export() {
        let root = export_test_root("default-recreated");
        let documents = root.join("documents");
        std::fs::create_dir_all(&documents).unwrap();
        let default = documents.join(DEFAULT_EXPORT_FOLDER);
        let state = ExportDirectory { selected: None, default: Some(default.clone()) };

        let (tx, rx) = mpsc::sync_channel(4);
        let read_only = stl_backend(tx, false, state.clone());
        let response = dispatch(&read_only, &Mutex::new(HashSet::new()), stl_request("read-only-operation-1")).unwrap();
        assert!(response["error"].is_object());
        assert!(!default.exists(), "read-only export must not create the folder");
        assert!(rx.try_recv().is_err(), "read-only export must not reach the drawing");

        let (tx, rx) = mpsc::sync_channel(4);
        let editable = stl_backend(tx, true, state.clone());
        let (response, output) = export_with_mock_backend(&editable, rx, "default-operation-0001", "axialcad");
        assert!(default.is_dir());
        let resolved_default = default.canonicalize().unwrap();
        assert_eq!(response["result"]["structuredContent"]["path"], json!(output.to_string_lossy()));
        assert!(output.starts_with(&resolved_default));

        std::fs::remove_dir_all(&default).unwrap();
        let (tx, rx) = mpsc::sync_channel(4);
        let editable = stl_backend(tx, true, state);
        let (_response, output) = export_with_mock_backend(&editable, rx, "default-operation-0002", "axialcad");
        assert!(default.is_dir(), "export must recreate a deleted default folder");
        assert!(output.starts_with(&resolved_default));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_default_folder_is_prepared_at_startup_only_with_edits() {
        let root = export_test_root("startup");
        let default = root.join("default");
        let state = ExportDirectory { selected: None, default: Some(default.clone()) };
        prepare_export_directory_for_state(&state, false).unwrap();
        assert!(!default.exists());
        prepare_export_directory_for_state(&state, true).unwrap();
        assert!(default.is_dir());

        let chosen = root.join("chosen-missing");
        let manual = ExportDirectory { selected: Some(chosen.clone()), default: Some(root.join("other-default")) };
        prepare_export_directory_for_state(&manual, true).unwrap();
        assert!(!chosen.exists(), "a missing manually chosen folder must not be created");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_chosen_folder_that_was_deleted_reports_its_path_without_fallback() {
        let root = export_test_root("chosen-deleted");
        let selected = root.join("chosen");
        std::fs::create_dir_all(&selected).unwrap();
        let default = root.join("default");
        let state = ExportDirectory { selected: Some(selected.clone()), default: Some(default.clone()) };
        std::fs::remove_dir_all(&selected).unwrap();
        let error = resolve_export_directory(&state, true).unwrap_err();
        assert!(error.contains(&selected.to_string_lossy().into_owned()), "{error}");
        assert!(!default.exists(), "a deleted chosen folder must not fall back to the default");

        let (tx, rx) = mpsc::sync_channel(4);
        let backend = stl_backend(tx, true, state);
        let response = dispatch(&backend, &Mutex::new(HashSet::new()), stl_request("chosen-deleted-operation")).unwrap();
        assert!(response["error"]["message"].as_str().is_some_and(|message| message.contains(&selected.to_string_lossy().into_owned())));
        assert!(rx.try_recv().is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_default_folder_rejects_a_file_or_symbolic_link() {
        let root = export_test_root("invalid-default");
        let file = root.join("occupied");
        std::fs::write(&file, b"keep me").unwrap();
        let state = ExportDirectory { selected: None, default: Some(file.clone()) };
        let error = resolve_export_directory(&state, true).unwrap_err();
        assert!(error.contains("not a directory"), "{error}");
        assert_eq!(std::fs::read(&file).unwrap(), b"keep me");

        #[cfg(unix)]
        {
            let target = root.join("target");
            std::fs::create_dir_all(&target).unwrap();
            let link = root.join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let state = ExportDirectory { selected: None, default: Some(link.clone()) };
            let error = resolve_export_directory(&state, true).unwrap_err();
            assert!(error.contains("symbolic link"), "{error}");
            assert!(error.contains(&link.to_string_lossy().into_owned()), "{error}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stl_default_folder_uses_documents_then_data_fallback() {
        let root = export_test_root("default-paths");
        let documents = root.join("documents");
        let data = root.join("data");
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        assert_eq!(default_export_directory_from(Some(&documents), Some(&data)), Some(documents.join(DEFAULT_EXPORT_FOLDER)));
        let missing = root.join("missing-documents");
        assert_eq!(default_export_directory_from(Some(&missing), Some(&data)), Some(data.join(DEFAULT_EXPORT_FOLDER)));
        assert_eq!(default_export_directory_from(None, Some(&data)), Some(data.join(DEFAULT_EXPORT_FOLDER)));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn xdg_documents_directory_comes_from_user_dirs() {
        let root = export_test_root("xdg");
        let home = root.join("home");
        let config = home.join(".config");
        let documents = home.join("Docs");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&documents).unwrap();
        let contents = "# system user dirs\nXDG_DOCUMENTS_DIR=\"$HOME/Docs\"\n";
        assert_eq!(xdg_documents_dir_from(contents, &home), Some(documents));
        assert_eq!(xdg_documents_dir_from("XDG_DOCUMENTS_DIR=\"relative/path\"", &home), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn test_panel(
        storage: Option<&dyn eframe::Storage>,
        secret_service: bool,
        runner: CredentialRunner,
    ) -> (Panel, mpsc::Receiver<ControlRequest>, mpsc::Receiver<()>) {
        test_panel_with_profiles(storage, secret_service, "test-profile", "legacy-test-profile", runner)
    }

    fn test_panel_with_profiles(
        storage: Option<&dyn eframe::Storage>,
        secret_service: bool,
        profile: &str,
        legacy_profile: &str,
        runner: CredentialRunner,
    ) -> (Panel, mpsc::Receiver<ControlRequest>, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::sync_channel(8);
        let (wake_tx, wake_rx) = mpsc::channel();
        let wake_tx = Mutex::new(wake_tx);
        let wake: ControlWake = Arc::new(move || {
            if let Ok(guard) = wake_tx.lock() {
                let _ = guard.send(());
            }
        });
        let panel = Panel::load_with(
            None,
            storage,
            tx,
            wake,
            secret_service,
            profile.into(),
            legacy_profile.into(),
            None,
            false,
            runner,
            Some(std::env::temp_dir()),
        );
        (panel, rx, wake_rx)
    }

    #[test]
    fn callback_addresses_added_in_the_panel_are_kept_and_checked() {
        let (mut panel, _rx, _wake) = test_panel(None, false, noop_runner());
        panel.oauth_redirect_input = "Redirect URI 'https://ai.example.org/cb' does not match allowed patterns.".into();
        panel.allow_redirect();
        panel.oauth_redirect_input = "https://*.example.org/cb".into();
        panel.allow_redirect();
        panel.oauth_redirect_input = "https://ai.example.org/cb".into();
        panel.allow_redirect();
        assert_eq!(panel.oauth_extra_redirects, ["https://ai.example.org/cb"]);

        // Saved, and a hand-edited settings entry that isn't an exact address is dropped on load.
        let mut saved = panel.settings_json();
        saved["oauth_extra_redirects"].as_array_mut().unwrap().push(json!("https://evil.example/*"));
        let storage = Storage(Some(saved.to_string()));
        let (mut loaded, _rx, _wake) = test_panel(Some(&storage), false, noop_runner());
        assert_eq!(loaded.oauth_extra_redirects, ["https://ai.example.org/cb"]);
        loaded.remove_redirect(7);
        loaded.remove_redirect(0);
        assert!(loaded.oauth_extra_redirects.is_empty());
    }

    fn noop_runner() -> CredentialRunner {
        Arc::new(|_, _| Ok(None))
    }

    fn cred_outcome(result: CredentialResult) -> CredentialOutcome {
        CredentialOutcome { result, migrated_from_legacy: false, migration_error: None }
    }

    fn assert_port_released(port: u16) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match std::net::TcpListener::bind(("127.0.0.1", port)) {
                Ok(listener) => {
                    drop(listener);
                    return;
                }
                Err(error) => {
                    assert!(Instant::now() < deadline, "port {port} was not released: {error}");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    #[test]
    fn toggling_enable_starts_immediately_and_disable_stops_and_revokes() {
        let mut storage = Storage(Some(json!({"enabled":false, "autostart":false, "port":0}).to_string()));
        let (mut panel, _rx, _wake_rx) = test_panel(Some(&storage), false, noop_runner());
        assert!(!panel.is_running());

        // Enabling starts the local server right away.
        panel.set_enabled(true);
        assert!(panel.enabled);
        assert!(panel.is_running());
        let port = panel.gateway.as_ref().unwrap().port();
        assert!(panel.permission.load(Ordering::Acquire));

        // Disabling stops the server, revokes permission, and frees the port.
        panel.set_enabled(false);
        assert!(!panel.enabled);
        assert!(!panel.is_running());
        assert!(panel.gateway.is_none());
        assert!(!panel.permission.load(Ordering::Acquire));
        assert_port_released(port);

        // Startup failure (occupied port) must NOT mark service as running, and retry works once freed.
        let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        panel.port = busy_port;
        panel.set_enabled(true);
        assert!(!panel.is_running());
        assert!(panel.gateway.is_none());
        assert!(!panel.notice.is_empty());
        drop(occupied);
        panel.start();
        assert!(panel.is_running());
        assert!(panel.notice.is_empty());
        panel.save(&mut storage);
        panel.stop();
    }

    #[test]
    fn loads_preferences_with_and_without_autostart_and_preserves_permissions() {
        // enabled=true, autostart=false must NOT start on load, and must keep permissions false.
        let storage_no_auto = Storage(Some(json!({"enabled":true, "autostart":false, "edit":false, "destructive":false, "port":0}).to_string()));
        let (mut panel, _rx, _wake_rx) = test_panel(Some(&storage_no_auto), false, noop_runner());
        assert!(panel.enabled);
        assert!(!panel.autostart);
        assert!(!panel.edit);
        assert!(!panel.destructive);
        assert!(!panel.is_running());

        // Enabling remote access must NOT silently turn on autostart.
        panel.set_remote_enabled(true);
        assert!(panel.remote_enabled);
        assert!(!panel.autostart);
        panel.stop();

        // enabled=true, autostart=true DOES start on load, preserving explicit edit/destructive flags.
        let mut storage_auto = Storage(Some(json!({"enabled":true, "autostart":true, "edit":true, "destructive":false, "port":0}).to_string()));
        let (mut panel_auto, _rx2, _wake_rx2) = test_panel(Some(&storage_auto), false, noop_runner());
        assert!(panel_auto.is_running());
        assert!(panel_auto.edit);
        assert!(!panel_auto.destructive);
        panel_auto.save(&mut storage_auto);
        let saved: Value = serde_json::from_str(storage_auto.0.as_deref().unwrap()).unwrap();
        assert_eq!(saved["edit"], true);
        assert_eq!(saved["destructive"], false);
        assert_eq!(saved["autostart"], true);
        panel_auto.stop();

        // remote_enabled=true with autostart=false must NOT silently autostart or widen permissions.
        let storage_remote = Storage(Some(json!({"remote_enabled":true, "autostart":false, "port":0}).to_string()));
        let (panel_remote, _rx3, _wake_rx3) = test_panel(Some(&storage_remote), false, noop_runner());
        assert!(panel_remote.enabled);
        assert!(!panel_remote.autostart);
        assert!(!panel_remote.edit);
        assert!(!panel_remote.destructive);
        assert!(!panel_remote.is_running());
    }

    #[test]
    fn missing_invalid_error_and_disconnected_credentials_never_stick_loading_or_fallback() {
        // 1. Missing saved pairing (Ok(None)) leaves server stopped with recovery, no auto temporary fallback.
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "remember":true, "port":0}).to_string()));
        let (mut panel, _rx, wake_rx) = test_panel(Some(&storage), true, Arc::new(|_, _| Ok(None)));
        panel.start();
        assert!(panel.credential_job.is_some());
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        panel.poll(None);
        assert!(panel.credential_job.is_none());
        assert!(!panel.is_running());
        assert!(panel.remember);
        assert!(panel.pairing_recovery);
        assert!(!panel.notice.contains("Loading"));

        // 2. Invalid stored pairing leaves server stopped with recovery and preserves remember=true.
        let (mut panel_invalid, _rx2, wake_rx2) = test_panel(Some(&storage), true, Arc::new(|_, _| Ok(Some("not-64-hex".into()))));
        panel_invalid.start();
        wake_rx2.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_invalid.poll(None);
        assert!(!panel_invalid.is_running());
        assert!(panel_invalid.remember);
        assert!(panel_invalid.pairing_recovery);
        assert!(panel_invalid.notice.contains("invalid"));

        // 3. Keyring error leaves server stopped without perpetual loading.
        let (mut panel_err, _rx3, wake_rx3) = test_panel(Some(&storage), true, Arc::new(|_, _| Err("Keyring locked.".into())));
        panel_err.start();
        wake_rx3.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_err.poll(None);
        assert!(!panel_err.is_running());
        assert!(panel_err.pairing_recovery);
        assert_eq!(panel_err.notice, "Keyring locked.");

        // 4. Disconnected credential worker clears job and exits loading state.
        let (mut panel_disc, _rx4, _wake_rx4) = test_panel(Some(&storage), true, noop_runner());
        let (tx_drop, rx_drop) = mpsc::channel();
        panel_disc.credential_job = Some(PendingCredentialJob {
            kind: CredentialJob::Load,
            service_gen: panel_disc.service_generation,
            remote_gen: panel_disc.remote_generation,
            oauth_gen: panel_disc.oauth_generation,
            rx: rx_drop,
        });
        panel_disc.notice = "Loading saved pairing from Secret Service…".into();
        drop(tx_drop);
        panel_disc.poll(None);
        assert!(panel_disc.credential_job.is_none());
        assert!(!panel_disc.is_running());
        assert!(panel_disc.pairing_recovery);
        assert!(!panel_disc.notice.contains("Loading saved pairing"));

        // 5. Remote start with remember_remote_key=true and secret_service=false must NEVER show "Loading…".
        let storage_remote = Storage(Some(
            json!({
                "enabled":true,
                "autostart":false,
                "port":0,
                "remote_enabled":true,
                "tunnel_id":"tunnel_0123456789abcdef0123456789abcdef",
                "remember_remote_key":true
            })
            .to_string(),
        ));
        let (mut panel_no_ss, _rx5, _wake_rx5) = test_panel(Some(&storage_remote), false, noop_runner());
        panel_no_ss.start();
        assert!(panel_no_ss.is_running());
        assert!(panel_no_ss.credential_job.is_none());
        assert!(!panel_no_ss.tunnel_status.contains("Loading"));
        panel_no_ss.stop();
    }

    #[test]
    fn late_credential_results_never_reactivate_stopped_service_or_undo_revocation() {
        let valid_token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string();

        // Case A: Late Load result after user disabled local MCP must NOT start the server.
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "remember":true, "port":0}).to_string()));
        let (release_tx, release_rx) = mpsc::channel::<CredentialResult>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let started_tx = Arc::new(Mutex::new(started_tx));
        let runner: CredentialRunner = Arc::new(move |_, _| {
            let _ = started_tx.lock().unwrap().send(());
            release_rx.lock().unwrap().recv().unwrap()
        });
        let (mut panel, _rx, wake_rx) = test_panel(Some(&storage), true, runner);
        panel.start();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        panel.set_enabled(false);
        assert!(!panel.enabled);
        assert!(!panel.is_running());

        release_tx.send(Ok(Some(valid_token))).unwrap();
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        panel.poll(None);
        assert!(!panel.enabled);
        assert!(!panel.is_running());
        assert!(panel.gateway.is_none());

        // Case B: Late Store result after Revoke pairing must NOT restore remember=true, cuts access immediately,
        // never runs two keyring operations concurrently, and queues Clear once Store ends.
        let (store_release_tx, store_release_rx) = mpsc::channel::<CredentialResult>();
        let store_release_rx = Arc::new(Mutex::new(store_release_rx));
        let (store_started_tx, store_started_rx) = mpsc::channel::<()>();
        let store_started_tx = Arc::new(Mutex::new(store_started_tx));
        let clear_called = Arc::new(AtomicBool::new(false));
        let clear_flag = Arc::clone(&clear_called);
        let active_ops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_concurrent_ops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let active_ops_runner = Arc::clone(&active_ops);
        let max_ops_runner = Arc::clone(&max_concurrent_ops);
        let runner_b: CredentialRunner = Arc::new(move |action, _| {
            let current = active_ops_runner.fetch_add(1, Ordering::SeqCst) + 1;
            max_ops_runner.fetch_max(current, Ordering::SeqCst);
            let result = match action {
                Action::Store(_) => {
                    let _ = store_started_tx.lock().unwrap().send(());
                    store_release_rx.lock().unwrap().recv().unwrap()
                }
                Action::Clear => {
                    clear_flag.store(true, Ordering::SeqCst);
                    Ok(None)
                }
                Action::Lookup => Ok(None),
            };
            active_ops_runner.fetch_sub(1, Ordering::SeqCst);
            result
        });
        let storage_b = Storage(Some(json!({"enabled":true, "autostart":false, "port":0}).to_string()));
        let (mut panel_b, _rx_b, wake_rx_b) = test_panel(Some(&storage_b), true, runner_b);
        panel_b.start();
        assert!(panel_b.is_running());
        let port_b = panel_b.gateway.as_ref().unwrap().port();
        let token_b = panel_b.gateway.as_ref().unwrap().token().to_string();
        assert!(panel_b.start_credential_job(CredentialJob::Store, Action::Store(token_b)));
        store_started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Revoke remains enabled during pending Store and immediately cuts access without spawning Clear concurrently.
        assert!(panel_b.can_revoke());
        panel_b.revoke_pairing();
        assert!(!panel_b.is_running());
        assert!(panel_b.gateway.is_none());
        assert!(!panel_b.permission.load(Ordering::Acquire));
        assert_port_released(port_b);
        assert!(!panel_b.remember);
        assert!(panel_b.clear_pairing_pending);
        assert!(!clear_called.load(Ordering::SeqCst));

        store_release_tx.send(Ok(None)).unwrap();
        wake_rx_b.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_b.poll(None);
        assert!(!panel_b.remember, "late Store must never undo revocation");
        assert!(!panel_b.is_running());

        // The queued Clear finishes sequentially on the next wake with zero concurrency overlap.
        wake_rx_b.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_b.poll(None);
        assert!(clear_called.load(Ordering::SeqCst), "revoking during Store should clear the stored credential");
        assert_eq!(max_concurrent_ops.load(Ordering::SeqCst), 1, "keyring operations must never overlap");
        assert!(!panel_b.remember);

        // Case C: Late LoadTunnel / StoreTunnel results after disabling remote access must be ignored.
        let storage_c = Storage(Some(
            json!({
                "enabled":true,
                "autostart":false,
                "port":0,
                "remote_enabled":true,
                "tunnel_id":"tunnel_0123456789abcdef0123456789abcdef"
            })
            .to_string(),
        ));
        let (mut panel_c, _rx_c, _wake_rx_c) = test_panel(Some(&storage_c), true, noop_runner());
        panel_c.start();
        assert!(panel_c.is_running());
        let (tx_lt, rx_lt) = mpsc::channel();
        panel_c.credential_job = Some(PendingCredentialJob {
            kind: CredentialJob::LoadTunnel,
            service_gen: panel_c.service_generation,
            remote_gen: panel_c.remote_generation,
            oauth_gen: panel_c.oauth_generation,
            rx: rx_lt,
        });
        panel_c.set_remote_enabled(false);
        tx_lt.send(cred_outcome(Ok(Some("late-runtime-key".into())))).unwrap();
        panel_c.poll(None);
        assert!(!panel_c.remote_enabled);
        assert!(panel_c.tunnel.is_none());
        assert!(panel_c.remote_api_key.is_empty());

        let (tx_st, rx_st) = mpsc::channel();
        panel_c.credential_job = Some(PendingCredentialJob {
            kind: CredentialJob::StoreTunnel,
            service_gen: panel_c.service_generation,
            remote_gen: panel_c.remote_generation,
            oauth_gen: panel_c.oauth_generation,
            rx: rx_st,
        });
        panel_c.set_enabled(false);
        tx_st.send(cred_outcome(Ok(None))).unwrap();
        panel_c.poll(None);
        assert!(!panel_c.remember_remote_key);
        assert!(panel_c.tunnel.is_none());
    }

    #[test]
    fn polls_tunnel_and_local_check_without_opening_dialog_and_ignores_stale_check() {
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "port":0}).to_string()));
        let (mut panel, _rx, _wake_rx) = test_panel(Some(&storage), false, noop_runner());
        panel.start();
        assert!(panel.is_running());

        // Attach a fake tunnel directly and advance via poll_at without ever calling show().
        let child = Arc::new(Mutex::new(crate::mcp_tunnel::FakeChildState::default()));
        let outcomes = Arc::new(Mutex::new(std::collections::VecDeque::from([true, false])));
        let outcomes_clone = Arc::clone(&outcomes);
        let spawner = Arc::new(move |instance_id, _port, _cancelled, tx: mpsc::Sender<crate::mcp_tunnel::ProbeOutcome>, _wake: ControlWake| {
            let ready = outcomes_clone.lock().unwrap().pop_front().unwrap_or(false);
            let _ = tx.send(crate::mcp_tunnel::ProbeOutcome { instance_id, ready });
            true
        });
        let t0 = Instant::now();
        panel.remote_enabled = true;
        panel.tunnel = Some(crate::mcp_tunnel::TunnelProcess::with_harness(t0, Arc::clone(&child), Arc::new(|| {}), spawner));

        // Deliver a local check result while the dialog is closed.
        let (check_tx, check_rx) = mpsc::channel();
        panel.check = Some(PendingCheck { service_gen: panel.service_generation, rx: check_rx });
        check_tx.send(Ok(())).unwrap();

        let next = panel.poll_at(t0 + Duration::from_secs(2), None);
        assert!(panel.check.is_none());
        assert!(panel.notice.contains("Local check succeeded"));
        assert!(panel.notice.contains("does not verify external AI"));
        assert!(next.is_some());

        // Second poll consumes the LocalReady outcome without opening the dialog.
        let _ = panel.poll_at(t0 + Duration::from_secs(2), None);
        assert!(panel.tunnel_status.contains("/readyz"));
        assert!(panel.tunnel_status.contains("does not confirm external AI"));

        // Revalidation detects unhealthy tunnel while process is alive.
        let t_recheck = t0 + Duration::from_secs(17);
        let _ = panel.poll_at(t_recheck, None);
        let _ = panel.poll_at(t_recheck, None);
        assert!(panel.tunnel_status.contains("failed"));
        assert!(panel.tunnel.is_some());

        // Process termination clears self.tunnel and updates status.
        child.lock().unwrap().exit = Some(Ok(Some(1)));
        let after_stop = panel.poll_at(t_recheck + Duration::from_secs(1), None);
        assert!(panel.tunnel.is_none());
        assert!(panel.tunnel_status.contains("status 1"));
        assert_eq!(after_stop, None);

        // Stale local check result after stop() must be discarded.
        let (stale_tx, stale_rx) = mpsc::channel();
        let old_gen = panel.service_generation;
        panel.stop();
        panel.check = Some(PendingCheck { service_gen: old_gen, rx: stale_rx });
        panel.notice = "Stopped.".into();
        stale_tx.send(Ok(())).unwrap();
        panel.poll_at(t_recheck + Duration::from_secs(2), None);
        assert_eq!(panel.notice, "Stopped.");
    }

    #[test]
    fn local_probe_executes_initialize_initialized_list_and_inspect_without_leaking_token() {
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "port":0}).to_string()));
        let (mut panel, rx, _wake_rx) = test_panel(Some(&storage), false, noop_runner());
        panel.start();
        let port = panel.gateway.as_ref().unwrap().port();
        let token = panel.gateway.as_ref().unwrap().token().to_string();

        let control_worker = std::thread::spawn(move || {
            let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(req.begin());
            assert_eq!(req.method, "drawing.inspect");
            req.reply.send(json!({"ok":true,"result":{"layers":["0"],"entities":0}})).unwrap();
        });

        assert!(probe(port, &token).is_ok());
        control_worker.join().unwrap();

        let bad_token = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        let err = probe(port, bad_token).unwrap_err();
        assert!(err.contains("401"));
        assert!(!err.contains(bad_token));
        panel.stop();
    }

    #[test]
    fn disconnected_local_check_clears_pending_state_and_allows_retry() {
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "port":0}).to_string()));
        let (mut panel, rx, wake_rx) = test_panel(Some(&storage), false, noop_runner());
        panel.start();
        assert!(panel.is_running());

        // Simulate a local check worker exiting without sending a result (Disconnected).
        let (tx_drop, rx_drop) = mpsc::channel();
        panel.check = Some(PendingCheck { service_gen: panel.service_generation, rx: rx_drop });
        drop(tx_drop);
        panel.poll(None);
        assert!(panel.check.is_none(), "disconnected check must clear pending state");
        assert_eq!(panel.notice, "Local connection check ended unexpectedly.");

        // Retrying verify() must now be allowed and succeed cleanly on loopback.
        let control_worker = std::thread::spawn(move || {
            let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(req.begin());
            assert_eq!(req.method, "drawing.inspect");
            req.reply.send(json!({"ok":true,"result":{"layers":["0"],"entities":0}})).unwrap();
        });
        panel.verify();
        assert!(panel.check.is_some());
        control_worker.join().unwrap();
        // LocalBackend::call wakes once to dispatch `drawing.inspect`, and verify() wakes again after sending the probe result.
        for _ in 0..2 {
            if panel.check.is_none() {
                break;
            }
            wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            panel.poll(None);
        }
        assert!(panel.check.is_none());
        assert!(panel.notice.contains("Local check succeeded"));
        panel.stop();
    }

    #[test]
    fn oauth_bridge_is_off_by_default_and_does_not_start_without_explicit_opt_in() {
        let storage = Storage(Some(json!({"enabled":true, "autostart":true, "port":0}).to_string()));
        let (mut panel, _rx, _wake_rx) = test_panel(Some(&storage), false, noop_runner());
        assert!(!panel.oauth_bridge_enabled);
        assert!(panel.is_running());
        assert!(panel.oauth_bridge.is_none());
        assert!(!panel.edit);
        assert!(!panel.destructive);
        panel.stop();
    }

    #[cfg(unix)]
    #[test]
    fn oauth_bridge_autostarts_with_saved_secret_and_restarts_when_local_pairing_rotates() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let root = std::env::temp_dir().join(format!("axialcad-panel-oauth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        let site = root.join("lib/python3.15/site-packages");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&site).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&site, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("pyvenv.cfg"), b"home = /usr/bin\n").unwrap();
        std::fs::set_permissions(root.join("pyvenv.cfg"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let py_link = bin.join("python");
        let sys_py = ["/usr/bin/python3", "/usr/bin/python"].into_iter().map(PathBuf::from).find(|p| p.is_file()).unwrap();
        symlink(sys_py, &py_link).unwrap();

        let port_probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let bridge_port = port_probe.local_addr().unwrap().port();
        drop(port_probe);

        let fake_secret = "oauth-synthetic-client-secret-value";
        let storage = Storage(Some(
            json!({
                "enabled":true,
                "autostart":false,
                "port":0,
                "oauth_bridge_enabled":true,
                "oauth_bridge_port":bridge_port,
                "oauth_public_url":"https://fedora.tail451a97.ts.net",
                "oauth_allowed_user":"zorupo748",
                "oauth_client_id":"synthetic-client-id",
                "remember_oauth_secret":true
            })
            .to_string(),
        ));
        let runner: CredentialRunner = Arc::new(|action, profile| {
            assert!(profile.ends_with(":oauth-bridge-github"));
            match action {
                Action::Lookup => Ok(Some("oauth-synthetic-client-secret-value".into())),
                _ => Ok(None),
            }
        });
        let (mut panel, _rx, wake_rx) = test_panel(Some(&storage), true, runner);
        panel.oauth_python_override = Some(py_link);
        let tokens_log = root.join("seen_tokens.log");
        let synthetic_script = format!(
            r#"
import http.server, json, sys, threading
cfg = json.loads(sys.stdin.buffer.readline(16385).decode("utf-8"))
with open({log_path:?}, "a") as f:
    f.write(cfg["pairing_token"] + "\n")
def sentinel():
    while sys.stdin.buffer.read(1) != b"":
        pass
    import os
    os._exit(0)
threading.Thread(target=sentinel, daemon=True).start()
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({{"issuer": cfg["public_url"]}}).encode("utf-8")
        self.send_response(200)
        self.send_header("x-axialcad-bridge-instance", cfg["instance_nonce"])
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
http.server.ThreadingHTTPServer(("127.0.0.1", int(cfg["listen_port"])), Handler).serve_forever()
"#,
            log_path = tokens_log.to_str().unwrap()
        );
        panel.oauth_script_override = Some(synthetic_script);

        // Starting local MCP loads OAuth secret from Secret Service and spawns bridge with first pairing token.
        panel.start();
        assert!(panel.is_running());
        assert!(!panel.edit);
        assert!(!panel.destructive);
        let first_token = panel.gateway.as_ref().unwrap().token().to_string();
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        panel.poll(None);
        assert!(panel.oauth_bridge.is_some());

        // Saving persisted state must never include pairing token or GitHub client secret.
        let mut persisted = Storage::default();
        panel.save(&mut persisted);
        let raw_saved = persisted.0.unwrap();
        assert!(!raw_saved.contains(&first_token));
        assert!(!raw_saved.contains(fake_secret));
        assert!(raw_saved.contains("synthetic-client-id"));

        // Rotating local MCP (stop + start) drops old bridge and launches a new one with the new pairing token.
        panel.stop();
        assert!(panel.oauth_bridge.is_none());
        let wait_free = Instant::now() + Duration::from_secs(2);
        while Instant::now() < wait_free && std::net::TcpListener::bind(("127.0.0.1", bridge_port)).is_err() {
            std::thread::sleep(Duration::from_millis(20));
        }
        panel.start();
        let second_token = panel.gateway.as_ref().unwrap().token().to_string();
        assert_ne!(first_token, second_token);
        assert!(panel.oauth_bridge.is_some());

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(&tokens_log)
                && text.lines().count() >= 2
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let mut logged: Vec<String> = std::fs::read_to_string(&tokens_log).unwrap().lines().map(str::to_owned).collect();
        let mut expected = vec![first_token, second_token];
        logged.sort();
        expected.sort();
        assert_eq!(logged, expected);

        panel.stop();
        let wait_clean = Instant::now() + Duration::from_secs(2);
        while Instant::now() < wait_clean && std::net::TcpListener::bind(("127.0.0.1", bridge_port)).is_err() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn locked_keyring_and_port_conflict_report_without_blocking_local_mcp() {
        let storage = Storage(Some(
            json!({
                "enabled":true,
                "autostart":false,
                "port":0,
                "oauth_bridge_enabled":true,
                "oauth_client_id":"synthetic-client-id",
                "remember_oauth_secret":true
            })
            .to_string(),
        ));
        let locked_runner: CredentialRunner =
            Arc::new(|_, _| Err("Secret Service could not complete the request. Check that the keyring is unlocked.".into()));
        let (mut panel, _rx, wake_rx) = test_panel(Some(&storage), true, locked_runner);
        panel.start();
        assert!(panel.is_running());

        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        panel.poll(None);
        assert!(panel.oauth_bridge.is_none());
        assert!(panel.oauth_recovery);
        assert!(panel.oauth_bridge_status.contains("keyring is unlocked"));
        assert!(panel.is_running(), "local loopback MCP must remain active");

        // PortConflict from a foreign listener updates status cleanly without blocking local MCP.
        let child = Arc::new(Mutex::new(crate::mcp_oauth_bridge::FakeChildState::default()));
        let spawner = Arc::new(
            |instance_id,
             _port,
             _url: String,
             _nonce: String,
             _cancelled,
             tx: mpsc::Sender<crate::mcp_oauth_bridge::ProbeOutcome>,
             _wake: ControlWake| {
                let _ = tx.send(crate::mcp_oauth_bridge::ProbeOutcome { instance_id, health: crate::mcp_oauth_bridge::ProbeHealth::ForeignProcess });
                true
            },
        );
        let t0 = Instant::now();
        panel.oauth_bridge = Some(crate::mcp_oauth_bridge::OAuthBridgeProcess::with_harness(t0, 18081, Arc::clone(&child), Arc::new(|| {}), spawner));
        let _ = panel.poll_at(t0 + Duration::from_secs(2), None);
        let _ = panel.poll_at(t0 + Duration::from_secs(2), None);
        assert!(panel.oauth_bridge_status.contains("another process"));
        assert!(panel.is_running());

        // Unexpected bridge exit clears self.oauth_bridge without affecting local MCP.
        child.lock().unwrap().exit = Some(Ok(Some(3)));
        let _ = panel.poll_at(t0 + Duration::from_secs(3), None);
        assert!(panel.oauth_bridge.is_none());
        assert!(panel.oauth_bridge_status.contains("status 3"));
        assert!(panel.is_running());

        panel.stop();
    }

    #[test]
    fn credential_profiles_fall_back_to_legacy_only_for_lookups() {
        // Lookups try the stable channel profile first, then this instance's own
        // legacy per-version profile.
        assert_eq!(
            credential_profiles("axialcad-mcp:experimental", "/old/worktree/config", &CredentialJob::LoadOAuthBridge, true),
            vec!["axialcad-mcp:experimental:oauth-bridge-github", "/old/worktree/config:oauth-bridge-github"]
        );
        // Store and Clear never touch the legacy profile.
        assert_eq!(
            credential_profiles("axialcad-mcp:experimental", "/old/worktree/config", &CredentialJob::StoreOAuthBridge, false),
            vec!["axialcad-mcp:experimental:oauth-bridge-github"]
        );
        assert_eq!(
            credential_profiles("axialcad-mcp:experimental", "/old/worktree/config", &CredentialJob::Clear, false),
            vec!["axialcad-mcp:experimental"]
        );
        // No legacy profile configured, or legacy identical to the stable one: single profile.
        assert_eq!(credential_profiles("stable", "", &CredentialJob::Load, true), vec!["stable"]);
        assert_eq!(credential_profiles("stable", "stable", &CredentialJob::Load, true), vec!["stable"]);
        // Tunnel runtime keys use their own suffix under both namespaces.
        assert_eq!(
            credential_profiles("stable", "legacy", &CredentialJob::LoadTunnel, true),
            vec!["stable:openai-tunnel-runtime", "legacy:openai-tunnel-runtime"]
        );
    }

    #[test]
    fn run_credential_job_migrates_legacy_hits_into_the_stable_profile() {
        use std::collections::HashMap;

        struct FakeKeyring {
            map: Mutex<HashMap<String, String>>,
            log: Mutex<Vec<String>>,
            fail_store: bool,
        }
        impl FakeKeyring {
            fn runner(self: &Arc<Self>) -> CredentialRunner {
                let keyring = Arc::clone(self);
                Arc::new(move |action, profile| {
                    let mut log = keyring.log.lock().unwrap();
                    match action {
                        Action::Lookup => {
                            log.push(format!("lookup {profile}"));
                            Ok(keyring.map.lock().unwrap().get(profile).cloned())
                        }
                        Action::Store(secret) => {
                            log.push(format!("store {profile}"));
                            if keyring.fail_store {
                                return Err("keyring locked".into());
                            }
                            keyring.map.lock().unwrap().insert(profile.to_string(), secret);
                            Ok(None)
                        }
                        Action::Clear => {
                            log.push(format!("clear {profile}"));
                            keyring.map.lock().unwrap().remove(profile);
                            Ok(None)
                        }
                    }
                })
            }
        }

        let profiles = vec!["stable".to_string(), "legacy".to_string()];

        // Stable hit: no legacy query, no migration store.
        let keyring = Arc::new(FakeKeyring {
            map: Mutex::new(HashMap::from([("stable".to_string(), "s3cret".to_string())])),
            log: Mutex::new(Vec::new()),
            fail_store: false,
        });
        let outcome = run_credential_job(&keyring.runner(), Action::Lookup, &profiles);
        assert_eq!(outcome.result, Ok(Some("s3cret".to_string())));
        assert!(!outcome.migrated_from_legacy);
        assert_eq!(*keyring.log.lock().unwrap(), vec!["lookup stable"]);

        // Stable miss + legacy hit: secret returned AND copied into the stable
        // profile; the legacy item is left untouched.
        let keyring = Arc::new(FakeKeyring {
            map: Mutex::new(HashMap::from([("legacy".to_string(), "s3cret".to_string())])),
            log: Mutex::new(Vec::new()),
            fail_store: false,
        });
        let outcome = run_credential_job(&keyring.runner(), Action::Lookup, &profiles);
        assert_eq!(outcome.result, Ok(Some("s3cret".to_string())));
        assert!(outcome.migrated_from_legacy);
        assert!(outcome.migration_error.is_none());
        assert_eq!(*keyring.log.lock().unwrap(), vec!["lookup stable", "lookup legacy", "store stable"]);
        let map = keyring.map.lock().unwrap();
        assert_eq!(map.get("stable"), Some(&"s3cret".to_string()));
        assert_eq!(map.get("legacy"), Some(&"s3cret".to_string()), "legacy item must not be modified");
        drop(map);

        // Both miss: plain miss, no store.
        let keyring = Arc::new(FakeKeyring { map: Mutex::new(HashMap::new()), log: Mutex::new(Vec::new()), fail_store: false });
        let outcome = run_credential_job(&keyring.runner(), Action::Lookup, &profiles);
        assert_eq!(outcome.result, Ok(None));
        assert!(!outcome.migrated_from_legacy);
        assert_eq!(*keyring.log.lock().unwrap(), vec!["lookup stable", "lookup legacy"]);

        // Migration store failure: the credential still works this session and the
        // failure is reported honestly instead of being silently dropped.
        let keyring = Arc::new(FakeKeyring {
            map: Mutex::new(HashMap::from([("legacy".to_string(), "s3cret".to_string())])),
            log: Mutex::new(Vec::new()),
            fail_store: true,
        });
        let outcome = run_credential_job(&keyring.runner(), Action::Lookup, &profiles);
        assert_eq!(outcome.result, Ok(Some("s3cret".to_string())));
        assert!(outcome.migrated_from_legacy);
        assert_eq!(outcome.migration_error.as_deref(), Some("keyring locked"));
    }

    #[test]
    fn saved_credentials_survive_version_change_within_a_channel() {
        use std::collections::HashMap;

        // Fictitious keyring shared by all "instances"; no real Secret Service.
        let map = Arc::new(Mutex::new(HashMap::new()));
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let runner: CredentialRunner = {
            let map = Arc::clone(&map);
            let log = Arc::clone(&log);
            Arc::new(move |action, profile| match action {
                Action::Lookup => {
                    log.lock().unwrap().push(format!("lookup {profile}"));
                    Ok(map.lock().unwrap().get(profile).cloned())
                }
                Action::Store(secret) => {
                    log.lock().unwrap().push(format!("store {profile}"));
                    map.lock().unwrap().insert(profile.to_string(), secret);
                    Ok(None)
                }
                Action::Clear => {
                    log.lock().unwrap().push(format!("clear {profile}"));
                    map.lock().unwrap().remove(profile);
                    Ok(None)
                }
            })
        };
        let token = "0123456789abcdef".repeat(4);
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "remember":true, "port":0}).to_string()));

        // Instance A (old version/worktree): the credential only exists under the
        // legacy per-version profile (the config directory path).
        map.lock().unwrap().insert("/old/worktree/config".to_string(), token.clone());
        let (mut panel_a, _rx_a, wake_rx_a) =
            test_panel_with_profiles(Some(&storage), true, "axialcad-mcp:experimental", "/old/worktree/config", Arc::clone(&runner));
        panel_a.start();
        wake_rx_a.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_a.poll(None);
        assert!(panel_a.is_running(), "migrated credential must start the local MCP server");
        assert_eq!(panel_a.gateway.as_ref().unwrap().token(), token);
        {
            let map = map.lock().unwrap();
            assert_eq!(map.get("axialcad-mcp:experimental"), Some(&token), "credential must be copied to the stable profile");
            assert_eq!(map.get("/old/worktree/config"), Some(&token), "legacy item must be left untouched");
        }
        assert_eq!(*log.lock().unwrap(), vec!["lookup axialcad-mcp:experimental", "lookup /old/worktree/config", "store axialcad-mcp:experimental"]);
        panel_a.stop();

        // Instance B (new version/worktree, new config directory): the stable
        // profile already holds the credential, so it loads with no legacy query
        // and no re-entry of the secret.
        log.lock().unwrap().clear();
        let (mut panel_b, _rx_b, wake_rx_b) =
            test_panel_with_profiles(Some(&storage), true, "axialcad-mcp:experimental", "/new/worktree/config", Arc::clone(&runner));
        panel_b.start();
        wake_rx_b.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_b.poll(None);
        assert!(panel_b.is_running(), "credential must survive the version change");
        assert_eq!(panel_b.gateway.as_ref().unwrap().token(), token);
        assert_eq!(*log.lock().unwrap(), vec!["lookup axialcad-mcp:experimental"]);
        panel_b.stop();

        // Instance C (different channel): fully isolated, no cross-channel copies.
        log.lock().unwrap().clear();
        let (mut panel_c, _rx_c, wake_rx_c) =
            test_panel_with_profiles(Some(&storage), true, "axialcad-mcp:academic", "/academic/install/config", Arc::clone(&runner));
        panel_c.start();
        wake_rx_c.recv_timeout(Duration::from_secs(2)).unwrap();
        panel_c.poll(None);
        assert!(!panel_c.is_running());
        assert!(panel_c.pairing_recovery);
        assert!(!map.lock().unwrap().contains_key("axialcad-mcp:academic"), "no cross-channel credential copies");
        assert_eq!(*log.lock().unwrap(), vec!["lookup axialcad-mcp:academic", "lookup /academic/install/config"]);
    }

    /// Real Secret Service migration roundtrip through the panel's credential job
    /// with the REAL `mcp_credentials::run` runner and FICTITIOUS values under
    /// unique probe profiles. Ignored by default (it writes to the developer's
    /// real keyring); run explicitly with
    /// `cargo test -p cadcraft -- --ignored real_secret_service`.
    /// Cleans up after itself and never touches real credential profiles.
    #[test]
    #[ignore]
    fn real_secret_service_legacy_migration_roundtrip_with_fictitious_profiles() {
        if !mcp_credentials::available() {
            eprintln!("skipping: secret-tool is not available");
            return;
        }
        let pid = std::process::id();
        let stable_base = format!("axialcad-mcp:fictitious-migration-probe-{pid}");
        let legacy_base = format!("/tmp/axialcad-fictitious-legacy-probe-{pid}");
        let stable_full = format!("{stable_base}:oauth-bridge-github");
        let legacy_full = format!("{legacy_base}:oauth-bridge-github");
        struct Cleanup(Vec<String>);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for profile in &self.0 {
                    let _ = mcp_credentials::run(Action::Clear, profile);
                }
            }
        }
        let _cleanup = Cleanup(vec![stable_full.clone(), legacy_full.clone()]);
        let _ = mcp_credentials::run(Action::Clear, &stable_full);
        let _ = mcp_credentials::run(Action::Clear, &legacy_full);
        let value = "fictitious-migration-probe-value-not-a-real-credential";
        mcp_credentials::run(Action::Store(value.to_string()), &legacy_full).unwrap();

        // The stable namespace is empty: the lookup must miss silently (Ok(None),
        // not an error), fall back to this instance's legacy profile, find the
        // credential there and copy it into the stable profile.
        let storage = Storage(Some(json!({"enabled":true, "autostart":false, "port":0}).to_string()));
        let (mut panel, _rx, wake_rx) = test_panel_with_profiles(Some(&storage), true, &stable_base, &legacy_base, Arc::new(mcp_credentials::run));
        assert!(panel.start_credential_job(CredentialJob::LoadOAuthBridge, Action::Lookup));
        wake_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        panel.poll(None);

        assert_eq!(
            mcp_credentials::run(Action::Lookup, &stable_full).unwrap(),
            Some(value.to_string()),
            "migration must copy the legacy credential into the stable profile"
        );
        assert_eq!(mcp_credentials::run(Action::Lookup, &legacy_full).unwrap(), Some(value.to_string()), "the legacy item must be left untouched");
    }
}
