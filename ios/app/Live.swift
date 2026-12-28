// The recording on the lock screen and in the Dynamic Island. Rust says how it stands (ios/src/sound.rs, `live`), by
// this class's name: ActivityKit has only Swift.
import ActivityKit
import Foundation

@objc(FusionLive)
final class FusionLive: NSObject {
    /// This run's own: one left from before is on its way out.
    @MainActor private static var shown: Activity<Recording>?

    @MainActor @objc(show:at:going:)
    static func show(_ how: String, at length: Double, going: Bool) {
        let now = ActivityContent(
            state: Recording.ContentState(going: going, length: length, then: .now), staleDate: nil)
        if let shown, shown.activityState == .active {
            Task { await shown.update(now) }
        } else {
            // (refused when the person turned Live Activities off: the app shows the recording all the same)
            shown = try? Activity.request(attributes: Recording(how: how), content: now)
        }
    }

    /// Nothing is recorded any more, or the app just started and one is left from before.
    @MainActor @objc(over)
    static func over() {
        shown = nil
        let all = Activity<Recording>.activities
        Task {
            for shown in all { await shown.end(nil, dismissalPolicy: .immediate) }
        }
    }
}
