//! Netcad `.NCZ` binary drawing reader (Netcad 7.x / 8.x), as points, lines and polygons layers.
//!
//! Reads the TLV binary stream of an `.NCZ` file without external dependencies:
//! - Layer table (`0x06`) with Windows-1254 names and palette colour index.
//! - Layer style table (`0x1C`, `LEX.ST2`) with resolved `#RRGGBB` colours, pen, hatch and area symbol.
//! - Pre-entity metadata: drawing scale (`0x03`), symbol library names (`0x0C`), embedded `PROJCS[...]` WKT.
//! - Block definition section (`0x0D`..`0x17`) is skipped (local coordinates).
//! - Entity records (`0x15` and label-bearing `0x16`):
//!   - `1` (`POINT`): named point with optional Z elevation.
//!   - `2` (`LINE`): 2-vertex line segment with optional Z.
//!   - `3` (`CIRCLE`): closed polygon ring (72 segments).
//!   - `4` (`ARC`): polyline arc (counter-clockwise from start to end angle in radians).
//!   - `5` (`TEXT`): point with Windows-1254 text, height, rotation and justification.
//!   - `6` (`SYMBOL`): point with size, rotation, symbol index and library index.
//!   - `7` (`POLY`): polyline or closed polygon (with optional name such as `ada/parsel`, area field,
//!     filled flag and per-vertex Z).
//!   - `10` (`FRAME`): drawing frame diagonal line with optional name.
//!   - `13` (`INSERT`): block placement (skipped and counted in the report).
//!   - `15` (`SMART`): smart object with UTF-8 7-bit-varint property list (`.NET BinaryWriter`).
//!     Text boxes (`rtfData`) and unlabeled objects become bounding-box polygons; labeled objects
//!     become points with their formatted label and JSON properties.
//!
//! Coordinates inside `.NCZ` are stored as `(northing, easting)` IEEE-754 `f64` values and are
//! swapped to `(easting, northing)` when building geometries. When the file embeds a readable
//! `PROJCS[...]` WKT (or the caller supplies [`Options::crs`]), features are transformed to WGS 84
//! longitude/latitude; otherwise coordinates are kept as stored and the report notes the assumed CRS.

use std::collections::{BTreeMap, HashMap};
use std::f64::consts::{PI, TAU};

use encoding_rs::WINDOWS_1254;
use rustgis_geom::Coord;

use crate::loss::{LossCode, Note};
use crate::raster::Crs;
use crate::{DataError, Dataset, Field, FieldType, Geometry, GeometryType, ReadReport, Result, Value};

/// Netcad drawing file extensions.
pub const EXTENSIONS: &[&str] = &["ncz"];

/// Maximum number of emitted features per file.
const MAX_ENTITIES: usize = if cfg!(target_arch = "wasm32") { 500_000 } else { 2_000_000 };
/// Maximum number of vertices in one polyline/polygon.
const MAX_VERTICES: usize = 1_000_000;
/// Maximum total vertices across all features in one file.
const MAX_TOTAL_VERTICES: usize = if cfg!(test) {
    2_000_000
} else if cfg!(target_arch = "wasm32") {
    5_000_000
} else {
    20_000_000
};

/// Netcad entity kind codes.
const KIND_POINT: u8 = 1;
const KIND_LINE: u8 = 2;
const KIND_CIRCLE: u8 = 3;
const KIND_ARC: u8 = 4;
const KIND_TEXT: u8 = 5;
const KIND_SYMBOL: u8 = 6;
const KIND_POLY: u8 = 7;
const KIND_FRAME: u8 = 10;
const KIND_INSERT: u8 = 13;
const KIND_SMART: u8 = 15;

/// Header size of entity record payloads before kind-specific fields.
const BASE_RECORD_15: usize = 81;
const BASE_RECORD_16: usize = 109;

/// Options for reading a Netcad `.NCZ` file.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options<'a> {
    /// Coordinate system override. When `None`, the reader attempts to parse an embedded
    /// `PROJCS[...]` WKT from the file; if absent or unrecognized, raw coordinates are kept.
    pub crs: Option<Crs>,
    /// Optional layer name filter (exact match after trimming).
    pub layer: Option<&'a str>,
}

/// Returns whether a filename has a Netcad `.NCZ` extension (case-insensitive).
pub fn is_ncz_name(name: &str) -> bool {
    let ext = std::path::Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    EXTENSIONS.contains(&ext.as_str())
}

/// Layer metadata extracted from TLV `0x06` and optional `LEX.ST2` (`0x1C`).
#[derive(Clone, Debug)]
pub struct LayerInfo {
    pub index: u8,
    pub name: String,
    pub color: u8,
    pub rgb: Option<String>,
    pub pen: Option<u8>,
    pub hatch: Option<u8>,
    pub area_symbol: Option<u8>,
    pub area_scale: Option<f32>,
}

impl Default for LayerInfo {
    fn default() -> Self {
        Self {
            index: 0,
            name: String::new(),
            color: 7,
            rgb: None,
            pen: None,
            hatch: None,
            area_symbol: None,
            area_scale: None,
        }
    }
}

/// Decodes a Windows-1254 byte slice without BOM handling.
fn decode_cp1254(bytes: &[u8]) -> String {
    let (text, _, _) = WINDOWS_1254.decode(bytes);
    text.into_owned()
}

