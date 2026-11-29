//! Shared Shapefile character encoding selection for whole-file and streamed reads.

use std::path::{Path, PathBuf};

use encoding_rs as rs;
use shapefile::dbase::{CodePageMark, UnicodeLossy, encoding::DynEncoding};

pub(crate) const MAX_CODE_PAGE_BYTES: usize = 1024;

/// Keep the selection thread-safe; dbase's dynamic decoder is created per read because it
/// is `Send` but not `Sync`, whereas feature sources can be shared between readers.
pub(crate) enum DbfEncoding {
    Standard(&'static rs::Encoding),
    Oem(CodePageMark),
    Utf8,
}

impl DbfEncoding {
    /// Create a per-read decoder, preserving leading U+FEFF and replacing malformed
    /// bytes for UTF-8 field names and values regardless of the metadata source.
    pub(crate) fn decoder(&self) -> DynEncoding {
        match self {
            // DBF fields are not standalone files: preserve a leading U+FEFF as
            // content instead of letting EncodingRs strip it as a UTF-8 signature.
            Self::Standard(encoding) if *encoding == rs::UTF_8 => UnicodeLossy.into(),
            Self::Standard(encoding) => shapefile::dbase::encoding::EncodingRs::from(*encoding).into(),
            Self::Oem(mark) => mark.to_encoding().unwrap_or_else(|| UnicodeLossy.into()),
            Self::Utf8 => UnicodeLossy.into(),
        }
    }

    /// Whether `text` holds bytes this encoding can't read. Its decoder puts U+FFFD in place of
    /// them without a word, so the read counts them itself ([`text_notices`]). It asks the decoder
    /// `dbase` calls, so a count is of the values that were replaced. A DOS page gives every
    /// byte a character, so nothing is.
    pub(crate) fn malformed(&self, text: &[u8]) -> bool {
        match self {
            Self::Standard(encoding) if *encoding != rs::UTF_8 => !text.is_ascii() && encoding.decode(text).2,
            Self::Standard(_) | Self::Utf8 => std::str::from_utf8(text).is_err(),
            Self::Oem(_) => false,
        }
    }

    /// The name of the encoding, for the notices of text it can't read.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Standard(encoding) => encoding.name(),
            Self::Oem(mark) => match mark {
                CodePageMark::CP437 => "DOS 437",
                CodePageMark::CP850 => "DOS 850",
                CodePageMark::CP852 => "DOS 852",
                CodePageMark::CP861 => "DOS 861",
                CodePageMark::CP865 => "DOS 865",
                _ => "a DOS code page",
            },
            Self::Utf8 => "UTF-8",
        }
    }

    fn is_single_byte(&self) -> bool {
        match self {
            Self::Standard(encoding) => encoding.is_single_byte(),
            Self::Oem(_) => true,
            Self::Utf8 => false,
        }
    }

    fn from_number(number: u16) -> Option<Self> {
        // DOS 437, 850, 852, 861 and 865 go to dbase's OEM adapter; DOS 866 and the other pages
        // decoded here keep encoding_rs, because dbase's yore adapter is strict for those and can
        // discard records containing malformed text. Any other page isn't decoded (`None`).
        let encoding = match number {
            437 => return Some(Self::Oem(CodePageMark::CP437)),
            850 => return Some(Self::Oem(CodePageMark::CP850)),
            852 => return Some(Self::Oem(CodePageMark::CP852)),
            861 => return Some(Self::Oem(CodePageMark::CP861)),
            865 => return Some(Self::Oem(CodePageMark::CP865)),
            866 => rs::IBM866,
            874 => rs::WINDOWS_874,
            932 => rs::SHIFT_JIS,
            936 => rs::GBK,
            949 => rs::EUC_KR,
            950 => rs::BIG5,
            10000 => rs::MACINTOSH,
            // WHATWG's x-mac-cyrillic is Mac Ukrainian (10017): the same Cyrillic letters as
            // Mac Cyrillic, and the nearest encoding there is.
            10007 => rs::X_MAC_CYRILLIC,
            1250..=1258 => return Self::from_label(&format!("windows-{number}")),
            65001 => rs::UTF_8,
            _ => return None,
        };
        Some(Self::Standard(encoding))
    }

    fn from_label(label: &str) -> Option<Self> {
        // dbase's name lookup with both decoder features enabled falls back to CP1252
        // for unknown labels. Resolve explicitly so unusable metadata is reported.
        let encoding = rs::Encoding::for_label(label.as_bytes())?;
        // UTF-16 and replacement encodings cannot represent DBF's ASCII padding and
        // NUL-terminated field names. Treat these labels as unsupported metadata.
        encoding.is_ascii_compatible().then_some(Self::Standard(encoding))
    }

    fn from_name(name: &str) -> Option<Self> {
        let upper = name.to_ascii_uppercase();
        if let Some(suffix) = upper.strip_prefix("8859") {
            return Self::from_label(&format!("iso-8859-{}", suffix.strip_prefix('-').unwrap_or(suffix)));
        }
        let prefixed = ["CP", "IBM", "OEM", "WINDOWS", "ANSI"].into_iter().find_map(|prefix| upper.strip_prefix(prefix));
        let number = match prefixed {
            Some(suffix) => suffix.strip_prefix('-').unwrap_or(suffix).trim(),
            None => &upper,
        }
        .parse::<u16>();
        match number {
            Ok(number) => Self::from_number(number),
            Err(_) => Self::from_label(&upper),
        }
    }
}

