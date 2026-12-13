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
fn output_names_go_to_the_nodes_a_run_gives_them_to() {
    // The tools run top to bottom, their outputs bottom to top, and an intermediate shares the
    // tool's default name with an output.
    let graph = json!({"nodes": [
        {"id": "i1", "kind": "input", "layer": "Cities"},
        {"id": "t1", "kind": "tool", "tool": "buffer", "params": {"distance": 10}, "x": 200, "y": 0},
        {"id": "t2", "kind": "tool", "tool": "buffer", "params": {"distance": 20}, "x": 200, "y": 100},
        {"id": "t3", "kind": "tool", "tool": "dissolve", "x": 300, "y": 100},
        {"id": "o1", "kind": "output", "name": "Buffer", "x": 500, "y": 100},
        {"id": "o2", "kind": "output", "name": "Buffer", "x": 500, "y": 0}],
        "edges": [
            {"from": "i1", "fromPort": "out", "to": "t1", "toPort": "input"},
            {"from": "i1", "fromPort": "out", "to": "t2", "toPort": "input"},
            {"from": "t2", "fromPort": "out", "to": "t3", "toPort": "input"},
            {"from": "t1", "fromPort": "out", "to": "o1", "toPort": "in"},
            {"from": "t3", "fromPort": "out", "to": "o2", "toPort": "in"}]});
    let mut run = world();
    run.run("model.run", &json!({"graph": graph})).unwrap();
    let mut scripted = world();
    let v = scripted.run("model.script", &json!({"graph": graph})).unwrap();
    let text = v["text"].as_str().unwrap();
    scripted.run("script.run", &json!({"script": text})).unwrap();
    let remove = text.lines().find_map(|l| l.strip_prefix("# layer.remove ")).unwrap();
    scripted.run("layer.remove", &serde_json::from_str(remove).unwrap()).unwrap();
    let sorted = |s: &crate::Session| {
        let mut l = layers(s);
        l.sort();
        l
    };
    assert_eq!(sorted(&scripted), sorted(&run));
}

#[test]
fn a_result_that_may_be_named_otherwise_is_said() {
    let mut s = world();
    let said = |s: &crate::Session| s.notices.iter().any(|n| n.text.contains("named differently"));
    s.run("model.script", &json!({"graph": chain("Out")})).unwrap();
    assert!(!said(&s));
    let mut graph = chain("Out");
    graph["nodes"].as_array_mut().unwrap().pop();
    graph["edges"].as_array_mut().unwrap().pop();
    s.run("model.script", &json!({"graph": graph})).unwrap();
    assert!(said(&s));
}

#[test]
fn a_model_saved_as_steps_has_no_layers_to_remove() {
    let mut s = world();
    let steps = json!([{"tool": "buffer", "params": {"input": "Cities", "distance": 10}},
                       {"tool": "dissolve", "params": {"input": "%1"}}]);
    s.run("model.new", &json!({"name": "Steps", "steps": steps})).unwrap();
    let v = s.run("model.script", &json!({"name": "Steps"})).unwrap();
    let text = v["text"].as_str().unwrap();
    assert!(!text.contains("layer.remove"), "{text}");
    s.run("script.run", &json!({"script": text})).unwrap();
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
    refused(one("split", json!({})), "can't know what its result");
    refused(json!({"graph": {"nodes": []}}), "Add a tool");
    s.run("model.new", &json!({"name": "From disk", "graph": chain("Out"), "imported": true})).unwrap();
    let e = s.run("model.script", &json!({"name": "From disk"})).unwrap_err().to_string();
    assert!(e.contains("came in a file"), "{e}");
}

/// The script of `graph` written and run on a copy of the sample, beside a run of it: their
/// layers, the script's intermediates removed.
fn both(graph: &Value, setup: impl Fn(&mut crate::Session)) -> (Vec<(String, usize)>, Vec<(String, usize)>, String) {
    let sorted = |s: &crate::Session| {
        let mut l = layers(s);
        l.sort();
        l
    };
    let mut run = world();
    setup(&mut run);
    run.run("model.run", &json!({"graph": graph})).unwrap();
    let mut scripted = world();
    setup(&mut scripted);
    let v = scripted.run("model.script", &json!({"graph": graph})).unwrap();
    let text = v["text"].as_str().unwrap().to_string();
    scripted.run("script.run", &json!({"script": text})).unwrap();
    for remove in text.lines().filter_map(|l| l.strip_prefix("# layer.remove ")) {
        scripted.run("layer.remove", &serde_json::from_str(remove).unwrap()).unwrap();
    }
    (sorted(&run), sorted(&scripted), text)
}

