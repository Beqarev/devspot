use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use async_trait::async_trait;
use walkdir::WalkDir;

use crate::core::command::CommandRunner;
use crate::core::config::{ConfigStore, EditorConfig, expand_tilde};
use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};
use crate::core::terminal;

const CACHE_TTL: Duration = Duration::from_secs(30);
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
];
const PROJECT_MARKERS: &[&str] = &["Cargo.toml", "package.json", "pyproject.toml", "go.mod"];

/// A discovered local repository or project directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    pub name: String,
    pub path: PathBuf,
    pub display_path: String,
    pub is_git_repo: bool,
}

#[derive(Debug, Clone)]
struct ProjectCache {
    config_revision: u64,
    fetched_at: Instant,
    entries: Vec<ProjectEntry>,
}

/// Plugin discovering local Git repositories and project folders (`repo` / `p`).
pub struct RepoOpenerPlugin {
    config: Arc<ConfigStore>,
    runner: Arc<dyn CommandRunner>,
    cache: tokio::sync::Mutex<Option<ProjectCache>>,
}

impl RepoOpenerPlugin {
    pub fn new(config: Arc<ConfigStore>, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            config,
            runner,
            cache: tokio::sync::Mutex::new(None),
        }
    }

    async fn get_projects(&self, force_refresh: bool) -> Result<Vec<ProjectEntry>, PluginError> {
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
            .project_roots
            .iter()
            .map(|root| expand_tilde(root))
            .collect();
        let max_depth = cfg.max_scan_depth;

        let entries = tokio::task::spawn_blocking(move || discover_projects(&roots, max_depth))
            .await
            .map_err(|err| PluginError::Internal(anyhow!("Project scan task failed: {err}")))?;

        *guard = Some(ProjectCache {
            config_revision: revision,
            fetched_at: Instant::now(),
            entries: entries.clone(),
        });

        Ok(entries)
    }

    fn build_project_actions(
        &self,
        project_path: &str,
    ) -> Result<(String, Vec<ActionItem>), PluginError> {
        let trimmed = project_path.trim();
        if trimmed.is_empty() {
            return Err(PluginError::InvalidInput(
                "Project path cannot be empty".to_string(),
            ));
        }

        let path = Path::new(trimmed);
        let project_name = path.file_name().and_then(|n| n.to_str()).unwrap_or(trimmed);

        let cfg = self.config.config();
        let mut installed_editors: Vec<(usize, &EditorConfig)> = Vec::new();
        let mut fallback_editors: Vec<(usize, &EditorConfig)> = Vec::new();

        for (idx, editor) in cfg.editors.iter().enumerate() {
            if editor.app.as_deref().is_some_and(is_macos_app_installed) {
                installed_editors.push((idx, editor));
            } else {
                fallback_editors.push((idx, editor));
            }
        }

        let mut items = Vec::with_capacity(cfg.editors.len() + 3);
        for (idx, editor) in installed_editors {
            items.push(ActionItem {
                id: format!("repo_opener:action:editor:{idx}"),
                plugin_id: self.id(),
                title: format!("Open in {}", editor.name),
                subtitle: trimmed.to_string(),
                badge: Some("Editor".to_string()),
                payload: trimmed.to_string(),
                score_hint: Some(100),
                has_secondary_actions: false,
            });
        }
        for (idx, editor) in fallback_editors {
            items.push(ActionItem {
                id: format!("repo_opener:action:editor:{idx}"),
                plugin_id: self.id(),
                title: format!("Open in {}", editor.name),
                subtitle: trimmed.to_string(),
                badge: Some("CLI".to_string()),
                payload: trimmed.to_string(),
                score_hint: Some(85),
                has_secondary_actions: false,
            });
        }

        items.push(ActionItem {
            id: "repo_opener:action:terminal".to_string(),
            plugin_id: self.id(),
            title: format!("Open in {}", cfg.terminal.display_name()),
            subtitle: trimmed.to_string(),
            badge: Some("Terminal".to_string()),
            payload: trimmed.to_string(),
            score_hint: Some(80),
            has_secondary_actions: false,
        });

        items.push(ActionItem {
            id: "repo_opener:action:finder".to_string(),
            plugin_id: self.id(),
            title: "Reveal in Finder".to_string(),
            subtitle: trimmed.to_string(),
            badge: Some("Finder".to_string()),
            payload: trimmed.to_string(),
            score_hint: Some(75),
            has_secondary_actions: false,
        });

        items.push(ActionItem {
            id: "repo_opener:action:copy".to_string(),
            plugin_id: self.id(),
            title: "Copy Path".to_string(),
            subtitle: trimmed.to_string(),
            badge: Some("Copy".to_string()),
            payload: trimmed.to_string(),
            score_hint: Some(70),
            has_secondary_actions: false,
        });

        Ok((format!("Actions for {project_name}"), items))
    }
}

