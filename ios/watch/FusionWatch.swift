// Fusion on the Apple Watch (ADR-149): ask, record, add, tick off to-dos, answer what waits, catch up. SwiftUI, since a Watch app's
// screens can be nothing else; what it asks and how it's answered is rust/phone/src/quick.rs, on the iPhone.
import AVFoundation
import SwiftUI
import UIKit

enum Place: Hashable {
    case ask, add, todos, waiting, catchUp, play
    case record(start: Bool)

    /// From a button on the Watch face. Record starts at once: that's what it was tapped for.
    init?(of url: URL) {
        switch url.host() {
        case "ask": self = .ask
        case "add": self = .add
        case "todos": self = .todos
        case "record": self = .record(start: true)
        default: return nil
        }
    }
}

@MainActor
final class Shown: ObservableObject {
    static let shared = Shown()
    @Published var path: [Place] = []
    @Published var left = Phone.shared.left
}

/// What `rust/tools/watch_screens.py` starts the app with, so each screen can be tried and photographed without a hand on
/// it: a word is there once. Only in the simulator; on a Watch there's never one.
@MainActor
enum Tried {
    #if targetEnvironment(simulator)
    private static var given = ProcessInfo.processInfo.environment

    static func take(_ word: String) -> String? { given.removeValue(forKey: "FUSION_" + word) }
    #else
    static func take(_ word: String) -> String? { nil }
    #endif

    static func place() -> Place? {
        switch take("OPEN") {
        case "ask": .ask
        case "add": .add
        case "todos": .todos
        case "waiting": .waiting
        case "catch-up": .catchUp
        case "play": .play
        case "record": .record(start: false)
        default: nil
        }
    }
}

@main
struct FusionWatch: App {
    @ObservedObject private var shown = Shown.shared

    init() {
        Phone.shared.start()
        if let place = Tried.place() { Shown.shared.path = [place] }
    }

    var body: some Scene {
        WindowGroup {
            NavigationStack(path: $shown.path) {
                Home().navigationDestination(for: Place.self) { place in
                    switch place {
                    case .ask: Ask()
                    case .add: Add()
                    case .todos: Todos()
                    case .record(let start): Record(start: start)
                    case .waiting: Waiting()
                    case .catchUp: CatchUp()
                    case .play: Play()
                    }
                }
            }
            // (the Watch face's buttons, watch/widgets/Face.swift)
            .onOpenURL { url in
                if let place = Place(of: url) { shown.path = [place] }
            }
            .tint(Color(red: 0.36, green: 0.51, blue: 1)) // #5B82FF, the style guide's accent in the dark
        }
    }
}

struct Home: View {
    @ObservedObject private var shown = Shown.shared

    var body: some View {
        List {
            NavigationLink(value: Place.ask) { Label("Ask", systemImage: "questionmark.bubble") }
            NavigationLink(value: Place.record(start: false)) { Label("Record", systemImage: "mic") }
            NavigationLink(value: Place.add) { Label("Add", systemImage: "plus") }
            NavigationLink(value: Place.todos) { Label("To-dos", systemImage: "checklist") }
            NavigationLink(value: Place.play) { Label("Swipe", systemImage: "hand.draw") }
            NavigationLink(value: Place.waiting) { Label("To review", systemImage: "tray") }
            NavigationLink(value: Place.catchUp) { Label("Catch up", systemImage: "person.2.wave.2") }
            if shown.left > 0 {
                Text("^[\(shown.left) file](inflect: true) waiting for your iPhone")
                    .font(.footnote).foregroundStyle(.secondary).listRowBackground(Color.clear)
            }
        }
        .navigationTitle("Fusion")
    }
}

/// What came of a question: on its way, an answer, or why not with a way to try again.
struct Answer<Content: View>: View {
    let question: Question
    @ViewBuilder let content: (Said) -> Content
    @State private var said: Said?
    @State private var turn = 0

    var body: some View {
        Group {
            if let said {
                if said.ok {
                    content(said)
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 12) {
                            Text(said.say)
                            Button("Try again") { self.said = nil; turn += 1 }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            } else {
                ProgressView("Asking your Fusion")
            }
        }
        .task(id: turn) { said = await Fusion.ask(question) }
    }
}

struct Things: View {
    let things: [Thing]

    var body: some View {
        ForEach(things) { t in
            VStack(alignment: .leading, spacing: 2) {
                Text(t.title).font(.headline)
                if !t.text.isEmpty { Text(t.text).font(.body) }
                if !t.detail.isEmpty { Text(t.detail).font(.footnote).foregroundStyle(.secondary) }
            }
            .accessibilityElement(children: .combine)
        }
    }
}

/// Says an answer aloud, on the Watch or the headphones it plays through.
@MainActor
final class Voice {
    static let shared = Voice()
    private let voice = AVSpeechSynthesizer()

    func say(_ text: String) {
        stop()
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .voicePrompt, options: .duckOthers)
        try? AVAudioSession.sharedInstance().setActive(true)
        voice.speak(AVSpeechUtterance(string: text))
    }

