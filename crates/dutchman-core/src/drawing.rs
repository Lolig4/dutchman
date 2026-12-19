//! Drawing files: identifying them by content, and the neutral plan of the sheets and views
//! that can be read, which a writer turns into a SolidCraft drawing.
//!
//! Every drawing file gets a report. FreeCAD TechDraw pages are read into a [`Plan`];
//! the other drawing formats are identified here and reported as not decoded yet.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use cadmpeg_ir::drawings::{Drawing, DrawingKind};

use crate::{Format, Model, Report, Severity, Stage};

#[allow(dead_code)]
mod scoped;

/// The schema of the `drawing` section of a report.
pub const SCHEMA: &str = "dutchman.drawing/1";

/// Reason codes of the `drawing` section, parallel to the model pipeline's loss codes.
pub mod code {
    /// The format is accepted and identified, but its contents are not decoded yet.
    pub const FORMAT_NOT_DECODED: &str = "drawing.format.not_decoded";
    /// The file's contents do not look like the format its suffix names.
    pub const FORMAT_CONTENT_MISMATCH: &str = "drawing.format.content_mismatch";
    /// A sheet's contents could not be read.
    pub const SHEET_UNREADABLE: &str = "drawing.sheet.unreadable";
    /// A view's model is not among the converted files.
    pub const VIEW_MODEL_MISSING: &str = "drawing.view.model_missing";
    /// The file could not be read to identify it.
    pub const FORMAT_UNREADABLE: &str = "drawing.format.unreadable";
    /// The file has no drawing sheet.
    pub const SHEET_NONE: &str = "drawing.sheet.none";
    /// A sheet's paper size is not in the file; A4 landscape was used.
    pub const SHEET_SIZE_ASSUMED: &str = "drawing.sheet.size_assumed";
    /// A sheet could not be written.
    pub const SHEET_NOT_WRITTEN: &str = "drawing.sheet.not_written";
    /// A view kind SolidCraft's drawing commands cannot take from this file.
    pub const VIEW_UNSUPPORTED_KIND: &str = "drawing.view.unsupported_kind";
    /// A view has no projection direction.
    pub const VIEW_NO_DIRECTION: &str = "drawing.view.no_direction";
    /// A view's scale is outside what SolidCraft takes; it was fitted to the sheet.
    pub const VIEW_SCALE_FITTED: &str = "drawing.view.scale_fitted";
    /// A view's rotation is not carried.
    pub const VIEW_ROTATION_DROPPED: &str = "drawing.view.rotation_dropped";
    /// The up direction of a view was not in the file; it was derived.
    pub const VIEW_UP_ASSUMED: &str = "drawing.view.up_assumed";
    /// A view could not be written.
    pub const VIEW_NOT_WRITTEN: &str = "drawing.view.not_written";
    /// A view draws the whole converted model, not only the objects the source named.
    pub const VIEW_SOURCE_WHOLE_MODEL: &str = "drawing.view.source_whole_model";
    /// Dimensions are not written yet.
    pub const DIMENSION_UNSUPPORTED: &str = "drawing.dimension.unsupported";
    /// Notes, balloons, leaders, symbols and images are not written yet.
    pub const ANNOTATION_UNSUPPORTED: &str = "drawing.annotation.unsupported";
    /// A page template (border and title block) is not carried; SolidCraft's own is used.
    pub const TEMPLATE_NOT_CARRIED: &str = "drawing.template.not_carried";
    /// No drawing could be written: SolidCraft's command line is not available.
    pub const WRITE_UNAVAILABLE: &str = "drawing.write.unavailable";
    /// SolidCraft refused the drawing commands.
    pub const WRITE_REFUSED: &str = "drawing.write.refused";
    /// The converted model is not a SolidCraft design, so no drawing can be added to it.
    pub const WRITE_NO_DESIGN: &str = "drawing.write.no_design";
    /// More objects than Dutchman reads from one drawing.
    pub const LIMIT: &str = "drawing.limit";
    /// A projection group's view is written as a view of its own, not projected from its
    /// group's front view; it keeps its direction, place and scale.
    pub const VIEW_WRITTEN_AS_BASE: &str = "drawing.view.written_as_base";
    /// A note could not be written.
    pub const NOTE_NOT_WRITTEN: &str = "drawing.note.not_written";
    /// A note's rotation on the page is not carried; it is written level.
    pub const NOTE_ROTATION_DROPPED: &str = "drawing.note.rotation_dropped";
    /// A note's font, color, line spacing and style are not carried.
    pub const NOTE_STYLE_NOT_CARRIED: &str = "drawing.note.style_not_carried";
    /// A view's scale is not in the file; SolidCraft chooses one.
    pub const VIEW_SCALE_MISSING: &str = "drawing.view.scale_missing";
    /// A perspective view is drawn orthographic from the same direction.
    pub const VIEW_PERSPECTIVE_DROPPED: &str = "drawing.view.perspective_dropped";
}

/// Settings for [`plan_with`] that are still being rolled out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Give each view its effective scale: the page's when the view follows the page, its
    /// projection group's when it has none of its own, and a named loss when none is found.
    pub effective_scale: bool,
}

/// The most sheets, views and drawing objects read from one file.
const MAX_OBJECTS: usize = 100_000;
const MAX_SHEETS: usize = 1000;
const MAX_VIEWS: usize = 10_000;
/// The most characters written in one note.
const MAX_NOTE_CHARS: usize = 10_000;
/// A capital letter's height as a share of the source's text size (its em height).
const CAP_PER_EM: f64 = 0.7;

/// What the contents of a file say it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sniff {
    /// The container or text family the bytes are: `compound_document`, `zip`, `dwg`, `dxf`,
    /// `text`, or `unknown`.
    pub family: &'static str,
    /// The version the file names itself, when it does (`AC1032` for a DWG).
    pub version: Option<String>,
    /// A plain description of the version, when known.
    pub version_name: Option<&'static str>,
    /// Whether the contents are what the format's suffix names.
    pub matches_suffix: bool,
    /// Whether a compound document holds Solid Edge's draft stream.
    pub solid_edge_draft: bool,
    /// Bytes read.
    pub size: u64,
}

const HEAD: usize = 1 << 20;

/// Identifies `format`'s file at `path` from its first bytes.
pub fn sniff(format: Format, path: &Path) -> Result<Sniff, std::io::Error> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut head = Vec::new();
    file.take(HEAD as u64).read_to_end(&mut head)?;
    Ok(sniff_bytes(format, &head, size))
}

/// [`sniff`] on the first bytes of a file of `size` bytes.
pub fn sniff_bytes(format: Format, head: &[u8], size: u64) -> Sniff {
    let starts = |magic: &[u8]| head.starts_with(magic);
    let mut sniff = Sniff {
        family: "unknown",
        version: None,
        version_name: None,
        matches_suffix: false,
        solid_edge_draft: false,
        size,
    };
    if starts(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        sniff.family = "compound_document";
        sniff.solid_edge_draft = utf16_contains(head, "Draft")
            && utf16_contains(head, "Solid Edge")
            || utf16_contains(head, "SolidEdge");
        sniff.matches_suffix = match format {
            Format::SolidEdgeDrawing => sniff.solid_edge_draft,
            _ => matches!(
                format,
                Format::InventorDrawing | Format::SolidWorksDrawing | Format::DwgDrawing
            ),
        };
    } else if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") {
        sniff.family = "zip";
        sniff.matches_suffix = matches!(
            format,
            Format::FusionDrawing | Format::SolidWorksDrawing | Format::InventorDrawing
        );
    } else if starts(b"AC10") && head.len() >= 6 {
        let version = String::from_utf8_lossy(head.get(..6).unwrap_or_default()).into_owned();
        sniff.version_name = dwg_version(&version);
        sniff.version = Some(version);
        sniff.family = "dwg";
        sniff.matches_suffix = format == Format::DwgDrawing;
    } else if starts(b"AutoCAD Binary DXF") || looks_like_dxf(head) {
        sniff.family = "dxf";
        sniff.matches_suffix = format == Format::DxfDrawing;
    } else if head.first().is_some_and(|b| *b == b'{' || *b == b'<')
        || std::str::from_utf8(head).is_ok_and(|text| text.trim_start().starts_with(['{', '<']))
    {
        sniff.family = "text";
        sniff.matches_suffix = format == Format::FusionDrawing;
    }
    sniff
}

fn utf16_contains(bytes: &[u8], needle: &str) -> bool {
    let wide: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
    !wide.is_empty()
        && bytes
            .windows(wide.len())
            .any(|window| window == wide.as_slice())
}

fn looks_like_dxf(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.next() == Some("0") && lines.next() == Some("SECTION")
}

