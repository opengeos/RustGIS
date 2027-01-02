//! Colour ramp files: RustGIS's own `.rgisramp` JSON, QGIS style XML (a Style Manager export or
//! a `.qml` layer style), GDAL colour-relief text (and QGIS colour map exports) and GMT `.cpt`
//! palettes, all read into [`CustomRamp`]s.
//!
//! The other formats tie colours to data values; a ramp keeps their relative spacing, from the
//! lowest value (0) to the highest (1), and, from a GDAL or GMT file, the values beside it (#4002).

use roxmltree::{Node, ParsingOptions};
use serde_json::Value;

use crate::color::{CustomRamp, MAX_RAMP_STOPS, Ramp, RampKind, Rgba};

/// Most ramps one file adds.
pub const MAX_RAMPS: usize = 1000;
/// Most lines or XML nodes read from a file.
const MAX_LINES: usize = 100_000;

/// A colour ramp file's format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RampFormat {
    /// `.rgisramp`: JSON, a list of ramps or one ramp.
    Json,
    /// QGIS style XML (`<qgis_style>`) or a `.qml` layer style.
    Qgis,
    /// GDAL `gdaldem color-relief` text, or a QGIS colour map export.
    Gdal,
    /// A GMT colour palette table.
    Cpt,
}

impl RampFormat {
    /// The format named `s` (`rgisramp`, `qgis`, `gdal` or `cpt`).
    pub fn from_name(s: &str) -> Option<RampFormat> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rgisramp" | "json" => Some(RampFormat::Json),
            "qgis" | "xml" | "qml" => Some(RampFormat::Qgis),
            "gdal" | "txt" | "clr" => Some(RampFormat::Gdal),
            "cpt" | "gmt" => Some(RampFormat::Cpt),
            _ => None,
        }
    }

    /// The format of a file, from its name and contents.
    pub fn detect(file: Option<&str>, text: &str) -> RampFormat {
        let ext = file.and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
        match ext.as_deref() {
            Some("rgisramp" | "json") => return RampFormat::Json,
            Some("xml" | "qml") => return RampFormat::Qgis,
            Some("cpt") => return RampFormat::Cpt,
            _ => {}
        }
        let t = text.trim_start_matches('\u{feff}').trim_start();
        if t.starts_with('<') {
            RampFormat::Qgis
        } else if t.starts_with('[') || t.starts_with('{') {
            RampFormat::Json
        } else if ext.as_deref() != Some("txt") && ext.as_deref() != Some("clr") && looks_like_cpt(t) {
            RampFormat::Cpt
        } else {
            RampFormat::Gdal
        }
    }
}

/// Reads the colour ramps in `text`. `file` is the file's name, which picks the format (unless
/// `format` does) and names a ramp from a format without names (unless `name` does). `kind`
/// overrides each ramp's kind.
pub fn read_ramps(
    text: &str,
    file: Option<&str>,
    format: Option<RampFormat>,
    name: Option<&str>,
    kind: Option<RampKind>,
) -> Result<Vec<CustomRamp>, String> {
    read_ramps_and_loss(text, file, format, name, kind).map(|(ramps, _)| ramps)
}

/// [`read_ramps`], and whether the file had values in the data's units that its ramp couldn't keep
/// (#4002), for the caller to say.
pub fn read_ramps_and_loss(
    text: &str,
    file: Option<&str>,
    format: Option<RampFormat>,
    name: Option<&str>,
    kind: Option<RampKind>,
) -> Result<(Vec<CustomRamp>, bool), String> {
    let text = text.trim_start_matches('\u{feff}');
    let stem = file
        .map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f))
        .map(|f| f.rsplit_once('.').map_or(f, |(s, _)| s))
        .filter(|s| !s.trim().is_empty());
    let fallback = name.filter(|n| !n.trim().is_empty()).or(stem).unwrap_or("Imported ramp");
    let format = format.unwrap_or_else(|| RampFormat::detect(file, text));
    let valued = |v: Valued| {
        let data = v.numbers != Numbers::Relative;
        valued_ramp(fallback, v).map(|r| (data && r.values().is_empty(), vec![r]))
    };
    let (lost, mut ramps) = match format {
        RampFormat::Json => (false, read_json(text)?),
        RampFormat::Qgis => read_qgis(text, fallback)?,
        RampFormat::Gdal => valued(read_gdal(text)?)?,
        RampFormat::Cpt => valued(read_cpt(text)?)?,
    };
    if ramps.is_empty() {
        return Err("the file has no colour ramps".into());
    }
    if ramps.len() > MAX_RAMPS {
        return Err(format!("a colour ramp file holds at most {MAX_RAMPS} ramps"));
    }
    if let (Some(n), [r]) = (name.filter(|n| !n.trim().is_empty()), ramps.as_mut_slice()) {
        *r.name_mut() = n.trim().chars().take(200).collect();
    }
    // Other tools' ramps may share a built-in scheme's name (QGIS has "Greys"): keep both.
    if format != RampFormat::Json {
        for r in &mut ramps {
            if Ramp::from_name(r.name()).is_some() {
                r.name_mut().push_str(" (custom)");
            }
        }
    }
    if let Some(k) = kind {
        ramps = ramps
            .into_iter()
            .map(|r| CustomRamp::new(r.name(), k, r.stops().iter().map(|&(p, c)| (Some(p), c)).collect())?.with_values(r.values().to_vec()))
            .collect::<Result<_, _>>()?;
    }
    Ok((ramps, lost))
}

fn read_json(text: &str) -> Result<Vec<CustomRamp>, String> {
    let bad = |e: serde_json::Error| format!("not a RustGIS colour ramp file: {e}");
    match serde_json::from_str::<Value>(text).map_err(bad)? {
        Value::Array(a) if a.len() > MAX_RAMPS => Err(format!("a colour ramp file holds at most {MAX_RAMPS} ramps")),
        v @ Value::Array(_) => serde_json::from_value(v).map_err(bad),
        // With a header, the list is under `ramps` (#4002).
        Value::Object(mut file) if file.contains_key("ramps") => match file.remove("ramps") {
            Some(Value::Array(a)) if a.len() > MAX_RAMPS => Err(format!("a colour ramp file holds at most {MAX_RAMPS} ramps")),
            ramps => serde_json::from_value(ramps.unwrap_or_default()).map_err(bad),
        },
        v => serde_json::from_value(v).map(|r| vec![r]).map_err(bad),
    }
}

