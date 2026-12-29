use rustgis_data::{Geometry, Zm, crs_block::CrsBlock, gml, kml};

#[test]
fn xml_vertices_keep_their_ordinates() {
    let xml = br#"<kml xmlns="http://www.opengis.net/kml/2.2"><Placemark><LineString>
        <altitudeMode>absolute</altitudeMode><coordinates>1,2,0 1,2,-5 3,4</coordinates>
        </LineString></Placemark></kml>"#;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("survey.kml");
    std::fs::write(&file, xml).unwrap();
    let whole = kml::read("survey.kml", xml).unwrap();
    let stream = kml::read_layers(&file).unwrap();
    for layers in [whole, stream] {
        let ds = &layers[0].dataset;
        let zm = ds.features.zm(0).unwrap();
        assert_eq!(&zm.z().unwrap()[..2], &[0.0, -5.0]);
        assert!(zm.z().unwrap()[2].is_nan());
        assert_eq!(ds.crs_block, CrsBlock::of_epsg(5773));
        assert!(!ds.zm_dropped);
    }

    let xml = br#"<wfs:FeatureCollection xmlns:wfs="http://www.opengis.net/wfs/2.0"
        xmlns:gml="http://www.opengis.net/gml/3.2" xmlns:app="http://example.com/app">
        <wfs:member><app:roads><app:geom>
        <gml:LineString srsName="urn:ogc:def:crs,crs:EPSG::4326,crs:EPSG::5773">
        <gml:posList srsDimension="4">48 10 -4 8 48 10 0 7 49 11 NaN 6</gml:posList>
        </gml:LineString></app:geom></app:roads></wfs:member></wfs:FeatureCollection>"#;
    let layers = gml::read("survey.gml", xml).unwrap();
    let ds = &layers[0].0;
    let g = ds.features.geometry(0).unwrap();
    assert!(matches!(g.as_ref(), Geometry::Line(parts) if parts[0][0].x == 10.0 && parts[0][0].y == 48.0));
    let zm = ds.features.zm(0).unwrap();
    assert_eq!(&zm.z().unwrap()[..2], &[-4.0, 0.0]);
    assert!(zm.z().unwrap()[2].is_nan());
    assert_eq!(Zm::m(&zm), Some([8.0, 7.0, 6.0].as_slice()));
    assert_eq!(ds.crs_block, CrsBlock::of_epsg(5773));
    assert!(!ds.zm_dropped);
}
