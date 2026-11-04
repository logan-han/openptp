//! A minimal QuickTime movie: one Photo-JPEG frame held for a few seconds. Small enough for
//! the demo camera, and a real movie, so "open original" plays it in any player.

use std::time::{SystemTime, UNIX_EPOCH};

/// Movie and media time units per second.
const TIMESCALE: u32 = 600;
/// Seconds from the QuickTime epoch (1904-01-01) to the Unix epoch.
const QUICKTIME_EPOCH_OFFSET: u64 = 2_082_844_800;
/// Identity transformation matrix (16.16 fixed point, last column 2.30).
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

/// A movie of `frame` (a baseline JPEG of `width` x `height`) lasting `seconds`, stamped as
/// created at `created`. Layout: `ftyp`, `mdat` with the frame, then `moov`.
pub(super) fn photo_jpeg_movie(
    frame: &[u8],
    width: u16,
    height: u16,
    seconds: u32,
    created: SystemTime,
) -> Vec<u8> {
    let duration = TIMESCALE.saturating_mul(seconds.max(1));
    let time = quicktime_time(created);

    let ftyp = atom(
        b"ftyp",
        &Fields::new()
            .bytes(b"qt  ")
            .u32(0x0000_0200)
            .bytes(b"qt  ")
            .0,
    );
    let mdat_header = 8;
    let frame_offset = u32::try_from(ftyp.len() + mdat_header).unwrap_or(u32::MAX);
    let mdat = atom(b"mdat", frame);

    let mvhd = atom(
        b"mvhd",
        &Fields::new()
            .u32(0) // version, flags
            .u32(time)
            .u32(time)
            .u32(TIMESCALE)
            .u32(duration)
            .u32(0x0001_0000) // preferred rate 1.0
            .u16(0x0100) // preferred volume 1.0
            .zeros(10)
            .matrix()
            .zeros(24) // preview, poster, selection and current times
            .u32(2) // next track id
            .0,
    );
    let tkhd = atom(
        b"tkhd",
        &Fields::new()
            .u32(0x0000_0003) // enabled, in movie
            .u32(time)
            .u32(time)
            .u32(1) // track id
            .zeros(4)
            .u32(duration)
            .zeros(8)
            .u16(0) // layer
            .u16(0) // alternate group
            .u16(0) // volume: video has none
            .zeros(2)
            .matrix()
            .u32(u32::from(width) << 16)
            .u32(u32::from(height) << 16)
            .0,
    );
    let mdhd = atom(
        b"mdhd",
        &Fields::new()
            .u32(0)
            .u32(time)
            .u32(time)
            .u32(TIMESCALE)
            .u32(duration)
            .u16(0)
            .u16(0)
            .0,
    );
    let media_handler = handler(b"mhlr", b"vide", "Video Media Handler");
    let vmhd = atom(
        b"vmhd",
        &Fields::new()
            .u32(0x0000_0001)
            .u16(0x0040)
            .u16(0x8000)
            .u16(0x8000)
            .u16(0x8000)
            .0,
    );
    let data_handler = handler(b"dhlr", b"alis", "Alias Data Handler");
    // One data reference: "the media data is in this file".
    let dref = atom(
        b"dref",
        &Fields::new()
            .u32(0)
            .u32(1)
            .bytes(&atom(b"alis", &Fields::new().u32(1).0))
            .0,
    );
    let dinf = atom(b"dinf", &dref);

    let description = atom(
        b"jpeg",
        &Fields::new()
            .zeros(6)
            .u16(1) // data reference index
            .u16(0) // version
            .u16(0) // revision
            .bytes(b"appl")
            .u32(0) // temporal quality
            .u32(512) // spatial quality: normal
            .u16(width)
            .u16(height)
            .u32(0x0048_0000) // 72 dpi
            .u32(0x0048_0000)
            .u32(0) // data size
            .u16(1) // frames per sample
            .pascal("Photo - JPEG", 32)
            .u16(24) // depth
            .u16(0xFFFF) // no colour table
            .0,
    );
    let stsd = atom(b"stsd", &Fields::new().u32(0).u32(1).bytes(&description).0);
    let stts = atom(b"stts", &Fields::new().u32(0).u32(1).u32(1).u32(duration).0);
    let stsc = atom(b"stsc", &Fields::new().u32(0).u32(1).u32(1).u32(1).u32(1).0);
    let frame_len = u32::try_from(frame.len()).unwrap_or(u32::MAX);
    let stsz = atom(
        b"stsz",
        &Fields::new().u32(0).u32(0).u32(1).u32(frame_len).0,
    );
    let stco = atom(b"stco", &Fields::new().u32(0).u32(1).u32(frame_offset).0);
    let stbl = atom(b"stbl", &[stsd, stts, stsc, stsz, stco].concat());

    let minf = atom(b"minf", &[vmhd, data_handler, dinf, stbl].concat());
    let mdia = atom(b"mdia", &[mdhd, media_handler, minf].concat());
    let trak = atom(b"trak", &[tkhd, mdia].concat());
    let moov = atom(b"moov", &[mvhd, trak].concat());

    [ftyp, mdat, moov].concat()
}

