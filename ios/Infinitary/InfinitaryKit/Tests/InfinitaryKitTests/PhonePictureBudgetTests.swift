import Testing
#if canImport(AppKit)
import AppKit
#endif
@testable import InfinitaryKit

/// Part 4 of the approved plan to hand a whole set of pictures to a running task: the phone's pickers offer the larger
/// set when its home lists `message-picture-sets`, and four otherwise (docs/composer.md, "Paste and limits").
/// Set budget cases also exercise legacy 5 MB pictures.
struct PhonePictureBudgetTests {
    @Test func jpegLimitBeforeBase64() throws {
        #if canImport(AppKit)
        let image = try #require(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2,
            bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        let jpeg = try #require(image.representation(using: .jpeg, properties: [:]))
        #endif
        for size in [4_194_303, 4_194_304, 4_194_305] {
            #if canImport(AppKit)
            let data = jpeg + Data(count: size - jpeg.count)
            #expect(NSBitmapImageRep(data: data)?.pixelsWide == 2)
            #expect(PhonePictureBudget.fitsJPEG(data.count) == (size <= 4_194_304))
            #else
            #expect(PhonePictureBudget.fitsJPEG(size) == (size <= 4_194_304))
            #endif
        }
    }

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
