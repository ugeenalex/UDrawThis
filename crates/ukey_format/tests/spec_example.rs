use ukey_format::{
    Easing, Part, PartId, Project, Slot, SlotVec, Transform, UkeyError, ValidationError,
};

/// Минимальный пример из раздела 11 спецификации.
const SPEC_EXAMPLE: &str = r#"{
  "version": 1,
  "fps": 12,
  "canvas": { "width": 200, "height": 230, "origin": [100.0, 175.0] },
  "export_canvas": true,
  "rig": {
    "parts": [
      { "value": null, "version": 0 },
      { "value": {
          "name": "Тело", "parent": null,
          "children": [ { "idx": 2, "version": 1 } ],
          "sprite": "parts/body.png", "pivot": [30.0, 45.0],
          "base": { "pos": [0.0, -60.0], "rot": 0.0, "scale": [1.0, 1.0] },
          "z": 0, "visible": true
        }, "version": 1 },
      { "value": {
          "name": "Голова", "parent": { "idx": 1, "version": 1 }, "children": [],
          "sprite": "parts/head.png", "pivot": [28.0, 50.0],
          "base": { "pos": [30.0, 4.0], "rot": 0.0, "scale": [1.0, 1.0] },
          "z": 1, "visible": true
        }, "version": 1 }
    ],
    "roots": [ { "idx": 1, "version": 1 } ],
    "states": [
      { "name": "idle", "length": 16, "looped": true,
        "overrides": [ { "value": null, "version": 0 } ],
        "tracks": [
          { "value": null, "version": 0 },
          { "value": null, "version": 0 },
          { "value": {
              "pos":   { "keys": [] },
              "rot":   { "keys": [ { "frame": 0, "value": 0.0,  "easing": "EaseInOut" },
                                   { "frame": 8, "value": 0.08, "easing": "EaseInOut" },
                                   { "frame": 15, "value": 0.0, "easing": "EaseInOut" } ] },
              "scale": { "keys": [] }
            }, "version": 1 }
        ] }
    ]
  }
}"#;

fn part(name: &str, parent: Option<PartId>) -> Part {
    Part {
        name: name.into(),
        parent,
        children: vec![],
        sprite: Some(format!("parts/{name}.png")),
        pivot: [0.0, 0.0],
        base: Transform::default(),
        z: 0,
        visible: true,
        color: None,
        locked: false,
        collapsed: false,
        effect: Default::default(),
    }
}

#[test]
fn parses_spec_example_with_defaults() {
    let project = Project::from_json(SPEC_EXAMPLE).expect("пример из спецификации должен читаться");
    let head = PartId { idx: 2, version: 1 };
    assert_eq!(project.rig.parts.get(head).unwrap().name, "Голова");
    assert_eq!(
        project.rig.states[0].tracks.get(head).unwrap().rot.keys[1].easing,
        Easing::EaseInOut
    );
    assert!(project.guides.vertical.is_empty());
    assert_eq!(
        project.rig.parts.get(head).unwrap().effect.tint,
        [255, 80, 80]
    );
}

#[test]
fn roundtrip_keeps_data() {
    let project = Project::from_json(SPEC_EXAMPLE).unwrap();
    let again = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert_eq!(project, again);
}

#[test]
fn rejects_newer_version() {
    let newer = SPEC_EXAMPLE.replacen("\"version\": 1", "\"version\": 2", 1);
    assert!(matches!(
        Project::from_json(&newer),
        Err(UkeyError::UnsupportedVersion { found: 2 })
    ));
}

#[test]
fn insert_reuses_free_slot_and_bumps_version() {
    let mut parts: SlotVec<Part> = SlotVec::default();
    let a = parts.insert(part("a", None));
    assert_eq!(a, PartId { idx: 1, version: 1 });
    assert!(parts.remove(a).is_some());
    let b = parts.insert(part("b", None));
    assert_eq!(b, PartId { idx: 1, version: 3 });
    assert!(parts.get(a).is_none(), "старый ключ недействителен");
}

#[test]
fn detects_broken_tree() {
    let mut project = Project::from_json(SPEC_EXAMPLE).unwrap();
    project
        .rig
        .parts
        .get_mut(PartId { idx: 1, version: 1 })
        .unwrap()
        .children
        .clear();
    assert!(matches!(
        project.validate(),
        Err(ValidationError::InconsistentTree { .. })
    ));
}

#[test]
fn detects_missing_reserved_slot() {
    let mut project = Project::from_json(SPEC_EXAMPLE).unwrap();
    project.rig.states[0].overrides = SlotVec(Vec::<Slot<_>>::new());
    assert!(matches!(
        project.validate(),
        Err(ValidationError::MissingReservedSlot(_))
    ));
}
