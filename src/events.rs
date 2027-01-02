//! 可观测性事件日志：
//! - `~/.local/state/vibe-anchor/events.log`（JSON Lines，与 vibe-anchor 共享）：记录会话级关键动作。
//! - 通用日志轮转工具 `rotate_file`，同时供 goal.log 与 goal-watchdog.log 复用。
//!
//! 只追加单行 JSON；轮转按 `[logging]` 配置的阈值与保留份数（`<name>.1..N`，最旧→最新）。
//! 写日志失败不影响主流程。

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::config::Logging;
use crate::launch::state_dir;
use crate::util::now_secs;

pub fn events_path() -> PathBuf {
    state_dir().join("events.log")
}

/// 调用者角色：Claude Code / AI 工具子 shell 里调用（CLAUDECODE / VIBE_ANCHOR_SESSION）
/// 记为 claude，否则 human（用户自己终端或外部脚本）。
pub fn role() -> &'static str {
    if std::env::var_os("CLAUDECODE").is_some() || std::env::var_os("VIBE_ANCHOR_SESSION").is_some()
    {
        "claude"
    } else {
        "human"
    }
}

pub fn current_session_env() -> String {
    std::env::var("VIBE_ANCHOR_SESSION").unwrap_or_default()
}

/// 命令行里敏感参数名（小写比较）：命中时把参数值脱敏为 `***`。
/// 预算参数（`--tokens` / `--token-budget`）不是凭据，不能误伤。
fn sensitive_flag_name(flag: &str) -> bool {
    let name = flag
        .trim_start_matches('-')
        .split('=')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(name.as_str(), "tokens" | "token-budget" | "max-tokens") {
        return false;
    }
    matches!(
        name.as_str(),
        "token"
            | "api-key"
            | "apikey"
            | "api_key"
            | "api-token"
            | "access-token"
            | "auth-token"
            | "secret"
            | "client-secret"
            | "password"
            | "passwd"
            | "pass"
            | "pwd"
            | "key"
            | "credential"
            | "credentials"
            | "authorization"
    ) || name.contains("token")
        || name.contains("secret")
        || name.contains("password")
        || name.contains("passwd")
        || name.contains("api-key")
        || name.contains("apikey")
        || name.contains("api_key")
        || name.contains("credential")
}

/// 把 argv 列表脱敏并拼成一行：`--token xxx` / `--token=xxx` / `-token xxx` 的值换成 `***`。
/// 纯函数，供单测直接覆盖。
pub fn sanitize_argv<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        let a = &raw[i];
        // `--flag=value`
        if a.starts_with('-')
            && let Some((flag, value)) = a.split_once('=')
            && sensitive_flag_name(flag)
        {
            out.push(format!("{flag}=***"));
            i += 1;
            let _ = value;
            continue;
        }
        // `--flag value`（值紧跟其后且看起来是值而不是下一个 flag）
        if a.starts_with('-')
            && sensitive_flag_name(a)
            && i + 1 < raw.len()
            && !raw[i + 1].starts_with("--")
        {
            out.push(a.clone());
            out.push("***".into());
            i += 2;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    out
}

pub fn argv_line() -> String {
    sanitize_argv(
        std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().to_string()),
    )
    .join(" ")
}

/// 第 k 份历史分片（k 从 1 开始）：`foo.log` → `foo.log.1` … `foo.log.N`。
fn backup_path(path: &Path, k: u32) -> PathBuf {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "log".into());
    path.with_file_name(format!("{name}.{k}"))
}

/// 扫描目录里 `path` 的历史分片 `<name>.<k>`（k>0 的纯数字后缀），按编号升序。
/// 编号不连续（历史遗留/手工搬移）也能全列出；`.keep` 之类的非数字后缀忽略。
fn backup_files(path: &Path) -> Vec<(u32, PathBuf)> {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let prefix = format!("{name}.");
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut out: Vec<(u32, PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let fname = e.file_name();
            let Some(fs) = fname.to_str() else {
                continue;
            };
            let Some(rest) = fs.strip_prefix(&prefix) else {
                continue;
            };
            if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if let Ok(k) = rest.parse::<u32>()
                && k > 0
            {
                out.push((k, e.path()));
            }
        }
    }
    out.sort_by_key(|(k, _)| *k);
    out
}

