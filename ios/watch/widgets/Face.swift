// Fusion's buttons on the Watch face and in the Smart Stack (ADR-187): each opens the Watch app at one of its screens
// (`Place(of:)` in FusionWatch.swift). They show no data: this has none of its own.
//
// A widget's kind is what a Watch face keeps: never rename it.
import SwiftUI
import WidgetKit

@main
struct FusionWatchWidgets: WidgetBundle {
    var body: some Widget {
        AskFace()
        RecordFace()
        AddFace()
        TodosFace()
    }
}

private struct Once: TimelineEntry {
    var date = Date.now
}

private struct Always: TimelineProvider {
    func placeholder(in context: Context) -> Once { Once() }
    func getSnapshot(in context: Context, completion: @escaping (Once) -> Void) { completion(Once()) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<Once>) -> Void) {
        completion(Timeline(entries: [Once()], policy: .never))
    }
}

private struct Face: View {
    @Environment(\.widgetFamily) private var family
    var place: String
    var says: LocalizedStringKey
    var image: String

    var body: some View {
        Group {
            switch family {
            case .accessoryInline, .accessoryRectangular:
                Label(says, systemImage: image).font(.headline)
            case .accessoryCorner:
                Image(systemName: image).font(.title2).widgetLabel { Text(says) }
            default:
                ZStack {
                    AccessoryWidgetBackground()
                    Image(systemName: image).font(.title2)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(says))
        .widgetURL(URL(string: "fusion-watch://\(place)"))
        .containerBackground(.clear, for: .widget)
    }
}

private func face(_ place: String, _ says: LocalizedStringKey, _ image: String, _ about: LocalizedStringKey) -> some WidgetConfiguration {
    StaticConfiguration(kind: place, provider: Always()) { _ in Face(place: place, says: says, image: image) }
        .configurationDisplayName(says)
        .description(about)
        .supportedFamilies([.accessoryCircular, .accessoryCorner, .accessoryRectangular, .accessoryInline])
}

struct AskFace: Widget {
    var body: some WidgetConfiguration { face("ask", "Ask Fusion", "questionmark.bubble", "Ask Fusion a question.") }
}

struct RecordFace: Widget {
    var body: some WidgetConfiguration { face("record", "Record", "mic", "Starts recording in Fusion.") }
}

struct AddFace: Widget {
    var body: some WidgetConfiguration { face("add", "Add to Fusion", "plus", "Add a note or a to-do.") }
}

struct TodosFace: Widget {
    var body: some WidgetConfiguration { face("todos", "To-dos", "checklist", "What there is to do.") }
}
