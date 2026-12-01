//! Refuse unsupported short-cell records before the workbook reader can omit attributes.
//! Record framing follows [MS-XLSB] §2.1.4 (not the undocumented short-cell payloads):
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xlsb/7bf1de78-9cda-4002-8411-086f79cd4b60>.

use crate::{DataError, Result};

/// Checks binary worksheet streams before any workbook entry point can omit their cells.
/// calamine 0.38 accepts worksheet targets only in `xl/worksheets/` (Xlsb::read_workbook).
/// Other targets are refused before any cells are read. Match that boundary, independently of
/// content-type declarations, so unrelated binary parts are never mistaken for worksheets.
/// This uses existing ZIP buffers, skips payloads without copying and looks at Cancel per record.
/// All worksheet streams are checked, including ones a caller did not select.
pub(super) fn check(entries: &[(String, Vec<u8>)]) -> Result<()> {
    if !entries.iter().any(|(name, _)| name.eq_ignore_ascii_case("xl/workbook.bin")) {
        return Ok(());
    }
    for (name, data) in entries {
        crate::progress::check()?;
        let path = name.replace('\\', "/").to_ascii_lowercase();
        // Relationship metadata lives beside worksheet streams but is XML, not cell records.
        let relationship =
            path.rsplit_once('/').is_some_and(|(dir, leaf)| dir.rsplit('/').next() == Some("_rels") && leaf.ends_with(".rels"));
        if !path.starts_with("xl/worksheets/") || relationship {
            continue;
        }
        check_sheet(data).map_err(|e| match e {
            DataError::Cancelled => e,
            DataError::Unsupported(reason) => DataError::Unsupported(format!("spreadsheet part '{name}': {reason}")),
            _ => DataError::Format(format!("spreadsheet part '{name}': {e}")),
        })?;
    }
    Ok(())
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
    while !data.is_empty() {
        crate::progress::check()?;
        let kind = number(&mut data, 2)?;
        let size = number(&mut data, 4)?;
        if kind == 146 {
            return Ok(());
        }
        // calamine 0.38 skips these short-cell encodings without yielding their values.
        // Refuse this unsupported layout even when the workbook itself is valid.
        if (0x0c..=0x12).contains(&kind) {
            return Err(DataError::Unsupported(
                "unsupported XLSB short-cell records; no data was imported. Save the workbook as XLSX and open that copy".into(),
            ));
        }
        data = data.get(size..).ok_or_else(damaged)?;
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
            for folder in ["worksheets", "worksheets/nested", "elsewhere"] {
                let mut entries = crate::zip::read(original).unwrap();
                let target = format!("{folder}/renamed.bin");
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
        check_sheet(&[0x92, 0x01, 0, 6, 0xff]).unwrap();
        for bytes in [&[0x81][..], &[0x81, 0x80], &[6, 0x80], &[6, 2, 0], &[6, 0xff, 0xff, 0xff, 0xff]] {
            assert!(check_sheet(bytes).unwrap_err().to_string().contains("cut short"));
        }
    }
}
