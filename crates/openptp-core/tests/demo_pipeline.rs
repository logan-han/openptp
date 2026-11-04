//! The demo camera end to end, through the same seams the app uses: discovery opens it, the
//! catalogue groups its files, and the imaging functions turn its bytes into thumbnails,
//! previews and crops. Each module has its own tests; this one checks they fit together.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use openptp_core::camera::discovery::{demo_summary, open_camera};
use openptp_core::camera::{Camera, OpenOptions};
use openptp_core::catalog::build_items;
use openptp_core::imaging::{
    crop_image, dng_preview, embedded_thumbnail, exif_summary, locate_dng_previews, orientation_of,
    render_jpeg, CropParams, PREVIEW_MAX_EDGE, THUMB_MAX_EDGE,
};
use openptp_core::model::{
    CameraFile, CatalogOptions, FileFormat, ItemKind, NormRect, PhotoItem, DEMO_CAMERA_ID,
};
use openptp_core::{CancelToken, ErrorKind};

/// How much of a JPEG the media pipeline reads to find its EXIF and thumbnail.
const HEAD: u32 = 256 * 1024;
/// A DNG's IFDs sit in its first few KiB; the preview they point to lies further in.
const DNG_HEAD: u32 = 64 * 1024;

fn dimensions(jpeg: &[u8]) -> (u32, u32) {
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .expect("a JPEG that decodes");
    (img.width(), img.height())
}

fn item<'a>(items: &'a [PhotoItem], base_name: &str) -> &'a PhotoItem {
    items
        .iter()
        .find(|i| i.base_name == base_name)
        .unwrap_or_else(|| panic!("no item {base_name}"))
}

fn file_of(item: &PhotoItem, format: FileFormat) -> &CameraFile {
    item.files
        .iter()
        .find(|f| f.format == format)
        .unwrap_or_else(|| panic!("{} has no {format:?} file", item.base_name))
}

async fn download(camera: &dyn Camera, file: &CameraFile) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut sink = |chunk: &[u8]| {
        bytes.extend_from_slice(chunk);
        Ok(())
    };
    let delivered = camera
        .download(file.handle, file.size, &mut sink, &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(delivered, file.size, "{} downloads whole", file.filename);
    bytes
}