    func stop() {
        if voice.isSpeaking { voice.stopSpeaking(at: .immediate) }
    }
}

/// An answer, said aloud when the owner wants that.
struct Told: View {
    let said: Said
    @AppStorage("aloud") private var aloud = false

    var body: some View {
        Text(said.text.isEmpty ? said.say : said.text)
            .onAppear { if aloud { Voice.shared.say(said.say) } }
        Toggle("Say answers aloud", isOn: $aloud)
            .onChange(of: aloud) { _, on in
                if on { Voice.shared.say(said.say) } else { Voice.shared.stop() }
            }
    }
}

struct Ask: View {
    @State private var words = ""
    @State private var asked: String?

    var body: some View {
        List {
            TextField("Your question", text: $words).submitLabel(.send).onSubmit {
                let w = words.trimmingCharacters(in: .whitespacesAndNewlines)
                if !w.isEmpty { asked = w }
            }
            if let asked {
                Answer(question: .ask(asked)) { said in
                    Told(said: said)
                    if !said.things.isEmpty {
                        Section("From") { Things(things: said.things) }
                    }
                }
                .id(asked)
            }
        }
        .onAppear {
            guard let w = Tried.take("WORDS") else { return }
            words = w
            asked = w
        }
        .onDisappear { Voice.shared.stop() }
        .navigationTitle("Ask")
    }
}

/// A to-do, a note, a project or an area: said, written or scribbled.
struct Add: View {
    enum What: String, CaseIterable {
        case todo = "To-do", note = "Note", project = "Project", area = "Area"
    }

    @AppStorage("add") private var what = What.todo
    @State private var text = ""
    @State private var home = ""
    @State private var said: Said?
    @State private var sending = false

    private var question: Question {
        switch what {
        case .todo: .todo(text, home: home)
        case .note: .note(text)
        case .project: .home("project", text)
        case .area: .home("area", text)
        }
    }

    var body: some View {
        Form {
            Picker("Add a", selection: $what) {
                ForEach(What.allCases, id: \.self) { Text($0.rawValue) }
            }
            .pickerStyle(.navigationLink)
            TextField(what == .todo ? "What to do" : what == .note ? "Your note" : "Its name", text: $text, axis: .vertical)
            if what == .todo {
                TextField("Project or area", text: $home)
            }
            Button("Add") { add() }
            .buttonStyle(.borderedProminent)
            .disabled(sending || text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            if sending {
                ProgressView()
            } else if let said {
                Text(said.say)
            }
        }
        .navigationTitle("Add")
        .onAppear {
            if let w = Tried.take("WHAT").flatMap(What.init) { what = w }
            home = Tried.take("HOME") ?? home
            guard let w = Tried.take("WORDS") else { return }
            text = w
            if Tried.take("DO") != nil { add() }
        }
    }

    private func add() {
        sending = true
        Task {
            said = await Fusion.ask(question)
            if said?.ok == true { text = "" }
            sending = false
            Shown.shared.left = Phone.shared.left
        }
    }
}

struct Todos: View {
    @State private var turn = 0
    @State private var trouble: String?

    var body: some View {
        List {
            Answer(question: .todos) { said in
                if said.things.isEmpty { Text(said.say) }
                ForEach(said.things) { t in
                    if t.decide {
                        Button { tick(t) } label: {
                            HStack(alignment: .top) {
                                Image(systemName: "circle").accessibilityHidden(true)
                                Things(things: [t])
                            }
                        }
                        .accessibilityHint("Ticks it off")
                        .onAppear { if Tried.take("DO") != nil { tick(t) } }
                    } else {
                        Things(things: [t])
                    }
                }
            }
            .id(turn)
        }
        .navigationTitle("To-dos")
        .alert(trouble ?? "", isPresented: .constant(trouble != nil)) { Button("OK") { trouble = nil } }
    }

    private func tick(_ t: Thing) {
        guard let id = Int(t.id) else { return }
        Task {
            let said = await Fusion.ask(.tick(id, yes: true))
            if !said.ok { trouble = said.say }
            turn += 1
        }
    }
}

struct Record: View {
    let start: Bool
    @StateObject private var recorder = Recorder()
    @State private var kept = false

