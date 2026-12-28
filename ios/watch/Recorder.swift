// The Watch's recorder (ADR-157). It goes on with the wrist down. The file is AAC in ADTS frames, each of use without
// what comes after: when the battery dies, all but the last moment is there, and goes to the iPhone once this opens again.
import AVFoundation
import Foundation

@MainActor
final class Recorder: ObservableObject {
    /// The file being recorded, which mustn't be sent yet.
    nonisolated(unsafe) static var now: URL?

    @Published var since: Date?
    @Published var trouble: String?
    /// How loud it is now, from 0 to 1.
    @Published var loud = 0.0
    private var recorder: AVAudioRecorder?
    private var watching: Task<Void, Never>?
    private var call: NSObjectProtocol?
    /// Recording stops with this much room left, so what there is can be kept.
    private static let room = 50 * 1024 * 1024

    func start() async {
        guard recorder == nil else { return }
        trouble = nil
        guard await AVAudioApplication.requestRecordPermission() else {
            trouble = "Fusion can't hear. On your Apple Watch, open Settings › Privacy & Security › Microphone and turn on Fusion."
            return
        }
        guard Self.free > Self.room else {
            trouble = "There's no room left on your Apple Watch. Make some in Settings › General › Storage, then record again."
            return
        }
        do {
            let audio = AVAudioSession.sharedInstance()
            try audio.setCategory(.record)
            try audio.setActive(true)
            let name = DateFormatter()
            name.locale = Locale(identifier: "en_US_POSIX")
            // (a file's name has no colon)
            name.dateFormat = "yyyy-MM-dd HH.mm.ss"
            let at = try Phone.shared.place("Recording \(name.string(from: .now)).aac")
            let r = try AVAudioRecorder(url: at, settings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 44_100, AVNumberOfChannelsKey: 1,
                AVEncoderBitRateKey: 64_000,
            ])
            r.isMeteringEnabled = true
            guard r.record() else { throw Trouble(why: "The microphone didn't start. Another app may be using it.") }
            Self.now = at
            recorder = r
            since = .now
            look()
        } catch let t as Trouble {
            trouble = t.why
        } catch {
            trouble = "This can't be recorded now: \(error.localizedDescription)"
        }
    }

    private static var free: Int {
        let home = URL(fileURLWithPath: NSHomeDirectory())
        return (try? home.resourceValues(forKeys: [.volumeAvailableCapacityKey]))?.volumeAvailableCapacity ?? .max
    }

    /// While it records: how loud it is, and whether something ends it.
    private func look() {
        // (watchOS doesn't let a recording go on after a call: what there is of it is kept)
        call = NotificationCenter.default.addObserver(
            forName: AVAudioSession.interruptionNotification, object: nil, queue: .main
        ) { [weak self] n in
            guard n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt == AVAudioSession.InterruptionType.began.rawValue
            else { return }
            MainActor.assumeIsolated {
                self?.end("A call or another app stopped the recording. What it had is kept, and goes to Fusion.")
            }
        }
        watching = Task { [weak self] in
            var turn = 0
            while !Task.isCancelled {
                guard let self, let r = self.recorder else { return }
                r.updateMeters()
                self.loud = Double(max(0, min(1, (r.averagePower(forChannel: 0) + 50) / 50)))
                turn += 1
                if turn % 50 == 0, Self.free < Self.room {
                    return self.end("Your Apple Watch is full. The recording stopped, and what it had is kept.")
                }
                try? await Task.sleep(for: .milliseconds(200))
            }
        }
    }

    private func end(_ why: String) {
        guard recorder != nil else { return }
        stop(keep: true)
        trouble = why
    }

    /// Stop. Keep it: it goes to the iPhone, then to Fusion.
    func stop(keep: Bool) {
        guard let r = recorder else { return }
        r.stop()
        recorder = nil
        watching?.cancel()
        if let call { NotificationCenter.default.removeObserver(call) }
        call = nil
        since = nil
        Self.now = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        if keep {
            Phone.shared.send(r.url)
        } else {
            try? FileManager.default.removeItem(at: r.url.deletingLastPathComponent())
        }
        Shown.shared.left = Phone.shared.left
    }
}
