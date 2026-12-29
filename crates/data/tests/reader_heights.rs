use rustgis_data::{Dataset, Zm, citygml, cityjson, dxf, landxml};

fn heights(ds: &Dataset) -> Option<Vec<f64>> {
    ds.features.zm(0).as_deref().and_then(Zm::z).map(<[f64]>::to_vec)
}

#[test]
fn drawing_and_city_line_heights_follow_the_vertices() {
    let city = br#"{
        "type": "CityJSON", "version": "2.0",
        "transform": {"scale": [1,1,1], "translate": [0,0,0]},
        "vertices": [[1,2,0], [1,2,-7], [3,4,5]],
        "CityObjects": {"road": {"type": "Road", "geometry": [
            {"type": "MultiLineString", "lod": "0", "boundaries": [[0,1,2], [2,1]]}
        ]}}
    }"#;
    let gml = br#"<core:CityModel xmlns:core="http://www.opengis.net/citygml/2.0"
        xmlns:bldg="http://www.opengis.net/citygml/building/2.0" xmlns:gml="http://www.opengis.net/gml">
        <core:cityObjectMember><bldg:Building gml:id="line">
        <bldg:lod1MultiCurve><gml:MultiCurve srsName="EPSG:4326"><gml:curveMember><gml:LineString>
        <gml:posList srsDimension="3">1 2 0 1 2 -7 3 4 5</gml:posList></gml:LineString>
        </gml:curveMember></gml:MultiCurve></bldg:lod1MultiCurve>
        </bldg:Building></core:cityObjectMember></core:CityModel>"#;
    let drawing = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n1\n20\n2\n30\n0\n11\n3\n21\n4\n31\n-7\n0\nENDSEC\n0\nEOF\n";
    let land = br#"<LandXML><Alignments><Alignment name="bank"><CoordGeom><IrregularLine>
        <PntList3D>2 1 0 2 1 -7 4 3 5</PntList3D>
        </IrregularLine></CoordGeom></Alignment></Alignments></LandXML>"#;
    let json = cityjson::read("a.city.json", city, None).unwrap();
    let gml = citygml::read("a.gml", gml, None).unwrap();
    let dxf = dxf::read("a.dxf", drawing, &dxf::Options::default()).unwrap();
    let land = landxml::read("a.xml", land, None).unwrap();
    assert_eq!(
        [heights(&json[0].0), heights(&gml[0].0), heights(&dxf[0].0), heights(&land[0].0)],
        [Some(vec![0.0, -7.0, 5.0, 5.0, -7.0]), Some(vec![0.0, -7.0, 5.0]), Some(vec![0.0, -7.0]), Some(vec![0.0, -7.0, 5.0])],
    );
    assert!([json, gml, dxf, land].iter().all(|layers| layers.iter().all(|(ds, _)| !ds.zm_dropped)));
}
