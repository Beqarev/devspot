#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use devspot::core::command::TokioCommandRunner;
use devspot::core::config::{ConfigStore, DevSpotConfig, default_config_path};
use devspot::core::registry::PluginRegistry;
use devspot::core::runtime::{WorkerRequest, create_channels, spawn_worker_loop};
use devspot::plugins::custom_commands::CustomCommandsPlugin;
use devspot::plugins::dev_utils::DevUtilsPlugin;
use devspot::plugins::docker::DockerPlugin;
use devspot::plugins::port_killer::PortKillerPlugin;
use devspot::plugins::repo_opener::RepoOpenerPlugin;
use devspot::ui::app::{DevSpotApp, StatusBanner};
use devspot::ui::hotkey::register_global_hotkey;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to initialize tokio runtime")?;

    let (config_store, config_warning) = match default_config_path() {
        Ok(path) => ConfigStore::load_or_default_graceful(path),
        Err(err) => (
            ConfigStore::new(PathBuf::from("config.toml"), DevSpotConfig::default()),
            Some(format!("Using default config: {err}")),
        ),
    };
    let config_store = Arc::new(config_store);
    let runner = Arc::new(TokioCommandRunner::new());

    let mut registry = PluginRegistry::new();
    registry
        .register(Arc::new(DevUtilsPlugin::new()))
        .map_err(|err| anyhow::anyhow!("Failed to register DevUtilsPlugin: {err}"))?;
    registry
        .register(Arc::new(PortKillerPlugin::new(runner.clone())))
        .map_err(|err| anyhow::anyhow!("Failed to register PortKillerPlugin: {err}"))?;
    registry
        .register(Arc::new(RepoOpenerPlugin::new(
            Arc::clone(&config_store),
            runner.clone(),
        )))
        .map_err(|err| anyhow::anyhow!("Failed to register RepoOpenerPlugin: {err}"))?;
    registry
        .register(Arc::new(DockerPlugin::new(
            Arc::clone(&config_store),
            runner.clone(),
        )))
        .map_err(|err| anyhow::anyhow!("Failed to register DockerPlugin: {err}"))?;
    registry
        .register(Arc::new(CustomCommandsPlugin::new(config_store, runner)))
        .map_err(|err| anyhow::anyhow!("Failed to register CustomCommandsPlugin: {err}"))?;
    let registry = Arc::new(registry);

    let (channels, req_rx) = create_channels(64);
    let runtime_handle = runtime.handle().clone();

    let native_options = eframe::NativeOptions {
        centered: true,
        viewport: egui::ViewportBuilder::default()
            .with_title("devspot")
            .with_inner_size([680.0, 420.0])
            .with_decorations(false)
            .with_always_on_top()
            .with_transparent(true)
            .with_resizable(false),
        ..Default::default()
    };

    eframe::run_native(
        "devspot",
        native_options,
        Box::new(move |cc| {
            let _worker = spawn_worker_loop(
                &runtime_handle,
                Arc::clone(&registry),
                req_rx,
                channels.ui_tx.clone(),
                cc.egui_ctx.clone(),
            );

            let (hotkey_guard, hotkey_warning) =
                match register_global_hotkey(cc.egui_ctx.clone(), channels.ui_tx.clone()) {
                    Ok(handle) => (Some(handle), None),
                    Err(err) => (
                        None,
                        Some(format!(
                            "{err} (check macOS Accessibility / Input Monitoring permissions)"
                        )),
                    ),
                };

            let initial_status = match (config_warning, hotkey_warning) {
                (Some(cfg_err), Some(hk_err)) => {
                    Some(StatusBanner::Error(format!("{cfg_err} | {hk_err}")))
                }
                (Some(err), None) | (None, Some(err)) => Some(StatusBanner::Error(err)),
                (None, None) => None,
            };

            let _ = channels.req_tx.try_send(WorkerRequest::Query {
                request_id: 0,
                raw_input: String::new(),
            });

            Ok(Box::new(DevSpotApp::new(
                cc,
                channels.req_tx,
                channels.ui_rx,
                hotkey_guard,
                initial_status,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!("eframe exited with error: {err}"))?;

    runtime.shutdown_background();
    Ok(())
}
