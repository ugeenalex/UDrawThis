//! Минимальный пример из спецификации должен читаться и проходить проверку.

use ukey_format::{Project, validate};

fn spec_example() -> &'static str {
    let spec = include_str!("../../../docs/UKEY_FORMAT.md");
    let section = spec.split("## 11.").nth(1).expect("раздел 11 со примером");
    let start = section.find("```json").expect("блок json") + "```json".len();
    let end = section[start..].find("```").expect("конец блока");
    &section[start..start + end]
}

#[test]
fn spec_example_parses_and_validates() {
    let project: Project = serde_json::from_str(spec_example()).unwrap();
    validate(&project).unwrap();
    assert_eq!(project.rig.parts.len(), 3);
    assert_eq!(project.canvas.origin, [100.0, 175.0]);
    let head = project.rig.parts[2].value.as_ref().unwrap();
    assert_eq!(head.name, "Голова");
}

#[test]
fn roundtrip_keeps_unknown_fields() {
    let mut json: serde_json::Value = serde_json::from_str(spec_example()).unwrap();
    json["guides"] = serde_json::json!({ "vertical": [1.0], "horizontal": [] });
    json["rig"]["parts"][1]["value"]["collapsed"] = serde_json::Value::Bool(true);
    let project: Project = serde_json::from_value(json.clone()).unwrap();
    let back = serde_json::to_value(&project).unwrap();
    assert_eq!(back["guides"], json["guides"]);
    assert_eq!(back["rig"]["parts"][1]["value"]["collapsed"], true);
}

#[test]
fn broken_slot_parity_is_rejected() {
    let mut json: serde_json::Value = serde_json::from_str(spec_example()).unwrap();
    json["rig"]["parts"][1]["version"] = serde_json::Value::from(2);
    let project: Project = serde_json::from_value(json).unwrap();
    assert!(validate(&project).is_err());
}
