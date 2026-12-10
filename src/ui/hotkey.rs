use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::core::runtime::UiEvent;

/// Errors raised while initializing or registering the global shortcut on macOS.
#[derive(Debug, Error)]
pub enum HotkeyError {
    #[error("Failed to initialize global hotkey manager: {0}")]
    InitFailed(String),

    #[error("Failed to register Option+Space global hotkey: {0}")]
    RegisterFailed(String),
}

/// Guard holding the main-thread hotkey manager and listener thread handle.
pub struct HotkeyHandle {
    manager: GlobalHotKeyManager,
    hotkey: HotKey,
    _listener: Option<std::thread::JoinHandle<()>>,
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        let _ = self.manager.unregister(self.hotkey);
    }
}

/// Registers `Option + Space` on the main thread and spawns a listener thread that
/// sends `UiEvent::ToggleVisibility` and wakes `eframe` via `ctx.request_repaint()`.
pub fn register_global_hotkey(
    ctx: egui::Context,
    ui_tx: mpsc::UnboundedSender<UiEvent>,
) -> Result<HotkeyHandle, HotkeyError> {
    let manager =
        GlobalHotKeyManager::new().map_err(|err| HotkeyError::InitFailed(err.to_string()))?;
    let hotkey = HotKey::new(Some(Modifiers::ALT), Code::Space);
    manager
        .register(hotkey)
        .map_err(|err| HotkeyError::RegisterFailed(err.to_string()))?;

    let hotkey_id = hotkey.id();
    let listener = std::thread::Builder::new()
        .name("devspot-hotkey-listener".to_string())
        .spawn(move || {
            let receiver = GlobalHotKeyEvent::receiver();
            while let Ok(event) = receiver.recv() {
                if event.id == hotkey_id && event.state == HotKeyState::Pressed {
                    if ui_tx.send(UiEvent::ToggleVisibility).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
        })
        .map_err(|err| HotkeyError::InitFailed(err.to_string()))?;

    Ok(HotkeyHandle {
        manager,
        hotkey,
        _listener: Some(listener),
    })
}