/// The code page a `.dbf`'s language driver ID (byte 29) names: the language driver table as GDAL's
/// Shapefile driver reads it (#1079), with dbase's own entries. `0x57`, which GDAL reads as
/// ISO-8859-1, is Windows-1252, its superset, as the shapefile code page documentation has it.
/// `None` for an ID no table names.
fn ldid_code_page(ldid: u8) -> Option<u16> {
    Some(match ldid {
        0x01 | 0x09 | 0x0B | 0x0D | 0x0F | 0x11 | 0x15 | 0x18 | 0x19 | 0x1B => 437,
        0x02 | 0x0A | 0x0E | 0x10 | 0x12 | 0x14 | 0x16 | 0x1A | 0x1D | 0x25 | 0x37 => 850,
        0x03 | 0x57 | 0x58 | 0x59 => 1252,
        0x04 => 10000,
        0x08 | 0x17 | 0x66 => 865,
        0x13 | 0x7B => 932,
        0x1C | 0x6C => 863,
        0x1F | 0x22 | 0x23 | 0x40 | 0x64 | 0x87 => 852,
        0x24 => 860,
        0x26 | 0x65 => 866,
        0x4D | 0x7A => 936,
        0x4E | 0x79 => 949,
        0x4F | 0x78 => 950,
        0x50 | 0x7C => 874,
        0x67 => 861,
        0x68 => 895,
        0x69 => 620,
        0x6A | 0x86 => 737,
        0x6B | 0x88 => 857,
        0x7D => 1255,
        0x7E => 1256,
        0x96 => 10007,
        0x97 => 10029,
        0xC8 => 1250,
        0xC9 => 1251,
        0xCA => 1254,
        0xCB => 1253,
        0xCC => 1257,
        0xF0 => 65001,
        _ => return None,
    })
}

/// The decoder selected for a table and the checks that its declaration requires.
pub(crate) struct EncodingChoice {
    pub encoding: DbfEncoding,
    /// Why a write that keeps the original declarations would be unsafe.
    #[cfg(not(target_arch = "wasm32"))]
    pub refusal: Option<String>,
    /// A single-byte .cst may conceal UTF-8 text left by a writer that ignored it.
    pub check_utf8: bool,
}

impl EncodingChoice {
    fn new(encoding: DbfEncoding, check_utf8: bool, _refusal: Option<String>) -> Self {
        Self {
            encoding,
            check_utf8,
            #[cfg(not(target_arch = "wasm32"))]
            refusal: _refusal,
        }
    }
}

/// Selects the first usable declaration, with the tradeoffs of the .cst fallback
/// reported here so whole-file and in-place reads use the same precedence.
pub(crate) fn encoding(cpg: Option<&[u8]>, cst: Option<&[u8]>, ldid: u8, notes: &mut crate::loss::Notes) -> EncodingChoice {
    use crate::loss::{LossCode, Note};

    if let Some(encoding) = sidecar_encoding(cpg) {
        return EncodingChoice::new(encoding, false, None);
    }
    let page = ldid_code_page(ldid);
    let resolved = page.and_then(DbfEncoding::from_number);
    if let Some((label, encoding)) =
        cst.and_then(sidecar_label).and_then(|label| DbfEncoding::from_name(label).map(|encoding| (label, encoding)))
    {
        let chosen = format!("Shapefile: code page taken from the .cst ({label:?}, read as {})", encoding.name());
        let conflict = resolved.filter(|other| other.name() != encoding.name());
        let refusal = if let Some(other) = conflict {
            let message = format!("{chosen}; 1 encoding conflict with .dbf language driver 0x{ldid:02X} ({})", other.name());
            notes.push(Note::loss(LossCode::ChangedEncoding, &message));
            Some(format!("{message}; reconcile the .dbf and .cst encoding declarations, then add the file again"))
        } else {
            notes.push(chosen);
            None
        };
        let refusal = if cpg.is_some() {
            notes.push("Shapefile: unsupported or empty .cpg; using the .cst");
            Some("its .cpg is unsupported or empty; repair or remove it, then add the file again".into())
        } else {
            refusal
        };
        let check_utf8 = encoding.is_single_byte();
        return EncodingChoice::new(encoding, check_utf8, refusal);
    }
    let unusable = match (cpg, cst) {
        (Some(_), Some(_)) => Some(".cpg and .cst"),
        (Some(_), None) => Some(".cpg"),
        (None, Some(_)) => Some(".cst"),
        (None, None) => None,
    };
    let refusal = unusable.map(|sidecars| {
        let unreadable = if cst.is_some() { " (including unreadable declarations)" } else { "" };
        let text = format!("Shapefile: unsupported or empty {sidecars}{unreadable}; using the .dbf code page, or UTF-8 if unavailable");
        notes.push(if ldid == 0 { Note::loss(LossCode::AssumedEncoding, text) } else { Note::plain(text) });
        format!("unsupported or empty {sidecars}; repair or remove the declaration, then add the file again")
    });
    if ldid == 0 || resolved.is_some() {
        return EncodingChoice::new(resolved.unwrap_or(DbfEncoding::Utf8), false, refusal);
    }
    let named = page.map_or_else(String::new, |p| match page_name(p) {
        Some(name) => format!(" (code page {p}, {name})"),
        None => format!(" (code page {p})"),
    });
    let message = format!("Shapefile: unsupported .dbf code page 0x{ldid:02X}{named}; using UTF-8");
    notes.push(Note::loss(LossCode::AssumedEncoding, &message));
    EncodingChoice::new(DbfEncoding::Utf8, false, refusal.or(Some(message)))
}

/// A label small enough to be a declaration, in one of the code pages a DBF can use.
pub(crate) fn sidecar_encoding(bytes: Option<&[u8]>) -> Option<DbfEncoding> {
    DbfEncoding::from_name(sidecar_label(bytes?)?)
}

/// Decodes the bounded label itself without changing its spelling for diagnostics.
fn sidecar_label(bytes: &[u8]) -> Option<&str> {
    let bytes = (bytes.len() <= MAX_CODE_PAGE_BYTES).then_some(bytes)?;
    Some(std::str::from_utf8(bytes).ok()?.trim().trim_start_matches('\u{feff}').trim())
}