fn quicktime_time(time: SystemTime) -> u32 {
    let unix = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    u32::try_from(unix.saturating_add(QUICKTIME_EPOCH_OFFSET)).unwrap_or(u32::MAX)
}

fn handler(component: &[u8; 4], subtype: &[u8; 4], name: &str) -> Vec<u8> {
    let name_len = name.len().min(255);
    atom(
        b"hdlr",
        &Fields::new()
            .u32(0)
            .bytes(component)
            .bytes(subtype)
            .zeros(12)
            .pascal(name, name_len + 1)
            .0,
    )
}

fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + payload.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

/// Big-endian field writer.
struct Fields(Vec<u8>);

impl Fields {
    fn new() -> Fields {
        Fields(Vec::new())
    }

    fn u16(mut self, value: u16) -> Fields {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn u32(mut self, value: u32) -> Fields {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn bytes(mut self, value: &[u8]) -> Fields {
        self.0.extend_from_slice(value);
        self
    }

    fn zeros(mut self, count: usize) -> Fields {
        self.0.resize(self.0.len() + count, 0);
        self
    }

    fn matrix(self) -> Fields {
        MATRIX.iter().fold(self, |fields, &value| fields.u32(value))
    }

    /// A length-prefixed string padded with zeros to `width` bytes in total.
    fn pascal(mut self, text: &str, width: usize) -> Fields {
        let len = text.len().min(width.saturating_sub(1)).min(255);
        self.0.push(len as u8);
        self.0.extend_from_slice(&text.as_bytes()[..len]);
        self.zeros(width.saturating_sub(len + 1))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// (kind, payload) of every atom in `bytes`, which must be a whole number of atoms.
    fn atoms(bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < bytes.len() {
            let size = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            assert!(
                size >= 8 && pos + size <= bytes.len(),
                "atom at {pos} has a bad size {size}"
            );
            out.push((
                bytes[pos + 4..pos + 8].try_into().unwrap(),
                &bytes[pos + 8..pos + size],
            ));
            pos += size;
        }
        out
    }

    fn child<'a>(payload: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
        atoms(payload)
            .into_iter()
            .find(|(k, _)| k == kind)
            .map(|(_, p)| p)
            .unwrap_or_else(|| {
                panic!("no {} atom", String::from_utf8_lossy(kind));
            })
    }

    fn be32(bytes: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn movie_is_a_well_formed_quicktime_file() {
        let frame = b"\xFF\xD8 pretend this is a JPEG \xFF\xD9".to_vec();
        let created = UNIX_EPOCH + Duration::from_secs(1_793_000_000);
        let movie = photo_jpeg_movie(&frame, 320, 180, 3, created);

        let top = atoms(&movie);
        let kinds: Vec<&[u8; 4]> = top.iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, vec![b"ftyp", b"mdat", b"moov"]);
        assert_eq!(&top[0].1[..4], b"qt  ");
        assert_eq!(top[1].1, frame.as_slice());

        let moov = top[2].1;
        let mvhd = child(moov, b"mvhd");
        assert_eq!(mvhd.len(), 100);
        assert_eq!(be32(mvhd, 4), 1_793_000_000 + 2_082_844_800);
        assert_eq!(be32(mvhd, 12), TIMESCALE);
        assert_eq!(be32(mvhd, 16), 3 * TIMESCALE);

        let trak = child(moov, b"trak");
        let tkhd = child(trak, b"tkhd");
        assert_eq!(tkhd.len(), 84);
        assert_eq!(be32(tkhd, 76) >> 16, 320);
        assert_eq!(be32(tkhd, 80) >> 16, 180);

        let mdia = child(trak, b"mdia");
        assert_eq!(child(mdia, b"mdhd").len(), 24);
        assert_eq!(&child(mdia, b"hdlr")[8..12], b"vide");
        let minf = child(mdia, b"minf");
        child(minf, b"vmhd");
        child(child(minf, b"dinf"), b"dref");
        let stbl = child(minf, b"stbl");

        let stsd = child(stbl, b"stsd");
        let entries = atoms(&stsd[8..]);
        assert_eq!(entries.len(), 1);
        assert_eq!(&entries[0].0, b"jpeg");
        assert_eq!(
            entries[0].1.len(),
            78,
            "video sample description is 86 bytes with its header"
        );

        let stsz = child(stbl, b"stsz");
        assert_eq!(be32(stsz, 12) as usize, frame.len());
        let stco = child(stbl, b"stco");
        let offset = be32(stco, 8) as usize;
        assert_eq!(
            &movie[offset..offset + frame.len()],
            frame.as_slice(),
            "chunk offset points at the frame"
        );
        assert_eq!(be32(child(stbl, b"stts"), 12), 3 * TIMESCALE);
    }

    #[test]
    fn pascal_strings_are_padded_and_truncated() {
        assert_eq!(Fields::new().pascal("ab", 5).0, vec![2, b'a', b'b', 0, 0]);
        assert_eq!(
            Fields::new().pascal("abcdef", 4).0,
            vec![3, b'a', b'b', b'c']
        );
    }

    #[test]
    fn times_before_1970_clamp_to_the_unix_epoch() {
        assert_eq!(
            quicktime_time(UNIX_EPOCH - Duration::from_secs(10)),
            2_082_844_800
        );
    }
}