#[tokio::test]
async fn demo_camera_from_discovery_to_crop() {
    let tmp = tempfile::tempdir().unwrap();
    let opts = OpenOptions {
        demo_dir: Some(tmp.path().join("demo")),
        ..OpenOptions::default()
    };
    let camera: Arc<dyn Camera> = open_camera(DEMO_CAMERA_ID, &opts).await.unwrap();
    let camera = camera.as_ref();

    // The demo camera the connect screen lists is the one that connects.
    assert_eq!(camera.summary(), demo_summary());

    // Catalogue: every media storage, then RAW+JPEG pairing.
    let details = camera.details().await.unwrap();
    assert_eq!(details.storages.len(), 2);
    let mut files = Vec::new();
    for storage in details.storages.iter().filter(|s| s.is_media) {
        let folders = AtomicU32::new(0);
        let listed = camera
            .list_files(storage.id, &|p| {
                folders.fetch_max(p.folders_scanned, Ordering::Relaxed);
            })
            .await
            .unwrap();
        assert!(folders.load(Ordering::Relaxed) >= 2, "DCIM and 1xxRICOH");
        assert!(listed.iter().all(|f| f.storage_id == storage.id));
        files.extend(listed);
    }
    assert_eq!(files.len(), 30);
    let items = build_items(
        &files,
        CatalogOptions {
            pair_raw_jpeg: true,
        },
    );
    assert_eq!(items.len(), 25);
    assert!(
        items
            .windows(2)
            .all(|w| w[0].captured_at >= w[1].captured_at),
        "newest first"
    );
    let movie = item(&items, "R0001010");
    assert_eq!(movie.kind, ItemKind::Video);
    assert!(item(&items, "R0001009").protected);
    let raw_only = item(&items, "R0001012");
    assert!(raw_only.has_raw && !raw_only.has_jpeg);
    assert_eq!(raw_only.primary, file_of(raw_only, FileFormat::Dng).handle);

    // A portrait RAW+JPEG pair: the JPEG is the primary, and its pixels are stored landscape.
    let portrait = item(&items, "R0001006");
    assert!(portrait.has_raw && portrait.has_jpeg);
    let jpeg = file_of(portrait, FileFormat::Jpeg);
    let dng = file_of(portrait, FileFormat::Dng);
    assert_eq!(portrait.primary, jpeg.handle);
    assert_eq!(portrait.folder, "DCIM/100RICOH");

    // Thumbnail from the head of the file, turned upright for the grid.
    let head = camera.read_range(jpeg.handle, 0, HEAD).await.unwrap();
    assert_eq!(orientation_of(&head), Some(6));
    let stored = embedded_thumbnail(&head).expect("EXIF thumbnail in the head");
    let (w, h) = dimensions(&stored);
    assert!(w > h, "camera thumbnails are stored unrotated");
    let tile = render_jpeg(&stored, 6, THUMB_MAX_EDGE, 85).unwrap();
    let (tw, th) = dimensions(&tile);
    assert!(th > tw, "the grid tile is portrait");
    assert_eq!(orientation_of(&tile), None, "rendered tiles carry no EXIF");

    // The camera's own thumbnail (GetThumb) for both files of the pair.
    for file in [jpeg, dng] {
        let thumb = camera
            .camera_thumbnail(file.handle)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{} has a camera thumbnail", file.filename));
        assert!(file.has_thumbnail);
        let (w, h) = dimensions(&thumb);
        assert!(w > h && w <= THUMB_MAX_EDGE, "{}: {w}x{h}", file.filename);
    }
    assert_eq!(
        camera
            .camera_thumbnail(file_of(movie, FileFormat::Video).handle)
            .await
            .unwrap(),
        None
    );

    // DNG preview without downloading the RAW: locate it in the head, fetch just that range.
    let dng_head = camera.read_range(dng.handle, 0, DNG_HEAD).await.unwrap();
    let (locations, orientation) = locate_dng_previews(&dng_head);
    assert_eq!(
        orientation, 6,
        "the orientation lives in the DNG, not its preview"
    );
    let largest = locations.first().expect("a preview location");
    assert!(
        largest.offset + largest.length > u64::from(DNG_HEAD),
        "beyond the head"
    );
    let stream = camera
        .read_range(
            dng.handle,
            largest.offset,
            u32::try_from(largest.length).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dimensions(&stream), (largest.width, largest.height));
    let preview = render_jpeg(&stream, orientation, PREVIEW_MAX_EDGE, 90).unwrap();
    let (pw, ph) = dimensions(&preview);
    assert_eq!((pw, ph), (largest.height, largest.width), "upright");

    // The same head gives the DNG's orientation and grid thumbnail, as a JPEG's head does.
    assert_eq!(orientation_of(&dng_head), Some(6));
    let dng_thumb = embedded_thumbnail(&dng_head).expect("DNG thumbnail in the head");
    let (w, h) = dimensions(&dng_thumb);
    assert!(w > h, "stored unrotated");

    // The whole DNG gives the same preview.
    let dng_bytes = download(camera, dng).await;
    let full = dng_preview(&dng_bytes).expect("DNG preview");
    assert_eq!(full.orientation, 6);
    assert_eq!((full.width, full.height), (largest.width, largest.height));

    // Crop the JPEG with a quarter turn: the rect is in the displayed frame
    // (EXIF orientation 6 makes it 2000x3000, the extra turn makes it 3000x2000 again).
    let jpeg_bytes = download(camera, jpeg).await;
    let source = exif_summary(&jpeg_bytes).expect("source EXIF");
    assert_eq!((source.width, source.height), (Some(3000), Some(2000)));
    let params = CropParams {
        rect: NormRect {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.4,
        },
        rotate_quarter_turns: 1,
        flip_horizontal: false,
        quality: 90,
    };
    let cropped = crop_image(&jpeg_bytes, FileFormat::Jpeg, &params).unwrap();
    assert_eq!((cropped.width, cropped.height), (1500, 800));
    assert_eq!(dimensions(&cropped.jpeg), (1500, 800));
    let exif = exif_summary(&cropped.jpeg).expect("EXIF carried over");
    assert_eq!(exif.orientation.unwrap_or(1), 1, "pixels are upright now");
    assert_eq!((exif.width, exif.height), (Some(1500), Some(800)));
    assert_eq!(exif.model, source.model);
    assert_eq!(exif.captured_at, source.captured_at);
    assert_eq!(
        embedded_thumbnail(&cropped.jpeg),
        None,
        "no uncropped thumbnail"
    );

    // The same crop of the DNG uses its preview and the DNG's orientation.
    // Orientation 6 plus a quarter turn is a half turn, so the frame keeps the stored size.
    let cropped_raw = crop_image(&dng_bytes, FileFormat::Dng, &params).unwrap();
    let span = |start: f64, len: f64, side: u32| {
        let side = f64::from(side);
        ((start + len) * side).round() as u32 - (start * side).round() as u32
    };
    assert_eq!(
        (cropped_raw.width, cropped_raw.height),
        (span(0.1, 0.5, full.width), span(0.2, 0.4, full.height))
    );
    assert_eq!(
        exif_summary(&cropped_raw.jpeg).and_then(|e| e.model),
        source.model
    );

    // The protected shot can't be deleted, and nothing works after closing.
    let protected = file_of(item(&items, "R0001009"), FileFormat::Jpeg);
    let err = camera.delete(protected.handle).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::WriteProtected);
    camera.close().await.unwrap();
    let err = camera.details().await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotConnected);
}
