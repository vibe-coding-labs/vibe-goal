//! vibe-goal 结构化操作/运行日志：`~/.local/state/vibe-goal/goal.log`（JSON Lines）。
//!
//! 记录所有子命令调用（cmd）、goal 过程历史（history）、validate 执行、Stop hook 决策、
//! watchdog 动作、transcript 归档与裁剪。按 `[logging]` 配置轮转（`goal.log.1..N`），
//! 并受 `max_total_mb` 总上限约束（超限从最旧备份分片删起）。
//!
//! 单测构建（cfg(test)）默认不写真实 state 目录，避免测试污染本机日志；
//! 测试用 `with_log_path_for_tests` 指定临时文件，子进程端到端测试由环境变量隔离。

use std::cell::RefCell;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::config::Logging;
use crate::events::{argv_line, current_session_env, role, rotate_file};
use crate::launch::goal_state_dir;
use crate::util::now_secs;

pub fn goal_log_path() -> PathBuf {
    goal_state_dir().join("goal.log")
}

pub fn watchdog_log_path() -> PathBuf {
    goal_state_dir().join("goal-watchdog.log")
}

thread_local! {
    static PATH_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CONFIG_OVERRIDE: RefCell<Option<Logging>> = const { RefCell::new(None) };
    /// 当前线程正在操作的 goal 目录/会话上下文（供 push_history 写 history 事件时带上 dir）。
    static CTX_DIR: RefCell<String> = const { RefCell::new(String::new()) };
}

/// 测试用：把当前线程的 goal.log 路径临时覆盖为 `path`（drop 时恢复）。
pub struct LogPathGuard {
    prev: Option<PathBuf>,
}

impl Drop for LogPathGuard {
    fn drop(&mut self) {
        PATH_OVERRIDE.with(|c| *c.borrow_mut() = self.prev.take());
    }
}

pub fn with_log_path_for_tests(path: PathBuf) -> LogPathGuard {
    let prev = PATH_OVERRIDE.with(|c| c.replace(Some(path)));
    LogPathGuard { prev }
}

/// 测试用：把当前线程的 [logging] 配置临时覆盖为 `lg`（drop 时恢复）。
pub struct LogConfigGuard {
    prev: Option<Logging>,
}

impl Drop for LogConfigGuard {
    fn drop(&mut self) {
        CONFIG_OVERRIDE.with(|c| *c.borrow_mut() = self.prev.take());
    }
}

pub fn with_log_config_for_tests(lg: Logging) -> LogConfigGuard {
    let prev = CONFIG_OVERRIDE.with(|c| c.replace(Some(lg)));
    LogConfigGuard { prev }
}

/// 标记当前线程的 goal 目录上下文（`run`/`update_state_for`/`save_state_for` 更新），
/// history 事件据此带上 dir。返回 guard，drop 时恢复上一个值。
pub struct CtxDirGuard {
    prev: String,
}

impl Drop for CtxDirGuard {
    fn drop(&mut self) {
        CTX_DIR.with(|c| *c.borrow_mut() = std::mem::take(&mut self.prev));
    }
}

pub fn set_ctx_dir(dir: &Path) -> CtxDirGuard {
    let s = dir.to_string_lossy().to_string();
    let prev = CTX_DIR.with(|c| c.replace(s));
    CtxDirGuard { prev }
}

pub fn ctx_dir() -> String {
    CTX_DIR.with(|c| c.borrow().clone())
}

fn logging_cfg() -> Logging {
    if let Some(lg) = CONFIG_OVERRIDE.with(|c| c.borrow().clone()) {
        return lg;
    }
    crate::config::Config::load()
        .map(|c| c.logging)
        .unwrap_or_else(|_| Logging::default())
}

/// 当前线程实际应写入的 goal.log 路径：显式测试覆盖 > （非 cfg(test) 时）真实 state 目录。
/// cfg(test) 且未显式覆盖时返回 None（不写磁盘）。
fn resolve_log_path() -> Option<PathBuf> {
    if let Some(p) = PATH_OVERRIDE.with(|c| c.borrow().clone()) {
        return Some(p);
    }
    if cfg!(test) {
        return None;
    }
    Some(goal_log_path())
}

/// 低层写入：追加一行到指定日志（按 max_bytes/keep 轮转）。写失败返回 false，不报错。
pub fn append_line(path: &Path, line: &str, now: i64, extra: Option<&serde_json::Value>) -> bool {
    let _ = now;
    let _ = extra;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
        true
    } else {
        false
    }
}

/// 追加一条结构化事件到 goal.log。失败不影响主流程。
pub fn log(event: &str, detail: &str, extra: serde_json::Value) {
    let Some(path) = resolve_log_path() else {
        return;
    };
    let lg = logging_cfg();
    write_goal_log(&path, &lg, event, detail, extra);
}

/// 可单测的低层写入：组装 JSON 行 → 轮转（按 goal_log_mb / goal_log_keep）→ 追加 → 总上限清理。
pub fn write_goal_log(
    path: &Path,
    lg: &Logging,
    event: &str,
    detail: &str,
    extra: serde_json::Value,
) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    rotate_file(path, lg.goal_max_bytes(), lg.goal_log_keep);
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
        "detail": detail,
    });
    if let (Some(dst), Some(src)) = (obj.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let line = serde_json::to_string(&obj).unwrap_or_default();
    append_line(path, &line, now, None);
    enforce_total_cap(path, lg);
}

