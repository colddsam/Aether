//! Whatever Aether 0.3.0 could send or save still has to be understood.

use std::collections::BTreeSet;

use aether_core::{CommandBus, CommandSource, EngineCommand, SceneDocument};
use serde_json::Value;

/// Compares two JSON schemas: everything that `old` describes has to fit `new`.
struct Comparison<'a> {
    old: &'a Value,
    new: &'a Value,
    seen: BTreeSet<(String, String)>,
    problems: Vec<String>,
}

impl<'a> Comparison<'a> {
    fn resolve(root: &'a Value, mut schema: &'a Value) -> &'a Value {
        while let Some(name) = schema["$ref"].as_str() {
            schema = root.pointer(name.trim_start_matches('#')).unwrap();
        }
        schema
    }

    /// The choices of a schema. One without any is its only choice.
    fn choices(root: &'a Value, schema: &'a Value) -> Vec<&'a Value> {
        let schema = Self::resolve(root, schema);
        match schema["oneOf"].as_array().or(schema["anyOf"].as_array()) {
            Some(all) => all.iter().flat_map(|s| Self::choices(root, s)).collect(),
            None => vec![schema],
        }
    }

    /// The fixed values that tell a choice apart, such as `"type": "spawn"`.
    fn tags(schema: &Value) -> Vec<(&str, &str)> {
        let properties = schema["properties"].as_object().into_iter().flatten();
        properties.filter_map(|(name, s)| Some((name.as_str(), s["const"].as_str()?))).collect()
    }

    fn kinds(schema: &Value) -> Vec<&str> {
        match &schema["type"] {
            Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
            one => one.as_str().into_iter().collect(),
        }
    }

    fn constants(schema: &Value) -> Vec<&Value> {
        let many = schema["enum"].as_array().into_iter().flatten();
        many.chain(schema.get("const")).collect()
    }

    fn compare(&mut self, path: &str, old: &'a Value, new: &'a Value) {
        if let (Some(a), Some(b)) = (old["$ref"].as_str(), new["$ref"].as_str())
            && !self.seen.insert((a.to_owned(), b.to_owned()))
        {
            return;
        }
        let news = Self::choices(self.new, new);
        for old in Self::choices(self.old, old) {
            let constants = Self::constants(old);
            if !constants.is_empty() {
                for constant in constants {
                    let is_known = news.iter().any(|n| Self::constants(n).contains(&constant));
                    if !is_known {
                        self.problems.push(format!("{path} no longer takes {constant}"));
                    }
                }
                continue;
            }
            let tags = Self::tags(old);
            let kinds = Self::kinds(old);
            let fitting = news.iter().find(|n| {
                Self::tags(n) == tags
                    && kinds.iter().all(|k| Self::kinds(n).contains(k))
                    && (kinds != ["object"]
                        || old["properties"].is_null() == n["properties"].is_null())
            });
            let Some(new) = fitting else {
                self.problems.push(format!("{path} no longer takes {tags:?} {kinds:?}"));
                continue;
            };
            self.compare_parts(&format!("{path}{}", tags.first().map_or("", |t| t.1)), old, new);
        }
    }

    fn compare_parts(&mut self, path: &str, old: &'a Value, new: &'a Value) {
        for (name, old) in old["properties"].as_object().into_iter().flatten() {
            match new["properties"].get(name) {
                Some(new) => self.compare(&format!("{path}.{name}"), old, new),
                None => self.problems.push(format!("{path} has no {name} any more")),
            }
        }
        let required = |s: &'a Value| s["required"].as_array().into_iter().flatten();
        for name in required(new).filter(|name| !required(old).any(|o| o == *name)) {
            self.problems.push(format!("{path} asks for {name} now"));
        }
        for part in ["items", "additionalProperties"] {
            if old[part].is_object() {
                self.compare(&format!("{path}[]"), &old[part], &new[part]);
            }
        }
    }
}

fn compare(old: &Value, new: &Value) -> Vec<String> {
    let mut comparison = Comparison { old, new, seen: BTreeSet::new(), problems: Vec::new() };
    comparison.compare("", old, new);
    comparison.problems
}

