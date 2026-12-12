import Carbon
import Foundation

/// Registers and cleans up the global `Option + Space` Carbon hotkey without retain cycles.
final class GlobalHotkeyManager {
    private static let hotkeySignature: OSType = 0x4456_5350 // 'DVSP'
    private static let hotkeyIDValue: UInt32 = 1

    private let onToggle: @MainActor @Sendable () -> Void
    private var hotKeyRef: EventHotKeyRef?
    private var eventHandlerRef: EventHandlerRef?

    init(onToggle: @escaping @MainActor @Sendable () -> Void) {
        self.onToggle = onToggle
    }

    deinit {
        unregister()
    }

    /// Attempts to register `Option + Space` globally; returns a human-readable error message on failure.
    @discardableResult
    func registerOptionSpace() -> String? {
        unregister()

        var eventSpec = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )

        let selfPtr = Unmanaged.passUnretained(self).toOpaque()
        var handlerRef: EventHandlerRef?
        let installStatus = InstallEventHandler(
            GetApplicationEventTarget(),
            Self.carbonEventHandler,
            1,
            &eventSpec,
            selfPtr,
            &handlerRef
        )

        guard installStatus == noErr, let handlerRef else {
            return "Failed to install global hotkey handler (OSStatus \(installStatus)). Use the menu bar icon to open devspot."
        }
        eventHandlerRef = handlerRef

        let hotKeyID = EventHotKeyID(
            signature: Self.hotkeySignature,
            id: Self.hotkeyIDValue
        )
        var registeredRef: EventHotKeyRef?
        let registerStatus = RegisterEventHotKey(
            UInt32(kVK_Space),
            UInt32(optionKey),
            hotKeyID,
            GetApplicationEventTarget(),
            0,
            &registeredRef
        )

        guard registerStatus == noErr, let registeredRef else {
            RemoveEventHandler(handlerRef)
            eventHandlerRef = nil
            return "Option + Space is unavailable (OSStatus \(registerStatus)). Another app may own this shortcut."
        }

        hotKeyRef = registeredRef
        return nil
    }

    func unregister() {
        if let hotKeyRef {
            UnregisterEventHotKey(hotKeyRef)
            self.hotKeyRef = nil
        }
        if let eventHandlerRef {
            RemoveEventHandler(eventHandlerRef)
            self.eventHandlerRef = nil
        }
    }

    private func handleEvent(_ eventRef: EventRef) -> OSStatus {
        var pressedID = EventHotKeyID()
        let status = GetEventParameter(
            eventRef,
            EventParamName(kEventParamDirectObject),
            EventParamType(typeEventHotKeyID),
            nil,
            MemoryLayout<EventHotKeyID>.size,
            nil,
            &pressedID
        )

        guard status == noErr else {
            return status
        }

        guard pressedID.signature == Self.hotkeySignature,
              pressedID.id == Self.hotkeyIDValue
        else {
            return OSStatus(eventNotHandledErr)
        }

        let toggle = onToggle
        if Thread.isMainThread {
            MainActor.assumeIsolated {
                toggle()
            }
        } else {
            Task { @MainActor in
                toggle()
            }
        }
        return noErr
    }

    private static let carbonEventHandler: EventHandlerUPP = { _, eventRef, userData in
        guard let userData, let eventRef else {
            return OSStatus(eventNotHandledErr)
        }
        let manager = Unmanaged<GlobalHotkeyManager>.fromOpaque(userData).takeUnretainedValue()
        return manager.handleEvent(eventRef)
    }
}
