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

const CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_PREFIXED_RESULTS: usize = 100;
const MAX_UNPREFIXED_RESULTS: usize = 15;
const MAX_APP_SCAN_DEPTH: usize = 2;
const PRUNED_BUNDLE_EXTS: &[&str] = &["framework", "bundle", "kext", "prefpane"];

/// A discovered macOS `.app` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    pub path: PathBuf,
    pub display_path: String,
}

#[derive(Debug, Clone)]
struct AppCache {
    config_revision: u64,
    fetched_at: Instant,
    entries: Vec<AppEntry>,
}

/// Plugin searching and launching installed macOS `.app` bundles (`app` or unprefixed).
pub struct AppLauncherPlugin {
    config: Arc<ConfigStore>,
    runner: Arc<dyn CommandRunner>,
    cache: tokio::sync::Mutex<Option<AppCache>>,
}

impl AppLauncherPlugin {
    pub fn new(config: Arc<ConfigStore>, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            config,
            runner,
            cache: tokio::sync::Mutex::new(None),
        }
    }

    async fn get_apps(&self, force_refresh: bool) -> Result<Vec<AppEntry>, PluginError> {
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
            .app_roots
            .iter()
            .map(|root| expand_tilde(root))
            .collect();
        let entries = tokio::task::spawn_blocking(move || discover_apps(&roots))
            .await
            .map_err(|err| PluginError::Internal(anyhow!("App scan task failed: {err}")))?;

        *guard = Some(AppCache {
            config_revision: revision,
            fetched_at: Instant::now(),
            entries: entries.clone(),
        });

        Ok(entries)
    }

    fn build_app_actions(
        &self,
        app_name: &str,
        app_path: &str,
    ) -> Result<(String, Vec<ActionItem>), PluginError> {
        let trimmed = validate_app_path(app_path)?;
        let title = if app_name.trim().is_empty() {
            Path::new(trimmed)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(trimmed)
        } else {
            app_name.trim()
        };

        Ok((
            format!("Actions for {title}"),
            vec![
                ActionItem {
                    id: "app_launcher:action:open".to_string(),
                    plugin_id: self.id(),
                    title: "Open Application".to_string(),
                    subtitle: trimmed.to_string(),
                    badge: Some("OPEN".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(100),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "app_launcher:action:reveal".to_string(),
                    plugin_id: self.id(),
                    title: "Reveal in Finder".to_string(),
                    subtitle: trimmed.to_string(),
                    badge: Some("FINDER".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(90),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "app_launcher:action:copy".to_string(),
                    plugin_id: self.id(),
                    title: "Copy Path".to_string(),
                    subtitle: trimmed.to_string(),
                    badge: Some("COPY".to_string()),
                    payload: trimmed.to_string(),
                    score_hint: Some(80),
                    has_secondary_actions: false,
                },
            ],
        ))
    }
}

/// Scans `roots` up to `MAX_APP_SCAN_DEPTH` for macOS `.app` bundles without descending into bundles.
pub fn discover_apps(roots: &[PathBuf]) -> Vec<AppEntry> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut apps = Vec::new();
    let home_dir = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);

    for root in roots {
        if !root.is_dir() {
            continue;
        }

        let mut it = WalkDir::new(root)
            .follow_links(false)
            .max_depth(MAX_APP_SCAN_DEPTH)
            .into_iter();

        while let Some(next) = it.next() {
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
            let ext = path.extension().and_then(|e| e.to_str());

            if ext.is_some_and(|e| e.eq_ignore_ascii_case("app")) {
                let is_app_bundle = is_dir || (entry.file_type().is_symlink() && path.is_dir());
                if is_app_bundle
                    && let Some(name) = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                {
                    let canonical =
                        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                    if seen.insert(canonical) {
                        let display_path = format_display_path(path, home_dir.as_deref());
                        apps.push(AppEntry {
                            name: name.to_string(),
                            path: path.to_path_buf(),
                            display_path,
                        });
                    }
                }
                if is_dir {
                    it.skip_current_dir();
                }
                continue;
            }

            if is_dir
                && ext.is_some_and(|e| {
                    PRUNED_BUNDLE_EXTS
                        .iter()
                        .any(|pruned| e.eq_ignore_ascii_case(pruned))
                })
            {
                it.skip_current_dir();
            }
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });

    apps
}

