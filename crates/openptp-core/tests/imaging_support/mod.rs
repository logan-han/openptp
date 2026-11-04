//! Helpers shared by the `imaging_*` integration tests: decoding, corner-marker checks with an
//! independent model of EXIF orientation, and a tiny JPEG segment walker.
#![allow(dead_code)]

use image::RgbImage;

/// The fixture's corner markers, by colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Red,
    Green,
    Blue,
}

/// Corners of a picture, clockwise from top-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

pub const CORNERS: [Corner; 4] = [
    Corner::TopLeft,
    Corner::TopRight,
    Corner::BottomRight,
    Corner::BottomLeft,
];

pub fn decode_rgb(jpeg: &[u8]) -> RgbImage {
    image::load_from_memory(jpeg)
        .expect("output must decode")
        .to_rgb8()
}

/// Mean colour of a small patch at the centre of the corner's 1/8 x 1/8 block.
pub fn corner_colour(img: &RgbImage, corner: Corner) -> [u8; 3] {
    let (w, h) = img.dimensions();
    let (bw, bh) = ((w / 8).max(1), (h / 8).max(1));
    let (cx, cy) = match corner {
        Corner::TopLeft => (bw / 2, bh / 2),
        Corner::TopRight => (w - 1 - bw / 2, bh / 2),
        Corner::BottomRight => (w - 1 - bw / 2, h - 1 - bh / 2),
        Corner::BottomLeft => (bw / 2, h - 1 - bh / 2),
    };
    let r = (bw.min(bh) / 4).max(1);
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for y in cy.saturating_sub(r)..=(cy + r).min(h - 1) {
        for x in cx.saturating_sub(r)..=(cx + r).min(w - 1) {
            let p = img.get_pixel(x, y).0;
            for c in 0..3 {
                sum[c] += u64::from(p[c]);
            }
            n += 1;
        }
    }
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

/// Which marker a colour is, allowing for JPEG loss.
pub fn classify(c: [u8; 3]) -> Option<Marker> {
    let near = |v: u8, target: u8| v.abs_diff(target) <= 48;
    match c {
        [r, g, b] if near(r, 255) && near(g, 0) && near(b, 0) => Some(Marker::Red),
        [r, g, b] if near(r, 0) && near(g, 255) && near(b, 0) => Some(Marker::Green),
        [r, g, b] if near(r, 0) && near(g, 0) && near(b, 255) => Some(Marker::Blue),
        _ => None,
    }
}

pub fn markers(img: &RgbImage) -> [Option<Marker>; 4] {
    CORNERS.map(|c| classify(corner_colour(img, c)))
}

/// Where each stored corner of a picture is displayed for an EXIF orientation, straight from
/// the specification's wording: "the 0th row represents the visual <side>, and the 0th
/// column the visual <side>".
fn exif_corner(orientation: u16, stored: Corner) -> Corner {
    use Corner::*;
    #[derive(Clone, Copy, PartialEq)]
    enum Side {
        Top,
        Bottom,
        Left,
        Right,
    }
    let (row0, col0) = match orientation {
        1 => (Side::Top, Side::Left),
        2 => (Side::Top, Side::Right),
        3 => (Side::Bottom, Side::Right),
        4 => (Side::Bottom, Side::Left),
        5 => (Side::Left, Side::Top),
        6 => (Side::Right, Side::Top),
        7 => (Side::Right, Side::Bottom),
        8 => (Side::Left, Side::Bottom),
        _ => panic!("orientation {orientation}"),
    };
    let opposite = |s: Side| match s {
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    };
    // A stored corner lies on row 0 or the last row, and on column 0 or the last column.
    let (row_side, col_side) = match stored {
        TopLeft => (row0, col0),
        TopRight => (row0, opposite(col0)),
        BottomLeft => (opposite(row0), col0),
        BottomRight => (opposite(row0), opposite(col0)),
    };
    let sides = [row_side, col_side];
    let has = |s: Side| sides.contains(&s);
    match (has(Side::Top), has(Side::Left)) {
        (true, true) => TopLeft,
        (true, false) => TopRight,
        (false, true) => BottomLeft,
        (false, false) => BottomRight,
    }
}

fn rotate_cw(c: Corner) -> Corner {
    use Corner::*;
    match c {
        TopLeft => TopRight,
        TopRight => BottomRight,
        BottomRight => BottomLeft,
        BottomLeft => TopLeft,
    }
}

fn mirror(c: Corner) -> Corner {
    use Corner::*;
    match c {
        TopLeft => TopRight,
        TopRight => TopLeft,
        BottomRight => BottomLeft,
        BottomLeft => BottomRight,
    }
}

/// Display corner of a stored corner after EXIF orientation, then `turns` clockwise quarter
/// turns, then an optional left-right mirror.
pub fn displayed_corner(orientation: u16, turns: u8, flip: bool, stored: Corner) -> Corner {
    let mut c = exif_corner(orientation, stored);
    for _ in 0..turns % 4 {
        c = rotate_cw(c);
    }
    if flip {
        c = mirror(c);
    }
    c
}

/// Expected markers at each displayed corner (clockwise from top-left).
pub fn expected_markers(orientation: u16, turns: u8, flip: bool) -> [Option<Marker>; 4] {
    let stored = [
        (Corner::TopLeft, Marker::Red),
        (Corner::TopRight, Marker::Green),
        (Corner::BottomLeft, Marker::Blue),
    ];
    CORNERS.map(|corner| {
        stored
            .iter()
            .find(|(s, _)| displayed_corner(orientation, turns, flip, *s) == corner)
            .map(|(_, m)| *m)
    })
}

/// Whether the stored picture's axes are swapped for display.
pub fn swaps_axes(orientation: u16, turns: u8) -> bool {
    let exif_swaps = matches!(orientation, 5..=8);
    exif_swaps ^ (turns % 2 == 1)
}

/// Header segments of a JPEG up to SOS: (marker, payload).
pub fn segments(jpeg: &[u8]) -> Vec<(u8, Vec<u8>)> {
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "not a JPEG");
    let mut out = Vec::new();
    let mut pos = 2;
    while pos + 4 <= jpeg.len() {
        assert_eq!(jpeg[pos], 0xFF, "expected a marker at {pos}");
        let marker = jpeg[pos + 1];
        let len = usize::from(u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]));
        out.push((marker, jpeg[pos + 4..pos + 2 + len].to_vec()));
        if marker == 0xDA {
            break;
        }
        pos += 2 + len;
    }
    out
}

