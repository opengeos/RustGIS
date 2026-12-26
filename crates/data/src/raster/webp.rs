//! WebP-compressed TIFF strips and tiles (Compression 50001), checked before the `tiff` crate
//! decodes them: it allocates what a chunk's WebP header claims, up to 16,383 pixels a side (1 GiB),
//! whatever the tile's own size and the decoder's limits.

use std::io::{Read, Seek, SeekFrom};

use tiff::decoder::Decoder;
use tiff::tags::Tag;

use crate::{DataError, Result};

/// The TIFF compression code of WebP.
const COMPRESSION: u16 = 50001;

/// The bytes that give a WebP picture's size: the RIFF header, and its first chunk's.
const HEADER_BYTES: u64 = 30;

/// Whether the decoder's current image is WebP-compressed.
pub(crate) fn is_webp<R: Read + Seek>(dec: &mut Decoder<R>) -> bool {
    dec.find_tag_unsigned::<u16>(Tag::Compression).ok().flatten() == Some(COMPRESSION)
}

/// Refuses chunk `index` (a strip or tile) of the decoder's current image when its WebP picture is
/// larger than the chunk, as libtiff does. One whose header can't be read is left to the decoder,
/// which refuses it before it allocates. `table` keeps the image's chunk offsets from one call to
/// the next.
pub(crate) fn check<R: Read + Seek>(dec: &mut Decoder<R>, index: u32, table: &mut super::lerc::Table) -> Result<()> {
    let (w, h) = dec.dimensions().map_err(|e| DataError::Format(format!("GeoTIFF: {e}")))?;
    let tag = |dec: &mut Decoder<R>, t: Tag| dec.find_tag_unsigned::<u32>(t).ok().flatten();
    let tile_width = tag(dec, Tag::TileWidth);
    let (cw, ch) = match tile_width {
        Some(tw) => (tw, tag(dec, Tag::TileLength).unwrap_or(0)),
        None => (w, tag(dec, Tag::RowsPerStrip).unwrap_or(h).min(h)),
    };
    let (offset, count) = table.get(dec, tile_width.is_some(), index)?;
    let r = dec.inner();
    let mut head = Vec::new();
    r.seek(SeekFrom::Start(offset))
        .and_then(|_| r.take(count.min(HEADER_BYTES)).read_to_end(&mut head))
        .map_err(|e| DataError::Format(format!("GeoTIFF: {e}")))?;
    match size(&head) {
        Some((pw, ph)) if pw > cw || ph > ch => Err(DataError::Format(format!(
            "GeoTIFF: a WebP picture of {pw} × {ph} pixels is stored in a strip or tile of {cw} × {ch}: the file is damaged"
        ))),
        _ => Ok(()),
    }
}

/// The width and height a WebP file's first bytes give, `None` where they aren't one's.
fn size(head: &[u8]) -> Option<(u32, u32)> {
    let byte = |i: usize| head.get(i).copied().map(u32::from);
    let u24 = |i: usize| Some(byte(i)? | byte(i + 1)? << 8 | byte(i + 2)? << 16);
    if head.get(..4)? != b"RIFF" || head.get(8..12)? != b"WEBP" {
        return None;
    }
    match head.get(12..16)? {
        b"VP8X" => Some((u24(24)? + 1, u24(27)? + 1)),
        b"VP8L" => {
            let bits = u24(21)? | byte(24)? << 24;
            Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1))
        }
        b"VP8 " => Some((u24(26)? & 0x3FFF, (byte(28)? | byte(29)? << 8) & 0x3FFF)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &[u8] = include_bytes!("../../tests/data/webp_lossless.tif");

    /// A tile whose WebP header claims 16,384 × 16,384 pixels, in an image of 16 × 16, is refused by
    /// its size: the decoder would allocate for the claim first. (The header is VP8L's: a signature
    /// byte, then 14 bits of width and of height, each less one.)
    #[test]
    fn a_picture_larger_than_its_tile_is_refused() {
        let mut bytes = FILE.to_vec();
        let at = bytes.windows(4).position(|w| w == b"VP8L").unwrap() + 9;
        bytes[at..at + 3].fill(0xFF);
        bytes[at + 3] |= 0x0F;
        let e = super::super::geotiff::read(std::io::Cursor::new(bytes), "webp").unwrap_err().to_string();
        assert!(e.contains("16384 × 16384"), "{e}");
    }

    /// The three kinds of header, as `cwebp` writes them, and bytes that are none.
    #[test]
    fn sizes_are_read_from_each_kind_of_header() {
        let file = |kind: &[u8; 4], rest: &[u8]| [b"RIFF\0\0\0\0WEBP", &kind[..], &[0; 4], rest].concat();
        // 300 × 200: a 24-bit canvas less one; 14 bits each less one; 14 bits each.
        assert_eq!(size(&file(b"VP8X", &[0, 0, 0, 0, 0x2B, 1, 0, 0xC7, 0, 0])), Some((300, 200)));
        assert_eq!(size(&file(b"VP8L", &[0x2F, 0x2B, 0xC1, 0x31, 0])), Some((300, 200)));
        assert_eq!(size(&file(b"VP8 ", &[0, 0, 0, 0x9D, 1, 0x2A, 0x2C, 1, 0xC8, 0])), Some((300, 200)));
        assert_eq!(size(&file(b"VP8L", &[0x2F, 0x2B])), None);
        assert_eq!(size(b"II*\0"), None);
    }
}
