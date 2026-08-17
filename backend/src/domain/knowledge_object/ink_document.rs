//! `KnowledgeOS` Ink document v1의 framework-independent source contract입니다.
//!
//! Android capture runtime의 내부 serialization을 영속 원본으로 사용하지 않고, 고정 소수점
//! 좌표와 monotonic timestamp를 strict JSON으로 보존합니다.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;
use thiserror::Error;

use super::identity::{InkDocumentId, InkLayerId, InkStrokeId};

pub const INK_DOCUMENT_SCHEMA_VERSION: u32 = 1;
pub const INK_DOCUMENT_MEDIA_TYPE: &str = "application/vnd.knowledgeos.ink+json;version=1";
pub const MAX_INK_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CANVAS_DIMENSION_UM: u64 = 10_000_000;
pub const MAX_CANVAS_OVERSCAN_UM: i64 = 1_000_000;
pub const MAX_TIMELINE_DURATION_US: u64 = 24 * 60 * 60 * 1_000_000;
pub const MAX_INK_LAYERS: usize = 32;
pub const MAX_INK_STROKES: usize = 100_000;
pub const MAX_INK_SAMPLES: usize = 1_000_000;
pub const MAX_LAYER_NAME_CHARS: usize = 128;
pub const MAX_EXTENSION_FIELDS: usize = 32;
pub const MAX_BRUSH_SIZE_UM: u64 = 100_000;
pub const MAX_TILT_MILLIRAD: i32 = 1_571;
pub const MAX_ORIENTATION_MILLIRAD: i32 = 3_142;

/// 밀리미터 기반 canvas를 정수 micrometre 좌표로 표현합니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InkCanvas {
    width_um: u64,
    height_um: u64,
    background: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkCanvasDto {
    width_um: u64,
    height_um: u64,
    background: String,
}

impl InkCanvas {
    #[must_use]
    pub const fn width_um(&self) -> u64 {
        self.width_um
    }

    #[must_use]
    pub const fn height_um(&self) -> u64 {
        self.height_um
    }

    #[must_use]
    pub fn background(&self) -> &str {
        &self.background
    }
}