/// Scans `roots` up to `max_depth` for `.git` repositories and project marker directories.
pub fn discover_projects(roots: &[PathBuf], max_depth: usize) -> Vec<ProjectEntry> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut projects = Vec::new();
    let home_dir = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);

    for root in roots {
        if !root.is_dir() {
            continue;
        }

        let mut it = WalkDir::new(root)
            .follow_links(false)
            .max_depth(max_depth)
            .into_iter();

        while let Some(next) = it.next() {
            let Ok(entry) = next else {
                continue;
            };
            if !entry.file_type().is_dir() {
                continue;
            }

            let path = entry.path();
            let dir_name = entry.file_name().to_string_lossy();
            if entry.depth() > 0 && PRUNED_DIRS.iter().any(|pruned| *pruned == dir_name) {
                it.skip_current_dir();
                continue;
            }

            let is_git_repo = path.join(".git").exists();
            let has_marker = !is_git_repo
                && PROJECT_MARKERS
                    .iter()
                    .any(|marker| path.join(marker).exists());

            if is_git_repo || has_marker {
                let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                if seen.insert(canonical) {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| path.to_string_lossy().to_string());
                    let display_path = format_display_path(path, home_dir.as_deref());
                    projects.push(ProjectEntry {
                        name,
                        path: path.to_path_buf(),
                        display_path,
                        is_git_repo,
                    });
                }

                if is_git_repo {
                    it.skip_current_dir();
                }
            }
        }
    }

    projects.sort_by(|a, b| {
        (!a.is_git_repo)
            .cmp(&!b.is_git_repo)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.path.cmp(&b.path))
    });

    projects
}

fn format_display_path(path: &Path, home_dir: Option<&Path>) -> String {
    if let Some(home) = home_dir
        && let Ok(rel) = path.strip_prefix(home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn is_macos_app_installed(app_name: &str) -> bool {
    let trimmed = app_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bundle = if trimmed.ends_with(".app") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.app")
    };

    if Path::new("/Applications").join(&bundle).exists() {
        return true;
    }
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(home)
            .join("Applications")
            .join(&bundle)
            .exists();
    }
    false
}

fn parse_repo_query(query: &str) -> Option<(String, bool)> {
    let trimmed = query.trim();
    let first_end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let prefix = &trimmed[..first_end];
    if !prefix.eq_ignore_ascii_case("repo") && !prefix.eq_ignore_ascii_case("p") {
        return None;
    }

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
    Some((filter_parts.join(" ").to_ascii_lowercase(), force_refresh))
}

