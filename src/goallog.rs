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

    #[test]
    fn write_goal_log_small_threshold_rotates_and_drops_oldest() {
        let d = tmp_dir("rot");
        let p = d.join("goal.log");
        let lg = Logging {
            goal_log_mb: 1,   // 1 MiB 阈值
            goal_log_keep: 2, // 保留 .1/.2
            max_total_mb: 0,  // 关掉总上限，专注单文件轮转
            ..Logging::default()
        };
        let one_mib = lg.goal_max_bytes() as usize;
        assert_eq!(one_mib, 1024 * 1024);
        // 未超阈值：写一行追加到主文件，不产生分片（预置内容以换行结尾，保证记录行独立可解析）
        let mut init = vec![b'a'; one_mib - 101];
        init.push(b'\n');
        std::fs::write(&p, init).unwrap();
        write_goal_log(&p, &lg, "cmd", "first", json!({"cmd": "first"}));
        assert!(!d.join("goal.log.1").exists());
        assert!(p.exists());
        let body = std::fs::read(&p).unwrap();
        assert!(body.len() > one_mib - 100);
        // 主文件已 ≥1MiB：下一次写入先轮转，旧内容进 .1，新行写入新主文件
        assert!(body.len() >= one_mib);
        write_goal_log(&p, &lg, "cmd", "second", json!({"cmd": "second"}));
        assert!(d.join("goal.log.1").exists());
        let shard1 = std::fs::read(d.join("goal.log.1")).unwrap();
        assert!(
            shard1.len() >= one_mib - 101 && shard1.len() < 2 * one_mib,
            "轮转的是写前已有的主文件内容（含 first 行），长度 {}",
            shard1.len()
        );
        assert!(String::from_utf8_lossy(&shard1).contains("\"first\""));
        let main = std::fs::read_to_string(&p).unwrap();
        assert!(
            main.contains("\"second\"") && !main.contains("\"first\""),
            "{main}"
        );
        // 把主文件补到阈值（追加保留 second 行），再写 third → 旧 .1（first）挪到 .2
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            let cur = std::fs::metadata(&p).unwrap().len() as usize;
            f.write_all(&vec![b'p'; one_mib - cur]).unwrap();
        }
        write_goal_log(&p, &lg, "cmd", "third", json!({"cmd": "third"}));
        assert_eq!(
            std::fs::metadata(d.join("goal.log.1")).unwrap().len() as usize,
            one_mib,
            ".1 是写前补齐到阈值的主文件（second 行 + 填充字节）"
        );
        let shard2 = std::fs::read_to_string(d.join("goal.log.2")).unwrap();
        assert!(shard2.contains("\"first\""), "旧的 .1 挪到 .2");
        let events_of = |path: &Path| -> Vec<String> {
            crate::events::read_all_lines(path)
                .iter()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter_map(|v| v["cmd"].as_str().map(|s| s.to_string()))
                .collect()
        };
        assert_eq!(events_of(&p), vec!["first", "second", "third"]);
        // 再滚一次（用 unique 标记区分各代内容）：超 keep=2 时最旧 .2（first）被删，不出现 .3
        std::fs::write(d.join("goal.log.2"), vec![b'2'; 16]).unwrap();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            let cur = std::fs::metadata(&p).unwrap().len() as usize;
            f.write_all(&vec![b'q'; one_mib - cur]).unwrap();
        }
        write_goal_log(&p, &lg, "cmd", "fourth", json!({"cmd": "fourth"}));
        assert!(!d.join("goal.log.3").exists());
        let main = std::fs::read_to_string(&p).unwrap();
        assert!(main.contains("\"fourth\""));
        let events = events_of(&p);
        assert_eq!(
            events,
            vec!["second", "third", "fourth"],
            "first 被作为最旧分片删除"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_goal_log_honors_disabled_rotation_and_keep_zero() {
        let d = tmp_dir("rotoff");
        let p = d.join("goal.log");
        // goal_log_mb=0：关闭大小轮转，超大数据也全写主文件
        let off = Logging {
            goal_log_mb: 0,
            max_total_mb: 0,
            ..Logging::default()
        };
        std::fs::write(&p, vec![b'x'; 2 * 1024 * 1024]).unwrap();
        write_goal_log(&p, &off, "cmd", "off", json!({"cmd": "off"}));
        assert!(!d.join("goal.log.1").exists());
        assert!(p.exists());
        // goal_log_keep=0：达到阈值时主文件直接丢弃，不保留分片
        let zero = Logging {
            goal_log_mb: 1,
            goal_log_keep: 0,
            max_total_mb: 0,
            ..Logging::default()
        };
        write_goal_log(&p, &zero, "cmd", "zero", json!({"cmd": "zero"}));
        assert!(!d.join("goal.log.1").exists());
        assert!(p.exists());
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("\"zero\""));
        assert!(s.len() < 4096, "旧内容被丢弃，主文件只留新行");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn enforce_total_cap_boundaries_and_oldest_first() {
        let d = tmp_dir("capb");
        let p = d.join("goal.log");
        let wd = d.join("goal-watchdog.log");
        let mb = 1024 * 1024u64;
        let lg = Logging {
            max_total_mb: 1,
            ..Logging::default()
        };
        // 主文件占位 + goal.log.1 300KiB + goal-watchdog.log.2 300KiB，先算未超限
        std::fs::write(&p, vec![b'm'; 300 * 1024]).unwrap();
        std::fs::write(&wd, b"main-wd\n").unwrap();
        std::fs::write(d.join("goal.log.1"), vec![b'g'; 300 * 1024]).unwrap();
        std::fs::write(d.join("goal-watchdog.log.2"), vec![b'w'; 300 * 1024]).unwrap();
        let (t0, _) = {
            let (a, _) = log_family_bytes(&p);
            let (b, _) = log_family_bytes(&wd);
            (a + b, ())
        };
        assert!(t0 < mb, "{t0} < {mb}");
        assert!(enforce_total_cap(&p, &lg).is_empty(), "未超不删");
        // 刚好等于上限：不删（<= limit）
        std::fs::write(
            d.join("goal-watchdog.log.1"),
            vec![b'e'; (mb - t0) as usize],
        )
        .unwrap();
        let (t, _) = {
            let (a, _) = log_family_bytes(&p);
            let (b, _) = log_family_bytes(&wd);
            (a + b, ())
        };
        assert_eq!(t, mb);
        assert!(enforce_total_cap(&p, &lg).is_empty(), "等于上限不删");
        // 刚超 1 字节：从编号最大的最旧分片（goal-watchdog.log.2）删起
        std::fs::write(d.join("goal-watchdog.log.2"), vec![b'W'; 300 * 1024 + 1]).unwrap();
        let removed = enforce_total_cap(&p, &lg);
        assert_eq!(removed.len(), 1, "删一份就够：{removed:?}");
        assert_eq!(removed[0].0, d.join("goal-watchdog.log.2"));
        assert_eq!(removed[0].1, 300 * 1024 + 1);
        assert!(p.exists() && wd.exists(), "主文件永不删");
        assert!(d.join("goal.log.1").exists());
        assert!(d.join("goal-watchdog.log.1").exists());
        let (a, _) = log_family_bytes(&p);
        let (b, _) = log_family_bytes(&wd);
        assert!(a + b <= mb);
        // 大量超限：按编号从大到小删到不超限，主文件仍保留
        for k in 1..=5u32 {
            std::fs::write(d.join(format!("goal.log.{k}")), vec![b'g'; 400 * 1024]).unwrap();
            std::fs::write(
                d.join(format!("goal-watchdog.log.{k}")),
                vec![b'w'; 400 * 1024],
            )
            .unwrap();
        }
        // 主文件 ≈300K + 400K*10 ≈ 4.3MiB > 1MiB
        let removed = enforce_total_cap(&p, &lg);
        assert!(removed.len() >= 9, "{}", removed.len());
        // 删除顺序：编号最大的（5）先删，同编号按路径字典序（goal-watchdog < goal）
        assert_eq!(removed[0].0, d.join("goal-watchdog.log.5"));
        assert_eq!(removed[1].0, d.join("goal.log.5"));
        assert_eq!(removed[2].0, d.join("goal-watchdog.log.4"));
        assert!(p.exists() && wd.exists());
        let (a, _) = log_family_bytes(&p);
        let (b, _) = log_family_bytes(&wd);
        assert!(a + b <= mb, "{} > {}", a + b, mb);
        // max_total_mb=0 关闭总上限：无论多大都不删
        let off = Logging {
            max_total_mb: 0,
            ..Logging::default()
        };
        for k in 1..=3u32 {
            std::fs::write(
                d.join(format!("goal-watchdog.log.{k}")),
                vec![b'w'; 400 * 1024],
            )
            .unwrap();
        }
        assert!(enforce_total_cap(&p, &off).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
