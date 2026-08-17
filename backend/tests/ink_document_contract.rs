use knowledgeos_backend::domain::knowledge_object::ink_document::{
    INK_DOCUMENT_MEDIA_TYPE, INK_DOCUMENT_SCHEMA_VERSION, InkClock, InkDocument, InkDocumentError,
    InkTool, MAX_CANVAS_DIMENSION_UM, MAX_INK_DOCUMENT_BYTES, MAX_INK_LAYERS, MAX_INK_SAMPLES,
    MAX_INK_STROKES, MAX_TIMELINE_DURATION_US,
};
use serde_json::Value;

const VALID: &[u8] = include_bytes!("fixtures/ink/v1/valid-minimal.json");
const INVALID_UNKNOWN_FIELD: &[u8] = include_bytes!("fixtures/ink/v1/invalid-unknown-field.json");
const INVALID_DUPLICATE_STROKE_ID: &[u8] =
    include_bytes!("fixtures/ink/v1/invalid-duplicate-stroke-id.json");
const INVALID_SAMPLE_ORDER: &[u8] = include_bytes!("fixtures/ink/v1/invalid-sample-order.json");
const INVALID_PRESSURE: &[u8] = include_bytes!("fixtures/ink/v1/invalid-pressure.json");
const INVALID_SCHEMA_VERSION: &[u8] = include_bytes!("fixtures/ink/v1/invalid-schema-version.json");
const JSON_SCHEMA: &str = include_str!("../schemas/ink-document-v1.schema.json");

fn mutate_valid(mutator: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(VALID).expect("valid fixture JSON");
    mutator(&mut value);
    serde_json::to_vec(&value).expect("mutated fixture JSON")
}

#[test]
fn valid_fixture_round_trips_without_losing_source_semantics() {
    let document = InkDocument::parse_json(VALID).expect("valid Ink fixture");

    assert_eq!(document.schema_version(), INK_DOCUMENT_SCHEMA_VERSION);
    assert_eq!(document.canvas().width_um(), 420_000);
    assert_eq!(document.canvas().height_um(), 297_000);
    assert_eq!(document.canvas().background(), "#ffffffff");
    assert_eq!(document.timeline().clock(), InkClock::CaptureMonotonic);
    assert_eq!(document.timeline().duration_us(), 2_000_000);
    assert_eq!(document.layers().len(), 1);
    assert_eq!(document.layers()[0].name(), "architecture");
    assert!(document.layers()[0].visible());
    assert!(!document.layers()[0].locked());
    let stroke = &document.layers()[0].strokes()[0];
    assert_eq!(stroke.tool(), InkTool::Pen);
    assert_eq!(stroke.brush().color(), "#1f2937ff");
    assert_eq!(stroke.brush().size_um(), 700);
    assert_eq!(stroke.samples().len(), 2);
    assert_eq!(stroke.samples()[0].x_um(), 12_200);
    assert_eq!(stroke.samples()[0].y_um(), 18_400);
    assert_eq!(stroke.samples()[0].elapsed_us(), 1_420_300);
    assert_eq!(stroke.samples()[0].pressure_milli(), 612);
    assert_eq!(stroke.samples()[0].tilt_millirad(), 180);
    assert_eq!(stroke.samples()[0].orientation_millirad(), 1_570);
    assert!(
        document
            .extensions()
            .contains_key("com.knowledgeos.capture")
    );
    assert_eq!(
        INK_DOCUMENT_MEDIA_TYPE,
        "application/vnd.knowledgeos.ink+json;version=1"
    );

    let serialized = serde_json::to_vec(&document).expect("serialize Ink document");
    let restored = InkDocument::parse_json(&serialized).expect("restore Ink document");
    assert_eq!(restored, document);
}

#[test]
fn unknown_nested_fields_fail_closed() {
    let error = InkDocument::parse_json(INVALID_UNKNOWN_FIELD).expect_err("unknown canvas field");
    assert!(matches!(error, InkDocumentError::InvalidJson(_)));
    assert!(error.to_string().contains("unknown field"));
}

#[test]
fn duplicate_stroke_ids_are_rejected_across_layers() {
    let error = InkDocument::parse_json(INVALID_DUPLICATE_STROKE_ID)
        .expect_err("duplicate stroke identity");
    assert!(matches!(error, InkDocumentError::DuplicateStrokeId(_)));
}

#[test]
fn sample_time_must_be_monotonic_within_a_stroke() {
    let error =
        InkDocument::parse_json(INVALID_SAMPLE_ORDER).expect_err("reversed sample timestamp");
    assert!(matches!(error, InkDocumentError::SampleTimeReversed(_)));
}

#[test]
fn normalized_pointer_values_are_bounded() {
    let error = InkDocument::parse_json(INVALID_PRESSURE).expect_err("pressure over one");
    assert!(matches!(
        error,
        InkDocumentError::InvalidPressure { value: 1_001, .. }
    ));
}

