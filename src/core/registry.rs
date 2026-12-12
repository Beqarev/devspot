use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::anyhow;
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};

/// Routes spotlight queries to registered plugins and ranks results via fuzzy matching.
#[derive(Default)]
pub struct PluginRegistry {
    plugins: Vec<Arc<dyn LauncherPlugin>>,
    prefix_map: HashMap<String, usize>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, plugin: Arc<dyn LauncherPlugin>) -> Result<(), PluginError> {
        let plugin_id = plugin.id();
        if self
            .plugins
            .iter()
            .any(|existing| existing.id() == plugin_id)
        {
            return Err(PluginError::Internal(anyhow!(
                "Duplicate plugin id `{plugin_id}`"
            )));
        }

        let mut normalized_prefixes = Vec::with_capacity(plugin.prefixes().len());
        for &prefix in plugin.prefixes() {
            let normalized = prefix.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(PluginError::Internal(anyhow!(
                    "Plugin `{plugin_id}` declared an empty prefix"
                )));
            }
            if self.prefix_map.contains_key(&normalized)
                || normalized_prefixes.iter().any(|p| p == &normalized)
            {
                return Err(PluginError::Internal(anyhow!(
                    "Duplicate prefix `{normalized}` while registering plugin `{plugin_id}`"
                )));
            }
            normalized_prefixes.push(normalized);
        }

        let idx = self.plugins.len();
        self.plugins.push(plugin);
        for prefix in normalized_prefixes {
            self.prefix_map.insert(prefix, idx);
        }

        Ok(())
    }

    pub fn plugins(&self) -> &[Arc<dyn LauncherPlugin>] {
        &self.plugins
    }

    pub fn plugin_by_id(&self, id: &str) -> Option<Arc<dyn LauncherPlugin>> {
        self.plugins
            .iter()
            .find(|plugin| plugin.id() == id)
            .map(Arc::clone)
    }

    pub fn matched_prefix(&self, raw_query: &str) -> Option<String> {
        self.extract_matched_prefix(raw_query.trim())
            .map(|(prefix, _)| prefix)
    }

    pub fn route(&self, raw_query: &str) -> Vec<Arc<dyn LauncherPlugin>> {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            return self.plugins.clone();
        }

        if let Some(first_token) = trimmed.split_whitespace().next() {
            let lower = first_token.to_ascii_lowercase();
            if let Some(&idx) = self.prefix_map.get(&lower)
                && let Some(plugin) = self.plugins.get(idx)
            {
                return vec![Arc::clone(plugin)];
            }
        }

        self.plugins
            .iter()
            .filter(|plugin| plugin.matches(raw_query))
            .map(Arc::clone)
            .collect()
    }

    pub async fn query_and_rank(&self, raw_query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            return Ok(self.overview_items());
        }

        let matched_prefix = self.extract_matched_prefix(trimmed);
        let routed = self.route(raw_query);

        if let Some((_prefix, remainder)) = matched_prefix {
            let mut items = Vec::new();
            for plugin in routed {
                items.extend(plugin.query(raw_query).await?);
            }

            if !remainder.is_empty() && items.len() > 1 {
                rank_items_preserving_all(&mut items, remainder);
            } else {
                sort_by_score_hint(&mut items);
            }
            return Ok(items);
        }

        let mut items = Vec::new();
        let mut concrete_keys: HashSet<(&'static str, String)> = HashSet::new();
        for plugin in routed {
            let plugin_items = plugin.query(raw_query).await?;
            for item in &plugin_items {
                concrete_keys.insert((item.plugin_id, item.payload.clone()));
            }
            items.extend(plugin_items);
        }

        for overview_item in self.overview_items() {
            if !concrete_keys.contains(&(overview_item.plugin_id, overview_item.payload.clone())) {
                items.push(overview_item);
            }
        }

        Ok(filter_and_rank_items(items, trimmed))
    }

    pub async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        let plugin = self.plugin_by_id(item.plugin_id).ok_or_else(|| {
            PluginError::InvalidInput(format!("Unknown plugin id `{}`", item.plugin_id))
        })?;
        plugin.execute(item).await
    }

    pub async fn secondary_actions(
        &self,
        item: &ActionItem,
    ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
        if !item.has_secondary_actions || item.id.starts_with("overview:") {
            return Ok(None);
        }
        let plugin = self.plugin_by_id(item.plugin_id).ok_or_else(|| {
            PluginError::InvalidInput(format!("Unknown plugin id `{}`", item.plugin_id))
        })?;
        plugin.secondary_actions(item).await
    }

    fn extract_matched_prefix<'a>(&self, trimmed_query: &'a str) -> Option<(String, &'a str)> {
        let first_end = trimmed_query
            .find(char::is_whitespace)
            .unwrap_or(trimmed_query.len());
        let first_token = trimmed_query[..first_end].to_ascii_lowercase();
        if self.prefix_map.contains_key(&first_token) {
            let remainder = trimmed_query[first_end..].trim();
            Some((first_token, remainder))
        } else {
            None
        }
    }

    fn overview_items(&self) -> Vec<ActionItem> {
        let mut items = Vec::new();
        for plugin in &self.plugins {
            let plugin_id = plugin.id();
            let badge = Some(plugin.display_name().to_string());
            let hints = plugin.overview_hints();
            if !hints.is_empty() {
                for (payload, title, subtitle) in hints {
                    let id = if payload.is_empty() {
                        format!("overview:{plugin_id}")
                    } else {
                        format!("overview:{plugin_id}:{payload}")
                    };
                    items.push(ActionItem {
                        id,
                        plugin_id,
                        title,
                        subtitle,
                        badge: badge.clone(),
                        payload,
                        score_hint: None,
                        has_secondary_actions: false,
                    });
                }
                continue;
            }

            let prefixes = plugin.prefixes();
            if prefixes.is_empty() {
                items.push(ActionItem {
                    id: format!("overview:{plugin_id}"),
                    plugin_id,
                    title: plugin.display_name().to_string(),
                    subtitle: format!("Plugin `{plugin_id}`"),
                    badge,
                    payload: String::new(),
                    score_hint: None,
                    has_secondary_actions: false,
                });
                continue;
            }

            for &prefix in prefixes {
                items.push(ActionItem {
                    id: format!("overview:{plugin_id}:{prefix}"),
                    plugin_id,
                    title: prefix.to_string(),
                    subtitle: format!("{} ({prefix})", plugin.display_name()),
                    badge: badge.clone(),
                    payload: prefix.to_string(),
                    score_hint: None,
                    has_secondary_actions: false,
                });
            }
        }
        items
    }
}

