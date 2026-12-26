//! WebP-compressed TIFF strips and tiles (Compression 50001), checked before the `tiff` crate
//! decodes them: it allocates what a chunk's WebP header claims, up to 16,384 pixels a side (1 GiB),
//! whatever the tile's own size and the decoder's limits.

use std::io::{Read, Seek, SeekFrom};

use tiff::decoder::Decoder;
use tiff::tags::Tag;

use crate::{DataError, Result};

/// The TIFF compression code of WebP.
const COMPRESSION: u16 = 50001;

/// The bytes that give a WebP picture's size: the RIFF header, and its first chunk's.
const HEADER_BYTES: u64 = 30;

/// Cap on RIFF sub-chunks scanned in an extended (`VP8X`) WebP stream.
const MAX_SUBCHUNKS: usize = 256;

/// Whether the decoder's current image is WebP-compressed.
pub(crate) fn is_webp<R: Read + Seek>(dec: &mut Decoder<R>) -> bool {
    dec.find_tag_unsigned::<u16>(Tag::Compression).ok().flatten() == Some(COMPRESSION)
}

/// Refuses chunk `index` (a strip or tile) of the decoder's current image when its WebP picture is
/// larger than the chunk, as libtiff does. For extended (`VP8X`) streams, nested `VP8 `, `VP8L`
/// and `ANMF` frame headers are checked as well, because `image-webp` allocates a nested `VP8 `
/// keyframe's Y/U/V buffers before comparing them with the `VP8X` canvas. A stream whose top-level
/// header isn't recognised is left to the decoder: `image-webp`'s `WebPDecoder::new` requires
/// `RIFF`, `WEBP`, and a `VP8 `, `VP8L` or `VP8X` first chunk (30, 25 or 30 bytes) and returns an
/// error before `tiff`'s `WebPReader` allocates. `table` keeps the image's chunk offsets from one
/// call to the next.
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
    if let Some((pw, ph)) = size(&head) {
        check_fit(pw, ph, cw, ch)?;
        if head.get(12..16) == Some(b"VP8X") {
            let end = offset.saturating_add(count);
            if let Some(vp8x_len) = u32_le(&head, 16).map(u64::from)
                && let Some(start) = offset.checked_add(20).and_then(|n| n.checked_add(vp8x_len)).and_then(|n| n.checked_add(vp8x_len & 1))
            {
                let mut seen = 0usize;
                check_extended(r, start, end, cw, ch, &mut seen)?;
            }
        }
    }
    Ok(())
}

/// Refuses dimensions `(pw, ph)` that exceed the chunk's `(cw, ch)`.
fn check_fit(pw: u32, ph: u32, cw: u32, ch: u32) -> Result<()> {
    if pw > cw || ph > ch {
        return Err(DataError::Format(format!(
            "GeoTIFF: a WebP picture of {pw} × {ph} pixels is stored in a strip or tile of {cw} × {ch}: the file is damaged"
        )));
    }
    Ok(())
}

/// Walks RIFF chunks after `VP8X` in `start..end`, refusing nested `VP8 `, `VP8L` or `ANMF`
/// frames larger than `(cw, ch)` before the decoder allocates for them.
fn check_extended<R: Read + Seek>(r: &mut R, start: u64, end: u64, cw: u32, ch: u32, seen: &mut usize) -> Result<()> {
    let mut pos = start;
    while pos.saturating_add(8) <= end {
        if *seen >= MAX_SUBCHUNKS {
            return Err(DataError::Format("GeoTIFF: a WebP picture has too many chunks to check: the file is damaged".into()));
        }
        *seen += 1;
        let Some((fourcc, len)) = read_chunk_header(r, pos)? else {
            break;
        };
        let pstart = pos + 8;
        let pend = pstart.saturating_add(len).min(end);
        match &fourcc {
            b"VP8 " => check_vp8_at(r, pstart, pend, cw, ch)?,
            b"VP8L" => check_vp8l_at(r, pstart, pend, cw, ch)?,
            b"ANMF" => check_anmf(r, pstart, pend, cw, ch, seen)?,
            _ => {}
        }
        let Some(next) = pstart.checked_add(len).and_then(|n| n.checked_add(len & 1)) else {
            break;
        };
        pos = next;
    }
    Ok(())
}

