#![allow(dead_code)]

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn home_dir() -> PathBuf {
    let h = env::var("HOME").unwrap_or_default();
    if h.is_empty() {
        eprintln!("HOME environment variable is unset");
        std::process::exit(1);
    }
    PathBuf::from(h)
}

pub fn repo_root() -> PathBuf {
    let candidate = env::var("RUST_SCRIPT_PATH")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| env::args().next().filter(|s| !s.is_empty()));
    if let Some(script) = candidate {
        let p = PathBuf::from(script);
        let abs = if p.is_absolute() {
            p
        } else {
            env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(p)
        };
        let resolved = abs.canonicalize().unwrap_or(abs);
        if let Some(root) = resolved.parent().and_then(Path::parent) {
            if root.join("workers").is_dir() {
                return root.to_path_buf();
            }
        }
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn read_secret_file_trim(path: &Path, label: &str) -> Result<String, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read {} ({}): {}", label, path.display(), e))?;
    let trimmed = raw.replace(['\r', '\n'], "");
    if trimmed.is_empty() {
        return Err(format!("{} missing ({})", label, path.display()));
    }
    Ok(trimmed)
}

pub fn unquote(val: &str) -> &str {
    let bytes = val.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"'))
    {
        &val[1..val.len() - 1]
    } else {
        val
    }
}

pub fn parse_env_content(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed
            .strip_prefix("export ")
            .map(str::trim)
            .unwrap_or(trimmed);
        if let Some(eq) = body.find('=') {
            let key = body[..eq].trim();
            if key.is_empty() {
                continue;
            }
            let val = unquote(body[eq + 1..].trim());
            map.insert(key.to_string(), val.to_string());
        }
    }
    map
}

pub fn load_env_file(path: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(path)
        .map(|s| parse_env_content(&s))
        .unwrap_or_default()
}

pub fn resolve_var(key: &str, maps: &[&BTreeMap<String, String>]) -> String {
    if let Ok(v) = env::var(key) {
        if !v.is_empty() {
            return v;
        }
    }
    for m in maps {
        if let Some(v) = m.get(key) {
            if !v.is_empty() {
                return v.clone();
            }
        }
    }
    String::new()
}

pub fn ensure_env_file_0600(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory {}: {}", parent.display(), e))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("failed to open {}: {}", path.display(), e))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod 0600 {}: {}", path.display(), e))?;
    Ok(())
}

pub fn append_env_kv_0600(path: &Path, key: &str, val: &str) -> Result<(), String> {
    ensure_env_file_0600(path)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("failed to open {} for append: {}", path.display(), e))?;
    writeln!(f, "{}={}", key, val)
        .map_err(|e| format!("failed to append {} to {}: {}", key, path.display(), e))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod 0600 {}: {}", path.display(), e))?;
    Ok(())
}