/// A graph of `tools` over Cities: `(id, tool, params, input's id)`, and `outputs` as `(name, of)`.
fn over_cities(tools: &[(&str, &str, Value, &str)], outputs: &[(&str, &str)]) -> Value {
    let mut nodes = vec![json!({"id": "i", "kind": "input", "layer": "Cities"})];
    let mut edges = Vec::new();
    for (k, (id, tool, params, from)) in tools.iter().enumerate() {
        nodes.push(json!({"id": id, "kind": "tool", "tool": tool, "params": params, "x": 200, "y": k * 100}));
        edges.push(json!({"from": from, "fromPort": "out", "to": id, "toPort": "input"}));
    }
    for (k, (name, of)) in outputs.iter().enumerate() {
        let id = format!("o{k}");
        nodes.push(json!({"id": id, "kind": "output", "name": name, "x": 500, "y": k * 100}));
        edges.push(json!({"from": of, "fromPort": "out", "to": id, "toPort": "in"}));
    }
    json!({"nodes": nodes, "edges": edges})
}

#[test]
fn a_tools_own_output_name_counts_until_an_output_renames_it() {
    let buffer = |output: &str, d: u32| json!({"distance": d, "output": output});
    let swapped = over_cities(&[("a", "buffer", buffer("B", 10), "i"), ("b", "buffer", buffer("C", 20), "i")], &[("B", "b"), ("A", "a")]);
    let (run, scripted, text) = both(&swapped, |_| {});
    assert_eq!(scripted, run, "{text}");
    let chained = over_cities(&[("a", "buffer", buffer("Final", 10), "i"), ("b", "dissolve", json!({}), "a")], &[("Final", "b")]);
    let (run, scripted, text) = both(&chained, |_| {});
    assert_eq!(scripted, run, "{text}");
}

#[test]
fn an_end_tool_takes_no_name_a_connection_reads() {
    // The end tool's default name is the name the other chain's output asks for.
    let graph = over_cities(
        &[("a", "buffer", json!({"distance": 10}), "i"), ("b", "buffer", json!({"distance": 20}), "i"), ("c", "dissolve", json!({}), "b")],
        &[("Cities_Buffer", "c")],
    );
    let (_, scripted, text) = both(&graph, |_| {});
    let dissolved = scripted.iter().find(|(n, _)| n == "Cities_Buffer").unwrap();
    assert_eq!(dissolved.1, 1, "{text}");
}