/// The name of a code page a language driver may name and RustGIS can't decode, for the note.
fn page_name(page: u16) -> Option<&'static str> {
    Some(match page {
        620 => "DOS Polish (Mazovia)",
        737 => "DOS Greek",
        857 => "DOS Turkish",
        860 => "DOS Portuguese",
        863 => "DOS French Canadian",
        895 => "DOS Czech (Kamenický)",
        10029 => "Mac Central European",
        _ => return None,
    })
}

/// The end of each note of text that isn't UTF-8: why a `.dbf`'s text was read as UTF-8, and what
/// names another encoding. A usable `.cpg` or `.cst` comes before the DBF language driver, so
/// at this point no `.cpg` or `.cst` file names another encoding RustGIS reads.
pub(crate) const NO_OTHER_ENCODING: &str =
    "no .cpg or .cst file names another encoding RustGIS reads (a .cpg or .cst file containing 950 names Big5)";

/// The end of each note of text that isn't valid in `encoding`: for UTF-8, why the text was read as
/// it ([`NO_OTHER_ENCODING`]); for another, that the file declares it.
pub(crate) fn cause(encoding: &str) -> String {
    if encoding == "UTF-8" {
        NO_OTHER_ENCODING.to_string()
    } else {
        format!("the .cpg, .cst or the .dbf's language driver declares {encoding}")
    }
}

/// What opening a `.dbf` says of its field names that aren't valid in its `encoding` ([`text_notices`]),
/// naming the first five by their column (from 1). `None` when there are none.
pub(crate) fn not_utf8_names_note(columns: &[usize], encoding: &str) -> Option<crate::loss::Note> {
    let (what, label) = match columns.len() {
        0 => return None,
        1 => (format!("1 field name isn't valid {encoding} and was"), "field"),
        n => (format!("{n} field names aren't valid {encoding} and were"), "fields"),
    };
    let named: Vec<String> = columns.iter().take(5).map(usize::to_string).collect();
    let more = if columns.len() > 5 { format!(" and {} more", columns.len() - 5) } else { String::new() };
    let text = format!(
        "Shapefile: {what} read with U+FFFD in place of the bytes that can't be read, in {label} {}{more}; {}",
        named.join(", "),
        cause(encoding)
    );
    Some(crate::loss::Note::loss(crate::loss::LossCode::ChangedEncoding, text))
}

/// What a `.dbf` holds that isn't valid in its `encoding`: which of its field names (by column, from
/// 1), and for each column by its position how many of its text values. `dbase` reads them with
/// U+FFFD in place of those bytes and doesn't say so. They are counted on the bytes, since U+FFFD in
/// the text read can also be what the file holds. The values are the ones `dbase` decodes as text: a
/// character (`C`) column's, up to a NUL, in the rows the header counts that aren't marked deleted
/// (a row the read then leaves out as unreadable is counted too). It doesn't look at Cancel: it is
/// one pass over a file that is read whole, so of at most [`crate::io::max_bytes`].
pub(crate) fn text_notices(dbf: &[u8], encoding: &DbfEncoding, check_utf8: bool) -> (Vec<usize>, Vec<usize>, Option<crate::loss::Note>) {
    let mut evidence = check_utf8.then(Utf8Evidence::default);
    let (names, values) = inspect_text(dbf, |text| {
        if let Some(evidence) = &mut evidence {
            evidence.observe(text);
        }
        encoding.malformed(text)
    });
    (names, values, evidence.and_then(|evidence| evidence.notice(encoding)))
}

/// Counts suspicious UTF-8 text in a whole DBF, using the same byte ranges as its decoder.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn utf8_under_cst(dbf: &[u8]) -> Utf8Evidence {
    let mut evidence = Utf8Evidence::default();
    inspect_text(dbf, |text| {
        evidence.observe(text);
        false
    });
    evidence
}

/// Evidence that non-ASCII text already uses UTF-8, gathered without retaining the values.
#[derive(Clone, Copy, Default)]
pub(crate) struct Utf8Evidence {
    non_ascii: usize,
    invalid: bool,
}

impl Utf8Evidence {
    pub(crate) fn observe(&mut self, text: &[u8]) {
        if !self.invalid && !text.is_ascii() {
            self.non_ascii += 1;
            self.invalid = std::str::from_utf8(text).is_err();
        }
    }

    /// The count refers only to text visited by this read, which can be a streamed sample.
    pub(crate) fn notice(self, encoding: &DbfEncoding) -> Option<crate::loss::Note> {
        (!self.invalid && self.non_ascii > 0).then(|| {
            crate::loss::Note::loss(
                crate::loss::LossCode::ChangedEncoding,
                format!("Shapefile: all text inspected is valid UTF-8, including {} non-ASCII field names or values; decoded with {} as declared by the .cst", self.non_ascii, encoding.name()),
            )
        })
    }
}

/// Inspects the text bytes of every live DBF row and field name, before NUL padding.
fn inspect_text(dbf: &[u8], mut inspect: impl FnMut(&[u8]) -> bool) -> (Vec<usize>, Vec<usize>) {
    let mut lossy = |text: &[u8]| inspect(text.split(|b| *b == 0).next().unwrap_or(&[]));
    let header_len = usize::from(u16::from_le_bytes([dbf.get(8).copied().unwrap_or(0), dbf.get(9).copied().unwrap_or(0)]));
    let rows = dbf.get(4..8).and_then(|b| <[u8; 4]>::try_from(b).ok()).map_or(0, |b| u32::from_le_bytes(b) as usize);
    let mut names = Vec::new();
    // Each column's width, and whether its values are text.
    let mut columns = Vec::new();
    for start in (32..header_len.min(dbf.len())).step_by(32) {
        let Some(d) = dbf.get(start..start + 32).filter(|d| d.first() != Some(&0x0D)) else { break };
        if d.get(..11).is_some_and(&mut lossy) {
            names.push(columns.len() + 1);
        }
        columns.push((usize::from(d.get(16).copied().unwrap_or(0)), d.get(11) == Some(&b'C')));
    }
    let mut values = vec![0; columns.len()];
    let row_len = 1 + columns.iter().map(|(len, _)| len).sum::<usize>();
    for row in dbf.get(header_len..).unwrap_or(&[]).chunks_exact(row_len).take(rows) {
        if row.first() == Some(&b'*') {
            continue;
        }
        let mut at = 1;
        for ((len, text), count) in columns.iter().zip(&mut values) {
            if *text && row.get(at..at + len).is_some_and(&mut lossy) {
                *count += 1;
            }
            at += len;
        }
    }
    (names, values)
}