    var body: some View {
        ScrollView {
            VStack(spacing: 12) {
                if let since = recorder.since {
                    Text(since, style: .timer).font(.system(.title, design: .rounded)).monospacedDigit()
                    ProgressView(value: recorder.loud).tint(.red).accessibilityLabel("How loud it is")
                    Button("Stop and keep") { recorder.stop(keep: true); kept = true }.buttonStyle(.borderedProminent)
                    Button("Delete", role: .destructive) { recorder.stop(keep: false) }
                } else {
                    if let trouble = recorder.trouble {
                        Text(trouble)
                    } else if kept {
                        Text("Kept. It goes to your iPhone, then to Fusion.")
                    }
                    Button("Record") { kept = false; Task { await recorder.start() } }.buttonStyle(.borderedProminent)
                    Text("Tell everyone you're recording, and make sure they agree.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity)
        }
        .navigationTitle("Record")
        .navigationBarBackButtonHidden(recorder.since != nil)
        .task { if start { await recorder.start() } }
    }
}

struct Waiting: View {
    @State private var turn = 0
    @State private var trouble: String?
    /// The one being answered: it takes the iPhone some seconds, and is to be pressed once.
    @State private var sending: String?

    var body: some View {
        List {
            Answer(question: .waiting) { said in
                if said.things.isEmpty { Text(said.say) }
                ForEach(said.things) { t in
                    VStack(alignment: .leading, spacing: 8) {
                        Things(things: [t])
                        if t.decide {
                            if sending == t.id {
                                // (in the buttons' place: under them it's off a small Watch's screen)
                                HStack {
                                    ProgressView().frame(width: 24, height: 24)
                                    Text("Sending…")
                                }
                                .accessibilityElement(children: .combine)
                            } else {
                                // (under each other where "Approve" would break in two: a small Watch, or large text)
                                ViewThatFits(in: .horizontal) {
                                    HStack { choices(t) }
                                    VStack { choices(t) }
                                }
                                .disabled(sending != nil)
                                .onAppear { if let yes = Tried.take("DO") { decide(t, yes == "approve") } }
                            }
                        }
                    }
                }
            }
            .id(turn)
        }
        .navigationTitle("To review")
        .alert(trouble ?? "", isPresented: .constant(trouble != nil)) { Button("OK") { trouble = nil } }
    }

    @ViewBuilder
    private func choices(_ t: Thing) -> some View {
        Button { decide(t, true) } label: { Text("Approve").fixedSize() }.buttonStyle(.borderedProminent)
        Button { decide(t, false) } label: { Text("Reject").fixedSize() }.buttonStyle(.bordered)
    }

    private func decide(_ t: Thing, _ yes: Bool) {
        guard sending == nil, let id = Int(t.id) else { return }
        sending = t.id
        Task {
            let said = await Fusion.ask(.decide(id, yes: yes))
            if !said.ok { trouble = said.say }
            sending = nil
            turn += 1
        }
    }
}

/// The quickest of the games (ADR-224): something Fusion found, right or not. Swiped right for yes and left for no, or
/// the buttons under it. The next one comes by itself, and the last answer can be taken back.
struct Play: View {
    @State private var turn = 0
    @State private var trouble: String?
    @State private var sending = false
    @State private var answered = 0
    @State private var moved: CGFloat = 0

    var body: some View {
        ScrollView {
            Answer(question: .play) { said in
                if let t = said.things.first { card(t) } else { Text(said.say) }
            }
            .id(turn)
            if answered > 0 {
                Button("Undo") { send(.unsay, by: -1) }.buttonStyle(.bordered).disabled(sending)
            }
        }
        .navigationTitle(answered > 0 ? "\(answered) answered" : "Swipe")
        .alert(trouble ?? "", isPresented: .constant(trouble != nil)) { Button("OK") { trouble = nil } }
    }

    @ViewBuilder
    private func card(_ t: Thing) -> some View {
        VStack(spacing: 8) {
            VStack(spacing: 6) {
                if let p = t.picture, let d = Data(base64Encoded: p), let i = UIImage(data: d) {
                    Image(uiImage: i).resizable().scaledToFit().frame(maxHeight: 90)
                        .clipShape(RoundedRectangle(cornerRadius: 10)).accessibilityHidden(true)
                }
                Text(t.title).font(.headline).multilineTextAlignment(.center)
                if !t.text.isEmpty { Text(t.text).font(.footnote).foregroundStyle(.secondary).lineLimit(4) }
            }
            .frame(maxWidth: .infinity)
            .offset(x: moved)
            // (across only: down still scrolls)
            .gesture(DragGesture(minimumDistance: 20)
                .onChanged { g in if abs(g.translation.width) > abs(g.translation.height) { moved = g.translation.width } }
                .onEnded { g in
                    let far = abs(g.translation.width) > abs(g.translation.height) ? g.translation.width : 0
                    moved = 0
                    if abs(far) > 50 { send(.answer(t.id, far > 0 ? "yes" : "no")) }
                })
            HStack {
                Button("No") { send(.answer(t.id, "no")) }
                Button("Yes") { send(.answer(t.id, "yes")) }
            }
            .buttonStyle(.borderedProminent)
            Button("Not sure") { send(.answer(t.id, "unsure"), by: 0) }.buttonStyle(.bordered)
        }
        .disabled(sending)
        .onAppear { if let kind = Tried.take("DO") { send(.answer(t.id, kind)) } }
    }

    private func send(_ q: Question, by: Int = 1) {
        guard !sending else { return }
        sending = true
        Task {
            let said = await Fusion.ask(q)
            if said.ok { answered = max(0, answered + by) } else { trouble = said.say }
            sending = false
            turn += 1
        }
    }
}

struct CatchUp: View {
    var body: some View {
        List {
            Answer(question: .catchUp) { said in
                if said.things.isEmpty { Text(said.say) }
                Things(things: said.things)
            }
        }
        .navigationTitle("Catch up")
    }
}
