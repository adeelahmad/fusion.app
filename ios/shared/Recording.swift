// A recording that goes on, as the lock screen, the Dynamic Island, a widget and Control Centre show it and start or
// stop it (ADR-157). In the app and in its widgets; iOS runs these actions in the app itself, which has the microphone
// (ios/src/sound.rs).
//
// The actions' names are what people's shortcuts keep: never rename one.
import ActivityKit
import AppIntents
import Foundation

struct Recording: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        /// False while it's paused, or stopped by a call.
        var going: Bool
        /// How long it was at `then`, in seconds.
        var length: Double
        var then: Date

        /// The moment a clock that counts up from it shows the length.
        var since: Date { then.addingTimeInterval(-length) }
    }

    /// sound, camera or screen.
    var how: String
}

/// Records with no screen: the phone may be locked. iOS shows that it goes on for as long as it does.
@available(iOS 18.0, *)
struct StartRecording: AudioRecordingIntent {
    static let title: LocalizedStringResource = "Start recording sound"
    static let description = IntentDescription(
        "Records with the microphone, also with your device locked. It shows on the lock screen until you stop it, and goes to your own computer. Tell everyone you're recording, and make sure they agree.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .alwaysAllowed

    @MainActor
    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        guard ActivityAuthorizationInfo().areActivitiesEnabled else {
            throw Trouble(
                why: "Fusion records from the lock screen only when it can show that it does. In Settings › Apps › Fusion, turn on Live Activities.")
        }
        try Fusion.sound("begin")
        #endif
        return .result()
    }
}

struct PauseRecording: LiveActivityIntent {
    static let title: LocalizedStringResource = "Pause or continue recording"
    static let description = IntentDescription("Pauses Fusion's recording, or goes on with it.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .alwaysAllowed

    @MainActor
    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        try Fusion.sound("pause")
        #endif
        return .result()
    }
}

struct StopRecording: LiveActivityIntent {
    static let title: LocalizedStringResource = "Stop recording"
    static let description = IntentDescription("Stops Fusion's recording and sends it to your own computer.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .alwaysAllowed

    @MainActor
    func perform() async throws -> some IntentResult {
        #if !FUSION_WIDGETS
        try Fusion.sound("stop")
        #endif
        return .result()
    }
}