/// Makes a `.dbf` header's last-update date (bytes 1–3: years since 1900, month, day) one `dbase`
/// accepts, so a writer that leaves it zero doesn't make the file unreadable (#1272). Nothing reads
/// the date, so a placeholder (1 January of its year) is all it takes; a real date is kept.
pub(crate) fn readable_header_date(dbf: &mut [u8]) {
    if let Some([month, day]) = dbf.get_mut(2..4)
        && (!(1..=12).contains(month) || !(1..=31).contains(day))
    {
        (*month, *day) = (1, 1);
    }
}

/// Marks a `.dbf`'s date (`D`) columns as character columns in its header, so `dbase` hands their
/// bytes over as text for [`date`] to read instead of failing the whole record on a date it can't
/// read (`20260230`, `00000000`). Returns the positions of those columns.
pub(crate) fn dates_as_text(dbf: &mut [u8]) -> Vec<usize> {
    retype_columns(dbf, b'D', b'C')
}

/// Marks a `.dbf`'s floating point (`F`) columns as numeric (`N`) in its header: `dbase` reads the
/// same text of both, but an `F` column only as an `f32`, which rounds `1809878594` to
/// `1809878656` and a latitude after its seventh digit. As `N` it is read as an `f64`, as GDAL does.
pub(crate) fn floats_as_numeric(dbf: &mut [u8]) {
    retype_columns(dbf, b'F', b'N');
}

/// The number of decimal places declared for each field in the `.dbf` header.
pub(crate) fn field_decimals(dbf: &[u8]) -> Vec<u8> {
    let header_len = usize::from(u16::from_le_bytes([dbf.get(8).copied().unwrap_or(0), dbf.get(9).copied().unwrap_or(0)]));
    let mut decimals = Vec::new();
    for start in (32..header_len.min(dbf.len())).step_by(32) {
        if dbf.get(start).is_none_or(|b| *b == 0x0D) {
            break;
        }
        decimals.push(dbf.get(start + 17).copied().unwrap_or(0));
    }
    decimals
}

/// Changes the type of the `.dbf` columns whose type letter is `from` (either case) to `to` in the
/// header, and returns their positions among the columns.
fn retype_columns(dbf: &mut [u8], from: u8, to: u8) -> Vec<usize> {
    let header_len = usize::from(u16::from_le_bytes([dbf.get(8).copied().unwrap_or(0), dbf.get(9).copied().unwrap_or(0)]));
    let mut changed = Vec::new();
    for (k, start) in (32..header_len.min(dbf.len())).step_by(32).enumerate() {
        if dbf.get(start).is_none_or(|b| *b == 0x0D) {
            break;
        }
        if let Some(ty) = dbf.get_mut(start + 11)
            && ty.eq_ignore_ascii_case(&from)
        {
            *ty = to;
            changed.push(k);
        }
    }
    changed
}

/// The records of a `.dbf` marked deleted (`*`), by their position, with their marks cleared so
/// dBASE's reader gives every record the header counts, one for each shape: it passes over a
/// deleted record, which would pair every later shape with the next record. Only the records the
/// header counts that the file holds are looked at.
pub(crate) fn take_deleted(dbf: &mut [u8]) -> Vec<usize> {
    let le16 = |at: usize| Some(usize::from(u16::from_le_bytes([*dbf.get(at)?, *dbf.get(at + 1)?])));
    let (Some(header_len), Some(record_len)) = (le16(8), le16(10)) else { return Vec::new() };
    let count = dbf.get(4..8).and_then(|b| <[u8; 4]>::try_from(b).ok()).map_or(0, u32::from_le_bytes);
    if record_len == 0 {
        return Vec::new();
    }
    let Some(body) = dbf.get_mut(header_len..) else { return Vec::new() };
    let mut deleted = Vec::new();
    for (k, record) in body.chunks_exact_mut(record_len).take(usize::try_from(count).unwrap_or(usize::MAX)).enumerate() {
        if let Some(flag) = record.first_mut().filter(|f| **f == b'*') {
            *flag = b' ';
            deleted.push(k);
        }
    }
    deleted
}

/// A column of a `.dbf` as its header describes it: its name's bytes (up to the first NUL),
/// type letter, length in bytes and decimals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Column {
    pub name: Vec<u8>,
    pub ty: u8,
    pub len: u8,
    pub decimals: u8,
}

#[cfg(not(target_arch = "wasm32"))]
/// A `.dbf` read as its bytes, without decoding a value: its columns, and each record that isn't
/// marked deleted, as the bytes of each of its columns. `None` when the header doesn't describe
/// records that fit the file.
pub(crate) struct RawTable<'a> {
    pub columns: Vec<Column>,
    pub records: Vec<Vec<&'a [u8]>>,
    /// The records marked deleted, which aren't among `records`.
    pub deleted: usize,
}

