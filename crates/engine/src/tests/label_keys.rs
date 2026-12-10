//! A rendered frame says which layer's feature each placed label is of (#4178).

use super::*;

#[test]
fn a_rendered_frame_names_the_feature_of_each_placed_label() {
    let mut s = world();
    let view = rustgis_render::View { width: 1000.0, height: 700.0, pixels_per_point: 1.0, camera: s.map().camera, sky: false };
    let frame = rustgis_render::render_offscreen(s.map_mut(), &view).expect("a frame");
    let keyed: Vec<_> = frame.keyed_labels().collect();
    assert!(!keyed.is_empty(), "the sample's cities and countries are labelled");
    for (key, label) in &keyed {
        let layer = s.map().layers.iter().find(|l| l.id == key.0).unwrap_or_else(|| panic!("{}: its layer exists", label.text));
        assert!(layer.dataset.features.rows().any(|f| f.id() == key.1), "{}: its feature is one of the layer's", label.text);
    }
    s.map_mut().label_display.paused = true;
    let frame = rustgis_render::render_offscreen(s.map_mut(), &view).expect("a frame");
    assert_eq!(frame.keyed_labels().count(), 0, "paused labels: none");
}
