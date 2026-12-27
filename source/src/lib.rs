wit_bindgen::generate!({
    path: "wit",
    world: "command-dialog-plugin",
});

use crate::craft::plugin::commands;
use crate::craft::plugin::types::{FieldFailure, PluginError};
use crate::exports::craft::plugin::dialog_provider::Guest as DialogGuest;
use crate::exports::craft::plugin::entry::Guest;
use serde_json::{json, Value};

struct Plugin;

export!(Plugin);

impl Guest for Plugin {
    fn execute(entry: String, params: String) -> Result<String, PluginError> {
        if entry != "fermer" {
            return Err(invalid("", "Entrée inconnue."));
        }
        let params: Value =
            serde_json::from_str(&params).map_err(|_| invalid("", "Paramètres illisibles."))?;
        Ok(fermer(&params)?.to_string())
    }
}

impl DialogGuest for Plugin {
    fn update_fields(entry: String, _values: String) -> Result<String, PluginError> {
        if entry != "fermer" {
            return Ok("{}".to_string());
        }
        Ok(json!({
            "axe": {
                "hint": "Dessine une moitié. Sélectionne le trait d'axe, ou prends la verticale ou l'horizontale du croquis. L'outil copie l'autre côté, enlève l'axe et réunit les traits alignés."
            }
        })
        .to_string())
    }
}

fn fermer(params: &Value) -> Result<Value, PluginError> {
    if preview() {
        return Ok(json!({
            "message": "Exécute l'outil. L'aperçu ne modifie pas l'esquisse."
        }));
    }
    let mode = params
        .get("axe")
        .and_then(Value::as_str)
        .unwrap_or("selection");
    if !matches!(mode, "selection" | "x" | "y") {
        return Err(invalid("axe", "Choisis le trait sélectionné, la verticale ou l'horizontale."));
    }

    let selection = run("selection.get", json!({ "detail": true }))?;
    let (sketch, axis_line) = locate(mode, &selection)?;
    let _ = run("sketch.edit", json!({ "sketch": sketch }));

    let before = run("sketch.inspect", json!({ "sketch": sketch }))?;
    let entities = curves_to_mirror(&before, axis_line.as_deref());
    if entities.is_empty() {
        return Err(invalid(
            "",
            "Rien à copier. Dessine le demi-contour à côté de l'axe.",
        ));
    }

    let line = match axis_line.as_deref() {
        Some(id) => Value::String(id.to_string()),
        None => Value::String(mode.to_string()),
    };
    let mirrored = run(
        "sketch.mirror",
        json!({ "sketch": sketch, "entities": entities, "line": line }),
    )?;
    let axis_curve = axis_curve_id(axis_line.as_deref(), &mirrored);
    if let Some(id) = axis_curve {
        let _ = run(
            "sketch.delete",
            json!({ "sketch": sketch, "entities": [id] }),
        );
    }

    let merged = merge_across(&sketch)?;
    let removed_points = drop_interior_points(&sketch)?;
    let after = run("sketch.inspect", json!({ "sketch": sketch }))?;
    let profiles = after
        .get("profiles")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let mut message = format!(
        "Symétrie fermée. Traits réunis : {merged}. Points du milieu enlevés : {removed_points}. Profils : {profiles}."
    );
    if profiles == 0 {
        message.push_str(" Le contour ne ferme pas : un côté ne touche pas l'axe.");
    } else if profiles > 1 {
        message.push_str(" Il reste plusieurs contours. Un trait coupe encore la forme.");
    }
    Ok(json!({
        "merged": merged,
        "profiles": profiles,
        "message": message
    }))
}