/// Checks an `ANMF` animation frame's header dimensions and nested bitstream chunks (`VP8 `,
/// `VP8L`, and any chunk following `ALPH`, which `image-webp` decodes as `VP8 `).
fn check_anmf<R: Read + Seek>(r: &mut R, pstart: u64, pend: u64, cw: u32, ch: u32, seen: &mut usize) -> Result<()> {
    if pend < pstart.saturating_add(16) {
        return Ok(());
    }
    let header = read_prefix(r, pstart, 16)?;
    if let (Some(fw), Some(fh)) = (u24_le(&header, 6), u24_le(&header, 9)) {
        check_fit(fw + 1, fh + 1, cw, ch)?;
    }
    let mut pos = pstart + 16;
    let mut after_alph = false;
    while pos.saturating_add(8) <= pend {
        if *seen >= MAX_SUBCHUNKS {
            return Err(DataError::Format("GeoTIFF: a WebP picture has too many chunks to check: the file is damaged".into()));
        }
        *seen += 1;
        let Some((fourcc, len)) = read_chunk_header(r, pos)? else {
            break;
        };
        let sub_start = pos + 8;
        let sub_end = sub_start.saturating_add(len).min(pend);
        match &fourcc {
            b"ALPH" => after_alph = true,
            b"VP8 " => {
                check_vp8_at(r, sub_start, sub_end, cw, ch)?;
                after_alph = false;
            }
            b"VP8L" if !after_alph => check_vp8l_at(r, sub_start, sub_end, cw, ch)?,
            _ if after_alph => {
                check_vp8_at(r, sub_start, sub_end, cw, ch)?;
                after_alph = false;
            }
            _ => {}
        }
        let Some(next) = sub_start.checked_add(len).and_then(|n| n.checked_add(len & 1)) else {
            break;
        };
        pos = next;
    }
    Ok(())
}

/// Reads an 8-byte RIFF chunk header at `pos`, returning `None` on short read.
fn read_chunk_header<R: Read + Seek>(r: &mut R, pos: u64) -> Result<Option<([u8; 4], u64)>> {
    let bytes = read_prefix(r, pos, 8)?;
    let (Some(fourcc), Some(len)) = (bytes.get(..4).and_then(|s| s.try_into().ok()), u32_le(&bytes, 4)) else {
        return Ok(None);
    };
    Ok(Some((fourcc, u64::from(len))))
}

/// Reads up to `n` bytes starting at `pos`.
fn read_prefix<R: Read + Seek>(r: &mut R, pos: u64, n: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.seek(SeekFrom::Start(pos)).and_then(|_| r.take(n).read_to_end(&mut buf)).map_err(|e| DataError::Format(format!("GeoTIFF: {e}")))?;
    Ok(buf)
}

/// Checks a `VP8 ` keyframe payload's dimensions against `(cw, ch)`.
fn check_vp8_at<R: Read + Seek>(r: &mut R, pstart: u64, pend: u64, cw: u32, ch: u32) -> Result<()> {
    let buf = read_prefix(r, pstart, pend.saturating_sub(pstart).min(10))?;
    if let Some((pw, ph)) = vp8_size(&buf) {
        check_fit(pw, ph, cw, ch)?;
    }
    Ok(())
}

/// Checks a `VP8L` payload's dimensions against `(cw, ch)`.
fn check_vp8l_at<R: Read + Seek>(r: &mut R, pstart: u64, pend: u64, cw: u32, ch: u32) -> Result<()> {
    let buf = read_prefix(r, pstart, pend.saturating_sub(pstart).min(5))?;
    if let Some((pw, ph)) = vp8l_size(&buf) {
        check_fit(pw, ph, cw, ch)?;
    }
    Ok(())
}

fn u24_le(bytes: &[u8], i: usize) -> Option<u32> {
    let b = |k: usize| bytes.get(k).copied().map(u32::from);
    Some(b(i)? | b(i + 1)? << 8 | b(i + 2)? << 16)
}

fn u32_le(bytes: &[u8], i: usize) -> Option<u32> {
    bytes.get(i..i + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes)
}

/// Width and height of a `VP8 ` keyframe payload's 10-byte header, `None` when it isn't one.
fn vp8_size(payload: &[u8]) -> Option<(u32, u32)> {
    if payload.first()? & 1 != 0 || payload.get(3..6)? != [0x9D, 0x01, 0x2A] {
        return None;
    }
    let u16_le = |i: usize| Some(u32::from(*payload.get(i)?) | u32::from(*payload.get(i + 1)?) << 8);
    Some((u16_le(6)? & 0x3FFF, u16_le(8)? & 0x3FFF))
}

/// Width and height of a `VP8L` payload's 5-byte header, `None` when it isn't one.
fn vp8l_size(payload: &[u8]) -> Option<(u32, u32)> {
    if *payload.first()? != 0x2F {
        return None;
    }
    let bits = u32_le(payload, 1)?;
    Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
}

