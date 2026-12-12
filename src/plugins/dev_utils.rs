use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Local, SecondsFormat, TimeDelta, TimeZone, Utc};
use uuid::Uuid;

use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};

const MILLIS_THRESHOLD: u64 = 1_000_000_000_000;

/// Parsed command variant for the Dev Utilities plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevUtilsCommand {
    Uuid,
    Epoch(String),
    Base64Encode(String),
    Base64Decode(String),
}

/// Plugin providing `uuid`, `epoch`, `b64`, and `b64d` developer utilities.
#[derive(Debug, Default)]
pub struct DevUtilsPlugin;

impl DevUtilsPlugin {
    pub fn new() -> Self {
        Self
    }

    pub fn parse_command(query: &str) -> Option<DevUtilsCommand> {
        let trimmed_start = query.trim_start();
        if trimmed_start.is_empty() {
            return None;
        }

        let split_idx = trimmed_start
            .find(char::is_whitespace)
            .unwrap_or(trimmed_start.len());
        let cmd = trimmed_start[..split_idx].to_ascii_lowercase();
        let after_cmd = &trimmed_start[split_idx..];

        match cmd.as_str() {
            "uuid" => Some(DevUtilsCommand::Uuid),
            "epoch" => Some(DevUtilsCommand::Epoch(after_cmd.trim().to_string())),
            "b64" => {
                let payload = strip_single_separator(after_cmd);
                Some(DevUtilsCommand::Base64Encode(payload.to_string()))
            }
            "b64d" => Some(DevUtilsCommand::Base64Decode(after_cmd.trim().to_string())),
            _ => None,
        }
    }
}

fn strip_single_separator(s: &str) -> &str {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_whitespace() => chars.as_str(),
        _ => s,
    }
}

#[async_trait]
impl LauncherPlugin for DevUtilsPlugin {
    fn id(&self) -> &'static str {
        "dev_utils"
    }

    fn display_name(&self) -> &'static str {
        "Dev Utilities"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["uuid", "epoch", "b64", "b64d"]
    }

    fn matches(&self, query: &str) -> bool {
        Self::parse_command(query).is_some()
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        vec![
            (
                "uuid".to_string(),
                "uuid".to_string(),
                "Generate a fresh UUIDv4 and copy to clipboard".to_string(),
            ),
            (
                "epoch".to_string(),
                "epoch [now | <timestamp>]".to_string(),
                "Show current Unix epoch or convert s/ms to UTC & Local ISO-8601".to_string(),
            ),
            (
                "b64".to_string(),
                "b64 <text>".to_string(),
                "Encode UTF-8 text into standard Base64".to_string(),
            ),
            (
                "b64d".to_string(),
                "b64d <base64>".to_string(),
                "Decode standard Base64 back to UTF-8 text".to_string(),
            ),
        ]
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let Some(command) = Self::parse_command(query) else {
            return Ok(Vec::new());
        };

        match command {
            DevUtilsCommand::Uuid => {
                let value = Uuid::new_v4().to_string();
                Ok(vec![ActionItem {
                    id: format!("dev_utils:uuid:{value}"),
                    plugin_id: self.id(),
                    title: value.clone(),
                    subtitle: "UUIDv4 • Press Enter to copy to clipboard".to_string(),
                    badge: Some("UUID".to_string()),
                    payload: value,
                    score_hint: Some(100),
                    has_secondary_actions: false,
                }])
            }
            DevUtilsCommand::Epoch(arg) => build_epoch_items(self.id(), &arg),
            DevUtilsCommand::Base64Encode(payload) => {
                if payload.is_empty() {
                    return Ok(vec![ActionItem {
                        id: "dev_utils:hint:b64".to_string(),
                        plugin_id: self.id(),
                        title: "b64 <text>".to_string(),
                        subtitle: "Type text after `b64 ` to encode as Base64".to_string(),
                        badge: Some("B64".to_string()),
                        payload: String::new(),
                        score_hint: Some(50),
                        has_secondary_actions: false,
                    }]);
                }

                let encoded = STANDARD.encode(payload.as_bytes());
                Ok(vec![ActionItem {
                    id: "dev_utils:b64".to_string(),
                    plugin_id: self.id(),
                    title: encoded.clone(),
                    subtitle: "Base64 encoded • Press Enter to copy to clipboard".to_string(),
                    badge: Some("B64".to_string()),
                    payload: encoded,
                    score_hint: Some(100),
                    has_secondary_actions: false,
                }])
            }
            DevUtilsCommand::Base64Decode(payload) => {
                if payload.is_empty() {
                    return Ok(vec![ActionItem {
                        id: "dev_utils:hint:b64d".to_string(),
                        plugin_id: self.id(),
                        title: "b64d <base64>".to_string(),
                        subtitle: "Type Base64 after `b64d ` to decode to UTF-8".to_string(),
                        badge: Some("UTF-8".to_string()),
                        payload: String::new(),
                        score_hint: Some(50),
                        has_secondary_actions: false,
                    }]);
                }

                let bytes = STANDARD.decode(payload.as_bytes()).map_err(|err| {
                    PluginError::InvalidInput(format!("Invalid Base64 input: {err}"))
                })?;
                let decoded = String::from_utf8(bytes).map_err(|_| {
                    PluginError::InvalidInput(
                        "Decoded Base64 bytes are not valid UTF-8".to_string(),
                    )
                })?;

                Ok(vec![ActionItem {
                    id: "dev_utils:b64d".to_string(),
                    plugin_id: self.id(),
                    title: decoded.clone(),
                    subtitle: "Decoded UTF-8 • Press Enter to copy to clipboard".to_string(),
                    badge: Some("UTF-8".to_string()),
                    payload: decoded,
                    score_hint: Some(100),
                    has_secondary_actions: false,
                }])
            }
        }
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        if item.id.starts_with("dev_utils:hint:") {
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(item.subtitle.clone()),
                refresh_query: false,
                hide_after: false,
            });
        }

        if item.id.starts_with("dev_utils:uuid:") {
            return Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some("Copied UUID to clipboard".to_string()),
                hide_after: true,
            });
        }

        let label = item.badge.as_deref().unwrap_or("value");
        Ok(ExecutionOutcome::CopyToClipboard {
            text: item.payload.clone(),
            notice: Some(format!("Copied {label} to clipboard")),
            hide_after: true,
        })
    }
}