fn dwg_version(version: &str) -> Option<&'static str> {
    Some(match version {
        "AC1006" => "AutoCAD R10",
        "AC1009" => "AutoCAD R11/R12",
        "AC1012" => "AutoCAD R13",
        "AC1014" => "AutoCAD R14",
        "AC1015" => "AutoCAD 2000",
        "AC1018" => "AutoCAD 2004",
        "AC1021" => "AutoCAD 2007",
        "AC1024" => "AutoCAD 2010",
        "AC1027" => "AutoCAD 2013",
        "AC1032" => "AutoCAD 2018",
        _ => return None,
    })
}

/// What to tell a user whose drawing is recognized but whose sheets are not read yet. The
/// result card shows it under the line that says the sheets are not supported yet, and above
/// the help steps that ask for a PDF or DXF export, so it says only what was not done.
pub fn not_decoded_message(format: Format) -> String {
    format!("{}: no drawing was written.", format.name())
}

/// One view to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewPlan {
    /// The view's name in the source.
    pub name: String,
    /// Where its center goes, in paper millimeters from the sheet's lower-left corner.
    pub position_mm: [f64; 2],
    /// The scale as paper:model text, when SolidCraft takes it.
    pub scale: Option<String>,
    /// The line of sight, from the viewer into the model.
    pub direction: [f64; 3],
    /// The way up the paper.
    pub up: [f64; 3],
    /// When the view is projected from another view of its sheet, which one and on which side.
    pub projected: Option<Projected>,
}

/// First- or third-angle projection: which side of its parent a projected view sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Angle {
    /// The view of the model's right side sits on the parent's left.
    First,
    /// The view of the model's right side sits on the parent's right.
    Third,
}

impl Angle {
    /// The name SolidCraft's drawing commands take.
    pub fn as_str(self) -> &'static str {
        match self {
            Angle::First => "first",
            Angle::Third => "third",
        }
    }
}

/// The side of its parent a projected view sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Left of the parent.
    Left,
    /// Right of the parent.
    Right,
    /// Above the parent.
    Above,
    /// Below the parent.
    Below,
}

impl Side {
    /// The name SolidCraft's drawing commands take.
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Above => "above",
            Side::Below => "below",
        }
    }
}

/// A view projected from another view of the same sheet. SolidCraft derives its direction from
/// the parent's and the drawing's [`Angle`], and its scale from the parent's unless it has its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projected {
    /// The parent view's index in its sheet's views; the parent is never projected itself.
    pub parent: usize,
    /// The side of the parent it sits on.
    pub side: Side,
}

/// One free text note to write on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct NotePlan {
    /// The note's name in the source.
    pub name: String,
    /// Where its center goes, in paper millimeters from the sheet's lower-left corner.
    pub position_mm: [f64; 2],
    /// The text, one line per source line.
    pub text: String,
    /// The height of a capital letter in millimeters, when the source gives a text size.
    pub cap_mm: Option<f64>,
}

/// One sheet to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetPlan {
    /// The sheet's name in the source.
    pub name: String,
    /// The paper, width and height in millimeters, when the source says.
    pub size_mm: Option<[f64; 2]>,
    /// The views kept, in source order.
    pub views: Vec<ViewPlan>,
    /// The free text notes kept, in source order.
    pub notes: Vec<NotePlan>,
}

/// What a file's drawing holds that can be written, and counts of what was read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The sheets, in source order.
    pub sheets: Vec<SheetPlan>,
    /// Pages read, kept or not.
    pub sheets_read: usize,
    /// Views read, kept or not.
    pub views_read: usize,
    /// Views read by kind: base, projected, section, detail, other.
    pub by_kind: [usize; 5],
    /// Dimensions read.
    pub dimensions_read: usize,
    /// Notes, balloons, leaders, symbols and images read.
    pub annotations_read: usize,
    /// The drawing's projection angle, set when a view is written as projected.
    pub projection: Option<Angle>,
}

fn name(drawing: &Drawing) -> &str {
    let object = drawing.object.as_str();
    object.rsplit('#').next().unwrap_or(object)
}

fn drawing_target<'a>(
    link: &cadmpeg_ir::ReferenceSelection,
    objects: &BTreeMap<&str, Option<&'a str>>,
) -> Option<&'a str> {
    if !matches!(link.target, cadmpeg_ir::ReferenceTarget::Unresolved)
        || link.native.as_ref()?.codec.as_str() != "fcstd"
    {
        return None;
    }
    objects.get(link.native_text()?).copied().flatten()
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: [f64; 3]) -> Option<[f64; 3]> {
    let length = dot(a, a).sqrt();
    (length.is_finite() && length > 1e-12).then(|| [a[0] / length, a[1] / length, a[2] / length])
}

/// The scale as `paper:model` text within SolidCraft's 1:100000 to 1000:1.
pub fn scale_text(scale: f64) -> Option<String> {
    if !scale.is_finite() || !(1e-5..=1000.0).contains(&scale) {
        return None;
    }
    let trimmed = |value: f64| {
        let text = format!("{value:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    Some(if scale >= 1.0 {
        format!("{}:1", trimmed(scale))
    } else {
        format!("1:{}", trimmed(1.0 / scale))
    })
}

/// Reads the pages of a FreeCAD TechDraw drawing into a plan of sheets and views, recording
/// everything it leaves out in `report` under the codes in [`code`].
pub fn plan(model: &Model, report: &mut Report) -> Plan {
    plan_with(model, report, Options::default())
}

/// [`plan`] with rollout settings.
pub fn plan_with(model: &Model, report: &mut Report, options: Options) -> Plan {
    plan_records(
        &model.ir.model.drawings,
        &model.ir.model.semantic_annotations,
        report,
        options,
    )
}

/// The scale a view is drawn at: the page's when the view (or its projection group) follows
/// the page, else its own, else its group's.
fn effective_scale(drawing: &Drawing, group: Option<&Drawing>, page: &Drawing) -> Option<f64> {
    let follows_page = |d: &Drawing| d.scale_from == Some(cadmpeg_ir::drawings::ScaleFrom::Sheet);
    let from_page = follows_page(drawing) || group.is_some_and(follows_page);
    let page_scale = page.scale.filter(|_| from_page).map(|s| s.get());
    page_scale
        .or_else(|| drawing.scale.map(|s| s.get()))
        .or_else(|| group.and_then(|g| g.scale).map(|s| s.get()))
}

