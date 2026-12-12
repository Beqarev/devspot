use std::sync::Arc;

use tokio::sync::mpsc;

use crate::core::plugin::{ActionItem, ExecutionOutcome};
use crate::core::registry::PluginRegistry;

/// Requests sent from the UI thread to the background tokio worker.
#[derive(Debug, Clone)]
pub enum WorkerRequest {
    Query { request_id: u64, raw_input: String },
    Execute { request_id: u64, item: ActionItem },
    SecondaryActions { request_id: u64, item: ActionItem },
    Shutdown,
}

/// Events sent from the background worker or hotkey listener back to the UI thread.
#[derive(Debug, Clone)]
pub enum UiEvent {
    ToggleVisibility,
    QueryResults {
        request_id: u64,
        items: Vec<ActionItem>,
    },
    QueryError {
        request_id: u64,
        message: String,
    },
    Executed {
        request_id: u64,
        outcome: ExecutionOutcome,
    },
    ExecutionError {
        request_id: u64,
        message: String,
    },
    ActionMenu {
        request_id: u64,
        title: String,
        items: Vec<ActionItem>,
    },
    StatusNotice(String),
}

/// Channel endpoints connecting the UI thread and tokio background worker.
pub struct RuntimeChannels {
    pub req_tx: mpsc::Sender<WorkerRequest>,
    pub ui_tx: mpsc::UnboundedSender<UiEvent>,
    pub ui_rx: mpsc::UnboundedReceiver<UiEvent>,
}

pub fn create_channels(buffer: usize) -> (RuntimeChannels, mpsc::Receiver<WorkerRequest>) {
    let capacity = buffer.max(1);
    let (req_tx, req_rx) = mpsc::channel(capacity);
    let (ui_tx, ui_rx) = mpsc::unbounded_channel();
    (
        RuntimeChannels {
            req_tx,
            ui_tx,
            ui_rx,
        },
        req_rx,
    )
}

