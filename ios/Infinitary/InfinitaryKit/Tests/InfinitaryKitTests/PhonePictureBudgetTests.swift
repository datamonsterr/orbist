import Testing
@testable import InfinitaryKit

/// Part 4 of the approved plan to hand a whole set of pictures to a running task: the phone's pickers offer the larger
/// set when its home lists `message-picture-sets`, and four otherwise (docs/composer.md, "Paste and limits").
/// Sizes are the phone's own JPEGs: a 2,048-pixel photo at its 0.85 quality runs about 1.2 MB, and one may reach the
/// 5 MB each picture is allowed.
struct PhonePictureBudgetTests {
    private let photo = 1_200_000
    private let largest = 5_000_000

    @Test func aHomeThatTakesSetsKeepsNinePhotosAndAnOlderOneFour() {
        let nine = Array(repeating: photo, count: 9)
        #expect(PhonePictureBudget.kept(nine, sets: true) { $0 }.count == 9)
        #expect(PhonePictureBudget.kept(nine, sets: false) { $0 }.count == 4)
    }

    @Test func aSetPastTwentyFiveMegabytesKeepsTheOnesThatStillFit() {
        // Five of 5 MB weigh 25,000,000 bytes, within 25 MiB (26,214,400); a sixth would pass it, and a 1 MB photo
        // after it still fits in the 1,214,400 bytes left.
        let given = [largest, largest, largest, largest, largest, largest, 1_000_000]
        #expect(PhonePictureBudget.kept(given, sets: true) { $0 } == [largest, largest, largest, largest, largest, 1_000_000])
    }

    @Test func thePickerHandsOverAnyNumberOnlyToAHomeThatTakesSets() {
        #expect(PhonePictureBudget.selectionLimit(held: [photo], sets: true) == nil)
        #expect(PhonePictureBudget.selectionLimit(held: [photo], sets: false) == 3)
        #expect(PhonePictureBudget.selectionLimit(held: [], sets: false) == 4)
    }

    @Test func photosStayOnPastFourOnlyForAHomeThatTakesSets() {
        let four = Array(repeating: photo, count: 4)
        #expect(PhonePictureBudget.hasRoom(held: four, sets: true))
        #expect(!PhonePictureBudget.hasRoom(held: four, sets: false))
        #expect(!PhonePictureBudget.hasRoom(held: [largest, largest, largest, largest, largest, 1_214_400], sets: true))
    }
}
