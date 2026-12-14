import InfinitaryKit
import SwiftUI
import UserNotifications

@MainActor enum LiveCardAlerts {
    static func enabled(_ pin: String) -> Bool { UserDefaults.standard.bool(forKey: "live.\(pin)") }

    static func post(_ card: String, pin: String) -> Bool {
        guard enabled(pin) else { return false }
        let content = UNMutableNotificationContent()
        content.title = "Orbist"
        content.body = PhoneMessages.phonePushCardReady()
        content.sound = .default
        content.userInfo = [PhonePush.cardKey: card, PhonePushSeal.computerKey: pin]
        let request = UNNotificationRequest(identifier: "live.\(pin).\(card)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
        return true
    }

    static func disable(_ pin: String) {
        UserDefaults.standard.removeObject(forKey: "live.\(pin)")
        remove(pin, keeping: [])
    }

    static func clear(_ session: ReadOnlySession) {
        let due = session.cards.filter { session.canChange && $0.dueForAlert && !session.hasSeen($0) }
        remove(session.mac.pin, keeping: Set(due.map(\.id)))
    }

    private static func remove(_ pin: String, keeping due: Set<String>) {
        let prefix = "live.\(pin)."
        let center = UNUserNotificationCenter.current()
        Task {
            let ids = await center.deliveredNotifications().map(\.request.identifier).filter {
                $0.hasPrefix(prefix) && !due.contains(String($0.dropFirst(prefix.count)))
            }
            center.removeDeliveredNotifications(withIdentifiers: ids)
        }
    }
}

struct LiveCardSection: View {
    let session: ReadOnlySession
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var phase
    @State private var allowed = false
    @AppStorage private var live: Bool

    init(session: ReadOnlySession) {
        self.session = session
        _live = AppStorage(wrappedValue: false, "live.\(session.mac.pin)")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: PhoneTheme.space2) {
            Text(PhoneMessages.phoneSettingsNotifications()).font(PhoneFont.headline)
            Text("liveAlertsDescription", tableName: "Pairing")
                .font(PhoneFont.callout).foregroundStyle(PhoneTheme.secondary)
            Toggle(String(localized: "liveCardAlerts", table: "Pairing"), isOn: $live).accessibilityIdentifier("live-alerts")
                .onChange(of: live) {
                    if live {
                        Task {
                            allowed = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])) == true
                        }
                    } else {
                        session.notice = nil
                        LiveCardAlerts.disable(session.mac.pin)
                    }
                }
            if live {
                Text(allowed ? String(localized: "liveAlertsSystem", table: "Pairing")
                    : String(localized: "liveAlertsInApp", table: "Pairing")).font(PhoneFont.callout)
                Button(PhoneMessages.phoneSettingsNotificationsOpen()) {
                    if let url = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(url) }
                }.buttonStyle(PhoneChoiceStyle(.secondary))
            }
        }
        .task(id: phase) {
            let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
            allowed = status == .authorized || status == .provisional
        }
    }
}
