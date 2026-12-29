// What there is to do, what waits for a yes or no, and buttons that open Fusion (ADR-187): on the Home Screen, the lock
// screen, the Mac's desktop when it shows the iPhone's widgets, Control Centre and the Action button. The app leaves the
// lines in the folder it shares with this (rust/phone/src/outside.rs, `Glance`); nothing here asks the network.
//
// A widget's kind is what a placed one keeps: never rename it.
import AppIntents
import SwiftUI
import WidgetKit

struct Glance: Decodable {
    struct Line: Decodable, Identifiable {
        var id: String
        var title: String
        var detail: String
    }

    var at: Double
    var todos: [Line]
    var todos_all: Int
    var waiting: [Line]
    var waiting_say: String
    var change: Bool

    /// Nil: the app hasn't been paired, or not opened since.
    static func now() -> Glance? {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "FusionAppGroup") as? String,
              let at = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group),
              let read = try? Data(contentsOf: at.appendingPathComponent("glance.json"))
        else { return nil }
        return try? JSONDecoder().decode(Glance.self, from: read)
    }

    static let sample = Glance(
        at: 0,
        todos: [
            Line(id: "1", title: "Call John", detail: "due today"),
            Line(id: "2", title: "Send Foo the plan", detail: ""),
        ],
        todos_all: 2, waiting: [Line(id: "1", title: "Send the email to Bar", detail: "")],
        waiting_say: "One thing waits for you.", change: true)
}

struct Seen: TimelineEntry {
    var date = Date.now
    var glance: Glance?
}

private struct Look: TimelineProvider {
    func placeholder(in context: Context) -> Seen { Seen(glance: .sample) }
    func getSnapshot(in context: Context, completion: @escaping (Seen) -> Void) {
        completion(Seen(glance: context.isPreview ? .sample : .now()))
    }
    // (the app says when there's something new)
    func getTimeline(in context: Context, completion: @escaping (Timeline<Seen>) -> Void) {
        completion(Timeline(entries: [Seen(glance: .now())], policy: .never))
    }
}

private func opens(_ screen: String) -> URL? { URL(string: "fusion://x-callback-url/open?screen=\(screen)") }

private struct Unpaired: View {
    var body: some View {
        Text("Open Fusion to pair this device with your computer.")
            .font(.footnote).foregroundStyle(.secondary)
    }
}

struct TodosWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "todos", provider: Look()) { TodosView(glance: $0.glance) }
            .configurationDisplayName("To-dos")
            .description("What there is to do in Fusion. Tap a circle to tick one off.")
            .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryRectangular, .accessoryCircular, .accessoryInline])
    }
}

private struct TodosView: View {
    @Environment(\.widgetFamily) private var family
    var glance: Glance?

    private var most: Int {
        switch family {
        case .systemLarge: 8
        case .accessoryRectangular: 2
        default: 3
        }
    }