fn plan_records(
    drawings: &[Drawing],
    semantic_annotations: &[cadmpeg_ir::semantic_annotations::SemanticAnnotation],
    report: &mut Report,
    options: Options,
) -> Plan {
    let mut plan = Plan::default();
    if drawings.len() > MAX_OBJECTS {
        report.push_coded(
            Severity::Dropped,
            "drawing",
            code::LIMIT,
            format!(
                "the file has {} drawing objects; Dutchman reads up to {MAX_OBJECTS}",
                drawings.len()
            ),
        );
        return plan;
    }
    let mut pages: Vec<_> = drawings
        .iter()
        .filter(|d| d.kind == DrawingKind::Page)
        .collect();
    plan.sheets_read = pages.len();
    if pages.len() > MAX_SHEETS {
        report.push_coded(
            Severity::Dropped,
            "drawing",
            code::LIMIT,
            format!(
                "the file has {} pages; Dutchman reads the first {MAX_SHEETS}",
                pages.len()
            ),
        );
        pages.truncate(MAX_SHEETS);
    }
    let by_id: BTreeMap<_, _> = drawings.iter().map(|d| (d.id.as_str(), d)).collect();
    let mut objects = BTreeMap::new();
    for drawing in drawings {
        objects
            .entry(name(drawing))
            .and_modify(|target| *target = None)
            .or_insert(Some(drawing.id.as_str()));
    }
    // Keep ambiguous semantic records unresolved rather than silently picking one.
    let mut annotations = BTreeMap::new();
    for annotation in semantic_annotations.iter().take(MAX_OBJECTS) {
        annotations
            .entry(annotation.object.as_str())
            .and_modify(|record| *record = None)
            .or_insert(Some(annotation));
    }
    if semantic_annotations.len() > MAX_OBJECTS {
        report.push_coded(
            Severity::Dropped,
            "drawing",
            code::LIMIT,
            "the file has too many semantic annotations; only the first 100000 were considered",
        );
    }
    let mut views_total = 0_usize;
    let mut source_noted = false;
    let mut style_noted = false;
    for page in pages {
        let sheet = page.sheet.as_ref().or_else(|| {
            page.template
                .as_ref()
                .and_then(|id| by_id.get(id.as_str()))
                .and_then(|template| template.sheet.as_ref())
        });
        let mut sheet_plan = SheetPlan {
            name: name(page).to_owned(),
            size_mm: sheet.map(|s| [s.width_mm.get(), s.height_mm.get()]),
            views: Vec::new(),
            notes: Vec::new(),
        };
        if sheet_plan.size_mm.is_none() {
            report.push_coded(
                Severity::Degraded,
                name(page),
                code::SHEET_SIZE_ASSUMED,
                "the page has no paper size in the file; A4 landscape was used",
            );
        }
        if page.template.is_some() {
            report.push_coded(
                Severity::Degraded,
                name(page),
                code::TEMPLATE_NOT_CARRIED,
                "the page's template (border and title block) is not carried; SolidCraft's own border and title block are used",
            );
        }
        let mut queue: Vec<(&str, [f64; 2], Option<&Drawing>)> =
            vec![(page.id.as_str(), [0.0_f64, 0.0], None)];
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        while let Some((id, offset, group)) = queue.pop() {
            if !visited.insert(id) || visited.len() > MAX_OBJECTS {
                continue;
            }
            let Some(drawing) = by_id.get(id).copied() else {
                continue;
            };
            order.push((drawing, offset, group));
            // cadmpeg states the drawing records a page shows or a view collection holds as
            // typed ids; they take the place of the Views link list.
            for target in drawing.views.iter().rev() {
                if drawing.kind == DrawingKind::Projection {
                    let [x, y] = drawing.position.map_or([0.0, 0.0], |p| p.get());
                    queue.push((
                        target.as_str(),
                        [offset[0] + x, offset[1] + y],
                        Some(drawing),
                    ));
                } else {
                    queue.push((target.as_str(), offset, None));
                }
            }
            for link in drawing
                .relationships
                .get("Group")
                .into_iter()
                .flatten()
                .rev()
            {
                if let Some(target) = drawing_target(link, &objects) {
                    queue.push((target, offset, None));
                }
            }
        }
        // Projection group members, as (view index on this sheet, group), and each written
        // view's index by its drawing id.
        let mut members: Vec<(usize, &Drawing)> = Vec::new();
        let mut index_of: BTreeMap<&str, usize> = BTreeMap::new();
        for (drawing, offset, group) in order {
            match drawing.kind {
                DrawingKind::Page | DrawingKind::Template => {}
                DrawingKind::Dimension => {
                    plan.dimensions_read += 1;
                    let reason = match annotations.get(drawing.object.as_str()) {
                        None => "the dimension has no semantic annotation record; associative dimensions are not supported yet",
                        Some(None) => "the dimension has multiple semantic annotation records; choosing an association is not supported yet",
                        Some(Some(annotation)) if annotation.references.is_empty() =>
                            "the dimension has no model references; a saved measurement or paper anchors cannot make an associative dimension",
                        Some(Some(_)) =>
                            "the dimension has source references, but mapping them to saved SolidCraft geometry names is not supported yet; the dimension was left out",
                    };
                    report.push_coded(
                        Severity::Dropped,
                        name(drawing),
                        code::DIMENSION_UNSUPPORTED,
                        reason,
                    );
                }
                DrawingKind::Annotation => {
                    plan.annotations_read += 1;
                    if let Some(note) = note_plan(drawing, offset, &annotations, report) {
                        if !style_noted {
                            style_noted = true;
                            report.push_coded(
                                Severity::Info,
                                "drawing",
                                code::NOTE_STYLE_NOT_CARRIED,
                                "notes are written in SolidCraft's drawing font, centered on their source position; their font, color, line spacing, and style are not carried, and a capital letter is 0.7 of the source text size",
                            );
                        }
                        sheet_plan.notes.push(note);
                    }
                }
                DrawingKind::Balloon
                | DrawingKind::Symbol
                | DrawingKind::Image
                | DrawingKind::Leader => {
                    plan.annotations_read += 1;
                    let reason = match drawing.kind {
                        DrawingKind::Balloon => "balloons and their item associations are not supported yet; the balloon was left out",
                        DrawingKind::Symbol => "manufacturing symbols are not supported yet; the symbol was left out",
                        DrawingKind::Image => "drawing images are not supported yet; the image was left out",
                        _ => "leaders and their model associations are not supported yet; the leader was left out",
                    };
                    report.push_coded(
                        Severity::Dropped,
                        name(drawing),
                        code::ANNOTATION_UNSUPPORTED,
                        reason,
                    );
                }
                DrawingKind::Other => {}
                DrawingKind::Section | DrawingKind::Detail => {
                    plan.views_read += 1;
                    let slot = if drawing.kind == DrawingKind::Section {
                        2
                    } else {
                        3
                    };
                    if let Some(count) = plan.by_kind.get_mut(slot) {
                        *count += 1;
                    }
                    report.push_coded(
                        Severity::Dropped,
                        name(drawing),
                        code::VIEW_UNSUPPORTED_KIND,
                        "section and detail views are not written yet; the view is left out",
                    );
                }
                DrawingKind::View | DrawingKind::Projection => {
                    let is_group =
                        drawing.kind == DrawingKind::Projection && !drawing.views.is_empty();
                    if is_group {
                        continue;
                    }
                    plan.views_read += 1;
                    let slot = usize::from(drawing.kind == DrawingKind::Projection);
                    if let Some(count) = plan.by_kind.get_mut(slot) {
                        *count += 1;
                    }
                    views_total += 1;
                    if views_total > MAX_VIEWS {
                        continue;
                    }
                    let Some(direction) = drawing
                        .direction
                        .map(|d| *d.as_raw())
                        .and_then(unit)
                        .map(|d| [-d[0], -d[1], -d[2]])
                    else {
                        report.push_coded(
                            Severity::Dropped,
                            name(drawing),
                            code::VIEW_NO_DIRECTION,
                            "the view has no projection direction in the file; it is left out",
                        );
                        continue;
                    };
                    // The paper's right is the view's x direction; up is the view normal
                    // (toward the viewer) crossed with it.
                    let toward_viewer = [-direction[0], -direction[1], -direction[2]];
                    let up = drawing
                        .x_direction
                        .map(|x| *x.as_raw())
                        .and_then(unit)
                        .and_then(|x| unit(cross(toward_viewer, x)))
                        .filter(|up| dot(*up, direction).abs() < 0.999);
                    let up = if let Some(up) = up {
                        up
                    } else {
                        report.push_coded(
                            Severity::Info,
                            name(drawing),
                            code::VIEW_UP_ASSUMED,
                            "the view's up direction is not in the file; the model's Z axis (or Y for a view along Z) is up",
                        );
                        let hint = if direction[2].abs() > 0.99 {
                            [0.0, 1.0, 0.0]
                        } else {
                            [0.0, 0.0, 1.0]
                        };
                        let k = dot(hint, direction);
                        unit([
                            hint[0] - k * direction[0],
                            hint[1] - k * direction[1],
                            hint[2] - k * direction[2],
                        ])
                        .unwrap_or([0.0, 0.0, 1.0])
                    };
                    if drawing.perspective.is_some() {
                        report.push_coded(
                            Severity::Degraded,
                            name(drawing),
                            code::VIEW_PERSPECTIVE_DROPPED,
                            "perspective drawing views are not supported yet; the view is drawn orthographic from the same direction",
                        );
                    }
                    let member = drawing.kind == DrawingKind::Projection && group.is_some();
                    let source_scale = if options.effective_scale {
                        let found = effective_scale(drawing, group.filter(|_| member), page);
                        if found.is_none() {
                            report.push_coded(
                                Severity::Degraded,
                                name(drawing),
                                code::VIEW_SCALE_MISSING,
                                "the view's scale is not in the file; SolidCraft chooses its scale",
                            );
                        }
                        found
                    } else {
                        drawing.scale.map(|s| s.get())
                    };
                    let scale = source_scale.and_then(|s| {
                        let text = scale_text(s);
                        if text.is_none() {
                            report.push_coded(
                                Severity::Degraded,
                                name(drawing),
                                code::VIEW_SCALE_FITTED,
                                format!("the scale {s} is outside SolidCraft's 1:100000 to 1000:1; the view is fitted to the sheet"),
                            );
                        }
                        text
                    });
                    let rotation = drawing
                        .rotation
                        .map(|r| r.get())
                        .filter(|r| r.is_finite() && r.abs() > 1e-9);
                    let up = match rotation {
                        // A view of its own turns on the page: its image turns counterclockwise
                        // by the rotation, so the model direction now shown as up is the old up
                        // turned toward the paper's right.
                        Some(angle) if !member => {
                            let right = cross(direction, up);
                            let (sin, cos) = angle.sin_cos();
                            unit([
                                cos * up[0] + sin * right[0],
                                cos * up[1] + sin * right[1],
                                cos * up[2] + sin * right[2],
                            ])
                            .unwrap_or(up)
                        }
                        Some(_) => {
                            report.push_coded(
                                Severity::Dropped,
                                name(drawing),
                                code::VIEW_ROTATION_DROPPED,
                                "the view's rotation on the page is not carried",
                            );
                            up
                        }
                        None => up,
                    };
                    if !source_noted {
                        source_noted = true;
                        report.push_coded(
                            Severity::Info,
                            "drawing",
                            code::VIEW_SOURCE_WHOLE_MODEL,
                            "each view draws the whole converted model; the objects a view named in the source are not carried",
                        );
                    }
                    let [x, y] = drawing.position.map_or([0.0, 0.0], |p| p.get());
                    let index = sheet_plan.views.len();
                    index_of.insert(drawing.id.as_str(), index);
                    if let Some(group) = group.filter(|_| drawing.kind == DrawingKind::Projection) {
                        members.push((index, group));
                    }
                    sheet_plan.views.push(ViewPlan {
                        name: name(drawing).to_owned(),
                        position_mm: [offset[0] + x, offset[1] + y],
                        scale,
                        direction,
                        up,
                        projected: None,
                    });
                }
            }
        }
        link_projections(
            &mut sheet_plan,
            &members,
            &index_of,
            page,
            &objects,
            &mut plan.projection,
            report,
        );
        plan.sheets.push(sheet_plan);
    }
    plan
}