fn score_action_item(
    item: &ActionItem,
    pattern: &Pattern,
    matcher: &mut Matcher,
    buf: &mut Vec<char>,
) -> Option<u32> {
    let title_score = pattern.score(Utf32Str::new(&item.title, buf), matcher);
    let subtitle_score = pattern.score(Utf32Str::new(&item.subtitle, buf), matcher);
    let badge_score = item
        .badge
        .as_deref()
        .and_then(|badge| pattern.score(Utf32Str::new(badge, buf), matcher));

    [title_score, subtitle_score, badge_score]
        .into_iter()
        .flatten()
        .max()
        .or_else(|| {
            let combined = format!("{} {}", item.subtitle, item.title);
            pattern.score(Utf32Str::new(&combined, buf), matcher)
        })
}

fn filter_and_rank_items(items: Vec<ActionItem>, needle: &str) -> Vec<ActionItem> {
    let pattern = Pattern::new(
        needle,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();

    let mut scored: Vec<(u32, u32, usize, ActionItem)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let fuzzy_score = score_action_item(&item, &pattern, &mut matcher, &mut buf)?;
            let hint = item.score_hint.unwrap_or(0);
            Some((fuzzy_score, hint, idx, item))
        })
        .collect();

    scored.sort_by_key(|(fuzzy_score, hint, idx, _)| (Reverse(*fuzzy_score), Reverse(*hint), *idx));
    scored.into_iter().map(|(_, _, _, item)| item).collect()
}

