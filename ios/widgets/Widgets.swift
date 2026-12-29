// What Fusion puts on the lock screen, the Home Screen and in Control Centre (ADR-157): the recording that goes on, and
// a button that starts one. The button can be the Action button's too (Settings › Action Button › Controls).
import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

@main
struct FusionWidgets: WidgetBundle {
    var body: some Widget {
        GoingOn()
        TodosWidget()
        WaitingWidget()
        AskWidget()
        if #available(iOS 18.0, *) {
            RecordWidget()
            RecordControl()
            AskControl()
            TalkControl()
            TodosControl()
        }
    }
}

private func name(_ how: String) -> LocalizedStringKey {
    switch how {
    case "camera": "Filming"
    case "screen": "Recording your screen"
    default: "Recording sound"
    }
}

private struct Time: View {
    var state: Recording.ContentState

    var body: some View {
        Group {
            if state.going {
                Text(state.since, style: .timer)
            } else {
                Text(Duration.seconds(state.length), format: .time(pattern: state.length < 3600 ? .minuteSecond : .hourMinuteSecond))
            }
        }
        .monospacedDigit()
    }
}

private struct Mark: View {
    var going: Bool

    var body: some View {
        Image(systemName: going ? "record.circle" : "pause.circle")
            .foregroundStyle(going ? .red : .secondary)
            .accessibilityLabel(going ? "Recording" : "Paused")
    }
}

private struct Buttons: View {
    var going: Bool

    var body: some View {
        HStack {
            Button(intent: PauseRecording()) {
                Label(going ? "Pause" : "Continue", systemImage: going ? "pause.fill" : "record.circle")
            }
            Button(intent: StopRecording()) { Label("Stop", systemImage: "stop.fill") }
                .tint(.red)
        }
        .buttonStyle(.bordered)
    }
}

struct GoingOn: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: Recording.self) { it in
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Mark(going: it.state.going)
                    Text(it.state.going ? name(it.attributes.how) : "Not recording now")
                    Spacer()
                    Time(state: it.state).frame(maxWidth: 90, alignment: .trailing)
                }
                .font(.headline)
                Buttons(going: it.state.going)
            }
            .padding()
        } dynamicIsland: { it in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { Mark(going: it.state.going).font(.title2) }
                DynamicIslandExpandedRegion(.trailing) { Time(state: it.state).frame(maxWidth: 80) }
                DynamicIslandExpandedRegion(.center) {
                    Text(it.state.going ? name(it.attributes.how) : "Not recording now")
                }
                DynamicIslandExpandedRegion(.bottom) { Buttons(going: it.state.going) }
            } compactLeading: {
                Mark(going: it.state.going)
            } compactTrailing: {
                Time(state: it.state).frame(maxWidth: 52)
            } minimal: {
                Mark(going: it.state.going)
            }
        }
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

@available(iOS 18.0, *)
struct RecordWidget: Widget {
    var body: some WidgetConfiguration {
        // (the kind is what a placed widget keeps: never rename it)
        StaticConfiguration(kind: "record", provider: Always()) { _ in RecordButton() }
            .configurationDisplayName("Record")
            .description("Starts recording sound, also with your device locked.")
            .supportedFamilies([.accessoryCircular, .accessoryRectangular, .systemSmall])
    }
}

@available(iOS 18.0, *)
private struct RecordButton: View {
    @Environment(\.widgetFamily) private var family

    var body: some View {
        Button(intent: StartRecording()) {
            switch family {
            case .accessoryCircular:
                ZStack {
                    AccessoryWidgetBackground()
                    Image(systemName: "mic.fill").font(.title2)
                }
            case .accessoryRectangular:
                Label("Record in Fusion", systemImage: "mic.fill").font(.headline)
            default:
                VStack(spacing: 8) {
                    Image(systemName: "mic.fill").font(.largeTitle).foregroundStyle(.red)
                    Text("Record").font(.headline)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Record in Fusion")
        .containerBackground(.background, for: .widget)
    }
}

@available(iOS 18.0, *)
struct RecordControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "record-control") {
            ControlWidgetButton(action: StartRecording()) { Label("Record", systemImage: "mic.fill") }
        }
        .displayName("Record in Fusion")
        .description("Starts recording sound, also with your device locked.")
    }
}