/// Reads a little-endian `u32` at `offset`, returning `None` if out of bounds.
fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let slice = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Reads a little-endian `f32` at `offset`, returning `None` if out of bounds.
fn read_f32(data: &[u8], offset: usize) -> Option<f32> {
    let slice = data.get(offset..offset.checked_add(4)?)?;
    Some(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Reads a little-endian `f64` at `offset`, returning `None` if out of bounds.
fn read_f64(data: &[u8], offset: usize) -> Option<f64> {
    let slice = data.get(offset..offset.checked_add(8)?)?;
    Some(f64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

/// Reads a Delphi ShortString (`[len u8][bytes...]`) capped at `cap` bytes and decoded as Windows-1254.
fn read_pstr(data: &[u8], offset: usize, cap: usize) -> String {
    let Some(&raw_len) = data.get(offset) else { return String::new() };
    let n = usize::from(raw_len).min(cap);
    let Some(start) = offset.checked_add(1) else { return String::new() };
    let end = start.saturating_add(n).min(data.len());
    data.get(start..end).map(|b| decode_cp1254(b).trim().to_string()).unwrap_or_default()
}

/// Returns `true` when both coordinates are finite and within plausible planar bounds.
fn sane_pt(p: Coord) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() < 1e8 && p.y.abs() < 1e8
}

/// Filters sentinel/garbage Z values (0 and out-of-range memory leftovers mean "no elevation").
fn sane_z(z: f64) -> Option<f64> {
    if z.is_finite() && z.abs() > 1e-3 && z > -500.0 && z < 9000.0 {
        Some((z * 1000.0).round() / 1000.0)
    } else {
        None
    }
}

/// Reads an optional `f32` Z elevation rounded to millimeters.
fn read_z32(data: &[u8], offset: usize) -> Option<f64> {
    read_f32(data, offset).and_then(|z| sane_z(f64::from(z)))
}

/// Counter-clockwise angular sweep in `(0, 2π]`.
fn arc_sweep(start: f64, end: f64) -> f64 {
    let s = end - start;
    if s > 0.0 { s } else { (s % TAU) + TAU }
}

/// Approximates a circle or arc as planar polyline vertices.
fn arc_points(center: Coord, radius: f64, start: f64, sweep: f64) -> Vec<Coord> {
    if !radius.is_finite() || radius <= 0.0 || !start.is_finite() || !sweep.is_finite() || sweep <= 0.0 {
        return Vec::new();
    }
    let n = ((sweep / TAU) * 72.0).ceil().clamp(8.0, 96.0) as usize;
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let a = start + (sweep * (i as f64)) / (n as f64);
        pts.push(Coord::new(center.x + radius * a.cos(), center.y + radius * a.sin()));
    }
    if (sweep - TAU).abs() < 1e-9
        && let (Some(first), Some(last)) = (pts.first().copied(), pts.last_mut())
    {
        *last = first;
    }
    pts
}

/// Computes the attribute schema shared across the emitted points, lines and polygons layers.
fn fields() -> Vec<Field> {
    vec![
        Field::new("layer", FieldType::Text),
        Field::new("entity", FieldType::Text),
        Field::new("name", FieldType::Text),
        Field::new("label", FieldType::Text),
        Field::new("color", FieldType::Integer),
        Field::new("rgb", FieldType::Text),
        Field::new("text", FieldType::Text),
        Field::new("height", FieldType::Double),
        Field::new("rotation", FieldType::Double),
        Field::new("elevation", FieldType::Double),
        Field::new("area_field", FieldType::Double),
        Field::new("filled", FieldType::Boolean),
        Field::new("attributes", FieldType::Text),
    ]
}

/// Reads the layer table from TLV `0x06` located at header offset `0x0D`.
fn read_layers(data: &[u8]) -> Vec<LayerInfo> {
    let mut out = Vec::new();
    let Some(lo) = read_u32(data, 0x0d).map(|v| v as usize) else { return out };
    if data.get(lo) != Some(&0x06) {
        return out;
    }
    let Some(len) = read_u32(data, lo.saturating_add(1)).map(|v| v as usize) else { return out };
    let p = lo.saturating_add(5);
    let end = p.saturating_add(len).min(data.len());
    if len < 13 || p >= end {
        return out;
    }
    let count = (len - 13) / 29;
    for i in 0..count {
        let Some(r) = p.checked_add(17).and_then(|b| b.checked_add(i.saturating_mul(29))) else { break };
        if r.saturating_add(21) > end {
            break;
        }
        let name = read_pstr(data, r, 20);
        let color = data.get(r.saturating_add(21)).filter(|_| r.saturating_add(21) < end).copied().unwrap_or(7);
        let index = u8::try_from(i).unwrap_or(u8::MAX);
        out.push(LayerInfo {
            index,
            name: if name.is_empty() { format!("Katman {i}") } else { name },
            color,
            ..LayerInfo::default()
        });
    }
    out
}

/// Reads `LEX.ST2` layer styles (`[u32 version][u32 count]` followed by 256-byte entries).
fn read_styles(data: &[u8], from: usize, end: usize) -> Option<Vec<Option<LayerInfo>>> {
    let count = read_u32(data, from.checked_add(4)?)? as usize;
    if count == 0 || count >= 5_000 {
        return None;
    }
    let table_start = from.checked_add(8)?;
    let needed = table_start.checked_add(count.checked_mul(256)?)?;
    if needed > end || needed > data.len() {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let e = table_start.saturating_add(i.saturating_mul(256));
        let (r, g, b) = (
            data.get(e + 55).copied().unwrap_or(0),
            data.get(e + 56).copied().unwrap_or(0),
            data.get(e + 57).copied().unwrap_or(0),
        );
        let pen = data.get(e + 18).copied().filter(|&v| v != 0);
        let hatch = data.get(e + 71).copied().filter(|&v| v != 0);
        let area_symbol = data.get(e + 72).copied().filter(|&v| v != 0);
        let area_scale = area_symbol.map(|_| {
            let flag = data.get(e + 74).copied().unwrap_or(0);
            let sc = read_f32(data, e + 75).unwrap_or(1.0);
            if flag == 1 && sc.is_finite() && sc > 0.0 && sc < 1000.0 { sc } else { 1.0 }
        });
        out.push(Some(LayerInfo {
            index: u8::try_from(i).unwrap_or(u8::MAX),
            rgb: Some(format!("#{r:02x}{g:02x}{b:02x}")),
            pen,
            hatch,
            area_symbol,
            area_scale,
            ..LayerInfo::default()
        }));
    }
    Some(out)
}

/// Searches for an embedded `PROJCS[...]` WKT string inside the file.
fn find_embedded_wkt(data: &[u8]) -> Option<String> {
    const NEEDLE: &[u8] = b"PROJCS[";
    let start = data.windows(NEEDLE.len()).position(|w| w == NEEDLE)?;
    let max_end = start.saturating_add(4_000).min(data.len());
    let mut end = start;
    while end < max_end {
        if data.get(end) == Some(&0) {
            break;
        }
        if data.get(end..end.saturating_add(3)) == Some(b"]]>") {
            break;
        }
        end += 1;
    }
    let slice = data.get(start..end)?;
    if slice.is_empty() { None } else { Some(decode_cp1254(slice)) }
}

/// Finds the fallback entity section signature (`0D 00000000 17 00000000`).
fn find_entity_section(data: &[u8]) -> Option<usize> {
    if data.len() < 0x60 + 10 {
        return None;
    }
    for i in 0x60..data.len().saturating_sub(10) {
        if data.get(i) == Some(&0x0d)
            && read_u32(data, i + 1) == Some(0)
            && data.get(i + 5) == Some(&0x17)
            && read_u32(data, i + 6) == Some(0)
        {
            return Some(i);
        }
    }
    None
}

/// Decodes a 7-bit variable-length integer (`.NET BinaryWriter` string length prefix).
fn read_varint(data: &[u8], mut offset: usize) -> Option<(usize, usize)> {
    let mut value: usize = 0;
    let mut shift = 0u32;
    loop {
        let b = *data.get(offset)?;
        offset += 1;
        value |= usize::from(b & 0x7f).checked_shl(shift)?;
        if b & 0x80 == 0 {
            return Some((value, offset));
        }
        shift += 7;
        if shift >= 35 {
            return None;
        }
    }
}

/// Property entry decoded from a smart object (`KIND_SMART = 15`).
#[derive(Clone, Debug)]
struct SmartProp {
    value: String,
    label: String,
}

fn is_smart_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    if !(first.is_ascii_alphabetic() || first == '_') || name.len() > 61 {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Scans forward for a `.NET BinaryWriter` smart-object property table.
fn find_smart_props(data: &[u8], from: usize, end: usize) -> Option<BTreeMap<String, SmartProp>> {
    let scan_end = from.saturating_add(200).min(end.saturating_sub(4));
    for st in from..=scan_end {
        let Some(count) = read_u32(data, st).map(|v| v as usize) else { continue };
        if count == 0 || count > 300 {
            continue;
        }
        let mut q = st.saturating_add(4);
        let mut out = BTreeMap::new();
        let mut ok = true;
        for _ in 0..count {
            let Some((name_len, q1)) = read_varint(data, q) else {
                ok = false;
                break;
            };
            let Some(name_end) = q1.checked_add(name_len).filter(|&e| e <= end) else {
                ok = false;
                break;
            };
            let Ok(name) = std::str::from_utf8(data.get(q1..name_end).unwrap_or(&[])) else {
                ok = false;
                break;
            };
            if !is_smart_ident(name) {
                ok = false;
                break;
            }
            q = name_end.saturating_add(1); // skip type tag byte
            let Some((val_len, q2)) = read_varint(data, q) else {
                ok = false;
                break;
            };
            let Some(val_end) = q2.checked_add(val_len).filter(|&e| e <= end) else {
                ok = false;
                break;
            };
            let value = std::str::from_utf8(data.get(q2..val_end).unwrap_or(&[])).map(str::to_string).unwrap_or_default();
            q = val_end;
            let Some((lbl_len, q3)) = read_varint(data, q) else {
                ok = false;
                break;
            };
            let Some(lbl_end) = q3.checked_add(lbl_len).filter(|&e| e <= end) else {
                ok = false;
                break;
            };
            let label = std::str::from_utf8(data.get(q3..lbl_end).unwrap_or(&[])).map(str::to_string).unwrap_or_default();
            q = lbl_end.saturating_add(7);
            if q > end {
                ok = false;
                break;
            }
            out.insert(name.to_string(), SmartProp { value, label });
        }
        if ok && !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn smart_is_shown(props: &BTreeMap<String, SmartProp>, key: &str) -> bool {
    let Some(prop) = props.get(key) else { return false };
    if prop.value.trim().is_empty() {
        return false;
    }
    let lowered = key.to_ascii_lowercase();
    let stripped = lowered.strip_prefix("txt").unwrap_or(&lowered);
    let chk_name = format!("chk{stripped}isnull");
    !props.iter().any(|(k, v)| k.eq_ignore_ascii_case(&chk_name) && v.value == "True")
}

fn smart_label(props: &BTreeMap<String, SmartProp>) -> Option<String> {
    if props.contains_key("genislik") && smart_is_shown(props, "genislik") {
        return props.get("genislik").map(|p| format!("{} m", p.value.trim()));
    }
    if let Some(nz) = props.get("nizam").map(|p| p.value.trim()).filter(|s| !s.is_empty()) {
        let mut parts = Vec::new();
        if smart_is_shown(props, "kat")
            && let (Some(ch), Some(kat)) = (nz.chars().next(), props.get("kat"))
        {
            parts.push(format!("{ch}-{}", kat.value.trim()));
        } else {
            parts.push(nz.to_string());
        }
        for (k, tag) in [("txtOn", "Ön"), ("txtYan", "Yan"), ("txtArka", "Arka")] {
            if smart_is_shown(props, k)
                && let Some(v) = props.get(k)
            {
                parts.push(format!("{tag} {}", v.value.trim()));
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" "));
        }
    }
    let mut out = Vec::new();
    for (k, tag) in [
        ("emsal", "E"),
        ("taks", "TAKS"),
        ("minTaks", "min TAKS"),
        ("kaks", "KAKS"),
        ("minKaks", "min KAKS"),
        ("hmax", "Hmax"),
        ("yEncok", "Yençok"),
    ] {
        if smart_is_shown(props, k)
            && let Some(v) = props.get(k)
        {
            out.push(format!("{tag}={}", v.value.trim()));
        }
    }
    if !out.is_empty() {
        return Some(out.join(" "));
    }
    let generic: Vec<&str> = props
        .iter()
        .filter(|(k, _)| !k.starts_with("chk") && *k != "choiceType" && *k != "numberOfDecimalPlace" && smart_is_shown(props, k))
        .take(3)
        .map(|(_, v)| v.value.trim())
        .collect();
    if generic.is_empty() { None } else { Some(generic.join(" ")) }
}

fn smart_attrs_json(props: &BTreeMap<String, SmartProp>) -> Option<String> {
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        if k.starts_with("chk") || k == "choiceType" || k == "numberOfDecimalPlace" || k == "rtfData" {
            continue;
        }
        let key = if v.label.trim().is_empty() { k.as_str() } else { v.label.trim() };
        map.insert(key.to_string(), serde_json::Value::String(v.value.clone()));
    }
    if map.is_empty() { None } else { serde_json::to_string(&map).ok() }
}

/// Returns the layer table discovered in a Netcad `.NCZ` byte slice without building geometries.
pub fn layers(file_name: &str, bytes: &[u8]) -> Result<Vec<LayerInfo>> {
    if bytes.len() < 0x60 || bytes.first() != Some(&0x01) {
        return Err(DataError::Format(format!("{file_name}: not a Netcad NCZ file")));
    }
    let mut layer_list = read_layers(bytes);
    let mut q = 0usize;
    while q.saturating_add(5) <= bytes.len() {
        let Some(&t) = bytes.get(q) else { break };
        let Some(raw_len) = read_u32(bytes, q + 1).map(|v| v as usize) else { break };
        let mut len = raw_len;
        if (t == 0x15 || t == 0x16) && len > 1 && bytes.get(q + 6) == Some(&KIND_SMART) {
            len = len.saturating_add(if t == 0x16 { BASE_RECORD_16 } else { BASE_RECORD_15 });
        }
        let s = q.saturating_add(5);
        if len > bytes.len().saturating_sub(s) {
            break;
        }
        if t == 0x0d {
            break;
        }
        if t == 0x1c && len > 19 && read_pstr(bytes, s, 10) == "LEX.ST2" {
            if let Some(styles) = read_styles(bytes, s.saturating_add(11), s.saturating_add(len)) {
                for l in &mut layer_list {
                    if let Some(Some(st)) = styles.get(usize::from(l.index)) {
                        l.rgb = st.rgb.clone();
                        l.pen = st.pen;
                        l.hatch = st.hatch;
                        l.area_symbol = st.area_symbol;
                        l.area_scale = st.area_scale;
                    }
                }
            }
        }
        q = s.saturating_add(len);
    }
    Ok(layer_list)
}

/// Reads a Netcad `.NCZ` file into its non-empty points, lines and polygons layers.
pub fn read(file_name: &str, bytes: &[u8], opts: &Options) -> Result<Vec<(Dataset, ReadReport)>> {
    if bytes.len() < 0x60 || bytes.first() != Some(&0x01) {
        return Err(DataError::Format(format!("{file_name}: not a Netcad NCZ file")));
    }
    let stem = std::path::Path::new(file_name).file_stem().and_then(|s| s.to_str()).unwrap_or("netcad");
    let mut report = ReadReport::default();

    if let Some(header_len) = read_u32(bytes, 5).map(|v| v as usize)
        && header_len != bytes.len()
    {
        report.messages.push(Note::loss(
            LossCode::DroppedFeature,
            format!("header file size ({header_len}) does not match actual size ({}); file may be truncated", bytes.len()),
        ));
    }

    let mut layer_list = read_layers(bytes);
    let mut styles: Option<Vec<Option<LayerInfo>>> = None;

    // Walk pre-entity TLV chain up to 0x0D (block/entity section start).
    let mut entity_offset: Option<usize> = None;
    let mut q = 0usize;
    while q.saturating_add(5) <= bytes.len() {
        let Some(&t) = bytes.get(q) else { break };
        let Some(raw_len) = read_u32(bytes, q + 1).map(|v| v as usize) else { break };
        let mut len = raw_len;
        if (t == 0x15 || t == 0x16) && len > 1 && bytes.get(q + 6) == Some(&KIND_SMART) {
            len = len.saturating_add(if t == 0x16 { BASE_RECORD_16 } else { BASE_RECORD_15 });
        }
        let s = q.saturating_add(5);
        if len > bytes.len().saturating_sub(s) {
            break;
        }
        if t == 0x0d {
            entity_offset = Some(q);
            break;
        }
        if t == 0x1c && len > 19 && read_pstr(bytes, s, 10) == "LEX.ST2" {
            styles = read_styles(bytes, s.saturating_add(11), s.saturating_add(len));
        }
        q = s.saturating_add(len);
    }

    if let Some(styles) = styles {
        for l in &mut layer_list {
            if let Some(Some(st)) = styles.get(usize::from(l.index)) {
                l.rgb = st.rgb.clone();
                l.pen = st.pen;
                l.hatch = st.hatch;
                l.area_symbol = st.area_symbol;
                l.area_scale = st.area_scale;
            }
        }
    }

    let mut layer_map: HashMap<u8, LayerInfo> = layer_list.into_iter().map(|l| (l.index, l)).collect();

    let mut o = match entity_offset {
        Some(off) => off,
        None => {
            let hdr_off = read_u32(bytes, 0x29).map(|v| v as usize).unwrap_or(0);
            if hdr_off > 0 && hdr_off < bytes.len() && bytes.get(hdr_off) == Some(&0x0d) {
                hdr_off
            } else {
                find_entity_section(bytes).ok_or_else(|| {
                    DataError::Format(format!("{file_name}: entity section not found (unsupported NCZ version)"))
                })?
            }
        }
    };

    let mut points = Dataset::new(format!("{stem} points"), GeometryType::Point, fields());
    let mut lines = Dataset::new(format!("{stem} lines"), GeometryType::Polyline, fields());
    let mut polygons = Dataset::new(format!("{stem} polygons"), GeometryType::Polygon, fields());

    let mut in_blocks = true;
    let mut total_features = 0usize;
    let mut total_vertices = 0usize;
    let mut capped = false;
    let mut vertex_capped = false;
    let mut inserts = 0u64;
    let mut bad_coords = 0u64;
    let mut truncated_records = 0u64;
    let mut unknown_kinds: BTreeMap<u8, u64> = BTreeMap::new();

    while o.saturating_add(5) <= bytes.len() {
        let Some(&t) = bytes.get(o) else { break };
        let Some(raw_len) = read_u32(bytes, o + 1).map(|v| v as usize) else { break };
        let s = o.saturating_add(5);
        let mut len = raw_len;
        if (t == 0x15 || t == 0x16) && len > 1 && bytes.get(s + 1) == Some(&KIND_SMART) {
            len = len.saturating_add(if t == 0x16 { BASE_RECORD_16 } else { BASE_RECORD_15 });
        }
        if len > bytes.len().saturating_sub(s) {
            truncated_records += 1;
            break;
        }
        if t == 0x17 {
            in_blocks = false;
        } else if (t == 0x15 || t == 0x16) && !in_blocks && len >= 77 {
            if total_features >= MAX_ENTITIES {
                capped = true;
                break;
            }
            let kind = bytes.get(s + 1).copied().unwrap_or(0);
            let layer_idx = bytes.get(s + 2).copied().unwrap_or(0);
            let layer = layer_map.entry(layer_idx).or_insert_with(|| LayerInfo {
                index: layer_idx,
                name: format!("Katman {layer_idx}"),
                color: 7,
                ..LayerInfo::default()
            });
            if let Some(filter) = opts.layer
                && layer.name.trim() != filter.trim()
            {
                o = s.saturating_add(len);
                continue;
            }

            let base = if t == 0x16 { BASE_RECORD_16 } else { BASE_RECORD_15 };
            let label = if t == 0x16 { read_pstr(bytes, s + 92, 16) } else { String::new() };
            let ref_n = read_f64(bytes, s + 3).unwrap_or(f64::NAN);
            let ref_e = read_f64(bytes, s + 11).unwrap_or(f64::NAN);
            let ref_pt = Coord::new(ref_e, ref_n);
            let rgb_val = layer.rgb.clone().map(Value::Text).unwrap_or_default();
            let color_val = Value::Int(i64::from(layer.color));
            let layer_name_val = Value::Text(layer.name.clone());

            match kind {
                KIND_POINT => {
                    if !sane_pt(ref_pt) {
                        bad_coords += 1;
                    } else {
                        let name = read_pstr(bytes, s + base, 16);
                        let z = read_z32(bytes, s + 19);
                        points.push(
                            Some(Geometry::Point(ref_pt)),
                            vec![
                                layer_name_val,
                                Value::Text("POINT".into()),
                                Value::Text(name),
                                Value::Text(label),
                                color_val,
                                rgb_val,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                z.map(Value::Float).unwrap_or_default(),
                                Value::Null,
                                Value::Bool(false),
                                Value::Null,
                            ],
                        );
                        total_features += 1;
                        total_vertices += 1;
                    }
                }
                KIND_SYMBOL => {
                    if !sane_pt(ref_pt) {
                        bad_coords += 1;
                    } else {
                        let z = read_z32(bytes, s + 19);
                        let size = read_f32(bytes, s + base).filter(|v| v.is_finite()).map(f64::from);
                        let rotation = read_f32(bytes, s + base + 4).filter(|v| v.is_finite()).map(f64::from);
                        let sym = bytes.get(s + base + 8).copied().unwrap_or(0);
                        let lib = bytes.get(s + base + 10).copied().unwrap_or(0);
                        let attrs = format!("{{\"symbol\":{sym},\"lib\":{lib}}}");
                        points.push(
                            Some(Geometry::Point(ref_pt)),
                            vec![
                                layer_name_val,
                                Value::Text("SYMBOL".into()),
                                Value::Null,
                                Value::Text(label),
                                color_val,
                                rgb_val,
                                Value::Null,
                                size.map(Value::Float).unwrap_or_default(),
                                rotation.map(Value::Float).unwrap_or_default(),
                                z.map(Value::Float).unwrap_or_default(),
                                Value::Null,
                                Value::Bool(false),
                                Value::Text(attrs),
                            ],
                        );
                        total_features += 1;
                        total_vertices += 1;
                    }
                }
                KIND_TEXT => {
                    if !sane_pt(ref_pt) {
                        bad_coords += 1;
                    } else {
                        let height = read_f32(bytes, s + base).filter(|v| v.is_finite()).map(f64::from);
                        let rotation = read_f32(bytes, s + base + 4).filter(|v| v.is_finite()).map(f64::from);
                        let n = usize::from(bytes.get(s + base + 11).copied().unwrap_or(0));
                        let txt_start = s.saturating_add(base + 12);
                        let txt_end = txt_start.saturating_add(n).min(s.saturating_add(len));
                        let text = bytes.get(txt_start..txt_end).map(decode_cp1254).unwrap_or_default();
                        points.push(
                            Some(Geometry::Point(ref_pt)),
                            vec![
                                layer_name_val,
                                Value::Text("TEXT".into()),
                                Value::Null,
                                Value::Text(label),
                                color_val,
                                rgb_val,
                                Value::Text(text),
                                height.map(Value::Float).unwrap_or_default(),
                                rotation.map(Value::Float).unwrap_or_default(),
                                Value::Null,
                                Value::Null,
                                Value::Bool(false),
                                Value::Null,
                            ],
                        );
                        total_features += 1;
                        total_vertices += 1;
                    }
                }
                KIND_LINE => {
                    let end_n = read_f64(bytes, s + base).unwrap_or(f64::NAN);
                    let end_e = read_f64(bytes, s + base + 8).unwrap_or(f64::NAN);
                    let end_pt = Coord::new(end_e, end_n);
                    if !sane_pt(ref_pt) || !sane_pt(end_pt) {
                        bad_coords += 1;
                    } else if total_vertices.saturating_add(2) > MAX_TOTAL_VERTICES {
                        vertex_capped = true;
                        break;
                    } else {
                        let z = read_z32(bytes, s + 19);
                        lines.push(
                            Some(Geometry::Line(vec![vec![ref_pt, end_pt]])),
                            vec![
                                layer_name_val,
                                Value::Text("LINE".into()),
                                Value::Null,
                                Value::Text(label),
                                color_val,
                                rgb_val,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                z.map(Value::Float).unwrap_or_default(),
                                Value::Null,
                                Value::Bool(false),
                                Value::Null,
                            ],
                        );
                        total_features += 1;
                        total_vertices += 2;
                    }
                }
                KIND_FRAME => {
                    if len >= 20 {
                        let name = read_pstr(bytes, s + base, 16);
                        let b = s.saturating_add(len - 20);
                        let end_n = read_f64(bytes, b).unwrap_or(f64::NAN);
                        let end_e = read_f64(bytes, b + 8).unwrap_or(f64::NAN);
                        let end_pt = Coord::new(end_e, end_n);
                        if !sane_pt(ref_pt) || !sane_pt(end_pt) {
                            bad_coords += 1;
                        } else {
                            lines.push(
                                Some(Geometry::Line(vec![vec![ref_pt, end_pt]])),
                                vec![
                                    layer_name_val,
                                    Value::Text("FRAME".into()),
                                    Value::Text(name),
                                    Value::Text(label),
                                    color_val,
                                    rgb_val,
                                    Value::Null,
                                    Value::Null,
                                    Value::Null,
                                    Value::Null,
                                    Value::Null,
                                    Value::Bool(false),
                                    Value::Null,
                                ],
                            );
                            total_features += 1;
                            total_vertices += 2;
                        }
                    }
                }
                KIND_CIRCLE => {
                    let radius = read_f64(bytes, s + base).unwrap_or(f64::NAN);
                    let ring = arc_points(ref_pt, radius, 0.0, TAU);
                    if !sane_pt(ref_pt) || ring.len() < 4 || !ring.iter().all(|&p| sane_pt(p)) {
                        bad_coords += 1;
                    } else if total_vertices.saturating_add(ring.len()) > MAX_TOTAL_VERTICES {
                        vertex_capped = true;
                        break;
                    } else {
                        let vcount = ring.len();
                        let area = PI * radius * radius;
                        polygons.push(
                            Some(Geometry::Polygon(vec![vec![ring]])),
                            vec![
                                layer_name_val,
                                Value::Text("CIRCLE".into()),
                                Value::Null,
                                Value::Text(label),
                                color_val,
                                rgb_val,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                Value::Float(area),
                                Value::Bool(false),
                                Value::Null,
                            ],
                        );
                        total_features += 1;
                        total_vertices += vcount;
                    }
                }
                KIND_ARC => {
                    let radius = read_f64(bytes, s + base).unwrap_or(f64::NAN);
                    let start = read_f64(bytes, s + base + 18).unwrap_or(f64::NAN);
                    let end = read_f64(bytes, s + base + 26).unwrap_or(f64::NAN);
                    let pts = arc_points(ref_pt, radius, start, arc_sweep(start, end));
                    if !sane_pt(ref_pt) || pts.len() < 2 || !pts.iter().all(|&p| sane_pt(p)) {
                        bad_coords += 1;
                    } else if total_vertices.saturating_add(pts.len()) > MAX_TOTAL_VERTICES {
                        vertex_capped = true;
                        break;
                    } else {
                        let vcount = pts.len();
                        lines.push(
                            Some(Geometry::Line(vec![pts])),
                            vec![
                                layer_name_val,
                                Value::Text("ARC".into()),
                                Value::Null,
                                Value::Text(label),
                                color_val,
                                rgb_val,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                Value::Null,
                                Value::Bool(false),
                                Value::Null,
                            ],
                        );
                        total_features += 1;
                        total_vertices += vcount;
                    }
                }
                KIND_POLY => {
                    if len < base + 27 {
                        bad_coords += 1;
                    } else {
                        let name = read_pstr(bytes, s + base, 8);
                        let flags = bytes.get(s + base + 15).copied().unwrap_or(0);
                        let area = read_f64(bytes, s + base + 19).filter(|a| a.is_finite() && *a > 0.0);
                        let vs = base + 27;
                        let n = ((len - vs) / 24).min(MAX_VERTICES);
                        if total_vertices.saturating_add(n) > MAX_TOTAL_VERTICES {
                            vertex_capped = true;
                            break;
                        }
                        let mut pts = Vec::with_capacity(n);
                        let mut first_z: Option<f64> = None;
                        let mut valid = true;
                        for i in 0..n {
                            let a = s + vs + i * 24;
                            let pn = read_f64(bytes, a).unwrap_or(f64::NAN);
                            let pe = read_f64(bytes, a + 8).unwrap_or(f64::NAN);
                            let pz = read_f64(bytes, a + 16).unwrap_or(0.0);
                            let pt = Coord::new(pe, pn);
                            if !sane_pt(pt) {
                                valid = false;
                                break;
                            }
                            if first_z.is_none() {
                                first_z = sane_z(pz);
                            }
                            pts.push(pt);
                        }
                        if !valid || pts.len() < 2 {
                            bad_coords += 1;
                        } else {
                            let closed = pts.len() > 2
                                && ((flags & 1) != 0 || pts.first() == pts.last());
                            let filled = (flags & 2) != 0;
                            if closed {
                                if pts.first() != pts.last()
                                    && let Some(&first) = pts.first()
                                {
                                    pts.push(first);
                                }
                                let vcount = pts.len();
                                if vcount >= 4 {
                                    polygons.push(
                                        Some(Geometry::Polygon(vec![vec![pts]])),
                                        vec![
                                            layer_name_val,
                                            Value::Text("POLYGON".into()),
                                            Value::Text(name),
                                            Value::Text(label),
                                            color_val,
                                            rgb_val,
                                            Value::Null,
                                            Value::Null,
                                            Value::Null,
                                            first_z.map(Value::Float).unwrap_or_default(),
                                            area.map(Value::Float).unwrap_or_default(),
                                            Value::Bool(filled),
                                            Value::Null,
                                        ],
                                    );
                                    total_features += 1;
                                    total_vertices += vcount;
                                } else {
                                    bad_coords += 1;
                                }
                            } else {
                                let vcount = pts.len();
                                lines.push(
                                    Some(Geometry::Line(vec![pts])),
                                    vec![
                                        layer_name_val,
                                        Value::Text("POLYLINE".into()),
                                        Value::Text(name),
                                        Value::Text(label),
                                        color_val,
                                        rgb_val,
                                        Value::Null,
                                        Value::Null,
                                        Value::Null,
                                        first_z.map(Value::Float).unwrap_or_default(),
                                        area.map(Value::Float).unwrap_or_default(),
                                        Value::Bool(filled),
                                        Value::Null,
                                    ],
                                );
                                total_features += 1;
                                total_vertices += vcount;
                            }
                        }
                    }
                }
                KIND_SMART => {
                    let min_n = read_f64(bytes, s + 45).unwrap_or(f64::NAN);
                    let min_e = read_f64(bytes, s + 53).unwrap_or(f64::NAN);
                    let max_n = read_f64(bytes, s + 61).unwrap_or(f64::NAN);
                    let max_e = read_f64(bytes, s + 69).unwrap_or(f64::NAN);
                    let p0 = Coord::new(min_e, min_n);
                    let p2 = Coord::new(max_e, max_n);
                    if !sane_pt(p0) || !sane_pt(p2) {
                        bad_coords += 1;
                    } else {
                        let props = find_smart_props(bytes, s + base, s + len);
                        let is_rtf = props.as_ref().is_some_and(|p| p.contains_key("rtfData"));
                        let text = if is_rtf { None } else { props.as_ref().and_then(smart_label) };
                        let attrs = props.as_ref().and_then(smart_attrs_json);
                        if let Some(txt) = text {
                            let center = Coord::new((min_e + max_e) * 0.5, (min_n + max_n) * 0.5);
                            let w = (max_e - min_e).abs();
                            let h = (max_n - min_n).abs();
                            let height = (h.min(w / (0.62 * (txt.chars().count().max(1) as f64))) * 0.8).max(0.5);
                            points.push(
                                Some(Geometry::Point(center)),
                                vec![
                                    layer_name_val,
                                    Value::Text("SMART".into()),
                                    Value::Null,
                                    Value::Text(label),
                                    color_val,
                                    rgb_val,
                                    Value::Text(txt),
                                    Value::Float(height),
                                    Value::Float(0.0),
                                    Value::Null,
                                    Value::Null,
                                    Value::Bool(false),
                                    attrs.map(Value::Text).unwrap_or_default(),
                                ],
                            );
                            total_features += 1;
                            total_vertices += 1;
                        } else {
                            let box_ring = vec![
                                Coord::new(min_e, min_n),
                                Coord::new(max_e, min_n),
                                Coord::new(max_e, max_n),
                                Coord::new(min_e, max_n),
                                Coord::new(min_e, min_n),
                            ];
                            let name = if is_rtf { "Metin kutusu" } else { "Akıllı nesne" };
                            polygons.push(
                                Some(Geometry::Polygon(vec![vec![box_ring]])),
                                vec![
                                    layer_name_val,
                                    Value::Text("SMART".into()),
                                    Value::Text(name.into()),
                                    Value::Text(label),
                                    color_val,
                                    rgb_val,
                                    Value::Null,
                                    Value::Null,
                                    Value::Null,
                                    Value::Null,
                                    Value::Null,
                                    Value::Bool(false),
                                    attrs.map(Value::Text).unwrap_or_default(),
                                ],
                            );
                            total_features += 1;
                            total_vertices += 5;
                        }
                    }
                }
                KIND_INSERT => {
                    inserts += 1;
                }
                other => {
                    *unknown_kinds.entry(other).or_insert(0) += 1;
                }
            }
        }
        o = s.saturating_add(len);
    }

    // Resolve CRS: caller override wins, else try embedded PROJCS[...] WKT.
    let resolved_crs = match opts.crs {
        Some(c) => Some(c),
        None => find_embedded_wkt(bytes).and_then(|wkt| Crs::parse(&wkt).ok()),
    };

    if resolved_crs.is_none() {
        report.messages.push(Note::loss(
            LossCode::AssumedCrs,
            "the NCZ file does not contain a recognized PROJCS WKT (pass \"crs\" if needed): coordinates are kept as stored",
        ));
    }
    if capped {
        report.messages.push(Note::loss(
            LossCode::DroppedOverLimit,
            format!("the drawing contains more than {MAX_ENTITIES} features: the rest are left out"),
        ));
    }
    if vertex_capped {
        report.messages.push(Note::loss(
            LossCode::DroppedOverLimit,
            format!("the drawing's features exceed {MAX_TOTAL_VERTICES} vertices: the rest are left out"),
        ));
    }
    if inserts > 0 {
        report.messages.push(Note::loss(
            LossCode::DroppedFeature,
            format!("{inserts} block insert(s) (kind 13) were skipped"),
        ));
    }
    if truncated_records > 0 {
        report.messages.push(Note::loss(
            LossCode::DroppedFeature,
            "truncated TLV record encountered before end of file; remaining bytes were skipped",
        ));
    }
    if !unknown_kinds.is_empty() {
        let summary: Vec<String> = unknown_kinds.iter().map(|(k, n)| format!("{n} of kind {k}")).collect();
        report.messages.push(Note::loss(
            LossCode::DroppedFeature,
            format!("unsupported entity kinds were skipped: {}", summary.join(", ")),
        ));
    }
    report.skipped = (bad_coords + inserts + unknown_kinds.values().sum::<u64>()) as usize;
    if bad_coords > 0 {
        report.messages.push(Note::loss(
            LossCode::DroppedFeature,
            format!("{bad_coords} entities with invalid coordinates were skipped"),
        ));
    }

    let transformer = match resolved_crs.filter(|c| *c != Crs::LonLat) {
        Some(c) => Some((c.transformer().map_err(DataError::Format)?, c)),
        None => None,
    };

    let mut out = Vec::new();
    for mut ds in [points, lines, polygons] {
        if ds.features.is_empty() {
            continue;
        }
        let mut rep = if out.is_empty() { report.clone() } else { ReadReport::default() };
        if let Some((t, c)) = &transformer {
            ds.held_in = *c;
            let generation = crate::raster::crs::grid_generation();
            let counted = crate::ReadPlaces::by(&ds.features, |g| crate::io::places_lonlat(g, t))?;
            ds.features.retain_rows(|f| f.has_geometry());
            ds.features.keep_lonlat_extent(*c, generation, counted.all);
            rep.messages.extend(crate::io::kept_unplaced_note("features", counted.unplaced, counted.placed == 0, *c));
            rep.messages.extend(crate::io::beyond_lonlat_note("features", counted.beyond, *c));
        }
        out.push((ds, rep));
    }

    if out.is_empty() {
        return Err(DataError::Format(match opts.layer {
            Some(l) => format!("{file_name}: nothing drawn on layer '{l}'"),
            None => format!("{file_name}: nothing RustGIS draws"),
        }));
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_tlv(buf: &mut Vec<u8>, tag: u8, payload: &[u8]) {
        buf.push(tag);
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
    }

    fn write_pstr(buf: &mut [u8], offset: usize, text: &str, cap: usize) {
        let (encoded, _, _) = WINDOWS_1254.encode(text);
        let n = encoded.len().min(cap);
        buf[offset] = n as u8;
        buf[offset + 1..offset + 1 + n].copy_from_slice(&encoded[..n]);
    }

    fn write_varint(out: &mut Vec<u8>, mut value: usize) {
        loop {
            let mut b = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                b |= 0x80;
            }
            out.push(b);
            if value == 0 {
                break;
            }
        }
    }

    fn write_dotnet_str(out: &mut Vec<u8>, s: &str) {
        write_varint(out, s.len());
        out.extend_from_slice(s.as_bytes());
    }

    fn make_entity_15(kind: u8, layer: u8, ref_e: f64, ref_n: f64, z: Option<f32>, extra: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; BASE_RECORD_15 + extra.len()];
        p[1] = kind;
        p[2] = layer;
        p[3..11].copy_from_slice(&ref_n.to_le_bytes());
        p[11..19].copy_from_slice(&ref_e.to_le_bytes());
        if let Some(zv) = z {
            p[19..23].copy_from_slice(&zv.to_le_bytes());
        }
        p[BASE_RECORD_15..].copy_from_slice(extra);
        p
    }

    fn make_synthetic_ncz() -> Vec<u8> {
        // Minimal 0x78-byte header TLV payload (starts at 0x00 with tag 0x01)
        let mut buf = vec![0u8; 0x78];
        buf[0] = 0x01;
        buf[1..5].copy_from_slice(&(0x73u32).to_le_bytes()); // TLV len = 0x78 - 5

        // Layer table (TLV 0x06): 2 layers
        let layer_offset = buf.len() as u32;
        buf[0x0d..0x11].copy_from_slice(&layer_offset.to_le_bytes());
        let mut layer_payload = vec![0u8; 17 + 2 * 29];
        write_pstr(&mut layer_payload, 17, "PARSEL", 20);
        layer_payload[17 + 21] = 1;
        write_pstr(&mut layer_payload, 17 + 29, "YAZI_İMAR", 20);
        layer_payload[17 + 29 + 21] = 3;
        push_tlv(&mut buf, 0x06, &layer_payload);

        // LEX.ST2 style table (TLV 0x1C)
        let mut st_payload = vec![0u8; 11 + 8 + 2 * 256];
        write_pstr(&mut st_payload, 0, "LEX.ST2", 10);
        st_payload[11 + 4..11 + 8].copy_from_slice(&2u32.to_le_bytes());
        // Layer 0 RGB = #ff0044
        st_payload[11 + 8 + 55] = 0xff;
        st_payload[11 + 8 + 56] = 0x00;
        st_payload[11 + 8 + 57] = 0x44;
        // Layer 1 RGB = #00aa88
        st_payload[11 + 8 + 256 + 55] = 0x00;
        st_payload[11 + 8 + 256 + 56] = 0xaa;
        st_payload[11 + 8 + 256 + 57] = 0x88;
        push_tlv(&mut buf, 0x1c, &st_payload);

        // Entity section start (0x0D) + dummy block record (must be skipped) + end of blocks (0x17)
        let entity_offset = buf.len() as u32;
        buf[0x29..0x2d].copy_from_slice(&entity_offset.to_le_bytes());
        push_tlv(&mut buf, 0x0d, &[]);
        let block_pt = make_entity_15(KIND_POINT, 0, 0.0, 0.0, None, &[0u8; 17]);
        push_tlv(&mut buf, 0x15, &block_pt);
        push_tlv(&mut buf, 0x17, &[]);

        // 1) POINT: N1 at (500010, 4500020), z = 12.5
        let mut pt_extra = vec![0u8; 17];
        write_pstr(&mut pt_extra, 0, "N1", 16);
        let pt = make_entity_15(KIND_POINT, 0, 500_010.0, 4_500_020.0, Some(12.5), &pt_extra);
        push_tlv(&mut buf, 0x15, &pt);

        // 2) TEXT with Turkish characters
        let txt_str = "İmar Yolu Şehir";
        let (txt_bytes, _, _) = WINDOWS_1254.encode(txt_str);
        let mut txt_extra = vec![0u8; 12 + txt_bytes.len()];
        txt_extra[0..4].copy_from_slice(&2.5f32.to_le_bytes());
        txt_extra[4..8].copy_from_slice(&0.5f32.to_le_bytes());
        txt_extra[8] = b'L';
        txt_extra[11] = txt_bytes.len() as u8;
        txt_extra[12..].copy_from_slice(&txt_bytes);
        let tx = make_entity_15(KIND_TEXT, 1, 500_020.0, 4_500_030.0, None, &txt_extra);
        push_tlv(&mut buf, 0x15, &tx);

        // 3) SMART object (TLV length excludes 81-byte common header!)
        let mut props = Vec::new();
        props.extend_from_slice(&1u32.to_le_bytes());
        write_dotnet_str(&mut props, "genislik");
        props.push(0); // type byte
        write_dotnet_str(&mut props, "12");
        write_dotnet_str(&mut props, "Genişlik");
        props.extend_from_slice(&[0u8; 7]);
        let mut smart = make_entity_15(KIND_SMART, 0, 500_050.0, 4_500_050.0, None, &props);
        smart[45..53].copy_from_slice(&4_500_040.0f64.to_le_bytes());
        smart[53..61].copy_from_slice(&500_040.0f64.to_le_bytes());
        smart[61..69].copy_from_slice(&4_500_060.0f64.to_le_bytes());
        smart[69..77].copy_from_slice(&500_060.0f64.to_le_bytes());
        buf.push(0x15);
        buf.extend_from_slice(&(props.len() as u32).to_le_bytes()); // quirky NCZ smart length
        buf.extend_from_slice(&smart);

        // 4) LINE after SMART (verifies SMART length quirk didn't desync parser)
        let mut line_extra = vec![0u8; 20];
        line_extra[0..8].copy_from_slice(&4_500_100.0f64.to_le_bytes());
        line_extra[8..16].copy_from_slice(&500_100.0f64.to_le_bytes());
        let ln = make_entity_15(KIND_LINE, 0, 500_000.0, 4_500_000.0, None, &line_extra);
        push_tlv(&mut buf, 0x15, &ln);

        // 5) Closed filled POLYGON ("101/5")
        let mut poly_extra = vec![0u8; 27 + 4 * 24];
        write_pstr(&mut poly_extra, 0, "101/5", 8);
        poly_extra[15] = 0x03; // closed | filled
        poly_extra[19..27].copy_from_slice(&2500.0f64.to_le_bytes());
        let ring = [
            (500_000.0f64, 4_500_000.0f64, 10.0f64),
            (500_050.0, 4_500_000.0, 10.0),
            (500_050.0, 4_500_050.0, 10.0),
            (500_000.0, 4_500_050.0, 10.0),
        ];
        for (i, (e, n, z)) in ring.iter().enumerate() {
            let a = 27 + i * 24;
            poly_extra[a..a + 8].copy_from_slice(&n.to_le_bytes());
            poly_extra[a + 8..a + 16].copy_from_slice(&e.to_le_bytes());
            poly_extra[a + 16..a + 24].copy_from_slice(&z.to_le_bytes());
        }
        let poly = make_entity_15(KIND_POLY, 0, 500_000.0, 4_500_000.0, None, &poly_extra);
        push_tlv(&mut buf, 0x15, &poly);

        // 6) INSERT (skipped + reported)
        let ins = make_entity_15(KIND_INSERT, 0, 500_000.0, 4_500_000.0, None, &[]);
        push_tlv(&mut buf, 0x15, &ins);

        // 7) Unknown entity kind 99 (skipped + reported)
        let unk = make_entity_15(99, 0, 500_000.0, 4_500_000.0, None, &[]);
        push_tlv(&mut buf, 0x15, &unk);

        // Update total file length at offset 0x05
        let total_len = buf.len() as u32;
        buf[5..9].copy_from_slice(&total_len.to_le_bytes());
        buf
    }

    #[test]
    fn reads_synthetic_ncz_entities_and_styles() {
        let bytes = make_synthetic_ncz();
        let layer_info = layers("sample.ncz", &bytes).ok().unwrap_or_default();
        assert_eq!(layer_info.len(), 2);
        assert_eq!(layer_info[0].name, "PARSEL");
        assert_eq!(layer_info[0].rgb.as_deref(), Some("#ff0044"));
        assert_eq!(layer_info[1].name, "YAZI_İMAR");
        assert_eq!(layer_info[1].rgb.as_deref(), Some("#00aa88"));

        let out = read("sample.ncz", &bytes, &Options::default()).ok().unwrap_or_default();
        assert_eq!(out.len(), 3, "expected points, lines and polygons datasets");

        let (pts, rep) = &out[0];
        assert_eq!(pts.geometry_type, GeometryType::Point);
        // POINT + TEXT + SMART (block point before 0x17 must be skipped)
        assert_eq!(pts.features.len(), 3);
        assert_eq!(pts.features[0].geometry, Some(Geometry::Point(Coord::new(500_010.0, 4_500_020.0))));
        assert_eq!(pts.features[0].attrs[1], Value::Text("POINT".into()));
        assert_eq!(pts.features[0].attrs[2], Value::Text("N1".into()));
        assert_eq!(pts.features[0].attrs[5], Value::Text("#ff0044".into()));
        assert_eq!(pts.features[0].attrs[9], Value::Float(12.5));

        assert_eq!(pts.features[1].attrs[1], Value::Text("TEXT".into()));
        assert_eq!(pts.features[1].attrs[6], Value::Text("İmar Yolu Şehir".into()));

        assert_eq!(pts.features[2].attrs[1], Value::Text("SMART".into()));
        assert_eq!(pts.features[2].attrs[6], Value::Text("12 m".into()));

        let (lns, _) = &out[1];
        assert_eq!(lns.geometry_type, GeometryType::Polyline);
        assert_eq!(lns.features.len(), 1);
        assert_eq!(lns.features[0].attrs[1], Value::Text("LINE".into()));

        let (polys, _) = &out[2];
        assert_eq!(polys.geometry_type, GeometryType::Polygon);
        assert_eq!(polys.features.len(), 1);
        assert_eq!(polys.features[0].attrs[2], Value::Text("101/5".into()));
        assert_eq!(polys.features[0].attrs[10], Value::Float(2500.0));
        assert_eq!(polys.features[0].attrs[11], Value::Bool(true));

        assert_eq!(rep.skipped, 2, "expected INSERT + unknown kind 99 to be skipped");
    }

    #[test]
    fn rejects_invalid_and_truncated_input_without_panic() {
        assert!(read("bad.ncz", b"", &Options::default()).is_err());
        assert!(read("bad.ncz", b"not an ncz file at all", &Options::default()).is_err());
        let mut short = vec![0u8; 0x80];
        short[0] = 0x01;
        assert!(read("short.ncz", &short, &Options::default()).is_err());
    }
}