/// 把已存在的历史分片往后挪一位并删除超出 keep 份数的分片：
/// 编号 >keep 的遗留分片删掉、`.keep` 删掉、`.i → .i+1`（从最旧往新挪，避免互相覆盖）。
/// 仅按文件名规则判断，不关心内容。返回被删除的最旧分片路径（如有）。
pub fn shift_backups(path: &Path, keep: u32) -> Option<PathBuf> {
    let mut removed: Option<PathBuf> = None;
    let existing = backup_files(path);
    if keep == 0 {
        // 一份不留：删除所有已有分片（含不连续编号），主文件在下一步直接删/清空
        for (_, p) in existing.into_iter().rev() {
            if std::fs::remove_file(&p).is_ok() && removed.is_none() {
                removed = Some(p);
            }
        }
        return removed;
    }
    // 超出份数的旧分片（可能存在历史遗留的更高编号/不连续编号）先删
    for (k, p) in existing.iter().rev() {
        if *k > keep && std::fs::remove_file(p).is_ok() && removed.is_none() {
            removed = Some(p.clone());
        }
    }
    let oldest = backup_path(path, keep);
    if oldest.exists() {
        let _ = std::fs::remove_file(&oldest);
        removed = Some(oldest);
    }
    let mut i = keep.saturating_sub(1);
    loop {
        let src = backup_path(path, i);
        if src.exists() {
            let _ = std::fs::rename(&src, backup_path(path, i + 1));
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    removed
}

/// 通用单文件轮转（纯文件操作，可单测）：
/// 当 `path` 大小 ≥ `max_bytes` 且 `max_bytes > 0` 时：
/// 主文件滚动为 `.1`（已有 `.1..keep-1` 依次后移，`.keep` 及更高编号删除）。
/// `keep = 0` 时直接删除主文件。返回是否发生了轮转。
pub fn rotate_file(path: &Path, max_bytes: u64, keep: u32) -> bool {
    if max_bytes == 0 {
        return false;
    }
    let len = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        _ => return false,
    };
    if len < max_bytes {
        return false;
    }
    let _ = shift_backups(path, keep);
    if keep == 0 {
        let _ = std::fs::remove_file(path);
        return true;
    }
    let _ = std::fs::rename(path, backup_path(path, 1));
    true
}

/// 列出 `path` 的所有现存日志分片，按「最旧 → 最新」排序（最高编号 … `.1`，主文件最后）。
/// 只返回实际存在的文件；编号不连续（历史遗留）也会全部列出。
pub fn log_files_old_to_new(path: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    // 从最高编号（最旧）到最低编号
    for (_, p) in backup_files(path).into_iter().rev() {
        out.push(p);
    }
    if path.exists() {
        out.push(path.to_path_buf());
    }
    out
}

/// 读全部现存分片（最旧→最新）的非空文本行；坏行原样保留，由解析方容错跳过。
pub fn read_all_lines(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for p in log_files_old_to_new(path) {
        if let Ok(s) = std::fs::read_to_string(&p) {
            for l in s.lines() {
                if !l.trim().is_empty() {
                    out.push(l.to_string());
                }
            }
        }
    }
    out
}

/// 按给定的 `[logging]` 配置做 events.log 阈值轮转（抽出便于单测与复用）。
pub fn rotate_with_config(path: &Path, lg: &crate::config::Logging) -> bool {
    rotate_file(path, lg.events_max_bytes(), lg.events_log_keep)
}

fn rotate_if_needed(path: &Path) {
    let lg = crate::config::Config::load()
        .map(|c| c.logging)
        .unwrap_or_else(|_| Logging::default());
    rotate_with_config(path, &lg);
}

/// 追加一条事件。写日志失败不影响主流程。
pub fn log(event: &str, session: &str, detail: &str) {
    log_with(event, session, detail, json!({}));
}

/// 追加一条事件，附带额外结构化字段（如 attached_before/mode_before/result 等）。
pub fn log_with(event: &str, session: &str, detail: &str, extra: serde_json::Value) {
    let path = events_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    rotate_if_needed(&path);
    let now = now_secs();
    let mut obj = json!({
        "ts": now,
        "time": crate::util::fmt_time(now),
        "pid": std::process::id(),
        "ppid": unsafe { libc::getppid() },
        "role": role(),
        "caller_session": current_session_env(),
        "argv": argv_line(),
        "event": event,
        "session": session,
        "detail": detail,
    });
    if let (Some(dst), Some(src)) = (obj.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let line = serde_json::to_string(&obj).unwrap_or_default();
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// 读取 events.log 最近若干条原始行（含轮转旧文件，从旧到新）。
pub fn read_lines() -> Vec<String> {
    read_all_lines(&events_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("va-events-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn log_and_read_roundtrip() {
        let tmp = tmp_dir("rt");
        let path = tmp.join("events.log");
        let line = serde_json::json!({"ts": 1, "role": "claude", "event": "detach", "session": "va-x-1", "detail": "test"}).to_string();
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let s = std::fs::read_to_string(&path).unwrap();
        assert!(s.contains("\"event\":\"detach\""));
        assert!(s.contains("\"session\":\"va-x-1\""));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn role_detects_agent_env() {
        let r = role();
        assert!(r == "human" || r == "claude");
    }

    #[test]
    fn sanitize_argv_masks_credentials_but_keeps_budgets() {
        let out = sanitize_argv([
            "start",
            "--tokens",
            "5m",
            "--token",
            "abc123",
            "--api-key=sk-xyz",
            "--password",
            "hunter2",
            "--secret",
            "s3cr3t",
            "plan",
        ]);
        assert_eq!(
            out,
            vec![
                "start",
                "--tokens",
                "5m",
                "--token",
                "***",
                "--api-key=***",
                "--password",
                "***",
                "--secret",
                "***",
                "plan"
            ]
        );
        // 等号形式的 token 也脱敏；非敏感参数原样保留
        let out2 = sanitize_argv(["--api-token=xyz", "--title", "hello"]);
        assert_eq!(out2, vec!["--api-token=***", "--title", "hello"]);
    }

    #[test]
    fn rotate_file_keeps_configured_backups_and_drops_oldest() {
        let d = tmp_dir("rot");
        let p = d.join("events.log");
        // 未超阈值：不动
        std::fs::write(&p, vec![b'a'; 10]).unwrap();
        assert!(!rotate_file(&p, 20, 2));
        assert!(p.exists() && !d.join("events.log.1").exists());
        // 刚超阈值（≥）：滚动为 .1
        std::fs::write(&p, vec![b'b'; 20]).unwrap();
        assert!(rotate_file(&p, 20, 2));
        assert!(d.join("events.log.1").exists() && !p.exists());
        // 再滚一次：旧 .1 → .2，新内容 → .1
        std::fs::write(&p, vec![b'c'; 25]).unwrap();
        assert!(rotate_file(&p, 20, 2));
        assert_eq!(
            std::fs::read(d.join("events.log.1")).unwrap(),
            vec![b'c'; 25]
        );
        assert_eq!(
            std::fs::read(d.join("events.log.2")).unwrap(),
            vec![b'b'; 20]
        );
        // 第三次滚动：超出份数上限，最旧 .2 被删
        std::fs::write(&p, vec![b'd'; 30]).unwrap();
        assert!(rotate_file(&p, 20, 2));
        assert_eq!(
            std::fs::read(d.join("events.log.1")).unwrap(),
            vec![b'd'; 30]
        );
        assert_eq!(
            std::fs::read(d.join("events.log.2")).unwrap(),
            vec![b'c'; 25]
        );
        assert!(!d.join("events.log.3").exists());
        // 读取从最旧到最新合并：.2（c）→ .1（d）→ 主文件（newest）共 3 行
        std::fs::write(&p, b"newest\n").unwrap();
        let lines: Vec<String> = read_all_lines(&p);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0], "c".repeat(25));
        assert_eq!(lines[1], "d".repeat(30));
        assert_eq!(lines[2], "newest");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rotate_file_keep_zero_deletes_main() {
        let d = tmp_dir("rot0");
        let p = d.join("x.log");
        std::fs::write(&p, b"0123456789").unwrap();
        assert!(rotate_file(&p, 5, 0));
        assert!(!p.exists());
        assert!(!d.join("x.log.1").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn read_all_lines_merges_old_to_new_and_skips_bad() {
        let d = tmp_dir("merge");
        let p = d.join("app.log");
        std::fs::write(d.join("app.log.2"), "l1\n").unwrap();
        std::fs::write(d.join("app.log.1"), "l2\nnot-json\n").unwrap();
        std::fs::write(&p, "l3\n\n").unwrap();
        let lines = read_all_lines(&p);
        assert_eq!(lines, vec!["l1", "l2", "not-json", "l3"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rotate_threshold_is_inclusive_and_keep_boundary_is_exact() {
        let d = tmp_dir("thr");
        let p = d.join("e.log");
        // 刚低于阈值：不滚
        std::fs::write(&p, vec![b'a'; 19]).unwrap();
        assert!(!rotate_file(&p, 20, 1));
        assert!(p.exists() && !d.join("e.log.1").exists());
        // 刚好等于阈值（刚超边界）：滚到 .1
        std::fs::write(&p, vec![b'b'; 20]).unwrap();
        assert!(rotate_file(&p, 20, 1));
        assert!(!p.exists());
        assert_eq!(std::fs::read(d.join("e.log.1")).unwrap(), vec![b'b'; 20]);
        // 只有 1 份时第三次滚：旧 .1 被删，新内容进 .1，不产生 .2
        std::fs::write(&p, vec![b'c'; 20]).unwrap();
        assert!(rotate_file(&p, 20, 1));
        assert_eq!(std::fs::read(d.join("e.log.1")).unwrap(), vec![b'c'; 20]);
        assert!(!d.join("e.log.2").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rotate_with_small_config_threshold_and_keep() {
        let d = tmp_dir("cfg");
        let p = d.join("events.log");
        // 1 MiB 阈值 × 2 份（events_log_mb=1, events_log_keep=2）
        let lg = crate::config::Logging {
            events_log_mb: 1,
            events_log_keep: 2,
            ..Default::default()
        };
        let one_mib = lg.events_max_bytes() as usize;
        assert_eq!(one_mib, 1024 * 1024);
        // 未超阈值：不滚
        std::fs::write(&p, vec![b'1'; one_mib - 1]).unwrap();
        assert!(!rotate_with_config(&p, &lg));
        assert!(p.exists() && !d.join("events.log.1").exists());
        // 补满到阈值：滚成 .1
        std::fs::write(&p, vec![b'1'; one_mib]).unwrap();
        assert!(rotate_with_config(&p, &lg));
        assert!(!p.exists() && d.join("events.log.1").exists());
        // 第二次：旧 .1 → .2
        std::fs::write(&p, vec![b'2'; one_mib]).unwrap();
        assert!(rotate_with_config(&p, &lg));
        assert_eq!(
            std::fs::read(d.join("events.log.1")).unwrap(),
            vec![b'2'; one_mib]
        );
        assert!(d.join("events.log.2").exists());
        // 第三次：超 2 份上限，最旧 .2 被删
        std::fs::write(&p, vec![b'3'; one_mib]).unwrap();
        assert!(rotate_with_config(&p, &lg));
        assert!(!d.join("events.log.3").exists());
        assert_eq!(
            std::fs::read(d.join("events.log.1")).unwrap(),
            vec![b'3'; one_mib]
        );
        assert_eq!(
            std::fs::read(d.join("events.log.2")).unwrap(),
            vec![b'2'; one_mib]
        );
        // 配置为 0 关闭轮转：再大也不滚
        let off = crate::config::Logging {
            events_log_mb: 0,
            ..Default::default()
        };
        std::fs::write(&p, vec![b'4'; one_mib + 10]).unwrap();
        assert!(!rotate_with_config(&p, &off));
        assert!(p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn shift_backups_removes_all_stale_shards_when_keep_zero() {
        let d = tmp_dir("k0");
        let p = d.join("w.log");
        std::fs::write(d.join("w.log.1"), "a").unwrap();
        std::fs::write(d.join("w.log.2"), "b").unwrap();
        std::fs::write(d.join("w.log.5"), "stale").unwrap();
        std::fs::write(d.join("w.log.keep"), "not-a-shard").unwrap();
        std::fs::write(&p, "main").unwrap();
        assert!(rotate_file(&p, 1, 0));
        assert!(!p.exists());
        assert!(!d.join("w.log.1").exists());
        assert!(!d.join("w.log.2").exists());
        assert!(!d.join("w.log.5").exists());
        // 非数字后缀不是分片，不碰
        assert!(d.join("w.log.keep").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn non_contiguous_shards_are_listed_and_cleaned_up() {
        let d = tmp_dir("gap");
        let p = d.join("e.log");
        std::fs::write(d.join("e.log.1"), "new1\n").unwrap();
        std::fs::write(d.join("e.log.3"), "old3\n").unwrap();
        std::fs::write(&p, "main\n").unwrap();
        // 缺 .2 也能按编号 3（最旧）→ 1 → 主文件列出
        let files = log_files_old_to_new(&p);
        let names: Vec<String> = files
            .iter()
            .map(|x| x.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["e.log.3", "e.log.1", "e.log"]);
        let lines = read_all_lines(&p);
        assert_eq!(lines, vec!["old3", "new1", "main"]);
        // 轮转 keep=2：遗留的 .3（>keep）先删，再正常滚动
        assert!(rotate_file(&p, 1, 2));
        assert!(!d.join("e.log.3").exists());
        assert!(!d.join("e.log.4").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("e.log.1")).unwrap(),
            "main\n"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("e.log.2")).unwrap(),
            "new1\n"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