/// The width and height a WebP file's first bytes give, `None` where they aren't one's.
fn size(head: &[u8]) -> Option<(u32, u32)> {
    if head.get(..4)? != b"RIFF" || head.get(8..12)? != b"WEBP" {
        return None;
    }
    match head.get(12..16)? {
        b"VP8X" => Some((u24_le(head, 24)? + 1, u24_le(head, 27)? + 1)),
        b"VP8L" => vp8l_size(head.get(20..)?),
        b"VP8 " => vp8_size(head.get(20..)?),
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
        // The unmodified fixture still reads cleanly.
        let ok = super::super::geotiff::read(std::io::Cursor::new(FILE), "webp").unwrap();
        assert_eq!((ok.width, ok.height), (16, 16));
        let mut bytes = FILE.to_vec();
        let at = bytes.windows(4).position(|w| w == b"VP8L").unwrap() + 9;
        bytes[at..at + 3].fill(0xFF);
        bytes[at + 3] |= 0x0F;
        let e = super::super::geotiff::read(std::io::Cursor::new(bytes), "webp").unwrap_err().to_string();
        assert!(e.contains("16384 × 16384"), "{e}");
    }

    /// A `VP8X` stream claiming a 16 × 16 canvas with a nested 16,383 × 16,383 `VP8 ` keyframe (at
    /// top level or inside an `ANMF` animation frame) is refused before `image-webp` allocates the
    /// keyframe's Y/U/V buffers.
    #[test]
    fn nested_vp8_larger_than_its_tile_is_refused() {
        let riff = |chunks: &[(&[u8; 4], &[u8])]| {
            let mut body = b"WEBP".to_vec();
            for (fourcc, payload) in chunks {
                body.extend_from_slice(*fourcc);
                body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
                body.extend_from_slice(payload);
                if payload.len() % 2 == 1 {
                    body.push(0);
                }
            }
            let mut out = b"RIFF".to_vec();
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&body);
            out
        };
        let vp8x_16x16 = [0, 0, 0, 0, 15, 0, 0, 15, 0, 0];
        let huge_vp8 = [0, 0, 0, 0x9D, 0x01, 0x2A, 0xFF, 0x3F, 0xFF, 0x3F];

        // Top-level VP8 inside VP8X.
        let stream = riff(&[(b"VP8X", &vp8x_16x16), (b"VP8 ", &huge_vp8)]);
        let mut seen = 0;
        let mut cur = std::io::Cursor::new(&stream);
        let e = check_extended(&mut cur, 30, stream.len() as u64, 16, 16, &mut seen).unwrap_err().to_string();
        assert!(e.contains("16383 × 16383"), "{e}");

        // Nested VP8 inside ANMF (with a 16 × 16 ANMF header).
        let mut anmf = vec![0, 0, 0, 0, 0, 0, 15, 0, 0, 15, 0, 0, 0, 0, 0, 0];
        anmf.extend_from_slice(b"VP8 ");
        anmf.extend_from_slice(&(huge_vp8.len() as u32).to_le_bytes());
        anmf.extend_from_slice(&huge_vp8);
        let animated = riff(&[(b"VP8X", &vp8x_16x16), (b"ANMF", &anmf)]);
        let mut seen = 0;
        let mut cur = std::io::Cursor::new(&animated);
        let e = check_extended(&mut cur, 30, animated.len() as u64, 16, 16, &mut seen).unwrap_err().to_string();
        assert!(e.contains("16383 × 16383"), "{e}");

        // Nested VP8 following ALPH inside ANMF (even under a non-VP8 FourCC).
        let mut anmf_alph = vec![0, 0, 0, 0, 0, 0, 15, 0, 0, 15, 0, 0, 0, 0, 0, 0];
        anmf_alph.extend_from_slice(b"ALPH");
        anmf_alph.extend_from_slice(&1u32.to_le_bytes());
        anmf_alph.extend_from_slice(&[0, 0]);
        anmf_alph.extend_from_slice(b"JUNK");
        anmf_alph.extend_from_slice(&(huge_vp8.len() as u32).to_le_bytes());
        anmf_alph.extend_from_slice(&huge_vp8);
        let animated_alph = riff(&[(b"VP8X", &vp8x_16x16), (b"ANMF", &anmf_alph)]);
        let mut seen = 0;
        let mut cur = std::io::Cursor::new(&animated_alph);
        let e = check_extended(&mut cur, 30, animated_alph.len() as u64, 16, 16, &mut seen).unwrap_err().to_string();
        assert!(e.contains("16383 × 16383"), "{e}");

        // A well-sized nested VP8 passes.
        let small_vp8 = [0, 0, 0, 0x9D, 0x01, 0x2A, 16, 0, 16, 0];
        let ok = riff(&[(b"VP8X", &vp8x_16x16), (b"VP8 ", &small_vp8)]);
        let mut seen = 0;
        let mut cur = std::io::Cursor::new(&ok);
        check_extended(&mut cur, 30, ok.len() as u64, 16, 16, &mut seen).unwrap();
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