/// A ramp from stops at any positions: they are [`sort`]ed, scaled to 0..=1 and, past [`MAX_RAMP_STOPS`], resampled evenly.
fn ramp(name: &str, kind: RampKind, mut stops: Vec<(f64, Rgba)>) -> Result<CustomRamp, String> {
    sort(&mut stops);
    let (Some(lo), Some(hi)) = (stops.first().map(|s| s.0), stops.last().map(|s| s.0)) else {
        return Err(format!("{name}: the file has no colours"));
    };
    let span = hi - lo;
    let mut stops: Vec<(f64, Rgba)> =
        stops.into_iter().map(|(v, c)| (if span > 0.0 { ((v - lo) / span).clamp(0.0, 1.0) } else { 0.0 }, c)).collect();
    if let ([(_, c)], false) = (stops.as_slice(), kind == RampKind::Qualitative) {
        // One colour: a flat ramp.
        stops = vec![(0.0, *c), (1.0, *c)];
    } else if span <= 0.0 {
        let n = stops.len().max(2) - 1;
        stops = stops.into_iter().enumerate().map(|(i, (_, c))| (i as f64 / n as f64, c)).collect();
    }
    if stops.len() > MAX_RAMP_STOPS {
        let n = MAX_RAMP_STOPS - 1;
        stops = (0..=n)
            .map(|i| {
                let t = i as f64 / n as f64;
                (t, sample(&stops, t))
            })
            .collect();
    }
    CustomRamp::new(name, kind, stops.into_iter().map(|(p, c)| (Some(p), c)).collect())
}

/// The colours of a file that ties them to numbers.
struct Valued {
    stops: Vec<(f64, Rgba)>,
    numbers: Numbers,
}

/// What a file's numbers are.
#[derive(Clone, Copy, PartialEq)]
enum Numbers {
    /// Values in the data's units, each where its colour stands.
    Own,
    /// Values in the data's units that a raster's stops would draw otherwise: the bounds of classes,
    /// the only values a colour is drawn at, or those of a palette that starts again past its ends.
    Apart,
    /// Percentages, or numbers to spread over the data.
    Relative,
}

/// The ramp of a GDAL or GMT file, which keeps its values beside the positions [`ramp`] gives them
/// (#4002), when they are its own and every one still has its stop.
fn valued_ramp(name: &str, Valued { stops, numbers }: Valued) -> Result<CustomRamp, String> {
    let ramp = ramp(name, RampKind::Sequential, stops.clone())?;
    // One that is no number (a QGIS class up to `inf`) has no place among a raster's stops.
    let own = numbers == Numbers::Own && stops.iter().all(|s| s.0.is_finite());
    let mut stops = stops;
    sort(&mut stops);
    let values: Vec<f64> = stops.iter().map(|s| s.0).collect();
    let spread = values.first() < values.last();
    if own && spread && values.len() == ramp.stops().len() { ramp.with_values(values) } else { Ok(ramp) }
}

/// Stops by value, without repeated ones: a stable sort keeps hard edges in order.
fn sort(stops: &mut Vec<(f64, Rgba)>) {
    stops.retain(|s| s.0.is_finite());
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    stops.dedup();
}

/// The colour at `t` of stops sorted by position.
fn sample(stops: &[(f64, Rgba)], t: f64) -> Rgba {
    let Some(&(_, mut c)) = stops.first() else { return Rgba::rgb(128, 128, 128) };
    for w in stops.windows(2) {
        if let [(p0, c0), (p1, c1)] = w {
            if t < *p0 {
                break;
            }
            c = if t <= *p1 && p1 > p0 { c0.lerp(*c1, (t - p0) / (p1 - p0)) } else { *c1 };
        }
    }
    c
}

// --- QGIS -------------------------------------------------------------------------------

/// The ramps of a QGIS style, and whether it has a raster's colour map, whose values they don't keep.
fn read_qgis(text: &str, fallback: &str) -> Result<(bool, Vec<CustomRamp>), String> {
    // QGIS writes a bare `<!DOCTYPE qgis_style>`; drop it rather than allow DTDs.
    let text = strip_doctype(text);
    let opts = ParsingOptions { allow_dtd: false, nodes_limit: MAX_LINES as u32, ..ParsingOptions::default() };
    let doc = rustgis_data::xml::parse(&text, opts).map_err(|e| format!("not a QGIS style file: {e}"))?;
    let mut ramps = Vec::new();
    let mut skipped = Vec::new();
    // A style file's ramps are in <colorramps>; its symbols may hold ramps of their own.
    let library = doc.descendants().find(|n| n.has_tag_name("colorramps"));
    let nodes: Vec<Node> = match library {
        Some(l) => l.children().filter(|n| n.has_tag_name("colorramp")).collect(),
        None => doc.descendants().filter(|n| n.has_tag_name("colorramp")).collect(),
    };
    for node in nodes {
        if ramps.len() >= MAX_RAMPS {
            break;
        }
        let name = node.attribute("name").map(str::trim).filter(|n| !n.is_empty() && !n.starts_with('[')).unwrap_or(fallback);
        match qgis_ramp(node, name) {
            Ok(Some(r)) => ramps.push(r),
            Ok(None) => skipped.push(format!("{name} ({})", node.attribute("type").unwrap_or("?"))),
            Err(e) => return Err(e),
        }
    }
    let shader = doc.descendants().find(|n| n.has_tag_name("colorrampshader"));
    let stops: Vec<(f64, Rgba)> = shader
        .iter()
        .flat_map(Node::children)
        .filter(|n| n.has_tag_name("item"))
        .filter_map(|n| Some((n.attribute("value")?.trim().parse().ok()?, qgis_color(n.attribute("color")?)?)))
        .collect();
    let valued = !stops.is_empty();
    // A raster layer style without a ramp element: its colour map.
    if ramps.is_empty()
        && let Some(shader) = shader
    {
        let discrete = shader.attribute("colorRampType") == Some("DISCRETE");
        let stops = if discrete { stepped_values(stops) } else { stops };
        ramps.push(ramp(fallback, RampKind::Sequential, stops)?);
    }
    if ramps.is_empty() && !skipped.is_empty() {
        return Err(format!("RustGIS reads QGIS gradient and preset colour ramps, not {}", skipped.join(", ")));
    }
    Ok((valued, ramps))
}

/// The text without a `<!DOCTYPE …>` that has no internal subset.
fn strip_doctype(text: &str) -> String {
    let Some(i) = text.find("<!DOCTYPE") else { return text.to_string() };
    let rest = text.get(i..).unwrap_or("");
    match rest.find('>') {
        Some(j) if !rest.get(..j).unwrap_or("").contains('[') => {
            format!("{}{}", text.get(..i).unwrap_or(""), rest.get(j + 1..).unwrap_or(""))
        }
        _ => text.to_string(),
    }
}