/// The files have the schemas of version 0.3.0 and of later command versions, without descriptions.
#[test]
fn commands_and_scenes_of_0_3_0_are_still_understood() {
    let old: Value = serde_json::from_str(include_str!("data/commands-0.3.0.json")).unwrap();
    let new = serde_json::to_value(schemars::schema_for!(EngineCommand)).unwrap();
    assert_eq!(compare(&old, &new), Vec::<String>::new());
    let second: Value = serde_json::from_str(include_str!("data/commands-v2.json")).unwrap();
    assert_eq!(compare(&second, &new), Vec::<String>::new());
    // Version 3 is that of Aether 0.4.0. Files of OpenUSD came after it.
    let third: Value = serde_json::from_str(include_str!("data/commands-v3.json")).unwrap();
    assert_eq!(compare(&third, &new), Vec::<String>::new());
    let layers = compare(&new, &third);
    for name in ["add_layers", "remove_layers", "set_usd_prim"] {
        assert!(layers.iter().any(|m| m.contains(name)), "{name}: {layers:#?}");
    }
    // Version 4 is that of Aether 0.5.0. Links to other programs came after it.
    let fourth: Value = serde_json::from_str(include_str!("data/commands-v4.json")).unwrap();
    assert_eq!(compare(&fourth, &new), Vec::<String>::new());
    let links = compare(&new, &fourth);
    for name in ["add_link", "set_link", "remove_link"] {
        assert!(links.iter().any(|m| m.contains(name)), "{name}: {links:#?}");
    }
    let added = compare(&new, &second);
    for name in ["shapes", "adapt_to_device"] {
        assert!(added.iter().any(|m| m.contains(name)), "{name}: {added:#?}");
    }
    // The other way round, there is something new, so the comparison does find differences.
    let missing = compare(&new, &old);
    for name in ["edit_rig", "edit_clips", "bind_skin", "sdf", "rendering"] {
        assert!(missing.iter().any(|m| m.contains(name)), "{name}: {missing:#?}");
    }
}

#[test]
fn commands_of_later_versions_are_refused_clearly() {
    use aether_agent::protocol::{MutateParams, handle_mutate};
    let mut bus = CommandBus::default();
    let later = EngineCommand::VERSION + 1;
    let play = r#"{"type":"set_render_options","options":{"taa":false}}"#;
    let read = |json: String| serde_json::from_str::<MutateParams>(&json);
    let params = read(format!(r#"{{"commands":[{play}],"command_version":{later}}}"#)).unwrap();
    let error = handle_mutate(&mut bus, params).map(drop).unwrap_err();
    assert!(error.contains(&format!("version {later}")), "{error}");
    assert!(bus.render_settings().taa, "nothing was changed");
    for version in 1..later {
        let json = format!(r#"{{"commands":[{play}],"command_version":{version}}}"#);
        assert!(handle_mutate(&mut bus, read(json).unwrap()).is_ok(), "{version}");
    }
    // Without a version, the error for an unknown command tells it.
    let error = read(r#"{"commands":[{"type":"fold_space"}]}"#.into()).unwrap_err().to_string();
    let known = format!("commands of version {}", EngineCommand::VERSION);
    assert!(error.contains("fold_space") && error.contains(&known), "{error}");
}

#[test]
fn old_and_new_commands_work_side_by_side() {
    let mut bus = CommandBus::default();
    let mut send = |json: &str| {
        let command = serde_json::from_str(json).map_err(|e| e.to_string())?;
        bus.dispatch(CommandSource::Agent, command).map(drop).map_err(|e| e.to_string())
    };
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/coin_hunt.aether");
    let scene = std::fs::read_to_string(file).unwrap();
    send(&format!(r#"{{"type":"load_scene","scene":{scene}}}"#)).unwrap();
    send(r#"{"type":"create_rig","id":900,"name":"Arm","bones":[{"name":"Root"}]}"#).unwrap();
    send(r#"{"type":"set_render_options","options":{"taa":false}}"#).unwrap();
    let error = send(r#"{"type":"fold_space","id":1}"#).unwrap_err();
    assert!(error.contains("fold_space"), "{error}");
    let json = bus.document().to_json().unwrap();
    assert_eq!(SceneDocument::from_json(&json).unwrap(), bus.document());
}

/// The schema without texts for people, which may change at any time.
fn without_texts(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            // Properties may have these names, too, but then hold more than a text.
            for name in ["description", "title", "$schema"] {
                if fields.get(name).is_some_and(Value::is_string) {
                    fields.remove(name);
                }
            }
            fields.values_mut().for_each(without_texts);
        }
        Value::Array(items) => items.iter_mut().for_each(without_texts),
        _ => {}
    }
}

/// Fails if commands or scenes change but [`EngineCommand::VERSION`] does not. After raising it,
/// run this with `AETHER_NEW_SCHEMA=1` to save the schema of the new version. Files of versions
/// that were released are never written again.
#[test]
fn every_change_of_commands_gets_a_new_version() {
    let mut now = serde_json::to_value(schemars::schema_for!(EngineCommand)).unwrap();
    without_texts(&mut now);
    let version = EngineCommand::VERSION;
    let file = format!("{}/tests/data/commands-v{version}.json", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("AETHER_NEW_SCHEMA").is_some() {
        assert!(!std::path::Path::new(&file).exists(), "version {version} is taken");
        std::fs::write(&file, serde_json::to_string(&now).unwrap()).unwrap();
    }
    // Both read from text, as that may round numbers.
    let read = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    let saved = read(&std::fs::read_to_string(&file).unwrap());
    assert!(
        saved == read(&serde_json::to_string(&now).unwrap()),
        "commands changed: raise EngineCommand::VERSION"
    );
}