fn rank_items_preserving_all(items: &mut Vec<ActionItem>, needle: &str) {
    let pattern = Pattern::new(
        needle,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();

    let owned = std::mem::take(items);
    let mut scored: Vec<(u32, u32, usize, ActionItem)> = owned
        .into_iter()
        .enumerate()
        .map(|(idx, item)| {
            let fuzzy_score =
                score_action_item(&item, &pattern, &mut matcher, &mut buf).unwrap_or(0);
            let hint = item.score_hint.unwrap_or(0);
            (fuzzy_score, hint, idx, item)
        })
        .collect();

    scored.sort_by_key(|(fuzzy_score, hint, idx, _)| (Reverse(*fuzzy_score), Reverse(*hint), *idx));
    *items = scored.into_iter().map(|(_, _, _, item)| item).collect();
}

fn sort_by_score_hint(items: &mut Vec<ActionItem>) {
    let owned = std::mem::take(items);
    let mut indexed: Vec<(u32, usize, ActionItem)> = owned
        .into_iter()
        .enumerate()
        .map(|(idx, item)| (item.score_hint.unwrap_or(0), idx, item))
        .collect();
    indexed.sort_by_key(|(hint, idx, _)| (Reverse(*hint), *idx));
    *items = indexed.into_iter().map(|(_, _, item)| item).collect();
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct MockPlugin {
        id: &'static str,
        name: &'static str,
        prefixes: &'static [&'static str],
        items: Vec<ActionItem>,
    }

    #[async_trait]
    impl LauncherPlugin for MockPlugin {
        fn id(&self) -> &'static str {
            self.id
        }

        fn display_name(&self) -> &'static str {
            self.name
        }

        fn prefixes(&self) -> &'static [&'static str] {
            self.prefixes
        }

        fn matches(&self, query: &str) -> bool {
            let lower = query.trim().to_ascii_lowercase();
            self.prefixes.iter().any(|p| lower.starts_with(p))
        }

        async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
            Ok(self.items.clone())
        }

        async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
            Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some(format!("Executed {}", self.id)),
                hide_after: true,
            })
        }
    }

    #[test]
    fn rejects_duplicate_prefixes_case_insensitively() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "one",
            name: "One",
            prefixes: &["UUID", "epoch"],
            items: vec![],
        });
        let p2 = Arc::new(MockPlugin {
            id: "two",
            name: "Two",
            prefixes: &["uuid"],
            items: vec![],
        });

        assert!(registry.register(p1).is_ok());
        let err = registry
            .register(p2)
            .expect_err("duplicate prefix should fail");
        assert!(matches!(err, PluginError::Internal(_)));
        assert_eq!(registry.plugins().len(), 1);
    }

    #[test]
    fn routes_by_lowercased_prefix_or_empty() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "dev",
            name: "Dev",
            prefixes: &["uuid"],
            items: vec![],
        });
        let p2 = Arc::new(MockPlugin {
            id: "ports",
            name: "Ports",
            prefixes: &["port"],
            items: vec![],
        });
        registry.register(p1).expect("register p1");
        registry.register(p2).expect("register p2");

        let routed = registry.route("  UUID  ");
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].id(), "dev");

        let all = registry.route("   ");
        assert_eq!(all.len(), 2);

        let none = registry.route("unknown");
        assert!(none.is_empty());
    }

    #[tokio::test]
    async fn query_and_rank_returns_overview_when_empty_and_fuzzy_matches_unprefixed() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "dev_utils",
            name: "Dev Utilities",
            prefixes: &["uuid", "epoch", "b64", "b64d"],
            items: vec![],
        });
        let p2 = Arc::new(MockPlugin {
            id: "port_killer",
            name: "TCP Port Killer",
            prefixes: &["port"],
            items: vec![],
        });
        registry.register(p1).expect("register p1");
        registry.register(p2).expect("register p2");

        let overview = registry.query_and_rank("   ").await.expect("overview");
        assert_eq!(overview.len(), 5);

        let fuzzy = registry.query_and_rank("epc").await.expect("fuzzy query");
        assert!(!fuzzy.is_empty());
        assert!(fuzzy[0].title.starts_with("epoch"));
    }

    #[tokio::test]
    async fn query_and_rank_ranks_prefixed_items_with_remainder() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "sample",
            name: "Sample",
            prefixes: &["sam"],
            items: vec![
                ActionItem {
                    id: "1".to_string(),
                    plugin_id: "sample",
                    title: "banana".to_string(),
                    subtitle: "yellow fruit".to_string(),
                    badge: None,
                    payload: "b".to_string(),
                    score_hint: None,
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "2".to_string(),
                    plugin_id: "sample",
                    title: "apple".to_string(),
                    subtitle: "red fruit".to_string(),
                    badge: None,
                    payload: "a".to_string(),
                    score_hint: None,
                    has_secondary_actions: false,
                },
            ],
        });
        registry.register(p1).expect("register");

        let ranked = registry.query_and_rank("sam app").await.expect("ranked");
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].title, "apple");
    }

    #[tokio::test]
    async fn execute_delegates_or_returns_invalid_input_for_unknown_plugin() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "known",
            name: "Known",
            prefixes: &["k"],
            items: vec![],
        });
        registry.register(p1).expect("register");

        let valid_item = ActionItem {
            id: "1".to_string(),
            plugin_id: "known",
            title: "t".to_string(),
            subtitle: "s".to_string(),
            badge: None,
            payload: "hello".to_string(),
            score_hint: None,
            has_secondary_actions: false,
        };
        let outcome = registry.execute(&valid_item).await.expect("execute");
        assert_eq!(
            outcome,
            ExecutionOutcome::CopyToClipboard {
                text: "hello".to_string(),
                notice: Some("Executed known".to_string()),
                hide_after: true,
            }
        );

        let unknown_item = ActionItem {
            plugin_id: "missing",
            ..valid_item
        };
        let err = registry
            .execute(&unknown_item)
            .await
            .expect_err("unknown plugin should error");
        assert!(matches!(err, PluginError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn query_and_rank_handles_empty_and_whitespace_only_queries() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "dev_utils",
            name: "Dev Utilities",
            prefixes: &["uuid", "epoch"],
            items: vec![],
        });
        let p_no_prefix = Arc::new(MockPlugin {
            id: "helper",
            name: "Helper",
            prefixes: &[],
            items: vec![],
        });
        registry.register(p1).expect("register p1");
        registry
            .register(p_no_prefix)
            .expect("register prefixless plugin");

        for q in ["", "   ", "\t\n"] {
            let routed = registry.route(q);
            assert_eq!(routed.len(), 2, "route({q:?}) should include all plugins");

            let items = registry.query_and_rank(q).await.expect("overview items");
            assert_eq!(items.len(), 3, "overview for {q:?}");
            assert!(items.iter().any(|i| i.id == "overview:dev_utils:uuid"));
            assert!(items.iter().any(|i| i.id == "overview:dev_utils:epoch"));
            assert!(items.iter().any(|i| i.id == "overview:helper"));
        }
    }

    #[test]
    fn rejects_duplicate_plugin_id_and_empty_or_self_duplicate_prefixes() {
        let mut registry = PluginRegistry::new();
        let p1 = Arc::new(MockPlugin {
            id: "dup_id",
            name: "First",
            prefixes: &["one"],
            items: vec![],
        });
        registry.register(p1).expect("register first");

        let same_id = Arc::new(MockPlugin {
            id: "dup_id",
            name: "Second",
            prefixes: &["two"],
            items: vec![],
        });
        let err = registry
            .register(same_id)
            .expect_err("duplicate id must fail");
        assert!(matches!(err, PluginError::Internal(_)));
        assert_eq!(registry.plugins().len(), 1);

        let empty_prefix = Arc::new(MockPlugin {
            id: "empty_pref",
            name: "Empty",
            prefixes: &["   "],
            items: vec![],
        });
        let err = registry
            .register(empty_prefix)
            .expect_err("empty prefix must fail");
        assert!(matches!(err, PluginError::Internal(_)));

        let self_dup = Arc::new(MockPlugin {
            id: "self_dup",
            name: "SelfDup",
            prefixes: &["alpha", "ALPHA"],
            items: vec![],
        });
        let err = registry
            .register(self_dup)
            .expect_err("self-duplicate prefix must fail");
        assert!(matches!(err, PluginError::Internal(_)));
        assert_eq!(registry.plugins().len(), 1);
    }

    #[tokio::test]
    async fn dispatches_real_plugins_case_insensitively_and_supports_spotlight_search() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        use crate::core::command::{CommandOutput, CommandRunner};
        use crate::core::config::{ConfigStore, DevSpotConfig};
        use crate::plugins::app_launcher::AppLauncherPlugin;
        use crate::plugins::config_cmd::ConfigPlugin;
        use crate::plugins::docker::DockerPlugin;
        use crate::plugins::file_search::FileSearchPlugin;

        static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

        struct FixedDockerRunner;

        #[async_trait]
        impl CommandRunner for FixedDockerRunner {
            async fn run(
                &self,
                _program: &str,
                _args: &[&str],
            ) -> Result<CommandOutput, PluginError> {
                Ok(CommandOutput {
                    status_success: true,
                    stdout: b"aaaaaaaaaaaa\tpg-local\tpostgres:16\trunning\tUp 10m\t5432/tcp\n"
                        .to_vec(),
                    stderr: vec![],
                })
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-reg-real-{nanos}-{seq}"));
        let apps_dir = dir.join("Applications");
        let downloads_dir = dir.join("Downloads");
        std::fs::create_dir_all(apps_dir.join("Cursor.app").join("Contents")).expect("cursor app");
        std::fs::create_dir_all(&downloads_dir).expect("downloads");
        std::fs::write(downloads_dir.join("BEQA_CV.pdf"), "cv").expect("cv");

        let cfg = DevSpotConfig {
            app_roots: vec![apps_dir.to_string_lossy().to_string()],
            file_roots: vec![downloads_dir.to_string_lossy().to_string()],
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::new(dir.join("config.toml"), cfg));
        let runner: Arc<dyn CommandRunner> = Arc::new(FixedDockerRunner);

        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(AppLauncherPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register app_launcher");
        registry
            .register(Arc::new(FileSearchPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register file_search");
        registry
            .register(Arc::new(DockerPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register docker");
        registry
            .register(Arc::new(ConfigPlugin::new(store, runner)))
            .expect("register config");

        let app_res = registry.query_and_rank("APP cur").await.expect("APP cur");
        assert_eq!(app_res.len(), 1);
        assert_eq!(app_res[0].plugin_id, "app_launcher");
        assert_eq!(app_res[0].title, "Cursor");

        let file_res = registry.query_and_rank("F cv").await.expect("F cv");
        assert_eq!(file_res.len(), 1);
        assert_eq!(file_res[0].plugin_id, "file_search");
        assert_eq!(file_res[0].title, "BEQA_CV.pdf");

        let file_prefix_res = registry.query_and_rank("FILE cv").await.expect("FILE cv");
        assert_eq!(file_prefix_res.len(), 1);
        assert_eq!(file_prefix_res[0].plugin_id, "file_search");

        let cfg_res = registry.query_and_rank("CONFIG").await.expect("CONFIG");
        assert_eq!(cfg_res.len(), 3);
        assert_eq!(cfg_res[0].plugin_id, "config");

        let dk_res = registry.query_and_rank("DK").await.expect("DK");
        assert_eq!(dk_res.len(), 1);
        assert_eq!(dk_res[0].plugin_id, "docker");

        // Unprefixed Spotlight search across apps & files
        let unprefixed_app = registry
            .query_and_rank("cursor")
            .await
            .expect("unprefixed cursor");
        assert!(
            unprefixed_app
                .iter()
                .any(|i| i.plugin_id == "app_launcher" && i.title == "Cursor")
        );

        let combined_file = registry
            .query_and_rank("downloads cv")
            .await
            .expect("combined folder + filename");
        assert!(
            combined_file
                .iter()
                .any(|i| i.plugin_id == "file_search" && i.title == "BEQA_CV.pdf")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unprefixed_queries_route_matching_plugins_and_rank_via_nucleo() {
        struct UnprefixedPlugin;

        #[async_trait]
        impl LauncherPlugin for UnprefixedPlugin {
            fn id(&self) -> &'static str {
                "unprefixed"
            }

            fn display_name(&self) -> &'static str {
                "Unprefixed"
            }

            fn prefixes(&self) -> &'static [&'static str] {
                &["up"]
            }

            fn matches(&self, query: &str) -> bool {
                query.trim().eq_ignore_ascii_case("alpha")
            }

            async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
                Ok(vec![
                    ActionItem {
                        id: "1".to_string(),
                        plugin_id: "unprefixed",
                        title: "beta item".to_string(),
                        subtitle: "a_l_p_h_a scattered".to_string(),
                        badge: None,
                        payload: "1".to_string(),
                        score_hint: Some(10),
                        has_secondary_actions: false,
                    },
                    ActionItem {
                        id: "2".to_string(),
                        plugin_id: "unprefixed",
                        title: "alpha".to_string(),
                        subtitle: "exact match".to_string(),
                        badge: None,
                        payload: "2".to_string(),
                        score_hint: Some(10),
                        has_secondary_actions: false,
                    },
                    ActionItem {
                        id: "3".to_string(),
                        plugin_id: "unprefixed",
                        title: "gamma".to_string(),
                        subtitle: "unrelated".to_string(),
                        badge: None,
                        payload: "3".to_string(),
                        score_hint: Some(99),
                        has_secondary_actions: false,
                    },
                ])
            }

            async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
                Ok(ExecutionOutcome::HideWindow)
            }
        }

        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(UnprefixedPlugin))
            .expect("register unprefixed");
        registry
            .register(Arc::new(MockPlugin {
                id: "other",
                name: "Other",
                prefixes: &["oth"],
                items: vec![],
            }))
            .expect("register other");

        let ranked = registry.query_and_rank("alpha").await.expect("alpha");
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].title, "alpha");

        let no_match = registry
            .query_and_rank("zzzz_nonexistent_999")
            .await
            .expect("no match");
        assert!(no_match.is_empty());
    }

    #[tokio::test]
    async fn concurrent_query_and_rank_calls_over_arc_registry_succeed() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        use crate::core::command::{CommandOutput, CommandRunner};
        use crate::core::config::{ConfigStore, DevSpotConfig};
        use crate::plugins::app_launcher::AppLauncherPlugin;
        use crate::plugins::config_cmd::ConfigPlugin;
        use crate::plugins::file_search::FileSearchPlugin;

        static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

        struct NoopRunner;

        #[async_trait]
        impl CommandRunner for NoopRunner {
            async fn run(
                &self,
                _program: &str,
                _args: &[&str],
            ) -> Result<CommandOutput, PluginError> {
                Ok(CommandOutput {
                    status_success: true,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-reg-conc-{nanos}-{seq}"));
        let apps_dir = dir.join("Applications");
        let docs_dir = dir.join("Documents");
        std::fs::create_dir_all(apps_dir.join("Cursor.app").join("Contents")).expect("cursor");
        std::fs::create_dir_all(&docs_dir).expect("docs");
        std::fs::write(docs_dir.join("Notes.md"), "notes").expect("notes");

        let cfg = DevSpotConfig {
            app_roots: vec![apps_dir.to_string_lossy().to_string()],
            file_roots: vec![docs_dir.to_string_lossy().to_string()],
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::new(dir.join("config.toml"), cfg));
        let runner: Arc<dyn CommandRunner> = Arc::new(NoopRunner);

        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(AppLauncherPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register app_launcher");
        registry
            .register(Arc::new(FileSearchPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register file_search");
        registry
            .register(Arc::new(ConfigPlugin::new(store, runner)))
            .expect("register config");
        let registry = Arc::new(registry);

        let queries = [
            "",
            "app",
            "app cursor",
            "file",
            "f notes",
            "config",
            "cursor",
            "   ",
        ];

        let mut handles = Vec::with_capacity(queries.len());
        for q in queries {
            let reg = Arc::clone(&registry);
            let query = q.to_string();
            handles.push(tokio::spawn(async move {
                let res = reg.query_and_rank(&query).await;
                (query, res)
            }));
        }

        for handle in handles {
            let (query, res) = handle.await.expect("task should not panic");
            let items = res.unwrap_or_else(|e| panic!("query `{query}` failed: {e}"));
            assert!(!items.is_empty(), "expected results for `{query}`");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unprefixed_query_suppresses_matching_overview_and_delegates_secondary_actions() {
        struct HintPlugin;

        #[async_trait]
        impl LauncherPlugin for HintPlugin {
            fn id(&self) -> &'static str {
                "hinted"
            }

            fn display_name(&self) -> &'static str {
                "Hinted"
            }

            fn prefixes(&self) -> &'static [&'static str] {
                &["cmd"]
            }

            fn matches(&self, query: &str) -> bool {
                query.trim().eq_ignore_ascii_case("gh")
            }

            fn overview_hints(&self) -> Vec<(String, String, String)> {
                vec![
                    (
                        "cmd".to_string(),
                        "cmd [filter]".to_string(),
                        "List commands".to_string(),
                    ),
                    (
                        "gh".to_string(),
                        "gh — Open GitHub".to_string(),
                        "https://github.com".to_string(),
                    ),
                ]
            }

            async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
                Ok(vec![ActionItem {
                    id: "hinted:gh".to_string(),
                    plugin_id: "hinted",
                    title: "gh — Open GitHub".to_string(),
                    subtitle: "https://github.com".to_string(),
                    badge: Some("URL".to_string()),
                    payload: "gh".to_string(),
                    score_hint: Some(100),
                    has_secondary_actions: true,
                }])
            }

            async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
                Ok(ExecutionOutcome::HideWindow)
            }

            async fn secondary_actions(
                &self,
                item: &ActionItem,
            ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
                Ok(Some((
                    format!("Actions for {}", item.title),
                    vec![ActionItem {
                        id: "hinted:sub".to_string(),
                        plugin_id: "hinted",
                        title: "Copy URL".to_string(),
                        subtitle: item.subtitle.clone(),
                        badge: None,
                        payload: item.subtitle.clone(),
                        score_hint: None,
                        has_secondary_actions: false,
                    }],
                )))
            }
        }

        let mut registry = PluginRegistry::new();
        registry.register(Arc::new(HintPlugin)).expect("register");

        let results = registry.query_and_rank("gh").await.expect("query gh");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "hinted:gh");

        let sub = registry
            .secondary_actions(&results[0])
            .await
            .expect("secondary actions")
            .expect("some menu");
        assert_eq!(sub.1.len(), 1);
        assert_eq!(sub.1[0].id, "hinted:sub");

        let overview_gh = ActionItem {
            id: "overview:hinted:gh".to_string(),
            has_secondary_actions: true,
            ..results[0].clone()
        };
        assert!(
            registry
                .secondary_actions(&overview_gh)
                .await
                .expect("overview secondary")
                .is_none()
        );
    }

    #[tokio::test]
    async fn secondary_actions_short_circuits_when_disabled_or_overview_and_errors_on_unknown_plugin()
     {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingPlugin {
            calls: AtomicUsize,
        }

        #[async_trait]
        impl LauncherPlugin for CountingPlugin {
            fn id(&self) -> &'static str {
                "counting"
            }

            fn display_name(&self) -> &'static str {
                "Counting"
            }

            fn prefixes(&self) -> &'static [&'static str] {
                &["cnt"]
            }

            fn matches(&self, _query: &str) -> bool {
                false
            }

            async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
                Ok(Vec::new())
            }

            async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
                Ok(ExecutionOutcome::HideWindow)
            }

            async fn secondary_actions(
                &self,
                _item: &ActionItem,
            ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(Some(("Menu".to_string(), Vec::new())))
            }
        }

        let plugin = Arc::new(CountingPlugin {
            calls: AtomicUsize::new(0),
        });
        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::clone(&plugin) as Arc<dyn LauncherPlugin>)
            .expect("register");

        let no_secondary = ActionItem {
            id: "counting:item:1".to_string(),
            plugin_id: "counting",
            title: "Item".to_string(),
            subtitle: "Sub".to_string(),
            badge: None,
            payload: "1".to_string(),
            score_hint: None,
            has_secondary_actions: false,
        };
        assert!(
            registry
                .secondary_actions(&no_secondary)
                .await
                .expect("disabled secondary")
                .is_none()
        );
        assert_eq!(plugin.calls.load(Ordering::SeqCst), 0);

        let overview_item = ActionItem {
            id: "overview:counting:cnt".to_string(),
            has_secondary_actions: true,
            ..no_secondary.clone()
        };
        assert!(
            registry
                .secondary_actions(&overview_item)
                .await
                .expect("overview secondary")
                .is_none()
        );
        assert_eq!(plugin.calls.load(Ordering::SeqCst), 0);

        let enabled = ActionItem {
            has_secondary_actions: true,
            ..no_secondary.clone()
        };
        let menu = registry
            .secondary_actions(&enabled)
            .await
            .expect("enabled secondary")
            .expect("some menu");
        assert_eq!(menu.0, "Menu");
        assert_eq!(plugin.calls.load(Ordering::SeqCst), 1);

        let unknown_plugin = ActionItem {
            plugin_id: "missing_plugin",
            has_secondary_actions: true,
            ..no_secondary
        };
        let err = registry
            .secondary_actions(&unknown_plugin)
            .await
            .expect_err("unknown plugin errors");
        assert!(matches!(err, PluginError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn all_five_plugins_register_search_spotlight_and_invalidate_on_config_reload() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        use crate::core::command::{CommandOutput, CommandRunner};
        use crate::core::config::{ConfigStore, DevSpotConfig};
        use crate::plugins::app_launcher::AppLauncherPlugin;
        use crate::plugins::config_cmd::ConfigPlugin;
        use crate::plugins::docker::DockerPlugin;
        use crate::plugins::file_search::FileSearchPlugin;
        use crate::plugins::repo_opener::RepoOpenerPlugin;

        static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

        struct NoopRunner;

        #[async_trait]
        impl CommandRunner for NoopRunner {
            async fn run(
                &self,
                _program: &str,
                _args: &[&str],
            ) -> Result<CommandOutput, PluginError> {
                Ok(CommandOutput {
                    status_success: true,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-reg-{nanos}-{seq}"));
        let apps_dir = dir.join("Applications");
        let files_dir = dir.join("Documents");
        let repos_dir = dir.join("Projects");
        std::fs::create_dir_all(apps_dir.join("Cursor.app").join("Contents")).expect("cursor");
        std::fs::create_dir_all(&files_dir).expect("files dir");
        std::fs::write(files_dir.join("DesignSpec.pdf"), "pdf").expect("spec");
        std::fs::create_dir_all(repos_dir.join("devspot").join(".git")).expect("repo");

        let cfg_path = dir.join("config.toml");
        let cfg = DevSpotConfig {
            project_roots: vec![repos_dir.to_string_lossy().to_string()],
            app_roots: vec![apps_dir.to_string_lossy().to_string()],
            file_roots: vec![files_dir.to_string_lossy().to_string()],
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::new(cfg_path.clone(), cfg));
        let runner: Arc<dyn CommandRunner> = Arc::new(NoopRunner);

        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(AppLauncherPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("app_launcher");
        registry
            .register(Arc::new(FileSearchPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("file_search");
        registry
            .register(Arc::new(RepoOpenerPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("repo_opener");
        registry
            .register(Arc::new(DockerPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("docker");
        registry
            .register(Arc::new(ConfigPlugin::new(Arc::clone(&store), runner)))
            .expect("config");

        assert_eq!(registry.plugins().len(), 5);

        // Empty query dynamically includes all plugin overview hints
        let overview = registry.query_and_rank("").await.expect("overview");
        assert_eq!(overview.len(), 5);
        for expected_id in [
            "overview:app_launcher:app",
            "overview:file_search:file",
            "overview:repo_opener:repo",
            "overview:docker:docker",
            "overview:config:config",
        ] {
            assert!(
                overview.iter().any(|item| item.id == expected_id),
                "missing overview item `{expected_id}`"
            );
        }

        // Unprefixed Spotlight queries surface apps and files
        let app_results = registry.query_and_rank("cursor").await.expect("cursor");
        assert!(!app_results.is_empty());
        assert_eq!(app_results[0].plugin_id, "app_launcher");

        let file_results = registry
            .query_and_rank("designspec")
            .await
            .expect("designspec");
        assert!(!file_results.is_empty());
        assert_eq!(file_results[0].plugin_id, "file_search");

        // Add new app and file, then reload config to invalidate plugin caches
        std::fs::create_dir_all(apps_dir.join("Ghostty.app").join("Contents")).expect("ghostty");
        std::fs::write(files_dir.join("Syllabus.md"), "# syllabus").expect("syllabus");
        std::fs::write(
            &cfg_path,
            format!(
                "project_roots = [\"{}\"]\napp_roots = [\"{}\"]\nfile_roots = [\"{}\"]\n",
                repos_dir.to_string_lossy(),
                apps_dir.to_string_lossy(),
                files_dir.to_string_lossy(),
            ),
        )
        .expect("write updated config");
        store.reload().await.expect("reload config");

        let new_app = registry.query_and_rank("ghostty").await.expect("ghostty");
        assert!(
            new_app
                .iter()
                .any(|item| item.plugin_id == "app_launcher" && item.title == "Ghostty")
        );

        let new_file = registry.query_and_rank("syllabus").await.expect("syllabus");
        assert!(
            new_file
                .iter()
                .any(|item| item.plugin_id == "file_search" && item.title == "Syllabus.md")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matched_prefix_returns_lowercased_prefix_when_present() {
        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(MockPlugin {
                id: "docker",
                name: "Docker",
                prefixes: &["docker", "dk"],
                items: vec![],
            }))
            .expect("register docker");

        assert_eq!(registry.matched_prefix(""), None);
        assert_eq!(registry.matched_prefix("   "), None);
        assert_eq!(registry.matched_prefix("postgres"), None);
        assert_eq!(
            registry.matched_prefix("docker"),
            Some("docker".to_string())
        );
        assert_eq!(
            registry.matched_prefix("  DOCKER pg "),
            Some("docker".to_string())
        );
        assert_eq!(registry.matched_prefix("DK ps"), Some("dk".to_string()));
    }
}
