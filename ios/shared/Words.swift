// A question to Fusion and its answer, as rust/phone/src/quick.rs reads and writes them. Shared by the iPhone app and
// the Apple Watch app; each has its own `Fusion` that carries them: Bridge.swift calls Rust, Phone.swift the iPhone.
import Foundation

struct Question: Encodable, Sendable {
    var `do`: String
    var words: String?
    var most: Int?
    var text: String?
    var id: Int?
    var yes: Bool?
    var home: String?
    var kind: String?
    var name: String?

    static func ask(_ words: String) -> Question { Question(do: "ask", words: words) }
    static func search(_ words: String, most: Int) -> Question { Question(do: "search", words: words, most: most) }
    static func note(_ text: String) -> Question { Question(do: "note", text: text) }
    static func decide(_ id: Int, yes: Bool) -> Question { Question(do: "decide", id: id, yes: yes) }
    static func todo(_ text: String, home: String) -> Question { Question(do: "todo", text: text, home: home) }
    static func home(_ kind: String, _ name: String) -> Question { Question(do: "home", kind: kind, name: name) }
    static func tick(_ id: Int, yes: Bool) -> Question { Question(do: "tick", id: id, yes: yes) }
    static let play = Question(do: "play")
    static func answer(_ id: String, _ kind: String) -> Question { Question(do: "answer", kind: kind, name: id) }
    static let unsay = Question(do: "unsay")
    static let todos = Question(do: "todos")
    static let waiting = Question(do: "waiting")
    static let catchUp = Question(do: "catch_up")
    static let copied = Question(do: "copied")
}

struct Thing: Decodable, Sendable, Hashable, Identifiable {
    var id: String
    var title: String
    var detail: String
    var text: String
    var link: String
    var decide: Bool
    /// A small JPEG in base 64, for what's asked about.
    var picture: String?
}

struct Said: Decodable, Sendable {
    var ok: Bool
    /// For speaking, or a small screen.
    var say: String
    /// All of it, for a shortcut.
    var text: String
    var things: [Thing]
    /// Added, and waiting on this device.
    var kept: Bool

    static func no(_ why: String) -> Said { Said(ok: false, say: why, text: "", things: [], kept: false) }
}

/// Why something didn't work, in Fusion's own words: Siri says it, Shortcuts shows it.
struct Trouble: Error, CustomLocalizedStringResourceConvertible {
    var why: String
    var localizedStringResource: LocalizedStringResource { "\(why)" }
}

extension Said {
    /// Itself, or its reason thrown.
    func orTrouble() throws -> Said {
        if ok { return self }
        throw Trouble(why: say)
    }
}