#[cfg(not(target_arch = "wasm32"))]
/// Reads `dbf` as a [`RawTable`]: what a rewrite is compared with, byte for byte, where a
/// decoded value would hide a difference (text with leading spaces, which a read trims; a code
/// page's bytes).
pub(crate) fn raw_table(dbf: &[u8]) -> Option<RawTable<'_>> {
    let le16 = |at: usize| Some(usize::from(u16::from_le_bytes([*dbf.get(at)?, *dbf.get(at + 1)?])));
    let count = usize::try_from(u32::from_le_bytes(dbf.get(4..8)?.try_into().ok()?)).ok()?;
    let (header_len, record_len) = (le16(8)?, le16(10)?);
    let mut columns = Vec::new();
    for start in (32..header_len.min(dbf.len())).step_by(32) {
        let d = dbf.get(start..start + 32).filter(|d| d.first() != Some(&0x0D));
        let Some(d) = d else { break };
        let name = d.get(..11)?;
        let name = name.get(..name.iter().position(|b| *b == 0).unwrap_or(11))?.to_vec();
        columns.push(Column { name, ty: *d.get(11)?, len: *d.get(16)?, decimals: *d.get(17)? });
    }
    let width: usize = 1 + columns.iter().map(|c| usize::from(c.len)).sum::<usize>();
    if width != record_len || record_len == 0 {
        return None;
    }
    let body = dbf.get(header_len..)?;
    // Every byte must belong to a counted record or the optional EOF marker. A rewrite
    // must not discard uncounted records or other data left past the declared body.
    let trailing = body.get(count.checked_mul(record_len)?..)?;
    if !trailing.is_empty() && trailing != [0x1a] {
        return None;
    }
    let (mut records, mut deleted) = (Vec::new(), 0);
    for record in body.chunks_exact(record_len).take(count) {
        if record.first() == Some(&b'*') {
            deleted += 1;
            continue;
        }
        let mut at = 1;
        let mut values = Vec::with_capacity(columns.len());
        for c in &columns {
            let end = at + usize::from(c.len);
            values.push(record.get(at..end)?);
            at = end;
        }
        records.push(values);
    }
    Some(RawTable { columns, records, deleted })
}

/// A date (`D`) field's value, `YYYYMMDD`: `Ok(None)` when it's blank or zeros, as writers leave
/// a date empty, and `Err(())` when it isn't a date (`20260230`, `2026-3-5`). A year padded with
/// spaces (`   10101`, year 1, as GDAL writes it with `%4d`) is read as the zeros it stands for.
pub(crate) fn date(field: &[u8]) -> std::result::Result<Option<crate::date::Date>, ()> {
    let t = field.trim_ascii();
    if t.is_empty() || t == b"00000000" || field.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    let padded: [u8; 8];
    let t = match <[u8; 8]>::try_from(field) {
        Ok(mut f) if t.len() != 8 => {
            f.iter_mut().take(4).take_while(|b| **b == b' ').for_each(|b| *b = b'0');
            padded = f;
            &padded[..]
        }
        _ => t,
    };
    let [y0, y1, y2, y3, m0, m1, d0, d1] = *t else { return Err(()) };
    let digits = |b: &[u8]| -> std::result::Result<i64, ()> {
        b.iter().try_fold(0i64, |n, c| if c.is_ascii_digit() { Ok(n * 10 + i64::from(c - b'0')) } else { Err(()) })
    };
    crate::date::Date::from_ymd(digits(&[y0, y1, y2, y3])?, digits(&[m0, m1])?, digits(&[d0, d1])?).map(Some).ok_or(())
}

/// All case spellings, in lookup order, without scanning the directory.
const CPG_SPELLINGS: [&str; 8] = ["cpg", "CPG", "Cpg", "cPg", "cpG", "CPg", "CpG", "cPG"];
const CST_SPELLINGS: [&str; 8] = ["cst", "CST", "Cst", "cSt", "csT", "CSt", "CsT", "cST"];

/// Possible code-page sidecars, first .cpg then .cst, beside a Shapefile or a standalone DBF.
pub fn declaration_paths(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    CPG_SPELLINGS.into_iter().chain(CST_SPELLINGS).map(|ext| path.with_extension(ext))
}

/// A declaration and the exact path selected. Empty bytes represent an unreadable declaration,
/// so callers can fall back with the same notice as for an empty file.
pub(crate) struct Declaration {
    pub path: PathBuf,
    pub bytes: Option<Vec<u8>>,
    pub error: Option<std::io::Error>,
}

impl Declaration {
    pub(crate) fn bytes(&self) -> &[u8] {
        self.bytes.as_deref().unwrap_or_default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn leased(&self) -> bool {
        self.error.as_ref().is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    }
}

/// Finds the first regular spelling. A non-file spelling cannot hide a later regular one.
/// If no spelling works, remember the unusable declaration so the read can explain its fallback.
/// A regular .cpg that failed to open or read keeps the same precedence and diagnostic as before.
fn read_declaration(paths: impl Iterator<Item = PathBuf>, cpg: bool, wait: bool) -> crate::Result<Option<Declaration>> {
    use crate::DataError;
    use std::io::{self, Read};
    let mut unusable = None;
    for path in paths {
        let opened = if wait { open_with_lease_retry(&path, cpg) } else { open_declaration(&path).map_err(DataError::from) };
        let file = match opened {
            Ok(Some(file)) => file,
            Ok(None) => {
                unusable.get_or_insert(Declaration { path, bytes: None, error: None });
                continue;
            }
            Err(DataError::Io(e)) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(DataError::Io(error)) if cpg || error.kind() == io::ErrorKind::WouldBlock => {
                return Ok(Some(Declaration { path, bytes: None, error: Some(error) }));
            }
            Err(DataError::Io(error)) => {
                unusable.get_or_insert(Declaration { path, bytes: None, error: Some(error) });
                continue;
            }
            Err(error) => return Err(error),
        };
        if cpg {
            crate::provenance::opened(&path, &file);
        }
        let mut bytes = Vec::new();
        let declaration = match (&file).take(MAX_CODE_PAGE_BYTES as u64 + 1).read_to_end(&mut bytes) {
            Ok(_) => Declaration { path, bytes: Some(bytes), error: None },
            Err(error) => Declaration { path, bytes: None, error: Some(error) },
        };
        if let Some(bytes) = declaration.bytes.as_deref().filter(|b| b.len() <= MAX_CODE_PAGE_BYTES) {
            crate::provenance::buffer(&declaration.path, &file, bytes);
        }
        return Ok(Some(declaration));
    }
    Ok(unusable)
}

/// A nonblocking regular-file open asks a lease holder to release its lease. Keep waiting
/// for a .cpg, as an ordinary open does. An optional .cst gets only a short grace period.
/// Each attempt uses the same safe open and checks Cancel before waiting again.
pub(crate) fn open_with_lease_retry(path: &Path, _cpg: bool) -> crate::Result<Option<std::fs::File>> {
    let first = open_declaration(path);
    #[cfg(unix)]
    {
        use std::io::ErrorKind::WouldBlock;
        use std::time::{Duration, Instant};
        if first.as_ref().is_err_and(|error| error.kind() == WouldBlock) {
            let until = Instant::now() + Duration::from_millis(200);
            loop {
                crate::progress::check()?;
                let wait = if _cpg {
                    Duration::from_millis(20)
                } else {
                    until.saturating_duration_since(Instant::now()).min(Duration::from_millis(20))
                };
                if wait.is_zero() {
                    break;
                }
                std::thread::sleep(wait);
                crate::progress::check()?;
                let attempt = open_declaration(path);
                if !attempt.as_ref().is_err_and(|error| error.kind() == WouldBlock) {
                    return Ok(attempt?);
                }
            }
        }
    }
    Ok(first?)
}

/// Opens a regular declaration only. On Unix, nonblocking open and a descriptor check cover
/// a path swapped for a FIFO between the metadata check and the open.
fn open_declaration(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    if !std::fs::metadata(path)?.is_file() {
        return Ok(None);
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        std::fs::File::from(open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY, Mode::empty())?)
    };
    #[cfg(not(unix))]
    let file = std::fs::File::open(path)?;
    Ok(file.metadata()?.is_file().then_some(file))
}

