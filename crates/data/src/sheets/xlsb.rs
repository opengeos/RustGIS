//! Refuse unsupported short-cell records before the workbook reader can omit attributes.
//! Record framing follows [MS-XLSB] §2.1.4 (not the undocumented short-cell payloads):
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xlsb/7bf1de78-9cda-4002-8411-086f79cd4b60>.

use std::collections::HashMap;

use crate::{DataError, Result};

/// Checks the sheet parts named by the workbook's bundle records and relationship targets.
/// ZIP names are normalized as calamine's lookup is; a worksheet's extension never determines
/// whether it is checked. Unreferenced parts, including genuine relationship XML, are not cells.
/// Existing ZIP buffers are borrowed; the index and relationship strings scale with package
/// metadata rather than cell count. Every record and XML event looks at Cancel.
pub(super) fn check(entries: &[(String, Vec<u8>)]) -> Result<()> {
    if !entries.iter().any(|(name, _)| name.eq_ignore_ascii_case("xl/workbook.bin") || name.eq_ignore_ascii_case(r"xl\workbook.bin")) {
        return Ok(());
    }
    let mut parts = HashMap::new();
    for (name, data) in entries {
        crate::progress::check()?;
        parts.insert(part_name(name), (name.as_str(), data.as_slice()));
    }
    let Some((_, mut workbook)) = parts.get("xl/workbook.bin").copied() else { return Ok(()) };
    let targets = match parts.get("xl/_rels/workbook.bin.rels") {
        Some((_, data)) => relationships(data)?,
        None => HashMap::new(),
    };
    while let Some((kind, payload)) = record(&mut workbook)? {
        crate::progress::check()?;
        if kind == 144 {
            // BrtEndBundleShs: calamine stops reading sheet declarations here too.
            break;
        }
        if kind != 156 {
            // BrtBundleSh
            continue;
        }
        let length = payload.get(8..12).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_le_bytes).ok_or_else(damaged)?;
        if length == u32::MAX {
            continue;
        }
        let end = (length as usize).checked_mul(2).and_then(|n| n.checked_add(12)).ok_or_else(damaged)?;
        let id = encoding_rs::UTF_16LE.decode(payload.get(12..end).ok_or_else(damaged)?).0;
        let target = targets.get(id.as_ref()).ok_or_else(|| DataError::Format("an XLSB sheet has no workbook relationship".into()))?;
        // These are the three sheet directories the pinned reader accepts. Other targets are
        // refused by it before reading cells; chart/dialog paths can still contain cell records.
        if !matches!(target.split('/').next(), Some("worksheets" | "chartsheets" | "dialogsheets")) {
            continue;
        }
        let path = part_name(&format!("xl/{target}"));
        let (name, data) = parts.get(&path).ok_or_else(|| DataError::Format("an XLSB sheet part is missing".into()))?;
        check_sheet(data).map_err(|e| match e {
            DataError::Cancelled => e,
            DataError::Unsupported(reason) => DataError::Unsupported(format!("spreadsheet part '{name}': {reason}")),
            _ => DataError::Format(format!("spreadsheet part '{name}': {e}")),
        })?;
    }
    Ok(())
}

/// The same ZIP path key used by the workbook reader, retaining neither payloads nor file copies.
fn part_name(name: &str) -> String {
    name.replace('\\', "/").to_ascii_lowercase()
}

