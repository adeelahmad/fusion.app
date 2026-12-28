// Fusion on the Apple Watch: every question goes to the iPhone app (ios/src/watch.rs), which wakes up to answer it. Notes
// and recordings made out of reach wait here as files; watchOS takes them across when it can.
import Foundation
import WatchConnectivity

enum Fusion {
    static func ask(_ question: Question) async -> Said {
        await Phone.shared.ask(question)
    }

    @MainActor
    static func record() {
        Shown.shared.path = [.record(start: true)]
    }
}

final class Phone: NSObject, WCSessionDelegate, @unchecked Sendable {
    static let shared = Phone()
    static let away = "Your iPhone is out of reach. Bring it closer, or turn on Bluetooth on it."

    private let session = WCSession.default
    /// What waits to go to the iPhone. A file leaves it once it's there.
    private let waiting = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("waiting")

    func start() {
        guard session.delegate == nil else { return }
        session.delegate = self
        session.activate()
    }

    func ask(_ question: Question) async -> Said {
        start()
        // (as the app opens, or Siri opens it, the iPhone takes a moment to be found)
        for _ in 0..<20 where !session.isReachable {
            try? await Task.sleep(for: .milliseconds(150))
        }
        guard session.isReachable, let data = try? JSONEncoder().encode(question) else {
            return keep(question) ?? .no(Self.away)
        }
        let said: Said? = await withCheckedContinuation { done in
            session.sendMessageData(data) { answer in
                done.resume(returning: (try? JSONDecoder().decode(Said.self, from: answer))
                    ?? .no("Update Fusion on your iPhone and Apple Watch: they don't match."))
            } errorHandler: { _ in
                done.resume(returning: nil)
            }
        }
        // (what's added isn't sent again from here: the iPhone may have it, and only its answer was lost)
        return said ?? .no("Your iPhone didn't answer. Try again.")
    }

    /// What's added out of reach waits here as a file: a note as its text, the rest as rust/phone/src/outbox.rs's `New`.
    /// Nil: this isn't something to add.
    private func keep(_ q: Question) -> Said? {
        let text: String, data: Data, ending: String
        switch q.do {
        case "note":
            text = q.text ?? ""
            data = Data(text.utf8)
            ending = ".txt"
        case "todo", "home":
            text = q.text ?? q.name ?? ""
            let new = ["what": q.kind ?? "todo", "text": text, "home": q.home ?? ""]
            guard let d = try? JSONEncoder().encode(new) else { return nil }
            data = d
            ending = ".fusion-add"
        default: return nil
        }
        let first = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? "Note"
        let name = String(first.map { "/\\:*?\"<>|~".contains($0) ? " " : $0 }.prefix(60))
            .trimmingCharacters(in: CharacterSet(charactersIn: ". "))
        do {
            let at = try place((name.isEmpty ? "Note" : name) + ending)
            try data.write(to: at)
            send(at)
        } catch {
            return .no("There's no room for this on your Apple Watch.")
        }
        let say = "Kept for now. It goes to Fusion once your iPhone is near."
        return Said(ok: true, say: say, text: say, things: [], kept: true)
    }

    /// Where a new file goes, in a folder of its own so two may have one name.
    func place(_ name: String) throws -> URL {
        let folder = waiting.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appendingPathComponent(name)
    }

    func send(_ file: URL) {
        start()
        guard session.activationState == .activated else { return } // sent as it's activated
        session.transferFile(file, metadata: about(file))
    }

    /// When it began, which a recording's file doesn't say itself (ios/src/watch.rs reads this).
    private func about(_ file: URL) -> [String: Any]? {
        let made = try? FileManager.default.attributesOfItem(atPath: file.path)[.creationDate] as? Date
        return made.map { ["began": $0.timeIntervalSince1970] }
    }

    /// How many recordings and notes haven't reached the iPhone.
    var left: Int { files().count }

    private func files() -> [URL] {
        let folders = (try? FileManager.default.contentsOfDirectory(at: waiting, includingPropertiesForKeys: nil)) ?? []
        return folders.flatMap {
            (try? FileManager.default.contentsOfDirectory(at: $0, includingPropertiesForKeys: nil)) ?? []
        }
    }

    func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: Error?) {
        guard state == .activated else { return }
        // what an earlier run left: all that watchOS isn't sending already. Not the one being recorded now
        let going = Set(session.outstandingFileTransfers.map { $0.file.fileURL.lastPathComponent
            + $0.file.fileURL.deletingLastPathComponent().lastPathComponent })
        for f in files() where f != Recorder.now {
            if !going.contains(f.lastPathComponent + f.deletingLastPathComponent().lastPathComponent) {
                session.transferFile(f, metadata: about(f))
            }
        }
    }

    func session(_ session: WCSession, didFinish transfer: WCSessionFileTransfer, error: Error?) {
        // (one that failed stays, and goes again the next time the app opens)
        guard error == nil else { return }
        try? FileManager.default.removeItem(at: transfer.file.fileURL.deletingLastPathComponent())
        Task { @MainActor in Shown.shared.left = self.left }
    }
}