#[async_trait]
impl LauncherPlugin for RepoOpenerPlugin {
    fn id(&self) -> &'static str {
        "repo_opener"
    }

    fn display_name(&self) -> &'static str {
        "Repo Opener"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["repo", "p"]
    }

    fn matches(&self, query: &str) -> bool {
        parse_repo_query(query).is_some()
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        vec![
            (
                "repo".to_string(),
                "repo [filter]".to_string(),
                "Discover local Git repositories and project directories".to_string(),
            ),
            (
                "p".to_string(),
                "p [filter]".to_string(),
                "Quick alias to open local projects in an editor or terminal".to_string(),
            ),
        ]
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let Some((filter, force_refresh)) = parse_repo_query(query) else {
            return Ok(Vec::new());
        };

        let projects = self.get_projects(force_refresh).await?;
        let items = projects
            .into_iter()
            .filter(|entry| {
                if filter.is_empty() {
                    return true;
                }
                entry.name.to_ascii_lowercase().contains(&filter)
                    || entry.display_path.to_ascii_lowercase().contains(&filter)
            })
            .enumerate()
            .map(|(idx, entry)| ActionItem {
                id: format!("repo_opener:project:{idx}"),
                plugin_id: self.id(),
                title: entry.name,
                subtitle: format!("{} • Enter or Tab for actions", entry.display_path),
                badge: Some(if entry.is_git_repo { "GIT" } else { "PROJECT" }.to_string()),
                payload: entry.path.to_string_lossy().to_string(),
                score_hint: Some(if entry.is_git_repo { 100 } else { 85 }),
                has_secondary_actions: true,
            })
            .collect();

        Ok(items)
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        if item.id.starts_with("repo_opener:project:") {
            let (title, items) = self.build_project_actions(&item.payload)?;
            return Ok(ExecutionOutcome::ShowActions { title, items });
        }

        if item.id == "repo_opener:action:terminal" {
            let terminal = self.config.with_config(|cfg| cfg.terminal);
            terminal::open_directory(self.runner.as_ref(), terminal, Path::new(&item.payload))
                .await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Opened in {}", terminal.display_name())),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "repo_opener:action:finder" {
            let path = item.payload.trim();
            if path.is_empty() {
                return Err(PluginError::InvalidInput(
                    "Project path cannot be empty".to_string(),
                ));
            }
            self.runner.spawn_detached("open", &[path], None).await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some("Opened in Finder".to_string()),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "repo_opener:action:copy" {
            return Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some("Copied project path".to_string()),
                hide_after: true,
            });
        }

        if let Some(idx_str) = item.id.strip_prefix("repo_opener:action:editor:") {
            let idx = idx_str.parse::<usize>().map_err(|_| {
                PluginError::InvalidInput(format!("Invalid editor id `{}`", item.id))
            })?;
            let editor = self
                .config
                .with_config(|cfg| cfg.editors.get(idx).cloned())
                .ok_or_else(|| {
                    PluginError::InvalidInput(format!("Configured editor #{idx} no longer exists"))
                })?;

            let project_path = item.payload.trim();
            if project_path.is_empty() {
                return Err(PluginError::InvalidInput(
                    "Project path cannot be empty".to_string(),
                ));
            }

            if let Some(app_name) = editor.app.as_deref()
                && (is_macos_app_installed(app_name) || editor.command.trim().is_empty())
            {
                self.runner
                    .spawn_detached("open", &["-a", app_name, project_path], None)
                    .await?;
            } else {
                let cmd = editor.command.trim();
                if cmd.is_empty() {
                    return Err(PluginError::InvalidInput(format!(
                        "Editor `{}` has no command or macOS app configured",
                        editor.name
                    )));
                }
                let mut args: Vec<&str> = editor.args.iter().map(String::as_str).collect();
                args.push(project_path);
                self.runner.spawn_detached(cmd, &args, None).await?;
            }

            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Opened in {}", editor.name)),
                refresh_query: false,
                hide_after: true,
            });
        }

        Err(PluginError::InvalidInput(format!(
            "Unsupported repo_opener action `{}`",
            item.id
        )))
    }

    async fn secondary_actions(
        &self,
        item: &ActionItem,
    ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
        if !item.id.starts_with("repo_opener:project:") {
            return Ok(None);
        }
        let menu = self.build_project_actions(&item.payload)?;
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
        let dir = std::env::temp_dir().join(format!("devspot-repo-{name}-{nanos}-{seq}"));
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
    fn discover_projects_detects_git_and_markers_prunes_heavy_dirs_and_dedups() {
        let root = unique_temp_dir("discover");

        // Git repo with both a nested marker project AND a nested .git submodule
        let git_repo = root.join("alpha-repo");
        std::fs::create_dir_all(git_repo.join(".git")).expect("git dir");
        std::fs::create_dir_all(git_repo.join("nested-pkg")).expect("nested");
        std::fs::write(git_repo.join("nested-pkg").join("Cargo.toml"), "[package]")
            .expect("nested cargo");
        std::fs::create_dir_all(git_repo.join("vendor").join("submod").join(".git"))
            .expect("nested submodule git");

        // Marker-only projects (Cargo.toml, package.json, pyproject.toml, go.mod)
        let marker_py = root.join("beta-py");
        std::fs::create_dir_all(&marker_py).expect("beta-py");
        std::fs::write(marker_py.join("pyproject.toml"), "[project]").expect("pyproject");

        let marker_node = root.join("gamma-web");
        std::fs::create_dir_all(&marker_node).expect("gamma-web");
        std::fs::write(marker_node.join("package.json"), "{}").expect("package.json");

        // Pruned directories must all be skipped
        for pruned_name in ["node_modules", "target", "dist", "build", ".venv"] {
            let pruned = root.join(pruned_name).join(format!("hidden-{pruned_name}"));
            std::fs::create_dir_all(pruned.join(".git")).expect("pruned git");
        }

        let entries = discover_projects(&[root.clone(), root.clone(), root.join("missing")], 4);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "alpha-repo");
        assert!(entries[0].is_git_repo);
        assert_eq!(entries[1].name, "beta-py");
        assert!(!entries[1].is_git_repo);
        assert_eq!(entries[2].name, "gamma-web");
        assert!(!entries[2].is_git_repo);

        // All missing roots return empty gracefully
        let empty = discover_projects(&[root.join("does-not-exist")], 3);
        assert!(empty.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_projects_respects_max_depth() {
        let root = unique_temp_dir("maxdepth");
        // depth 1: root/shallow
        std::fs::create_dir_all(root.join("shallow").join(".git")).expect("depth 1");
        // depth 2: root/group/mid
        std::fs::create_dir_all(root.join("group").join("mid").join(".git")).expect("depth 2");
        // depth 3: root/group/nested/deep
        std::fs::create_dir_all(root.join("group").join("nested").join("deep").join(".git"))
            .expect("depth 3");

        let depth_2 = discover_projects(std::slice::from_ref(&root), 2);
        let names_2: Vec<&str> = depth_2.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names_2, vec!["mid", "shallow"]);

        let depth_3 = discover_projects(std::slice::from_ref(&root), 3);
        let names_3: Vec<&str> = depth_3.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names_3, vec!["deep", "mid", "shallow"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn query_uses_cache_and_refreshes_on_flag_or_config_revision_bump() {
        let root = unique_temp_dir("cache");
        let cfg_path = root.join("config.toml");
        let projects_dir = root.join("projects");
        std::fs::create_dir_all(projects_dir.join("repo-one").join(".git")).expect("repo-one");

        let cfg = DevSpotConfig {
            project_roots: vec![projects_dir.to_string_lossy().to_string()],
            max_scan_depth: 3,
            ..DevSpotConfig::default()
        };
        std::fs::write(
            &cfg_path,
            format!(
                "project_roots = [\"{}\"]\nmax_scan_depth = 3\n",
                projects_dir.to_string_lossy()
            ),
        )
        .expect("write cfg");

        let store = Arc::new(ConfigStore::new(cfg_path, cfg));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = Arc::new(RepoOpenerPlugin::new(Arc::clone(&store), runner));

        assert!(plugin.matches("repo"));
        assert!(plugin.matches("REPO foo"));
        assert!(plugin.matches("p --refresh"));
        assert!(!plugin.matches("repository"));
        assert!(!plugin.matches("port"));
        assert!(!plugin.matches(""));

        let first = plugin.query("repo").await.expect("first query");
        assert_eq!(first.len(), 1);

        // Add second repo while cache is warm
        std::fs::create_dir_all(projects_dir.join("repo-two").join(".git")).expect("repo-two");
        let cached = plugin.query("p").await.expect("cached query");
        assert_eq!(cached.len(), 1);

        // p --refresh bypasses TTL cache
        let refreshed = plugin.query("p --refresh").await.expect("refresh query");
        assert_eq!(refreshed.len(), 2);

        // Add third repo and bump config revision
        std::fs::create_dir_all(projects_dir.join("repo-three").join(".git")).expect("repo-three");
        store.reload().await.expect("reload config");
        let after_reload = plugin.query("repo two").await.expect("filter two");
        assert_eq!(after_reload.len(), 1);
        assert_eq!(after_reload[0].title, "repo-two");

        // Concurrent queries against Arc<RepoOpenerPlugin>
        let mut handles = Vec::new();
        for q in ["repo", "p", "repo three", "p --refresh"] {
            let p = Arc::clone(&plugin);
            let query = q.to_string();
            handles.push(tokio::spawn(async move { p.query(&query).await }));
        }
        for handle in handles {
            let items = handle.await.expect("join").expect("concurrent query");
            assert!(!items.is_empty());
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn execute_and_secondary_actions_show_menu_and_dispatch_actions() {
        let cfg = DevSpotConfig {
            terminal: TerminalApp::ITerm,
            editors: vec![
                EditorConfig {
                    name: "TestEd".to_string(),
                    command: "tested".to_string(),
                    args: vec!["--reuse".to_string()],
                    app: None,
                },
                EditorConfig {
                    name: "AppOnlyEd".to_string(),
                    command: "".to_string(),
                    args: Vec::new(),
                    app: Some("CustomEditorApp".to_string()),
                },
            ],
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::in_memory(cfg));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = RepoOpenerPlugin::new(store, runner.clone());

        let project_item = ActionItem {
            id: "repo_opener:project:0".to_string(),
            plugin_id: "repo_opener",
            title: "demo".to_string(),
            subtitle: "~/Projects/demo".to_string(),
            badge: Some("GIT".to_string()),
            payload: "/tmp/demo".to_string(),
            score_hint: Some(100),
            has_secondary_actions: true,
        };

        let outcome = plugin.execute(&project_item).await.expect("show actions");
        let menu_items = match outcome {
            ExecutionOutcome::ShowActions { title, items } => {
                assert_eq!(title, "Actions for demo");
                items
            }
            other => panic!("expected ShowActions, got {other:?}"),
        };

        let secondary = plugin
            .secondary_actions(&project_item)
            .await
            .expect("secondary")
            .expect("menu");
        assert_eq!(secondary.1, menu_items);
        assert_eq!(menu_items.len(), 5);

        // Non-project item has no secondary actions
        assert!(
            plugin
                .secondary_actions(&menu_items[0])
                .await
                .expect("non-project secondary")
                .is_none()
        );

        let ed_cli_res = plugin
            .execute(&menu_items[0])
            .await
            .expect("run cli editor");
        assert!(matches!(
            ed_cli_res,
            ExecutionOutcome::RunCommand {
                hide_after: true,
                ..
            }
        ));

        let ed_app_res = plugin
            .execute(&menu_items[1])
            .await
            .expect("run open -a editor");
        assert!(matches!(
            ed_app_res,
            ExecutionOutcome::RunCommand {
                hide_after: true,
                ..
            }
        ));

        let term_res = plugin.execute(&menu_items[2]).await.expect("run terminal");
        assert!(matches!(
            term_res,
            ExecutionOutcome::RunCommand {
                hide_after: true,
                ..
            }
        ));

        let finder_res = plugin.execute(&menu_items[3]).await.expect("run finder");
        assert!(matches!(
            finder_res,
            ExecutionOutcome::RunCommand {
                hide_after: true,
                ..
            }
        ));

        let copy_res = plugin.execute(&menu_items[4]).await.expect("copy path");
        assert_eq!(
            copy_res,
            ExecutionOutcome::CopyToClipboard {
                text: "/tmp/demo".to_string(),
                notice: Some("Copied project path".to_string()),
                hide_after: true,
            }
        );

        let calls = runner.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls[0],
            (
                "tested".to_string(),
                vec!["--reuse".to_string(), "/tmp/demo".to_string()]
            )
        );
        assert_eq!(
            calls[1],
            (
                "open".to_string(),
                vec![
                    "-a".to_string(),
                    "CustomEditorApp".to_string(),
                    "/tmp/demo".to_string()
                ]
            )
        );
        assert_eq!(
            calls[2],
            (
                "open".to_string(),
                vec![
                    "-a".to_string(),
                    "iTerm".to_string(),
                    "/tmp/demo".to_string()
                ]
            )
        );
        assert_eq!(
            calls[3],
            ("open".to_string(), vec!["/tmp/demo".to_string()])
        );
    }

    #[tokio::test]
    async fn execute_rejects_empty_paths_invalid_editor_indices_and_unknown_actions() {
        let cfg = DevSpotConfig {
            editors: vec![EditorConfig {
                name: "BrokenEd".to_string(),
                command: "   ".to_string(),
                args: vec![],
                app: None,
            }],
            ..DevSpotConfig::default()
        };
        let plugin = RepoOpenerPlugin::new(
            Arc::new(ConfigStore::in_memory(cfg)),
            Arc::new(RecordingRunner::default()),
        );

        for id in [
            "repo_opener:project:0",
            "repo_opener:action:terminal",
            "repo_opener:action:finder",
            "repo_opener:action:editor:0",
        ] {
            let err = plugin
                .execute(&ActionItem {
                    id: id.to_string(),
                    plugin_id: "repo_opener",
                    title: "bad".to_string(),
                    subtitle: String::new(),
                    badge: None,
                    payload: "   ".to_string(),
                    score_hint: None,
                    has_secondary_actions: false,
                })
                .await
                .expect_err("empty payload must fail");
            assert!(matches!(err, PluginError::InvalidInput(_)), "for {id}");
        }

        // Missing editor index
        let missing_ed = plugin
            .execute(&ActionItem {
                id: "repo_opener:action:editor:99".to_string(),
                plugin_id: "repo_opener",
                title: "missing".to_string(),
                subtitle: String::new(),
                badge: None,
                payload: "/tmp/demo".to_string(),
                score_hint: None,
                has_secondary_actions: false,
            })
            .await
            .expect_err("missing editor index");
        assert!(matches!(missing_ed, PluginError::InvalidInput(_)));

        // Editor with neither app nor command
        let unconfigured_ed = plugin
            .execute(&ActionItem {
                id: "repo_opener:action:editor:0".to_string(),
                plugin_id: "repo_opener",
                title: "broken".to_string(),
                subtitle: String::new(),
                badge: None,
                payload: "/tmp/demo".to_string(),
                score_hint: None,
                has_secondary_actions: false,
            })
            .await
            .expect_err("editor without app or command");
        assert!(matches!(unconfigured_ed, PluginError::InvalidInput(_)));

        // Unsupported action id
        let unsupported = plugin
            .execute(&ActionItem {
                id: "repo_opener:unknown".to_string(),
                plugin_id: "repo_opener",
                title: "unknown".to_string(),
                subtitle: String::new(),
                badge: None,
                payload: "/tmp/demo".to_string(),
                score_hint: None,
                has_secondary_actions: false,
            })
            .await
            .expect_err("unsupported id");
        assert!(matches!(unsupported, PluginError::InvalidInput(_)));
    }
}