/// Resolves workbook relationship IDs with the existing streaming XML reader. No namespace
/// tree or recursion is built; target strings are decoded without interpreting them as URLs.
fn relationships(data: &[u8]) -> Result<HashMap<String, String>> {
    use quick_xml::{XmlVersion, events::Event};
    let mut reader = quick_xml::Reader::from_reader(data);
    let mut targets = HashMap::new();
    loop {
        crate::progress::check()?;
        let event = reader.read_event().map_err(|e| DataError::Format(format!("XLSB workbook relationships: {e}")))?;
        match event {
            Event::Start(element) | Event::Empty(element) if element.name().as_ref() == "Relationship" => {
                let mut id = None;
                let mut target = None;
                for attribute in element.attributes() {
                    let attribute = attribute.map_err(|e| DataError::Format(format!("XLSB workbook relationships: {e}")))?;
                    if matches!(attribute.key.as_ref(), "Id" | "Target") {
                        let value = attribute
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map_err(|e| DataError::Format(format!("XLSB workbook relationships: {e}")))?
                            .into_owned();
                        if attribute.key.as_ref() == "Id" {
                            id = Some(value);
                        } else {
                            target = Some(value);
                        }
                    }
                }
                if let (Some(id), Some(target)) = (id, target) {
                    targets.insert(id, target);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(targets)
}

/// Borrows one bounded record payload and advances to the next boundary without scanning inside it.
fn record<'a>(data: &mut &'a [u8]) -> Result<Option<(usize, &'a [u8])>> {
    if data.is_empty() {
        return Ok(None);
    }
    let kind = number(data, 2)?;
    let size = number(data, 4)?;
    let bytes = *data;
    let payload = bytes.get(..size).ok_or_else(damaged)?;
    *data = bytes.get(size..).ok_or_else(damaged)?;
    Ok(Some((kind, payload)))
}

/// Reads the bounded base-128 type or size field. The final byte contributes only its low seven
/// bits; the size field's fourth-byte high bit is ignored (MS-XLSB 2.1.4), not a fifth-byte marker.
fn number(data: &mut &[u8], most: usize) -> Result<usize> {
    let mut value = 0;
    for i in 0..most {
        let (&byte, rest) = data.split_first().ok_or_else(damaged)?;
        *data = rest;
        value |= usize::from(byte & 0x7f) << (i * 7);
        if byte & 0x80 == 0 || i + 1 == most {
            return Ok(value);
        }
    }
    Err(damaged())
}

fn damaged() -> DataError {
    DataError::Format("an XLSB record is cut short or has an invalid length".into())
}

/// Only record boundaries are interpreted; bytes resembling a record inside cell data are ignored.
fn check_sheet(mut data: &[u8]) -> Result<()> {
    let mut in_data = false;
    while let Some((kind, _)) = record(&mut data)? {
        crate::progress::check()?;
        if kind == 145 {
            // BrtBeginSheetData
            in_data = true;
        } else if kind == 146 && in_data {
            // BrtEndSheetData
            return Ok(());
        }
        // calamine 0.38 skips these short-cell encodings without yielding their values.
        // Refuse this unsupported layout even when the workbook itself is valid.
        if (0x0c..=0x12).contains(&kind) {
            return Err(DataError::Unsupported(
                "unsupported XLSB short-cell records; no data was imported. Save the workbook as XLSX and open that copy".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Record framing, rather than one byte spelling, decides which worksheet data is refused.
    #[test]
    fn worksheet_headers_do_not_bypass_short_cell_checks() {
        for short in [false, true] {
            let original: &[u8] = if short {
                include_bytes!("../../../engine/testdata/reading-losses/book-short.xlsb")
            } else {
                include_bytes!("../../../engine/testdata/reading-losses/book-clean.xlsb")
            };
            for prefix in [[0x81, 0x01], [0x81, 0x81], [0x93, 0x01]] {
                let mut entries = crate::zip::read(original).unwrap();
                let sheet = &mut entries.iter_mut().find(|(name, _)| name == "xl/worksheets/sheet1.bin").unwrap().1;
                sheet.get_mut(..2).unwrap().copy_from_slice(&prefix);
                let bytes = crate::zip::write(&entries).unwrap();
                let result = crate::sheets::read(&bytes, "a", None, &Default::default());
                if short {
                    assert!(result.unwrap_err().to_string().contains("unsupported XLSB short-cell records"), "{prefix:?}");
                } else {
                    let (ds, report) = result.unwrap();
                    assert_eq!(ds.fields.len(), 2);
                    assert_eq!(ds.features[0].attrs, [crate::Value::Int(7), crate::Value::Null]);
                    assert!(report.messages.is_empty());
                }
            }
        }
    }

    /// Unrelated binary parts are not worksheets; renamed supported sheets still get checked.
    #[test]
    fn worksheet_guard_matches_the_readers_supported_paths() {
        for short in [false, true] {
            let original: &[u8] = if short {
                include_bytes!("../../../engine/testdata/reading-losses/book-short.xlsb")
            } else {
                include_bytes!("../../../engine/testdata/reading-losses/book-clean.xlsb")
            };
            for (folder, leaf) in [
                ("worksheets", "renamed.bin"),
                ("worksheets/nested", "renamed.bin"),
                ("worksheets/_rels", "renamed.bin.rels"),
                ("chartsheets", "renamed.bin"),
                ("dialogsheets", "renamed.bin"),
                ("elsewhere", "renamed.bin"),
            ] {
                let mut entries = crate::zip::read(original).unwrap();
                let target = format!("{folder}/{leaf}");
                let sheet = entries.iter_mut().find(|(name, _)| name == "xl/worksheets/sheet1.bin").unwrap();
                sheet.0 = format!("xl/{target}");
                let rels = &mut entries.iter_mut().find(|(name, _)| name == "xl/_rels/workbook.bin.rels").unwrap().1;
                *rels = String::from_utf8(rels.clone()).unwrap().replace("worksheets/sheet1.bin", &target).into_bytes();
                let types = &mut entries.iter_mut().find(|(name, _)| name == "[Content_Types].xml").unwrap().1;
                *types = String::from_utf8(types.clone())
                    .unwrap()
                    .replace("/xl/worksheets/sheet1.bin", &format!("/xl/{target}"))
                    .replace(
                        "</Types>",
                        "<Override PartName=\"/xl/embeddings/object1.bin\" ContentType=\"application/octet-stream\"/></Types>",
                    )
                    .into_bytes();
                // An opaque unused part can have these bytes without being an XLSB record stream.
                entries.push(("xl/embeddings/object1.bin".into(), vec![0x81, 0x01, 0x80]));
                entries.push(("xl/worksheets/unused.bin".into(), vec![0x81, 0x01, 0x80]));
                entries.push((
                    format!("xl/{folder}/_rels/renamed.bin.rels"),
                    br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/" TargetMode="External"/></Relationships>"#.to_vec(),
                ));
                let bytes = crate::zip::write(&entries).unwrap();
                let result = crate::sheets::read(&bytes, "a", None, &Default::default());
                if folder == "elsewhere" {
                    // calamine 0.38 refuses this path before reading cells; no attributes can slip by.
                    let error = result.unwrap_err().to_string();
                    assert!(error.contains("Cannot detect file format"), "{error}");
                    let direct = calamine::open_workbook_from_rs::<calamine::Xlsb<_>, _>(std::io::Cursor::new(bytes.as_slice()));
                    let error = direct.err().unwrap().to_string();
                    assert!(error.contains("BoundSheet8:dt"), "{error}");
                } else if short {
                    assert!(result.unwrap_err().to_string().contains("unsupported XLSB short-cell records"));
                } else {
                    let (ds, report) = result.unwrap();
                    assert_eq!(
                        ds.fields,
                        [crate::Field::new("id", crate::FieldType::Integer), crate::Field::new("note", crate::FieldType::Text)]
                    );
                    assert_eq!(ds.features.len(), 1);
                    assert_eq!(ds.features[0].attrs, [crate::Value::Int(7), crate::Value::Null]);
                    assert_eq!(ds.features[0].geometry, Some(crate::Geometry::Point(rustgis_geom::Coord::new(1.0, 2.0))));
                    assert!(report.messages.is_empty());
                }
            }
        }
    }

    /// An end marker before sheet data cannot hide cells the workbook reader still consumes.
    #[test]
    fn early_end_marker_does_not_bypass_short_cell_checks() {
        for short in [false, true] {
            let original: &[u8] = if short {
                include_bytes!("../../../engine/testdata/reading-losses/book-short.xlsb")
            } else {
                include_bytes!("../../../engine/testdata/reading-losses/book-clean.xlsb")
            };
            let mut entries = crate::zip::read(original).unwrap();
            let sheet = &mut entries.iter_mut().find(|(name, _)| name == "xl/worksheets/sheet1.bin").unwrap().1;
            sheet.splice(..0, [0x92, 0x01, 0]);
            let bytes = crate::zip::write(&entries).unwrap();
            let result = crate::sheets::read(&bytes, "a", None, &Default::default());
            if short {
                assert!(result.unwrap_err().to_string().contains("unsupported XLSB short-cell records"));
            } else {
                let (ds, report) = result.unwrap();
                assert_eq!(ds.fields.len(), 2);
                assert_eq!(ds.features[0].attrs, [crate::Value::Int(7), crate::Value::Null]);
                assert!(report.messages.is_empty());
            }
        }
    }

    /// MS-XLSB 2.1.4 ignores the last size byte's high bit; both encodings retain the workbook.
    #[test]
    fn four_byte_record_sizes_ignore_the_last_high_bit() {
        let clean = include_bytes!("../../../engine/testdata/reading-losses/book-clean.xlsb");
        for last in [0, 0x80] {
            let mut entries = crate::zip::read(clean).unwrap();
            let sheet = &mut entries.iter_mut().find(|(name, _)| name == "xl/worksheets/sheet1.bin").unwrap().1;
            let at = sheet.windows(3).position(|b| b == [0x91, 0x01, 0]).unwrap();
            sheet.splice(at + 2..at + 3, [0x80, 0x80, 0x80, last]);
            let bytes = crate::zip::write(&entries).unwrap();
            let (ds, report) = crate::sheets::read(&bytes, "a", None, &Default::default()).unwrap();
            assert_eq!(ds.fields, [crate::Field::new("id", crate::FieldType::Integer), crate::Field::new("note", crate::FieldType::Text)]);
            assert_eq!(ds.features.len(), 1);
            assert_eq!(ds.features[0].attrs, [crate::Value::Int(7), crate::Value::Null]);
            assert_eq!(ds.features[0].geometry, Some(crate::Geometry::Point(rustgis_geom::Coord::new(1.0, 2.0))));
            assert!(report.messages.is_empty());
        }
    }

    /// Unsupported short-cell IDs are refused at record boundaries, never by matching payload bytes.
    #[test]
    fn framing_does_not_scan_payloads_and_refuses_truncated_headers() {
        for kind in 0x0c..=0x12 {
            assert!(check_sheet(&[kind, 0]).unwrap_err().to_string().contains("short-cell"));
            check_sheet(&[6, 2, kind, 0]).unwrap();
        }
        check_sheet(&[0x91, 0x01, 0, 0x92, 0x01, 0, 6, 0xff]).unwrap();
        for bytes in [&[0x81][..], &[0x81, 0x80], &[6, 0x80], &[6, 2, 0], &[6, 0xff, 0xff, 0xff, 0xff]] {
            assert!(check_sheet(bytes).unwrap_err().to_string().contains("cut short"));
        }
    }
}
