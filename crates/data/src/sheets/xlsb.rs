//! Refuse unsupported short-cell records before the workbook reader can omit attributes.
//! Record framing follows [MS-XLSB] §2.1.4 (not the undocumented short-cell payloads):
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xlsb/7bf1de78-9cda-4002-8411-086f79cd4b60>.

use crate::{DataError, Result};

/// Checks binary worksheet streams before any workbook entry point can omit their cells.
/// A worksheet starts with BrtBeginSheet (129). Inspecting the framing, rather than content-type
/// declarations, also covers a workbook whose declarations are absent or name a different type.
/// This uses existing ZIP buffers, skips payloads without copying and looks at Cancel per record.
/// All worksheet streams are checked, including ones a caller did not select.
pub(super) fn check(entries: &[(String, Vec<u8>)]) -> Result<()> {
    if !entries.iter().any(|(name, _)| name.eq_ignore_ascii_case("xl/workbook.bin")) {
        return Ok(());
    }
    for (name, data) in entries {
        crate::progress::check()?;
        if !data.starts_with(&[0x81, 0x01]) {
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

/// Reads a bounded base-128 integer, refusing a truncated or overlong record header.
fn number(data: &mut &[u8], most: usize) -> Result<usize> {
    let mut value = 0;
    for i in 0..most {
        let (&byte, rest) = data.split_first().ok_or_else(damaged)?;
        *data = rest;
        value |= usize::from(byte & 0x7f) << (i * 7);
        if byte & 0x80 == 0 {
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

    /// Reserved short-cell IDs are refused at record boundaries, never by matching payload bytes.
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
