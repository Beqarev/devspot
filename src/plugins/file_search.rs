use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use async_trait::async_trait;
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use walkdir::WalkDir;

use crate::core::command::CommandRunner;
use crate::core::config::{ConfigStore, expand_tilde, format_display_path};
use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};
use crate::core::terminal;

const CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_INDEXED_FILES: usize = 10_000;
const MAX_PREFIXED_RESULTS: usize = 50;
const MAX_UNPREFIXED_RESULTS: usize = 15;
const MIN_UNPREFIXED_QUERY_LEN: usize = 2;

const PRUNED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "dist",
    "build",
    "__pycache__",
    ".cargo",
    ".next",
    ".turbo",
    ".Trash",
    "Library",
    ".cache",
    ".npm",
    ".pnpm-store",
    "Pods",
    "DerivedData",
];

const PRUNED_BUNDLE_EXTS: &[&str] = &[
    "app",
    "framework",
    "bundle",
    "xcodeproj",
    "xcworkspace",
    "pkg",
    "photoslibrary",
    "musiclibrary",
];

/// A discovered local file or folder entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub parent_display: String,
    pub extension: Option<String>,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
struct FileCache {
    config_revision: u64,
    fetched_at: Instant,
    entries: Vec<FileEntry>,
}

/// Plugin searching local documents and files (`file` / `f` or unprefixed).
pub struct FileSearchPlugin {
    config: Arc<ConfigStore>,
    runner: Arc<dyn CommandRunner>,
    cache: tokio::sync::Mutex<Option<FileCache>>,
}

impl FileSearchPlugin {
    pub fn new(config: Arc<ConfigStore>, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            config,
            runner,
            cache: tokio::sync::Mutex::new(None),
        }
    }

    async fn get_files(&self, force_refresh: bool) -> Result<Vec<FileEntry>, PluginError> {
        let (revision, cfg) = self.config.snapshot();
        let mut guard = self.cache.lock().await;

        if !force_refresh
            && let Some(cached) = guard.as_ref()
            && cached.config_revision == revision
            && cached.fetched_at.elapsed() < CACHE_TTL
        {
            return Ok(cached.entries.clone());
        }

        let roots: Vec<PathBuf> = cfg
            .file_roots
            .iter()
            .map(|root| expand_tilde(root))
            .collect();
        let max_depth = cfg.file_max_depth;
        let entries = tokio::task::spawn_blocking(move || discover_files(&roots, max_depth))
            .await
            .map_err(|err| PluginError::Internal(anyhow!("File scan task failed: {err}")))?;

        *guard = Some(FileCache {
            config_revision: revision,
            fetched_at: Instant::now(),
            entries: entries.clone(),
        });

        Ok(entries)
    }

    fn build_file_actions(
        &self,
        item_title: &str,
        file_path: &str,
    ) -> Result<(String, Vec<ActionItem>), PluginError> {
        let trimmed = validate_file_path(file_path)?;
        let title = if item_title.trim().is_empty() {
            Path::new(trimmed)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(trimmed)
        } else {
            item_title.trim()
        };
        let term = self.config.with_config(|cfg| cfg.terminal);

        Ok((
            format!("Actions for {title}"),
            vec![
                ActionItem {
                    id: "file_search:action:open".to_string(),
                    plugin_id: self.id(),
                    title: "Open".to_string(),
                    subtitle: trimmed.to_string(),
                    badge: Some("OPEN".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(100),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "file_search:action:reveal".to_string(),
                    plugin_id: self.id(),
                    title: "Reveal in Finder".to_string(),
                    subtitle: trimmed.to_string(),
                    badge: Some("FINDER".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(90),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "file_search:action:terminal".to_string(),
                    plugin_id: self.id(),
                    title: format!("Open Folder in {}", term.display_name()),
                    subtitle: trimmed.to_string(),
                    badge: Some("TERMINAL".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(80),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "file_search:action:copy".to_string(),
                    plugin_id: self.id(),
                    title: "Copy Path".to_string(),
                    subtitle: trimmed.to_string(),
                    badge: Some("COPY".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(70),
                    has_secondary_actions: false,
                },
            ],
        ))
    }
}

/// Scans `roots` up to `max_depth` for documents, files, and folders while pruning heavy/bundle trees.
pub fn discover_files(roots: &[PathBuf], max_depth: usize) -> Vec<FileEntry> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut entries = Vec::new();
    let home_dir = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);

    for root in roots {
        if entries.len() >= MAX_INDEXED_FILES {
            break;
        }
        if !root.is_dir() {
            continue;
        }

        let mut it = WalkDir::new(root)
            .follow_links(false)
            .max_depth(max_depth)
            .into_iter();

        while let Some(next) = it.next() {
            if entries.len() >= MAX_INDEXED_FILES {
                break;
            }

            let Ok(entry) = next else {
                continue;
            };
            if entry.depth() == 0 {
                continue;
            }

            let file_name = entry.file_name().to_string_lossy();
            let is_dir = entry.file_type().is_dir();

            if file_name.starts_with('.') {
                if is_dir {
                    it.skip_current_dir();
                }
                continue;
            }

            let path = entry.path();
            if is_dir {
                let is_pruned_dir = PRUNED_DIRS.iter().any(|pruned| *pruned == file_name);
                let is_pruned_bundle = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    PRUNED_BUNDLE_EXTS
                        .iter()
                        .any(|ext| e.eq_ignore_ascii_case(ext))
                });
                if is_pruned_dir || is_pruned_bundle {
                    it.skip_current_dir();
                    continue;
                }

                record_entry(path, true, home_dir.as_deref(), &mut seen, &mut entries);
                continue;
            }

            let is_file =
                entry.file_type().is_file() || (entry.file_type().is_symlink() && path.is_file());
            if is_file {
                record_entry(path, false, home_dir.as_deref(), &mut seen, &mut entries);
            }
        }
    }

    entries.sort_by(|a, b| {
        a.is_dir
            .cmp(&b.is_dir)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.path.cmp(&b.path))
    });

    entries
}

