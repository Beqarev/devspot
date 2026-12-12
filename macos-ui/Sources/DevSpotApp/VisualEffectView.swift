import AppKit
import SwiftUI

/// Wraps `NSVisualEffectView` to provide native macOS dark vibrancy materials (`.hudWindow` and `.popover`).
struct VisualEffectView: NSViewRepresentable {
    let material: NSVisualEffectView.Material
    let blendingMode: NSVisualEffectView.BlendingMode
    var state: NSVisualEffectView.State = .active

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        configure(view)
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {
        configure(nsView)
    }

    private func configure(_ view: NSVisualEffectView) {
        view.material = material
        view.blendingMode = blendingMode
        view.state = state
        if let darkAqua = NSAppearance(named: .darkAqua) {
            view.appearance = darkAqua
        }
    }
}
