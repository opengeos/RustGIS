//! A service's answer that holds only part of the features says so, with its loss code, on every
//! path that adds it.

use super::ogc_server::{Route, Server};
use crate::{Project, Session};
use rustgis_data::loss::LossCode;
use serde_json::{Value, json};

const QUERY: &str = "SERVICE=WFS&VERSION=2.0.0&REQUEST=GetFeature&TYPENAMES=x:p";

fn gml(attributes: &str) -> String {
    format!(
        r#"<wfs:FeatureCollection xmlns:wfs="http://www.opengis.net/wfs/2.0" xmlns:gml="http://www.opengis.net/gml/3.2" xmlns:x="http://example.org/x" {attributes}><wfs:member><x:p gml:id="p.1"><x:geom><gml:Point srsName="urn:ogc:def:crs:OGC:1.3:CRS84"><gml:pos>1 1</gml:pos></gml:Point></x:geom></x:p></wfs:member></wfs:FeatureCollection>"#
    )
}

fn geojson() -> String {
    r#"{"type":"FeatureCollection","numberMatched":25,"numberReturned":1,"features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,1]}}]}"#.to_string()
}

/// The cut notices of adding `body` from a WFS address, by `command` with `params` added.
fn cuts(command: &str, path: &str, body: &str, params: Value) -> Vec<(String, Option<LossCode>)> {
    let route = format!("/{path}?{QUERY}");
    let server = Server::new(vec![Route::new(&route, body)]);
    let url = format!("{}{route}", server.base);
    let mut s = Session::new(Project::default());
    let mut p = json!({"url": url, "name": "t"});
    for (k, v) in params.as_object().into_iter().flatten() {
        p[k] = v.clone();
    }
    if command == "layer.addDownload" {
        let id = s.download_started();
        assert!(s.download_landed(id, body.as_bytes().to_vec()));
        p["id"] = json!(id);
    }
    let mark = s.notice_mark();
    let r = s.run(command, &p).unwrap();
    assert_eq!(r["features"], 1, "{r}");
    s.notices_since(mark).iter().filter(|n| n.text.contains("aren't read")).map(|n| (n.text.clone(), n.loss())).collect()
}

#[test]
fn a_cut_wfs_answer_says_so_with_its_code_on_every_path() {
    let paths = [
        ("layer.addUrl", json!({})),
        ("layer.addUrl", json!({"allPages": true})),
        ("layer.addDownload", json!({})),
        ("layer.addDownload", json!({"service": true})),
    ];
    let cut = gml(r#"numberMatched="25" numberReturned="1""#);
    let whole = gml(r#"numberMatched="1" numberReturned="1""#);
    for (command, params) in paths {
        let mut answers = vec![("a.gml", cut.clone())];
        // The paged GeoJSON reader asks on past this answer; the app's download lands as it is.
        if command == "layer.addDownload" || params.get("allPages").is_none() {
            answers.push(("a.geojson", geojson()));
        }
        for (path, body) in answers {
            let said = cuts(command, path, &body, params.clone());
            assert_eq!(said.len(), 1, "{command} {params} {path}: {said:?}");
            assert!(said[0].0.starts_with("t: the server sent 1 of its 25 features"), "{said:?}");
            assert_eq!(said[0].1, Some(LossCode::DroppedOverLimit), "{command} {params} {path}");
        }
        assert_eq!(cuts(command, "a.gml", &whole, params.clone()), [], "{command} {params}");
    }
}