fn record_entry(
    path: &Path,
    is_dir: bool,
    home_dir: Option<&Path>,
    seen: &mut HashSet<PathBuf>,
    entries: &mut Vec<FileEntry>,
) {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !seen.insert(canonical) {
        return;
    }

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    let parent_display = path
        .parent()
        .map(|parent| format_display_path(parent, home_dir))
        .unwrap_or_default();
    let extension = if is_dir {
        None
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .filter(|e| (1..=6).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(|e| e.to_ascii_uppercase())
    };

    entries.push(FileEntry {
        name,
        path: path.to_path_buf(),
        parent_display,
        extension,
        is_dir,
    });
}

fn parse_file_query(query: &str) -> Option<(String, bool, bool)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let first_end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let prefix = &trimmed[..first_end];
    if prefix.eq_ignore_ascii_case("file") || prefix.eq_ignore_ascii_case("f") {
        let remainder = trimmed[first_end..].trim();
        let mut force_refresh = false;
        let mut filter_parts = Vec::new();
        for token in remainder.split_whitespace() {
            if token.eq_ignore_ascii_case("--refresh") {
                force_refresh = true;
            } else {
                filter_parts.push(token);
            }
        }
        return Some((filter_parts.join(" "), force_refresh, true));
    }

    if trimmed.chars().count() < MIN_UNPREFIXED_QUERY_LEN {
        return None;
    }

    Some((trimmed.to_string(), false, false))
}

fn validate_file_path(raw: &str) -> Result<&str, PluginError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return Err(PluginError::InvalidInput(format!(
            "Invalid file path `{raw}`"
        )));
    }
    Ok(trimmed)
}

fn filter_and_sort_files(entries: Vec<FileEntry>, filter: &str, limit: usize) -> Vec<FileEntry> {
    if filter.is_empty() {
        return entries.into_iter().take(limit).collect();
    }

    let pattern = Pattern::new(
        filter,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();

    let mut scored: Vec<(bool, u32, u32, bool, usize, FileEntry)> = entries
        .into_iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            let name_score = pattern.score(Utf32Str::new(&entry.name, &mut buf), &mut matcher);
            let combined = format!("{}/{}", entry.parent_display, entry.name);
            let full_score = pattern.score(Utf32Str::new(&combined, &mut buf), &mut matcher);
            if name_score.is_none() && full_score.is_none() {
                return None;
            }
            let is_dir = entry.is_dir;
            Some((
                name_score.is_some(),
                name_score.unwrap_or(0),
                full_score.unwrap_or(0),
                is_dir,
                idx,
                entry,
            ))
        })
        .collect();

    scored.sort_by_key(|(has_name, name_score, full_score, is_dir, idx, _)| {
        (
            Reverse(*has_name),
            Reverse(*name_score),
            Reverse(*full_score),
            *is_dir,
            *idx,
        )
    });

    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, _, _, _, entry)| entry)
        .collect()
}

