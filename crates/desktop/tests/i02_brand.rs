use orbist_desktop::brand;

#[test]
fn icons_below_32_px_use_the_small_drawing() {
    let small = include_str!("../assets/brand/app-icon-small.svg");
    let full = include_str!("../assets/brand/app-icon.svg");
    assert_eq!(brand::app_icon(16), brand::raster(small, 16));
    assert_eq!(brand::app_icon(64), brand::raster(full, 64));
    assert_ne!(brand::raster(small, 64), brand::raster(full, 64));
}

#[test]
fn the_tray_icon_is_one_colour() {
    let icon = brand::tray_icon(32, [233, 238, 248]).expect("tray icon");
    let drawn: Vec<_> = icon.pixels().filter(|pixel| pixel.0[3] > 0).collect();
    assert!(icon.pixels().any(|pixel| pixel.0[3] > 0));
    assert!(drawn.iter().all(|pixel| pixel.0[..3] == [233, 238, 248]));
}