/// A QGIS `<colorramp>`, or `None` for a kind we don't read (ColorBrewer, cpt-city, random).
fn qgis_ramp(node: Node, name: &str) -> Result<Option<CustomRamp>, String> {
    let props = qgis_props(node);
    let prop = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let bad = |what: &str, v: &str| format!("{name}: '{v}' is not a QGIS {what}");
    match node.attribute("type").unwrap_or("gradient") {
        "gradient" => {
            let c1 = prop("color1").unwrap_or("0,0,255,255");
            let c2 = prop("color2").unwrap_or("0,255,0,255");
            let c1 = qgis_color(c1).ok_or_else(|| bad("colour", c1))?;
            let c2 = qgis_color(c2).ok_or_else(|| bad("colour", c2))?;
            let mut stops = vec![(0.0, c1)];
            for s in qgis_stops(prop("stops").unwrap_or("")) {
                let (p, c) = s.split_once(';').unwrap_or((s, ""));
                let p: f64 = p.trim().parse().map_err(|_| bad("ramp stop", s))?;
                let c = c.split(';').next().and_then(qgis_color).ok_or_else(|| bad("ramp stop", s))?;
                stops.push((p.clamp(0.0, 1.0), c));
            }
            stops.push((1.0, c2));
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            // A discrete ramp holds each colour up to the next stop.
            let discrete = prop("discrete").is_some_and(|d| d.trim() == "1");
            let stops = if discrete { stepped(stops) } else { stops };
            ramp(name, RampKind::Sequential, stops).map(Some)
        }
        "preset" => {
            let mut colors = Vec::new();
            for i in 0..MAX_RAMP_STOPS {
                let Some(c) = prop(&format!("preset_color_{i}")) else { break };
                colors.push(qgis_color(c).ok_or_else(|| bad("colour", c))?);
            }
            let n = colors.len().max(2) - 1;
            let stops = colors.into_iter().enumerate().map(|(i, c)| (i as f64 / n as f64, c)).collect();
            ramp(name, RampKind::Qualitative, stops).map(Some)
        }
        _ => Ok(None),
    }
}

/// A ramp's properties: `<prop k v>` children (older QGIS) or `<Option name value>` inside an
/// `<Option type="Map">` (QGIS 3.26 and later).
fn qgis_props(node: Node) -> Vec<(String, String)> {
    crate::qgis::props(node)
}

/// The stops of a QGIS gradient, `pos;color[;spec;direction]` joined by `:`. Newer colours
/// carry a `rgb:…` part with a colon of its own, so a piece that doesn't start with a position
/// belongs to the stop before it.
fn qgis_stops(s: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let mut start = 0;
    for (i, _) in s.match_indices(':') {
        let next = s.get(i + 1..).unwrap_or("");
        let pos = next.split(';').next().unwrap_or("");
        if next.contains(';') && pos.trim().parse::<f64>().is_ok() {
            out.push(s.get(start..i).unwrap_or(""));
            start = i + 1;
        }
    }
    out.push(s.get(start..).unwrap_or(""));
    out.into_iter().filter(|p| !p.trim().is_empty()).collect()
}

/// A QGIS colour: `r,g,b,a` (with anything after, such as `,rgb:…`) or `#RRGGBB[AA]`.
fn qgis_color(s: &str) -> Option<Rgba> {
    crate::qgis::color(s)
}

/// Stops at 0..=1 made into steps: each colour holds until the next stop's position.
fn stepped(stops: Vec<(f64, Rgba)>) -> Vec<(f64, Rgba)> {
    let mut out = Vec::with_capacity(stops.len() * 2);
    let n = stops.len();
    for (i, (p, c)) in stops.iter().enumerate() {
        // QGIS gives the last colour (at 1) only to the very top value: skip it.
        if i + 1 == n && i > 0 {
            break;
        }
        let end = stops.get(i + 1).map_or(1.0, |s| s.0);
        out.push((*p, *c));
        out.push((end, *c));
    }
    out
}

/// Value-coloured classes (QGIS discrete colour maps): each colour holds up to its value.
fn stepped_values(mut stops: Vec<(f64, Rgba)>) -> Vec<(f64, Rgba)> {
    stops.retain(|s| s.0.is_finite());
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::with_capacity(stops.len() * 2);
    let mut prev = stops.first().map(|s| s.0);
    for (v, c) in stops {
        if let Some(p) = prev {
            out.push((p, c));
        }
        out.push((v, c));
        prev = Some(v);
    }
    out
}

// --- GDAL colour-relief text --------------------------------------------------------------

/// `value R G B [A]` lines (or a colour name instead of numbers), separated by spaces, tabs,
/// commas or colons; values may be percentages; `nv` (no data) lines are skipped. QGIS colour
/// map exports (`value,R,G,B,A,label`) read the same way, though in a discrete or exact one a value
/// isn't where its colour starts, so it isn't the ramp's own to keep.
fn read_gdal(text: &str) -> Result<Valued, String> {
    let mut stops = Vec::new();
    let mut percent = None;
    let mut blended = true;
    for (n, line) in text.lines().take(MAX_LINES).enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(how) = line.to_ascii_uppercase().strip_prefix("INTERPOLATION") {
            blended &= how.trim_start_matches([':', ' ']) == "INTERPOLATED";
            continue;
        }
        let t: Vec<&str> = line.split([' ', '\t', ',', ':']).filter(|t| !t.is_empty()).collect();
        let Some(&first) = t.first() else { continue };
        if first.eq_ignore_ascii_case("nv") {
            continue;
        }
        let bad = || format!("line {}: '{line}' is not a value and a colour", n + 1);
        let (v, pct) = match first.strip_suffix('%') {
            Some(p) => (p.parse::<f64>().map_err(|_| bad())? / 100.0, true),
            None => (first.parse::<f64>().map_err(|_| bad())?, false),
        };
        if *percent.get_or_insert(pct) != pct {
            return Err("the file mixes percentages and values".into());
        }
        let nums: Vec<u8> =
            t.iter().skip(1).take(4).map_while(|x| x.parse::<f64>().ok()).map(|x| x.round().clamp(0.0, 255.0) as u8).collect();
        let c = match nums.as_slice() {
            [r, g, b] => Rgba::rgb(*r, *g, *b),
            [r, g, b, a] => Rgba::new(*r, *g, *b, *a),
            _ => t.get(1).and_then(|s| named(s)).ok_or_else(bad)?,
        };
        stops.push((v, c));
    }
    if percent == Some(true) {
        // Percentages are positions already: keep them, with the ends at 0 and 100 %.
        stops.push((0.0, stops.iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(Rgba::TRANSPARENT, |s| s.1)));
        stops.push((1.0, stops.iter().max_by(|a, b| a.0.total_cmp(&b.0)).map_or(Rgba::TRANSPARENT, |s| s.1)));
    }
    let numbers = match (percent, blended) {
        (Some(true), _) => Numbers::Relative,
        (_, true) => Numbers::Own,
        (_, false) => Numbers::Apart,
    };
    Ok(Valued { stops, numbers })
}

/// The colour names GDAL knows (its whole list), and the X11 grey levels GMT palettes use
/// (`gray0` to `gray100`).
fn named(s: &str) -> Option<Rgba> {
    let s = s.to_ascii_lowercase();
    if let Some(level) = s.strip_prefix("gray").or_else(|| s.strip_prefix("grey")).filter(|l| !l.is_empty())
        && let Ok(l) = level.parse::<u8>()
        && l <= 100
    {
        let g = (f64::from(l) * 2.55).round() as u8;
        return Some(Rgba::rgb(g, g, g));
    }
    Some(match s.as_str() {
        "white" => Rgba::rgb(255, 255, 255),
        "black" => Rgba::rgb(0, 0, 0),
        "red" => Rgba::rgb(255, 0, 0),
        "green" => Rgba::rgb(0, 255, 0),
        "blue" => Rgba::rgb(0, 0, 255),
        "yellow" => Rgba::rgb(255, 255, 0),
        "magenta" => Rgba::rgb(255, 0, 255),
        "cyan" | "aqua" => Rgba::rgb(0, 255, 255),
        "grey" | "gray" => Rgba::rgb(190, 190, 190),
        "orange" => Rgba::rgb(255, 165, 0),
        "brown" => Rgba::rgb(165, 42, 42),
        "purple" | "violet" => Rgba::rgb(238, 130, 238),
        "indigo" => Rgba::rgb(75, 0, 130),
        _ => return None,
    })
}

