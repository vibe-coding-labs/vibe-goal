#![allow(dead_code)]

//! vibe-goal：目标驱动的持续执行引擎（计划/任务/阶段/预算/证据验收/Stop hook 续跑/watchdog 兜底）。
//! 独立仓库维护；`vibe-anchor` 通过子进程调用 `vibe-goal` 提供 `vibe-anchor goal ...`。

mod config;
mod events;
mod goal;
mod goallog;
mod launch;
mod status;
mod store;
mod tmux;
mod util;

fn main() {
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let args: Vec<String> = raw
        .into_iter()
        .skip(1)
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("vibe-goal {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let dir = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("vibe-goal：取当前目录失败：{e}");
            std::process::exit(1);
        }
    };
    match goal::run(&dir, &args) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("vibe-goal：{e}");
            std::process::exit(1);
        }
    }
}