#[test]
fn a_tables_name_is_free_for_a_layer_as_in_a_run() {
    let mut s = world();
    s.run("gp.run", &json!({"tool": "summaryStatistics", "params": {"input": "Cities", "field": "pop_max"}})).unwrap();
    let table = s.project.tables[0].name.clone();
    let text = s.run("model.script", &json!({"graph": chain(&table)})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(text.contains(&format!(r#""output":"{table}""#)), "{table}: {text}");
}

#[test]
fn a_long_output_name_is_the_one_the_tool_makes() {
    let long = format!("{} b", "a".repeat(199));
    let (run, scripted, text) = both(&chain(&long), |_| {});
    assert_eq!(scripted, run, "{text}");
}

#[test]
fn a_port_of_many_layers_gets_their_names_as_a_list() {
    let graph = json!({"nodes": [
        {"id": "i1", "kind": "input", "layer": "Cities"},
        {"id": "i2", "kind": "input", "layer": "Cities"},
        {"id": "t", "kind": "tool", "tool": "merge"}],
        "edges": [
            {"from": "i1", "fromPort": "out", "to": "t", "toPort": "inputs"},
            {"from": "i2", "fromPort": "out", "to": "t", "toPort": "inputs"}]});
    let mut s = world();
    let text = s.run("model.script", &json!({"graph": graph})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(text.contains(r#""inputs":["Cities","Cities"]"#), "{text}");
}

#[test]
fn a_step_reference_a_script_cant_keep_is_refused() {
    let mut s = world();
    let steps = json!([{"tool": "buffer", "params": {"input": "Cities", "distance": 5, "output": "5"}},
                       {"tool": "buffer", "params": {"input": "%1", "distance": "%1"}}]);
    s.run("model.new", &json!({"name": "Ref", "steps": steps})).unwrap();
    let e = s.run("model.script", &json!({"name": "Ref"})).unwrap_err().to_string();
    assert!(e.contains("%n"), "{e}");
}

#[test]
fn a_graph_passed_under_a_files_models_name_is_refused() {
    let mut s = world();
    s.run("model.new", &json!({"name": "From disk", "graph": chain("Out"), "imported": true})).unwrap();
    let e = s.run("model.script", &json!({"name": "from disk", "graph": chain("Out")})).unwrap_err().to_string();
    assert!(e.contains("came in a file"), "{e}");
}

#[test]
fn an_output_name_cut_to_length_is_said() {
    let mut s = world();
    let said = |s: &crate::Session| s.notices.iter().any(|n| n.text.contains("cut to 200"));
    s.run("model.script", &json!({"graph": chain(&"a".repeat(200))})).unwrap();
    assert!(!said(&s));
    s.run("model.script", &json!({"graph": chain(&"a".repeat(201))})).unwrap();
    assert!(said(&s));
}

#[test]
fn a_step_reference_inside_a_list_is_refused() {
    let mut s = world();
    let steps = json!([{"tool": "buffer", "params": {"input": "Cities", "distance": 5, "output": "B"}},
                       {"tool": "merge", "params": {"inputs": ["%1", "%1"]}}]);
    s.run("model.new", &json!({"name": "List", "steps": steps})).unwrap();
    let e = s.run("model.script", &json!({"name": "List"})).unwrap_err().to_string();
    assert!(e.contains("%n"), "{e}");
}

#[test]
fn a_connected_table_is_refused() {
    let params = json!({"pivot": "name", "value": "pop_max", "output": "Safe"});
    let graph = over_cities(&[("t", "pivotTable", params, "i")], &[("Important", "t")]);
    let e = world().run("model.script", &json!({"graph": graph})).unwrap_err().to_string();
    assert!(e.contains("table"), "{e}");
}

#[test]
fn tools_keep_their_order_around_one_that_changes_the_selection() {
    // The selection comes first on the canvas, and the buffer reads it.
    let graph = over_cities(
        &[
            ("a", "selectByAttributes", json!({"where": "pop_max > 1"}), "i"),
            ("b", "buffer", json!({"distance": 10}), "i"),
            ("c", "dissolve", json!({}), "b"),
        ],
        &[],
    );
    let text = world().run("model.script", &json!({"graph": graph})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(text.find("selectByAttributes").unwrap() < text.find("buffer").unwrap(), "{text}");
}

#[test]
fn a_steps_models_script_keeps_the_order_of_its_steps() {
    let mut s = world();
    let steps = json!([{"tool": "buffer", "params": {"input": "Cities", "distance": 5}},
                       {"tool": "clip", "params": {"input": "%1", "clip": "Countries"}},
                       {"tool": "selectByAttributes", "params": {"input": "Countries", "where": "pop_est > 1"}}]);
    s.run("model.new", &json!({"name": "Order", "steps": steps})).unwrap();
    let text = s.run("model.script", &json!({"name": "Order"})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(text.find(r#""clip""#).unwrap() < text.find("selectByAttributes").unwrap(), "{text}");
}

#[test]
fn a_table_joined_in_place_is_refused() {
    let mut s = world();
    s.run("gp.run", &json!({"tool": "summaryStatistics", "params": {"input": "Cities", "field": "pop_max"}})).unwrap();
    let table = s.project.tables[0].name.clone();
    let params = json!({"joinTable": table, "targetField": "pop_max", "joinField": "pop_max"});
    let graph = json!({"nodes": [
        {"id": "i", "kind": "input", "layer": table},
        {"id": "t", "kind": "tool", "tool": "joinField", "params": params},
        {"id": "o", "kind": "output", "name": "Joined"}],
        "edges": [{"from": "i", "fromPort": "out", "to": "t", "toPort": "target"},
                  {"from": "t", "fromPort": "out", "to": "o", "toPort": "in"}]});
    let e = s.run("model.script", &json!({"graph": graph})).unwrap_err().to_string();
    assert!(e.contains("table"), "{e}");
}

#[test]
fn an_unnamed_end_tool_waits_even_after_a_selection_tool() {
    let graph = over_cities(
        &[
            ("s", "selectByAttributes", json!({"where": "pop_max > 1"}), "i"),
            ("a", "buffer", json!({"distance": 10}), "i"),
            ("b", "buffer", json!({"distance": 20}), "i"),
            ("c", "dissolve", json!({}), "b"),
        ],
        &[],
    );
    let text = world().run("model.script", &json!({"graph": graph})).unwrap()["text"].as_str().unwrap().to_string();
    let at = |what: &str| text.find(what).unwrap();
    assert!(at("selectByAttributes") < at(r#""distance":20"#) && at(r#""distance":20"#) < at(r#""distance":10"#), "{text}");
}

#[test]
fn a_long_name_on_an_output_nothing_renames_is_not_said() {
    let mut s = world();
    let mut graph = chain("Out");
    graph["nodes"].as_array_mut().unwrap().push(json!({"id": "o2", "kind": "output", "name": "a".repeat(201)}));
    graph["edges"].as_array_mut().unwrap().push(json!({"from": "i2", "fromPort": "out", "to": "o2", "toPort": "in"}));
    s.run("model.script", &json!({"graph": graph})).unwrap();
    assert!(!s.notices.iter().any(|n| n.text.contains("cut to 200")));
}

#[test]
fn a_nameless_graph_of_a_files_model_is_refused() {
    let mut s = world();
    let model: crate::project::Model = serde_json::from_value(json!({"name": "Theirs", "graph": chain("Out")})).unwrap();
    s.project.models.push(model);
    let e = s.run("model.script", &json!({"graph": chain("Out")})).unwrap_err().to_string();
    assert!(e.contains("came in a file"), "{e}");
}

#[test]
fn an_unnamed_end_tool_beside_a_named_result_is_said() {
    let graph =
        over_cities(&[("x", "buffer", json!({"distance": 10}), "i"), ("z", "buffer", json!({"distance": 20}), "i")], &[("Buffer", "z")]);
    let mut s = world();
    s.run("model.script", &json!({"graph": graph})).unwrap();
    assert!(s.notices.iter().any(|n| n.text.contains("named differently")));
}

#[test]
fn a_step_reference_inside_a_joined_list_is_refused() {
    let mut s = world();
    let steps = json!([{"tool": "buffer", "params": {"input": "Cities", "distance": 5}},
                       {"tool": "merge", "params": {"inputs": "%1;Cities"}}]);
    s.run("model.new", &json!({"name": "Joined", "steps": steps})).unwrap();
    let e = s.run("model.script", &json!({"name": "Joined"})).unwrap_err().to_string();
    assert!(e.contains("%n"), "{e}");
}

#[test]
fn a_tables_own_output_name_is_kept() {
    let mut s = world();
    s.run("gp.run", &json!({"tool": "buffer", "params": {"input": "Cities", "distance": 5, "output": "Safe"}})).unwrap();
    let graph = over_cities(&[("p", "pivotTable", json!({"pivot": "name", "value": "pop_max", "output": "Safe"}), "i")], &[]);
    let text = s.run("model.script", &json!({"graph": graph})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(text.contains(r#""output":"Safe""#), "{text}");
}

#[test]
fn a_layer_is_joined_though_a_table_shares_its_name() {
    let mut s = world();
    s.run("gp.run", &json!({"tool": "summaryStatistics", "params": {"input": "Cities", "field": "pop_max"}})).unwrap();
    s.project.tables[0].name = "Cities".into();
    let params = json!({"joinTable": "Countries", "targetField": "name", "joinField": "name"});
    let graph = json!({"nodes": [
        {"id": "i", "kind": "input", "layer": "Cities"},
        {"id": "t", "kind": "tool", "tool": "joinField", "params": params},
        {"id": "o", "kind": "output", "name": "Joined"}],
        "edges": [{"from": "i", "fromPort": "out", "to": "t", "toPort": "target"},
                  {"from": "t", "fromPort": "out", "to": "o", "toPort": "in"}]});
    s.run("model.script", &json!({"graph": graph})).unwrap();
}
