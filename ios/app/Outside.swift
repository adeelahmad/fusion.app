// What only Swift can reach of the doors outside the app (ADR-187): the widgets' reload, the device's own AI, and the
// Focus filter. Rust calls the class by its name (ios/src/outside.rs).
import AppIntents
import Foundation
import WidgetKit
#if canImport(FoundationModels)
import FoundationModels
#endif

@objc(FusionOutside)
final class FusionOutside: NSObject {
    /// The widgets' lines changed (widgets/Glance.swift reads them).
    @objc(reload)
    static func reload() {
        WidgetCenter.shared.reloadAllTimelines()
    }

    /// Apple's model on this device can answer: iOS 26, a device that has it, and Apple Intelligence turned on.
    @objc(hasMind)
    static func hasMind() -> Bool {
        #if canImport(FoundationModels)
        if #available(iOS 26.0, *) { return SystemLanguageModel.default.isAvailable }
        #endif
        return false
    }

    /// Ask that model. `done` gets nothing when it can't, or won't.
    @objc(think:done:)
    static func think(_ told: String, done: @escaping @Sendable (String?) -> Void) {
        #if canImport(FoundationModels)
        if #available(iOS 26.0, *), SystemLanguageModel.default.isAvailable {
            Task {
                let said = try? await LanguageModelSession().respond(to: told)
                done(said?.content)
            }
            return
        }
        #endif
        done(nil)
    }
}

/// In Settings › Focus › (a Focus) › Focus Filters: Fusion's notices wait until that Focus is over.
///
/// The name and the parameter's are what a Focus keeps: never rename one.
struct QuietInFocus: SetFocusFilterIntent {
    static let title: LocalizedStringResource = "Keep Fusion quiet"
    static let description: IntentDescription? = IntentDescription(
        "While this Focus is on, Fusion doesn't tell you that something waits for your yes or no. It tells you once the Focus is over.")

    // (iOS sets it back to this when the Focus ends)
    @Parameter(title: "Quiet", default: false)
    var quiet: Bool

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: quiet ? "Fusion is quiet" : "Fusion tells you as always")
    }

    func perform() async throws -> some IntentResult {
        fusion_quiet(quiet)
        return .result()
    }
}