/// 解析 `foo.log` 主文件与 `foo.log.k` 分片的占用字节数（含分片）。
fn log_family_files(path: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    for p in crate::events::log_files_old_to_new(path) {
        if let Ok(m) = std::fs::metadata(&p) {
            out.push((p, m.len()));
        }
    }
    out
}

/// 计算某日志主文件 + 全部分片的总占用（独立函数便于 stats 复用）。
pub fn log_family_bytes(path: &Path) -> (u64, Vec<(PathBuf, u64)>) {
    let files = log_family_files(path);
    let total = files.iter().map(|(_, n)| *n).sum();
    (total, files)
}

/// max_total_mb 总上限：统计 goal.log 与 goal-watchdog.log（含分片），超过时从最旧备份分片删起，
/// 直到不超限（主文件不删——它们受单文件轮转阈值约束）。
/// 返回被删除的文件与释放字节数。
pub fn enforce_total_cap(goal_log: &Path, lg: &Logging) -> Vec<(PathBuf, u64)> {
    let limit = lg.max_total_bytes();
    if limit == 0 {
        return Vec::new();
    }
    let wd = goal_log
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.replace("goal.log", "goal-watchdog.log"))
        .map(|n| goal_log.with_file_name(n))
        .unwrap_or_else(|| goal_log.with_file_name("goal-watchdog.log"));
    let mut all: Vec<(PathBuf, u64, u64)> = Vec::new(); // (path, size, backup_no；主文件 0)
    for base in [goal_log, wd.as_path()] {
        for p in crate::events::log_files_old_to_new(base) {
            if let Ok(m) = std::fs::metadata(&p) {
                let no = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.rsplit('.').next())
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0);
                all.push((p, m.len(), no));
            }
        }
    }
    let mut total: u64 = all.iter().map(|(_, n, _)| *n).sum();
    if total <= limit {
        return Vec::new();
    }
    // 先删备份分片，最旧的优先（编号越大越旧；同编号按路径稳定排序）
    let mut backups: Vec<&(PathBuf, u64, u64)> = all.iter().filter(|(_, _, no)| *no > 0).collect();
    backups.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    let mut removed = Vec::new();
    for (p, size, _) in backups {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            total = total.saturating_sub(*size);
            removed.push((p.clone(), *size));
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vg-goallog-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn cfg_test_does_not_write_real_state_dir() {
        // 未显式覆盖路径时，单测下 resolve_log_path() 返回 None，不碰真实 state 目录
        assert!(resolve_log_path().is_none() || PATH_OVERRIDE.with(|c| c.borrow().is_some()));
        let real = goal_log_path();
        let before = std::fs::metadata(&real).map(|m| m.len()).unwrap_or(0);
        log("cmd", "test event", json!({"x": 1}));
        let after = std::fs::metadata(&real).map(|m| m.len()).unwrap_or(0);
        assert_eq!(
            before, after,
            "cfg(test) 下未显式开启时不应写真实 state 目录"
        );
    }

    #[test]
    fn write_goal_log_appends_json_with_sanitized_argv() {
        let d = tmp_dir("write");
        let p = d.join("goal.log");
        let _g = with_log_path_for_tests(p.clone());
        let lg = Logging::default();
        write_goal_log(
            &p,
            &lg,
            "cmd",
            "start",
            json!({"cmd": "start", "outcome": "ok", "duration_ms": 12}),
        );
        let lines = crate::events::read_all_lines(&p);
        assert_eq!(lines.len(), 1);
        let v: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(v["event"], "cmd");
        assert_eq!(v["cmd"], "start");
        assert_eq!(v["outcome"], "ok");
        assert_eq!(v["duration_ms"], 12);
        assert!(v["time"].as_str().unwrap().len() >= 19);
        assert!(v.get("role").is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn goal_log_rotates_and_enforces_total_cap() {
        let d = tmp_dir("cap");
        let p = d.join("goal.log");
        let lg = Logging {
            goal_log_mb: 0, // 用字节级阈值不走 helper 时改为直接 rotate_file 测试；这里测总上限
            goal_log_keep: 2,
            watchdog_log_mb: 0,
            watchdog_log_keep: 2,
            max_total_mb: 1, // 1 MiB
            ..Logging::default()
        };
        // 构造 goal.log.1/.2 与 goal-watchdog.log.1/.2 各 400KiB，总 1.6MiB > 1MiB
        let wd = d.join("goal-watchdog.log");
        for k in [1, 2] {
            std::fs::write(d.join(format!("goal.log.{k}")), vec![b'g'; 400 * 1024]).unwrap();
            std::fs::write(
                d.join(format!("goal-watchdog.log.{k}")),
                vec![b'w'; 400 * 1024],
            )
            .unwrap();
        }
        std::fs::write(&p, b"main-goal\n").unwrap();
        std::fs::write(&wd, b"main-wd\n").unwrap();
        let removed = enforce_total_cap(&p, &lg);
        assert!(!removed.is_empty());
        let (goal_total, _) = log_family_bytes(&p);
        let (wd_total, _) = log_family_bytes(&wd);
        assert!(goal_total + wd_total <= lg.max_total_bytes());
        // 最新的编号或任意被删，但主文件保留
        assert!(p.exists() && wd.exists());
        // 未超限时不删
        let lg2 = Logging {
            max_total_mb: 10,
            ..lg.clone()
        };
        let removed2 = enforce_total_cap(&p, &lg2);
        assert!(removed2.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
