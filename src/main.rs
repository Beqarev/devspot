#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use anyhow::Context as _;
use devspot::core::registry::PluginRegistry;
use devspot::core::runtime::{WorkerRequest, create_channels, spawn_worker_loop};
use devspot::plugins::dev_utils::DevUtilsPlugin;
use devspot::plugins::port_killer::PortKillerPlugin;
use devspot::ui::app::{DevSpotApp, StatusBanner};
use devspot::ui::hotkey::register_global_hotkey;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("Failed to initialize tokio runtime")?;

    let mut registry = PluginRegistry::new();
    registry
        .register(Arc::new(DevUtilsPlugin::new()))
        .map_err(|err| anyhow::anyhow!("Failed to register DevUtilsPlugin: {err}"))?;
    registry
        .register(Arc::new(PortKillerPlugin::with_default_runner()))
        .map_err(|err| anyhow::anyhow!("Failed to register PortKillerPlugin: {err}"))?;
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

            let (hotkey_guard, initial_status) =
                match register_global_hotkey(cc.egui_ctx.clone(), channels.ui_tx.clone()) {
                    Ok(handle) => (Some(handle), None),
                    Err(err) => (
                        None,
                        Some(StatusBanner::Error(format!(
                            "{err} (check macOS Accessibility / Input Monitoring permissions)"
                        ))),
                    ),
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