    var body: some View {
        Group {
            if let glance {
                switch family {
                case .accessoryInline:
                    Label("^[\(glance.todos_all) to-do](inflect: true)", systemImage: "checklist")
                case .accessoryCircular:
                    ZStack {
                        AccessoryWidgetBackground()
                        VStack(spacing: 0) {
                            Image(systemName: "checklist").font(.caption)
                            Text("\(glance.todos_all)").font(.title3.bold())
                        }
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("^[\(glance.todos_all) to-do](inflect: true)")
                default: lines(glance)
                }
            } else {
                Unpaired()
            }
        }
        .widgetURL(opens("todos"))
        .containerBackground(.background, for: .widget)
    }

    private func lines(_ glance: Glance) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if family != .accessoryRectangular {
                HStack {
                    Text("To-dos").font(.headline)
                    Spacer()
                    Text("\(glance.todos_all)").font(.headline).foregroundStyle(.secondary)
                }
            }
            if glance.todos.isEmpty {
                Text("Nothing to do.").foregroundStyle(.secondary)
            }
            ForEach(glance.todos.prefix(most)) { line in
                HStack(alignment: .firstTextBaseline) {
                    if glance.change, family != .accessoryRectangular, let id = Int(line.id) {
                        Button(intent: TickInFusion(id: id)) { Image(systemName: "circle") }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Tick off \(line.title)")
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        Text(line.title).font(.subheadline).lineLimit(1)
                        if !line.detail.isEmpty, family == .systemMedium || family == .systemLarge {
                            Text(line.detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                    .privacySensitive()
                }
            }
            if family != .accessoryRectangular { Spacer(minLength: 0) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct WaitingWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "waiting", provider: Look()) { WaitingView(glance: $0.glance) }
            .configurationDisplayName("To review")
            .description("What waits for your yes or no.")
            .supportedFamilies([.systemSmall, .systemMedium, .accessoryRectangular])
    }
}

private struct WaitingView: View {
    @Environment(\.widgetFamily) private var family
    var glance: Glance?

    var body: some View {
        Group {
            if let glance {
                VStack(alignment: .leading, spacing: 4) {
                    Label("To review", systemImage: "tray").font(.headline)
                    if glance.waiting.isEmpty {
                        Text(glance.waiting_say).font(.subheadline).foregroundStyle(.secondary)
                    }
                    ForEach(glance.waiting.prefix(family == .accessoryRectangular ? 1 : 3)) { line in
                        Text(line.title).font(.subheadline).lineLimit(family == .systemSmall ? 2 : 1).privacySensitive()
                    }
                    if family != .accessoryRectangular { Spacer(minLength: 0) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                Unpaired()
            }
        }
        .widgetURL(opens("review"))
        .containerBackground(.background, for: .widget)
    }
}

struct AskWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "ask", provider: Look()) { _ in AskView() }
            .configurationDisplayName("Ask")
            .description("Opens Fusion to search, ask or talk.")
            .supportedFamilies([.systemSmall, .systemMedium, .accessoryCircular])
    }
}

private struct AskView: View {
    @Environment(\.widgetFamily) private var family

    var body: some View {
        Group {
            switch family {
            case .accessoryCircular:
                Button(intent: OpenAskInFusion()) {
                    ZStack {
                        AccessoryWidgetBackground()
                        Image(systemName: "magnifyingglass").font(.title2)
                    }
                }
                .accessibilityLabel("Search or ask Fusion")
            case .systemMedium:
                HStack(spacing: 12) {
                    big(OpenAskInFusion(), "Ask", "magnifyingglass")
                    big(TalkInFusion(), "Talk", "waveform")
                    big(OpenTodosInFusion(), "To-dos", "checklist")
                }
            default:
                big(OpenAskInFusion(), "Search or ask", "magnifyingglass")
            }
        }
        .buttonStyle(.plain)
        .containerBackground(.background, for: .widget)
    }

    private func big(_ does: some AppIntent, _ says: LocalizedStringKey, _ image: String) -> some View {
        Button(intent: does) {
            VStack(spacing: 8) {
                Image(systemName: image).font(.largeTitle).foregroundStyle(.tint)
                Text(says).font(.headline)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

@available(iOS 18.0, *)
struct AskControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "ask-control") {
            ControlWidgetButton(action: OpenAskInFusion()) { Label("Ask Fusion", systemImage: "magnifyingglass") }
        }
        .displayName("Ask Fusion")
        .description("Opens Fusion to search or ask.")
    }
}

@available(iOS 18.0, *)
struct TalkControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "talk-control") {
            ControlWidgetButton(action: TalkInFusion()) { Label("Talk", systemImage: "waveform") }
        }
        .displayName("Talk with Fusion")
        .description("Opens Fusion and listens.")
    }
}

@available(iOS 18.0, *)
struct TodosControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "todos-control") {
            ControlWidgetButton(action: OpenTodosInFusion()) { Label("To-dos", systemImage: "checklist") }
        }
        .displayName("Fusion's to-dos")
        .description("Opens what there is to do.")
    }
}