#[test]
fn spatial_and_timeline_bounds_are_relative_to_the_document() {
    let outside = mutate_valid(|value| {
        value["layers"][0]["strokes"][0]["samples"][0]["x_um"] = 1_420_001.into();
    });
    assert!(matches!(
        InkDocument::parse_json(&outside).expect_err("outside one metre overscan"),
        InkDocumentError::SampleOutsideCanvas { .. }
    ));

    let after_timeline = mutate_valid(|value| {
        value["layers"][0]["strokes"][0]["samples"][1]["elapsed_us"] = 2_000_001.into();
    });
    assert!(matches!(
        InkDocument::parse_json(&after_timeline).expect_err("sample after duration"),
        InkDocumentError::SampleAfterTimeline { .. }
    ));
}

#[test]
fn angle_color_and_extension_contracts_fail_closed() {
    let invalid_tilt = mutate_valid(|value| {
        value["layers"][0]["strokes"][0]["samples"][0]["tilt_millirad"] = 1_572.into();
    });
    assert!(matches!(
        InkDocument::parse_json(&invalid_tilt).expect_err("tilt over pi/2"),
        InkDocumentError::InvalidTilt { .. }
    ));

    let invalid_orientation = mutate_valid(|value| {
        value["layers"][0]["strokes"][0]["samples"][0]["orientation_millirad"] = (-3_143).into();
    });
    assert!(matches!(
        InkDocument::parse_json(&invalid_orientation).expect_err("orientation below -pi"),
        InkDocumentError::InvalidOrientation { .. }
    ));

    let invalid_color = mutate_valid(|value| {
        value["layers"][0]["strokes"][0]["brush"]["color"] = "#FFFFFFff".into();
    });
    assert!(matches!(
        InkDocument::parse_json(&invalid_color).expect_err("non-canonical color"),
        InkDocumentError::InvalidColor { .. }
    ));

    let invalid_extension = mutate_valid(|value| {
        value["extensions"] = serde_json::json!({"not_namespaced": true});
    });
    assert!(matches!(
        InkDocument::parse_json(&invalid_extension).expect_err("extension namespace"),
        InkDocumentError::InvalidExtensionKey(_)
    ));
}

#[test]
fn layer_identity_is_unique_and_blank_canvas_remains_representable() {
    let duplicate_layer = mutate_valid(|value| {
        let layer = value["layers"][0].clone();
        value["layers"]
            .as_array_mut()
            .expect("layers array")
            .push(layer);
    });
    assert!(matches!(
        InkDocument::parse_json(&duplicate_layer).expect_err("duplicate layer id"),
        InkDocumentError::DuplicateLayerId(_)
    ));

    let blank = mutate_valid(|value| {
        value["timeline"]["duration_us"] = 0.into();
        value["layers"][0]["strokes"] = serde_json::json!([]);
    });
    let document = InkDocument::parse_json(&blank).expect("blank authored canvas");
    assert!(document.layers()[0].strokes().is_empty());
}

#[test]
fn unsupported_major_schema_is_a_typed_error() {
    assert_eq!(
        InkDocument::parse_json(INVALID_SCHEMA_VERSION).expect_err("schema v2"),
        InkDocumentError::UnsupportedSchemaVersion(2)
    );
}

#[test]
fn byte_limit_is_checked_before_json_allocation() {
    assert_eq!(
        InkDocument::parse_json(&[]).expect_err("empty source"),
        InkDocumentError::EmptySource
    );

    let oversized = vec![b' '; MAX_INK_DOCUMENT_BYTES + 1];
    assert_eq!(
        InkDocument::parse_json(&oversized).expect_err("oversized source"),
        InkDocumentError::SourceTooLarge {
            actual: MAX_INK_DOCUMENT_BYTES + 1,
            maximum: MAX_INK_DOCUMENT_BYTES,
        }
    );
}

#[test]
fn published_json_schema_matches_rust_contract_limits() {
    let schema: Value = serde_json::from_str(JSON_SCHEMA).expect("valid JSON Schema document");

    assert_eq!(schema["properties"]["schema_version"]["const"], 1);
    assert_eq!(
        schema["$defs"]["canvas"]["properties"]["width_um"]["maximum"],
        MAX_CANVAS_DIMENSION_UM
    );
    assert_eq!(
        schema["$defs"]["timeline"]["properties"]["duration_us"]["maximum"],
        MAX_TIMELINE_DURATION_US
    );
    assert_eq!(schema["properties"]["layers"]["maxItems"], MAX_INK_LAYERS);
    assert_eq!(
        schema["$defs"]["layer"]["properties"]["strokes"]["maxItems"],
        MAX_INK_STROKES
    );
    assert_eq!(
        schema["$defs"]["stroke"]["properties"]["samples"]["maxItems"],
        MAX_INK_SAMPLES
    );
}