// --- GMT colour palette tables -------------------------------------------------------------

/// Whether text reads as a GMT palette: a `z color z color` line, or a `# COLOR_MODEL` comment.
fn looks_like_cpt(text: &str) -> bool {
    for line in text.lines().take(200) {
        let l = line.trim();
        if l.starts_with('#') {
            if l.to_ascii_uppercase().contains("COLOR_MODEL") {
                return true;
            }
            continue;
        }
        if l.is_empty() || matches!(l.chars().next(), Some('B' | 'F' | 'N')) {
            continue;
        }
        // All numbers in fewer than eight columns reads as GDAL's `value R G B`.
        let t: Vec<&str> = l.split(';').next().unwrap_or("").split_whitespace().collect();
        if t.len() < 8 && t.iter().all(|x| x.parse::<f64>().is_ok()) {
            return false;
        }
        return cpt_line(l, false).is_some();
    }
    false
}

/// `z0 color0 z1 color1` lines: a colour is `r/g/b`, `r g b`, `#RRGGBB`, a grey level, a name,
/// `h-s-v`, or `c/m/y/k`. Background, foreground and no-data (`B`, `F`, `N`) lines are skipped. In
/// a file with a `RANGE` or a hinge in its comments the numbers are relative: GMT spreads them over
/// that range, or the data's, on each side of the hinge. In a file marked `CYCLIC` they are the
/// data's, but GMT starts the palette again past its ends. A `COLOR_MODEL` of HSV says how the file's
/// triplets are written; only when it is `hsv` or `+HSV` does GMT also blend by hue, saturation and
/// value, so the file's lines have the stops that takes ([`hsv_between`]).
fn read_cpt(text: &str) -> Result<Valued, String> {
    let (mut hsv, mut by_hue) = (false, false);
    let mut numbers = Numbers::Own;
    let mut stops = Vec::new();
    for (n, line) in text.lines().take(MAX_LINES).enumerate() {
        let l = line.trim();
        if let Some(written) = l.strip_prefix('#') {
            let c = written.to_ascii_uppercase();
            let key = c.trim_start_matches('#').split('=').next().unwrap_or("").trim();
            if matches!(key, "RANGE" | "HINGE" | "SOFT_HINGE" | "HARD_HINGE") {
                numbers = Numbers::Relative;
            } else if numbers == Numbers::Own && written.contains("CYCLIC") {
                numbers = Numbers::Apart;
            }
            if let Some((_, m)) = c.split_once("COLOR_MODEL") {
                hsv = m.contains("HSV");
                let model = written.get(c.len() - m.len()..).unwrap_or("");
                by_hue = model.contains("+HSV") || model.contains("hsv");
                if m.contains("CMYK") {
                    return Err("RustGIS reads RGB and HSV GMT palettes, not CMYK ones".into());
                }
            }
            continue;
        }
        if l.is_empty() || matches!(l.chars().next(), Some('B' | 'F' | 'N')) {
            continue;
        }
        let [(z0, c0), (z1, c1)] = cpt_line(l, hsv).ok_or_else(|| format!("line {}: '{l}' is not a GMT palette line", n + 1))?;
        stops.push((z0, c0));
        if let Some(ends) = by_hue.then(|| cpt_hsv(l, [c0, c1])).flatten() {
            hsv_between(&mut stops, [z0, z1], ends, 0);
        }
        stops.push((z1, c1));
    }
    Ok(Valued { stops, numbers })
}

/// A palette line's columns, and how many of them each colour takes.
fn cpt_columns(line: &str) -> (Vec<&str>, usize) {
    // An annotation (`; label`) and the L/U/B flag after the colours don't matter.
    let t: Vec<&str> = line.split(';').next().unwrap_or("").split_whitespace().collect();
    let width = if t.len() >= 8 && t.iter().take(8).all(|x| x.parse::<f64>().is_ok()) { 3 } else { 1 };
    (t, width)
}

fn cpt_line(line: &str, hsv: bool) -> Option<[(f64, Rgba); 2]> {
    let (t, width) = cpt_columns(line);
    let z0: f64 = t.first()?.parse().ok()?;
    let c0 = cpt_color(t.get(1..1 + width)?, hsv)?;
    let z1: f64 = t.get(1 + width)?.parse().ok()?;
    let c1 = cpt_color(t.get(2 + width..2 + 2 * width)?, hsv)?;
    Some([(z0, c0), (z1, c1)])
}

fn cpt_color(t: &[&str], hsv: bool) -> Option<Rgba> {
    let byte = |x: f64| x.round().clamp(0.0, 255.0) as u8;
    let nums = |parts: &[&str]| parts.iter().map(|p| p.trim().parse::<f64>().ok()).collect::<Option<Vec<f64>>>();
    match t {
        [_, _, _] => from_triplet(&nums(t)?, hsv),
        [c] if c.starts_with('#') => Rgba::from_hex(c),
        [c] if c.contains('/') => {
            let v = nums(&c.split('/').collect::<Vec<_>>())?;
            match v.as_slice() {
                [_, _, _] => from_triplet(&v, hsv),
                [c, m, y, k] => {
                    let ch = |x: f64| byte(255.0 * (1.0 - x / 100.0) * (1.0 - k / 100.0));
                    Some(Rgba::rgb(ch(*c), ch(*m), ch(*y)))
                }
                _ => None,
            }
        }
        // `h-s-v`: a hyphen after the first character.
        [c] if c.get(1..).is_some_and(|r| r.contains('-')) => {
            let (h, sv) = c.split_at(c.get(1..)?.find('-')? + 1);
            let v = nums(&[h, sv.trim_start_matches('-').split('-').next()?, sv.trim_start_matches('-').split('-').nth(1)?])?;
            from_triplet(&v, true)
        }
        [c] => match c.parse::<f64>() {
            Ok(g) => Some(Rgba::rgb(byte(g), byte(g), byte(g))),
            Err(_) => named(c.split('@').next().unwrap_or(c)),
        },
        _ => None,
    }
}