#[async_trait]
impl LauncherPlugin for FileSearchPlugin {
    fn id(&self) -> &'static str {
        "file_search"
    }

    fn display_name(&self) -> &'static str {
        "Files & Documents"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["file", "f"]
    }

    fn matches(&self, query: &str) -> bool {
        parse_file_query(query).is_some()
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        vec![(
            "file".to_string(),
            "file".to_string(),
            "Search files & folders".to_string(),
        )]
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let Some((filter, force_refresh, is_prefixed)) = parse_file_query(query) else {
            return Ok(Vec::new());
        };

        let entries = self.get_files(force_refresh).await?;
        let limit = if is_prefixed {
            MAX_PREFIXED_RESULTS
        } else {
            MAX_UNPREFIXED_RESULTS
        };
        let matched = filter_and_sort_files(entries, &filter, limit);

        let items = matched
            .into_iter()
            .map(|entry| {
                let path_str = entry.path.to_string_lossy().to_string();
                let badge = if entry.is_dir {
                    "FOLDER".to_string()
                } else {
                    entry.extension.unwrap_or_else(|| "FILE".to_string())
                };
                ActionItem {
                    id: format!("file_search:entry:{path_str}"),
                    plugin_id: self.id(),
                    title: entry.name,
                    subtitle: entry.parent_display,
                    badge: Some(badge),
                    payload: path_str,
                    score_hint: Some(if entry.is_dir { 75 } else { 85 }),
                    has_secondary_actions: true,
                }
            })
            .collect();

        Ok(items)
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        let path = validate_file_path(&item.payload)?;

        if item.id.starts_with("file_search:entry:") || item.id == "file_search:action:open" {
            self.runner.spawn_detached("open", &[path], None).await?;
            let label = Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(item.title.as_str());
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Opened {label}")),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "file_search:action:reveal" {
            self.runner
                .spawn_detached("open", &["-R", path], None)
                .await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some("Revealed in Finder".to_string()),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "file_search:action:terminal" {
            let term = self.config.with_config(|cfg| cfg.terminal);
            let p = Path::new(path);
            let target_dir = if p.is_dir() {
                p
            } else {
                p.parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(p)
            };
            terminal::open_directory(self.runner.as_ref(), term, target_dir).await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Opened in {}", term.display_name())),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "file_search:action:copy" {
            return Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some("Copied file path".to_string()),
                hide_after: true,
            });
        }

        Err(PluginError::InvalidInput(format!(
            "Unsupported file_search action `{}`",
            item.id
        )))
    }

    async fn secondary_actions(
        &self,
        item: &ActionItem,
    ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
        if !item.id.starts_with("file_search:entry:") {
            return Ok(None);
        }
        let menu = self.build_file_actions(&item.title, &item.payload)?;
        Ok(Some(menu))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::core::command::CommandOutput;
    use crate::core::config::DevSpotConfig;
    use crate::core::terminal::TerminalApp;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-files-{name}-{nanos}-{seq}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl RecordingRunner {
        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().expect("lock").clone()
        }
    }

    #[async_trait]
    impl CommandRunner for RecordingRunner {
        async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
            self.calls.lock().expect("lock").push((
                program.to_string(),
                args.iter().map(|s| s.to_string()).collect(),
            ));
            Ok(CommandOutput {
                status_success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }
    }

    #[test]
    fn discover_files_finds_files_and_folders_extracts_extensions_and_prunes_heavy_trees() {
        let root = unique_temp_dir("discover");
        let docs = root.join("Documents");
        let sub = docs.join("Reports");
        std::fs::create_dir_all(&sub).expect("create sub");

        std::fs::write(docs.join("Resume.pdf"), "pdf").expect("pdf");
        std::fs::write(sub.join("notes.docx"), "docx").expect("docx");
        std::fs::write(docs.join("main.rs"), "fn main() {}").expect("rs");
        std::fs::write(docs.join("README"), "no ext").expect("no ext");
        std::fs::write(docs.join("archive.toolongext"), "long").expect("long ext");
        std::fs::write(docs.join(".DS_Store"), "hidden").expect("hidden file");

        // Too deep when max_depth == 2
        let deep = sub.join("Nested");
        std::fs::create_dir_all(&deep).expect("create deep");
        std::fs::write(deep.join("deep_secret.txt"), "deep").expect("deep file");

        // Pruned dirs and macOS bundles
        std::fs::create_dir_all(docs.join("node_modules").join("pkg")).expect("node_modules");
        std::fs::write(docs.join("node_modules").join("pkg").join("index.js"), "")
            .expect("node_modules file");
        std::fs::create_dir_all(docs.join(".git").join("objects")).expect(".git");
        std::fs::write(docs.join(".git").join("config"), "").expect("git config");
        std::fs::create_dir_all(docs.join("target").join("debug")).expect("target");
        std::fs::write(docs.join("target").join("debug").join("bin"), "").expect("target file");
        std::fs::create_dir_all(docs.join("Demo.app").join("Contents")).expect("app bundle");
        std::fs::write(
            docs.join("Demo.app").join("Contents").join("Info.plist"),
            "",
        )
        .expect("app plist");

        let entries = discover_files(&[docs.clone(), docs.clone(), root.join("missing")], 2);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "archive.toolongext",
                "main.rs",
                "notes.docx",
                "README",
                "Resume.pdf",
                "Nested",
                "Reports"
            ]
        );
        assert!(!names.contains(&"deep_secret.txt"));

        let pdf = entries
            .iter()
            .find(|e| e.name == "Resume.pdf")
            .expect("pdf entry");
        assert_eq!(pdf.extension.as_deref(), Some("PDF"));
        assert!(!pdf.is_dir);

        let docx = entries
            .iter()
            .find(|e| e.name == "notes.docx")
            .expect("docx entry");
        assert_eq!(docx.extension.as_deref(), Some("DOCX"));

        let rs = entries
            .iter()
            .find(|e| e.name == "main.rs")
            .expect("rs entry");
        assert_eq!(rs.extension.as_deref(), Some("RS"));

        let readme = entries
            .iter()
            .find(|e| e.name == "README")
            .expect("readme entry");
        assert_eq!(readme.extension, None);

        let long_ext = entries
            .iter()
            .find(|e| e.name == "archive.toolongext")
            .expect("long ext");
        assert_eq!(long_ext.extension, None);

        let folder = entries
            .iter()
            .find(|e| e.name == "Reports")
            .expect("folder entry");
        assert!(folder.is_dir);
        assert_eq!(folder.extension, None);

        let empty = discover_files(&[root.join("nonexistent")], 4);
        assert!(empty.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn cache_refresh_reload_prefixed_and_unprefixed_queries_work() {
        let root = unique_temp_dir("cache");
        let cfg_path = root.join("config.toml");
        let downloads = root.join("Downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        std::fs::write(downloads.join("BEQA_CV.pdf"), "cv").expect("cv");
        std::fs::write(downloads.join("Order_Details.pdf"), "order").expect("order");

        let cfg = DevSpotConfig {
            file_roots: vec![downloads.to_string_lossy().to_string()],
            file_max_depth: 3,
            ..DevSpotConfig::default()
        };
        std::fs::write(
            &cfg_path,
            format!(
                "file_roots = [\"{}\"]\nfile_max_depth = 3\n",
                downloads.to_string_lossy()
            ),
        )
        .expect("write cfg");

        let store = Arc::new(ConfigStore::new(cfg_path, cfg));
        let plugin =
            FileSearchPlugin::new(Arc::clone(&store), Arc::new(RecordingRunner::default()));

        assert!(!plugin.matches(""));
        assert!(!plugin.matches("   "));
        assert!(!plugin.matches("a")); // 1-char unprefixed is ignored
        assert!(plugin.matches("f"));
        assert!(plugin.matches("file"));
        assert!(plugin.matches("FILE pdf"));
        assert!(plugin.matches("cv"));
        assert!(plugin.matches("order"));

        assert!(plugin.query("a").await.expect("1-char query").is_empty());

        let all = plugin.query("file").await.expect("bare file");
        assert_eq!(all.len(), 2);

        let by_f = plugin.query("f cv").await.expect("f cv");
        assert!(!by_f.is_empty());
        assert_eq!(by_f[0].title, "BEQA_CV.pdf");
        assert_eq!(by_f[0].badge.as_deref(), Some("PDF"));

        let by_exact = plugin.query("f beqa_cv").await.expect("f beqa_cv");
        assert_eq!(by_exact.len(), 1);
        assert_eq!(by_exact[0].title, "BEQA_CV.pdf");

        let by_ext = plugin.query("FILE pdf").await.expect("FILE pdf");
        assert_eq!(by_ext.len(), 2);

        let unprefixed = plugin.query("order").await.expect("unprefixed order");
        assert!(!unprefixed.is_empty());
        assert_eq!(unprefixed[0].title, "Order_Details.pdf");

        // Add third file while cache is warm
        std::fs::write(downloads.join("Invoice.txt"), "inv").expect("invoice");
        let cached = plugin.query("file").await.expect("cached");
        assert_eq!(cached.len(), 2);

        // `f --refresh` and `file --refresh` bypass TTL cache
        let refreshed = plugin.query("f --refresh").await.expect("f refresh");
        assert_eq!(refreshed.len(), 3);

        // Add fourth file and invalidate via ConfigStore reload (without --refresh)
        std::fs::write(downloads.join("Syllabus.docx"), "syl").expect("syllabus");
        store.reload().await.expect("reload");
        let after_reload = plugin.query("syllabus").await.expect("reload");
        assert_eq!(after_reload.len(), 1);
        assert_eq!(after_reload[0].title, "Syllabus.docx");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn execute_and_secondary_actions_handle_files_dirs_and_reject_unsafe_paths() {
        let root = unique_temp_dir("exec");
        let folder = root.join("Docs");
        std::fs::create_dir_all(&folder).expect("docs folder");
        let file_path = folder.join("notes.md");
        std::fs::write(&file_path, "# notes").expect("write file");

        let cfg = DevSpotConfig {
            terminal: TerminalApp::ITerm,
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::in_memory(cfg));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = FileSearchPlugin::new(store, runner.clone());

        let file_str = file_path.to_string_lossy().to_string();
        let folder_str = folder.to_string_lossy().to_string();

        let file_item = ActionItem {
            id: format!("file_search:entry:{file_str}"),
            plugin_id: "file_search",
            title: "notes.md".to_string(),
            subtitle: folder_str.clone(),
            badge: Some("MD".to_string()),
            payload: file_str.clone(),
            score_hint: Some(85),
            has_secondary_actions: true,
        };
        let dir_item = ActionItem {
            id: format!("file_search:entry:{folder_str}"),
            plugin_id: "file_search",
            title: "Docs".to_string(),
            subtitle: root.to_string_lossy().to_string(),
            badge: Some("FOLDER".to_string()),
            payload: folder_str.clone(),
            score_hint: Some(75),
            has_secondary_actions: true,
        };

        let open_res = plugin.execute(&file_item).await.expect("open file");
        assert_eq!(
            open_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Opened notes.md".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        let (menu_title, menu_items) = plugin
            .secondary_actions(&file_item)
            .await
            .expect("secondary")
            .expect("menu");
        assert_eq!(menu_title, "Actions for notes.md");
        assert_eq!(menu_items.len(), 4);
        assert_eq!(menu_items[0].id, "file_search:action:open");
        assert_eq!(menu_items[1].id, "file_search:action:reveal");
        assert_eq!(menu_items[2].id, "file_search:action:terminal");
        assert_eq!(menu_items[2].title, "Open Folder in iTerm2");
        assert_eq!(menu_items[3].id, "file_search:action:copy");

        assert!(
            plugin
                .secondary_actions(&menu_items[0])
                .await
                .expect("non-entry")
                .is_none()
        );

        plugin.execute(&menu_items[0]).await.expect("action open");
        plugin.execute(&menu_items[1]).await.expect("action reveal");
        let term_file = plugin
            .execute(&menu_items[2])
            .await
            .expect("action terminal file");
        assert_eq!(
            term_file,
            ExecutionOutcome::RunCommand {
                notice: Some("Opened in iTerm2".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        let (_, dir_menu) = plugin
            .secondary_actions(&dir_item)
            .await
            .expect("dir secondary")
            .expect("dir menu");
        plugin
            .execute(&dir_menu[2])
            .await
            .expect("action terminal dir");

        let copy_res = plugin.execute(&menu_items[3]).await.expect("action copy");
        assert_eq!(
            copy_res,
            ExecutionOutcome::CopyToClipboard {
                text: file_str.clone(),
                notice: Some("Copied file path".to_string()),
                hide_after: true,
            }
        );

        for bad_payload in ["", "   ", "-rf", "--open"] {
            let err = plugin
                .execute(&ActionItem {
                    payload: bad_payload.to_string(),
                    ..file_item.clone()
                })
                .await
                .expect_err("unsafe path must error");
            assert!(matches!(err, PluginError::InvalidInput(_)));
        }

        let bad_id = plugin
            .execute(&ActionItem {
                id: "file_search:unknown".to_string(),
                ..file_item
            })
            .await
            .expect_err("unknown id must error");
        assert!(matches!(bad_id, PluginError::InvalidInput(_)));

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![
                ("open".to_string(), vec![file_str.clone()]),
                ("open".to_string(), vec![file_str.clone()]),
                ("open".to_string(), vec!["-R".to_string(), file_str]),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "iTerm".to_string(), folder_str.clone()]
                ),
                (
                    "open".to_string(),
                    vec!["-a".to_string(), "iTerm".to_string(), folder_str]
                ),
            ]
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
