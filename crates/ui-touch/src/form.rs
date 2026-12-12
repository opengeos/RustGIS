//! What the capture form reads from a layer's data design beyond its value lists: the fields its
//! constraint rules require, the values its contingent value sets leave a field, and a calendar
//! for date fields that a finger can use.

use egui::{RichText, Ui, Vec2};
use rustgis_ui_egui::rustgis_engine::data::query::{Expr, parse};
use rustgis_ui_egui::rustgis_engine::data::{Date, DateTime, FieldType, Value};
use rustgis_ui_egui::rustgis_engine::map::Layer;
use rustgis_ui_egui::theme::Tokens;
use rustgis_ui_egui::tl;
use std::collections::BTreeMap;

/// A value as the form holds it: a yes/no as `true` or `false` (what its chips store), anything
/// else as its text.
pub(crate) fn stored(value: &Value) -> String {
    match value {
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// Whether the form's text `got` is the value `want`: a number by its value, so `3.0` and `03`
/// are `3` (a whole number exactly, past what a float holds); yes and no as the chips hold them;
/// anything else by its text.
fn holds(want: &Value, got: &str) -> bool {
    let number = |n: f64| got.trim().parse::<f64>().is_ok_and(|g| g == n);
    match want {
        Value::Int(i) => match got.trim().parse::<i64>() {
            Ok(g) => g == *i,
            // `3.0`: a whole number written with a fraction, within what a float holds exactly.
            Err(_) => got.trim().parse::<f64>().is_ok_and(|g| g.fract() == 0.0 && g.abs() < 9.0e15 && g as i64 == *i),
        },
        Value::Float(f) => number(*f),
        Value::Bool(b) => got.trim() == if *b { "true" } else { "false" },
        Value::Text(t) => t == got,
        other => other.to_string() == got,
    }
}

/// The fields a layer's constraint rules require to hold a value, by name, in the layer's field
/// order: those a rule asks `IS NOT NULL` of, alone or as one of the clauses joined by `AND` at
/// its top. A rule that can't be read, or that asks it only under a condition (inside an `OR`),
/// requires nothing here; the engine still checks the rule itself when the feature is added.
/// A field a calculation rule sets isn't asked for either: the engine fills it before it checks.
pub(crate) fn required(layer: &Layer) -> Vec<String> {
    use rustgis_ui_egui::rustgis_engine::map::design::RuleKind;
    let mut found = vec![false; layer.dataset.fields.len()];
    for rule in layer.design.rules.iter().filter(|r| r.kind == RuleKind::Constraint) {
        if let Ok(e) = parse(&rule.expression, &layer.dataset) {
            not_null(&e, &mut found);
        }
    }
    let calculated = |name: &str| layer.design.rules.iter().any(|r| r.kind == RuleKind::Calculation && r.field.eq_ignore_ascii_case(name));
    layer.dataset.fields.iter().zip(found).filter(|(f, on)| *on && !calculated(&f.name)).map(|(f, _)| f.name.clone()).collect()
}

/// Marks in `found` the fields `e` requires to hold a value, looking through `AND`s only.
fn not_null(e: &Expr, found: &mut [bool]) {
    match e {
        Expr::And(clauses) => clauses.iter().for_each(|c| not_null(c, found)),
        Expr::IsNull { field, negate: true } => {
            if let Some(on) = found.get_mut(*field) {
                *on = true;
            }
        }
        Expr::Not(inner) => {
            if let Expr::IsNull { field, negate: false } = inner.as_ref()
                && let Some(on) = found.get_mut(*field)
            {
                *on = true;
            }
        }
        _ => {}
    }
}

/// What the layer's contingent value sets leave `field` to take, given what `values` (the form,
/// by field name) holds for the sets' other fields, as the form stores them: `None` when the sets
/// leave it anything (it is in none, or a combination that fits leaves it open). An empty list
/// means no combination fits the other values chosen, whatever this field holds.
pub(crate) fn contingent(layer: &Layer, field: &str, values: &BTreeMap<String, String>) -> Option<Vec<String>> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut left: Option<Vec<String>> = None;
    for set in &layer.design.contingent {
        let Some(at) = set.fields.iter().position(|f| same(f, field)) else { continue };
        // What the form holds for each of the set's fields; this one's own value doesn't narrow it.
        let chosen: Vec<Option<&str>> = set
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                if i == at {
                    return None;
                }
                values.iter().find(|(name, _)| same(name, f)).map(|(_, v)| v.trim()).filter(|v| !v.is_empty())
            })
            .collect();
        let fits =
            |combo: &&Vec<Value>| combo.iter().zip(&chosen).all(|(want, got)| want.is_null() || got.is_none_or(|got| holds(want, got)));
        let mut these: Vec<String> = Vec::new();
        let mut open = false;
        for combo in set.combos.iter().filter(fits) {
            match combo.get(at) {
                Some(v) if !v.is_null() => {
                    let v = stored(v);
                    if !these.contains(&v) {
                        these.push(v);
                    }
                }
                // A combination that fits and leaves this field empty lets it take anything.
                _ => open = true,
            }
        }
        if open {
            continue;
        }
        left = Some(match left {
            None => these,
            Some(before) => before.into_iter().filter(|v| these.contains(v)).collect(),
        });
    }
    left
}

