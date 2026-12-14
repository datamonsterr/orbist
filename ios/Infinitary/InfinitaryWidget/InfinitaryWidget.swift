import InfinitaryKit
import SwiftUI
import WidgetKit

/// INF-7417, piece 1 of INF-7404's approved plan (docs/ios.md, "The Home Screen widget"): Orbist's Home Screen
/// widget, a still of the app's Home in the small, medium and large sizes. It reads the record the app keeps in their
/// shared keychain group (`PhoneGlanceStore`) and changes nothing: every tap opens the app.
@main struct InfinitaryWidgets: WidgetBundle {
    var body: some Widget { GlanceWidget() }
}

struct GlanceWidget: Widget {
    // i18n-exempt: the widget's kind, never shown
    static let kind = "dev.orbist.ios.glance"

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: Self.kind, provider: GlanceTimeline()) { entry in
            GlanceView(glance: entry.glance, now: entry.date)
        }
        // i18n-exempt: the product's name
        .configurationDisplayName("Orbist")
        .description(PhoneMessages.phoneWidgetDescription())
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

struct GlanceEntry: TimelineEntry {
    let date: Date
    /// Nil when the record cannot be read, such as before the phone's first unlock after a restart, or was never written.
    let glance: PhoneGlance?
}

/// The app asks iOS to draw the widget again on each change it writes; on its own the widget reads the record again
/// about every 30 minutes, so the time beside its facts and a day's change stay right.
struct GlanceTimeline: TimelineProvider {
    static let refresh: TimeInterval = 30 * 60

    func placeholder(in context: Context) -> GlanceEntry { GlanceEntry(date: Date(), glance: GlanceSample.waiting) }

    func getSnapshot(in context: Context, completion: @escaping (GlanceEntry) -> Void) {
        // The gallery shows a sample until the phone has joined a computer, so its preview is never empty.
        let glance = PhoneGlanceStore.shown()
        completion(GlanceEntry(date: Date(), glance: context.isPreview && glance?.computer == nil ? GlanceSample.waiting : glance))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<GlanceEntry>) -> Void) {
        let now = Date()
        completion(Timeline(entries: [GlanceEntry(date: now, glance: PhoneGlanceStore.shown())],
                            policy: .after(now.addingTimeInterval(Self.refresh))))
    }
}

/// What the gallery draws before the phone has joined a computer.
enum GlanceSample {
    static var waiting: PhoneGlance {
        PhoneGlance(computer: .init(pin: "", name: ""), at: Date().timeIntervalSince1970, waiting: 1, working: 0, open: 1,
                    cards: [.init(id: "1", task: nil, key: nil, title: PhoneMessages.welcomeTitle(), ask: .note, project: nil)],
                    tasks: [], colors: nil)
    }
}