/// Reads the same bounded declarations for decoding, sync and Publish. A usable .cpg
/// suppresses every lookup of a .cst.
pub(crate) fn read_sidecar_files(path: &Path) -> crate::Result<(Option<Declaration>, Option<Declaration>)> {
    let cpg = read_declaration(declaration_paths(path).take(CPG_SPELLINGS.len()), true, true)?;
    let cst = if sidecar_encoding(cpg.as_ref().map(Declaration::bytes)).is_none() {
        read_declaration(declaration_paths(path).skip(CPG_SPELLINGS.len()), false, true)?
    } else {
        None
    };
    Ok((cpg, cst))
}

/// A disk watch checks the small .cpg label without waiting for a lease to end. When the
/// .cpg does not apply, the .cst is only observed by metadata.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_sidecar_files_now(path: &Path) -> crate::Result<(Option<Declaration>, Option<Declaration>)> {
    let cpg = read_declaration(declaration_paths(path).take(CPG_SPELLINGS.len()), true, false)?;
    let cst = if sidecar_encoding(cpg.as_ref().map(Declaration::bytes)).is_none() && !cpg.as_ref().is_some_and(Declaration::leased) {
        declaration_paths(path)
            .skip(CPG_SPELLINGS.len())
            .find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file()))
            .map(|path| Declaration { path, bytes: None, error: None })
    } else {
        None
    };
    Ok((cpg, cst))
}

