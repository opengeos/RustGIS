//! The first feature of each class of a layer, for what a layout legend reads of a class from the
//! layer's fields (#5196).

use std::collections::HashMap;

use rustgis_data::query::{CHECK_ROWS, Env};

use crate::{Layer, Renderer};

/// The first feature of each of a layer's classes ([`Layer::class_firsts`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassFirsts {
    /// Each class by the label the layer's legend shows for it, in the legend's order, with the row
    /// of its first feature; `None` when it has no feature. Classes under one label are one, and one
    /// under the label of `rest` is left out: its row stands for those features too.
    pub classes: Vec<(String, Option<usize>)>,
    /// How many features are in none of them, when some are, and the label of their legend row.
    pub rest: Option<(String, usize)>,
}

impl Layer {
    /// The first feature of each class of Unique Values or Graduated Colors, among those the
    /// definition query keeps, on the page and at the scale of `env`; `None` for a layer drawn
    /// without classes of features.
    ///
    /// One walk over the rows, which reads the field the classes are of and keeps a row number a
    /// class, and the query's mask of a byte a row. It looks at Cancel, where the caller's thread has
    /// one ([`rustgis_data::progress::check`]). A layer that holds only the
    /// features of its view is refused, as is one with too many to class by its expression.
    pub fn class_firsts(&self, env: &Env) -> Result<Option<ClassFirsts>, String> {
        let renderer = &self.renderer;
        if self.is_raster() || !matches!(renderer, Renderer::Unique { .. } | Renderer::Graduated { .. }) {
            return Ok(None);
        }
        let ds = &self.dataset;
        if ds.windowed {
            return Err(format!(
                "{}: load all its features first (Layers › Load All Features), so the first feature of each class is known",
                self.name
            ));
        }
        if renderer.too_many_to_class(ds.features.len()) {
            return Err(format!("'{}' has too many features to class by its expression", self.name));
        }
        let kept = self.query_rows_with_checked(ds, env).map_err(|e| e.to_string())?;
        // The entries in the legend's order, each with its class's place in the renderer.
        let entries = renderer.class_entries();
        let slots: Vec<usize> = match renderer {
            Renderer::Unique { .. } => renderer.class_order(),
            _ => (0..entries.len()).collect(),
        };
        let mut firsts = vec![None; slots.len()];
        let (mut rest, mut walked, mut looked) = (0usize, 0usize, Ok(()));
        renderer.visit_classes(ds, kept.as_deref().unwrap_or(&[]), env.clone(), |row, class| {
            if walked.is_multiple_of(CHECK_ROWS) {
                looked = rustgis_data::progress::check();
            }
            walked += 1;
            match class.and_then(|i| firsts.get_mut(i)) {
                Some(first) => _ = first.get_or_insert(row),
                None => rest += 1,
            }
            looked.is_ok()
        });
        looked.map_err(|e| e.to_string())?;
        let mut out = ClassFirsts::default();
        let mut places: HashMap<String, usize> = HashMap::new();
        for (slot, entry) in slots.iter().zip(&entries) {
            let first = firsts.get(*slot).copied().flatten();
            let at = *places.entry(entry.label.clone()).or_insert(out.classes.len());
            match out.classes.get_mut(at) {
                Some((_, held)) => *held = [*held, first].into_iter().flatten().min(),
                None => out.classes.push((entry.label.clone(), first)),
            }
        }
        if rest > 0 {
            let fallback = entries.into_iter().find(|e| e.fallback).or_else(|| renderer.no_data_legend(ds, None));
            out.rest = fallback.map(|e| (e.label, rest));
            out.classes.retain(|(label, _)| out.rest.as_ref().is_none_or(|(of, _)| of != label));
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Value};

    use super::*;
    use crate::{Ramp, Symbol};

    /// A point layer of `kind`s and numbers, drawn by Unique Values of `kind`.
    fn layer(rows: &[(&str, Option<i64>)]) -> Layer {
        let fields = vec![Field::new("kind", FieldType::Text), Field::new("n", FieldType::Integer)];
        let mut d = Dataset::new("Units", GeometryType::Point, fields);
        for (i, (kind, n)) in rows.iter().enumerate() {
            d.push(Some(Geometry::Point(Coord::new(i as f64, 0.0))), vec![Value::Text((*kind).into()), n.map_or(Value::Null, Value::Int)]);
        }
        let mut l = Layer::new(1, d);
        l.renderer = Renderer::unique(&l.dataset, &[], "kind", Ramp::Ember, Symbol::default_for(GeometryType::Point, 0)).unwrap();
        l
    }

    fn firsts(l: &Layer) -> ClassFirsts {
        l.class_firsts(&Env::default()).unwrap().unwrap()
    }

    fn classes(of: &[(&str, Option<usize>)]) -> Vec<(String, Option<usize>)> {
        of.iter().map(|(label, row)| (label.to_string(), *row)).collect()
    }

    const ROWS: [(&str, Option<i64>); 5] = [("b", Some(9)), ("c", None), ("a", Some(1)), ("b", Some(2)), ("a", Some(3))];

    /// In the legend's order, each with the earliest row the definition query keeps.
    #[test]
    fn each_class_has_its_first_kept_row() {
        let mut l = layer(&ROWS);
        assert_eq!(firsts(&l), ClassFirsts { classes: classes(&[("a", Some(2)), ("b", Some(0)), ("c", Some(1))]), rest: None });
        l.definition_query = Some("n >= 2".into());
        assert_eq!(firsts(&l).classes, classes(&[("a", Some(4)), ("b", Some(0)), ("c", None)]));
    }

    /// Classes of one label are one class, at the earliest of their rows; a feature of no class is
    /// counted apart.
    #[test]
    fn classes_of_one_label_are_one_and_the_rest_is_counted() {
        let mut l = layer(&ROWS);
        let Renderer::Unique { classes: list, class_labels, .. } = &mut l.renderer else { panic!() };
        list.retain(|(k, _)| k != "c");
        for k in ["a", "b"] {
            class_labels.insert(k.into(), "Both".into());
        }
        let found = firsts(&l);
        assert_eq!(found.classes, classes(&[("Both", Some(0))]));
        assert_eq!(found.rest, Some((crate::symbology::OTHER_VALUES.to_string(), 1)));
        // The fallback's label on a class too: one row stands for both, so the class isn't told apart.
        let Renderer::Unique { class_labels, other_label, .. } = &mut l.renderer else { panic!() };
        class_labels.insert("a".into(), "Other".into());
        *other_label = Some("Other".into());
        let found = firsts(&l);
        assert_eq!((found.classes, found.rest), (classes(&[("Both", Some(0))]), Some(("Other".into(), 1))));
    }

    /// Ranges take the number's first row in each, and a missing number is in none of them.
    #[test]
    fn ranges_and_expressions_have_first_rows() {
        let mut l = layer(&ROWS);
        let Renderer::Unique { expression, .. } = &mut l.renderer else { panic!() };
        *expression = Some("if(n > 5, 'c', 'a')".into());
        assert_eq!(firsts(&l).classes, classes(&[("a", Some(1)), ("b", None), ("c", Some(0))]));
        l.renderer =
            Renderer::graduated_manual_open(&l.dataset, "n", &[2.0], Ramp::Ember, Symbol::default_for(GeometryType::Point, 0)).unwrap();
        let found = firsts(&l);
        assert_eq!(found.classes, classes(&[("up to 2", Some(2)), ("more than 2", Some(0))]));
        assert_eq!(found.rest, Some(("No data".into(), 1)));
    }

    #[test]
    fn a_layer_of_one_symbol_has_none_and_one_held_in_part_is_refused() {
        let mut l = layer(&ROWS);
        l.dataset.windowed = true;
        assert!(l.class_firsts(&Env::default()).unwrap_err().contains("load all its features first"));
        l.renderer = Renderer::Single(Symbol::default_for(GeometryType::Point, 0));
        assert_eq!(l.class_firsts(&Env::default()), Ok(None));
    }
}
