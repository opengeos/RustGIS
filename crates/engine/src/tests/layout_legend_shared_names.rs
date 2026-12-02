//! A legend's lists name layers, and reach every layer of the name (#3288).

use super::*;

/// A world layout and its legend; `shared` renames Cities to Rivers, so two layers hold that name.
fn laid_out(shared: bool) -> (Session, u64) {
    let mut s = world();
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    let legend = s.project.layouts[0].elements.iter().find(|e| e.kind.code() == "legend").unwrap().id.into();
    if shared {
        s.run("layer.rename", &json!({"layer": "Cities", "name": "Rivers"})).unwrap();
    }
    (s, legend)
}

/// The layers of the active map named `name`, as inputs bind them, in order.
fn named(s: &Session, name: &str) -> Vec<(u64, u32)> {
    let map = s.map();
    let mut found: Vec<_> = map.layers.iter().filter(|l| l.name.eq_ignore_ascii_case(name)).map(|l| (map.instance_id(), l.id)).collect();
    found.sort_unstable();
    found
}

/// The layers `id` binds for `p`, in order.
fn bound(s: &Session, id: &str, p: &Value) -> Vec<(u64, u32)> {
    let spec = crate::cmd::all().into_iter().find(|c| c.id == id).unwrap();
    let mut layers = spec.inputs.unwrap()(&crate::cmd::InputSource::input_context(s), p).unwrap().layers;
    layers.sort_unstable();
    layers
}

/// Both commands that give a legend its lists, each with `given` among its parameters.
fn calls(legend: u64, given: &Value) -> [(&'static str, Value); 2] {
    let mut add = given.clone();
    add["kind"] = json!("legend");
    let mut update = given.clone();
    update["element"] = json!(legend);
    [("layout.addElement", add), ("layout.update", update)]
}

#[test]
fn every_legend_list_binds_all_the_layers_of_a_name() {
    let (s, legend) = laid_out(true);
    let both = named(&s, "Rivers");
    assert_eq!(both.len(), 2);
    for given in [
        json!({"exclude": ["Rivers"]}),
        json!({"layerOrder": ["Rivers"]}),
        json!({"columnBreaks": ["Rivers"]}),
        json!({"labels": {"Rivers": "Water"}}),
        json!({"classLabels": {"Rivers": null}}),
        json!({"exclude": ["RIVERS"]}),
    ] {
        for (id, p) in calls(legend, &given) {
            assert_eq!(bound(&s, id, &p), both, "{id} {p}");
        }
    }
}

#[test]
fn a_legend_list_binds_only_the_layers_of_the_names_it_gives() {
    let (mut s, legend) = laid_out(false);
    // A layer of the same name in another map isn't the frame's.
    let mut second = s.map().clone();
    second.name = "Second".into();
    second.renew_instance_id();
    for l in &mut second.layers {
        l.renew_instance_id();
    }
    s.project.maps.push(second);
    let one = named(&s, "Rivers");
    assert_eq!(one.len(), 1);
    for (id, p) in calls(legend, &json!({"exclude": ["Rivers"]})) {
        assert_eq!(bound(&s, id, &p), one, "{id} {p}");
    }
    for (id, p) in calls(legend, &json!({})) {
        assert_eq!(bound(&s, id, &p), Vec::new(), "{id} {p}");
    }
}
