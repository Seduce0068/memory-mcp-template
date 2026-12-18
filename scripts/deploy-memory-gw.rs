#!/usr/bin/env rust-script
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const METADATA_JQ_FILTER: &str = r#"{main_module:"worker.js", compatibility_date:"2026-11-01", observability:{enabled:true, head_sampling_rate:1}, bindings:[{type:"durable_object_namespace", name:"RATE_LIMITER", class_name:"RateLimiter"},{type:"plain_text", name:"UPSTREAM_URL", text:$url},{type:"secret_text", name:"UPSTREAM_HEADERS", text:$hd},{type:"plain_text", name:"ALLOWED_TOOLS", text:$tl},{type:"secret_text", name:"APPROVAL_CODE", text:$ac},{type:"secret_text", name:"TOKEN_SECRET", text:$ts},{type:"plain_text", name:"ALLOWED_REDIRECT_ORIGINS", text:$aro}]}"#;

const ALLOWED_REDIRECT_ORIGINS_ERR: &str =
    "ALLOWED_REDIRECT_ORIGINS missing (e.g. export ALLOWED_REDIRECT_ORIGINS='https://client.example.com')";

struct TempFileGuard(String);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

fn home() -> String {
    env::var("HOME").unwrap_or_default()
}

fn read_trim(path: &str) -> String {
    fs::read_to_string(path)
        .map(|s| s.replace(['\r', '\n'], ""))
        .unwrap_or_default()
}

fn strip_matching_quotes(val: &str) -> &str {
    if val.len() >= 2
        && ((val.starts_with('\'') && val.ends_with('\''))
            || (val.starts_with('"') && val.ends_with('"')))
    {
        &val[1..val.len() - 1]
    } else {
        val
    }
}

fn parse_env_content(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").map(str::trim_start).unwrap_or(trimmed);
        if let Some(eq) = body.find('=') {
            let key = body[..eq].trim();
            if key.is_empty() {
                continue;
            }
            let val = strip_matching_quotes(body[eq + 1..].trim());
            map.insert(key.to_string(), val.to_string());
        }
    }
    map
}

fn load_env_file(path: &str, out: &mut HashMap<String, String>) {
    if let Ok(content) = fs::read_to_string(path) {
        for (k, v) in parse_env_content(&content) {
            out.insert(k, v);
        }
    }
}

fn resolve_env_value(
    key: &str,
    file_env: &HashMap<String, String>,
    proc_env: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    file_env.get(key).cloned().or_else(|| proc_env(key))
}

fn validate_non_empty(val: Option<&str>, err_msg: &str) -> Result<String, String> {
    match val.map(str::trim) {
        Some(v) if !v.is_empty() => Ok(v.to_string()),
        _ => Err(err_msg.to_string()),
    }
}

fn validate_allowed_redirect_origins(val: Option<&str>) -> Result<String, String> {
    validate_non_empty(val, ALLOWED_REDIRECT_ORIGINS_ERR)
}