pub fn spawn_worker_loop(
    handle: &tokio::runtime::Handle,
    registry: Arc<PluginRegistry>,
    mut req_rx: mpsc::Receiver<WorkerRequest>,
    ui_tx: mpsc::UnboundedSender<UiEvent>,
    ctx: egui::Context,
) -> tokio::task::JoinHandle<()> {
    handle.spawn(async move {
        let mut active_query: Option<tokio::task::JoinHandle<()>> = None;

        while let Some(request) = req_rx.recv().await {
            match request {
                WorkerRequest::Query {
                    request_id,
                    raw_input,
                } => {
                    if let Some(prev) = active_query.take() {
                        prev.abort();
                    }

                    let registry = Arc::clone(&registry);
                    let ui_tx = ui_tx.clone();
                    let ctx = ctx.clone();

                    active_query = Some(tokio::spawn(async move {
                        let event = match registry.query_and_rank(&raw_input).await {
                            Ok(items) => UiEvent::QueryResults { request_id, items },
                            Err(err) => UiEvent::QueryError {
                                request_id,
                                message: err.to_string(),
                            },
                        };
                        let _ = ui_tx.send(event);
                        ctx.request_repaint();
                    }));
                }
                WorkerRequest::Execute { request_id, item } => {
                    let registry = Arc::clone(&registry);
                    let ui_tx = ui_tx.clone();
                    let ctx = ctx.clone();

                    tokio::spawn(async move {
                        let event = match registry.execute(&item).await {
                            Ok(outcome) => UiEvent::Executed {
                                request_id,
                                outcome,
                            },
                            Err(err) => UiEvent::ExecutionError {
                                request_id,
                                message: err.to_string(),
                            },
                        };
                        let _ = ui_tx.send(event);
                        ctx.request_repaint();
                    });
                }
                WorkerRequest::SecondaryActions { request_id, item } => {
                    let registry = Arc::clone(&registry);
                    let ui_tx = ui_tx.clone();
                    let ctx = ctx.clone();

                    tokio::spawn(async move {
                        let event = match registry.secondary_actions(&item).await {
                            Ok(Some((title, items))) => UiEvent::ActionMenu {
                                request_id,
                                title,
                                items,
                            },
                            Ok(None) => UiEvent::StatusNotice(
                                "No secondary actions for selected item".to_string(),
                            ),
                            Err(err) => UiEvent::ExecutionError {
                                request_id,
                                message: err.to_string(),
                            },
                        };
                        let _ = ui_tx.send(event);
                        ctx.request_repaint();
                    });
                }
                WorkerRequest::Shutdown => {
                    if let Some(prev) = active_query.take() {
                        prev.abort();
                    }
                    break;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;
    use crate::core::plugin::{LauncherPlugin, PluginError};

    struct SlowEchoPlugin;

    #[async_trait]
    impl LauncherPlugin for SlowEchoPlugin {
        fn id(&self) -> &'static str {
            "echo"
        }

        fn display_name(&self) -> &'static str {
            "Echo"
        }

        fn prefixes(&self) -> &'static [&'static str] {
            &["echo"]
        }

        fn matches(&self, query: &str) -> bool {
            query.trim_start().to_ascii_lowercase().starts_with("echo")
        }

        async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
            Ok(vec![ActionItem {
                id: "1".to_string(),
                plugin_id: "echo",
                title: query.to_string(),
                subtitle: "echo".to_string(),
                badge: None,
                payload: query.to_string(),
                score_hint: None,
                has_secondary_actions: true,
            }])
        }

        async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
            Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: None,
                hide_after: true,
            })
        }

        async fn secondary_actions(
            &self,
            item: &ActionItem,
        ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
            Ok(Some((
                format!("Actions for {}", item.title),
                vec![ActionItem {
                    id: "sub:1".to_string(),
                    plugin_id: "echo",
                    title: "Copy Echo".to_string(),
                    subtitle: item.payload.clone(),
                    badge: None,
                    payload: item.payload.clone(),
                    score_hint: None,
                    has_secondary_actions: false,
                }],
            )))
        }
    }

    #[tokio::test]
    async fn worker_loop_handles_query_execute_and_shutdown() {
        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(SlowEchoPlugin))
            .expect("register plugin");
        let registry = Arc::new(registry);

        let (mut channels, req_rx) = create_channels(8);
        let handle = tokio::runtime::Handle::current();
        let worker = spawn_worker_loop(
            &handle,
            registry,
            req_rx,
            channels.ui_tx.clone(),
            egui::Context::default(),
        );

        channels
            .req_tx
            .send(WorkerRequest::Query {
                request_id: 42,
                raw_input: "echo hello".to_string(),
            })
            .await
            .expect("send query");

        let ev = channels.ui_rx.recv().await.expect("receive query result");
        match ev {
            UiEvent::QueryResults { request_id, items } => {
                assert_eq!(request_id, 42);
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].title, "echo hello");
                channels
                    .req_tx
                    .send(WorkerRequest::SecondaryActions {
                        request_id: 44,
                        item: items[0].clone(),
                    })
                    .await
                    .expect("send secondary");
                channels
                    .req_tx
                    .send(WorkerRequest::Execute {
                        request_id: 43,
                        item: items[0].clone(),
                    })
                    .await
                    .expect("send execute");
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let ev_menu = channels.ui_rx.recv().await.expect("receive action menu");
        match ev_menu {
            UiEvent::ActionMenu {
                request_id,
                title,
                items,
            } => {
                assert_eq!(request_id, 44);
                assert_eq!(title, "Actions for echo hello");
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].id, "sub:1");
                assert_eq!(items[0].title, "Copy Echo");
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let ev2 = channels.ui_rx.recv().await.expect("receive executed");
        assert!(matches!(
            ev2,
            UiEvent::Executed {
                request_id: 43,
                outcome: ExecutionOutcome::CopyToClipboard { .. }
            }
        ));

        channels
            .req_tx
            .send(WorkerRequest::Shutdown)
            .await
            .expect("send shutdown");
        worker.await.expect("worker finishes cleanly");
    }

    #[tokio::test]
    async fn worker_loop_emits_errors_and_empty_secondary_notice_cleanly() {
        struct FailingPlugin;

        #[async_trait]
        impl LauncherPlugin for FailingPlugin {
            fn id(&self) -> &'static str {
                "failing"
            }

            fn display_name(&self) -> &'static str {
                "Failing"
            }

            fn prefixes(&self) -> &'static [&'static str] {
                &["fail"]
            }

            fn matches(&self, query: &str) -> bool {
                query.trim().eq_ignore_ascii_case("fail")
            }

            async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
                Err(PluginError::InvalidInput("bad query".to_string()))
            }

            async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
                Err(PluginError::CommandFailed {
                    command: "fail".to_string(),
                    reason: "boom".to_string(),
                })
            }

            async fn secondary_actions(
                &self,
                item: &ActionItem,
            ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
                if item.payload == "none" {
                    Ok(None)
                } else {
                    Err(PluginError::InvalidInput("bad secondary".to_string()))
                }
            }
        }

        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(FailingPlugin))
            .expect("register failing");
        let registry = Arc::new(registry);

        // create_channels(0) clamps capacity to >= 1
        let (mut channels, req_rx) = create_channels(0);
        let handle = tokio::runtime::Handle::current();
        let worker = spawn_worker_loop(
            &handle,
            registry,
            req_rx,
            channels.ui_tx.clone(),
            egui::Context::default(),
        );

        channels
            .req_tx
            .send(WorkerRequest::Query {
                request_id: 1,
                raw_input: "fail".to_string(),
            })
            .await
            .expect("send failing query");
        let q_err = channels.ui_rx.recv().await.expect("recv query err");
        assert!(matches!(
            q_err,
            UiEvent::QueryError { request_id: 1, message } if message.contains("bad query")
        ));

        let base_item = ActionItem {
            id: "failing:1".to_string(),
            plugin_id: "failing",
            title: "Fail".to_string(),
            subtitle: String::new(),
            badge: None,
            payload: "none".to_string(),
            score_hint: None,
            has_secondary_actions: true,
        };

        channels
            .req_tx
            .send(WorkerRequest::SecondaryActions {
                request_id: 2,
                item: base_item.clone(),
            })
            .await
            .expect("send none secondary");
        let notice = channels.ui_rx.recv().await.expect("recv notice");
        assert!(matches!(
            notice,
            UiEvent::StatusNotice(msg) if msg.contains("No secondary actions")
        ));

        channels
            .req_tx
            .send(WorkerRequest::SecondaryActions {
                request_id: 3,
                item: ActionItem {
                    payload: "err".to_string(),
                    ..base_item.clone()
                },
            })
            .await
            .expect("send err secondary");
        let sec_err = channels.ui_rx.recv().await.expect("recv sec err");
        assert!(matches!(
            sec_err,
            UiEvent::ExecutionError { request_id: 3, message } if message.contains("bad secondary")
        ));

        channels
            .req_tx
            .send(WorkerRequest::Execute {
                request_id: 4,
                item: base_item,
            })
            .await
            .expect("send failing exec");
        let exec_err = channels.ui_rx.recv().await.expect("recv exec err");
        assert!(matches!(
            exec_err,
            UiEvent::ExecutionError { request_id: 4, message } if message.contains("boom")
        ));

        channels
            .req_tx
            .send(WorkerRequest::Shutdown)
            .await
            .expect("shutdown");
        worker.await.expect("worker stops cleanly");
    }
}
