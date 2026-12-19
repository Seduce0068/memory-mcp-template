#!/usr/bin/env rust-script
#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const METADATA_JQ_FILTER: &str = r#"{main_module:"worker.js", compatibility_date:"2026-11-01", observability:{enabled:true, head_sampling_rate:1}, bindings:[{type:"durable_object_namespace", name:"MEMORY", class_name:"MemoryStore"},{type:"durable_object_namespace", name:"RATE_LIMITER", class_name:"RateLimiter"},{type:"secret_text", name:"MEMORY_TOKEN", text:$t}]}"#;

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

fn parse_memory_token(content: &str) -> Option<String> {
    let mut token = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(trimmed);
        if let Some(eq) = body.find('=') {
            if body[..eq].trim() == "MEMORY_TOKEN" {
                let val = strip_matching_quotes(body[eq + 1..].trim());
                if !val.is_empty() {
                    token = Some(val.to_string());
                }
            }
        }
    }
    token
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
    let worker = "memory-mcp";
    let domain = "memory-mcp.example.invalid";
    let zone = "example.invalid";

    let script = env::args().next().unwrap_or_default();
    let script_dir = Path::new(&script)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let src = script_dir
        .parent()
        .map(|p| p.join("workers/memory-mcp/worker.js"))
        .unwrap_or_else(|| PathBuf::from("workers/memory-mcp/worker.js"))
        .display()
        .to_string();

    let env_file = format!("{}/.config/cloudflare/memory-mcp.env", home);
    let mut memory_token = if Path::new(&env_file).is_file() {
        fs::read_to_string(&env_file)
            .ok()
            .and_then(|s| parse_memory_token(&s))
            .unwrap_or_default()
    } else {
        String::new()
    };
    if memory_token.is_empty() {
        memory_token = Command::new("openssl")
            .args(["rand", "-hex", "32"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if memory_token.is_empty() {
            fail("failed to generate MEMORY_TOKEN");
        }
        let content = format!("MEMORY_TOKEN={}\n", memory_token);
        if let Err(e) = fs::write(&env_file, content) {
            fail(&format!("failed to write {}: {}", env_file, e));
        }
    }
    let _ = Command::new("chmod").args(["600", &env_file]).status();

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
    let jq_status = Command::new("jq")
        .args(["-n", "--arg", "t", &memory_token, METADATA_JQ_FILTER])
        .stdout(f)
        .status();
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
    fn parse_memory_token_handles_export_and_quotes() {
        assert_eq!(parse_memory_token("MEMORY_TOKEN=abc123\n").as_deref(), Some("abc123"));
        assert_eq!(
            parse_memory_token("export MEMORY_TOKEN='abc=123'\n").as_deref(),
            Some("abc=123")
        );
        assert_eq!(parse_memory_token("# MEMORY_TOKEN=ignored\n"), None);
    }

    #[test]
    fn truncate_utf8_respects_char_boundaries() {
        assert_eq!(truncate_utf8("日本語テスト", 5), "日");
        assert_eq!(truncate_utf8("abc", 3), "abc");
    }
}