/// The two colours of an HSV palette's line as hue, saturation and value: as written, where a hue may
/// be past a turn, or worked out from `colors` for a name, a hex colour or a grey level.
fn cpt_hsv(line: &str, colors: [Rgba; 2]) -> Option<[[f64; 3]; 2]> {
    let (t, width) = cpt_columns(line);
    let read = |t: &[&str]| -> Option<[f64; 3]> {
        let parts: Vec<&str> = match t {
            [c] if c.contains('/') => c.split('/').collect(),
            [c] => c.split('-').collect(),
            _ => t.to_vec(),
        };
        let v = parts.iter().map(|p| p.trim().parse().ok().filter(|x: &f64| x.is_finite())).collect::<Option<Vec<f64>>>()?;
        <[f64; 3]>::try_from(v).ok()
    };
    let [c0, c1] = colors;
    let mut a = read(t.get(1..1 + width)?).unwrap_or_else(|| to_hsv(c0));
    let mut b = read(t.get(2 + width..2 + 2 * width)?).unwrap_or_else(|| to_hsv(c1));
    // A grey or black has no hue of its own: it takes the other end's, so no other hues come between.
    let hueless = |[_, s, v]: [f64; 3]| s <= 0.0 || v <= 0.0;
    if hueless(a) {
        a[0] = b[0];
    } else if hueless(b) {
        b[0] = a[0];
    }
    Some([a, b])
}

/// The most stops [`hsv_between`] adds to, far more than a ramp keeps.
const MAX_HSV_STOPS: usize = 16 * MAX_RAMP_STOPS;

/// Adds the stops between two HSV colours at `z` that a ramp, which blends red, green and blue, needs
/// to follow their blend to within 2 of 255: at the hues where it turns (every 60 degrees), then half-way.
fn hsv_between(stops: &mut Vec<(f64, Rgba)>, z: [f64; 2], ends: [[f64; 3]; 2], depth: u8) {
    let [[h0, s0, v0], [h1, s1, v1]] = ends;
    let mix = |t: f64| [h0 + (h1 - h0) * t, s0 + (s1 - s0) * t, v0 + (v1 - v0) * t];
    let (Some(a), Some(b)) = (from_triplet(&mix(0.0), true), from_triplet(&mix(1.0), true)) else { return };
    let off = |t: f64| {
        from_triplet(&mix(t), true).is_some_and(|c| {
            let line = a.lerp(b, t);
            [(c.r(), line.r()), (c.g(), line.g()), (c.b(), line.b())].iter().any(|(x, y)| x.abs_diff(*y) > 2)
        })
    };
    if z[0] >= z[1] || depth >= 8 || stops.len() >= MAX_HSV_STOPS || !(1..16).any(|i| off(f64::from(i) / 16.0)) {
        return;
    }
    // The turn nearest the middle, else the middle.
    let turn = (((h0 + h1) / 2.0 / 60.0).round() * 60.0 - h0) / (h1 - h0);
    let t = if turn > 1e-6 && turn < 1.0 - 1e-6 { turn } else { 0.5 };
    let (at, mid) = (z[0] + (z[1] - z[0]) * t, mix(t));
    hsv_between(stops, [z[0], at], [ends[0], mid], depth + 1);
    if let Some(c) = from_triplet(&mid, true) {
        stops.push((at, c));
    }
    hsv_between(stops, [at, z[1]], [mid, ends[1]], depth + 1);
}

/// An `r g b` (0..255) or `h s v` (0..360, 0..1, 0..1) triplet.
fn from_triplet(v: &[f64], hsv: bool) -> Option<Rgba> {
    let [a, b, c] = v else { return None };
    let byte = |x: f64| (x * 255.0).round().clamp(0.0, 255.0) as u8;
    if !hsv {
        return Some(Rgba::rgb(byte(a / 255.0), byte(b / 255.0), byte(c / 255.0)));
    }
    let (h, s, v) = (a.rem_euclid(360.0) / 60.0, s_clamp(*b), s_clamp(*c));
    let x = v * s;
    let m = v - x;
    let f = h - h.floor();
    let (r, g, b) = match h.floor() as u8 {
        0 => (v, m + x * f, m),
        1 => (m + x * (1.0 - f), v, m),
        2 => (m, v, m + x * f),
        3 => (m, m + x * (1.0 - f), v),
        4 => (m + x * f, m, v),
        _ => (v, m, m + x * (1.0 - f)),
    };
    Some(Rgba::rgb(byte(r), byte(g), byte(b)))
}

/// A colour's hue (0..360, 0 for a grey), saturation and value (0..1).
fn to_hsv(c: Rgba) -> [f64; 3] {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|x| f64::from(x) / 255.0);
    let v = r.max(g).max(b);
    let x = v - r.min(g).min(b);
    if x <= 0.0 {
        return [0.0, 0.0, v];
    }
    let sixths = if v == r {
        ((g - b) / x).rem_euclid(6.0)
    } else if v == g {
        (b - r) / x + 2.0
    } else {
        (r - g) / x + 4.0
    };
    [sixths * 60.0, x / v, v]
}

