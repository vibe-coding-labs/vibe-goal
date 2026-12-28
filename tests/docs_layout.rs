//! 文档布局守卫：保证 `docs/` 不重新变成平铺垃圾场。
//!
//! 与 vibe-anchor 的 `tests/docs_layout.rs` 同一套约定：`docs/` 根只放 `README.md` 索引，
//! 其余文件必须落在类别目录里、命名 `YYYY-MM-DD-<slug>.md`，并在索引里有一行链接。

use std::path::{Path, PathBuf};

const CATEGORIES: [&str; 7] = [
    "plans", "audits", "design", "ops", "guides", "notes", "archive",
];

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("docs")
}

fn is_dated_slug(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".md") else {
        return false;
    };
    let mut parts = stem.splitn(4, '-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let Some(slug) = parts.next() else {
        return false;
    };
    let is_num = |s: &str, len: usize| s.len() == len && s.chars().all(|c| c.is_ascii_digit());
    is_num(y, 4)
        && is_num(m, 2)
        && is_num(d, 2)
        && !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
}

fn markdown_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return files;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            files.extend(markdown_files(&p));
        } else if p.extension().map(|x| x == "md").unwrap_or(false) {
            files.push(p);
        }
    }
    files
}

#[test]
fn docs_root_holds_only_the_index_and_category_dirs() {
    let root = docs_dir();
    let index = root.join("README.md");
    assert!(index.is_file(), "缺少 docs/README.md 索引");
    for e in std::fs::read_dir(&root)
        .expect("docs/ 目录不存在")
        .flatten()
    {
        let name = e.file_name().to_string_lossy().to_string();
        if e.path().is_dir() {
            assert!(
                CATEGORIES.contains(&name.as_str()),
                "未知的 docs 类别目录：{name}"
            );
            continue;
        }
        assert_eq!(
            name, "README.md",
            "docs/ 根只允许 README.md 索引，发现平铺文件 {name}"
        );
    }
}

#[test]
fn every_doc_is_dated_slug_and_indexed() {
    let root = docs_dir();
    let index = std::fs::read_to_string(root.join("README.md")).expect("读取 docs/README.md");
    for f in markdown_files(&root) {
        let rel = f
            .strip_prefix(&root)
            .expect("相对路径")
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "README.md" {
            continue;
        }
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let cat = rel.split('/').next().unwrap_or("");
        assert!(CATEGORIES.contains(&cat), "{rel} 不在已知类别目录里");
        assert!(
            is_dated_slug(&name),
            "{rel} 命名不符合 YYYY-MM-DD-<slug>.md"
        );
        let link = format!("]({rel})");
        assert!(
            index.contains(&link),
            "{rel} 没有在 docs/README.md 里补索引（应为 {link}）"
        );
    }
}

#[test]
fn index_links_resolve_to_existing_files() {
    let root = docs_dir();
    let index = std::fs::read_to_string(root.join("README.md")).expect("读取 docs/README.md");
    let mut checked = 0;
    for line in index.lines() {
        let Some(after) = line.split("](").nth(1) else {
            continue;
        };
        let Some(target) = after.split(')').next() else {
            continue;
        };
        if target.starts_with("http") || target.starts_with('#') {
            continue;
        }
        let p = root.join(target);
        assert!(
            p.is_file(),
            "docs/README.md 里的链接指向不存在的文件：{target}"
        );
        checked += 1;
    }
    assert!(checked > 0, "索引里应至少有一个相对链接");
}