/// The note a free text annotation is written as, or `None` with the reason in `report`.
fn note_plan(
    drawing: &Drawing,
    offset: [f64; 2],
    annotations: &BTreeMap<&str, Option<&cadmpeg_ir::semantic_annotations::SemanticAnnotation>>,
    report: &mut Report,
) -> Option<NotePlan> {
    let mut drop = |code: &str, why: &str| {
        report.push_coded(Severity::Dropped, name(drawing), code, why.to_owned());
        None
    };
    if drawing
        .runtime_type
        .as_deref()
        .is_some_and(|t| t.contains("RichAnno"))
    {
        return drop(
            code::ANNOTATION_UNSUPPORTED,
            "rich text annotations are not supported yet; the annotation was left out",
        );
    }
    let record = match annotations.get(drawing.object.as_str()) {
        None => {
            return drop(
                code::NOTE_NOT_WRITTEN,
                "the note's text was not read from the file; the note was left out",
            )
        }
        Some(None) => {
            return drop(
                code::NOTE_NOT_WRITTEN,
                "the note has more than one text record; choosing one is not supported yet, so the note was left out",
            )
        }
        Some(Some(record)) => record,
    };
    let Some([x, y]) = drawing.position.map(|p| p.get()) else {
        return drop(
            code::NOTE_NOT_WRITTEN,
            "the note has no position on the page in the file; it was left out",
        );
    };
    let text = record
        .text
        .iter()
        .map(|line| line.replace('\r', ""))
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return drop(
            code::NOTE_NOT_WRITTEN,
            "the note has no text; it was left out",
        );
    }
    if text.chars().count() > MAX_NOTE_CHARS {
        return drop(
            code::NOTE_NOT_WRITTEN,
            "notes longer than 10000 characters are not supported yet; the note was left out",
        );
    }
    if drawing.rotation.is_some_and(|r| r.get().abs() > 1e-9) {
        report.push_coded(
            Severity::Degraded,
            name(drawing),
            code::NOTE_ROTATION_DROPPED,
            "the note's rotation on the page is not carried; it is written level",
        );
    }
    let cap_mm = record
        .text_style
        .height
        .map(|h| (h.get() * CAP_PER_EM).clamp(0.5, 100.0))
        .filter(|c| c.is_finite());
    Some(NotePlan {
        name: name(drawing).to_owned(),
        position_mm: [offset[0] + x, offset[1] + y],
        text,
        cap_mm,
    })
}

fn negated(a: [f64; 3]) -> [f64; 3] {
    [-a[0], -a[1], -a[2]]
}

/// Whether two unit vectors point the same way.
fn same(a: [f64; 3], b: [f64; 3]) -> bool {
    dot(a, b) > 0.9999
}

/// The side of `parent` that `view` sits on when it is projected from it in `angle`, or why it
/// cannot be: its direction must be the parent's turned a quarter turn left, right, up or down,
/// with the frame that turn gives, and its place on the side the angle puts that direction.
fn side_of(parent: &ViewPlan, view: &ViewPlan, angle: Angle) -> Result<Side, &'static str> {
    let up = parent.up;
    let right = cross(parent.direction, up);
    // The side in third-angle projection, and whether the turn keeps the parent's up.
    let (third, keeps_up) = if same(view.direction, negated(right)) {
        (Side::Right, true)
    } else if same(view.direction, right) {
        (Side::Left, true)
    } else if same(view.direction, negated(up)) {
        (Side::Above, false)
    } else if same(view.direction, up) {
        (Side::Below, false)
    } else {
        return Err("it does not look at the model from the left, right, top, or bottom of its group's front view");
    };
    let turned = if keeps_up {
        !same(view.up, up)
    } else {
        !same(cross(view.direction, view.up), right)
    };
    if turned {
        return Err("it is turned on the paper from the way its group's front view projects it");
    }
    let side = match (angle, third) {
        (Angle::Third, side) => side,
        (Angle::First, Side::Right) => Side::Left,
        (Angle::First, Side::Left) => Side::Right,
        (Angle::First, Side::Above) => Side::Below,
        (Angle::First, Side::Below) => Side::Above,
    };
    let dx = view.position_mm[0] - parent.position_mm[0];
    let dy = view.position_mm[1] - parent.position_mm[1];
    let placed = match side {
        Side::Right => dx > 0.0,
        Side::Left => dx < 0.0,
        Side::Above => dy > 0.0,
        Side::Below => dy < 0.0,
    };
    if placed {
        Ok(side)
    } else {
        Err("it is not on the side of its group's front view that its direction takes in the projection angle")
    }
}

/// Links each projection group member of a sheet to its group's anchor (front) view, so it is
/// written as a projected view, and settles the drawing's projection angle from the first group
/// that has one. A member that cannot be linked stays a view of its own, with the reason noted.
fn link_projections(
    sheet: &mut SheetPlan,
    members: &[(usize, &Drawing)],
    index_of: &BTreeMap<&str, usize>,
    page: &Drawing,
    objects: &BTreeMap<&str, Option<&str>>,
    projection: &mut Option<Angle>,
    report: &mut Report,
) {
    let mut groups: Vec<(&Drawing, Vec<usize>)> = Vec::new();
    for (index, group) in members {
        match groups.iter_mut().find(|(g, _)| g.id == group.id) {
            Some((_, indexes)) => indexes.push(*index),
            None => groups.push((group, vec![*index])),
        }
    }
    let angle_of = |angle: cadmpeg_ir::drawings::ProjectionAngle| match angle {
        cadmpeg_ir::drawings::ProjectionAngle::First => Angle::First,
        cadmpeg_ir::drawings::ProjectionAngle::Third => Angle::Third,
    };
    for (group, indexes) in groups {
        let anchor = group
            .relationships
            .get("Anchor")
            .and_then(|links| links.first())
            .and_then(|link| drawing_target(link, objects))
            .and_then(|id| index_of.get(id).copied())
            .filter(|anchor| indexes.contains(anchor));
        let parent = anchor.and_then(|anchor| sheet.views.get(anchor).cloned());
        // The group's own angle, else its page's, else the one its views are placed in.
        let group_angle = group
            .projection
            .or(page.projection)
            .map(angle_of)
            .or_else(|| {
                let parent = parent.as_ref()?;
                indexes.iter().find_map(|index| {
                    let view = sheet.views.get(*index)?;
                    [Angle::Third, Angle::First]
                        .into_iter()
                        .find(|angle| side_of(parent, view, *angle).is_ok())
                })
            });
        for index in indexes {
            if Some(index) == anchor {
                continue;
            }
            let outcome = match (&parent, group_angle) {
                (None, _) => Err("its group's front view is not written"),
                (Some(_), None) => Err("its place does not give the projection angle"),
                (Some(parent), Some(angle)) => {
                    let drawing_angle = projection.unwrap_or(angle);
                    if angle == drawing_angle {
                        sheet
                            .views
                            .get(index)
                            .ok_or("the view is not written")
                            .and_then(|view| side_of(parent, view, angle))
                    } else {
                        Err("its group uses the other projection angle than the drawing; a SolidCraft drawing takes one angle")
                    }
                }
            };
            let Some(view) = sheet.views.get_mut(index) else {
                continue;
            };
            match (outcome, anchor, group_angle) {
                (Ok(side), Some(parent), Some(angle)) => {
                    *projection = Some(projection.unwrap_or(angle));
                    view.projected = Some(Projected { parent, side });
                }
                (Err(why), ..) => report.push_coded(
                    Severity::Info,
                    view.name.clone(),
                    code::VIEW_WRITTEN_AS_BASE,
                    format!("the view is written as a view of its own, not projected from its group's front view: {why}"),
                ),
                _ => {}
            }
        }
    }
}

