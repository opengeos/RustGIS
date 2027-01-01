//! A legend's `classDetails` read from the fields of a layer (#5196): the values of the first feature
//! of each class, put in the command as the details given class by class are, before those are read.

use super::*;
use rustgis_data::loss::LossCode;
use rustgis_data::query::Env;

/// What a read of class details from fields says, with the code of what it loses.
pub(in crate::cmd::layout) type DetailsSaid = Vec<(Option<LossCode>, String)>;

/// A part of a class's details read from a field: its key, the most characters it holds and the
/// field's name.
type PartField<'a> = (&'static str, usize, &'a str);

/// The fields a layer's value in `classDetails` names: `None` for the form that names classes. A
/// class may itself be called `code`, `title` or `text`, but it is given an object or `null`, never a
/// text, so a text tells a field's name. A value with both is refused, as half of it would be lost.
fn part_fields(classes: &Value) -> Result<Option<Vec<PartField<'_>>>, String> {
    let Some(given) = classes.as_object().filter(|_| names_field(classes)) else { return Ok(None) };
    let mut fields = Vec::new();
    for (key, field) in given {
        let part = ClassDetail::KEYS.into_iter().find(|(part, _)| part == key);
        let ((part, most), field) = part.zip(field.as_str()).ok_or(CLASS_DETAILS.shape)?;
        fields.push((part, most, field));
    }
    Ok(Some(fields))
}

/// What `classDetails` in `p` names, for what the command reads ([`legend_class_details`]): a layer
/// whose details come from fields is named with no class, as its features aren't read for that.
pub(in crate::cmd::layout) fn named_class_details(
    input: &impl crate::cmd::InputSource,
    at: (&Layout, u32),
    p: &Value,
) -> Result<Option<GivenClassDetails>, String> {
    let given = given_details(p);
    if !given.clone().any(|(_, classes)| names_field(classes)) {
        return legend_class_details(input, at, p);
    }
    let mut named = serde_json::Map::new();
    for (layer, classes) in given {
        named.insert(layer.clone(), if part_fields(classes)?.is_some() { Value::Null } else { classes.clone() });
    }
    legend_class_details(input, at, &json!({"classDetails": named}))
}

/// The layers `p` gives class details, each with what it gives.
fn given_details(p: &Value) -> impl Iterator<Item = (&String, &Value)> + Clone {
    p.get("classDetails").and_then(Value::as_object).into_iter().flatten()
}

/// Whether what a layer is given holds a text, as only a field's name is one.
fn names_field(classes: &Value) -> bool {
    classes.as_object().is_some_and(|c| c.values().any(Value::is_string))
}

/// `p` with the class details it reads from fields in place of the fields, class by class, and what
/// is to be said of them once the command succeeds.
///
/// They are read here, once, rather than at each drawing: the legend then holds what one given class
/// by class does, in the same saved form, and drawing it costs no read. The command is what is asked
/// again after the data changes.
///
/// It runs on the calling thread, the app's for a click, as the command changes the legend by what it
/// reads and a layout command has no background path: one whole walk over the rows, in memory, for
/// the field the classes are of (half a second for five million features in a dev build). A layer read
/// from its file a part at a time, whose walk would read it whole, is refused
/// ([`rustgis_map::Layer::class_firsts`]).
pub(in crate::cmd::layout) fn read_class_details<'p>(
    s: &Session,
    (l, frame): (&Layout, u32),
    p: &'p Value,
) -> Result<(Cow<'p, Value>, DetailsSaid), String> {
    let mut said = DetailsSaid::new();
    if !given_details(p).any(|(_, classes)| names_field(classes)) {
        return Ok((Cow::Borrowed(p), said));
    }
    // A layer named twice or too many of them are refused before any row is read.
    named_class_details(s, (l, frame), p)?;
    let map = legend_map(s, l, frame)?;
    // At the frame's scale, which an expression that gives the classes may read.
    let scale = match l.element(frame).map(|e| &e.kind) {
        Some(ElementKind::MapFrame { center, scale, .. }) => Some(crate::render::layout::frame_render_scale(map, *center, *scale)),
        _ => None,
    };
    let env = Env::default().at_scale(scale);
    let mut read = serde_json::Map::new();
    for (layer, classes) in given_details(p) {
        let classes = match part_fields(classes)? {
            Some(fields) => read_layer(map, legend_layer(map, layer)?, &fields, &env, &mut said)?,
            None => classes.clone(),
        };
        read.insert(layer.clone(), classes);
    }
    let mut p = p.clone();
    if let Some(details) = p.get_mut("classDetails") {
        *details = Value::Object(read);
    }
    Ok((Cow::Owned(p), said))
}