fn parse_app_query(query: &str) -> Option<(String, bool, bool)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let first_end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let prefix = &trimmed[..first_end];
    if prefix.eq_ignore_ascii_case("app") {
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

    Some((trimmed.to_string(), false, false))
}

fn validate_app_path(raw: &str) -> Result<&str, PluginError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return Err(PluginError::InvalidInput(format!(
            "Invalid application path `{raw}`"
        )));
    }
    Ok(trimmed)
}

fn filter_and_sort_apps(apps: Vec<AppEntry>, filter: &str, limit: usize) -> Vec<AppEntry> {
    if filter.is_empty() {
        return apps.into_iter().take(limit).collect();
    }

    let pattern = Pattern::new(
        filter,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();

    let mut scored: Vec<(bool, u32, u32, usize, AppEntry)> = apps
        .into_iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            let name_score = pattern.score(Utf32Str::new(&entry.name, &mut buf), &mut matcher);
            let path_score =
                pattern.score(Utf32Str::new(&entry.display_path, &mut buf), &mut matcher);
            if name_score.is_none() && path_score.is_none() {
                return None;
            }
            Some((
                name_score.is_some(),
                name_score.unwrap_or(0),
                path_score.unwrap_or(0),
                idx,
                entry,
            ))
        })
        .collect();

    scored.sort_by_key(|(has_name, name_score, path_score, idx, _)| {
        (
            Reverse(*has_name),
            Reverse(*name_score),
            Reverse(*path_score),
            *idx,
        )
    });

    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, _, _, entry)| entry)
        .collect()
}

