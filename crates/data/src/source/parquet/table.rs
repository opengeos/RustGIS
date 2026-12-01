//! A Parquet file with no geometry column, read as a standalone table (#3539): its top-level
//! columns with the types the GeoParquet reader gives attribute columns, and every row, within the
//! limits of a GeoParquet's row groups.

use super::{Budget, ColumnValues, FileReader, column_kind, err, field_type, max_decoded_bytes, read_values, whole_group};
use crate::source::{Batch, FeatureSource, Request, SourceInfo, clamp_limit};
use crate::{DataError, Feature, Field, GeometryType, Result};
use rustgis_geom::Extent;
use std::collections::HashSet;
use std::sync::Arc;

/// The format a [`ParquetTable`]'s [`SourceInfo`] gives, which tells it from a GeoParquet.
pub const TABLE_FORMAT: &str = "Parquet";

/// A Parquet file with no geometry column, whose rows have no place.
pub struct ParquetTable {
    /// The local file, observed again at each read.
    path: Option<std::path::PathBuf>,
    info: SourceInfo,
    reader: Arc<dyn FileReader>,
    /// Leaf column index of each field, in `info.fields` order.
    field_cols: Vec<usize>,
}

impl ParquetTable {
    pub(super) fn new(reader: Arc<dyn FileReader>, name: &str, path: Option<&std::path::Path>) -> Self {
        let md = reader.metadata();
        let schema = md.file_metadata().schema_descr();
        let (mut fields, mut field_cols) = (Vec::new(), Vec::new());
        for i in 0..schema.num_columns() {
            let c = schema.column(i);
            if c.path().parts().len() != 1 || c.max_rep_level() != 0 {
                continue;
            }
            if let Some(ty) = field_type(&c) {
                fields.push(Field::new(c.name().to_string(), ty));
                field_cols.push(i);
            }
        }
        let read: HashSet<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        let left_out: Vec<(String, String)> = schema
            .root_schema()
            .get_fields()
            .iter()
            .filter(|t| !read.contains(t.name()))
            .map(|t| (t.name().to_string(), column_kind(t).to_string()))
            .collect();
        let mut info = SourceInfo {
            name: name.to_string(),
            format: TABLE_FORMAT,
            geometry_type: GeometryType::None,
            fields,
            extent: Extent::EMPTY,
            count: u64::try_from(md.file_metadata().num_rows()).ok(),
            crs: String::new(),
            indexed: false,
            notes: Default::default(),
            zm_dropped: false,
        };
        info.note_columns(
            &left_out,
            ["of a type RustGIS has no field for was left out", "of types RustGIS has no field for were left out"],
        );
        ParquetTable { path: path.map(std::path::Path::to_path_buf), info, reader, field_cols }
    }
}

impl FeatureSource for ParquetTable {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    /// The first rows up to the request's limit, in the file's order; a read by place meets none.
    fn read(&self, req: &Request) -> Result<Batch> {
        if let Some(path) = &self.path {
            crate::provenance::path(path);
        }
        let mut batch = Batch { complete: true, ..Batch::default() };
        if req.extent.is_some() || req.own.is_some() {
            return Ok(batch);
        }
        let limit = clamp_limit(req.limit);
        let md = self.reader.metadata();
        let mut base = 0u64;
        for g in 0..md.num_row_groups() {
            let rows = whole_group(g, md.row_group(g).num_rows(), super::MAX_GROUP_ROWS)?;
            batch.matched = batch.matched.saturating_add(rows as u64);
            let wanted = rows.min(limit.saturating_sub(batch.features.len()));
            if wanted > 0 {
                let take: Vec<bool> = (0..rows).map(|r| r < wanted).collect();
                let rg = self.reader.get_row_group(g).map_err(err)?;
                let budget = Budget::new(max_decoded_bytes(), g);
                let attrs: Vec<ColumnValues> =
                    self.field_cols.iter().map(|&c| read_values(rg.as_ref(), c, &take, &budget)).collect::<Result<_>>()?;
                if attrs.iter().any(|a| a.values.len() != wanted) {
                    return Err(DataError::Format(format!("Parquet: row group {g} has columns shorter than its rows")));
                }
                for k in 0..wanted {
                    let attrs = attrs
                        .iter()
                        .enumerate()
                        .map(|(field, col)| col.value(k, field, &mut batch.unread_dates, &mut batch.rounded_dates))
                        .collect();
                    batch.features.push(Feature { id: base.saturating_add(k as u64 + 1), geometry: None, attrs });
                }
            }
            base = base.saturating_add(rows as u64);
        }
        batch.complete = batch.features.len() as u64 == batch.matched;
        Ok(batch)
    }
}
