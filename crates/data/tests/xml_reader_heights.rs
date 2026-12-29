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

#[test]
fn gml_records_the_system_of_retained_heights_and_counts_losses() {
    let read = |shapes: &[&str]| {
        let members = shapes
            .iter()
            .map(|geometry| format!("<wfs:member><app:survey><app:geometry>{geometry}</app:geometry></app:survey></wfs:member>"))
            .collect::<String>();
        let xml = format!(
            r#"<wfs:FeatureCollection xmlns:wfs="http://www.opengis.net/wfs/2.0"
            xmlns:gml="http://www.opengis.net/gml/3.2" xmlns:app="http://example.com/app">
            {members}</wfs:FeatureCollection>"#
        );
        gml::read("review.gml", xml.as_bytes()).unwrap().remove(0)
    };
    let missing = "<gml:Point><gml:pos>10 48 NaN</gml:pos></gml:Point>";
    let ellipsoid = r#"<gml:Point srsName="EPSG:4979"><gml:pos>10 48 -5</gml:pos></gml:Point>"#;
    let (layer, _) = read(&[missing, ellipsoid]);
    assert_eq!(layer.crs_block, Some(CrsBlock::ellipsoidal()));
    let (layer, _) = read(&[r#"<gml:Point srsName="EPSG:4480"><gml:pos>10 48 5</gml:pos></gml:Point>"#]);
    assert_eq!(layer.crs_block, None);

    let first = r#"<gml:curveMember><gml:LineString srsName="urn:ogc:def:crs,crs:EPSG::4326,crs:EPSG::5773">
        <gml:pos>48 10 inf</gml:pos><gml:pos>49 10 0</gml:pos></gml:LineString></gml:curveMember>"#;
    let second = r#"<gml:curveMember><gml:LineString srsName="urn:ogc:def:crs,crs:EPSG::4326,crs:EPSG::3855">
        <gml:pos>48 10 5</gml:pos><gml:pos>49 10 6</gml:pos></gml:LineString></gml:curveMember>"#;
    let bad_z = r#"<gml:Point><gml:coord><gml:X>10</gml:X><gml:Y>49</gml:Y><gml:Z>bad</gml:Z></gml:coord></gml:Point>"#;
    let mixed = format!("<gml:MultiCurve>{first}{second}</gml:MultiCurve>");
    let (layer, report) = read(&[&mixed, bad_z]);
    assert_eq!(layer.crs_block, Some(CrsBlock::unknown()));
    let ordinates = layer.features.zm(0).unwrap();
    let z = ordinates.z().unwrap();
    assert!(z[0].is_nan());
    assert_eq!(&z[1..], &[0.0, 5.0, 6.0]);
    assert_eq!(
        report
            .messages
            .iter()
            .filter(|note| note.loss == Some(rustgis_data::loss::LossCode::DroppedZm))
            .map(|note| note.as_str())
            .collect::<Vec<_>>(),
        ["review: 2 Z or M values were left out"]
    );
    assert_eq!(
        report
            .messages
            .iter()
            .filter(|note| note.loss == Some(rustgis_data::loss::LossCode::DroppedVerticalCrs))
            .map(|note| note.as_str())
            .collect::<Vec<_>>(),
        ["review: heights of 1 feature use different or mixed vertical systems; heights are read as they are"]
    );

    let bad_pos = r#"<gml:Point srsName="EPSG:4979"><gml:pos>10 20 abc</gml:pos></gml:Point>"#;
    let bad_coords = "<gml:LineString><gml:coordinates>10,20,abc 11,21,5</gml:coordinates></gml:LineString>";
    let (layer, report) = read(&[bad_pos, bad_coords]);
    assert_eq!(layer.features.len(), 2);
    assert_eq!(report.skipped, 0);
    assert!(layer.features.geometry(0).is_some());
    let line_zm = layer.features.zm(1).unwrap();
    let line_z = line_zm.z().unwrap();
    assert!(line_z[0].is_nan());
    assert_eq!(line_z[1], 5.0);
    assert_eq!(
        report
            .messages
            .iter()
            .filter(|note| note.loss == Some(rustgis_data::loss::LossCode::DroppedZm))
            .map(|note| note.as_str())
            .collect::<Vec<_>>(),
        ["review: 2 Z or M values were left out"]
    );

    let bad_vertical = r#"<gml:Point srsName="urn:ogc:def:crs,crs:EPSG::4326,crs:EPSG::999999"><gml:pos>48 10 5</gml:pos></gml:Point>"#;
    let (layer, report) = read(&[bad_vertical]);
    assert_eq!(layer.crs_block, Some(CrsBlock::unknown()));
    assert!(!layer.zm_dropped);
    let dropped_vertical: Vec<_> = report
        .messages
        .iter()
        .filter(|note| note.loss == Some(rustgis_data::loss::LossCode::DroppedVerticalCrs))
        .map(|note| note.as_str())
        .collect();
    assert_eq!(
        dropped_vertical,
        ["review: 1 feature named a vertical system for heights ('crs:EPSG::999999') that can't be read; heights are read as they are"]
    );
    let valid_vertical = r#"<gml:Point srsName="urn:ogc:def:crs,crs:EPSG::4326,crs:EPSG::5773"><gml:pos>48 10 5</gml:pos></gml:Point>"#;
    let (clean_layer, clean_report) = read(&[valid_vertical]);
    assert_eq!(clean_layer.crs_block, CrsBlock::of_epsg(5773));
    assert!(clean_report.messages.iter().all(|note| note.loss != Some(rustgis_data::loss::LossCode::DroppedVerticalCrs)));
}

#[test]
fn kml_multitrack_inherits_altitude_mode_whole_and_streamed() {
    let dir = tempfile::tempdir().unwrap();
    for (name, xml, expected_z, expected_crs) in [
        (
            "zero.kml",
            br#"<kml xmlns="http://www.opengis.net/kml/2.2" xmlns:gx="http://www.google.com/kml/ext/2.2">
                <Placemark><gx:MultiTrack>
                    <altitudeMode>absolute</altitudeMode>
                    <gx:Track><gx:coord>1 2 0</gx:coord><gx:coord>2 3 0</gx:coord></gx:Track>
                </gx:MultiTrack></Placemark></kml>"#
                .as_slice(),
            &[0.0, 0.0][..],
            CrsBlock::of_epsg(5773),
        ),
        (
            "nonzero.kml",
            br#"<kml xmlns="http://www.opengis.net/kml/2.2" xmlns:gx="http://www.google.com/kml/ext/2.2">
                <Placemark><gx:MultiTrack>
                    <altitudeMode>absolute</altitudeMode>
                    <gx:Track><gx:coord>1 2 10</gx:coord><gx:coord>2 3 25</gx:coord></gx:Track>
                </gx:MultiTrack></Placemark></kml>"#
                .as_slice(),
            &[10.0, 25.0][..],
            CrsBlock::of_epsg(5773),
        ),
        (
            "override.kml",
            br#"<kml xmlns="http://www.opengis.net/kml/2.2" xmlns:gx="http://www.google.com/kml/ext/2.2">
                <Placemark><gx:MultiTrack>
                    <altitudeMode>absolute</altitudeMode>
                    <gx:Track><altitudeMode>relativeToGround</altitudeMode><gx:coord>1 2 10</gx:coord><gx:coord>2 3 25</gx:coord></gx:Track>
                </gx:MultiTrack></Placemark></kml>"#
                .as_slice(),
            &[10.0, 25.0][..],
            Some(CrsBlock::unknown()),
        ),
    ] {
        let file = dir.path().join(name);
        std::fs::write(&file, xml).unwrap();
        for layers in [kml::read(name, xml).unwrap(), kml::read_layers(&file).unwrap()] {
            let ds = &layers[0].dataset;
            let zm = ds.features.zm(0).expect(name);
            assert_eq!(zm.z(), Some(expected_z), "{name}");
            assert_eq!(ds.crs_block, expected_crs, "{name}");
            assert!(!ds.zm_dropped, "{name}");
            if name == "override.kml" {
                assert!(layers[0].report.messages.iter().any(|m| m.as_str().contains("relative to the ground")));
            }
        }
    }
}
