import InfinitaryPush
import UserNotifications
import WidgetKit

/// INF-4794: Orbist's notification part (docs/ios.md, "Card pushes"). Each card push from the relay carries
/// only a card sealed for this phone; this part opens it with the key the app keeps in their push keychain group
/// and shows the card's title and first line. A push it cannot open shows the relay's "A card is ready".
/// INF-5265: the phone keeps a key for each computer it joined; the key that opens a push names its computer, shown
/// under the title while the phone keeps more than one, and a tap shows that computer.
/// INF-7419: the widget's facts a push carries go to the widget's push slot (docs/ios.md, "The Home Screen widget"), so
/// the widget stays current while the app is closed.
final class NotificationService: UNNotificationServiceExtension {
    override func didReceive(_ request: UNNotificationRequest,
                             withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void) {
        // A push it cannot open keeps the relay's own words, "A card is ready", and opens no card.
        guard let notice = PhonePushSeal.notice(request.content.userInfo, held: PhonePushStore.load()),
              let content = request.content.mutableCopy() as? UNMutableNotificationContent else {
            contentHandler(request.content)
            return
        }
        content.title = notice.title
        content.body = notice.body
        if let subtitle = notice.subtitle { content.subtitle = subtitle }
        content.threadIdentifier = notice.cardID
        // The card it opens, which push of it this is and its computer: a withdrawal of another push leaves this
        // notification, and a tap shows its computer.
        content.userInfo = PhonePushSeal.userInfo(for: notice)
        // A write the Keychain refuses, such as before the first unlock, leaves the slot to the next push; the
        // notification shows either way.
        if let glance = notice.glance, (try? PhoneGlanceStore.keepPushed(glance)) == true {
            WidgetCenter.shared.reloadAllTimelines()
        }
        contentHandler(content)
    }

    /// iOS ends the part's time before it answered: the push shows as the relay sent it, "A card is ready".
    override func serviceExtensionTimeWillExpire() {}
}