#[async_trait]
impl LauncherPlugin for AppLauncherPlugin {
    fn id(&self) -> &'static str {
        "app_launcher"
    }

    fn display_name(&self) -> &'static str {
        "Applications"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["app"]
    }

    fn matches(&self, query: &str) -> bool {
        !query.trim().is_empty()
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        vec![(
            "app".to_string(),
            "app".to_string(),
            "Launch macOS apps".to_string(),
        )]
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let Some((filter, force_refresh, is_prefixed)) = parse_app_query(query) else {
            return Ok(Vec::new());
        };

        let apps = self.get_apps(force_refresh).await?;
        let limit = if is_prefixed {
            MAX_PREFIXED_RESULTS
        } else {
            MAX_UNPREFIXED_RESULTS
        };
        let matched = filter_and_sort_apps(apps, &filter, limit);

        let items = matched
            .into_iter()
            .map(|entry| {
                let path_str = entry.path.to_string_lossy().to_string();
                ActionItem {
                    id: format!("app_launcher:app:{path_str}"),
                    plugin_id: self.id(),
                    title: entry.name,
                    subtitle: entry.display_path,
                    badge: Some("APP".to_string()),
                    payload: path_str,
                    score_hint: Some(100),
                    has_secondary_actions: true,
                }
            })
            .collect();

        Ok(items)
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        let path = validate_app_path(&item.payload)?;

        if item.id.starts_with("app_launcher:app:") || item.id == "app_launcher:action:open" {
            self.runner.spawn_detached("open", &[path], None).await?;
            let label = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(item.title.as_str());
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Launched {label}")),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "app_launcher:action:reveal" {
            self.runner
                .spawn_detached("open", &["-R", path], None)
                .await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some("Revealed in Finder".to_string()),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "app_launcher:action:copy" {
            return Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some("Copied app path".to_string()),
                hide_after: true,
            });
        }

        Err(PluginError::InvalidInput(format!(
            "Unsupported app_launcher action `{}`",
            item.id
        )))
    }

    async fn secondary_actions(
        &self,
        item: &ActionItem,
    ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
        if !item.id.starts_with("app_launcher:app:") {
            return Ok(None);
        }
        let menu = self.build_app_actions(&item.title, &item.payload)?;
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

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-apps-{name}-{nanos}-{seq}"));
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
    fn discover_apps_finds_depth1_and_depth2_skips_nested_helpers_hidden_and_dedups() {
        let root = unique_temp_dir("discover");
        let apps_dir = root.join("Applications");
        let sys_apps_dir = root.join("SystemApps");

        // Depth 1 app with a nested helper inside Contents/
        let chrome = apps_dir.join("Google Chrome.app");
        std::fs::create_dir_all(chrome.join("Contents").join("Helpers").join("Helper.app"))
            .expect("chrome with nested helper");

        // Depth 2 app under subfolder (e.g. Utilities/Terminal.app)
        let term = sys_apps_dir.join("Utilities").join("Terminal.app");
        std::fs::create_dir_all(term.join("Contents")).expect("utilities terminal");

        // Depth 3 app should be beyond MAX_APP_SCAN_DEPTH
        let too_deep = apps_dir.join("A").join("B").join("Deep.app");
        std::fs::create_dir_all(too_deep.join("Contents")).expect("deep app");

        // Hidden dir & non-app bundles must be skipped
        std::fs::create_dir_all(apps_dir.join(".hidden").join("Secret.app")).expect("hidden app");
        std::fs::create_dir_all(apps_dir.join("Some.framework").join("Inside.app"))
            .expect("framework");

        // Regular file named `.app` is not an app bundle directory
        std::fs::write(apps_dir.join("NotABundle.app"), "plain file").expect("file");

        // Duplicate roots & missing roots
        let entries = discover_apps(&[
            apps_dir.clone(),
            apps_dir.clone(),
            sys_apps_dir,
            root.join("missing"),
        ]);

        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Google Chrome", "Terminal"]);

        let empty = discover_apps(&[root.join("does-not-exist")]);
        assert!(empty.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn cache_refresh_flag_config_reload_and_prefixed_unprefixed_queries_work() {
        let root = unique_temp_dir("cache");
        let cfg_path = root.join("config.toml");
        let apps_dir = root.join("Applications");
        std::fs::create_dir_all(apps_dir.join("Cursor.app").join("Contents")).expect("cursor");
        std::fs::create_dir_all(apps_dir.join("Google Chrome.app").join("Contents"))
            .expect("chrome");

        let cfg = DevSpotConfig {
            app_roots: vec![apps_dir.to_string_lossy().to_string()],
            ..DevSpotConfig::default()
        };
        std::fs::write(
            &cfg_path,
            format!("app_roots = [\"{}\"]\n", apps_dir.to_string_lossy()),
        )
        .expect("write cfg");

        let store = Arc::new(ConfigStore::new(cfg_path, cfg));
        let plugin =
            AppLauncherPlugin::new(Arc::clone(&store), Arc::new(RecordingRunner::default()));

        assert!(!plugin.matches(""));
        assert!(!plugin.matches("   "));
        assert!(plugin.matches("app"));
        assert!(plugin.matches("APP chrome"));
        assert!(plugin.matches("chrome"));

        let all = plugin.query("app").await.expect("bare app");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title, "Cursor");
        assert_eq!(all[1].title, "Google Chrome");

        let fuzzy = plugin
            .query("app gchrome")
            .await
            .expect("fuzzy app gchrome");
        assert_eq!(fuzzy.len(), 1);
        assert_eq!(fuzzy[0].title, "Google Chrome");

        let unprefixed = plugin.query("chrome").await.expect("unprefixed chrome");
        assert_eq!(unprefixed.len(), 1);
        assert_eq!(unprefixed[0].title, "Google Chrome");

        // Add third app while cache is warm
        std::fs::create_dir_all(apps_dir.join("Docker.app").join("Contents")).expect("docker");
        let cached = plugin.query("APP").await.expect("cached");
        assert_eq!(cached.len(), 2);

        // `app --refresh` bypasses TTL cache
        let refreshed = plugin.query("app --refresh").await.expect("refresh");
        assert_eq!(refreshed.len(), 3);

        // Add fourth app and bump config revision via reload
        std::fs::create_dir_all(apps_dir.join("Ghostty.app").join("Contents")).expect("ghostty");
        store.reload().await.expect("reload config");
        let after_reload = plugin.query("ghostty").await.expect("after reload");
        assert_eq!(after_reload.len(), 1);
        assert_eq!(after_reload[0].title, "Ghostty");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn execute_and_secondary_actions_dispatch_open_reveal_copy_and_reject_unsafe_paths() {
        let store = Arc::new(ConfigStore::in_memory(DevSpotConfig::default()));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = AppLauncherPlugin::new(store, runner.clone());

        let app_item = ActionItem {
            id: "app_launcher:app:/Applications/Cursor.app".to_string(),
            plugin_id: "app_launcher",
            title: "Cursor".to_string(),
            subtitle: "/Applications/Cursor.app".to_string(),
            badge: Some("APP".to_string()),
            payload: "/Applications/Cursor.app".to_string(),
            score_hint: Some(100),
            has_secondary_actions: true,
        };

        let exec_res = plugin.execute(&app_item).await.expect("launch app");
        assert_eq!(
            exec_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Launched Cursor".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        let (menu_title, menu_items) = plugin
            .secondary_actions(&app_item)
            .await
            .expect("secondary")
            .expect("menu");
        assert_eq!(menu_title, "Actions for Cursor");
        assert_eq!(menu_items.len(), 3);
        assert_eq!(menu_items[0].id, "app_launcher:action:open");
        assert_eq!(menu_items[1].id, "app_launcher:action:reveal");
        assert_eq!(menu_items[2].id, "app_launcher:action:copy");

        // Non-app item has no secondary actions
        assert!(
            plugin
                .secondary_actions(&menu_items[0])
                .await
                .expect("non-app secondary")
                .is_none()
        );

        let open_action = plugin.execute(&menu_items[0]).await.expect("open action");
        assert_eq!(
            open_action,
            ExecutionOutcome::RunCommand {
                notice: Some("Launched Cursor".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        let reveal_action = plugin.execute(&menu_items[1]).await.expect("reveal action");
        assert_eq!(
            reveal_action,
            ExecutionOutcome::RunCommand {
                notice: Some("Revealed in Finder".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        let copy_action = plugin.execute(&menu_items[2]).await.expect("copy action");
        assert_eq!(
            copy_action,
            ExecutionOutcome::CopyToClipboard {
                text: "/Applications/Cursor.app".to_string(),
                notice: Some("Copied app path".to_string()),
                hide_after: true,
            }
        );

        // Rejects empty or flag-like payloads and unsupported action IDs
        for bad_payload in ["", "   ", "-a", "--help"] {
            let err = plugin
                .execute(&ActionItem {
                    payload: bad_payload.to_string(),
                    ..app_item.clone()
                })
                .await
                .expect_err("unsafe path must fail");
            assert!(matches!(err, PluginError::InvalidInput(_)));
        }

        let bad_id = plugin
            .execute(&ActionItem {
                id: "app_launcher:unknown".to_string(),
                ..app_item
            })
            .await
            .expect_err("unknown id must fail");
        assert!(matches!(bad_id, PluginError::InvalidInput(_)));

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![
                (
                    "open".to_string(),
                    vec!["/Applications/Cursor.app".to_string()]
                ),
                (
                    "open".to_string(),
                    vec!["/Applications/Cursor.app".to_string()]
                ),
                (
                    "open".to_string(),
                    vec!["-R".to_string(), "/Applications/Cursor.app".to_string()]
                ),
            ]
        );
    }
}
