//! Exports read by a program that isn't RustGIS: reading a file back with the reader that goes with
//! its writer can't show a name or a value only RustGIS finds. [`READ_BY`] names every extension
//! RustGIS writes, and [`held`] says what its format, or the program, changes.
use super::*;
use crate::{Coord, Field, FieldType, Geometry};
use serde_json::{Value as Json, json};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Program {
    Gdal,
    /// For GeoParquet, which the packaged GDAL doesn't read.
    DuckDb,
}
use Program::*;

const READ_BY: &[(&str, Program)] = &[
    ("geojson", Gdal),
    ("json", Gdal),
    ("csv", Gdal),
    ("shp", Gdal),
    ("zip", Gdal),
    ("kml", Gdal),
    ("kmz", Gdal),
    ("gpx", Gdal),
    ("gpkg", Gdal),
    ("fgb", Gdal),
    ("parquet", DuckDb),
    ("geoparquet", DuckDb),
];

/// A column and its values in the layer's two rows. `name` tells the rows apart.
type Column = (&'static str, FieldType, [Json; 2]);

/// Names other formats and programs change, and values they could mistake for something else.
fn columns() -> Vec<Column> {
    use FieldType::*;
    vec![
        ("name", Text, [json!("N1"), json!("N2")]),
        ("description", Text, [json!("D1"), json!("<b>&amp;</b>")]),
        ("id", Text, [json!("x1"), json!("x2")]),
        ("two words", Text, [json!("a b"), json!("c d")]),
        ("dotted.name", Text, [json!("d1"), json!(null)]),
        ("Shape.STArea()", Text, [json!("5 ha"), json!("6 ha")]),
        ("Größe", Text, [json!("Zürich"), json!("東京")]),
        ("1st", Text, [json!("n1"), json!("n2")]),
        ("long_name_first", Text, [json!("l1"), json!("l2")]),
        ("long_name_second", Text, [json!("m1"), json!("m2")]),
        ("digits", Text, [json!("007"), json!("1e3")]),
        ("quoted", Text, [json!("say \"hi\", 'you'"), json!("one\ntwo")]),
        ("padded", Text, [json!(" both "), json!("")]),
        ("whole", Integer, [json!(42), json!(-7)]),
        ("big", Integer, [json!(9007199254740993i64), json!(-9007199254740993i64)]),
        ("ratio", Double, [json!(0.1), json!(-1234567.891)]),
        ("open", Boolean, [json!(true), json!(false)]),
        ("day", Date, [json!("2026-02-28"), json!("1969-12-31")]),
        ("seen", DateTime, [json!("2026-02-28T13:45:06"), json!("1969-12-31T23:59:59")]),
        ("never", Text, [json!(null), json!(null)]),
        ("later", Text, [json!(null), json!("late")]),
    ]
}

const PLACES: [[f64; 2]; 2] = [[8.5, 47.25], [-9.5, -48.25]];

fn layer() -> Dataset {
    let fields = columns().into_iter().map(|(name, ty, _)| Field::new(name, ty)).collect();
    let mut ds = Dataset::new("places", GeometryType::Point, fields);
    for (row, [x, y]) in PLACES.into_iter().enumerate() {
        let value = |(_, ty, values): Column| match (&values[row], ty) {
            (Json::Null, _) => Value::Null,
            (Json::Bool(b), _) => Value::Bool(*b),
            (Json::String(s), FieldType::Date) => Value::Date(crate::Date::parse(s).unwrap()),
            (Json::String(s), FieldType::DateTime) => Value::DateTime(crate::DateTime::parse(s).unwrap()),
            (Json::String(s), _) => Value::Text(s.clone()),
            (n, FieldType::Integer) => Value::Int(n.as_i64().unwrap()),
            (n, _) => Value::Float(n.as_f64().unwrap()),
        };
        ds.push_next(Some(Geometry::Point(Coord::new(x, y))), columns().into_iter().map(value).collect());
    }
    ds
}

/// The name and value a column and value of the layer have once read: what the format can't hold,
/// which the export or the guide says, and what the program reading it changes itself. `None` for a
/// column the format has no place for.
fn held(ext: &str, name: &str, value: &Json) -> Option<(String, Json)> {
    let text = || match value {
        Json::Null | Json::String(_) => value.clone(),
        Json::Bool(b) => json!(if *b { "True" } else { "False" }),
        other => json!(other.to_string()),
    };
    Some(match ext {
        // Every value is text, and an empty one is nothing.
        "csv" => (name.into(), if value.is_null() { json!("") } else { text() }),
        // dBase: names of 10 bytes, whole numbers of 15 digits, and text without spaces at its end
        // (GDAL also leaves out those at its start, which the file holds).
        "shp" | "zip" => {
            let short = match name {
                "description" => "descriptio",
                "dotted.name" => "dotted.nam",
                "Shape.STArea()" => "Shape.STAr",
                "long_name_first" => "long_name_",
                "long_name_second" => "long_nam_1",
                same => same,
            };
            let value = match value.as_str().map(str::trim) {
                _ if name == "big" => Json::Null,
                Some("") => Json::Null,
                Some(s) => json!(s),
                None => value.clone(),
            };
            (short.into(), value)
        }
        // Every value is text. GDAL calls a placemark's name `Name`, and writes `_` for each byte of a
        // name that isn't an ASCII letter or digit.
        "kml" | "kmz" if name == "name" => ("Name".into(), text()),
        "kml" | "kmz" => (name.bytes().map(|b| if b.is_ascii_alphanumeric() { b as char } else { '_' }).collect(), text()),
        "gpx" if name != "name" => return None,
        // It has no type for a day, only for a moment.
        "fgb" if name == "day" => (name.into(), json!(format!("{}T00:00:00", value.as_str().unwrap()))),
        _ => (name.into(), value.clone()),
    })
}

/// The columns and rows (values by column, and the point's place) `program` reads from `path`.
fn read(program: Program, path: &Path) -> (Vec<String>, Vec<(Json, Option<[f64; 2]>)>) {
    let run = |command: &mut Command| -> Json {
        let out = command.output().unwrap();
        assert!(out.status.success(), "{}: {}", path.display(), String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let names = |of: &Json| of.as_object().unwrap().keys().cloned().collect();
    let point = |at: &Json| Some([at.get(0)?.as_f64()?, at.get(1)?.as_f64()?]);
    match program {
        Gdal => {
            let zip = path.extension().is_some_and(|e| e == "zip");
            let path = if zip { format!("/vsizip/{}", path.display()) } else { path.display().to_string() };
            let read = run(Command::new(crate::source::gdal::program("ogrinfo").unwrap()).args(["-json", "-features", "-ro", &path]));
            // A GPX has a layer for each of its kinds, points first.
            let layer = &read["layers"][0];
            let columns = layer["fields"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect();
            let rows = layer["features"].as_array().unwrap();
            (columns, rows.iter().map(|f| (f["properties"].clone(), point(&f["geometry"]["coordinates"]))).collect())
        }
        DuckDb => {
            let file = path.display().to_string().replace('\'', "''");
            let sql = format!("SELECT * FROM read_parquet('{file}')");
            let read = run(Command::new(crate::source::duckdb::program().unwrap()).args(["-json", "-c", &sql]));
            let rows = read.as_array().unwrap();
            let place = |row: &Json| point(&json!([row["bbox"]["xmin"], row["bbox"]["ymin"]]));
            (names(&rows[0]), rows.iter().map(|row| (row.clone(), place(row))).collect())
        }
    }
}

/// Exports the layer in each format `program` reads, whole and in chunks, and gives what it finds
/// missing or changed besides what [`held`] allows.
fn differences(program: Program) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let ds = layer();
    let mut wrong = Vec::new();
    for &(ext, _) in READ_BY.iter().filter(|(_, by)| *by == program) {
        let whole = dir.path().join(format!("whole.{ext}"));
        crate::io::write_path_in(&ds, &whole, Crs::LonLat).unwrap();
        let mut files = vec![whole];
        if streams(ext) {
            let chunks = dir.path().join(format!("chunks.{ext}"));
            write_chunks_in(&DatasetChunkSource::new(&ds), &ds, &chunks, Crs::LonLat, 1).unwrap();
            files.push(chunks);
        }
        for file in files {
            let said = file.file_name().unwrap().to_string_lossy().into_owned();
            let (found, rows) = read(program, &file);
            let (key, _) = held(ext, "name", &json!("")).unwrap();
            for (at, [x, y]) in PLACES.into_iter().enumerate() {
                let row = json!(format!("N{}", at + 1));
                let Some((values, place)) = rows.iter().find(|(values, _)| values[&key] == row) else {
                    wrong.push(format!("{said}: no row {row}"));
                    continue;
                };
                // A CSV's place is in two columns.
                if ext != "csv" && *place != Some([x, y]) {
                    wrong.push(format!("{said}: {row} is at {place:?}"));
                }
                for (name, ty, layer) in columns() {
                    let Some((name, expected)) = held(ext, name, &layer[at]) else { continue };
                    if !found.contains(&name) {
                        wrong.push(format!("{said}: no column '{name}'"));
                        continue;
                    }
                    // Each program writes dates its own way: compare their digits.
                    let same = |v: &Json| match (ty, v) {
                        (FieldType::Date | FieldType::DateTime, Json::String(s)) => {
                            json!(s.chars().filter(char::is_ascii_digit).take(14).collect::<String>())
                        }
                        _ => v.clone(),
                    };
                    let got = same(&values[&name]);
                    if got != same(&expected) {
                        wrong.push(format!("{said}: '{name}' of {row} is {got}, not {expected}"));
                    }
                }
            }
        }
    }
    wrong
}

#[test]
fn every_format_written_is_read_by_another_program() {
    let written = crate::formats::FORMATS.iter().filter(|f| f.write.is_some()).flat_map(|f| f.extensions);
    let unread: Vec<_> = written.filter(|ext| !READ_BY.iter().any(|(e, _)| e == *ext)).collect();
    assert!(unread.is_empty(), "add {unread:?} to READ_BY, with what the format can't hold in `held`");
}

#[test]
fn gdal_reads_every_column_and_value_of_our_exports() {
    if !crate::source::gdal::test_runs().unwrap() {
        return;
    }
    let wrong = differences(Gdal);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn duckdb_reads_every_column_and_value_of_our_exports() {
    if !crate::source::duckdb::test_runs().unwrap() {
        return;
    }
    let wrong = differences(DuckDb);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