/// Today's date on the phone's clock, in its own time zone (#4333): the day its calendar shows,
/// a day either side of UTC's for part of each day away from UTC. In the browser, the browser's.
pub(crate) fn today() -> Option<Date> {
    day_on(rustgis_ui_egui::rustgis_engine::map::graphics::local_now())
}

/// The day of `wall`, seconds since 1970 as a clock reads them.
fn day_on(wall: u64) -> Option<Date> {
    Date::from_days(i64::try_from(wall / 86_400).ok()?)
}

/// Today, for a field of type `ty` holding `text`, as the calendar's **Today** and its ring take
/// it: the phone's date ([`today`]), except beside a date and time written with a zone (a `Z`
/// time, as **Now** writes). **Today** keeps such a field's time (see [`with_day`]), in its zone,
/// so it takes the date that puts that time on the phone's date: on the 10th at 22:00 at
/// UTC−03:00, 01:00 UTC takes the 11th (22:00 on the 10th there), and 15:00 UTC the 10th. A time
/// in the hour a daylight-saving change skips is on no such date; it takes the one next to it.
pub(crate) fn today_for(text: &str, ty: FieldType) -> Option<Date> {
    let utc = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).ok()?.as_secs();
    day_for(text, ty, utc, rustgis_ui_egui::rustgis_engine::map::graphics::local_now())
}

/// [`today_for`] at the moment `utc`, which the phone's clock reads as `local` (both seconds since
/// 1970).
fn day_for(text: &str, ty: FieldType, utc: u64, local: u64) -> Option<Date> {
    let today = day_on(local)?;
    let Some((time, offset)) = DateTime::parse(text.trim())
        .filter(|_| ty == FieldType::DateTime)
        .and_then(|t| Some((t.micros().div_euclid(1_000_000), i64::from(t.offset()?) * 60)))
    else {
        // A date, or a time without a zone: the phone's date is the date it is written with.
        return Some(today);
    };
    // The time of day the text keeps, in its zone, and the phone's offset from UTC (seconds), to
    // the minute zones keep: the clock read twice can be a second apart.
    let kept = (time + offset).rem_euclid(86_400);
    let phone = (i64::try_from(local).ok()? - i64::try_from(utc).ok()? + 30).div_euclid(60) * 60;
    // On a date D, the kept time is the moment D + kept − offset, which the phone reads on day
    // D + (kept − offset + phone) / 86 400 (rounded down): D is today less those days.
    Date::from_days(i64::from(today.days()) - (kept - offset + phone).div_euclid(86_400))
}

/// This moment, in UTC (`…Z`), to the second, as a date and time field takes it.
pub(crate) fn now() -> Option<String> {
    let secs = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).ok()?.as_secs();
    let micros = i64::try_from(secs).ok()?.checked_mul(1_000_000)?;
    DateTime::with_offset(micros, 0).map(|t| t.to_string())
}

/// The day a date field's text names, if it names one: its date, or a date and time's date.
pub(crate) fn day_of(text: &str) -> Option<Date> {
    let text = text.trim();
    Date::parse(text).or_else(|| DateTime::parse(text).map(DateTime::date))
}

