//! Timing checks for the preview pipeline. Ignored by default; run them in release:
//! `cargo test -p openptp-core --release --test imaging_perf -- --ignored --nocapture`

use std::time::{Duration, Instant};

use openptp_core::imaging::fixtures::{
    synthetic_jpeg, synthetic_jpeg_with, FixtureExif, JpegFixtureOptions,
};
use openptp_core::imaging::{
    crop_image, render_jpeg, CropParams, PREVIEW_MAX_EDGE, THUMB_MAX_EDGE,
};
use openptp_core::model::{FileFormat, NormRect};

/// GR IV-sized frame: 6240 x 4160 is just under 26 MP.
const WIDTH: u32 = 6240;
const HEIGHT: u32 = 4160;

fn best_of<T>(runs: usize, mut f: impl FnMut() -> T) -> (Duration, T) {
    let mut best = Duration::MAX;
    let mut last = None;
    for _ in 0..runs {
        let start = Instant::now();
        let out = f();
        best = best.min(start.elapsed());
        last = Some(out);
    }
    (best, last.expect("at least one run"))
}

#[test]
#[ignore = "timing test; run in release with --ignored"]
fn preview_of_a_26_mp_jpeg_is_fast_enough() {
    // Quality 97 keeps most of the grain, so the file is about as heavy to decode as a
    // camera's finest JPEG setting rather than a smooth synthetic picture.
    let gen_start = Instant::now();
    let exif = FixtureExif {
        orientation: 6,
        ..FixtureExif::default()
    };
    let jpeg = synthetic_jpeg_with(
        WIDTH,
        HEIGHT,
        42,
        &exif,
        &JpegFixtureOptions {
            quality: 97,
            ..JpegFixtureOptions::default()
        },
    );
    println!(
        "generated {:.1} MB fixture in {:?}",
        jpeg.len() as f64 / 1e6,
        gen_start.elapsed()
    );

    let (preview_time, preview) =
        best_of(3, || render_jpeg(&jpeg, 6, PREVIEW_MAX_EDGE, 85).unwrap());
    let decoded = image::load_from_memory(&preview).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (2133, 3200));
    println!("26 MP -> {PREVIEW_MAX_EDGE} px preview (rotated): {preview_time:?}");

    let (upright_time, _) = best_of(3, || render_jpeg(&jpeg, 1, PREVIEW_MAX_EDGE, 85).unwrap());
    println!("26 MP -> {PREVIEW_MAX_EDGE} px preview (upright): {upright_time:?}");

    let (thumb_time, _) = best_of(3, || render_jpeg(&jpeg, 6, THUMB_MAX_EDGE, 80).unwrap());
    println!("26 MP -> {THUMB_MAX_EDGE} px thumbnail: {thumb_time:?}");

    let params = CropParams {
        rect: NormRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
        },
        rotate_quarter_turns: 1,
        flip_horizontal: false,
        quality: 92,
    };
    let (crop_time, _) = best_of(2, || crop_image(&jpeg, FileFormat::Jpeg, &params).unwrap());
    println!("26 MP crop (80%, rotated, q92): {crop_time:?}");

    if cfg!(debug_assertions) {
        println!("debug build: timings are informational only");
        return;
    }
    assert!(
        preview_time < Duration::from_millis(600),
        "preview took {preview_time:?}"
    );
    assert!(
        upright_time < Duration::from_millis(600),
        "upright preview took {upright_time:?}"
    );
}

#[test]
#[ignore = "timing test; run in release with --ignored"]
fn demo_sized_fixtures_generate_quickly() {
    let (time, jpeg) = best_of(3, || synthetic_jpeg(3000, 2000, 7, &FixtureExif::default()));
    println!("3000x2000 fixture: {time:?}, {} KB", jpeg.len() / 1000);
    if !cfg!(debug_assertions) {
        // The demo camera generates about two dozen of these within its 5 s budget.
        assert!(time < Duration::from_millis(150), "fixture took {time:?}");
    }
}
