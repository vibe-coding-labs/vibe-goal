//! 公开仓库守卫：仓库文件与提交历史里不得留下个人信息或内部仓库措辞。
//!
//! 仓库是公开的，匿名访问者能看到工作区和全部提交元数据。这个测试扫描工作区文本，
//! 并扫描 `git log` 的作者/提交者身份，发现以下内容即失败：
//!
//! - 常见凭据形态（GitHub token、AWS access key、OpenAI/Anthropic 风格 key、私钥块、
//!   `password=` 这类非空赋值）；
//! - 内网/回环 IP（`192.168.x`、`10.0.0.x`、`127.0.0.x`）；
//! - 个人邮箱域名与个人用户名（构成见 `DOMAIN` / `USER`，拆开存放以免本文件自身成为命中项）；
//! - 内部仓库措辞（判定串见 `PRIVATE_WORDING`，同样拆开存放）。
//!
//! 允许的占位路径（`/home/u`、`/home/x`、`/home/a`、`/home/user000001`）不在扫描范围。

use std::path::Path;
use std::process::Command;

/// 敏感碎片，拆开存放，避免守卫文件自身成为命中项。
const DOMAIN: (&str, &str) = ("qq", ".com");
const USER: (&str, &str) = ("cc11001", "100");
const PRIVATE_WORDING: (&str, &str) = ("私有 ", "仓库");

fn marker_needles() -> [String; 3] {
    [
        format!("{}{}", USER.0, USER.1),
        format!("{}{}", DOMAIN.0, DOMAIN.1),
        format!("private {}", "repo"),
    ]
}

fn is_text(data: &[u8]) -> bool {
    !data.contains(&0)
}

/// 返回文本里命中的敏感行（1 起的行号 + 内容）。
fn scan(text: &str) -> Vec<String> {
    let needles = marker_needles();
    let private = format!("{}{}", PRIVATE_WORDING.0, PRIVATE_WORDING.1);
    let mut hits = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let lower = line.to_lowercase();
        let marker = needles.iter().any(|m| lower.contains(m));
        let credential = looks_like_credential(&lower.replace(' ', ""));
        let internal_net = has_internal_net(line);
        let private_wording = lower.contains("private preview") || line.contains(&private);
        if marker || credential || internal_net || private_wording {
            hits.push(format!("{}: {}", n + 1, line.trim()));
        }
    }
    hits
}

fn looks_like_credential(lower: &str) -> bool {
    if lower.contains("ghp_") || lower.contains("github_pat_") || lower.contains("sk-ant-") {
        return true;
    }
    if lower.contains("privatekey-----") {
        return true;
    }
    if lower.contains("akia") {
        return true;
    }
    // 赋值形态：密码/令牌的非空长串；空占位与说明性文字不算。
    for key in [
        "password=",
        "passwd=",
        "api_key=",
        "apikey=",
        "secret=",
        "token=",
    ] {
        let Some(pos) = lower.find(key) else {
            continue;
        };
        let rest = lower[pos + key.len()..].trim_start();
        let value = rest.trim_start_matches('"').trim_start_matches('\'');
        if value.len() >= 12
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "./-_".contains(c))
        {
            return true;
        }
    }
    false
}

/// 识别 `a.b.c.d` 形态的内网/回环 IPv4（不误伤版本号、日期与普通小数）。
fn has_internal_net(line: &str) -> bool {
    let bytes = line.as_bytes();
    let is_digit = |b: u8| b.is_ascii_digit();
    let mut i = 0;
    while i + 3 < bytes.len() {
        let mut segs = 0;
        let mut nums: Vec<u32> = Vec::new();
        let mut j = i;
        while segs < 4 {
            let mut k = j;
            let mut v: u32 = 0;
            // 一段最多 4 位：长串（校验和、epoch 时间戳）若不在第 5 位停下，v 会溢出 u32 直接 panic。
            while k < bytes.len() && is_digit(bytes[k]) && k - j < 4 {
                v = v * 10 + u32::from(bytes[k] - b'0');
                k += 1;
            }
            if k == j || k - j > 4 {
                break;
            }
            nums.push(v);
            segs += 1;
            if segs < 4 && k < bytes.len() && bytes[k] == b'.' {
                j = k + 1;
                continue;
            }
            break;
        }
        if segs == 4 && nums.iter().all(|&v| v <= 255) {
            let [a, b, c, _d] = [nums[0], nums[1], nums[2], nums[3]];
            if (a == 192 && b == 168)
                || (a == 10 && b == 0 && c == 0)
                || (a == 127 && b == 0 && c == 0)
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn git(args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("运行 git 失败");
    assert!(out.status.success(), "git {args:?} 失败");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn working_tree_has_no_personal_or_credential_markers() {
    let files = git(&["ls-files"]);
    let mut hits = Vec::new();
    for f in files.lines().filter(|f| !f.is_empty()) {
        // 守卫文件本身必须列出规则字样（token 前缀、私钥标记等），扫自己只会报假阳性；
        // 它里面的个人信息用拆开的片段存放，仍由 commit_identities_are_neutral 覆盖身份部分。
        if f == "tests/public_hygiene.rs" {
            continue;
        }
        let ext = Path::new(f)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "woff" | "woff2" | "ttf" | "mp4"
        ) {
            continue;
        }
        // 前端依赖锁文件含大量第三方包的校验和（integrity 串会被误判成凭据形态），
        // 它是机器产物、不含人工写入的个人信息，与二进制资源一样跳过；dist/ 与
        // node_modules/ 不随仓库发布，其余 website 文本仍照常扫描。
        if f == "website/package-lock.json"
            || f.starts_with("website/dist/")
            || f.starts_with("website/node_modules/")
        {
            continue;
        }

        let data = std::fs::read(f).unwrap_or_default();
        if !is_text(&data) {
            continue;
        }
        let text = String::from_utf8_lossy(&data).replace("\r\n", "\n");
        hits.extend(scan(&text).into_iter().map(|h| format!("{f}: {h}")));
    }
    assert!(
        hits.is_empty(),
        "仓库文本里发现敏感标记：\n{}",
        hits.join("\n")
    );
}

#[test]
fn commit_identities_are_neutral() {
    let log = git(&["log", "--all", "--format=%an <%ae>%n%cn <%ce>"]);
    let lower = log.to_lowercase();
    assert!(
        !marker_needles().iter().any(|m| lower.contains(m)),
        "提交身份包含个人标识：\n{log}"
    );
}

#[test]
fn internal_net_scan_ignores_long_digit_runs() {
    // 回归：Cargo.lock 的 checksum 与测试里的 epoch 时间戳都是长数字串，
    // 旧解析器按段乘 10 不做位数上限，扫到它们会在 debug 下溢出 panic.
    for line in [
        r#"checksum = "3bd1574e617a9a6c1f8f8181bd7e841e1f20e4277607ef28945765188d6284d4""#,
        "expires_at: 1700000000000",
        "a.b.c.d",
    ] {
        assert!(!has_internal_net(line), "{line}");
    }
    assert!(has_internal_net("http://127.0.0.1:4175/"));
    assert!(has_internal_net("bind 192.168.1.83"));
}