fn build_metadata_jq_args(
    upstream_url: &str,
    headers: &str,
    tools: &str,
    approval_code: &str,
    token_secret: &str,
    allowed_redirect_origins: &str,
) -> Vec<String> {
    vec![
        "-n".to_string(),
        "--arg".to_string(),
        "url".to_string(),
        upstream_url.to_string(),
        "--arg".to_string(),
        "hd".to_string(),
        headers.to_string(),
        "--arg".to_string(),
        "tl".to_string(),
        tools.to_string(),
        "--arg".to_string(),
        "ac".to_string(),
        approval_code.to_string(),
        "--arg".to_string(),
        "ts".to_string(),
        token_secret.to_string(),
        "--arg".to_string(),
        "aro".to_string(),
        allowed_redirect_origins.to_string(),
        METADATA_JQ_FILTER.to_string(),
    ]
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn jq_stdin(input: &str, args: &[&str]) -> String {
    let mut child = match Command::new("jq")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    child
        .wait_with_output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn fail(msg: &str) -> ! {
    eprintln!("{}", msg);
    std::process::exit(1);
}

fn main() {
    let home = home();
    let key = read_trim(&format!("{}/.config/cloudflare/api-token", home));
    let acct = read_trim(&format!("{}/.config/cloudflare/account-id", home));
    if key.is_empty() {
        fail("Cloudflare api-token missing");
    }
    if acct.is_empty() {
        fail("Cloudflare account-id missing");
    }
    let base = format!("https://api.cloudflare.com/client/v4/accounts/{}", acct);
    let worker = "memory-gw";
    let domain = "memory-gw.example.invalid";
    let zone = "example.invalid";

    let script = env::args().next().unwrap_or_default();
    let script_dir = Path::new(&script)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let src = script_dir
        .parent()
        .map(|p| p.join("workers/mcp-gateway/worker.js"))
        .unwrap_or_else(|| PathBuf::from("workers/mcp-gateway/worker.js"))
        .display()
        .to_string();

    let mut file_env = HashMap::new();
    let mem_env = format!("{}/.config/cloudflare/memory-mcp.env", home);
    load_env_file(&mem_env, &mut file_env);

    let proc_env = |k: &str| env::var(k).ok();
    let memory_token = match validate_non_empty(
        resolve_env_value("MEMORY_TOKEN", &file_env, proc_env).as_deref(),
        "MEMORY_TOKEN missing",
    ) {
        Ok(v) => v,
        Err(e) => fail(&e),
    };

    let allowed_redirect_origins = match validate_allowed_redirect_origins(
        resolve_env_value("ALLOWED_REDIRECT_ORIGINS", &file_env, proc_env).as_deref(),
    ) {
        Ok(v) => v,
        Err(e) => fail(&e),
    };

    let gw_env = format!("{}/.config/cloudflare/memory-gw.env", home);
    if Path::new(&gw_env).is_file() {
        load_env_file(&gw_env, &mut file_env);
    }

    let approval = match resolve_env_value("APPROVAL_CODE", &file_env, proc_env) {
        Some(v) if !v.trim().is_empty() => v,
        _ => {
            let code = Command::new("openssl")
                .args(["rand", "-hex", "6"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if code.is_empty() {
                fail("failed to generate APPROVAL_CODE");
            }
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&gw_env)
                .and_then(|mut f| writeln!(f, "APPROVAL_CODE={}", code));
            code
        }
    };

    let token_secret = match resolve_env_value("TOKEN_SECRET", &file_env, proc_env) {
        Some(v) if !v.trim().is_empty() => v,
        _ => {
            let sec = Command::new("openssl")
                .args(["rand", "-hex", "32"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if sec.is_empty() {
                fail("failed to generate TOKEN_SECRET");
            }
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&gw_env)
                .and_then(|mut f| writeln!(f, "TOKEN_SECRET={}", sec));
            sec
        }
    };
    let _ = Command::new("chmod").args(["600", &gw_env]).status();

    let tools = r#"["create_entities","create_relations","add_observations","delete_entities","delete_observations","delete_relations","read_graph","search_nodes","open_nodes"]"#;
    let headers = Command::new("jq")
        .args([
            "-cn",
            "--arg",
            "t",
            &memory_token,
            r#"{"Authorization":("Bearer "+$t)}"#,
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if headers.is_empty() {
        fail("failed to build UPSTREAM_HEADERS via jq");
    }

    let zout = Command::new("curl")
        .args([
            "-sS",
            "-H",
            &format!("Authorization: Bearer {}", key),
            &format!("https://api.cloudflare.com/client/v4/zones?name={}", zone),
        ])
        .output();
    let zbody = zout
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let zid = jq_stdin(&zbody, &["-r", ".result[0].id // empty"])
        .trim()
        .to_string();
    if zid.is_empty() {
        fail("zone id unavailable");
    }

    let meta = Command::new("mktemp")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if meta.is_empty() {
        fail("mktemp failed");
    }
    let _meta_guard = TempFileGuard(meta.clone());
    let f = fs::File::create(&meta).unwrap_or_else(|e| fail(&format!("failed to open temp metadata: {}", e)));
    let jq_args = build_metadata_jq_args(
        "https://memory-mcp.example.invalid/mcp",
        &headers,
        tools,
        &approval,
        &token_secret,
        &allowed_redirect_origins,
    );
    let jq_status = Command::new("jq").args(&jq_args).stdout(f).status();
    if !matches!(jq_status, Ok(s) if s.success()) {
        fail("failed to render worker metadata via jq");
    }
    let _ = Command::new("chmod").args(["600", &meta]).status();

    println!("== deploy {}", worker);
    let resp = Command::new("curl")
        .args([
            "-sS",
            "-X",
            "PUT",
            &format!("{}/workers/scripts/{}", base, worker),
        ])
        .arg("-H")
        .arg(format!("Authorization: Bearer {}", key))
        .arg("-F")
        .arg(format!("metadata=@{};type=application/json", meta))
        .arg("-F")
        .arg(format!(
            "worker.js=@{};filename=worker.js;type=application/javascript+module",
            src
        ))
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let filtered = jq_stdin(&resp, &["-c", "{success, errors}"]);
    if filtered.trim().is_empty() {
        print!("{}", truncate_utf8(&resp, 300));
    } else {
        print!("{}", filtered);
    }

    println!("== custom domain");
    let jqdom = Command::new("jq")
        .args([
            "-n",
            "--arg",
            "z",
            &zid,
            "--arg",
            "h",
            domain,
            "--arg",
            "s",
            worker,
            r#"{zone_id:$z, hostname:$h, service:$s, environment:"production"}"#,
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let dom_resp = Command::new("curl")
        .args(["-sS", "-X", "PUT", &format!("{}/workers/domains", base)])
        .arg("-H")
        .arg(format!("Authorization: Bearer {}", key))
        .arg("-H")
        .arg("Content-Type: application/json")
        .arg("--data")
        .arg(&jqdom)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let _ = jq_stdin(
        &dom_resp,
        &["-c", "{success, errors, hostname: .result.hostname}"],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_redirect_origins_rejects_missing_and_blank() {
        assert!(validate_allowed_redirect_origins(None).is_err());
        assert!(validate_allowed_redirect_origins(Some("")).is_err());
        assert!(validate_allowed_redirect_origins(Some("   \t\n  ")).is_err());
    }

    #[test]
    fn allowed_redirect_origins_accepts_non_empty_and_trims() {
        assert_eq!(
            validate_allowed_redirect_origins(Some("https://client.example.com")).unwrap(),
            "https://client.example.com"
        );
        assert_eq!(
            validate_allowed_redirect_origins(Some(
                "  https://a.example.com,https://b.example.com  "
            ))
            .unwrap(),
            "https://a.example.com,https://b.example.com"
        );
        assert_eq!(
            validate_allowed_redirect_origins(Some(r#"["https://a.example.com"]"#)).unwrap(),
            r#"["https://a.example.com"]"#
        );
    }

    #[test]
    fn parse_env_content_handles_comments_exports_and_quotes() {
        let raw = r#"
# comment line
MEMORY_TOKEN=tok_abc=123
export ALLOWED_REDIRECT_ORIGINS='https://client.example.com'
QUOTED="double quoted"
EMPTY=
"#;
        let parsed = parse_env_content(raw);
        assert_eq!(parsed.get("MEMORY_TOKEN").map(String::as_str), Some("tok_abc=123"));
        assert_eq!(
            parsed.get("ALLOWED_REDIRECT_ORIGINS").map(String::as_str),
            Some("https://client.example.com")
        );
        assert_eq!(parsed.get("QUOTED").map(String::as_str), Some("double quoted"));
        assert_eq!(parsed.get("EMPTY").map(String::as_str), Some(""));
    }

    #[test]
    fn resolve_env_value_prefers_file_then_process_env() {
        let mut file_env = HashMap::new();
        file_env.insert("MEMORY_TOKEN".to_string(), "from-file".to_string());
        let proc_env = |k: &str| match k {
            "MEMORY_TOKEN" => Some("from-proc".to_string()),
            "ALLOWED_REDIRECT_ORIGINS" => Some("https://client.example.com".to_string()),
            _ => None,
        };
        assert_eq!(
            resolve_env_value("MEMORY_TOKEN", &file_env, proc_env).as_deref(),
            Some("from-file")
        );
        assert_eq!(
            resolve_env_value("ALLOWED_REDIRECT_ORIGINS", &file_env, proc_env).as_deref(),
            Some("https://client.example.com")
        );
        assert_eq!(resolve_env_value("MISSING", &file_env, proc_env), None);
    }

    #[test]
    fn metadata_jq_binds_allowed_redirect_origins_as_plain_text() {
        let args = build_metadata_jq_args(
            "https://memory-mcp.example.invalid/mcp",
            r#"{"Authorization":"Bearer test"}"#,
            r#"["read_graph"]"#,
            "code123",
            "sec456",
            "https://client.example.com,https://alt.example.com",
        );
        let out = Command::new("jq")
            .args(&args)
            .output()
            .expect("jq must be installed to run metadata test");
        assert!(out.status.success(), "jq exited with {:?}", out.status);
        let json = String::from_utf8(out.stdout).expect("valid utf-8 jq output");
        let extracted = jq_stdin(
            &json,
            &[
                "-r",
                r#".bindings[] | select(.name == "ALLOWED_REDIRECT_ORIGINS") | "\(.type)|\(.text)""#,
            ],
        );
        assert_eq!(
            extracted.trim(),
            "plain_text|https://client.example.com,https://alt.example.com"
        );
    }

    #[test]
    fn truncate_utf8_respects_char_boundaries() {
        assert_eq!(truncate_utf8("hello", 10), "hello");
        assert_eq!(truncate_utf8("hello", 3), "hel");
        assert_eq!(truncate_utf8("あいう", 4), "あ");
        assert_eq!(truncate_utf8("あいう", 2), "");
    }
}