fn build_epoch_items(plugin_id: &'static str, arg: &str) -> Result<Vec<ActionItem>, PluginError> {
    if arg.is_empty() || arg.eq_ignore_ascii_case("now") {
        let now = Utc::now();
        let secs = now.timestamp().to_string();
        let millis = now.timestamp_millis().to_string();
        let utc_iso = now.to_rfc3339_opts(SecondsFormat::Secs, true);
        let local_iso = now
            .with_timezone(&Local)
            .to_rfc3339_opts(SecondsFormat::Secs, false);

        return Ok(vec![
            ActionItem {
                id: "dev_utils:epoch:now_s".to_string(),
                plugin_id,
                title: secs.clone(),
                subtitle: "Current Unix timestamp (seconds) • Enter to copy".to_string(),
                badge: Some("EPOCH s".to_string()),
                payload: secs,
                score_hint: Some(100),
                has_secondary_actions: false,
            },
            ActionItem {
                id: "dev_utils:epoch:now_ms".to_string(),
                plugin_id,
                title: millis.clone(),
                subtitle: "Current Unix timestamp (milliseconds) • Enter to copy".to_string(),
                badge: Some("EPOCH ms".to_string()),
                payload: millis,
                score_hint: Some(95),
                has_secondary_actions: false,
            },
            ActionItem {
                id: "dev_utils:epoch:now_utc".to_string(),
                plugin_id,
                title: utc_iso.clone(),
                subtitle: "Current UTC ISO-8601 • Enter to copy".to_string(),
                badge: Some("UTC".to_string()),
                payload: utc_iso,
                score_hint: Some(90),
                has_secondary_actions: false,
            },
            ActionItem {
                id: "dev_utils:epoch:now_local".to_string(),
                plugin_id,
                title: local_iso.clone(),
                subtitle: "Current Local ISO-8601 • Enter to copy".to_string(),
                badge: Some("LOCAL".to_string()),
                payload: local_iso,
                score_hint: Some(85),
                has_secondary_actions: false,
            },
        ]);
    }

    let ts = arg
        .parse::<i64>()
        .map_err(|_| PluginError::InvalidInput(format!("Invalid Unix timestamp `{arg}`")))?;

    let is_millis = ts.unsigned_abs() >= MILLIS_THRESHOLD;
    let dt: DateTime<Utc> = if is_millis {
        DateTime::from_timestamp_millis(ts)
    } else {
        DateTime::from_timestamp(ts, 0)
    }
    .ok_or_else(|| {
        PluginError::InvalidInput(format!("Timestamp `{ts}` is out of valid DateTime range"))
    })?;

    let format = if dt.timestamp_subsec_millis() == 0 {
        SecondsFormat::Secs
    } else {
        SecondsFormat::Millis
    };
    let utc_iso = dt.to_rfc3339_opts(format, true);
    let local_offset = Local.offset_from_utc_datetime(&dt.naive_utc());
    if dt
        .naive_utc()
        .checked_add_signed(TimeDelta::seconds(i64::from(
            local_offset.local_minus_utc(),
        )))
        .is_none()
    {
        return Err(PluginError::InvalidInput(
            "Timestamp overflows local timezone range".to_string(),
        ));
    }
    let local_iso = dt
        .with_timezone(&local_offset)
        .to_rfc3339_opts(format, false);
    let unit = if is_millis { "ms" } else { "s" };

    Ok(vec![
        ActionItem {
            id: "dev_utils:epoch:utc".to_string(),
            plugin_id,
            title: utc_iso.clone(),
            subtitle: format!("UTC ISO-8601 from {ts} ({unit}) • Enter to copy"),
            badge: Some("UTC".to_string()),
            payload: utc_iso,
            score_hint: Some(100),
            has_secondary_actions: false,
        },
        ActionItem {
            id: "dev_utils:epoch:local".to_string(),
            plugin_id,
            title: local_iso.clone(),
            subtitle: format!("Local ISO-8601 from {ts} ({unit}) • Enter to copy"),
            badge: Some("LOCAL".to_string()),
            payload: local_iso,
            score_hint: Some(95),
            has_secondary_actions: false,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn uuid_generates_valid_v4_and_copies() {
        let plugin = DevUtilsPlugin::new();
        let items = plugin.query("uuid").await.expect("uuid query");
        assert_eq!(items.len(), 1);
        let parsed = Uuid::parse_str(&items[0].payload).expect("valid uuid");
        assert_eq!(parsed.get_version(), Some(uuid::Version::Random));

        let outcome = plugin.execute(&items[0]).await.expect("execute");
        assert_eq!(
            outcome,
            ExecutionOutcome::CopyToClipboard {
                text: items[0].payload.clone(),
                notice: Some("Copied UUID to clipboard".to_string()),
                hide_after: true,
            }
        );
    }

    #[tokio::test]
    async fn epoch_now_and_empty_produce_four_formats() {
        let plugin = DevUtilsPlugin::new();
        for q in ["epoch", "epoch now", "  EPOCH  "] {
            let items = plugin.query(q).await.expect("epoch now");
            assert_eq!(items.len(), 4);
            assert!(items[0].payload.parse::<i64>().is_ok());
            assert!(items[1].payload.parse::<i64>().is_ok());
            assert!(items[2].payload.ends_with('Z'));
        }
    }

    #[tokio::test]
    async fn epoch_converts_seconds_millis_and_negative_timestamps() {
        let plugin = DevUtilsPlugin::new();

        let secs = plugin.query("epoch 1700000000").await.expect("seconds");
        assert_eq!(secs[0].title, "2023-11-14T22:13:20Z");

        let millis = plugin
            .query("epoch 1700000000123")
            .await
            .expect("milliseconds");
        assert_eq!(millis[0].title, "2023-11-14T22:13:20.123Z");

        let neg_secs = plugin.query("epoch -86400").await.expect("pre-1970 secs");
        assert_eq!(neg_secs[0].title, "1969-12-31T00:00:00Z");

        let neg_ms = plugin
            .query("epoch -1000000000000")
            .await
            .expect("pre-1970 millis");
        assert_eq!(neg_ms[0].title, "1938-04-24T22:13:20Z");
    }

    #[tokio::test]
    async fn epoch_rejects_invalid_or_out_of_range_timestamps() {
        let plugin = DevUtilsPlugin::new();

        let err_alpha = plugin
            .query("epoch not-a-number")
            .await
            .expect_err("non-numeric");
        assert!(matches!(err_alpha, PluginError::InvalidInput(_)));

        let err_overflow = plugin
            .query(&format!("epoch {}", i64::MAX))
            .await
            .expect_err("overflow");
        assert!(matches!(err_overflow, PluginError::InvalidInput(_)));

        let err_min = plugin
            .query(&format!("epoch {}", i64::MIN))
            .await
            .expect_err("i64::MIN");
        assert!(matches!(err_min, PluginError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn epoch_handles_utc_min_max_boundaries_without_panicking() {
        let plugin = DevUtilsPlugin::new();

        for boundary in [
            DateTime::<Utc>::MAX_UTC.timestamp_millis(),
            DateTime::<Utc>::MIN_UTC.timestamp_millis(),
        ] {
            let result = plugin.query(&format!("epoch {boundary}")).await;
            match result {
                Ok(items) => assert_eq!(items.len(), 2),
                Err(PluginError::InvalidInput(_)) => {}
                Err(other) => panic!("unexpected error for boundary {boundary}: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn base64_encode_preserves_spaces_and_handles_bare_command() {
        let plugin = DevUtilsPlugin::new();

        let items = plugin.query("b64 hello world").await.expect("b64");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "aGVsbG8gd29ybGQ=");

        let leading_space = plugin.query("b64  padded").await.expect("b64 padded");
        assert_eq!(leading_space[0].title, "IHBhZGRlZA==");

        let bare = plugin.query("b64").await.expect("bare b64");
        assert_eq!(bare.len(), 1);
        assert!(bare[0].id.starts_with("dev_utils:hint:"));
    }

    #[tokio::test]
    async fn base64_decode_validates_base64_and_utf8() {
        let plugin = DevUtilsPlugin::new();

        let items = plugin.query("b64d aGVsbG8gd29ybGQ=").await.expect("b64d");
        assert_eq!(items[0].title, "hello world");

        let bad_b64 = plugin.query("b64d !!!not-b64!!!").await.expect_err("bad");
        assert!(matches!(bad_b64, PluginError::InvalidInput(_)));

        // Valid base64 for 0xFF 0xFE (invalid UTF-8)
        let bad_utf8 = plugin.query("b64d //4=").await.expect_err("bad utf8");
        assert!(matches!(bad_utf8, PluginError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn uuid_generates_unique_values_across_consecutive_invocations() {
        use std::collections::HashSet;

        let plugin = DevUtilsPlugin::new();
        let mut seen = HashSet::new();
        for q in [
            "uuid", "UUID", "  uuid  ", "uuid", "uuid", "uuid", "uuid", "uuid",
        ] {
            let items = plugin.query(q).await.expect("uuid query");
            assert_eq!(items.len(), 1);
            let parsed = Uuid::parse_str(&items[0].payload).expect("valid uuid");
            assert_eq!(parsed.get_version(), Some(uuid::Version::Random));
            assert!(seen.insert(items[0].payload.clone()));

            let outcome = plugin.execute(&items[0]).await.expect("execute uuid");
            assert_eq!(
                outcome,
                ExecutionOutcome::CopyToClipboard {
                    text: items[0].payload.clone(),
                    notice: Some("Copied UUID to clipboard".to_string()),
                    hide_after: true,
                }
            );
        }
        assert_eq!(seen.len(), 8);
    }

    #[tokio::test]
    async fn epoch_now_produces_valid_utc_and_local_iso8601_and_executes() {
        let plugin = DevUtilsPlugin::new();
        for q in ["epoch", "epoch now", "EPOCH NOW"] {
            let items = plugin.query(q).await.expect("epoch now");
            assert_eq!(items.len(), 4);

            let secs = items[0].payload.parse::<i64>().expect("secs i64");
            let millis = items[1].payload.parse::<i64>().expect("millis i64");
            assert!(millis >= secs * 1000);

            DateTime::parse_from_rfc3339(&items[2].payload).expect("valid UTC RFC3339");
            DateTime::parse_from_rfc3339(&items[3].payload).expect("valid Local RFC3339");

            let outcome = plugin.execute(&items[0]).await.expect("execute epoch");
            assert!(matches!(
                outcome,
                ExecutionOutcome::CopyToClipboard {
                    hide_after: true,
                    ..
                }
            ));
        }
    }

    #[tokio::test]
    async fn epoch_handles_zero_boundary_and_rejects_garbage_or_extreme_overflow() {
        let plugin = DevUtilsPlugin::new();

        let zero = plugin.query("epoch 0").await.expect("epoch 0");
        assert_eq!(zero.len(), 2);
        assert_eq!(zero[0].title, "1970-01-01T00:00:00Z");
        DateTime::parse_from_rfc3339(&zero[1].payload).expect("valid local RFC3339 for epoch 0");

        let outcome = plugin.execute(&zero[0]).await.expect("execute epoch 0");
        assert_eq!(
            outcome,
            ExecutionOutcome::CopyToClipboard {
                text: "1970-01-01T00:00:00Z".to_string(),
                notice: Some("Copied UTC to clipboard".to_string()),
                hide_after: true,
            }
        );

        let threshold = plugin
            .query("epoch 1000000000000")
            .await
            .expect("millis threshold");
        assert_eq!(threshold[0].title, "2001-09-09T01:46:40Z");

        for invalid in [
            "epoch abc",
            "epoch 12.34",
            "epoch 999999999999999999",
            &format!("epoch {}", i64::MAX),
            &format!("epoch {}", i64::MIN),
        ] {
            let err = plugin
                .query(invalid)
                .await
                .expect_err("invalid epoch must return InvalidInput");
            assert!(
                matches!(err, PluginError::InvalidInput(_)),
                "unexpected error for `{invalid}`: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn base64_encode_handles_unicode_whitespace_and_execute() {
        let plugin = DevUtilsPlugin::new();

        let unicode = plugin.query("b64 🚀 rust").await.expect("unicode b64");
        assert_eq!(unicode.len(), 1);
        assert_eq!(unicode[0].title, STANDARD.encode("🚀 rust".as_bytes()));

        let ws = plugin
            .query("b64   hello world  ")
            .await
            .expect("whitespace b64");
        assert_eq!(ws.len(), 1);
        assert_eq!(ws[0].title, STANDARD.encode("  hello world  ".as_bytes()));

        let outcome = plugin.execute(&ws[0]).await.expect("execute b64");
        assert_eq!(
            outcome,
            ExecutionOutcome::CopyToClipboard {
                text: ws[0].payload.clone(),
                notice: Some("Copied B64 to clipboard".to_string()),
                hide_after: true,
            }
        );

        let hint = plugin.query("b64").await.expect("bare b64");
        assert_eq!(hint.len(), 1);
        assert!(hint[0].id.starts_with("dev_utils:hint:"));
        let hint_outcome = plugin.execute(&hint[0]).await.expect("execute b64 hint");
        assert_eq!(
            hint_outcome,
            ExecutionOutcome::RunCommand {
                notice: Some(hint[0].subtitle.clone()),
                refresh_query: false,
                hide_after: false,
            }
        );
    }

    #[tokio::test]
    async fn base64_decode_handles_bare_hint_malformed_padding_and_tribyte_non_utf8() {
        let plugin = DevUtilsPlugin::new();

        for bare_query in ["b64d", "b64d   "] {
            let hint = plugin.query(bare_query).await.expect("bare b64d");
            assert_eq!(hint.len(), 1);
            assert_eq!(hint[0].id, "dev_utils:hint:b64d");
        }

        let valid = plugin
            .query(&format!("b64d {}", STANDARD.encode("🚀 rust".as_bytes())))
            .await
            .expect("decode unicode");
        assert_eq!(valid[0].title, "🚀 rust");
        let outcome = plugin.execute(&valid[0]).await.expect("execute b64d");
        assert_eq!(
            outcome,
            ExecutionOutcome::CopyToClipboard {
                text: "🚀 rust".to_string(),
                notice: Some("Copied UTF-8 to clipboard".to_string()),
                hide_after: true,
            }
        );

        for bad in ["b64d !!!not-base64", "b64d aGVsbG8"] {
            let err = plugin
                .query(bad)
                .await
                .expect_err("malformed base64 must error");
            assert!(
                matches!(err, PluginError::InvalidInput(_)),
                "unexpected error for `{bad}`: {err:?}"
            );
        }

        // [0xff, 0xfe, 0xfd] encoded in standard Base64 is "//79"
        let non_utf8 = plugin
            .query("b64d //79")
            .await
            .expect_err("non-utf8 decoded bytes must error");
        assert!(matches!(non_utf8, PluginError::InvalidInput(_)));
    }
}
