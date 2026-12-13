//! `model.script` (#4443): a model written as Script pane lines.

use serde_json::{Value, json};

use super::world;

fn chain(output: &str) -> Value {
    json!({"nodes": [
        {"id": "i1", "kind": "input", "layer": "Cities"},
        {"id": "i2", "kind": "input", "layer": "Countries"},
        {"id": "t1", "kind": "tool", "tool": "buffer", "params": {"distance": 20}},
        {"id": "t2", "kind": "tool", "tool": "clip"},
        {"id": "o1", "kind": "output", "name": output}],
        "edges": [
            {"from": "i1", "fromPort": "out", "to": "t1", "toPort": "input"},
            {"from": "t1", "fromPort": "out", "to": "t2", "toPort": "input"},
            {"from": "i2", "fromPort": "out", "to": "t2", "toPort": "clip"},
            {"from": "t2", "fromPort": "out", "to": "o1", "toPort": "in"}]})
}

fn layers(s: &crate::Session) -> Vec<(String, usize)> {
    s.map().layers.iter().map(|l| (l.name.clone(), l.dataset.features.len())).collect()
}

#[test]
fn a_models_script_gives_the_layers_its_run_gives() {
    let graph = chain("Near \"cities\"\n2");
    let mut run = world();
    run.run("model.run", &json!({"graph": graph})).unwrap();

    let mut scripted = world();
    let before = layers(&scripted);
    let v = scripted.run("model.script", &json!({"graph": graph})).unwrap();
    assert_eq!(layers(&scripted), before, "writing the script runs nothing");
    let text = v["text"].as_str().unwrap();
    scripted.run("script.run", &json!({"script": text})).unwrap();

    // The script keeps the intermediate layer, and says how to remove it.
    let remove = text.lines().find_map(|l| l.strip_prefix("# layer.remove ")).unwrap();
    scripted.run("layer.remove", &serde_json::from_str(remove).unwrap()).unwrap();
    assert_eq!(layers(&scripted), layers(&run));
}

#[test]
fn a_taken_output_name_is_numbered_as_a_run_numbers_it() {
    let mut s = world();
    let v = s.run("model.script", &json!({"graph": chain("cities")})).unwrap();
    let text = v["text"].as_str().unwrap();
    assert!(text.contains(r#""output":"cities 2""#), "{text}");
}

#[test]
fn a_model_that_cant_be_written_as_a_script_says_why() {
    let mut s = world();
    let mut refused = |params: Value, why: &str| {
        let e = s.run("model.script", &params).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    };
    let one = |tool: &str, params: Value| {
        json!({"graph": {"nodes": [
            {"id": "i1", "kind": "input", "layer": "Countries"},
            {"id": "t1", "kind": "tool", "tool": tool, "params": params},
            {"id": "o1", "kind": "output", "name": "Out"}],
            "edges": [
                {"from": "i1", "fromPort": "out", "to": "t1", "toPort": "input"},
                {"from": "i1", "fromPort": "out", "to": "t1", "toPort": "split"},
                {"from": "t1", "fromPort": "out", "to": "o1", "toPort": "in"}]}})
    };
    let mut select = one("selectByAttributes", json!({"where": "1 = 1"}));
    select["graph"]["edges"].as_array_mut().unwrap().remove(1);
    refused(select, "takes no output name");
    refused(one("split", json!({})), "several layers");
    refused(json!({"graph": {"nodes": []}}), "Add a tool");
    s.run("model.new", &json!({"name": "From disk", "graph": chain("Out"), "imported": true})).unwrap();
    let e = s.run("model.script", &json!({"name": "From disk"})).unwrap_err().to_string();
    assert!(e.contains("came in a file"), "{e}");
}
