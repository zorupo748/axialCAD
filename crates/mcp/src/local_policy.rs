//! Reviewed command-pack admission policy for desktop MCP.
use std::collections::HashSet;
use std::sync::OnceLock;

use serde_json::{Value, json};

pub const PACKS: &[(&str, &str)] = &[
    ("pack_draw", "draw"),
    ("pack_modify", "modify"),
    ("pack_solid", "solid"),
    ("pack_dimension", "dimension"),
    ("pack_layers", "layers"),
    ("pack_view", "view"),
    ("pack_workspace", "workspace"),
    ("pack_inspect", "inspect"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Read,
    Edit,
    Destructive,
}

pub struct CommandRule {
    pub command: String,
    pub pack: String,
    pub params: Vec<String>,
    pub required: Vec<Vec<String>>,
    pub permission: Permission,
}

static RULES: OnceLock<Result<Vec<CommandRule>, String>> = OnceLock::new();

fn load_rules() -> Result<Vec<CommandRule>, String> {
    let rows = serde_json::from_str::<Value>(include_str!("command_policy.json")).map_err(|_| "Desktop MCP policy data is invalid.")?;
    let rows = rows.as_array().ok_or("Desktop MCP policy data is invalid.")?;
    let mut ids = HashSet::with_capacity(rows.len());
    let mut rules = Vec::with_capacity(rows.len());
    for row in rows {
        let command = row["command"].as_str().ok_or("Desktop MCP policy data is invalid.")?;
        let pack = row["pack"].as_str().ok_or("Desktop MCP policy data is invalid.")?;
        let params = row["params"]
            .as_array()
            .and_then(|values| values.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .ok_or("Desktop MCP policy data is invalid.")?;
        let required = row["required"]
            .as_array()
            .and_then(|alternatives| {
                alternatives.iter().map(|set| set.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>()).collect::<Option<Vec<_>>>()
            })
            .ok_or("Desktop MCP policy data is invalid.")?;
        let parameter_names = params.iter().copied().collect::<HashSet<_>>();
        let permission = match row["access"].as_str() {
            Some("read") => Permission::Read,
            Some("edit") => Permission::Edit,
            Some("destructive") => Permission::Destructive,
            _ => return Err("Desktop MCP policy data is invalid.".into()),
        };
        if !ids.insert(command)
            || !PACKS.iter().any(|(_, id)| *id == pack)
            || params.iter().any(|key| key.is_empty())
            || required.iter().flatten().any(|key| !parameter_names.contains(key))
            || cadcraft_engine::find_command(command).is_none()
        {
            return Err("Desktop MCP policy data is invalid.".into());
        }
        rules.push(CommandRule {
            command: command.to_owned(),
            pack: pack.to_owned(),
            params: params.into_iter().map(str::to_owned).collect(),
            required: required.into_iter().map(|set| set.into_iter().map(str::to_owned).collect()).collect(),
            permission,
        });
    }
    Ok(rules)
}

pub fn command_rules() -> Result<&'static [CommandRule], &'static str> {
    RULES.get_or_init(load_rules).as_ref().map(Vec::as_slice).map_err(|_| "Desktop MCP policy data is invalid.")
}

pub fn permission(command: &str) -> Option<Permission> {
    command_rules().ok()?.iter().find(|rule| rule.command == command).map(|rule| rule.permission)
}

pub fn allowed(edit: bool, command: &str) -> bool {
    allowed_with(edit, false, command)
}

pub fn allowed_with(edit: bool, destructive: bool, command: &str) -> bool {
    if command == "export.stl" {
        return false;
    }
    match permission(command) {
        Some(Permission::Read) => true,
        Some(Permission::Edit) => edit,
        Some(Permission::Destructive) => edit && destructive,
        None => false,
    }
}

pub fn validate(edit: bool, command: &str, params: &Value) -> Result<(), &'static str> {
    validate_with(edit, false, command, params)
}

pub fn validate_with(edit: bool, destructive: bool, command: &str, params: &Value) -> Result<(), &'static str> {
    let rule = command_rules()
        .map_err(|_| "Desktop MCP policy data is invalid.")?
        .iter()
        .find(|rule| rule.command == command && allowed_with(edit, destructive, command))
        .ok_or("Command is outside the desktop MCP permission policy")?;
    let empty = serde_json::Map::new();
    let Some(object) = params.as_object().or_else(|| params.is_null().then_some(&empty)) else {
        return Err("Command parameters must be an object");
    };
    if object.keys().any(|key| !rule.params.contains(key)) {
        return Err("Parameters outside the command policy");
    }
    if !rule.required.is_empty()
        && !rule.required.iter().any(|alternative| alternative.iter().all(|key| object.get(key).is_some_and(|value| !value.is_null())))
    {
        return Err("Command parameters do not satisfy any documented required-field alternative");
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
    Ok(())
}

pub fn catalog(pack: Option<&str>, edit: bool, destructive: bool) -> Result<Value, &'static str> {
    let commands = command_rules()?
        .iter()
        .filter(|rule| pack.is_none_or(|pack| rule.pack == pack) && allowed_with(edit, destructive, &rule.command))
        .map(|rule| {
            let access = match rule.permission {
                Permission::Read => "read",
                Permission::Edit => "edit",
                Permission::Destructive => "destructive",
            };
            json!({
                "command":rule.command,
                "parameters":rule.params,
                "required":rule.required,
                "access":access
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"commands":commands}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_the_reviewed_eight_pack_catalog() {
        let rules = command_rules().unwrap();
        assert_eq!(rules.len(), 416);
        for (_, pack) in PACKS {
            assert!(rules.iter().any(|rule| rule.pack == *pack));
        }
    }

    #[test]
    fn no_policy_command_accepts_a_file_path() {
        // Security: the desktop MCP policy must not expose commands that take
        // arbitrary file paths (stlout/export.stl included). STL export goes
        // through the dedicated confined export_stl tool instead.
        let rules = command_rules().unwrap();
        assert!(rules.iter().all(|rule| !rule.params.iter().any(|p| p == "path")));
        assert!(!allowed_with(true, true, "stlout"));
        assert!(!allowed_with(true, true, "export.stl"));
    }

    #[test]
    fn explicit_access_levels_gate_mutations_and_deletes() {
        assert!(allowed_with(false, false, "query.metrics"));
        assert!(!allowed_with(false, false, "solid.sphere"));
        assert!(allowed_with(true, false, "solid.sphere"));
        assert!(!allowed_with(true, false, "erase"));
        assert!(allowed_with(true, true, "erase"));
        assert!(!allowed_with(true, true, "unknown.command"));
        assert!(!allowed_with(true, true, "export.stl"));
    }

    #[test]
    fn validates_command_specific_contracts_not_parameter_names() {
        assert!(validate_with(true, false, "texttofront", &json!({"objects":"all"})).is_ok());
        assert!(validate_with(true, false, "mledit", &json!({"tool":"av","handle":"10A","p1":[0,0],"p2":[1,1]})).is_ok());
        assert!(validate_with(true, true, "view", &json!({"option":"delete","name":"QA_VIEW"})).is_ok());
        assert!(validate_with(true, true, "view", &json!({"option":"delete","name":"*"})).is_err());
        assert!(validate_with(true, false, "mledit", &json!({"tool":"av","path":"/tmp/out"})).is_err());
        assert!(validate_with(true, false, "circle", &json!({"center":[0,0]})).is_err());
    }
}