/// 원본 capture의 공통 monotonic timeline입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct InkTimeline {
    duration_us: u64,
    clock: InkClock,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InkClock {
    CaptureMonotonic,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkTimelineDto {
    duration_us: u64,
    clock: InkClock,
}

impl InkTimeline {
    #[must_use]
    pub const fn duration_us(&self) -> u64 {
        self.duration_us
    }

    #[must_use]
    pub const fn clock(&self) -> InkClock {
        self.clock
    }
}

/// v1에서 허용하는 최소 authoring tool입니다.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InkTool {
    Pen,
    Highlighter,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InkBrush {
    color: String,
    size_um: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkBrushDto {
    color: String,
    size_um: u64,
}

impl InkBrush {
    #[must_use]
    pub fn color(&self) -> &str {
        &self.color
    }

    #[must_use]
    pub const fn size_um(&self) -> u64 {
        self.size_um
    }
}

/// 한 pointer sample의 원본 입력입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct InkSample {
    x_um: i64,
    y_um: i64,
    elapsed_us: u64,
    pressure_milli: u16,
    tilt_millirad: i32,
    orientation_millirad: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkSampleDto {
    x_um: i64,
    y_um: i64,
    elapsed_us: u64,
    pressure_milli: u16,
    tilt_millirad: i32,
    orientation_millirad: i32,
}

impl From<InkSampleDto> for InkSample {
    fn from(value: InkSampleDto) -> Self {
        Self {
            x_um: value.x_um,
            y_um: value.y_um,
            elapsed_us: value.elapsed_us,
            pressure_milli: value.pressure_milli,
            tilt_millirad: value.tilt_millirad,
            orientation_millirad: value.orientation_millirad,
        }
    }
}

impl InkSample {
    #[must_use]
    pub const fn x_um(&self) -> i64 {
        self.x_um
    }

    #[must_use]
    pub const fn y_um(&self) -> i64 {
        self.y_um
    }

    #[must_use]
    pub const fn elapsed_us(&self) -> u64 {
        self.elapsed_us
    }

    #[must_use]
    pub const fn pressure_milli(&self) -> u16 {
        self.pressure_milli
    }

    #[must_use]
    pub const fn tilt_millirad(&self) -> i32 {
        self.tilt_millirad
    }

    #[must_use]
    pub const fn orientation_millirad(&self) -> i32 {
        self.orientation_millirad
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InkStroke {
    stroke_id: InkStrokeId,
    tool: InkTool,
    brush: InkBrush,
    samples: Vec<InkSample>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkStrokeDto {
    stroke_id: InkStrokeId,
    tool: InkTool,
    brush: InkBrushDto,
    samples: Vec<InkSampleDto>,
}

impl InkStroke {
    #[must_use]
    pub const fn stroke_id(&self) -> InkStrokeId {
        self.stroke_id
    }

    #[must_use]
    pub const fn tool(&self) -> InkTool {
        self.tool
    }

    #[must_use]
    pub const fn brush(&self) -> &InkBrush {
        &self.brush
    }

    #[must_use]
    pub fn samples(&self) -> &[InkSample] {
        &self.samples
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InkLayer {
    layer_id: InkLayerId,
    name: String,
    visible: bool,
    locked: bool,
    strokes: Vec<InkStroke>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkLayerDto {
    layer_id: InkLayerId,
    name: String,
    visible: bool,
    locked: bool,
    strokes: Vec<InkStrokeDto>,
}

impl InkLayer {
    #[must_use]
    pub const fn layer_id(&self) -> InkLayerId {
        self.layer_id
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub const fn visible(&self) -> bool {
        self.visible
    }

    #[must_use]
    pub const fn locked(&self) -> bool {
        self.locked
    }

    #[must_use]
    pub fn strokes(&self) -> &[InkStroke] {
        &self.strokes
    }
}

/// DB나 Android runtime 없이 복구 가능한 Ink source document입니다.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct InkDocument {
    schema_version: u32,
    document_id: InkDocumentId,
    canvas: InkCanvas,
    timeline: InkTimeline,
    layers: Vec<InkLayer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    extensions: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InkDocumentDto {
    schema_version: u32,
    document_id: InkDocumentId,
    canvas: InkCanvasDto,
    timeline: InkTimelineDto,
    layers: Vec<InkLayerDto>,
    #[serde(default)]
    extensions: BTreeMap<String, Value>,
}

impl InkDocument {
    /// 크기 제한을 먼저 적용한 뒤 strict JSON과 모든 domain invariant를 검증합니다.
    ///
    /// # Errors
    ///
    /// byte 제한, JSON schema 또는 Ink domain 규칙을 위반하면 [`InkDocumentError`]를 반환합니다.
    pub fn parse_json(source: &[u8]) -> Result<Self, InkDocumentError> {
        if source.is_empty() {
            return Err(InkDocumentError::EmptySource);
        }
        if source.len() > MAX_INK_DOCUMENT_BYTES {
            return Err(InkDocumentError::SourceTooLarge {
                actual: source.len(),
                maximum: MAX_INK_DOCUMENT_BYTES,
            });
        }
        let document = serde_json::from_slice::<InkDocumentDto>(source)
            .map_err(|error| InkDocumentError::InvalidJson(error.to_string()))?;
        document.try_into()
    }

    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    #[must_use]
    pub const fn document_id(&self) -> InkDocumentId {
        self.document_id
    }

    #[must_use]
    pub const fn canvas(&self) -> &InkCanvas {
        &self.canvas
    }

    #[must_use]
    pub const fn timeline(&self) -> InkTimeline {
        self.timeline
    }

    #[must_use]
    pub fn layers(&self) -> &[InkLayer] {
        &self.layers
    }

    #[must_use]
    pub const fn extensions(&self) -> &BTreeMap<String, Value> {
        &self.extensions
    }
}

impl TryFrom<InkDocumentDto> for InkDocument {
    type Error = InkDocumentError;

    fn try_from(value: InkDocumentDto) -> Result<Self, Self::Error> {
        validate_document(&value)?;

        let layers = value
            .layers
            .into_iter()
            .map(|layer| InkLayer {
                layer_id: layer.layer_id,
                name: layer.name,
                visible: layer.visible,
                locked: layer.locked,
                strokes: layer
                    .strokes
                    .into_iter()
                    .map(|stroke| InkStroke {
                        stroke_id: stroke.stroke_id,
                        tool: stroke.tool,
                        brush: InkBrush {
                            color: stroke.brush.color,
                            size_um: stroke.brush.size_um,
                        },
                        samples: stroke.samples.into_iter().map(Into::into).collect(),
                    })
                    .collect(),
            })
            .collect();

        Ok(Self {
            schema_version: value.schema_version,
            document_id: value.document_id,
            canvas: InkCanvas {
                width_um: value.canvas.width_um,
                height_um: value.canvas.height_um,
                background: value.canvas.background,
            },
            timeline: InkTimeline {
                duration_us: value.timeline.duration_us,
                clock: value.timeline.clock,
            },
            layers,
            extensions: value.extensions,
        })
    }
}

impl<'de> Deserialize<'de> for InkDocument {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        InkDocumentDto::deserialize(deserializer)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

fn validate_document(document: &InkDocumentDto) -> Result<(), InkDocumentError> {
    if document.schema_version != INK_DOCUMENT_SCHEMA_VERSION {
        return Err(InkDocumentError::UnsupportedSchemaVersion(
            document.schema_version,
        ));
    }
    validate_dimension("width_um", document.canvas.width_um)?;
    validate_dimension("height_um", document.canvas.height_um)?;
    validate_color("canvas background", &document.canvas.background)?;
    if document.timeline.duration_us > MAX_TIMELINE_DURATION_US {
        return Err(InkDocumentError::TimelineTooLong {
            actual: document.timeline.duration_us,
            maximum: MAX_TIMELINE_DURATION_US,
        });
    }
    if document.layers.is_empty() {
        return Err(InkDocumentError::LayerRequired);
    }
    if document.layers.len() > MAX_INK_LAYERS {
        return Err(InkDocumentError::TooManyLayers {
            actual: document.layers.len(),
            maximum: MAX_INK_LAYERS,
        });
    }
    if document.extensions.len() > MAX_EXTENSION_FIELDS {
        return Err(InkDocumentError::TooManyExtensions {
            actual: document.extensions.len(),
            maximum: MAX_EXTENSION_FIELDS,
        });
    }
    for key in document.extensions.keys() {
        if !is_namespaced_extension(key) {
            return Err(InkDocumentError::InvalidExtensionKey(key.clone()));
        }
    }

    let mut layer_ids = HashSet::with_capacity(document.layers.len());
    let mut stroke_ids = HashSet::new();
    let mut stroke_count = 0_usize;
    let mut sample_count = 0_usize;
    for layer in &document.layers {
        if !layer_ids.insert(layer.layer_id) {
            return Err(InkDocumentError::DuplicateLayerId(
                layer.layer_id.to_string(),
            ));
        }
        validate_name(&layer.name)?;
        stroke_count = stroke_count
            .checked_add(layer.strokes.len())
            .ok_or(InkDocumentError::CountOverflow)?;
        if stroke_count > MAX_INK_STROKES {
            return Err(InkDocumentError::TooManyStrokes {
                actual: stroke_count,
                maximum: MAX_INK_STROKES,
            });
        }
        for stroke in &layer.strokes {
            if !stroke_ids.insert(stroke.stroke_id) {
                return Err(InkDocumentError::DuplicateStrokeId(
                    stroke.stroke_id.to_string(),
                ));
            }
            validate_brush(&stroke.brush)?;
            if stroke.samples.is_empty() {
                return Err(InkDocumentError::EmptyStroke(stroke.stroke_id.to_string()));
            }
            sample_count = sample_count
                .checked_add(stroke.samples.len())
                .ok_or(InkDocumentError::CountOverflow)?;
            if sample_count > MAX_INK_SAMPLES {
                return Err(InkDocumentError::TooManySamples {
                    actual: sample_count,
                    maximum: MAX_INK_SAMPLES,
                });
            }
            validate_samples(document, stroke)?;
        }
    }
    Ok(())
}

fn validate_dimension(field: &'static str, value: u64) -> Result<(), InkDocumentError> {
    if value == 0 || value > MAX_CANVAS_DIMENSION_UM {
        return Err(InkDocumentError::InvalidCanvasDimension {
            field,
            value,
            maximum: MAX_CANVAS_DIMENSION_UM,
        });
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), InkDocumentError> {
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(InkDocumentError::InvalidLayerName(name.to_owned()));
    }
    let actual = name.chars().count();
    if actual > MAX_LAYER_NAME_CHARS {
        return Err(InkDocumentError::LayerNameTooLong {
            actual,
            maximum: MAX_LAYER_NAME_CHARS,
        });
    }
    Ok(())
}

fn validate_brush(brush: &InkBrushDto) -> Result<(), InkDocumentError> {
    validate_color("brush color", &brush.color)?;
    if brush.size_um == 0 || brush.size_um > MAX_BRUSH_SIZE_UM {
        return Err(InkDocumentError::InvalidBrushSize {
            value: brush.size_um,
            maximum: MAX_BRUSH_SIZE_UM,
        });
    }
    Ok(())
}

fn validate_color(field: &'static str, value: &str) -> Result<(), InkDocumentError> {
    let valid = value.len() == 9
        && value.starts_with('#')
        && value[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !valid {
        return Err(InkDocumentError::InvalidColor {
            field,
            value: value.to_owned(),
        });
    }
    Ok(())
}

fn validate_samples(
    document: &InkDocumentDto,
    stroke: &InkStrokeDto,
) -> Result<(), InkDocumentError> {
    let max_x = i64::try_from(document.canvas.width_um)
        .map_err(|_| InkDocumentError::CountOverflow)?
        .checked_add(MAX_CANVAS_OVERSCAN_UM)
        .ok_or(InkDocumentError::CountOverflow)?;
    let max_y = i64::try_from(document.canvas.height_um)
        .map_err(|_| InkDocumentError::CountOverflow)?
        .checked_add(MAX_CANVAS_OVERSCAN_UM)
        .ok_or(InkDocumentError::CountOverflow)?;
    let minimum = -MAX_CANVAS_OVERSCAN_UM;
    let mut previous_elapsed = None;
    for sample in &stroke.samples {
        if sample.x_um < minimum
            || sample.x_um > max_x
            || sample.y_um < minimum
            || sample.y_um > max_y
        {
            return Err(InkDocumentError::SampleOutsideCanvas {
                stroke_id: stroke.stroke_id.to_string(),
                x_um: sample.x_um,
                y_um: sample.y_um,
            });
        }
        if sample.elapsed_us > document.timeline.duration_us {
            return Err(InkDocumentError::SampleAfterTimeline {
                stroke_id: stroke.stroke_id.to_string(),
                elapsed_us: sample.elapsed_us,
                duration_us: document.timeline.duration_us,
            });
        }
        if previous_elapsed.is_some_and(|previous| sample.elapsed_us < previous) {
            return Err(InkDocumentError::SampleTimeReversed(
                stroke.stroke_id.to_string(),
            ));
        }
        if sample.pressure_milli > 1_000 {
            return Err(InkDocumentError::InvalidPressure {
                stroke_id: stroke.stroke_id.to_string(),
                value: sample.pressure_milli,
            });
        }
        if !(0..=MAX_TILT_MILLIRAD).contains(&sample.tilt_millirad) {
            return Err(InkDocumentError::InvalidTilt {
                stroke_id: stroke.stroke_id.to_string(),
                value: sample.tilt_millirad,
            });
        }
        if !(-MAX_ORIENTATION_MILLIRAD..=MAX_ORIENTATION_MILLIRAD)
            .contains(&sample.orientation_millirad)
        {
            return Err(InkDocumentError::InvalidOrientation {
                stroke_id: stroke.stroke_id.to_string(),
                value: sample.orientation_millirad,
            });
        }
        previous_elapsed = Some(sample.elapsed_us);
    }
    Ok(())
}

fn is_namespaced_extension(key: &str) -> bool {
    let mut segments = key.split('.');
    let Some(first) = segments.next() else {
        return false;
    };
    let Some(second) = segments.next() else {
        return false;
    };
    valid_extension_segment(first)
        && valid_extension_segment(second)
        && segments.all(valid_extension_segment)
}

fn valid_extension_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum InkDocumentError {
    #[error("ink source must not be empty")]
    EmptySource,
    #[error("ink source has {actual} bytes; maximum is {maximum}")]
    SourceTooLarge { actual: usize, maximum: usize },
    #[error("invalid ink JSON: {0}")]
    InvalidJson(String),
    #[error("unsupported ink schema version: {0}")]
    UnsupportedSchemaVersion(u32),
    #[error("canvas {field} must be between 1 and {maximum} um: {value}")]
    InvalidCanvasDimension {
        field: &'static str,
        value: u64,
        maximum: u64,
    },
    #[error("invalid {field}: {value}")]
    InvalidColor { field: &'static str, value: String },
    #[error("timeline duration {actual} us exceeds maximum {maximum} us")]
    TimelineTooLong { actual: u64, maximum: u64 },
    #[error("ink document requires at least one layer")]
    LayerRequired,
    #[error("ink document has {actual} layers; maximum is {maximum}")]
    TooManyLayers { actual: usize, maximum: usize },
    #[error("ink document has {actual} strokes; maximum is {maximum}")]
    TooManyStrokes { actual: usize, maximum: usize },
    #[error("ink document has {actual} samples; maximum is {maximum}")]
    TooManySamples { actual: usize, maximum: usize },
    #[error("ink document has {actual} extensions; maximum is {maximum}")]
    TooManyExtensions { actual: usize, maximum: usize },
    #[error("duplicate ink layer id: {0}")]
    DuplicateLayerId(String),
    #[error("duplicate ink stroke id: {0}")]
    DuplicateStrokeId(String),
    #[error("invalid ink layer name: {0:?}")]
    InvalidLayerName(String),
    #[error("ink layer name has {actual} characters; maximum is {maximum}")]
    LayerNameTooLong { actual: usize, maximum: usize },
    #[error("ink stroke has no samples: {0}")]
    EmptyStroke(String),
    #[error("brush size must be between 1 and {maximum} um: {value}")]
    InvalidBrushSize { value: u64, maximum: u64 },
    #[error("sample is outside canvas overscan for stroke {stroke_id}: ({x_um}, {y_um})")]
    SampleOutsideCanvas {
        stroke_id: String,
        x_um: i64,
        y_um: i64,
    },
    #[error("sample {elapsed_us} us is after timeline {duration_us} us for stroke {stroke_id}")]
    SampleAfterTimeline {
        stroke_id: String,
        elapsed_us: u64,
        duration_us: u64,
    },
    #[error("sample time is reversed for stroke: {0}")]
    SampleTimeReversed(String),
    #[error("pressure must be between 0 and 1000 for stroke {stroke_id}: {value}")]
    InvalidPressure { stroke_id: String, value: u16 },
    #[error("tilt is outside the supported range for stroke {stroke_id}: {value}")]
    InvalidTilt { stroke_id: String, value: i32 },
    #[error("orientation is outside the supported range for stroke {stroke_id}: {value}")]
    InvalidOrientation { stroke_id: String, value: i32 },
    #[error("extension key must contain lowercase namespaced segments: {0}")]
    InvalidExtensionKey(String),
    #[error("ink document count or coordinate overflow")]
    CountOverflow,
}
