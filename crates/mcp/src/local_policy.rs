//! Explicit admission policy for the built-in desktop HTTP endpoint.
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Read,
    Edit,
}

pub const COMMANDS: &[(&str, Permission, &[&str])] = &[
    ("view.get", Permission::Read, &[]),
    ("query.metrics", Permission::Read, &["handle"]),
    ("query.solid", Permission::Read, &["handle"]),
    ("properties", Permission::Read, &["handles", "handle"]),
    ("point", Permission::Edit, &["at", "points"]),
    ("line", Permission::Edit, &["points"]),
    ("circle", Permission::Edit, &["center", "radius"]),
    ("solid.box", Permission::Edit, &["origin", "size"]),
    ("solid.cylinder", Permission::Edit, &["center", "radius", "height", "axis", "axis_endpoint"]),
    ("solid.sphere", Permission::Edit, &["center", "radius"]),
    ("solid.union", Permission::Edit, &["target", "tool"]),
    ("solid.intersect", Permission::Edit, &["target", "tool"]),
    ("solid.subtract", Permission::Edit, &["target", "tool"]),
    ("gradient", Permission::Edit, &["points", "handles", "name", "color1", "color2", "angle", "centered"]),
    ("texttofront", Permission::Edit, &["objects"]),
    ("mledit", Permission::Edit, &["tool", "first", "p1", "second", "p2", "handle", "point"]),
    ("view", Permission::Edit, &["option", "name", "p1", "p2", "layerSnapshot"]),
];

pub fn allowed(edit: bool, command: &str) -> bool {
    COMMANDS.iter().any(|(id, permission, _)| *id == command && (edit || *permission == Permission::Read))
}

pub fn validate(edit: bool, command: &str, params: &Value) -> Result<(), &'static str> {
    let Some((_, _, keys)) = COMMANDS.iter().find(|(id, _, _)| *id == command).filter(|_| allowed(edit, command)) else {
        return Err("Command is outside the desktop MCP permission policy");
    };
    if !params.is_null() && !params.as_object().is_some_and(|o| o.keys().all(|key| keys.contains(&key.as_str()))) {
        return Err("Parameters outside the command policy");
    }
    if command == "view" {
        match params.get("option").and_then(Value::as_str) {
            Some("delete")
                if params
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| !name.trim().is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | ' '))) => {}
            Some("save" | "restore" | "list" | "window") => {}
            _ => return Err("Use save, restore, list, window, or delete with a single literal view name"),
        }
    }
    // Typed field validation and geometry checks remain in the registered engine command.
    Ok(())
}
