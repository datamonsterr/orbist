import Foundation

/// What one box on the phone takes in pictures - the message box, a card's field and a task's steer box - as the Mac's
/// `takeWithinBudget` decides it (src/shared/pictureSets.ts; docs/composer.md, "Paste and limits"). A home that lists
/// `message-picture-sets` takes pictures up to `PhoneLimits.messagePictures` bytes together, with no count of their
/// own; any other takes `PhoneLimits.images`, the count that rides with the words, since it refuses a message with more.
/// Sizes are the pictures' bytes before base64, as the home weighs them.
public enum PhonePictureBudget {
    public static func fitsJPEG(_ bytes: Int) -> Bool {
        (1...(4 * 1024 * 1024)).contains(bytes) && ((bytes + 2) / 3) * 4 <= PhoneLimits.imageBase64
    }

    /// How many pictures the library picker may hand over at once: no count where the home takes whole sets, since the
    /// box weighs each as it arrives, and otherwise the room left under the riding count, at least one.
    public static func selectionLimit(held: [Int], sets: Bool) -> Int? {
        sets ? nil : max(1, PhoneLimits.images - held.count)
    }

    /// Whether the box has room for any picture more, which keeps its Photos control on.
    public static func hasRoom(held: [Int], sets: Bool) -> Bool {
        sets ? held.reduce(0, +) < PhoneLimits.messagePictures : held.count < PhoneLimits.images
    }

    /// Whether a picture of `bytes` joins a box already holding `held`.
    public static func takes(_ bytes: Int, held: [Int], sets: Bool) -> Bool {
        sets ? held.reduce(0, +) + bytes <= PhoneLimits.messagePictures : held.count < PhoneLimits.images
    }

    /// The pictures a box keeps from `items`, in order, each that still fits after those before it, as a refused send
    /// puts its pictures back in front of the ones added since.
    public static func kept<Item>(_ items: [Item], sets: Bool, bytes: (Item) -> Int) -> [Item] {
        var held: [Int] = []
        return items.filter { item in
            let size = bytes(item)
            guard takes(size, held: held, sets: sets) else { return false }
            held.append(size)
            return true
        }
    }
}
