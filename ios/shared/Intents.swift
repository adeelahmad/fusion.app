// What Siri, Shortcuts, Spotlight and the Action button can do with Fusion (ADR-149). Apple reads these from Swift
// source as the app is built, so they can't be Rust; each only carries a question to `Fusion.ask`.
//
// A type's name and its parameters' names are what people's shortcuts keep: never rename one.
// Every one needs an unlocked device: an answer can hold anything in the owner's library.
import AppIntents
import Foundation

private func dialog(_ said: Said) -> IntentDialog { "\(said.say)" }

struct AskFusion: AppIntent {
    static let title: LocalizedStringResource = "Ask Fusion"
    static let description = IntentDescription(
        "Answers a question from your own recordings, documents, email and notes, on your own computer.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    @Parameter(title: "Question", requestValueDialog: "What do you want to know?")
    var question: String

    static var parameterSummary: some ParameterSummary { Summary("Ask Fusion \(\.$question)") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.ask(question)).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct SearchFusion: AppIntent {
    static let title: LocalizedStringResource = "Search Fusion"
    static let description = IntentDescription(
        "Finds recordings, documents, pictures and people in your library. Gives a list a shortcut can go through.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    @Parameter(title: "Words", requestValueDialog: "What should Fusion look for?")
    var words: String

    @Parameter(title: "Most results", default: 5, inclusiveRange: (1, 50))
    var most: Int

    static var parameterSummary: some ParameterSummary {
        Summary("Search Fusion for \(\.$words)") { \.$most }
    }

    func perform() async throws -> some IntentResult & ReturnsValue<[FusionResult]> & ProvidesDialog {
        let said = try await Fusion.ask(.search(words, most: most)).orTrouble()
        return .result(value: said.things.map(FusionResult.init), dialog: dialog(said))
    }
}

struct AddNoteToFusion: AppIntent {
    static let title: LocalizedStringResource = "Add a note to Fusion"
    static let description = IntentDescription(
        "Keeps text in your library. With your computer away it waits on this device, and is sent later.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    @Parameter(title: "Text", inputOptions: String.IntentInputOptions(multiline: true), requestValueDialog: "What's the note?")
    var text: String

    static var parameterSummary: some ParameterSummary { Summary("Add \(\.$text) to Fusion") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.note(text)).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct AddTodoToFusion: AppIntent {
    static let title: LocalizedStringResource = "Add a to-do to Fusion"
    static let description = IntentDescription(
        "Adds something to do, in one of your projects or areas if you name it. With your computer away it waits on this device, and is sent later.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    @Parameter(title: "To-do", requestValueDialog: "What is there to do?")
    var text: String

    @Parameter(title: "Project or area")
    var home: String?

    static var parameterSummary: some ParameterSummary { Summary("Add \(\.$text) to my to-dos in \(\.$home)") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.todo(text, home: home ?? "")).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct AddProjectToFusion: AppIntent {
    static let title: LocalizedStringResource = "Add a project to Fusion"
    static let description = IntentDescription("Makes a project in Fusion, for its to-dos, recordings and files.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    @Parameter(title: "Name", requestValueDialog: "What's the project called?")
    var name: String

    static var parameterSummary: some ParameterSummary { Summary("Add the project \(\.$name) to Fusion") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.home("project", name)).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct AddAreaToFusion: AppIntent {
    static let title: LocalizedStringResource = "Add an area to Fusion"
    static let description = IntentDescription(
        "Makes an area in Fusion: a part of your life or work with no end, for its to-dos, recordings and files.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    @Parameter(title: "Name", requestValueDialog: "What's the area called?")
    var name: String

    static var parameterSummary: some ParameterSummary { Summary("Add the area \(\.$name) to Fusion") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.home("area", name)).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct TodosInFusion: AppIntent {
    static let title: LocalizedStringResource = "What's on my list in Fusion"
    static let description = IntentDescription("Says what there is to do, the soonest due first.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.todos).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct RecordInFusion: AppIntent {
    static let title: LocalizedStringResource = "Record in Fusion"
    static let description = IntentDescription("Opens Fusion and starts recording. The recording goes to your own computer.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    static let openAppWhenRun: Bool = true

    @MainActor
    func perform() async throws -> some IntentResult {
        Fusion.record()
        return .result()
    }
}

struct WaitingInFusion: AppIntent {
    static let title: LocalizedStringResource = "What's waiting in Fusion"
    static let description = IntentDescription("Says what waits for your yes or no, and how many faces have no name yet.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.waiting).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct CatchUpInFusion: AppIntent {
    static let title: LocalizedStringResource = "Catch up with people"
    static let description = IntentDescription(
        "Says what you told people you'd do, what to ask them, and who it's been a while with.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    #if os(watchOS)
    static let openAppWhenRun: Bool = true
    #endif

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.catchUp).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

#if os(iOS) || os(macOS)
struct AddFilesToFusion: AppIntent {
    static let title: LocalizedStringResource = "Add files to Fusion"
    static let description = IntentDescription("Keeps recordings, pictures, videos and documents in your library.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(
        title: "Files", supportedTypeIdentifiers: ["public.item"], requestValueDialog: "Which files?",
        inputConnectionBehavior: .connectToPreviousIntentResult)
    var files: [IntentFile]

    static var parameterSummary: some ParameterSummary { Summary("Add \(\.$files) to Fusion") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        // (a file made by the action before may be only in memory, and one from another app opens only while it's asked)
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var opened: [URL] = []
        defer {
            opened.forEach { $0.stopAccessingSecurityScopedResource() }
            try? FileManager.default.removeItem(at: folder)
        }
        var given: [Fusion.File] = []
        for (n, file) in files.enumerated() {
            if let url = file.fileURL {
                if url.startAccessingSecurityScopedResource() { opened.append(url) }
                given.append(.init(at: url.path, name: file.filename))
            } else {
                let at = folder.appendingPathComponent("\(n)")
                try file.data.write(to: at)
                given.append(.init(at: at.path, name: file.filename))
            }
        }
        let said = try await Fusion.add(files: given).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct AddPageToFusion: AppIntent {
    static let title: LocalizedStringResource = "Add a web page to Fusion"
    static let description = IntentDescription("Keeps a web page's text in your library.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "Address", requestValueDialog: "Which page?")
    var address: URL

    static var parameterSummary: some ParameterSummary { Summary("Add the page \(\.$address) to Fusion") }

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.add(page: address).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct CopiedInFusion: AppIntent {
    static let title: LocalizedStringResource = "Get what I copied on my computer"
    static let description = IntentDescription(
        "Gives the newest text of your computer's clipboard history. Turn on Clipboard history for this device in Fusion first.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let said = try await Fusion.ask(.copied).orTrouble()
        return .result(value: said.text, dialog: dialog(said))
    }
}

struct OpenFusionResult: AppIntent {
    static let title: LocalizedStringResource = "Open in Fusion"
    static let description = IntentDescription("Opens a search result's page in Fusion.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication
    static let openAppWhenRun: Bool = true

    @Parameter(title: "Result", inputConnectionBehavior: .connectToPreviousIntentResult)
    var result: FusionResult

    static var parameterSummary: some ParameterSummary { Summary("Open \(\.$result) in Fusion") }

    @MainActor
    func perform() async throws -> some IntentResult {
        Fusion.show(result.link?.absoluteString)
        return .result()
    }
}

#endif

#if os(iOS)
/// Siri's own "search Fusion for …": the results page in the app.
@available(iOS 18.0, *)
@AppIntent(schema: .system.search)
struct ShowFusionResults: ShowInAppSearchResultsIntent {
    static let searchScopes: [StringSearchScope] = [.general]
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    var criteria: StringSearchCriteria

    @MainActor
    func perform() async throws -> some IntentResult {
        var link = URLComponents(string: "fusion://x-callback-url/search")
        link?.queryItems = [URLQueryItem(name: "q", value: criteria.term)]
        // (URLComponents leaves a + as it is; Fusion reads it as a space)
        let text = link?.string?.replacingOccurrences(of: "+", with: "%2B")
        if let text { Fusion.show(text) }
        return .result()
    }
}
#endif

/// One search result, with parts a shortcut can pick.
struct FusionResult: TransientAppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Fusion result"

    @Property(title: "Name") var name: String
    @Property(title: "Kind") var kind: String
    @Property(title: "Text") var text: String
    /// Opens it in Fusion, on this device.
    @Property(title: "Link") var link: URL?

    init() {
        name = ""
        kind = ""
        text = ""
        link = nil
    }

    init(_ t: Thing) {
        self.init()
        name = t.title
        kind = t.detail
        text = t.text
        link = URL(string: t.link)
    }

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(text.isEmpty ? kind : text)")
    }
}

/// What works with no setting up: said to Siri, or found in Spotlight and Shortcuts. Apple allows ten, and wants the
/// app's name in each phrase. A question's own words can't be in the phrase: Siri asks for them.
struct FusionShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: AskFusion(),
            phrases: ["Ask \(.applicationName)", "Ask \(.applicationName) something", "Ask \(.applicationName) a question"],
            shortTitle: "Ask", systemImageName: "questionmark.bubble")
        AppShortcut(
            intent: SearchFusion(),
            phrases: ["Search \(.applicationName)", "Find something in \(.applicationName)", "Look in \(.applicationName)"],
            shortTitle: "Search", systemImageName: "magnifyingglass")
        AppShortcut(
            intent: AddNoteToFusion(),
            phrases: ["Add to \(.applicationName)", "Add a note to \(.applicationName)", "Tell \(.applicationName) something",
                "Remember this in \(.applicationName)"],
            shortTitle: "Add a note", systemImageName: "square.and.pencil")
        AppShortcut(
            intent: AddTodoToFusion(),
            phrases: ["Add a to-do to \(.applicationName)", "Add to my \(.applicationName) list",
                "Add this to my \(.applicationName) list", "New task in \(.applicationName)"],
            shortTitle: "Add a to-do", systemImageName: "checklist")
        AppShortcut(
            intent: TodosInFusion(),
            phrases: ["What's on my \(.applicationName) list", "What do I have to do in \(.applicationName)",
                "My \(.applicationName) to-dos"],
            shortTitle: "To-dos", systemImageName: "list.bullet")
        AppShortcut(
            intent: AddProjectToFusion(),
            phrases: ["Add a project to \(.applicationName)", "New project in \(.applicationName)"],
            shortTitle: "Add a project", systemImageName: "folder.badge.plus")
        AppShortcut(
            intent: RecordInFusion(),
            phrases: ["Record in \(.applicationName)", "Record with \(.applicationName)", "Start a \(.applicationName) recording"],
            shortTitle: "Record", systemImageName: "mic")
        AppShortcut(
            intent: WaitingInFusion(),
            phrases: ["What's waiting in \(.applicationName)", "What needs me in \(.applicationName)"],
            shortTitle: "What's waiting", systemImageName: "tray")
        AppShortcut(
            intent: CatchUpInFusion(),
            phrases: ["Catch me up in \(.applicationName)", "Catch up with \(.applicationName)",
                "Who should I call in \(.applicationName)"],
            shortTitle: "Catch up", systemImageName: "person.2.wave.2")
    }
}
