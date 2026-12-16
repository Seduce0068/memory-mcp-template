#!/usr/bin/env rust-script
#![forbid(unsafe_code)]

use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::io::Write;
use std::process::{Command, Stdio};

fn home() -> String {
    match env::var("HOME") {
        Ok(v) if !v.is_empty() => v,
        _ => { eprintln!("HOME is not set or empty"); std::process::exit(1); }
    }
}
fn read_trim(path: &str) -> String { fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default() }
fn source_env(path: &str) {
    if let Ok(s) = fs::read_to_string(path) {
        for line in s.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') { continue; }
            if let Some(eq) = t.find('=') { env::set_var(&t[..eq], &t[eq + 1..]); }
        }
    }
}
fn jq_stdin(input: &str, args: &[&str]) -> String {
    let mut child = match Command::new("jq").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(c) => c, Err(_) => return String::new(),
    };
    if let Some(mut stdin) = child.stdin.take() { let _ = stdin.write_all(input.as_bytes()); }
    child.wait_with_output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

fn main() {
    let home = home();
    let key = read_trim(&format!("{}/.config/cloudflare/api-token", home));
    let acct = read_trim(&format!("{}/.config/cloudflare/account-id", home));
    if key.is_empty() || acct.is_empty() { eprintln!("cloudflare api-token or account-id missing"); std::process::exit(1); }
    let base = format!("https://api.cloudflare.com/client/v4/accounts/{}", acct);
    let worker = "memory-gw";
    let domain = "memory-gw.example.invalid";
    let zone = "example.invalid";

    let script = env::args().next().unwrap_or_default();
    let script_dir = std::path::Path::new(&script).parent().map(|p| p.to_path_buf()).unwrap_or_else(|| std::path::PathBuf::from("."));
    let src = script_dir.parent().map(|p| p.join("workers/mcp-gateway/worker.js")).unwrap_or_else(|| std::path::PathBuf::from("workers/mcp-gateway/worker.js")).display().to_string();

    let mem_env = format!("{}/.config/cloudflare/memory-mcp.env", home);
    source_env(&mem_env);
    let memory_token = env::var("MEMORY_TOKEN").unwrap_or_default();
    if memory_token.is_empty() { eprintln!("MEMORY_TOKEN missing"); std::process::exit(1); }

    let gw_env = format!("{}/.config/cloudflare/memory-gw.env", home);
    if std::path::Path::new(&gw_env).is_file() { source_env(&gw_env); }
    let approval = match env::var("APPROVAL_CODE") { Ok(v) if !v.is_empty() => v, _ => {
        let code = Command::new("openssl").args(["rand","-hex","6"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        if code.is_empty() { eprintln!("failed to generate APPROVAL_CODE"); std::process::exit(1); }
        let mut opts = fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let _ = opts.open(&gw_env).and_then(|mut f| writeln!(f, "APPROVAL_CODE={}", code));
        code
    }};
    env::set_var("APPROVAL_CODE", &approval);
    let token_secret = match env::var("TOKEN_SECRET") { Ok(v) if !v.is_empty() => v, _ => {
        let sec = Command::new("openssl").args(["rand","-hex","32"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        if sec.is_empty() { eprintln!("failed to generate TOKEN_SECRET"); std::process::exit(1); }
        let mut opts = fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let _ = opts.open(&gw_env).and_then(|mut f| writeln!(f, "TOKEN_SECRET={}", sec));
        sec
    }};
    env::set_var("TOKEN_SECRET", &token_secret);
    let allowed_redirect_origins = match env::var("ALLOWED_REDIRECT_ORIGINS") { Ok(v) if !v.trim().is_empty() => v, _ => {
        eprintln!("ALLOWED_REDIRECT_ORIGINS missing (required: redirect allowlist, e.g. https://client.example.com)");
        std::process::exit(1);
    }};
    let _ = Command::new("chmod").args(["600","--",&gw_env]).status();

    let tools = r#"["create_entities","create_relations","add_observations","delete_entities","delete_observations","delete_relations","read_graph","search_nodes","open_nodes"]"#;
    let headers = Command::new("jq").args(["-cn","--arg","t",&memory_token,r#"{"Authorization":("Bearer "+$t)}"#]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();

    let zout = Command::new("curl").args(["-sS","-H",&format!("Authorization: Bearer {}",key),&format!("https://api.cloudflare.com/client/v4/zones?name={}",zone)]).output();
    let zbody = zout.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let zid = jq_stdin(&zbody, &["-r",".result[0].id // empty"]).trim().to_string();
    if zid.is_empty() { eprintln!("zone id unavailable"); std::process::exit(1); }

    let meta = Command::new("mktemp").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let filter = r#"{main_module:"worker.js", compatibility_date:"2026-11-01", observability:{enabled:true, head_sampling_rate:1}, bindings:[{type:"durable_object_namespace", name:"RATE_LIMITER", class_name:"RateLimiter"},{type:"plain_text", name:"UPSTREAM_URL", text:$url},{type:"secret_text", name:"UPSTREAM_HEADERS", text:$hd},{type:"plain_text", name:"ALLOWED_TOOLS", text:$tl},{type:"secret_text", name:"APPROVAL_CODE", text:$ac},{type:"secret_text", name:"TOKEN_SECRET", text:$ts},{type:"plain_text", name:"ALLOWED_REDIRECT_ORIGINS", text:$aro}]}"#;
    if meta.is_empty() { eprintln!("mktemp failed"); std::process::exit(1); }
    let f = fs::File::create(&meta).unwrap_or_else(|e| { eprintln!("failed to open temp file {}: {}", meta, e); std::process::exit(1); });
    let _ = Command::new("jq").args(["-n","--arg","url","https://memory-mcp.example.invalid/mcp","--arg","hd",&headers,"--arg","tl",tools,"--arg","ac",&approval,"--arg","ts",&token_secret,"--arg","aro",&allowed_redirect_origins,filter]).stdout(f).status();
    let _ = Command::new("chmod").args(["600","--",&meta]).status();

    println!("== deploy {}", worker);
    let resp = Command::new("curl").args(["-sS","-X","PUT",&format!("{}/workers/scripts/{}",base,worker)]).arg("-H").arg(format!("Authorization: Bearer {}",key)).arg("-F").arg(format!("metadata=@{};type=application/json",meta)).arg("-F").arg(format!("worker.js=@{};filename=worker.js;type=application/javascript+module",src)).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let filtered = jq_stdin(&resp, &["-c","{success, errors}"]);
    if filtered.trim().is_empty() { let preview: String = resp.chars().take(300).collect(); print!("{}", preview); } else { print!("{}", filtered); }
    let _ = fs::remove_file(&meta);

    println!("== custom domain");
    let jqdom = Command::new("jq").args(["-n","--arg","z",&zid,"--arg","h",domain,"--arg","s",worker,r#"{zone_id:$z, hostname:$h, service:$s, environment:"production"}"#]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let dom_resp = Command::new("curl").args(["-sS","-X","PUT",&format!("{}/workers/domains",base)]).arg("-H").arg(format!("Authorization: Bearer {}",key)).arg("-H").arg("Content-Type: application/json").arg("--data").arg(&jqdom).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let _ = jq_stdin(&dom_resp, &["-c","{success, errors, hostname: .result.hostname}"]);
}