pub fn rand_hex(byte_len: usize) -> Result<String, String> {
    let mut f = fs::File::open("/dev/urandom")
        .map_err(|e| format!("failed to open /dev/urandom: {}", e))?;
    let mut buf = vec![0u8; byte_len];
    f.read_exact(&mut buf)
        .map_err(|e| format!("failed to read /dev/urandom: {}", e))?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(byte_len * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

pub fn ensure_or_generate_secret(
    key: &str,
    env_file: &Path,
    env_map: &BTreeMap<String, String>,
    byte_len: usize,
) -> Result<String, String> {
    let existing = resolve_var(key, &[env_map]);
    if !existing.is_empty() {
        return Ok(existing);
    }
    let generated = rand_hex(byte_len)?;
    append_env_kv_0600(env_file, key, &generated)?;
    Ok(generated)
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn json_string_object(fields: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&json_escape(k));
        out.push(':');
        out.push_str(&json_escape(v));
    }
    out.push('}');
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerBinding {
    DurableObject {
        name: String,
        class_name: String,
    },
    PlainText {
        name: String,
        text: String,
    },
    SecretText {
        name: String,
        text: String,
    },
    Service {
        name: String,
        service: String,
        environment: String,
    },
}

impl WorkerBinding {
    fn to_json(&self) -> String {
        match self {
            WorkerBinding::DurableObject { name, class_name } => format!(
                r#"{{"type":"durable_object_namespace","name":{},"class_name":{}}}"#,
                json_escape(name),
                json_escape(class_name)
            ),
            WorkerBinding::PlainText { name, text } => format!(
                r#"{{"type":"plain_text","name":{},"text":{}}}"#,
                json_escape(name),
                json_escape(text)
            ),
            WorkerBinding::SecretText { name, text } => format!(
                r#"{{"type":"secret_text","name":{},"text":{}}}"#,
                json_escape(name),
                json_escape(text)
            ),
            WorkerBinding::Service {
                name,
                service,
                environment,
            } => format!(
                r#"{{"type":"service","name":{},"service":{},"environment":{}}}"#,
                json_escape(name),
                json_escape(service),
                json_escape(environment)
            ),
        }
    }
}

pub fn build_worker_metadata(bindings: &[WorkerBinding], include_migrations: bool) -> String {
    let mut bindings_json = String::from("[");
    for (i, b) in bindings.iter().enumerate() {
        if i > 0 {
            bindings_json.push(',');
        }
        bindings_json.push_str(&b.to_json());
    }
    bindings_json.push(']');

    let mig = if include_migrations {
        r#","migrations":{"new_tag":"v1","new_sqlite_classes":["RateLimiter"]}"#
    } else {
        ""
    };

    format!(
        r#"{{"main_module":"worker.js","compatibility_date":"2026-11-01","observability":{{"enabled":true,"head_sampling_rate":1}},"bindings":{}{}}}"#,
        bindings_json, mig
    )
}

pub struct TempSecretFile {
    path: PathBuf,
}

impl TempSecretFile {
    pub fn create(prefix: &str, content: &[u8]) -> Result<Self, String> {
        let dir = env::temp_dir();
        let pid = std::process::id();
        for _ in 0..64 {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let candidate = dir.join(format!("{}-{}-{}-{}.json", prefix, pid, nanos, seq));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&candidate)
            {
                Ok(mut file) => {
                    if let Err(e) = file.write_all(content).and_then(|_| file.flush()) {
                        let _ = fs::remove_file(&candidate);
                        return Err(format!("failed to write temp metadata: {}", e));
                    }
                    return Ok(Self { path: candidate });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("failed to create temp metadata file: {}", e)),
            }
        }
        Err("failed to allocate unique temp metadata file".to_string())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSecretFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn format_curl_auth_config(api_token: &str) -> Result<String, String> {
    if api_token.is_empty() {
        return Err("cloudflare api-token missing".to_string());
    }
    if api_token
        .bytes()
        .any(|b| b == b'\r' || b == b'\n' || b == 0)
    {
        return Err("cloudflare api-token contains invalid control characters".to_string());
    }
    let escaped = api_token.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("header = \"Authorization: Bearer {}\"\n", escaped))
}

pub fn cf_curl(
    api_token: &str,
    extra_args: &[&str],
    ipv4_only: bool,
) -> Result<(u16, String), String> {
    let cfg = format_curl_auth_config(api_token)?;
    let mut cmd = Command::new("curl");
    cmd.arg("-q").arg("-sS");
    if ipv4_only {
        cmd.arg("-4");
    }
    cmd.arg("-K")
        .arg("-")
        .arg("-w")
        .arg("\n%{http_code}")
        .args(extra_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn curl: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(cfg.as_bytes())
            .map_err(|e| format!("failed to write curl config to stdin: {}", e))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("failed to wait for curl: {}", e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "curl exited with {}: {}",
            output.status,
            err.trim()
        ));
    }
    let raw = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, code_str) = match raw.rfind('\n') {
        Some(idx) => (&raw[..idx], raw[idx + 1..].trim()),
        None => ("", raw.trim()),
    };
    let status = code_str
        .parse::<u16>()
        .map_err(|_| format!("invalid HTTP status from curl: {:?}", code_str))?;
    Ok((status, body.to_string()))
}

pub fn jq_stdin(input: &str, args: &[&str]) -> Result<(bool, String), String> {
    let mut child = Command::new("jq")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn jq: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| format!("failed to write jq stdin: {}", e))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("failed to wait for jq: {}", e))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