/// A field's text with its day set to `day`: a date for a date field; for a date and time
/// field, the time it held kept (from the eleventh character on), else the day alone, which
/// reads as its midnight.
pub(crate) fn with_day(text: &str, day: Date, ty: FieldType) -> String {
    let date = day.to_string();
    let text = text.trim();
    match (ty, text.get(10..)) {
        (FieldType::DateTime, Some(time)) if DateTime::parse(text).is_some() && !time.is_empty() => format!("{date}{time}"),
        _ => date,
    }
}

/// The month a calendar shows, as year and month.
pub(crate) type Month = (i64, i64);

/// The month before or after `month`, `step` months away, within years 1 to 9999.
pub(crate) fn step(month: Month, step: i64) -> Month {
    let index = (month.0 * 12 + month.1 - 1 + step).clamp(12, 9999 * 12 + 11);
    (index / 12, index % 12 + 1)
}

/// The calendar's rows besides its weeks: the month with its arrows, and the weekdays.
pub(crate) const CALENDAR_ROWS: usize = 8;

/// A month's calendar, a finger's width to each day: tapping a day sets `text` to it (see
/// [`with_day`]). The arrows move `month`. Says whether a day was tapped.
pub(crate) fn calendar(ui: &mut Ui, t: &Tokens, month: &mut Month, text: &mut String, ty: FieldType) -> bool {
    let width = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let cell = ((width - 6.0 * gap) / 7.0).max(1.0);
    // A finger's height; the width is what seven columns leave (about 42 points on a narrow phone).
    let height = super::TARGET;
    let mut picked = false;
    // Today, for the Today button and the ring around its day: one day for both.
    let now = today_for(text, ty);
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(RichText::new("‹").size(20.0)).min_size(Vec2::new(super::TARGET, height))).clicked() {
            *month = step(*month, -1);
        }
        let name = month_name(month.1);
        let title = rustgis_ui_egui::i18n::fmt("{month} {year}", &[("month", name), ("year", &month.0.to_string())]);
        ui.add_sized([width - 3.0 * super::TARGET - 3.0 * gap, height], egui::Label::new(RichText::new(title).size(16.0).color(t.text)));
        if ui.add(egui::Button::new(RichText::new("›").size(20.0)).min_size(Vec2::new(super::TARGET, height))).clicked() {
            *month = step(*month, 1);
        }
        if let Some(day) = now
            && ui.add(egui::Button::new(RichText::new(tl!("Today")).size(13.0)).min_size(Vec2::new(super::TARGET, height))).clicked()
        {
            *text = with_day(text, day, ty);
            let (y, m, _) = day.ymd();
            *month = (y, m);
            picked = true;
        }
    });
    let weekdays = [tl!("Mo"), tl!("Tu"), tl!("We"), tl!("Th"), tl!("Fr"), tl!("Sa"), tl!("Su")];
    ui.horizontal(|ui| {
        for name in weekdays {
            ui.add_sized([cell, 20.0], egui::Label::new(RichText::new(name).size(12.0).color(t.text_dim)));
        }
    });
    let Some(first) = Date::from_ymd(month.0, month.1, 1) else { return picked };
    // 1970-01-01 was a Thursday: Monday is 0.
    let lead = (i64::from(first.days()) + 3).rem_euclid(7);
    let chosen = day_of(text);
    let mut day = 1 - lead;
    for _ in 0..6 {
        ui.horizontal(|ui| {
            for _ in 0..7 {
                match Date::from_ymd(month.0, month.1, day) {
                    Some(date) => {
                        let on = chosen == Some(date);
                        let ink = if on { t.on_accent } else { t.text };
                        let label = RichText::new(day.to_string()).size(15.0).color(ink);
                        let mut button =
                            egui::Button::new(label).min_size(Vec2::new(cell, height)).fill(if on { t.accent } else { t.input });
                        if now == Some(date) && !on {
                            button = button.stroke(egui::Stroke::new(1.5, t.accent));
                        }
                        if ui.add(button).clicked() {
                            *text = with_day(text, date, ty);
                            picked = true;
                        }
                    }
                    None => {
                        ui.add_space(cell);
                    }
                }
                day += 1;
            }
        });
    }
    picked
}

