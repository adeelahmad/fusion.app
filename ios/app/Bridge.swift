// Fusion on the iPhone and iPad: the questions go to Rust (Fusion.h). Rust waits for the network, so each call has a
// thread of its own.
import Foundation

enum Fusion {
    static func ask(_ question: Question) async -> Said {
        guard let json = try? JSONEncoder().encode(question) else { return .no("Fusion couldn't read this.") }
        return await answer { fusion_quick(String(decoding: json, as: UTF8.self)) }
    }

    struct File: Encodable {
        var at: String
        var name: String
    }

    static func add(files: [File]) async -> Said {
        guard let json = try? JSONEncoder().encode(files) else { return .no("Fusion couldn't read these files.") }
        return await answer { fusion_add(String(decoding: json, as: UTF8.self)) }
    }

    static func add(page: URL) async -> Said {
        await answer { fusion_add_page(page.absoluteString) }
    }

    static func show(_ link: String?) {
        fusion_show(link)
    }

    static func record() {
        fusion_show(nil)
    }

    /// `begin`, `pause` or `stop`; throws Fusion's own words when it can't.
    @MainActor
    static func sound(_ what: String) throws {
        guard let why = fusion_sound(what) else { return }
        defer { fusion_free(why) }
        throw Trouble(why: String(cString: why))
    }

    private static func answer(_ call: @escaping @Sendable () -> UnsafeMutablePointer<CChar>) async -> Said {
        await withCheckedContinuation { done in
            DispatchQueue.global(qos: .userInitiated).async {
                let said = call()
                defer { fusion_free(said) }
                let read = try? JSONDecoder().decode(Said.self, from: Data(bytes: said, count: strlen(said)))
                done.resume(returning: read ?? .no("Fusion couldn't read the answer."))
            }
        }
    }
}