pub fn validate_m2m_jwks(jwks: &str) -> Result<(), String> {
    let trimmed = jwks.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let (ok, _) = jq_stdin(trimmed, &["-e", r#"(.keys? // .) | type == "array""#])?;
    if !ok {
        return Err(r#"M2M_CLIENT_JWKS must be valid JSON array or {"keys":[...]}"#.to_string());
    }
    Ok(())
}

fn is_valid_redirect_origin(origin: &str) -> bool {
    if origin.is_empty()
        || origin.contains('#')
        || origin.contains('@')
        || origin.chars().any(char::is_whitespace)
        || origin.chars().any(char::is_control)
    {
        return false;
    }
    if let Some(rest) = origin.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("");
        return !host.is_empty();
    }
    if let Some(rest) = origin.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        let host = if let Some(bracketed) = authority.strip_prefix("[::1]") {
            if bracketed.is_empty() || bracketed.starts_with(':') {
                "[::1]"
            } else {
                ""
            }
        } else {
            authority.split(':').next().unwrap_or("")
        };
        return host == "localhost" || host == "127.0.0.1" || host == "[::1]";
    }
    false
}

pub fn validate_allowed_redirect_origins(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("ALLOWED_REDIRECT_ORIGINS must not be empty".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("ALLOWED_REDIRECT_ORIGINS contains invalid control characters".to_string());
    }
    let items: Vec<String> = if trimmed.starts_with('[') {
        let (ok, out) = jq_stdin(
            trimmed,
            &[
                "-er",
                r#"if type == "array" then .[] | if type == "string" then . else error("non-string") end else error("not-array") end"#,
            ],
        )?;
        if !ok {
            return Err(
                "ALLOWED_REDIRECT_ORIGINS JSON must be an array of origin strings".to_string(),
            );
        }
        out.lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    } else {
        trimmed
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };

    if items.is_empty() {
        return Err("ALLOWED_REDIRECT_ORIGINS must contain at least one valid origin".to_string());
    }
    for item in &items {
        if !is_valid_redirect_origin(item) {
            return Err(format!(
                "invalid origin in ALLOWED_REDIRECT_ORIGINS: {:?} (expected https://... or http://localhost|127.0.0.1|[::1])",
                item
            ));
        }
    }
    Ok(items)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerSettingsState {
    pub exists: bool,
    pub has_allowed_redirect_origins: bool,
}

pub fn parse_worker_settings_has_redirect_origins(settings_json: &str) -> Result<bool, String> {
    let (ok, out) = jq_stdin(
        settings_json,
        &[
            "-r",
            r#"((.result.bindings // []) | map(select(.name == "ALLOWED_REDIRECT_ORIGINS" and ((.text // "") | gsub("^\\s+|\\s+$"; "") != ""))) | length) > 0"#,
        ],
    )?;
    if !ok {
        return Err("failed to parse worker settings JSON".to_string());
    }
    Ok(out.trim() == "true")
}

pub fn inspect_worker_settings(
    api_token: &str,
    base: &str,
    worker: &str,
    ipv4_only: bool,
) -> Result<WorkerSettingsState, String> {
    let url = format!("{}/workers/scripts/{}/settings", base, worker);
    let (status, body) = cf_curl(api_token, &[&url], ipv4_only)?;
    match status {
        200 => {
            let has_origins = parse_worker_settings_has_redirect_origins(&body)?;
            Ok(WorkerSettingsState {
                exists: true,
                has_allowed_redirect_origins: has_origins,
            })
        }
        404 => Ok(WorkerSettingsState {
            exists: false,
            has_allowed_redirect_origins: false,
        }),
        other => Err(format!("unexpected worker settings status: {}", other)),
    }
}

pub fn check_allowed_redirect_origins_policy(
    worker: &str,
    env_file: &Path,
    local_value: &str,
    live_has_origins: bool,
    allow_empty: bool,
) -> Result<Option<String>, String> {
    let trimmed = local_value.trim();
    if !trimmed.is_empty() {
        validate_allowed_redirect_origins(trimmed)?;
        return Ok(Some(trimmed.to_string()));
    }
    if allow_empty {
        if live_has_origins {
            eprintln!(
                "WARN: ALLOW_EMPTY_REDIRECT_ORIGINS=1 set; clearing existing ALLOWED_REDIRECT_ORIGINS on {}",
                worker
            );
        }
        return Ok(None);
    }
    if live_has_origins {
        Err(format!(
            "refusing to deploy {}: live worker currently has ALLOWED_REDIRECT_ORIGINS configured, \
             but local ALLOWED_REDIRECT_ORIGINS is unset (deploying would strip it and break OAuth /register and /authorize). \
             Set ALLOWED_REDIRECT_ORIGINS in {} (or environment), or set ALLOW_EMPTY_REDIRECT_ORIGINS=1 to intentionally clear it.",
            worker,
            env_file.display()
        ))
    } else {
        Err(format!(
            "refusing to deploy {}: ALLOWED_REDIRECT_ORIGINS is unset \
             (workers/mcp-gateway fails closed on OAuth /register and /authorize without it). \
             Set ALLOWED_REDIRECT_ORIGINS in {} (or environment), or set ALLOW_EMPTY_REDIRECT_ORIGINS=1 for M2M-only deployments.",
            worker,
            env_file.display()
        ))
    }
}

pub struct McpGatewaySpec<'a> {
    pub worker: &'a str,
    pub domain: &'a str,
    pub zone: &'a str,
    pub upstream_url: &'a str,
    pub upstream_headers_json: String,
    pub allowed_tools_json: &'a str,
    pub env_file: &'a Path,
    pub approval_code: String,
    pub token_secret: String,
    pub cli_token: String,
    pub m2m_client_jwks: String,
    pub token_version: String,
    pub allowed_redirect_origins: String,
    pub allow_empty_redirect_origins: bool,
    pub upstream_service_name: String,
    pub upstream_service_env: String,
    pub ipv4_only: bool,
}

pub fn build_mcp_gateway_bindings(
    spec: &McpGatewaySpec<'_>,
    resolved_redirect_origins: Option<&str>,
) -> Vec<WorkerBinding> {
    let mut bindings = vec![
        WorkerBinding::DurableObject {
            name: "RATE_LIMITER".to_string(),
            class_name: "RateLimiter".to_string(),
        },
        WorkerBinding::PlainText {
            name: "UPSTREAM_URL".to_string(),
            text: spec.upstream_url.to_string(),
        },
        WorkerBinding::SecretText {
            name: "UPSTREAM_HEADERS".to_string(),
            text: spec.upstream_headers_json.clone(),
        },
        WorkerBinding::PlainText {
            name: "ALLOWED_TOOLS".to_string(),
            text: spec.allowed_tools_json.to_string(),
        },
        WorkerBinding::SecretText {
            name: "APPROVAL_CODE".to_string(),
            text: spec.approval_code.clone(),
        },
        WorkerBinding::SecretText {
            name: "TOKEN_SECRET".to_string(),
            text: spec.token_secret.clone(),
        },
    ];
    if !spec.cli_token.is_empty() {
        bindings.push(WorkerBinding::SecretText {
            name: "CLI_TOKEN".to_string(),
            text: spec.cli_token.clone(),
        });
    }
    if !spec.m2m_client_jwks.is_empty() {
        bindings.push(WorkerBinding::PlainText {
            name: "M2M_CLIENT_JWKS".to_string(),
            text: spec.m2m_client_jwks.clone(),
        });
    }
    if !spec.token_version.is_empty() {
        bindings.push(WorkerBinding::PlainText {
            name: "TOKEN_VERSION".to_string(),
            text: spec.token_version.clone(),
        });
    }
    if let Some(origins) = resolved_redirect_origins {
        bindings.push(WorkerBinding::PlainText {
            name: "ALLOWED_REDIRECT_ORIGINS".to_string(),
            text: origins.to_string(),
        });
    }
    if !spec.upstream_service_name.is_empty() {
        let env_name = if spec.upstream_service_env.is_empty() {
            "production"
        } else {
            &spec.upstream_service_env
        };
        bindings.push(WorkerBinding::Service {
            name: "UPSTREAM_SERVICE".to_string(),
            service: spec.upstream_service_name.clone(),
            environment: env_name.to_string(),
        });
    }
    bindings
}

fn load_cloudflare_write_token(home: &Path) -> Result<String, String> {
    if let Ok(tok) = env::var("CLOUDFLARE_WRITE_TOKEN") {
        let trimmed = tok.replace(['\r', '\n'], "");
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
    }
    let write_path = env::var("CLOUDFLARE_WRITE_TOKEN_FILE")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/cloudflare/api-token-write"));
    if fs::symlink_metadata(&write_path).is_ok() {
        return read_secret_file_trim(&write_path, "cloudflare api-token-write");
    }
    if let Ok(tok) = env::var("CLOUDFLARE_API_TOKEN") {
        let trimmed = tok.replace(['\r', '\n'], "");
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
    }
    let read_path = env::var("CLOUDFLARE_TOKEN_FILE")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/cloudflare/api-token"));
    read_secret_file_trim(&read_path, "cloudflare api-token-write/api-token")
}

pub fn load_cloudflare_creds(home: &Path) -> Result<(String, String), String> {
    let key = load_cloudflare_write_token(home)?;
    let acct = match env::var("CF_ACCOUNT_ID") {
        Ok(v) if !v.replace(['\r', '\n'], "").is_empty() => v.replace(['\r', '\n'], ""),
        _ => read_secret_file_trim(
            &home.join(".config/cloudflare/account-id"),
            "cloudflare account-id",
        )?,
    };
    Ok((key, acct))
}

pub fn fetch_zone_id(api_token: &str, zone: &str, ipv4_only: bool) -> Result<String, String> {
    let url = format!("https://api.cloudflare.com/client/v4/zones?name={}", zone);
    let (status, body) = cf_curl(api_token, &[&url], ipv4_only)?;
    if status != 200 {
        return Err(format!("zones lookup failed with HTTP {}", status));
    }
    let (_, zid) = jq_stdin(&body, &["-r", ".result[0].id // empty"])?;
    let zid = zid.trim().to_string();
    if zid.is_empty() {
        return Err("zone id unavailable".to_string());
    }
    Ok(zid)
}

pub fn deploy_worker_and_domain(
    api_token: &str,
    acct: &str,
    worker: &str,
    domain: &str,
    zone: &str,
    worker_src: &Path,
    bindings: &[WorkerBinding],
    include_migrations: bool,
    ipv4_only: bool,
) -> Result<(), String> {
    if !worker_src.is_file() {
        return Err(format!("worker source missing: {}", worker_src.display()));
    }
    let zid = fetch_zone_id(api_token, zone, ipv4_only)?;
    let base = format!("https://api.cloudflare.com/client/v4/accounts/{}", acct);

    let metadata_json = build_worker_metadata(bindings, include_migrations);
    let meta_file =
        TempSecretFile::create(&format!("cf-meta-{}", worker), metadata_json.as_bytes())?;

    println!("== deploy {} (migrations={})", worker, include_migrations);
    let deploy_url = format!("{}/workers/scripts/{}", base, worker);
    let meta_form = format!(
        "metadata=@{};type=application/json",
        meta_file.path().display()
    );
    let src_form = format!(
        "worker.js=@{};filename=worker.js;type=application/javascript+module",
        worker_src.display()
    );
    let (_, resp) = cf_curl(
        api_token,
        &["-X", "PUT", &deploy_url, "-F", &meta_form, "-F", &src_form],
        ipv4_only,
    )?;
    drop(meta_file);

    let (_, summary) = jq_stdin(&resp, &["-c", "{success, errors}"])?;
    if summary.trim().is_empty() {
        let end = resp.len().min(300);
        println!("{}", &resp[..end]);
    } else {
        print!("{}", summary);
    }
    let (ok, _) = jq_stdin(&resp, &["-e", ".success == true"])?;
    if !ok {
        return Err(format!("worker deploy failed for {}", worker));
    }

    println!("== custom domain");
    let dom_body = json_string_object(&[
        ("zone_id", &zid),
        ("hostname", domain),
        ("service", worker),
        ("environment", "production"),
    ]);
    let dom_url = format!("{}/workers/domains", base);
    let (_, dom_resp) = cf_curl(
        api_token,
        &[
            "-X",
            "PUT",
            &dom_url,
            "-H",
            "Content-Type: application/json",
            "--data",
            &dom_body,
        ],
        ipv4_only,
    )?;
    let (_, dom_summary) = jq_stdin(
        &dom_resp,
        &["-c", "{success, errors, hostname: .result.hostname}"],
    )?;
    if !dom_summary.trim().is_empty() {
        print!("{}", dom_summary);
    }
    let (dom_ok, _) = jq_stdin(&dom_resp, &["-e", ".success == true"])?;
    if !dom_ok {
        return Err(format!("custom domain binding failed for {}", domain));
    }

    Ok(())
}

pub fn deploy_mcp_gateway(spec: McpGatewaySpec<'_>) -> Result<(), String> {
    validate_m2m_jwks(&spec.m2m_client_jwks)?;
    if !spec.allowed_redirect_origins.trim().is_empty() {
        validate_allowed_redirect_origins(&spec.allowed_redirect_origins)?;
    }

    let home = home_dir();
    let (api_token, acct) = load_cloudflare_creds(&home)?;
    let base = format!("https://api.cloudflare.com/client/v4/accounts/{}", acct);

    let settings = inspect_worker_settings(&api_token, &base, spec.worker, spec.ipv4_only)?;
    let resolved_origins = check_allowed_redirect_origins_policy(
        spec.worker,
        spec.env_file,
        &spec.allowed_redirect_origins,
        settings.has_allowed_redirect_origins,
        spec.allow_empty_redirect_origins,
    )?;

    let include_migrations = !settings.exists;
    let bindings = build_mcp_gateway_bindings(&spec, resolved_origins.as_deref());
    let worker_src = repo_root().join("workers/mcp-gateway/worker.js");

    deploy_worker_and_domain(
        &api_token,
        &acct,
        spec.worker,
        spec.domain,
        spec.zone,
        &worker_src,
        &bindings,
        include_migrations,
        spec.ipv4_only,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquote_removes_matching_quotes() {
        assert_eq!(unquote("\"hello\""), "hello");
        assert_eq!(unquote("'hello'"), "hello");
        assert_eq!(unquote("\"mismatch'"), "\"mismatch'");
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(unquote("\"\""), "");
    }

    #[test]
    fn parse_env_content_handles_comments_export_and_quotes() {
        let input = r#"
# comment
export FOO=bar
BAZ="hello world"
QUOTED='single'
EMPTY=
INVALID_LINE
SPACED = value
"#;
        let map = parse_env_content(input);
        assert_eq!(map.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(map.get("BAZ").map(String::as_str), Some("hello world"));
        assert_eq!(map.get("QUOTED").map(String::as_str), Some("single"));
        assert_eq!(map.get("EMPTY").map(String::as_str), Some(""));
        assert!(!map.contains_key("INVALID_LINE"));
        assert_eq!(map.get("SPACED").map(String::as_str), Some("value"));
    }

    #[test]
    fn json_escape_escapes_control_and_quotes() {
        assert_eq!(json_escape("a\"b\\c\n\r\t"), "\"a\\\"b\\\\c\\n\\r\\t\"");
        assert_eq!(json_escape("plain"), "\"plain\"");
    }

    #[test]
    fn json_string_object_escapes_keys_and_values() {
        let out = json_string_object(&[("k\"ey", "v\nalue"), ("plain", "ok")]);
        assert_eq!(out, "{\"k\\\"ey\":\"v\\nalue\",\"plain\":\"ok\"}");
    }

    #[test]
    fn format_curl_auth_config_builds_bearer_header() {
        let cfg = format_curl_auth_config("token-123").unwrap();
        assert_eq!(cfg, "header = \"Authorization: Bearer token-123\"\n");
        let escaped = format_curl_auth_config("tok\"en").unwrap();
        assert_eq!(escaped, "header = \"Authorization: Bearer tok\\\"en\"\n");
        assert!(format_curl_auth_config("bad\n token").is_err());
        assert!(format_curl_auth_config("").is_err());
    }

    #[test]
    fn redirect_origin_validation_accepts_expected_forms() {
        assert!(is_valid_redirect_origin("https://example.com"));
        assert!(is_valid_redirect_origin("https://example.com/callback"));
        assert!(is_valid_redirect_origin("http://localhost"));
        assert!(is_valid_redirect_origin("http://localhost:8787"));
        assert!(is_valid_redirect_origin("http://127.0.0.1:3000"));
        assert!(is_valid_redirect_origin("http://[::1]:3000"));
        assert!(!is_valid_redirect_origin("http://example.com"));
        assert!(!is_valid_redirect_origin("https://"));
        assert!(!is_valid_redirect_origin("https://evil@example.com"));
        assert!(!is_valid_redirect_origin("ftp://localhost"));
    }

    #[test]
    fn validate_allowed_redirect_origins_rejects_empty_and_invalid() {
        assert!(validate_allowed_redirect_origins("").is_err());
        assert!(validate_allowed_redirect_origins("http://example.com").is_err());
        let ok = validate_allowed_redirect_origins("https://a.example, http://localhost:3000").unwrap();
        assert_eq!(ok, vec!["https://a.example", "http://localhost:3000"]);
    }
}