fn locate(mode: &str, selection: &Value) -> Result<(Value, Option<String>), PluginError> {
    if mode == "selection" {
        let (sketch, id) = selected_line(selection).ok_or_else(|| {
            invalid(
                "axe",
                "Sélectionne un seul trait : l'axe. Ou choisis Verticale ou Horizontale.",
            )
        })?;
        return Ok((sketch, Some(id)));
    }
    let doc = run(
        "document.inspect",
        json!({ "bodies": false, "timeline": false, "sketch_counts": true }),
    )?;
    let sketch = doc.get("active_sketch").cloned().filter(|value| !value.is_null()).ok_or_else(|| {
        invalid("", "Entre dans l'esquisse du demi-contour, puis relance.")
    })?;
    Ok((sketch, None))
}

fn selected_line(selection: &Value) -> Option<(Value, String)> {
    let items = selection.get("items")?.as_array()?;
    let mut found: Vec<(Value, String)> = Vec::new();
    for item in items {
        let kind = item
            .get("kind")
            .or_else(|| item.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if kind != "sketch_curve" {
            continue;
        }
        let id = item.get("id").and_then(Value::as_str)?.to_string();
        let sketch = item.get("sketch").cloned().unwrap_or(Value::Null);
        found.push((sketch, id));
    }
    if found.len() != 1 {
        return None;
    }
    found.into_iter().next()
}

fn curves_to_mirror(sketch: &Value, axis: Option<&str>) -> Vec<String> {
    sketch
        .get("curves")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|curve| curve.get("construction").and_then(Value::as_bool) != Some(true))
        .filter_map(|curve| curve.get("id").and_then(Value::as_str))
        .filter(|id| axis != Some(*id))
        .map(str::to_string)
        .collect()
}

fn axis_curve_id(axis_line: Option<&str>, mirrored: &Value) -> Option<String> {
    if let Some(id) = axis_line {
        return Some(id.to_string());
    }
    let created = string_list(mirrored.get("created")?.get("curves")?);
    let copies = string_list(mirrored.get("curves")?);
    created.into_iter().find(|id| !copies.contains(id))
}

fn merge_across(sketch: &Value) -> Result<u32, PluginError> {
    let mut merged = 0u32;
    let mut skipped: Vec<(String, String)> = Vec::new();
    for _ in 0..128 {
        let inspected = run("sketch.inspect", json!({ "sketch": sketch }))?;
        let Some((left, right)) = next_pair(&inspected, &skipped) else {
            break;
        };
        match run(
            "sketch.merge_lines",
            json!({ "sketch": sketch, "curves": [left.clone(), right.clone()] }),
        ) {
            Ok(_) => merged += 1,
            Err(_) => skipped.push((left, right)),
        }
    }
    Ok(merged)
}

fn next_pair(sketch: &Value, skipped: &[(String, String)]) -> Option<(String, String)> {
    let lines = line_records(sketch);
    for i in 0..lines.len() {
        for j in (i + 1)..lines.len() {
            let a = &lines[i];
            let b = &lines[j];
            let key = pair_key(&a.id, &b.id);
            if skipped.iter().any(|(l, r)| pair_key(l, r) == key) {
                continue;
            }
            if collinear_joint(a, b) {
                return Some((a.id.clone(), b.id.clone()));
            }
        }
    }
    None
}

struct LineRec {
    id: String,
    start_id: String,
    end_id: String,
    start: (f64, f64),
    end: (f64, f64),
}

fn line_records(sketch: &Value) -> Vec<LineRec> {
    let Some(curves) = sketch.get("curves").and_then(Value::as_array) else {
        return Vec::new();
    };
    curves
        .iter()
        .filter(|curve| curve.get("type").and_then(Value::as_str) == Some("line"))
        .filter(|curve| curve.get("construction").and_then(Value::as_bool) != Some(true))
        .filter_map(|curve| {
            Some(LineRec {
                id: curve.get("id")?.as_str()?.to_string(),
                start_id: curve.get("start")?.as_str()?.to_string(),
                end_id: curve.get("end")?.as_str()?.to_string(),
                start: pair(curve.get("start_at")?)?,
                end: pair(curve.get("end_at")?)?,
            })
        })
        .collect()
}