/// The loss stage the drawing codes are recorded at.
pub const STAGE: Stage = Stage::Map;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_are_paper_to_model_text() {
        assert_eq!(scale_text(1.0).as_deref(), Some("1:1"));
        assert_eq!(scale_text(0.5).as_deref(), Some("1:2"));
        assert_eq!(scale_text(2.0).as_deref(), Some("2:1"));
        assert_eq!(scale_text(0.4).as_deref(), Some("1:2.5"));
        assert_eq!(scale_text(0.0), None);
        assert_eq!(scale_text(5000.0), None);
    }

    #[test]
    fn dwg_versions_are_named_from_the_magic() {
        let sniff = sniff_bytes(Format::DwgDrawing, b"AC1032\0\0\0\0\0", 11);
        assert_eq!(sniff.family, "dwg");
        assert_eq!(sniff.version.as_deref(), Some("AC1032"));
        assert_eq!(sniff.version_name, Some("AutoCAD 2018"));
        assert!(sniff.matches_suffix);
    }

    #[test]
    fn content_is_checked_against_the_suffix() {
        let cfb = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0];
        assert!(sniff_bytes(Format::InventorDrawing, &cfb, 10).matches_suffix);
        assert!(!sniff_bytes(Format::DwgDrawing, b"hello", 5).matches_suffix);
        assert!(!sniff_bytes(Format::SolidEdgeDrawing, &cfb, 10).matches_suffix);
        let mut dft = cfb.to_vec();
        dft.extend("SolidEdge".encode_utf16().flat_map(u16::to_le_bytes));
        let sniff = sniff_bytes(Format::SolidEdgeDrawing, &dft, 30);
        assert!(sniff.matches_suffix && sniff.solid_edge_draft);
        assert!(sniff_bytes(Format::DxfDrawing, b"  0\nSECTION\n  2\nHEADER\n", 20).matches_suffix);
    }

    use cadmpeg_core::text::NonBlankString;
    use cadmpeg_ir::design::names::{CodecId, NativeName, NativeNameValue};
    use cadmpeg_ir::drawings::{DrawingId, ProjectionAngle};
    use cadmpeg_ir::ids::Identity;
    use cadmpeg_ir::scalar::{PositiveLength, PositiveReal};
    use cadmpeg_ir::units::{FiniteVector, NonzeroVector};
    use cadmpeg_ir::ReferenceSelection;

    fn link(target: &str) -> ReferenceSelection {
        ReferenceSelection::unresolved(NativeName {
            codec: CodecId::new("fcstd").unwrap(),
            value: NativeNameValue::Text(NonBlankString::new(target).unwrap()),
        })
    }

    fn object(name: &str, kind: DrawingKind) -> Drawing {
        Drawing::new(
            DrawingId::mint(format!("fcstd:model:drawing#{name}:entity")).unwrap(),
            Identity::new(format!("fcstd:model:object#{name}")).unwrap(),
            kind,
            Some("TechDraw::Synthetic".to_owned()),
            None,
        )
    }

    /// The typed ids cadmpeg states for a page's or a group's `Views`.
    fn hold(drawing: &mut Drawing, names: &[&str]) {
        drawing.views = names
            .iter()
            .map(|n| DrawingId::mint(format!("fcstd:model:drawing#{n}:entity")).unwrap())
            .collect();
    }

    fn links(drawing: &mut Drawing, role: &str, targets: &[&str]) {
        drawing.relationships.insert(
            NonBlankString::new(role).unwrap(),
            targets.iter().map(|t| link(t)).collect(),
        );
    }

    /// A projection group member: `toward` is TechDraw's direction (toward the viewer) and `x`
    /// the paper's right in the model.
    fn member(name: &str, toward: [f64; 3], x: [f64; 3], at: [f64; 2]) -> Drawing {
        let mut view = object(name, DrawingKind::Projection);
        view.direction = NonzeroVector::new(toward);
        view.x_direction = NonzeroVector::new(x);
        view.position = FiniteVector::new(at);
        view.scale = PositiveReal::new(0.5);
        view
    }

    const FRONT: ([f64; 3], [f64; 3]) = ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0]);
    const RIGHT: ([f64; 3], [f64; 3]) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    const LEFT: ([f64; 3], [f64; 3]) = ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
    const TOP: ([f64; 3], [f64; 3]) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);

    /// A page holding one projection group at (150, 100) anchored on `Front` at its origin, and
    /// the group's other members.
    fn group_model(angle: Option<ProjectionAngle>, others: Vec<Drawing>) -> Model {
        let mut page = object("Page", DrawingKind::Page);
        hold(&mut page, &["Group"]);
        let mut group = object("Group", DrawingKind::Projection);
        group.position = FiniteVector::new([150.0, 100.0]);
        group.projection = angle;
        group.scale = PositiveReal::new(0.5);
        let mut names = vec!["Front"];
        names.extend(others.iter().map(name));
        hold(&mut group, &names);
        links(&mut group, "Anchor", &["Front"]);
        let front = member("Front", FRONT.0, FRONT.1, [0.0, 0.0]);
        let mut model = Model {
            ir: cadmpeg_ir::CadIr::empty(),
            fidelity: None,
            name: "synthetic".to_owned(),
            source_file: None,
            assembly: None,
            source_step: None,
            configuration_geometry: Default::default(),
            merge_bodies: false,
            openscad: None,
        };
        let drawings = &mut model.ir.model.drawings;
        drawings.extend([page, group, front]);
        drawings.extend(others);
        model
    }

    fn view<'a>(plan: &'a Plan, name: &str) -> &'a ViewPlan {
        plan.sheets[0]
            .views
            .iter()
            .find(|v| v.name == name)
            .unwrap()
    }

    fn codes<'a>(report: &'a Report, subject: &str) -> Vec<&'a str> {
        report
            .losses()
            .iter()
            .filter(|loss| loss.subject == subject)
            .filter_map(|loss| loss.code.as_deref())
            .collect()
    }

    fn front_index(plan: &Plan) -> usize {
        plan.sheets[0]
            .views
            .iter()
            .position(|v| v.name == "Front")
            .unwrap()
    }

    #[test]
    fn annotation_losses_name_each_object_and_distinguish_missing_associations() {
        use cadmpeg_ir::semantic_annotations::{
            SemanticAnnotation, SemanticAnnotationId, SemanticAnnotationKind,
        };
        let mut model = group_model(
            None,
            vec![
                object("Missing", DrawingKind::Dimension),
                object("Measured", DrawingKind::Dimension),
                object("Referenced", DrawingKind::Dimension),
                object("Balloon", DrawingKind::Balloon),
                object("Symbol", DrawingKind::Symbol),
            ],
        );
        for (name, references) in [
            ("Measured", vec![]),
            ("Referenced", vec![link("Body.Edge1")]),
        ] {
            let mut annotation = SemanticAnnotation::new(
                SemanticAnnotationId::mint(format!("synthetic:model:annotation#{name}")).unwrap(),
                Identity::new(format!("fcstd:model:object#{name}")).unwrap(),
                SemanticAnnotationKind::Dimension,
                None,
                None,
            );
            annotation.value = cadmpeg_ir::scalar::FiniteReal::new(12.0);
            if !references.is_empty() {
                annotation
                    .references
                    .insert(NonBlankString::new("References2D").unwrap(), references);
            }
            model.ir.model.semantic_annotations.push(annotation);
        }
        let mut report = Report::default();
        let result = plan(&model, &mut report);
        assert_eq!((result.dimensions_read, result.annotations_read), (3, 2));
        for item in ["Missing", "Measured", "Referenced"] {
            assert_eq!(codes(&report, item), [code::DIMENSION_UNSUPPORTED]);
        }
        for item in ["Balloon", "Symbol"] {
            assert_eq!(codes(&report, item), [code::ANNOTATION_UNSUPPORTED]);
        }
        let message = |item: &str| {
            report
                .losses()
                .iter()
                .find(|loss| loss.subject == item)
                .unwrap()
                .detail
                .as_str()
        };
        assert!(message("Missing").contains("no semantic annotation"));
        assert!(message("Measured").contains("no model references"));
        assert!(message("Referenced").contains("saved SolidCraft geometry names"));
        assert!(message("Balloon").contains("item associations"));
        assert!(message("Symbol").contains("manufacturing symbols"));
    }

    fn text_record(name: &str, lines: &[&str], size: Option<f64>) -> SemanticAnnotation {
        let mut record = SemanticAnnotation::new(
            SemanticAnnotationId::mint(format!("synthetic:model:annotation#{name}")).unwrap(),
            Identity::new(format!("fcstd:model:object#{name}")).unwrap(),
            SemanticAnnotationKind::Text,
            Some("TechDraw::DrawViewAnnotation".to_owned()),
            None,
        );
        record.text = lines.iter().map(|l| (*l).to_owned()).collect();
        record.text_style.height = size.and_then(cadmpeg_ir::scalar::PositiveLength::new);
        record
    }

    fn note(name: &str, at: [f64; 2]) -> Drawing {
        let mut drawing = object(name, DrawingKind::Annotation);
        drawing.position = FiniteVector::new(at);
        drawing
    }

    use cadmpeg_ir::semantic_annotations::{
        SemanticAnnotation, SemanticAnnotationId, SemanticAnnotationKind,
    };

    #[test]
    fn free_text_annotations_become_notes_on_their_sheet() {
        let mut rotated = note("Rotated", [10.0, 20.0]);
        rotated.rotation = cadmpeg_ir::scalar::Angle::new(0.5);
        let mut model = group_model(
            None,
            vec![
                note("Note", [5.0, -10.0]),
                rotated,
                note("Untexted", [0.0, 0.0]),
                note("Blank", [0.0, 0.0]),
                object("Unplaced", DrawingKind::Annotation),
                note("Twice", [0.0, 0.0]),
            ],
        );
        let records = &mut model.ir.model.semantic_annotations;
        records.push(text_record(
            "Note",
            &["MATERIAL: STEEL\r", "Break edges"],
            Some(5.0),
        ));
        records.push(text_record("Rotated", &["Turned"], None));
        records.push(text_record("Blank", &["  ", ""], Some(5.0)));
        records.push(text_record("Unplaced", &["Somewhere"], Some(5.0)));
        records.push(text_record("Twice", &["One"], None));
        records.push(text_record("Twice", &["Two"], None));
        let mut report = Report::default();
        let result = plan(&model, &mut report);
        assert_eq!(result.annotations_read, 6);
        let notes = &result.sheets[0].notes;
        assert_eq!(notes.len(), 2);
        let first = notes.iter().find(|n| n.name == "Note").unwrap();
        // The group's place on the page carries its members' notes with it.
        assert_eq!(first.position_mm, [155.0, 90.0]);
        assert_eq!(first.text, "MATERIAL: STEEL\nBreak edges");
        assert!((first.cap_mm.unwrap() - 3.5).abs() < 1e-9);
        let turned = notes.iter().find(|n| n.name == "Rotated").unwrap();
        assert_eq!(turned.cap_mm, None);
        assert_eq!(codes(&report, "Rotated"), [code::NOTE_ROTATION_DROPPED]);
        for item in ["Untexted", "Blank", "Unplaced", "Twice"] {
            assert_eq!(codes(&report, item), [code::NOTE_NOT_WRITTEN], "{item}");
        }
        assert_eq!(codes(&report, "Note"), Vec::<&str>::new());
        let style = codes(&report, "drawing");
        assert_eq!(
            style
                .iter()
                .filter(|c| **c == code::NOTE_STYLE_NOT_CARRIED)
                .count(),
            1
        );
    }

    #[test]
    fn rich_text_annotations_are_left_out() {
        let mut rich = note("Rich", [0.0, 0.0]);
        rich.runtime_type = Some("TechDraw::DrawRichAnno".to_owned());
        let mut model = group_model(None, vec![rich]);
        model
            .ir
            .model
            .semantic_annotations
            .push(text_record("Rich", &["<p>bold</p>"], Some(5.0)));
        let mut report = Report::default();
        let result = plan(&model, &mut report);
        assert_eq!(result.annotations_read, 1);
        assert!(result.sheets[0].notes.is_empty());
        assert_eq!(codes(&report, "Rich"), [code::ANNOTATION_UNSUPPORTED]);
        assert!(!codes(&report, "drawing").contains(&code::NOTE_STYLE_NOT_CARRIED));
    }

    /// A page at 1:10 holding a group that follows it (its members store the group's 1:2), a
    /// view of its own that follows it too, and a view with no scale in the file.
    fn page_scaled_model() -> Model {
        let mut model = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Right", RIGHT.0, RIGHT.1, [80.0, 0.0])],
        );
        let mut alone = object("Alone", DrawingKind::View);
        alone.direction = NonzeroVector::new(TOP.0);
        alone.x_direction = NonzeroVector::new(TOP.1);
        alone.scale = PositiveReal::new(2.0);
        alone.scale_from = Some(cadmpeg_ir::drawings::ScaleFrom::Sheet);
        let mut bare = object("Bare", DrawingKind::View);
        bare.direction = NonzeroVector::new(FRONT.0);
        bare.x_direction = NonzeroVector::new(FRONT.1);
        let drawings = &mut model.ir.model.drawings;
        for drawing in drawings.iter_mut() {
            match name(drawing) {
                "Page" => {
                    drawing.scale = PositiveReal::new(0.1);
                    hold(drawing, &["Group", "Alone", "Bare"]);
                }
                "Group" => drawing.scale_from = Some(cadmpeg_ir::drawings::ScaleFrom::Sheet),
                _ => {}
            }
        }
        drawings.extend([alone, bare]);
        model
    }

    fn scales(plan: &Plan) -> Vec<(&str, Option<&str>)> {
        plan.sheets[0]
            .views
            .iter()
            .map(|v| (v.name.as_str(), v.scale.as_deref()))
            .collect()
    }

    #[test]
    fn effective_scale_is_off_by_default() {
        let model = page_scaled_model();
        let mut by_default = Report::default();
        let mut off = Report::default();
        let default_plan = plan(&model, &mut by_default);
        assert_eq!(
            plan_with(&model, &mut off, Options::default()),
            default_plan
        );
        assert_eq!(format!("{off:?}"), format!("{by_default:?}"));
        assert_eq!(
            scales(&default_plan),
            [
                ("Front", Some("1:2")),
                ("Right", Some("1:2")),
                ("Alone", Some("2:1")),
                ("Bare", None),
            ]
        );
        assert!(!codes(&by_default, "Bare").contains(&code::VIEW_SCALE_MISSING));
    }

    #[test]
    fn effective_scale_follows_the_page_and_names_a_missing_scale() {
        let model = page_scaled_model();
        let mut report = Report::default();
        let plan = plan_with(
            &model,
            &mut report,
            Options {
                effective_scale: true,
            },
        );
        assert_eq!(
            scales(&plan),
            [
                ("Front", Some("1:10")),
                ("Right", Some("1:10")),
                ("Alone", Some("1:10")),
                ("Bare", None),
            ]
        );
        assert_eq!(codes(&report, "Bare"), [code::VIEW_SCALE_MISSING]);
        assert!(!codes(&report, "Front").contains(&code::VIEW_SCALE_MISSING));
    }

    #[test]
    fn effective_scale_falls_back_to_the_group() {
        let mut model = group_model(Some(ProjectionAngle::Third), Vec::new());
        for drawing in model.ir.model.drawings.iter_mut() {
            if name(drawing) == "Front" {
                drawing.scale = None;
            }
        }
        let settings = Options {
            effective_scale: true,
        };
        let mut report = Report::default();
        let plan = plan_with(&model, &mut report, settings);
        assert_eq!(view(&plan, "Front").scale.as_deref(), Some("1:2"));
        assert!(codes(&report, "Front").is_empty());
        // Without the page's scale, a view that follows the page keeps its own.
        let mut model = page_scaled_model();
        for drawing in model.ir.model.drawings.iter_mut() {
            if name(drawing) == "Page" {
                drawing.scale = None;
            }
        }
        let plan = plan_with(&model, &mut Report::default(), settings);
        assert_eq!(view(&plan, "Alone").scale.as_deref(), Some("2:1"));
    }

    #[test]
    fn perspective_loss_is_named_by_default() {
        let orthographic = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Far", RIGHT.0, RIGHT.1, [80.0, 0.0])],
        );
        let mut far = member("Far", RIGHT.0, RIGHT.1, [80.0, 0.0]);
        far.perspective = PositiveLength::new(400.0);
        let model = group_model(Some(ProjectionAngle::Third), vec![far]);
        let mut report = Report::default();
        let drawn = plan(&model, &mut report);
        // The view is still drawn, from the same direction and place.
        assert_eq!(drawn, plan(&orthographic, &mut Report::default()));
        assert_eq!(codes(&report, "Far"), [code::VIEW_PERSPECTIVE_DROPPED]);
        assert!(!codes(&report, "Front").contains(&code::VIEW_PERSPECTIVE_DROPPED));
    }

    #[test]
    fn third_angle_members_are_projected_from_the_anchor() {
        let mut top = member("Top", TOP.0, TOP.1, [0.0, 60.0]);
        top.scale = PositiveReal::new(1.0);
        let model = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Right", RIGHT.0, RIGHT.1, [80.0, 0.0]), top],
        );
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        assert_eq!(plan.projection, Some(Angle::Third));
        let parent = front_index(&plan);
        let front = view(&plan, "Front");
        assert_eq!(front.projected, None);
        assert_eq!(front.position_mm, [150.0, 100.0]);
        assert_eq!(front.scale.as_deref(), Some("1:2"));
        let right = view(&plan, "Right");
        assert_eq!(
            right.projected,
            Some(Projected {
                parent,
                side: Side::Right
            })
        );
        assert_eq!(right.position_mm, [230.0, 100.0]);
        // Same scale as the parent: inherited.
        assert_eq!(right.scale, front.scale);
        let top = view(&plan, "Top");
        assert_eq!(
            top.projected,
            Some(Projected {
                parent,
                side: Side::Above
            })
        );
        // A scale of its own, which the writer sets after projecting it.
        assert_eq!(top.scale.as_deref(), Some("1:1"));
        assert!(!codes(&report, "Right").contains(&code::VIEW_WRITTEN_AS_BASE));
        assert_eq!(plan.by_kind[1], 3);
    }

    #[test]
    fn first_angle_members_sit_on_the_other_side() {
        let model = group_model(
            Some(ProjectionAngle::First),
            vec![
                member("Right", RIGHT.0, RIGHT.1, [-80.0, 0.0]),
                member("Top", TOP.0, TOP.1, [0.0, -60.0]),
                member("Left", LEFT.0, LEFT.1, [80.0, 0.0]),
            ],
        );
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        assert_eq!(plan.projection, Some(Angle::First));
        let sides: Vec<_> = ["Right", "Top", "Left"]
            .iter()
            .map(|n| view(&plan, n).projected.map(|p| p.side))
            .collect();
        assert_eq!(
            sides,
            [Some(Side::Left), Some(Side::Below), Some(Side::Right)]
        );
    }

    #[test]
    fn the_angle_is_read_from_the_page_or_the_places() {
        let model = group_model(None, vec![member("Right", RIGHT.0, RIGHT.1, [-80.0, 0.0])]);
        let mut report = Report::default();
        assert_eq!(plan(&model, &mut report).projection, Some(Angle::First));

        let mut model = group_model(None, vec![member("Right", RIGHT.0, RIGHT.1, [80.0, 0.0])]);
        if let Some(page) = model.ir.model.drawings.first_mut() {
            page.projection = Some(ProjectionAngle::First);
        }
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        // The page says first angle, where a right view goes on the left: this one is not.
        assert_eq!(plan.projection, None);
        assert_eq!(view(&plan, "Right").projected, None);
        assert!(codes(&report, "Right").contains(&code::VIEW_WRITTEN_AS_BASE));
    }

    #[test]
    fn a_rotated_member_is_projected_and_its_rotation_noted() {
        let mut right = member("Right", RIGHT.0, RIGHT.1, [80.0, 0.0]);
        right.rotation = Some(cadmpeg_ir::scalar::Angle::QUARTER_TURN);
        let model = group_model(Some(ProjectionAngle::Third), vec![right]);
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        assert_eq!(
            view(&plan, "Right").projected.map(|p| p.side),
            Some(Side::Right)
        );
        assert!(codes(&report, "Right").contains(&code::VIEW_ROTATION_DROPPED));
    }

    /// A page holding one view of its own, `Front`, turned on the page by `turn` radians.
    fn turned_front(turn: f64) -> (Plan, Report) {
        let mut model = group_model(None, vec![]);
        let drawings = &mut model.ir.model.drawings;
        drawings.retain(|d| d.kind == DrawingKind::Page);
        if let Some(page) = drawings.first_mut() {
            hold(page, &["Front"]);
        }
        let mut front = member("Front", FRONT.0, FRONT.1, [100.0, 100.0]);
        front.kind = DrawingKind::View;
        front.rotation = Some(cadmpeg_ir::scalar::Angle::new(turn).unwrap());
        drawings.push(front);
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        (plan, report)
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
    }

    #[test]
    fn a_view_of_its_own_carries_its_rotation_in_its_up_direction() {
        // Turned a quarter turn counterclockwise, the front view's model X (the paper's right)
        // now points up the page.
        let (plan, report) = turned_front(std::f64::consts::FRAC_PI_2);
        let front = view(&plan, "Front");
        assert!(close(front.direction, [0.0, 1.0, 0.0]));
        assert!(close(front.up, [1.0, 0.0, 0.0]), "{:?}", front.up);
        assert!(!codes(&report, "Front").contains(&code::VIEW_ROTATION_DROPPED));
        // Turned 30 degrees clockwise, up leans toward the paper's left.
        let (plan, _) = turned_front(-std::f64::consts::FRAC_PI_6);
        let up = view(&plan, "Front").up;
        assert!(close(up, [-0.5, 0.0, 3f64.sqrt() / 2.0]), "{up:?}");
        // No rotation keeps the model's Z up.
        let (plan, _) = turned_front(0.0);
        assert!(close(view(&plan, "Front").up, [0.0, 0.0, 1.0]));
    }

    #[test]
    fn members_that_cannot_be_projected_stay_views_of_their_own() {
        let turned = member("Turned", RIGHT.0, [0.0, 0.0, 1.0], [80.0, 0.0]);
        let iso = member("Iso", [1.0, -1.0, 1.0], [1.0, 1.0, 0.0], [80.0, 80.0]);
        let model = group_model(Some(ProjectionAngle::Third), vec![turned, iso]);
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        assert_eq!(plan.projection, None);
        for name in ["Turned", "Iso"] {
            let view = view(&plan, name);
            assert_eq!(view.projected, None);
            assert_eq!(view.scale.as_deref(), Some("1:2"));
            assert!(codes(&report, name).contains(&code::VIEW_WRITTEN_AS_BASE));
        }
        assert_eq!(plan.sheets[0].views.len(), 3);
    }

    #[test]
    fn a_group_in_the_other_angle_is_written_as_views_of_their_own() {
        let mut model = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Right", RIGHT.0, RIGHT.1, [80.0, 0.0])],
        );
        let mut second = object("Second", DrawingKind::Projection);
        second.projection = Some(ProjectionAngle::First);
        second.position = FiniteVector::new([150.0, 250.0]);
        hold(&mut second, &["Front2", "Right2"]);
        links(&mut second, "Anchor", &["Front2"]);
        let drawings = &mut model.ir.model.drawings;
        if let Some(page) = drawings.first_mut() {
            hold(page, &["Group", "Second"]);
        }
        drawings.push(second);
        drawings.push(member("Front2", FRONT.0, FRONT.1, [0.0, 0.0]));
        drawings.push(member("Right2", RIGHT.0, RIGHT.1, [-80.0, 0.0]));
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        assert_eq!(plan.projection, Some(Angle::Third));
        assert!(view(&plan, "Right").projected.is_some());
        assert_eq!(view(&plan, "Right2").projected, None);
        assert!(codes(&report, "Right2").contains(&code::VIEW_WRITTEN_AS_BASE));
    }

    #[test]
    fn a_drawing_without_groups_has_no_projection_angle() {
        let mut model = group_model(None, vec![]);
        let drawings = &mut model.ir.model.drawings;
        drawings.retain(|d| d.kind == DrawingKind::Page);
        if let Some(page) = drawings.first_mut() {
            hold(page, &["Front"]);
        }
        let mut front = member("Front", FRONT.0, FRONT.1, [100.0, 100.0]);
        front.kind = DrawingKind::View;
        drawings.push(front);
        let mut report = Report::default();
        let plan = plan(&model, &mut report);
        assert_eq!(plan.projection, None);
        assert_eq!(view(&plan, "Front").projected, None);
        assert!(!codes(&report, "Front").contains(&code::VIEW_WRITTEN_AS_BASE));
    }

    #[cfg(feature = "design-port-tests")]
    fn scoped_view(model: &Model) -> crate::ir_read::ReadView {
        let mut document = crate::ir_wire::to_value(&model.ir).unwrap();
        document["design"] = serde_json::json!({"scopes": [{"definition": "part"}]});
        crate::ir_read::ReadView::from_test_document(document)
    }

    #[cfg(feature = "design-port-tests")]
    fn assert_scoped_parity(model: &Model) {
        let before = crate::ir_wire::to_value(&model.ir).unwrap();
        let mut baseline_report = Report::default();
        let baseline = plan(model, &mut baseline_report);
        let view = scoped_view(model);
        let result = scoped::read(&view, "part", |_| panic!("unexpected fallback"));
        assert_eq!(result.source, crate::ir_read::Source::Design);
        assert!(result.fallback.is_none());
        let read = result.rows.first().unwrap();
        assert_eq!(read.plan, baseline);
        assert_eq!(read.report.losses(), baseline_report.losses());
        assert_eq!(read.report.outcome(), baseline_report.outcome());
        assert_eq!(read.report.parts(), baseline_report.parts());
        assert_eq!(crate::ir_wire::to_value(&model.ir).unwrap(), before);
    }

    #[test]
    #[cfg(feature = "design-port-tests")]
    fn scoped_drawing_keeps_projection_groups_notes_dimensions_and_warnings() {
        for angle in [
            None,
            Some(ProjectionAngle::First),
            Some(ProjectionAngle::Third),
        ] {
            let mut rotated = member("Right", RIGHT.0, RIGHT.1, [80.0, 0.0]);
            rotated.rotation = Some(cadmpeg_ir::scalar::Angle::QUARTER_TURN);
            let mut model = group_model(
                angle,
                vec![
                    rotated,
                    object("Section", DrawingKind::Section),
                    object("Detail", DrawingKind::Detail),
                    object("Dimension", DrawingKind::Dimension),
                    object("Balloon", DrawingKind::Balloon),
                    note("Text", [10.0, 20.0]),
                    object("Unplaced", DrawingKind::Annotation),
                ],
            );
            model.ir.model.semantic_annotations.extend([
                text_record("Text", &["Synthetic note"], Some(5.0)),
                text_record("Unplaced", &["Unplaced note"], None),
            ]);
            assert_scoped_parity(&model);
        }
    }

    #[test]
    #[cfg(feature = "design-port-tests")]
    fn scoped_drawing_does_not_require_legacy_history_or_design_features() {
        let model = group_model(None, vec![]);
        let mut document = crate::ir_wire::to_value(&model.ir).unwrap();
        let model_rows = document["model"].as_object_mut().unwrap();
        for arena in ["features", "history_bodies", "parameters", "sketches"] {
            model_rows.remove(arena);
        }
        document["design"] = serde_json::json!({"scopes": [{"definition": "part"}]});
        let view = crate::ir_read::ReadView::from_test_document(document);
        let result = scoped::read(&view, "part", |_| panic!("unexpected fallback"));
        assert_eq!(result.source, crate::ir_read::Source::Design);
        assert_eq!(result.rows[0].plan.sheets.len(), 1);
        assert!(result.rows[0].report.outcome().is_none());
        assert!(result.rows[0].report.parts().is_empty());
    }

    #[test]
    #[cfg(feature = "design-port-tests")]
    fn scoped_drawing_refuses_the_whole_read_and_retains_the_reference_reason() {
        let mut model = group_model(None, vec![]);
        hold(&mut model.ir.model.drawings[0], &["Group", "Missing"]);
        let view = scoped_view(&model);
        let result = scoped::read(&view, "part", |_| {
            let mut report = Report::default();
            vec![scoped::Read {
                plan: plan(&model, &mut report),
                report,
            }]
        });
        assert_eq!(result.source, crate::ir_read::Source::Legacy);
        let Some(crate::ir_read::Fallback::Incomplete(reason)) = result.fallback else {
            panic!("expected a complete-read refusal");
        };
        assert!(reason.contains("Missing"));
        assert!(reason.contains("could not be resolved"));
        let mut report = Report::default();
        assert_eq!(result.rows[0].plan, plan(&model, &mut report));
        assert_eq!(result.rows[0].report.losses(), report.losses());
    }

    #[test]
    #[cfg(feature = "design-port-tests")]
    fn scoped_drawing_bounds_cycles_duplicates_and_depth() {
        let original = group_model(None, vec![]);
        for kind in ["cycle", "duplicate", "depth", "anchor", "cached_depth"] {
            let mut model = original.clone();
            match kind {
                "cycle" => hold(&mut model.ir.model.drawings[1], &["Page"]),
                "duplicate" => model
                    .ir
                    .model
                    .drawings
                    .push(model.ir.model.drawings[0].clone()),
                "anchor" => links(&mut model.ir.model.drawings[1], "Anchor", &["Missing"]),
                "cached_depth" => {
                    // Earlier IDs cache the tail first: depth still includes
                    // that tail when a later root reuses it.
                    for i in 0..130 {
                        let mut drawing = object(&format!("Z{i:03}"), DrawingKind::Other);
                        if i > 0 {
                            hold(&mut drawing, &[&format!("Z{:03}", i - 1)]);
                        }
                        model.ir.model.drawings.push(drawing);
                    }
                }
                _ => {
                    for i in 0..130 {
                        let mut drawing = object(&format!("Chain{i}"), DrawingKind::Other);
                        hold(&mut drawing, &[&format!("Chain{}", i + 1)]);
                        model.ir.model.drawings.push(drawing);
                    }
                    model
                        .ir
                        .model
                        .drawings
                        .push(object("Chain130", DrawingKind::Other));
                }
            }
            let result = scoped::read(&scoped_view(&model), "part", |_| vec![]);
            assert_eq!(result.source, crate::ir_read::Source::Legacy, "{kind}");
            assert!(matches!(
                result.fallback,
                Some(crate::ir_read::Fallback::Incomplete(_))
            ));
            assert!(result.rows.is_empty());
        }
    }

    #[cfg(feature = "design-port-tests")]
    #[test]
    fn scoped_drawing_names_ownership_and_configuration_fallbacks() {
        let model = group_model(None, vec![]);
        for (scopes, reason) in [
            (
                serde_json::json!([{"definition": "part"}, {"definition": "other"}]),
                "ownership across multiple scopes",
            ),
            (
                serde_json::json!([{"definition": "part", "active_configuration": "alternate"}]),
                "configuration overrides",
            ),
        ] {
            let mut document = crate::ir_wire::to_value(&model.ir).unwrap();
            document["design"] = serde_json::json!({"scopes": scopes});
            let view = crate::ir_read::ReadView::from_test_document(document);
            let result = scoped::read(&view, "part", |_| vec![]);
            assert_eq!(result.source, crate::ir_read::Source::Legacy);
            let Some(crate::ir_read::Fallback::Incomplete(actual)) = result.fallback else {
                panic!("expected a named ownership fallback");
            };
            assert!(actual.contains(reason), "{actual}");
            assert!(result.rows.is_empty());
        }
    }

    #[cfg(feature = "design-port-tests")]
    #[test]
    fn scoped_drawing_refuses_malformed_arenas_without_leaking_a_prefix() {
        let model = group_model(None, vec![]);
        for arena in ["drawings", "semantic_annotations"] {
            for value in [
                serde_json::json!({}),
                serde_json::json!(null),
                serde_json::json!(42),
            ] {
                let mut document = crate::ir_wire::to_value(&model.ir).unwrap();
                document["design"] = serde_json::json!({"scopes": [{"definition": "part"}]});
                document["model"][arena] = value;
                let view = crate::ir_read::ReadView::from_test_document(document);
                let result = scoped::read(&view, "part", |_| {
                    let mut report = Report::default();
                    vec![scoped::Read {
                        plan: plan(&model, &mut report),
                        report,
                    }]
                });
                assert_eq!(result.source, crate::ir_read::Source::Legacy);
                let Some(crate::ir_read::Fallback::Incomplete(reason)) = result.fallback else {
                    panic!("expected unreadable arena fallback");
                };
                assert!(reason.contains(arena), "{reason}");
                assert_eq!(result.rows.len(), 1);
                let mut report = Report::default();
                assert_eq!(result.rows[0].plan, plan(&model, &mut report));
                assert_eq!(result.rows[0].report.losses(), report.losses());
            }
        }
    }
}

/// Internal proof seam for downstream drawing writers; absent in normal builds.
#[cfg(feature = "design-port-tests")]
#[doc(hidden)]
pub mod design_port {
    pub use crate::ir_read::{Fallback, ReadView, ScopeRead, Source};
    use cadmpeg_ir::{drawings::Drawing, semantic_annotations::SemanticAnnotation};

    /// The pinned drawing records admitted as one complete scope.
    pub type Records = (Vec<Drawing>, Vec<SemanticAnnotation>);

    /// Do not project authoring coordinates into paper space.
    pub fn read(
        view: &ReadView,
        definition: &str,
        legacy: impl FnOnce() -> Vec<Records>,
    ) -> ScopeRead<Records, String> {
        view.read_design_first(
            definition,
            |_| legacy(),
            |scope, record| {
                let records = super::scoped::records(scope, record)?;
                if records.0.is_empty() {
                    Ok(Vec::new())
                } else {
                    Ok(vec![records])
                }
            },
        )
    }
}