pub fn has_segment(jpeg: &[u8], marker: u8, prefix: &[u8]) -> bool {
    segments(jpeg)
        .iter()
        .any(|(m, p)| *m == marker && p.starts_with(prefix))
}

/// The ICC profile of a JPEG, read back by the `image` crate's decoder.
pub fn icc_of(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut decoder =
        image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(jpeg)).expect("a JPEG");
    image::ImageDecoder::icc_profile(&mut decoder).expect("readable ICC segments")
}

/// Bytes standing in for an ICC profile: nothing reads them as one, so any change shows.
pub fn icc_like(len: u32) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

/// `png` (8-bit RGB) again, with `icc` in an iCCP chunk.
pub fn png_with_icc(png: &[u8], icc: &[u8]) -> Vec<u8> {
    let rgb = image::load_from_memory(png).expect("a PNG").to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::set_icc_profile(&mut encoder, icc.to_vec()).expect("PNG takes ICC");
    image::ImageEncoder::write_image(
        encoder,
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .expect("encoding an in-memory PNG");
    out
}

/// `jpeg` with a frame header that claims `width` x `height`, as a picture too big to decode
/// would have. Only the headers are read before such a size is refused.
pub fn claiming_size(jpeg: &[u8], width: u16, height: u16) -> Vec<u8> {
    let mut out = jpeg.to_vec();
    let mut pos = 2;
    loop {
        assert_eq!(out[pos], 0xFF, "expected a marker at {pos}");
        let marker = out[pos + 1];
        assert_ne!(marker, 0xDA, "no baseline frame header");
        let len = usize::from(u16::from_be_bytes([out[pos + 2], out[pos + 3]]));
        if marker == 0xC0 {
            out[pos + 5..pos + 7].copy_from_slice(&height.to_be_bytes());
            out[pos + 7..pos + 9].copy_from_slice(&width.to_be_bytes());
            return out;
        }
        pos += 2 + len;
    }
}

/// Parsed EXIF of a JPEG via kamadak-exif, an independent reader.
pub fn kamadak(jpeg: &[u8]) -> exif::Exif {
    exif::Reader::new()
        .read_from_container(&mut std::io::Cursor::new(jpeg))
        .expect("kamadak-exif must read the EXIF")
}

pub fn kamadak_uint(exif: &exif::Exif, tag: exif::Tag, ifd: exif::In) -> Option<u32> {
    exif.get_field(tag, ifd).and_then(|f| f.value.get_uint(0))
}

pub fn kamadak_ascii(exif: &exif::Exif, tag: exif::Tag) -> Option<String> {
    match &exif.get_field(tag, exif::In::PRIMARY)?.value {
        exif::Value::Ascii(v) => v
            .first()
            .map(|s| String::from_utf8_lossy(s).trim().to_string()),
        _ => None,
    }
}

/// Mean absolute difference per channel between two same-sized pictures.
pub fn mean_abs_diff(a: &RgbImage, b: &RgbImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    let total: u64 = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    total as f64 / a.as_raw().len() as f64
}

/// Deterministic xorshift for fuzz-style tests.
pub struct XorShift(pub u64);

impl XorShift {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}