fn s_clamp(x: f64) -> f64 {
    if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hexes(r: &CustomRamp) -> Vec<String> {
        r.stops().iter().map(|s| s.1.hex()).collect()
    }

    fn read(text: &str, file: Option<&str>) -> Result<Vec<CustomRamp>, String> {
        read_ramps(text, file, None, None, None)
    }

    /// A QGIS style file nested past the limit is refused before it is parsed, never a crash.
    #[test]
    fn a_deep_qgis_style_is_refused() {
        let deep = format!("<!DOCTYPE qgis_style><qgis_style>{}{}</qgis_style>", "<a>".repeat(10_000), "</a>".repeat(10_000));
        let refused = read(&deep, Some("deep.xml")).unwrap_err();
        assert!(refused.contains("deep"), "{refused}");
    }

    #[test]
    fn phosphor_qgis_and_gdal_exports() {
        // As Phosphor writes them.
        let xml = r#"<!DOCTYPE qgis_style>
<qgis_style version="2">
  <symbols/>
  <colorramps>
    <colorramp type="gradient" name="Phosphor Frostfire" tags="Phosphor">
      <Option type="Map">
        <Option type="QString" name="color1" value="239,246,255,255"/>
        <Option type="QString" name="color2" value="255,245,218,255"/>
        <Option type="QString" name="discrete" value="0"/>
        <Option type="QString" name="rampType" value="gradient"/>
        <Option type="QString" name="stops" value="0.25;123,92,166,255:0.5;202,116,130,255"/>
      </Option>
    </colorramp>
  </colorramps>
</qgis_style>"#;
        let r = read(xml, Some("Phosphor_Frostfire.xml")).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name(), "Phosphor Frostfire");
        assert_eq!(hexes(&r[0]), ["#EFF6FF", "#7B5CA6", "#CA7482", "#FFF5DA"]);
        assert_eq!(r[0].stops()[1].0, 0.25);

        let txt = "100, 239, 246, 255, 255\n200, 123, 92, 166, 255\n500, 255, 245, 218, 255\nnv, 239, 246, 255, 255\n";
        let r = read(txt, Some("dir/Phosphor_Frostfire.txt")).unwrap();
        assert_eq!(r[0].name(), "Phosphor_Frostfire");
        assert_eq!(hexes(&r[0]), ["#EFF6FF", "#7B5CA6", "#FFF5DA"]);
        assert_eq!(r[0].stops()[1].0, 0.25, "values keep their spacing");
        let r = read("0 red\n1 blue\n", Some("greys.txt")).unwrap();
        assert_eq!(r[0].name(), "greys (custom)", "a built-in scheme's name is kept apart");
        // A name and kind given with the file.
        let r = read_ramps(txt, None, None, Some("Frost"), Some(RampKind::Diverging)).unwrap();
        assert_eq!((r[0].name(), r[0].kind()), ("Frost", RampKind::Diverging));
    }

    #[test]
    fn qgis_variants() {
        // Older <prop> form, a newer colour with its rgb: part, a discrete ramp, a preset
        // ramp and one we don't read.
        let xml = r#"<qgis_style version="2"><colorramps>
  <colorramp type="gradient" name="Old">
    <prop k="color1" v="0,0,0,255"/><prop k="color2" v="255,255,255,255"/>
    <prop k="stops" v="0.5;255,0,0,255,rgb:1,0,0,1;rgb;ccw"/>
  </colorramp>
  <colorramp type="gradient" name="Steps">
    <prop k="color1" v="0,0,0,255"/><prop k="color2" v="255,255,255,255"/><prop k="discrete" v="1"/>
    <prop k="stops" v="0.5;255,0,0,255"/>
  </colorramp>
  <colorramp type="preset" name="Cats">
    <prop k="preset_color_0" v="255,0,0,255"/><prop k="preset_color_1" v="0,255,0,255"/><prop k="preset_color_2" v="0,0,255,255"/>
  </colorramp>
  <colorramp type="colorbrewer" name="Brewer"><prop k="schemeName" v="Blues"/></colorramp>
</colorramps></qgis_style>"#;
        let r = read(xml, None).unwrap();
        assert_eq!(r.iter().map(CustomRamp::name).collect::<Vec<_>>(), ["Old", "Steps", "Cats"]);
        assert_eq!(hexes(&r[0]), ["#000000", "#FF0000", "#FFFFFF"]);
        assert_eq!(
            r[1].stops(),
            [(0.0, Rgba::rgb(0, 0, 0)), (0.5, Rgba::rgb(0, 0, 0)), (0.5, Rgba::rgb(255, 0, 0)), (1.0, Rgba::rgb(255, 0, 0))]
        );
        assert_eq!(r[2].kind(), RampKind::Qualitative);
        assert_eq!(hexes(&r[2]), ["#FF0000", "#00FF00", "#0000FF"]);
        let only = r#"<qgis_style><colorramps><colorramp type="cpt-city" name="X"/></colorramps></qgis_style>"#;
        assert!(read(only, None).unwrap_err().contains("X (cpt-city)"));

        // A raster layer style's colour map.
        let qml = r##"<qgis><pipe><rasterrenderer type="singlebandpseudocolor"><rastershader>
  <colorrampshader colorRampType="INTERPOLATED">
    <colorramp type="gradient" name="[source]"><Option type="Map">
      <Option name="color1" value="0,0,0,255" type="QString"/><Option name="color2" value="255,255,255,255" type="QString"/>
    </Option></colorramp>
    <item value="0" color="#000000" alpha="255" label="0"/><item value="10" color="#ffffff" alpha="255" label="10"/>
  </colorrampshader></rastershader></rasterrenderer></pipe></qgis>"##;
        let r = read(qml, Some("dem.qml")).unwrap();
        assert_eq!(r[0].name(), "dem", "the [source] ramp takes the file's name");
        let items = qml.replace(
            r#"<colorramp type="gradient" name="[source]"><Option type="Map">
      <Option name="color1" value="0,0,0,255" type="QString"/><Option name="color2" value="255,255,255,255" type="QString"/>
    </Option></colorramp>"#,
            "",
        );
        let r = read(&items, Some("dem.qml")).unwrap();
        assert_eq!(hexes(&r[0]), ["#000000", "#FFFFFF"]);
        // Its values aren't kept, whether the colours come from its items or its ramp: a loss to say.
        // A style without a colour map has none.
        let lost = |text: &str| read_ramps_and_loss(text, Some("dem.qml"), None, None, None).unwrap().1;
        assert_eq!([qml, &items, xml].map(lost), [true, true, false]);
        let no_items = qml.replace("<item ", "<other ");
        assert!(!lost(&no_items));
        assert!(read("<qgis_style><colorramps>", None).is_err());
    }

    #[test]
    fn gdal_text() {
        // Spaces, tabs and colons, percentages, names, a QGIS colour map export with labels.
        let r = read("0% blue\n50%\t255:0:0\n100% white\n", None).unwrap();
        assert_eq!(hexes(&r[0]), ["#0000FF", "#FF0000", "#FFFFFF"]);
        assert_eq!(r[0].stops()[1].0, 0.5);
        let r = read("10% blue\n90% white\n", None).unwrap();
        assert_eq!(r[0].stops().len(), 4, "the ends are held to 0 and 100 %");
        let qgis = "# QGIS Generated Color Map Export File\nINTERPOLATION:INTERPOLATED\n10,0,0,0,255,10\n30,255,255,255,255,30\n";
        assert_eq!(hexes(&read(qgis, Some("map.txt")).unwrap()[0]), ["#000000", "#FFFFFF"]);
        // Unsorted values are sorted.
        let r = read("5 255 255 255\n-5 0 0 0\n", None).unwrap();
        assert_eq!(hexes(&r[0]), ["#000000", "#FFFFFF"]);
        assert!(read("10% blue\n20 red\n", None).unwrap_err().contains("mixes"));
        assert!(read("hello world\n", Some("x.txt")).is_err());
        assert!(read("nv 0 0 0\n", Some("x.txt")).is_err(), "no colours");
        assert!(read("0 nothing\n", Some("x.txt")).is_err());
    }

    #[test]
    fn gmt_cpt() {
        let cpt = "# a palette\n# COLOR_MODEL = RGB\n-10 0/0/255 0 255/255/255\n0 255 255 255 10 255 0 0 ; hot\nB black\nF white\nN 128\n";
        assert_eq!(RampFormat::detect(None, cpt), RampFormat::Cpt);
        let r = read(cpt, Some("relief.cpt")).unwrap();
        assert_eq!(r[0].name(), "relief");
        assert_eq!(hexes(&r[0]), ["#0000FF", "#FFFFFF", "#FF0000"]);
        assert_eq!(r[0].stops()[1].0, 0.5);
        // Hard edges, hex, grey levels, names and HSV.
        let r = read("0 #000000 1 #000000\n1 255 2 white\n2 gray80 3 grey100\n", Some("a.cpt")).unwrap();
        assert_eq!(r[0].stops().len(), 6);
        assert_eq!(r[0].stops()[4].1, Rgba::rgb(204, 204, 204), "GMT's X11 grey levels, as in its globe palette");
        assert!(read("0 gray101 1 white\n", Some("a.cpt")).is_err());
        let r = read("# COLOR_MODEL = HSV\n0 0-1-1 1 120-1-1\n1 240 1 1 2 0 0 1\n", Some("h.cpt")).unwrap();
        assert_eq!(hexes(&r[0]), ["#FF0000", "#00FF00", "#0000FF", "#FFFFFF"], "written as HSV, blended as RGB");
        let r = read("0 0/0/0/100 1 0/0/0/0\n", Some("k.cpt")).unwrap();
        assert_eq!(hexes(&r[0]), ["#000000", "#FFFFFF"]);
        assert!(read("# COLOR_MODEL = CMYK\n0 0/0/0/0 1 0/0/0/0\n", Some("k.cpt")).is_err());
        assert!(read("0 0/0/0\n", Some("k.cpt")).is_err());
        // Many segments are resampled down to the most stops a ramp keeps.
        let many: String = (0..400).map(|i| format!("{i} {} {} {}/0/0\n", i % 256, i + 1, (i + 1) % 256)).collect();
        assert_eq!(read(&many, Some("m.cpt")).unwrap()[0].stops().len(), MAX_RAMP_STOPS);
    }

    /// A GDAL or GMT file's values stay beside the positions, in its own units, through the ramp
    /// file and a change of kind (#4002); numbers that aren't the data's are not kept.
    #[test]
    fn gdal_and_gmt_ramps_keep_their_values() {
        let gdal = &read("756 201 199 160\n0 78 122 82\n2700 250 248 242\n", Some("relief.txt")).unwrap()[0];
        assert_eq!(gdal.values(), [0.0, 756.0, 2700.0]);
        assert_eq!(gdal.stops()[1], (0.28, Rgba::rgb(201, 199, 160)));
        let text = serde_json::to_string(gdal).unwrap();
        assert!(text.contains(r##"{"pos":0.28,"color":"#C9C7A0","value":756.0}"##), "{text}");
        assert_eq!(&read(&text, Some("relief.rgisramp")).unwrap()[0], gdal);
        assert_eq!(&read(&format!(r#"{{"format": 2, "requires": ["ramp-values"], "ramps": [{text}]}}"#), None).unwrap()[0], gdal);
        let kind = read_ramps("0 red\n9 blue", Some("a.txt"), None, None, Some(RampKind::Diverging)).unwrap();
        assert_eq!((kind[0].kind(), kind[0].values()), (RampKind::Diverging, &[0.0, 9.0][..]));
        // Evenly spaced, the stops are still written with their values.
        assert_eq!(serde_json::from_str::<CustomRamp>(&serde_json::to_string(&kind[0]).unwrap()).unwrap(), kind[0]);
        let gmt = &read("0 10/20/30 200 10/20/30\n200 40/50/60 1500 40/50/60\n", Some("steps.cpt")).unwrap()[0];
        assert_eq!(gmt.values(), [0.0, 200.0, 200.0, 1500.0]);

        let many: String = (0..300).map(|i| format!("{i} {} 0 0\n", i % 256)).collect();
        // Values of the data that it can't keep are a loss to say; numbers of another kind aren't.
        for (none, file, loss) in [
            ("0% 0 0 0\n100% 255 255 255\n", "percent.txt", false),
            ("5 1 2 3\n", "one.txt", true),
            ("5 1 1 1\n5 2 2 2\n", "one-value.txt", true),
            (&many, "resampled.txt", true),
            ("#\tRANGE = -8000/8000\n-1 0/0/0 1 9/9/9\n", "range.cpt", false),
            ("INTERPOLATION:DISCRETE\n100,255,0,0,255,a\n200,0,255,0,255,b\n", "discrete.txt", true),
            ("INTERPOLATION:EXACT\n100,255,0,0,255,a\n200,0,255,0,255,b\n", "exact.txt", true),
            ("100 1 1 1\n200 2 2 2\ninf 3 3 3\n", "endless.txt", true),
            ("# HARD_HINGE\n-1 0/0/0 1 9/9/9\n", "hinge.cpt", false),
            // GMT starts it again past its ends, where a raster's stops hold the end colours.
            ("# CYCLIC\n0 red 180 blue\n180 blue 360 red\n", "cyclic.cpt", true),
            ("# CYCLIC\n# RANGE = 0/360\n0 red 1 blue\n", "cyclic-range.cpt", false),
            ("# RANGE = 0/360\n# CYCLIC\n0 red 1 blue\n", "range-cyclic.cpt", false),
        ] {
            let (ramps, lost) = read_ramps_and_loss(none, Some(file), None, None, None).unwrap();
            assert_eq!((ramps[0].values(), lost), (&[0.0; 0][..], loss), "{file}");
        }
        for (clean, file) in [("0 1 1 1\n9 2 2 2\n", "a.txt"), ("0 0/0/0 9 9/9/9\n", "a.cpt"), (&text, "relief.rgisramp")] {
            assert!(!read_ramps_and_loss(clean, Some(file), None, None, None).unwrap().1, "{file}");
        }
        let qgis = "# QGIS Generated Color Map Export File\nINTERPOLATION:INTERPOLATED\n100,255,0,0,255,a\n200,0,255,0,255,b\n";
        assert_eq!(read(qgis, Some("qgis.txt")).unwrap()[0].values(), [100.0, 200.0]);
        // Words in a comment that aren't GMT's own keys change nothing.
        for comment in ["Range of hills = high", "a cyclic palette"] {
            assert_eq!(read(&format!("# {comment}\n0 0/0/0 9 9/9/9\n"), Some("a.cpt")).unwrap()[0].values(), [0.0, 9.0], "{comment}");
        }
        for bad in [
            r##"{"name": "some", "stops": [{"pos": 0, "color": "#000000", "value": 1}, "#ffffff"]}"##,
            r##"{"name": "down", "stops": [{"pos": 0, "color": "#000000", "value": 2}, {"pos": 1, "color": "#ffffff", "value": 1}]}"##,
        ] {
            assert!(read(bad, None).is_err(), "{bad}");
        }
    }

    /// GMT blends a palette of the `hsv` model by hue, so a line from magenta to red goes through blue
    /// and green: the ramp has the stops for it, at their own values. Lines of one colour stay
    /// hard-edged.
    #[test]
    fn an_hsv_palette_is_blended_by_hue() {
        let ramp = |text: &str| read(&format!("# COLOR_MODEL = hsv\n{text}"), Some("h.cpt")).unwrap().remove(0);
        let rainbow = ramp("0 300-1-1 1500 0-1-1\n");
        assert_eq!(hexes(&rainbow), ["#FF00FF", "#0000FF", "#00FFFF", "#00FF00", "#FFFF00", "#FF0000"]);
        assert_eq!(rainbow.values(), [0.0, 300.0, 600.0, 900.0, 1200.0, 1500.0]);
        assert_eq!(hexes(&ramp("0 300/1/1 1500 0/1/1\n")), hexes(&rainbow));
        // Saturation and value change with the hue: still GMT's colour all along, within a rounding.
        let (from, to) = ([210.0, 0.2, 0.9], [20.0, 1.0, 0.3]);
        let mixed = ramp("0 210-0.2-0.9 1 20-1-0.3\n");
        for i in 0..=200 {
            let t = f64::from(i) / 200.0;
            let hsv: Vec<f64> = from.iter().zip(to).map(|(a, b)| a + (b - a) * t).collect();
            let (want, got) = (from_triplet(&hsv, true).unwrap(), sample(mixed.stops(), t));
            assert!(
                want.r().abs_diff(got.r()).max(want.g().abs_diff(got.g())).max(want.b().abs_diff(got.b())) <= 4,
                "{t}: {want:?} {got:?}"
            );
        }
        assert_eq!(ramp("0 120-1-1 200 120-1-1\n200 240-1-1 500 240-1-1\n").values(), [0.0, 200.0, 200.0, 500.0]);
        assert_eq!(hexes(&ramp("0 0-1-1 1 0-0-1\n")), ["#FF0000", "#FFFFFF"], "one hue needs no more");
        // Without the model, RGB blends it, and a hostile hue only ends the splitting.
        assert_eq!(read("0 300-1-1 1500 0-1-1\n", Some("h.cpt")).unwrap()[0].stops().len(), 2);
        for hue in ["1e300", "-1e9", "nan", "inf"] {
            let _ = read(&format!("# COLOR_MODEL = hsv\n{}", format!("0 0/1/1 1 {hue}/1/1\n").repeat(5000)), Some("h.cpt"));
        }
    }

    /// `HSV` alone says how the colours are written, and GMT blends them in RGB; `hsv` and `+HSV` blend
    /// them by hue as well, however each is written.
    #[test]
    fn only_some_hsv_palettes_are_blended_by_hue() {
        let ramp = |model: &str, line: &str| read(&format!("{model}\n{line}\n"), Some("h.cpt")).unwrap().remove(0);
        let rainbow = ["#FF00FF", "#0000FF", "#00FFFF", "#00FF00", "#FFFF00", "#FF0000"];
        for model in ["# COLOR_MODEL = hsv", "#COLOR_MODEL=hsv", "# COLOR_MODEL = +HSV"] {
            // By name is how GMT's own rainbow.cpt has it.
            for line in
                ["0 magenta 1 red", "0 300-1-1 1 0-1-1", "0 #FF00FF 1 #FF0000", "0 magenta 1 0-1-1", "0 300-1-1 1 red", "0 300 1 1 1 0 1 1"]
            {
                assert_eq!(hexes(&ramp(model, line)), rainbow, "{model} {line}");
            }
        }
        for model in ["# COLOR_MODEL = HSV", "# COLOR_MODEL = RGB", "# the hsv of a comment"] {
            for line in ["0 magenta 1 red", "0 300-1-1 1 0-1-1"] {
                assert_eq!(hexes(&ramp(model, line)), ["#FF00FF", "#FF0000"], "{model} {line}");
            }
        }
        assert_eq!(hexes(&ramp("# COLOR_MODEL = HSV", "0 0-1-1 1 240-1-1")), ["#FF0000", "#0000FF"]);
        // A hue past a turn is kept as written, and a grey or white has none to go through.
        assert_eq!(hexes(&ramp("# COLOR_MODEL = hsv", "0 0-1-1 1 360-1-1")).len(), 7, "once around");
        for white in ["white", "#FFFFFF", "255", "gray100"] {
            assert_eq!(hexes(&ramp("# COLOR_MODEL = hsv", &format!("0 blue 1 {white}"))), ["#0000FF", "#FFFFFF"], "{white}");
        }
        for c in ["#000000", "#808080", "#FF0000", "#00FF00", "#0000FF", "#FF0080", "#123456", "#C9C7A0", "#4E7A52", "#F05A28"] {
            let c = Rgba::from_hex(c).unwrap();
            assert_eq!(from_triplet(&to_hsv(c), true), Some(c));
        }
    }

    /// A raster's stops at a ramp's own values: blended, or stepped where the colours change at
    /// once; what stops can't hold is refused, never approximated.
    #[test]
    fn stops_from_a_ramps_values() {
        use crate::raster::RasterStops;
        let stops = |text: &str, file: &str| RasterStops::from_ramp(&read(text, Some(file)).unwrap()[0]);
        let (a, b, c) = (Rgba::rgb(1, 1, 1), Rgba::rgb(2, 2, 2), Rgba::rgb(3, 3, 3));
        assert_eq!(stops("0 1 1 1\n756 2 2 2\n", "a.txt"), RasterStops::new(vec![(0.0, a), (756.0, b)], false));
        let steps = "0 1/1/1 200 1/1/1\n200 2/2/2 500 2/2/2\n500 3/3/3 900 3/3/3\n";
        assert_eq!(stops(steps, "a.cpt"), RasterStops::new(vec![(0.0, a), (200.0, b), (500.0, c)], true));
        // A colour that only starts at the last value is kept.
        assert_eq!(stops("0 1 1 1\n200 1 1 1\n200 2 2 2\n", "a.txt"), RasterStops::new(vec![(0.0, a), (200.0, b)], true));
        let many: String = (0..65).map(|i| format!("{i} {i} 0 0\n")).collect();
        for (bad, why) in [
            ("0 1 1 1\n200 2 2 2\n200 3 3 3\n900 3 3 3\n", "blends"),
            ("0 1 1 1\n0 2 2 2\n900 2 2 2\n", "first value"),
            (&many, "not 65"),
            ("0 1 1 1 0\n9 2 2 2 255\n", "opaque"),
            // One that is never drawn, between two others at its value.
            ("0 1 1 1\n5 1 1 1\n5 3 3 3 0\n5 2 2 2\n9 2 2 2\n", "opaque"),
            ("0% 1 1 1\n100% 2 2 2\n", "no values of its own"),
        ] {
            let refused = stops(bad, "mine.txt").unwrap_err();
            assert!(refused.contains(why) && refused.contains("'mine'"), "{refused}");
        }
    }

    #[test]
    fn json_and_detection() {
        let one = r##"{"name": "A", "stops": ["#000000", "#ffffff"]}"##;
        assert_eq!(read(one, None).unwrap()[0].name(), "A");
        assert_eq!(read(&format!("[{one},{one}]"), None).unwrap().len(), 2);
        assert!(read("[]", None).is_err());
        assert!(read(&format!("[{}]", vec![one; MAX_RAMPS + 1].join(",")), None).is_err());
        assert_eq!(RampFormat::detect(Some("x.txt"), "0 0/0/0 1 0/0/0"), RampFormat::Gdal, "the extension wins");
        assert_eq!(RampFormat::detect(None, "0 0 0 0\n1 255 255 255"), RampFormat::Gdal);
        assert_eq!(RampFormat::detect(None, "0 0 0 0 1 255 255 255"), RampFormat::Cpt);
        assert_eq!(RampFormat::from_name("QGIS"), Some(RampFormat::Qgis));
        // A single colour makes a flat ramp; junk never panics.
        assert_eq!(read("0 red\n", Some("x.txt")).unwrap()[0].stops().len(), 2);
        for junk in ["", "\u{feff}", "<", "{", "0", "0 #", "0 1-", "0 -1-1-1 1 -", "1e400 red", "0 0/0/0/0/0 1 0/0/0"] {
            for f in [None, Some("x.cpt"), Some("x.txt"), Some("x.xml")] {
                let _ = read(junk, f);
            }
        }
    }
}