fn collinear_joint(a: &LineRec, b: &LineRec) -> bool {
    let shared = if a.start_id == b.start_id || a.start_id == b.end_id {
        Some((a.start, other_end(b, &a.start_id)))
    } else if a.end_id == b.start_id || a.end_id == b.end_id {
        Some((a.end, other_end(b, &a.end_id)))
    } else {
        None
    };
    let Some((origin, far_b)) = shared else {
        return false;
    };
    let far_a = if (a.start.0 - origin.0).abs() < 1e-9 && (a.start.1 - origin.1).abs() < 1e-9 {
        a.end
    } else {
        a.start
    };
    let v1 = (far_a.0 - origin.0, far_a.1 - origin.1);
    let v2 = (far_b.0 - origin.0, far_b.1 - origin.1);
    let cross = (v1.0 * v2.1 - v1.1 * v2.0).abs();
    let dot = v1.0 * v2.0 + v1.1 * v2.1;
    let scale = (v1.0 * v1.0 + v1.1 * v1.1).sqrt() * (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
    scale > 1e-8 && cross <= 1e-4 * scale && dot < 0.0
}

fn other_end(line: &LineRec, shared: &str) -> (f64, f64) {
    if line.start_id == shared {
        line.end
    } else {
        line.start
    }
}

fn drop_interior_points(sketch: &Value) -> Result<u32, PluginError> {
    let inspected = run("sketch.inspect", json!({ "sketch": sketch }))?;
    let mut used = Vec::new();
    if let Some(curves) = inspected.get("curves").and_then(Value::as_array) {
        for curve in curves {
            for key in ["start", "end", "center", "through"] {
                if let Some(id) = curve.get(key).and_then(Value::as_str) {
                    used.push(id.to_string());
                }
            }
        }
    }
    let Some(points) = inspected.get("points").and_then(Value::as_array) else {
        return Ok(0);
    };
    let mut remove = Vec::new();
    if let Some(constraints) = inspected.get("constraints").and_then(Value::as_array) {
        for constraint in constraints {
            if constraint.get("type").and_then(Value::as_str) != Some("point_on_curve") {
                continue;
            }
            let Some(index) = constraint.get("p").and_then(Value::as_u64) else {
                continue;
            };
            let Some(point) = points.get(index as usize) else {
                continue;
            };
            let Some(id) = point.get("id").and_then(Value::as_str) else {
                continue;
            };
            if id != "origin" && point.get("link").is_none_or(Value::is_null) && !used.iter().any(|item| item == id) {
                remove.push(id.to_string());
            }
        }
    }
    remove.sort();
    remove.dedup();
    if remove.is_empty() {
        return Ok(0);
    }
    let count = remove.len() as u32;
    let _ = run(
        "sketch.delete",
        json!({ "sketch": sketch, "entities": remove }),
    );
    Ok(count)
}

fn preview() -> bool {
    run("plugin.preview", json!({}))
        .ok()
        .and_then(|value| value.get("preview").and_then(Value::as_bool))
        .unwrap_or(false)
}

fn pair(value: &Value) -> Option<(f64, f64)> {
    let array = value.as_array()?;
    Some((array.first()?.as_f64()?, array.get(1)?.as_f64()?))
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn pair_key(a: &str, b: &str) -> String {
    if a < b {
        format!("{a}|{b}")
    } else {
        format!("{b}|{a}")
    }
}

fn run(command: &str, args: Value) -> Result<Value, PluginError> {
    let raw = commands::run(command, &args.to_string())?;
    serde_json::from_str(&raw).map_err(|_| invalid(command, "Réponse illisible."))
}

fn invalid(field: &str, reason: &str) -> PluginError {
    PluginError::InvalidInput(FieldFailure {
        field: field.to_string(),
        reason: reason.to_string(),
    })
}
