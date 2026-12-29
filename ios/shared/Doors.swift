// What Fusion's widgets and controls do (ADR-187). In the app and in its widgets: iOS runs these in the app, which
// alone has Rust; the widgets only need to name them.
//
// The actions' names are what placed widgets and people's shortcuts keep: never rename one.
import AppIntents
import Foundation

struct OpenAskInFusion: AppIntent {
    static let title: LocalizedStringResource = "Open Fusion to search or ask"
    static let openAppWhenRun: Bool = true

    @MainActor
    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        Fusion.show("find")
        #endif
        return .result()
    }
}

struct TalkInFusion: AppIntent {
    static let title: LocalizedStringResource = "Talk with Fusion"
    static let openAppWhenRun: Bool = true

    @MainActor
    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        Fusion.show("talk")
        #endif
        return .result()
    }
}

struct OpenTodosInFusion: AppIntent {
    static let title: LocalizedStringResource = "Open Fusion's to-dos"
    static let openAppWhenRun: Bool = true

    @MainActor
    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        Fusion.show("todos")
        #endif
        return .result()
    }
}

/// The circle beside a to-do in the widget. A LiveActivityIntent runs in the app, with nothing on the screen.
struct TickInFusion: LiveActivityIntent {
    static let title: LocalizedStringResource = "Tick off a to-do"
    static let isDiscoverable: Bool = false
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "To-do")
    var id: Int

    init() {}
    init(id: Int) { self.id = id }

    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        _ = try await Fusion.ask(.tick(id, yes: true)).orTrouble()
        #endif
        return .result()
    }
}