/// A month's name, translated.
fn month_name(month: i64) -> &'static str {
    match month {
        1 => tl!("January"),
        2 => tl!("February"),
        3 => tl!("March"),
        4 => tl!("April"),
        5 => tl!("May"),
        6 => tl!("June"),
        7 => tl!("July"),
        8 => tl!("August"),
        9 => tl!("September"),
        10 => tl!("October"),
        11 => tl!("November"),
        _ => tl!("December"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgis_ui_egui::rustgis_engine::data::{Dataset, Field, GeometryType};
    use rustgis_ui_egui::rustgis_engine::map::design::{AttributeRule, ContingentSet, RuleKind};

    fn layer() -> Layer {
        let fields = vec![
            Field::new("name", FieldType::Text),
            Field::new("kind", FieldType::Text),
            Field::new("size", FieldType::Text),
            Field::new("surveyed", FieldType::Boolean),
        ];
        Layer::new(1, Dataset::new("Trees", GeometryType::Point, fields))
    }

    fn rule(expression: &str) -> AttributeRule {
        AttributeRule { name: "r".into(), kind: RuleKind::Constraint, field: String::new(), expression: expression.into() }
    }

    #[test]
    fn a_field_a_rule_asks_is_not_null_of_is_required() {
        let mut l = layer();
        assert!(required(&l).is_empty());
        l.design.rules = vec![rule("name IS NOT NULL AND (size = 'big' OR size IS NOT NULL)"), rule("NOT surveyed IS NULL")];
        assert_eq!(required(&l), ["name", "surveyed"]);
        // A field a calculation rule fills isn't asked for.
        l.design.rules.push(AttributeRule { kind: RuleKind::Calculation, field: "name".into(), ..rule("'x'") });
        assert_eq!(required(&l), ["surveyed"]);
        // Only under a condition, or in a calculation rule, or unreadable: not required.
        l.design.rules = vec![rule("name IS NOT NULL OR kind = 'oak'"), rule("no_such_field IS NOT NULL")];
        l.design.rules.push(AttributeRule { kind: RuleKind::Calculation, ..rule("kind IS NOT NULL") });
        assert!(required(&l).is_empty());
    }

    #[test]
    fn contingent_values_narrow_a_field_to_what_fits_the_others_chosen() {
        let mut l = layer();
        let text = |s: &str| Value::Text(s.into());
        l.design.contingent = vec![ContingentSet {
            name: "kind and size".into(),
            fields: vec!["kind".into(), "size".into()],
            combos: vec![vec![text("oak"), text("big")], vec![text("oak"), text("small")], vec![text("pine"), text("tall")]],
        }];
        let mut values = BTreeMap::new();
        // Nothing chosen: every value the set has for the field; a field in no set is open.
        assert_eq!(contingent(&l, "size", &values), Some(vec!["big".into(), "small".into(), "tall".into()]));
        assert_eq!(contingent(&l, "name", &values), None);
        values.insert("kind".to_string(), "oak".to_string());
        assert_eq!(contingent(&l, "size", &values), Some(vec!["big".into(), "small".into()]));
        // A field's own value doesn't narrow it.
        values.insert("size".to_string(), "big".to_string());
        assert_eq!(contingent(&l, "size", &values), Some(vec!["big".into(), "small".into()]));
        assert_eq!(contingent(&l, "kind", &values), Some(vec!["oak".into()]));
        // A number typed another way is the same number.
        let mut numbers = layer();
        numbers.design.contingent = vec![ContingentSet {
            name: "count".into(),
            fields: vec!["kind".into(), "size".into()],
            combos: vec![vec![Value::Int(1), text("restricted")], vec![Value::Float(2.5), text("open")]],
        }];
        for typed in ["01", "1.0"] {
            let chosen = BTreeMap::from([("kind".to_string(), typed.to_string())]);
            assert_eq!(contingent(&numbers, "size", &chosen), Some(vec!["restricted".into()]), "{typed}");
        }
        // Whole numbers past a float's precision stay apart.
        numbers.design.contingent[0].combos =
            vec![vec![Value::Int(9_007_199_254_740_992), text("A")], vec![Value::Int(9_007_199_254_740_993), text("B")]];
        let chosen = BTreeMap::from([("kind".to_string(), "9007199254740993".to_string())]);
        assert_eq!(contingent(&numbers, "size", &chosen), Some(vec!["B".into()]));
        numbers.design.contingent[0].combos = vec![vec![Value::Int(1), text("restricted")], vec![Value::Float(2.5), text("open")]];
        let chosen = BTreeMap::from([("kind".to_string(), "2.50".to_string())]);
        assert_eq!(contingent(&numbers, "size", &chosen), Some(vec!["open".into()]));
        // Nothing fits: no value is left.
        values.insert("kind".to_string(), "birch".to_string());
        assert_eq!(contingent(&l, "size", &values), Some(vec![]));
        // A combination that fits and leaves the field empty lets it take anything.
        l.design.contingent[0].combos.push(vec![text("birch"), Value::Null]);
        assert_eq!(contingent(&l, "size", &values), None);
        // Yes and no are held as the chips hold them.
        l.design.contingent.push(ContingentSet {
            name: "surveyed".into(),
            fields: vec!["name".into(), "surveyed".into()],
            combos: vec![vec![text("Camp"), Value::Bool(true)]],
        });
        assert_eq!(contingent(&l, "surveyed", &BTreeMap::new()), Some(vec!["true".into()]));
    }

    #[test]
    fn today_is_the_day_on_the_phones_clock() {
        // #4333: a moment, as clocks away from UTC read it, is a day either side of UTC's day.
        use rustgis_ui_egui::rustgis_engine::map::graphics::{local_now, wall_clock};
        let at = |y, m, d, hour: u64| u64::try_from(Date::from_ymd(y, m, d).unwrap().days()).unwrap() * 86_400 + hour * 3600;
        let (h, day) = (3600, |y, m, d| Date::from_ymd(y, m, d));
        // 01:00 UTC on the 11th is still the 10th at UTC−03:00 (22:00); 20:30 UTC on the 9th is
        // already the 10th in Tokyo (05:30).
        assert_eq!(day_on(wall_clock(at(2026, 12, 11, 1), 0)), day(2026, 12, 11));
        assert_eq!(day_on(wall_clock(at(2026, 12, 11, 1), -3 * h)), day(2026, 12, 10));
        assert_eq!(day_on(wall_clock(at(2026, 12, 9, 20) + 1800, 9 * h)), day(2026, 12, 10));
        // The first and last second of a day are that day.
        assert_eq!(day_on(at(2026, 12, 10, 0)), day(2026, 12, 10));
        assert_eq!(day_on(at(2026, 12, 11, 0) - 1), day(2026, 12, 10));
        // Today, for the Today button, the ring and the month the calendar opens on, is the
        // computer's clock's day: between the clock read before and after.
        let before = day_on(local_now());
        let now = today();
        let after = day_on(local_now());
        assert!(now.is_some() && (now == before || now == after), "{now:?}, the clock {before:?} to {after:?}");
    }

    #[test]
    fn today_beside_a_time_with_a_zone_puts_that_time_on_the_phones_date() {
        // #4333's review: Today keeps a date and time's time, in its zone, so it takes the date
        // that puts that time on the phone's date. At UTC−03:00 at 22:00 on the 10th (01:00 UTC on
        // the 11th), the 10th's 01:00 UTC is still the 9th there; its 15:00 UTC is noon on the 10th.
        use rustgis_ui_egui::rustgis_engine::map::graphics::wall_clock;
        let (date, datetime) = (FieldType::Date, FieldType::DateTime);
        let utc = u64::try_from(Date::from_ymd(2026, 12, 11).unwrap().days()).unwrap() * 86_400 + 3600;
        let local = wall_clock(utc, -3 * 3600);
        let day = |d| Date::from_ymd(2026, 12, d);
        // What Now wrote a moment ago keeps its moment.
        let now = "2026-12-11T01:00:00Z";
        assert_eq!(day_for(now, datetime, utc, local), day(11));
        assert_eq!(with_day(now, day_for(now, datetime, utc, local).unwrap(), datetime), now);
        assert_eq!(day_for("2026-06-01T15:00:00Z", datetime, utc, local), day(10));
        // In other zones: 10:00 at +09:00 is 22:00 the day before at UTC−03:00; 10:00 at −05:00 is
        // noon that day; 23:00 at −05:00 is 01:00 the day after.
        assert_eq!(day_for("2026-01-01T10:00:00+09:00", datetime, utc, local), day(11));
        assert_eq!(day_for("2026-01-01T10:00:00-05:00", datetime, utc, local), day(10));
        assert_eq!(day_for("2026-01-01T23:00:00-05:00", datetime, utc, local), day(9));
        // The clock read twice a second apart, on a phone at UTC: the last second of today stays
        // today.
        let midnight = u64::try_from(Date::from_ymd(2026, 12, 11).unwrap().days()).unwrap() * 86_400;
        assert_eq!(day_for("2026-01-01T23:59:59Z", datetime, midnight - 30, midnight - 29), day(10));
        assert_eq!(day_for("2026-01-01T23:59:59Z", datetime, midnight - 29, midnight - 30), day(10));
        // A date field, an empty or unreadable one, and a time without a zone: the phone's date.
        for (text, ty) in [(now, date), ("", datetime), ("soon", datetime), ("2025-01-01T08:30:00", datetime)] {
            assert_eq!(day_for(text, ty, utc, local), day(10), "{text} {ty:?}");
        }
        // Any time, in any zone, on a phone in any zone: what Today writes is a moment of the
        // phone's date.
        for phone in [-12 * 3600, -3 * 3600, 0, 5 * 3600 + 45 * 60, 14 * 3600] {
            let local = wall_clock(utc, phone);
            let today = day_on(local).unwrap();
            for zone in [-12 * 60, -5 * 60, 0, 5 * 60 + 30, 9 * 60, 14 * 60] {
                for hour in 0..48 {
                    let at = (i64::try_from(utc).unwrap() + hour * 1800) * 1_000_000;
                    let text = DateTime::with_offset(at, zone).unwrap().to_string();
                    let set = DateTime::parse(&with_day(&text, day_for(&text, datetime, utc, local).unwrap(), datetime)).unwrap();
                    let wall = u64::try_from(set.micros() / 1_000_000).unwrap().saturating_add_signed(i64::from(phone));
                    assert_eq!(day_on(wall), Some(today), "{text} on a phone {phone} s east");
                }
            }
        }
    }

    #[test]
    fn the_today_button_keeps_a_times_moment() {
        // #4333's review, through the calendar: a date and time holding this moment in an offset
        // whose date isn't the computer's keeps its text when Today is tapped. The computer's
        // date would move it by a day. Of +14:00 and −12:00, one has another date at any hour.
        use egui_kittest::kittest::Queryable;
        use rustgis_ui_egui::rustgis_engine::map::graphics::{local_now, wall_clock};
        let utc = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap().as_secs();
        let offset =
            [14 * 60, -12 * 60].into_iter().find(|&o: &i16| day_on(wall_clock(utc, i32::from(o) * 60)) != day_on(local_now())).unwrap();
        let text = DateTime::with_offset(i64::try_from(utc).unwrap() * 1_000_000, offset).unwrap().to_string();
        let mut h = egui_kittest::Harness::builder().allow_missing_glyphs().with_size(egui::vec2(411., 600.)).build_ui_state(
            |ui, state: &mut (Month, String)| {
                let t = Tokens::get(ui.ctx());
                calendar(ui, &t, &mut state.0, &mut state.1, FieldType::DateTime);
            },
            ((2026, 1), text.clone()),
        );
        h.run_steps(2);
        h.get_by_label("Today").click();
        h.run_steps(2);
        assert_eq!(h.state().1, text);
    }

    #[test]
    fn a_day_tapped_sets_the_date_and_keeps_a_date_times_time() {
        let day = Date::from_ymd(2026, 3, 5).unwrap();
        assert_eq!(with_day("", day, FieldType::Date), "2026-03-05");
        assert_eq!(with_day("2025-01-01T08:30:00", day, FieldType::Date), "2026-03-05");
        assert_eq!(with_day("2025-01-01T08:30:00Z", day, FieldType::DateTime), "2026-03-05T08:30:00Z");
        assert_eq!(with_day("2025-01-01", day, FieldType::DateTime), "2026-03-05");
        assert_eq!(with_day("soon", day, FieldType::DateTime), "2026-03-05");
        assert_eq!(day_of("2025-01-01T08:30:00Z"), Date::from_ymd(2025, 1, 1));
        assert_eq!(day_of("soon"), None);
        // Months step across years, and stay in years 1 to 9999.
        assert_eq!(step((2026, 1), -1), (2025, 12));
        assert_eq!(step((2026, 12), 1), (2027, 1));
        assert_eq!(step((1, 1), -1), (1, 1));
        assert_eq!(step((9999, 12), 1), (9999, 12));
        assert!(now().is_some_and(|t| t.ends_with('Z') && DateTime::parse(&t).is_some()));
    }
}