/// The details of each class of the layers named `name` (any case) that has a feature: its first
/// one's values of `fields`, a missing or blank one empty, which takes that part off. What is cut,
/// empty or not read is added to `said`.
fn read_layer(map: &Map, name: &str, fields: &[PartField], env: &Env, said: &mut DetailsSaid) -> Result<Value, String> {
    let listed: std::collections::HashSet<String> = class_rows(map, name).into_iter().collect();
    let mut read = serde_json::Map::new();
    // Every class met, in the legend's order.
    let (mut classes, mut met) = (Vec::new(), std::collections::HashSet::new());
    let (mut cut, mut empty) = (vec![Vec::new(); fields.len()], vec![Vec::new(); fields.len()]);
    let mut rest = Vec::new();
    // Not a layer the legend lists without classes, a heat map say, though its renderer has some.
    let lists = |l: &rustgis_map::Layer| !crate::render::layout::class_row_labels(l).is_empty();
    for l in map.layers.iter().filter(|l| l.name.eq_ignore_ascii_case(name) && lists(l)) {
        let Some(firsts) = l.class_firsts(env)? else { continue };
        let ds = &l.dataset;
        let at = fields
            .iter()
            .map(|(_, _, field)| {
                ds.find_field(field)
                    .map_err(|e| format!("'{}': {e}", l.name))?
                    .ok_or_else(|| ErrorCode::FieldNotFound.message(format!("'{}' has no field '{field}'", l.name)))
            })
            .collect::<Result<Vec<usize>, String>>()?;
        rest.extend(firsts.rest.filter(|(label, _)| listed.contains(label)));
        for (class, first) in firsts.classes.into_iter().filter(|(class, _)| listed.contains(class)) {
            if met.insert(class.clone()) {
                classes.push(class.clone());
            }
            // Of two layers of one name, the first with a feature in the class gives its details.
            let Some(row) = first.filter(|_| !read.contains_key(&class)) else { continue };
            let mut detail = serde_json::Map::new();
            for (((part, most, _), fi), (cut, empty)) in fields.iter().zip(at.iter()).zip(cut.iter_mut().zip(&mut empty)) {
                let value = ds.value(row, *fi);
                let mut text = if value.is_null() { String::new() } else { value.to_string() };
                if text.trim().is_empty() {
                    text.clear();
                    empty.push(class.clone());
                } else if let Some((end, _)) = text.char_indices().nth(*most) {
                    text.truncate(end);
                    cut.push(class.clone());
                }
                detail.insert((*part).into(), text.into());
            }
            read.insert(class, detail.into());
        }
    }
    if classes.is_empty() {
        return Err(format!("'{name}' has no classes of features to read details for from its fields"));
    }
    if read.is_empty() {
        return Err(format!("no class of '{name}' has a feature to read its details from"));
    }
    say_read(name, fields, (&cut, &empty), said);
    let without: Vec<String> = classes.into_iter().filter(|c: &String| !read.contains_key(c)).collect();
    if !without.is_empty() {
        said.push((
            None,
            format!(
                "'{name}': class details weren't read for {} without a feature, which keep what they had ({})",
                counted(without.len(), "class", "classes"),
                some_of(&without)
            ),
        ));
    }
    for (label, features) in rest {
        let features = counted(features, "feature", "features");
        said.push((
            None,
            format!("'{name}': class details weren't read for '{label}', the row of {features} in no class: give them by that label"),
        ));
    }
    Ok(Value::Object(read))
}

/// Says the values a read of `fields` cut, a loss, and those it found empty: the classes of each
/// field in the order of `fields`.
fn say_read(name: &str, fields: &[PartField], (cut, empty): (&[Vec<String>], &[Vec<String>]), said: &mut DetailsSaid) {
    let of = |classes: &[Vec<String>], text: &dyn Fn(&PartField, &[String]) -> String| {
        let some = fields.iter().zip(classes).filter(|(_, classes)| !classes.is_empty());
        some.map(|(field, classes)| text(field, classes)).collect::<Vec<_>>().join("; ")
    };
    let cut = of(cut, &|(part, most, field), classes| {
        format!("the {part} of {} to {most} characters, from '{field}' ({})", counted(classes.len(), "class", "classes"), some_of(classes))
    });
    if !cut.is_empty() {
        said.push((Some(LossCode::ChangedCut), format!("'{name}': class details read from fields were cut: {cut}")));
    }
    let empty = of(empty, &|(part, _, field), classes| {
        format!("no {part} for {}, from '{field}' ({})", counted(classes.len(), "class", "classes"), some_of(classes))
    });
    if !empty.is_empty() {
        said.push((None, format!("'{name}': the first features of some classes have no value for their class details: {empty}")));
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The first of `classes`, quoted, and how many more there are.
fn some_of(classes: &[String]) -> String {
    let named = classes.iter().take(CLASSES_SAID).map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
    match classes.len().saturating_sub(CLASSES_SAID) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// Says what [`read_class_details`] found, once the command it read for has changed the legend.
pub(in crate::cmd::layout) fn say_details_read(s: &mut Session, said: DetailsSaid) {
    for (loss, text) in said {
        match loss {
            Some(code) => s.notify_loss(code, text.into()),
            None => s.warn(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plan of a command that reads details from fields binds the layer it reads, without reading
    /// its features: a field it hasn't is the command's to refuse.
    #[test]
    fn a_plan_binds_the_layer_whose_fields_are_read() {
        let mut s = Session::new(crate::sample::world_project());
        s.run("layer.symbology", &json!({"layer": "Countries", "type": "unique", "field": "continent"})).unwrap();
        s.run("layout.new", &json!({"name": "L", "template": "map"})).unwrap();
        let legend = s.project.layouts[0].elements.iter().find(|e| e.kind.code() == "legend").unwrap().id;
        let countries = (s.map().instance_id(), s.map().layer_by_name("Countries").unwrap().id);
        let input = crate::cmd::InputSource::input_context(&s);
        for field in ["name", "gone"] {
            let details = json!({"countries": {"title": field}});
            let update = update_inputs(&input, &json!({"element": legend, "classDetails": details})).unwrap();
            assert_eq!(update.layers, [countries]);
            let add = element_inputs(&input, &json!({"kind": "legend", "classDetails": details})).unwrap();
            assert_eq!(add.layers, [countries]);
        }
        let mixed = json!({"element": legend, "classDetails": {"Countries": {"title": "name", "Africa": null}}});
        assert!(update_inputs(&input, &mixed).is_err_and(|e| e.starts_with("classDetails is an object")));
    }
}