/// Like [`read_sidecar_files`] when only the contents are needed.
pub(crate) fn read_sidecars(path: &Path, notes: &mut crate::loss::Notes) -> crate::Result<(Option<Vec<u8>>, Option<Vec<u8>>)> {
    let (cpg, cst) = read_sidecar_files(path)?;
    if let Some(unreadable) = cpg.as_ref().filter(|declaration| declaration.bytes.is_none()) {
        let reason = unreadable.error.as_ref().map_or_else(|| "not a regular file".to_string(), std::io::Error::to_string);
        notes.push(format!("could not read the .cpg ({reason})"));
    }
    let bytes = |found: Declaration| found.bytes.unwrap_or_default();
    Ok((cpg.map(bytes), cst.map(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn not_utf8(dbf: &[u8], encoding: &DbfEncoding) -> (Vec<usize>, Vec<usize>) {
        let (names, values, _) = text_notices(dbf, encoding, false);
        (names, values)
    }

    /// A `.dbf` date is a day, blank or zeros are empty, and anything else isn't a date.
    #[test]
    fn dbf_dates() {
        let day = |y, m, d| Ok(crate::date::Date::from_ymd(y, m, d));
        assert_eq!(date(b"20260305"), day(2026, 3, 5));
        assert_eq!(date(b"00010101"), day(1, 1, 1));
        // GDAL pads the year with spaces (`%4d%02d%02d`).
        assert_eq!(date(b"   10101"), day(1, 1, 1));
        assert_eq!(date(b"  990101"), day(99, 1, 1));
        assert_eq!(date(b" 9991231"), day(999, 12, 31));
        for empty in [&b""[..], b"        ", b"00000000", b"\0\0\0\0\0\0\0\0"] {
            assert_eq!(date(empty), Ok(None), "{empty:?}");
        }
        for bad in [
            &b"20260230"[..],
            b"20261301",
            b"2026-3-5",
            b"2026030",
            b"202603050",
            b"abcdefgh",
            b"00000101",
            b"0000    ",
            b"  2 0101",
            b"    0101",
            b"   1 101",
        ] {
            assert_eq!(date(bad), Err(()), "{bad:?}");
        }
    }

    /// Date columns are marked as character columns, and their positions given; others are kept.
    #[test]
    fn date_columns_read_as_text() {
        let mut dbf = vec![0u8; 32 + 3 * 32 + 1];
        dbf[8] = (dbf.len()) as u8;
        for (k, ty) in b"CDd".iter().copied().enumerate() {
            dbf[32 + k * 32 + 11] = ty;
        }
        dbf[32 + 3 * 32] = 0x0D;
        assert_eq!(dates_as_text(&mut dbf), [1, 2]);
        assert_eq!([dbf[43], dbf[75], dbf[107]], [b'C', b'C', b'C']);
        assert!(dates_as_text(&mut [0u8; 10]).is_empty());
    }

    /// Float columns are marked as numeric columns; others, and what follows the header, are kept.
    #[test]
    fn float_columns_read_as_numeric() {
        let mut dbf = vec![0u8; 32 + 3 * 32 + 2];
        dbf[8] = (32 + 3 * 32 + 1) as u8;
        for (k, ty) in b"FfC".iter().copied().enumerate() {
            dbf[32 + k * 32 + 11] = ty;
        }
        dbf[32 + 3 * 32] = 0x0D;
        dbf[32 + 3 * 32 + 1] = b'F';
        floats_as_numeric(&mut dbf);
        assert_eq!([dbf[43], dbf[75], dbf[107], dbf[129]], [b'N', b'N', b'C', b'F']);
        floats_as_numeric(&mut [0u8; 10]);
    }

    /// A header date that isn't one gets a placeholder; a real one, and a header cut too short
    /// to have one, are left as they are.
    #[test]
    fn a_header_date_that_isnt_one_is_made_readable() {
        for (date, readable) in [
            ([0, 0, 0], [0, 1, 1]),
            ([126, 0, 1], [126, 1, 1]),
            ([126, 11, 0], [126, 1, 1]),
            ([126, 13, 1], [126, 1, 1]),
            ([126, 2, 32], [126, 1, 1]),
            ([126, 11, 1], [126, 11, 1]),
            ([255, 12, 31], [255, 12, 31]),
        ] {
            let mut header = [3, date[0], date[1], date[2], 9];
            readable_header_date(&mut header);
            assert_eq!(header, [3, readable[0], readable[1], readable[2], 9], "{date:?}");
        }
        let mut short = [3, 0, 0];
        readable_header_date(&mut short);
        assert_eq!(short, [3, 0, 0]);
    }

    /// Every language driver dbase's own table names and RustGIS read before keeps its code page:
    /// the table replaced dbase's, and must not lose or change one of its entries.
    #[test]
    fn every_language_driver_dbase_names_keeps_its_code_page() {
        for ldid in 0..=u8::MAX {
            let before = match CodePageMark::from(ldid) {
                CodePageMark::CP437 => 437,
                CodePageMark::CP850 => 850,
                CodePageMark::CP852 => 852,
                CodePageMark::CP861 => 861,
                CodePageMark::CP865 => 865,
                CodePageMark::CP866 => 866,
                CodePageMark::CP874 => 874,
                CodePageMark::CP932 => 932,
                CodePageMark::CP936 => 936,
                CodePageMark::CP949 => 949,
                CodePageMark::CP950 => 950,
                CodePageMark::CP1250 => 1250,
                CodePageMark::CP1251 => 1251,
                CodePageMark::CP1252 => 1252,
                CodePageMark::CP1253 => 1253,
                CodePageMark::CP1254 => 1254,
                CodePageMark::CP1255 => 1255,
                CodePageMark::CP1256 => 1256,
                CodePageMark::Utf8 => 65001,
                // Pages dbase names that RustGIS can't decode: the table names them too.
                CodePageMark::CP620 => 620,
                CodePageMark::CP737 => 737,
                CodePageMark::CP857 => 857,
                CodePageMark::CP895 => 895,
                // Not a language driver: only 0, which the table leaves out (read as UTF-8, no note).
                CodePageMark::Undefined => {
                    assert_eq!(ldid, 0, "LDID 0x{ldid:02X}");
                    continue;
                }
                // An ID dbase doesn't know. (No other arm: a variant a dbase update adds fails to
                // compile here.)
                CodePageMark::Invalid => continue,
            };
            assert_eq!(ldid_code_page(ldid), Some(before), "LDID 0x{ldid:02X}");
            let decoded = !matches!(before, 620 | 737 | 857 | 895);
            assert_eq!(DbfEncoding::from_number(before).is_some(), decoded, "LDID 0x{ldid:02X}");
        }
    }

    #[test]
    fn a_page_rustgis_cant_decode_is_named_in_the_note() {
        let mut notes = crate::loss::Notes::new();
        let choice = encoding(None, None, 0x6C, &mut notes);
        assert!(matches!(choice.encoding, DbfEncoding::Utf8));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(choice.refusal.is_some());
        assert_eq!(
            notes.texts().collect::<Vec<_>>(),
            ["Shapefile: unsupported .dbf code page 0x6C (code page 863, DOS French Canadian); using UTF-8"]
        );
        assert_eq!(notes[0].loss, Some(crate::loss::LossCode::AssumedEncoding));
        let mut notes = crate::loss::Notes::new();
        encoding(None, None, 0xFF, &mut notes);
        assert_eq!(notes.texts().collect::<Vec<_>>(), ["Shapefile: unsupported .dbf code page 0xFF; using UTF-8"]);
        assert_eq!(notes[0].loss, Some(crate::loss::LossCode::AssumedEncoding));
    }

    /// Text is read as UTF-8 unless another encoding is named, with none named, with UTF-8 named
    /// and with a code page that can't be decoded; a code page that is decoded is named by it.
    #[test]
    fn utf8_is_what_text_is_read_as_unless_another_encoding_is_named() {
        let read = |cpg: Option<&[u8]>, ldid| encoding(cpg, None, ldid, &mut crate::loss::Notes::new()).encoding.name();
        for (cpg, ldid) in [(None, 0), (None, 0xF0), (Some(b"UTF-8".as_slice()), 0x03), (Some(b"65001".as_slice()), 0), (None, 0x6C)] {
            assert_eq!(read(cpg, ldid), "UTF-8");
        }
        assert_eq!(read(Some(b"950"), 0), "Big5");
        assert_eq!(read(None, 0x4F), "Big5");
        assert_eq!(read(None, 0x13), "Shift_JIS");
        assert_eq!(read(None, 0x4D), "GBK");
        assert_eq!(read(None, 0x4E), "EUC-KR");
        assert_eq!(read(Some(b"1252"), 0xF0), "windows-1252");
        assert_eq!(read(None, 0x01), "DOS 437");
    }

    /// Bytes an encoding can't read are told by its own decoder: a lead byte with nothing after it,
    /// or before a byte that can't follow it, in the multibyte pages; ASCII and whole characters
    /// aren't. A DOS page gives every byte a character.
    #[test]
    fn bytes_that_cant_be_read_are_those_the_declared_decoder_replaces() {
        let page = |cpg: &[u8]| encoding(Some(cpg), None, 0, &mut crate::loss::Notes::new()).encoding;
        let (sjis, big5, utf8) = (page(b"932"), page(b"950"), page(b"UTF-8"));
        assert!(sjis.malformed(b"X\x82") && sjis.malformed(b"\x82 ") && sjis.malformed(b"\xff"));
        assert!(!sjis.malformed(b"\x93\x8c\x8b\x9e") && !sjis.malformed(b"plain") && !sjis.malformed(b""));
        assert!(big5.malformed(b"X\xa4") && !big5.malformed(b"\xa4\x40"));
        // The same bytes are valid in one page and not in another.
        assert!(utf8.malformed(b"\x93\x8c") && !sjis.malformed(b"\x93\x8c"));
        assert!(!page(b"437").malformed(b"\xff") && !page(b"1252").malformed(b"\xff"));
    }

    /// A `.dbf` of these columns (name, type, width) and rows (the deletion flag, then the values).
    fn table(columns: &[(&[u8], u8, u8)], rows: &[&[u8]]) -> Vec<u8> {
        let header_len = 32 + 32 * columns.len() + 1;
        let row_len = 1 + columns.iter().map(|c| usize::from(c.2)).sum::<usize>();
        assert!(rows.iter().all(|row| row.len() == row_len), "rows of {row_len} bytes");
        let mut dbf = vec![0u8; header_len];
        dbf[4..8].copy_from_slice(&(rows.len() as u32).to_le_bytes());
        dbf[8..10].copy_from_slice(&(header_len as u16).to_le_bytes());
        for (k, (name, ty, len)) in columns.iter().enumerate() {
            let at = 32 + 32 * k;
            dbf[at..at + name.len()].copy_from_slice(name);
            (dbf[at + 11], dbf[at + 16]) = (*ty, *len);
        }
        dbf[header_len - 1] = 0x0D;
        rows.iter().for_each(|row| dbf.extend_from_slice(row));
        dbf
    }

    /// Text that isn't UTF-8 is counted where `dbase` decodes text: the field names, and the
    /// character values up to a NUL of the rows the header counts that aren't deleted.
    #[test]
    fn text_that_isnt_utf8_is_counted_in_names_and_character_values() {
        let columns: &[(&[u8], u8, u8)] = &[(b"caf\xe9", b'C', 4), (b"day", b'D', 8), (b"n", b'N', 2), ("né".as_bytes(), b'C', 3)];
        let rows: &[&[u8]] = &[
            b" \xe9t\xe9 20260305 1abc",
            // A date or a number that isn't one is said by its own notice.
            b" abc \xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xe9  ",
            b"*\xe9t\xe9 20260305 1\xe9bc",
            // Bytes past a NUL aren't read; UTF-8 is.
            b" a\0\xe9\xe9          \xc3\xa9 ",
        ];
        let mut dbf = table(columns, rows);
        assert_eq!(not_utf8(&dbf, &DbfEncoding::Utf8), (vec![1], vec![1, 0, 0, 1]));
        // A row past the header's count isn't read.
        dbf.extend_from_slice(b" \xe9t\xe9 20260305 1\xe9bc");
        assert_eq!(not_utf8(&dbf, &DbfEncoding::Utf8), (vec![1], vec![1, 0, 0, 1]));
        // A file cut short counts the rows that are whole, and one without a header nothing.
        let cut = dbf.len() - 2 * 18 - 1;
        assert_eq!(not_utf8(&dbf[..cut], &DbfEncoding::Utf8), (vec![1], vec![1, 0, 0, 1]));
        assert_eq!(not_utf8(&dbf[..cut - 18], &DbfEncoding::Utf8), (vec![1], vec![1, 0, 0, 0]));
        assert_eq!(not_utf8(&dbf[..40], &DbfEncoding::Utf8), (Vec::new(), Vec::new()));
        assert_eq!(not_utf8(&[], &DbfEncoding::Utf8), (Vec::new(), Vec::new()));
    }

    #[test]
    fn field_names_that_arent_utf8_are_said_with_their_columns() {
        assert_eq!(not_utf8_names_note(&[], "UTF-8"), None);
        let one = not_utf8_names_note(&[3], "UTF-8").unwrap();
        assert_eq!(one.loss, Some(crate::loss::LossCode::ChangedEncoding));
        let one = one.as_str();
        assert!(one.starts_with("Shapefile: 1 field name isn't valid UTF-8 and was read with U+FFFD"), "{one}");
        assert!(one.contains("in field 3;"), "{one}");
        let two = not_utf8_names_note(&[3, 7], "UTF-8").unwrap();
        let two = two.as_str();
        assert!(two.starts_with("Shapefile: 2 field names aren't valid UTF-8 and were read with U+FFFD"), "{two}");
        assert!(two.contains("in fields 3, 7;"), "{two}");
        assert!(two.ends_with(NO_OTHER_ENCODING), "{two}");
        let many = not_utf8_names_note(&[1, 2, 3, 4, 5, 6, 7], "UTF-8").unwrap();
        let many = many.as_str();
        assert!(many.contains("in fields 1, 2, 3, 4, 5 and 2 more;"), "{many}");
        // A declared code page is named, as what the file declares.
        assert_eq!(
            not_utf8_names_note(&[1], "Big5").as_ref().map(crate::loss::Note::as_str),
            Some(
                "Shapefile: 1 field name isn't valid Big5 and was read with U+FFFD in place of the bytes that can't be read, in field 1; the .cpg, .cst or the .dbf's language driver declares Big5"
            )
        );
    }
}
