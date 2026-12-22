//! Drawing files: identifying them by content, and the neutral plan of the sheets and views
//! that can be read, which a writer turns into a SolidCraft drawing.
//!
//! Every drawing file gets a report. FreeCAD TechDraw pages are read into a [`Plan`];
//! the other drawing formats are identified here and reported as not decoded yet.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use cadmpeg_ir::drawings::{
    Drawing, DrawingDefinition, Placed, ProjectionAngle, ScaleFrom, ViewDerivation,
};
use cadmpeg_ir::pmi::{Placement, PmiAnnotation, PmiDefinition, Presentation, PresentationForm};

use crate::{Format, Model, Report, Severity, Stage};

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
/// The deepest chain of listings and offsets followed.
pub const MAX_DEPTH: usize = 128;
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

/// The name a drawing record has in its source: the object's name, else its label, else the
/// tail of its identity.
pub fn name(drawing: &Drawing) -> &str {
    let object = drawing
        .native_ref
        .as_ref()
        .map(|identity| identity.as_str())
        .or(drawing.name.as_deref())
        .unwrap_or(drawing.id.as_str());
    object.rsplit('#').next().unwrap_or(object)
}

/// The name an annotation record has in its source.
pub fn annotation_name(annotation: &PmiAnnotation) -> &str {
    let object = annotation
        .native_ref
        .as_ref()
        .map(|identity| identity.as_str())
        .or(annotation.name.as_deref())
        .unwrap_or(annotation.id.as_str());
    object.rsplit('#').next().unwrap_or(object)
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

/// A frame of a sheet: where its origin is on the sheet, and how far it is turned
/// counterclockwise, as the listings from the sheet down place it.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Where the frame's origin is on the sheet, in millimeters.
    pub origin: [f64; 2],
    /// How far the frame is turned counterclockwise, in radians.
    pub angle: f64,
}

impl Frame {
    /// The sheet's own frame.
    pub const SHEET: Frame = Frame {
        origin: [0.0, 0.0],
        angle: 0.0,
    };

    /// The point of this frame, on the sheet.
    pub fn apply(self, [x, y]: [f64; 2]) -> [f64; 2] {
        let (sin, cos) = self.angle.sin_cos();
        [
            self.origin[0] + cos * x - sin * y,
            self.origin[1] + sin * x + cos * y,
        ]
    }

    /// The frame of an item this frame lists.
    pub fn place(self, placed: &Placed) -> Frame {
        Frame {
            origin: self.apply(placed.position.map_or([0.0, 0.0], |p| p.get())),
            angle: self.angle + placed.rotation.map_or(0.0, |r| r.get()),
        }
    }
}

/// The records of a drawing arena by identity, and the first record that lists each.
pub struct Arena<'a> {
    /// The records by identity.
    pub by_id: BTreeMap<&'a str, &'a Drawing>,
    listed: BTreeMap<&'a str, (&'a Drawing, &'a Placed)>,
}

/// What a sheet, a projection group or a clip lists.
pub fn items(drawing: &Drawing) -> &[Placed] {
    match &drawing.definition {
        DrawingDefinition::Sheet(sheet) => &sheet.items,
        DrawingDefinition::ProjectionGroup(group) => &group.items,
        DrawingDefinition::Clip(clip) => &clip.items,
        _ => &[],
    }
}

impl<'a> Arena<'a> {
    /// Indexes the records of a drawing arena.
    pub fn new(drawings: &'a [Drawing]) -> Self {
        let mut listed = BTreeMap::new();
        for drawing in drawings {
            for placed in items(drawing) {
                listed
                    .entry(placed.drawing.as_str())
                    .or_insert((drawing, placed));
            }
        }
        Arena {
            by_id: drawings.iter().map(|d| (d.id.as_str(), d)).collect(),
            listed,
        }
    }

    /// The first record that lists `id`, and how it places it.
    pub fn listing(&self, id: &str) -> Option<(&'a Drawing, &'a Placed)> {
        self.listed.get(id).copied()
    }

    /// The sheet a record lies on, and its frame there, by the listings that lead to it.
    pub fn frame_of(&self, id: &str) -> Option<(&'a Drawing, Frame)> {
        let mut chain = Vec::new();
        let mut current = id;
        for _ in 0..MAX_DEPTH {
            let drawing = self.by_id.get(current).copied()?;
            if matches!(drawing.definition, DrawingDefinition::Sheet(_)) {
                let frame = chain
                    .iter()
                    .rev()
                    .fold(Frame::SHEET, |frame, placed: &&Placed| frame.place(placed));
                return Some((drawing, frame));
            }
            let (lister, placed) = self.listed.get(current).copied()?;
            chain.push(placed);
            current = lister.id.as_str();
        }
        None
    }

    /// The scale in force for a view of `sheet`: its own, its group's, or the sheet's where
    /// the source takes it from there.
    pub fn scale(&self, view: &Drawing, sheet: &Drawing) -> Option<f64> {
        let DrawingDefinition::View(stated) = &view.definition else {
            return None;
        };
        let group =
            self.listed
                .get(view.id.as_str())
                .and_then(|(lister, _)| match &lister.definition {
                    DrawingDefinition::ProjectionGroup(group) => Some(group),
                    _ => None,
                });
        let own = stated.scale.or(group.and_then(|group| group.scale));
        let from = stated
            .scale_from
            .or(group.and_then(|group| group.scale_from));
        let sheet_scale = (from == Some(ScaleFrom::Sheet))
            .then_some(match &sheet.definition {
                DrawingDefinition::Sheet(sheet) => sheet.scale,
                _ => None,
            })
            .flatten();
        sheet_scale
            .or(own)
            .or_else(|| {
                from.filter(|from| *from == ScaleFrom::Sheet)?;
                match &sheet.definition {
                    DrawingDefinition::Sheet(sheet) => sheet.scale,
                    _ => None,
                }
            })
            .map(|scale| scale.get())
    }
}

/// An annotation's place: the sheet it lies on, the frame it is measured in, and the point and
/// turn it states there.
pub struct Located<'a> {
    /// The sheet.
    pub sheet: &'a Drawing,
    /// The frame the point is stated in.
    pub frame: Frame,
    /// The point in that frame, when the source states one.
    pub at: Option<[f64; 2]>,
    /// The turn, in radians, when the source states one.
    pub rotation: Option<f64>,
}

/// Where an annotation lies, following an offset from another annotation to the one it is
/// measured from.
pub fn locate<'a>(
    arena: &Arena<'a>,
    annotations: &BTreeMap<&str, &'a PmiAnnotation>,
    annotation: &PmiAnnotation,
    depth: usize,
) -> Option<Located<'a>> {
    let PmiDefinition::Presentation(presentation) = &annotation.definition else {
        return None;
    };
    match presentation.placement.as_ref()? {
        Placement::Drawing { on, at, rotation } => {
            let (sheet, frame) = arena.frame_of(on.as_str())?;
            Some(Located {
                sheet,
                frame,
                at: at.map(|at| at.get()),
                rotation: rotation.map(|r| r.get()),
            })
        }
        Placement::Annotation { on, at, rotation } => {
            if depth >= MAX_DEPTH {
                return None;
            }
            let host = locate(arena, annotations, annotations.get(on.as_str())?, depth + 1)?;
            let at = host
                .at
                .zip(at.map(|at| at.get()))
                .map(|(a, b)| [a[0] + b[0], a[1] + b[1]]);
            Some(Located {
                at,
                rotation: rotation.map(|r| r.get()),
                ..host
            })
        }
        _ => None,
    }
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
        &model.ir.model.pmi,
        report,
        options,
    )
}

fn plan_records(
    drawings: &[Drawing],
    pmi: &[PmiAnnotation],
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
        .filter(|d| matches!(d.definition, DrawingDefinition::Sheet(_)))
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
    let arena = Arena::new(drawings);
    if pmi.len() > MAX_OBJECTS {
        report.push_coded(
            Severity::Dropped,
            "drawing",
            code::LIMIT,
            "the file has too many semantic annotations; only the first 100000 were considered",
        );
    }
    let pmi = pmi.get(..MAX_OBJECTS).unwrap_or(pmi);
    let by_pmi: BTreeMap<&str, &PmiAnnotation> = pmi.iter().map(|a| (a.id.as_str(), a)).collect();
    // The drawn annotations of each sheet, in source order.
    let mut on_sheet: BTreeMap<&str, Vec<(&PmiAnnotation, Located)>> = BTreeMap::new();
    for annotation in pmi {
        if let Some(located) = locate(&arena, &by_pmi, annotation, 0) {
            on_sheet
                .entry(located.sheet.id.as_str())
                .or_default()
                .push((annotation, located));
        }
    }
    let mut views_total = 0_usize;
    let mut source_noted = false;
    let mut style_noted = false;
    for page in pages {
        let DrawingDefinition::Sheet(stated) = &page.definition else {
            continue;
        };
        let template = stated
            .template
            .as_ref()
            .and_then(|id| arena.by_id.get(id.as_str()))
            .and_then(|template| match &template.definition {
                DrawingDefinition::Template(template) => Some(template),
                _ => None,
            });
        let size = stated.size.or(template.and_then(|template| template.size));
        let mut sheet_plan = SheetPlan {
            name: name(page).to_owned(),
            size_mm: size.map(|s| [s.width.get(), s.height.get()]),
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
        if stated.template.is_some() {
            report.push_coded(
                Severity::Degraded,
                name(page),
                code::TEMPLATE_NOT_CARRIED,
                "the page's template (border and title block) is not carried; SolidCraft's own border and title block are used",
            );
        }
        // The page's records in source order, with the frame each is placed in.
        let mut queue: Vec<(&str, Frame, Option<&Drawing>)> = Vec::new();
        for placed in stated.items.iter().rev() {
            queue.push((placed.drawing.as_str(), Frame::SHEET.place(placed), None));
        }
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        while let Some((id, frame, group)) = queue.pop() {
            if !visited.insert(id) || visited.len() > MAX_OBJECTS {
                continue;
            }
            let Some(drawing) = arena.by_id.get(id).copied() else {
                continue;
            };
            order.push((drawing, frame, group));
            let lister = matches!(drawing.definition, DrawingDefinition::ProjectionGroup(_))
                .then_some(drawing);
            for placed in items(drawing).iter().rev() {
                queue.push((placed.drawing.as_str(), frame.place(placed), lister));
            }
        }
        // Projection group members, as (view index on this sheet, group), and each written
        // view's index by its drawing id.
        let mut members: Vec<(usize, &Drawing)> = Vec::new();
        let mut index_of: BTreeMap<&str, usize> = BTreeMap::new();
        for (drawing, frame, group) in order {
            let DrawingDefinition::View(view) = &drawing.definition else {
                continue;
            };
            plan.views_read += 1;
            let derived = match &view.derivation {
                Some(ViewDerivation::Section { .. }) => Some(2),
                Some(ViewDerivation::Detail { .. }) => Some(3),
                _ => None,
            };
            if let Some(slot) = derived {
                if let Some(count) = plan.by_kind.get_mut(slot) {
                    *count += 1;
                }
                report.push_coded(
                    Severity::Dropped,
                    name(drawing),
                    code::VIEW_UNSUPPORTED_KIND,
                    "section and detail views are not written yet; the view is left out",
                );
                continue;
            }
            let projected = group.is_some()
                || matches!(view.derivation, Some(ViewDerivation::Projected { .. }));
            if let Some(count) = plan.by_kind.get_mut(usize::from(projected)) {
                *count += 1;
            }
            views_total += 1;
            if views_total > MAX_VIEWS {
                continue;
            }
            let Some(direction) = view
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
            let up = view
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
            if view.perspective.is_some() {
                report.push_coded(Severity::Degraded, name(drawing), code::VIEW_PERSPECTIVE_DROPPED,
                    "perspective drawing views are not supported yet; the view is drawn orthographic from the same direction");
            }
            let source_scale = arena.scale(drawing, page);
            if options.effective_scale && source_scale.is_none() {
                report.push_coded(
                    Severity::Degraded,
                    name(drawing),
                    code::VIEW_SCALE_MISSING,
                    "the view's scale is not in the file; SolidCraft chooses its scale",
                );
            }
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
            let member = group.is_some();
            let rotation = Some(frame.angle).filter(|r| r.is_finite() && r.abs() > 1e-9);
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
            let index = sheet_plan.views.len();
            index_of.insert(drawing.id.as_str(), index);
            if let Some(group) = group {
                members.push((index, group));
            }
            sheet_plan.views.push(ViewPlan {
                name: name(drawing).to_owned(),
                position_mm: frame.origin,
                scale,
                direction,
                up,
                projected: None,
            });
        }
        link_projections(
            &mut sheet_plan,
            &members,
            &index_of,
            stated.projection,
            &mut plan.projection,
            report,
        );
        for (annotation, located) in on_sheet.remove(page.id.as_str()).unwrap_or_default() {
            let PmiDefinition::Presentation(presentation) = &annotation.definition else {
                continue;
            };
            let subject = annotation_name(annotation);
            match &presentation.form {
                Some(PresentationForm::Dimension(_)) => {
                    plan.dimensions_read += 1;
                    let semantic: Vec<_> = presentation
                        .semantics
                        .iter()
                        .filter_map(|id| by_pmi.get(id.as_str()))
                        .filter(|a| matches!(a.definition, PmiDefinition::Dimension(_)))
                        .collect();
                    let reason = match semantic.as_slice() {
                        [] => "the dimension has no semantic annotation record; associative dimensions are not supported yet",
                        [one] if one.targets.is_empty() =>
                            "the dimension has no model references; a saved measurement or paper anchors cannot make an associative dimension",
                        [_] =>
                            "the dimension has source references, but mapping them to saved SolidCraft geometry names is not supported yet; the dimension was left out",
                        _ => "the dimension has multiple semantic annotation records; choosing an association is not supported yet",
                    };
                    report.push_coded(
                        Severity::Dropped,
                        subject,
                        code::DIMENSION_UNSUPPORTED,
                        reason,
                    );
                }
                Some(PresentationForm::Note) => {
                    plan.annotations_read += 1;
                    if let Some(note) = note_plan(annotation, presentation, &located, report) {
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
                Some(other) => {
                    plan.annotations_read += 1;
                    let reason = match other {
                        PresentationForm::Balloon { .. } => "balloons and their item associations are not supported yet; the balloon was left out",
                        PresentationForm::Symbol => "manufacturing symbols are not supported yet; the symbol was left out",
                        PresentationForm::Image => "drawing images are not supported yet; the image was left out",
                        PresentationForm::CenterMark { .. } => "center marks are not supported yet; the center mark was left out",
                        _ => "leaders and their model associations are not supported yet; the leader was left out",
                    };
                    report.push_coded(
                        Severity::Dropped,
                        subject,
                        code::ANNOTATION_UNSUPPORTED,
                        reason,
                    );
                }
                None => {}
            }
        }
        plan.sheets.push(sheet_plan);
    }
    plan
}

/// The note a free text annotation is written as, or `None` with the reason in `report`.
fn note_plan(
    annotation: &PmiAnnotation,
    presentation: &Presentation,
    located: &Located,
    report: &mut Report,
) -> Option<NotePlan> {
    let subject = annotation_name(annotation);
    let mut drop = |code: &str, why: &str| {
        report.push_coded(Severity::Dropped, subject, code, why.to_owned());
        None
    };
    let Some(text) = &presentation.text else {
        return drop(
            code::NOTE_NOT_WRITTEN,
            "the note's text was not read from the file; the note was left out",
        );
    };
    let Some(at) = located.at else {
        return drop(
            code::NOTE_NOT_WRITTEN,
            "the note has no position on the page in the file; it was left out",
        );
    };
    let text = text.replace('\r', "");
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
    if located.rotation.is_some_and(|r| r.abs() > 1e-9) {
        report.push_coded(
            Severity::Degraded,
            subject,
            code::NOTE_ROTATION_DROPPED,
            "the note's rotation on the page is not carried; it is written level",
        );
    }
    let cap_mm = presentation
        .text_style
        .as_ref()
        .and_then(|style| style.height)
        .map(|h| (h.get() * CAP_PER_EM).clamp(0.5, 100.0))
        .filter(|c| c.is_finite());
    Some(NotePlan {
        name: subject.to_owned(),
        position_mm: located.frame.apply(at),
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
    page_angle: Option<ProjectionAngle>,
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
    let angle_of = |angle: ProjectionAngle| match angle {
        ProjectionAngle::First => Angle::First,
        ProjectionAngle::Third => Angle::Third,
    };
    for (group, indexes) in groups {
        let DrawingDefinition::ProjectionGroup(stated) = &group.definition else {
            continue;
        };
        let anchor = stated
            .anchor
            .as_ref()
            .and_then(|id| index_of.get(id.as_str()).copied())
            .filter(|anchor| indexes.contains(anchor));
        let parent = anchor.and_then(|anchor| sheet.views.get(anchor).cloned());
        // The group's own angle, else its page's, else the one its views are placed in.
        let group_angle = stated.projection.or(page_angle).map(angle_of).or_else(|| {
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
    use cadmpeg_core::text::NonBlankString;
    use cadmpeg_ir::design::names::{CodecId, NativeName, NativeNameValue};
    use cadmpeg_ir::drawings::{
        Clip, DrawingId, ProjectionGroup, Sheet, SheetSize, Template, View,
    };
    use cadmpeg_ir::ids::{Identity, PmiId};
    use cadmpeg_ir::pmi::{DimensionDisplay, PmiDimension, PmiDimensionKind, PmiTarget, TextStyle};
    use cadmpeg_ir::references::InstanceTarget;
    use cadmpeg_ir::scalar::{PositiveLength, PositiveReal};
    use cadmpeg_ir::units::{FiniteVector, NonzeroVector};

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

    fn id(name: &str) -> DrawingId {
        DrawingId::mint(format!("fcstd:model:drawing#{name}:entity")).unwrap()
    }

    fn record(name: &str, definition: DrawingDefinition) -> Drawing {
        let mut drawing = Drawing::new(id(name), definition);
        drawing.native_ref = Some(Identity::new(format!("fcstd:model:object#{name}")).unwrap());
        drawing
    }

    fn at(name: &str, at: [f64; 2]) -> Placed {
        Placed {
            drawing: id(name),
            position: FiniteVector::new(at),
            rotation: None,
        }
    }

    fn turned(mut placed: Placed, turn: f64) -> Placed {
        placed.rotation = cadmpeg_ir::scalar::Angle::new(turn);
        placed
    }

    /// A view: `toward` is TechDraw's direction (toward the viewer) and `x` the paper's right in
    /// the model.
    fn view(name: &str, toward: [f64; 3], x: [f64; 3]) -> Drawing {
        record(
            name,
            DrawingDefinition::View(Box::new(View {
                direction: NonzeroVector::new(toward),
                x_direction: NonzeroVector::new(x),
                scale: PositiveReal::new(0.5),
                ..View::default()
            })),
        )
    }

    const FRONT: ([f64; 3], [f64; 3]) = ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0]);
    const RIGHT: ([f64; 3], [f64; 3]) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    const LEFT: ([f64; 3], [f64; 3]) = ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
    const TOP: ([f64; 3], [f64; 3]) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);

    /// A projection group member and where the group places it.
    fn member(name: &str, direction: ([f64; 3], [f64; 3]), place: [f64; 2]) -> (Drawing, Placed) {
        (view(name, direction.0, direction.1), at(name, place))
    }

    fn model_of(drawings: Vec<Drawing>, pmi: Vec<PmiAnnotation>) -> Model {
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
        model.ir.model.drawings = drawings;
        model.ir.model.pmi = pmi;
        model
    }

    /// A page holding one projection group at (150, 100) anchored on `Front` at its origin, and
    /// the group's other members.
    fn group_model(angle: Option<ProjectionAngle>, others: Vec<(Drawing, Placed)>) -> Model {
        let mut items = vec![at("Front", [0.0, 0.0])];
        items.extend(others.iter().map(|(_, placed)| placed.clone()));
        let group = record(
            "Group",
            DrawingDefinition::ProjectionGroup(ProjectionGroup {
                items,
                anchor: Some(id("Front")),
                scale: PositiveReal::new(0.5),
                projection: angle,
                ..ProjectionGroup::default()
            }),
        );
        let page = record(
            "Page",
            DrawingDefinition::Sheet(Sheet {
                items: vec![at("Group", [150.0, 100.0])],
                ..Sheet::default()
            }),
        );
        let front = view("Front", FRONT.0, FRONT.1);
        let mut drawings = vec![page, group, front];
        drawings.extend(others.into_iter().map(|(drawing, _)| drawing));
        model_of(drawings, Vec::new())
    }

    /// The sheet's items, replaced.
    fn list(model: &mut Model, items: Vec<Placed>) {
        let Some(page) = model.ir.model.drawings.first_mut() else {
            return;
        };
        if let DrawingDefinition::Sheet(sheet) = &mut page.definition {
            sheet.items = items;
        }
    }

    fn plan_of(model: &Model) -> (Plan, Report) {
        let mut report = Report::default();
        let plan = plan(model, &mut report);
        (plan, report)
    }

    fn view_named<'a>(plan: &'a Plan, name: &str) -> &'a ViewPlan {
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

    fn pmi_id(name: &str, part: &str) -> PmiId {
        PmiId::mint(format!("fcstd:model:pmi#{name}:{part}")).unwrap()
    }

    fn named(mut annotation: PmiAnnotation, name: &str) -> PmiAnnotation {
        annotation.native_ref = Some(Identity::new(format!("fcstd:model:object#{name}")).unwrap());
        annotation
    }

    /// An annotation drawn on `host`, with `form`, `text` and where it lies.
    fn drawn(
        name: &str,
        form: PresentationForm,
        text: Option<&str>,
        host: &str,
        place: Option<[f64; 2]>,
        semantics: Vec<PmiId>,
    ) -> PmiAnnotation {
        let placement = Placement::Drawing {
            on: id(host),
            at: place.and_then(FiniteVector::new),
            rotation: None,
        };
        let mut presentation =
            Presentation::new(text.map(str::to_owned), Some(placement), semantics);
        presentation.form = Some(form);
        named(
            PmiAnnotation::new(
                pmi_id(name, "presentation"),
                Vec::new(),
                PmiDefinition::Presentation(presentation),
            ),
            name,
        )
    }

    fn note(name: &str, text: Option<&str>, host: &str, place: Option<[f64; 2]>) -> PmiAnnotation {
        drawn(name, PresentationForm::Note, text, host, place, Vec::new())
    }

    fn sized(mut annotation: PmiAnnotation, height: f64) -> PmiAnnotation {
        if let PmiDefinition::Presentation(presentation) = &mut annotation.definition {
            presentation.text_style = Some(TextStyle {
                height: PositiveLength::new(height),
                font_family: None,
            });
        }
        annotation
    }

    fn measure(name: &str, references: bool) -> PmiAnnotation {
        let targets = if references {
            vec![InstanceTarget::new(PmiTarget::Unresolved {
                native: NativeName {
                    codec: CodecId::new("fcstd").unwrap(),
                    value: NativeNameValue::Text(NonBlankString::new("Body.Edge1").unwrap()),
                },
            })]
        } else {
            Vec::new()
        };
        PmiAnnotation::new(
            pmi_id(name, "dimension"),
            targets,
            PmiDefinition::Dimension(PmiDimension::new(PmiDimensionKind::Linear)),
        )
    }

    fn dimension(name: &str, semantics: Vec<PmiId>) -> PmiAnnotation {
        drawn(
            name,
            PresentationForm::Dimension(DimensionDisplay {
                number_format: None,
                negated: None,
                line_directions: None,
                anchors: Vec::new(),
                line_at: None,
            }),
            None,
            "Front",
            Some([0.0, 0.0]),
            semantics,
        )
    }

    #[test]
    fn annotation_losses_name_each_object_and_distinguish_missing_associations() {
        let mut model = group_model(
            None,
            vec![
                member("Section", FRONT, [0.0, 80.0]),
                member("Detail", FRONT, [0.0, 90.0]),
            ],
        );
        for name in ["Section", "Detail"] {
            if let Some(DrawingDefinition::View(stated)) = model
                .ir
                .model
                .drawings
                .iter_mut()
                .find(|d| name_of(d) == name)
                .map(|d| &mut d.definition)
            {
                stated.derivation = Some(if name == "Section" {
                    ViewDerivation::Section {
                        of: Some(id("Front")),
                        mark: None,
                        origin: None,
                        normal: None,
                    }
                } else {
                    ViewDerivation::Detail {
                        of: Some(id("Front")),
                        mark: None,
                        center: None,
                        radius: None,
                    }
                });
            }
        }
        model.ir.model.pmi = vec![
            dimension("Missing", vec![]),
            measure("Measured", false),
            dimension("MeasuredLabel", vec![pmi_id("Measured", "dimension")]),
            measure("Referenced", true),
            dimension("ReferencedLabel", vec![pmi_id("Referenced", "dimension")]),
            drawn(
                "Balloon",
                PresentationForm::Balloon { tip: None },
                Some("1"),
                "Front",
                Some([0.0, 0.0]),
                vec![],
            ),
            drawn(
                "Symbol",
                PresentationForm::Symbol,
                None,
                "Front",
                Some([0.0, 0.0]),
                vec![],
            ),
        ];
        let (result, report) = plan_of(&model);
        assert_eq!((result.dimensions_read, result.annotations_read), (3, 2));
        assert_eq!((result.views_read, result.by_kind), (3, [0, 1, 1, 1, 0]));
        for item in ["Missing", "MeasuredLabel", "ReferencedLabel"] {
            assert_eq!(codes(&report, item), [code::DIMENSION_UNSUPPORTED]);
        }
        for item in ["Balloon", "Symbol"] {
            assert_eq!(codes(&report, item), [code::ANNOTATION_UNSUPPORTED]);
        }
        for item in ["Section", "Detail"] {
            assert_eq!(codes(&report, item), [code::VIEW_UNSUPPORTED_KIND]);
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
        assert!(message("MeasuredLabel").contains("no model references"));
        assert!(message("ReferencedLabel").contains("saved SolidCraft geometry names"));
        assert!(message("Balloon").contains("item associations"));
        assert!(message("Symbol").contains("manufacturing symbols"));
    }

    fn name_of(drawing: &Drawing) -> &str {
        name(drawing)
    }

    #[test]
    fn free_text_annotations_become_notes_on_their_sheet() {
        let mut model = group_model(None, vec![]);
        model.ir.model.pmi = vec![
            sized(
                note(
                    "Note",
                    Some("MATERIAL: STEEL\r\nBreak edges"),
                    "Group",
                    Some([5.0, -10.0]),
                ),
                5.0,
            ),
            note("Turned", Some("Turned"), "Group", Some([10.0, 20.0])),
            note("Untexted", None, "Group", Some([0.0, 0.0])),
            note("Blank", Some("  \n"), "Group", Some([0.0, 0.0])),
            note("Unplaced", Some("Somewhere"), "Group", None),
        ];
        if let Some(PmiDefinition::Presentation(presentation)) =
            model.ir.model.pmi.get_mut(1).map(|a| &mut a.definition)
        {
            presentation.placement = Some(Placement::Drawing {
                on: id("Group"),
                at: FiniteVector::new([10.0, 20.0]),
                rotation: cadmpeg_ir::scalar::Angle::new(0.5),
            });
        }
        let (result, report) = plan_of(&model);
        assert_eq!(result.annotations_read, 5);
        let notes = &result.sheets[0].notes;
        assert_eq!(notes.len(), 2);
        let first = notes.iter().find(|n| n.name == "Note").unwrap();
        // The group's place on the page carries its members' notes with it.
        assert_eq!(first.position_mm, [155.0, 90.0]);
        assert_eq!(first.text, "MATERIAL: STEEL\nBreak edges");
        assert!((first.cap_mm.unwrap() - 3.5).abs() < 1e-9);
        let turned = notes.iter().find(|n| n.name == "Turned").unwrap();
        assert_eq!(turned.cap_mm, None);
        assert_eq!(codes(&report, "Turned"), [code::NOTE_ROTATION_DROPPED]);
        for item in ["Untexted", "Blank", "Unplaced"] {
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
    fn an_offset_note_is_measured_from_the_annotation_it_hangs_on() {
        let mut model = group_model(None, vec![]);
        let mut hung = note("Hung", Some("Hung"), "Group", None);
        if let PmiDefinition::Presentation(presentation) = &mut hung.definition {
            presentation.placement = Some(Placement::Annotation {
                on: pmi_id("Base", "presentation"),
                at: FiniteVector::new([1.0, 2.0]),
                rotation: None,
            });
        }
        model.ir.model.pmi = vec![note("Base", Some("Base"), "Group", Some([5.0, 5.0])), hung];
        let (result, _) = plan_of(&model);
        let hung = result.sheets[0]
            .notes
            .iter()
            .find(|n| n.name == "Hung")
            .unwrap();
        assert_eq!(hung.position_mm, [156.0, 107.0]);
    }

    /// A page at 1:10 holding a group that follows it (its members store the group's 1:2), a
    /// view of its own that follows it too, and a view with no scale in the file.
    fn page_scaled_model() -> Model {
        let mut model = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Right", RIGHT, [80.0, 0.0])],
        );
        let mut alone = view("Alone", TOP.0, TOP.1);
        if let DrawingDefinition::View(alone) = &mut alone.definition {
            alone.x_direction = NonzeroVector::new(TOP.1);
            alone.scale = PositiveReal::new(2.0);
            alone.scale_from = Some(ScaleFrom::Sheet);
        }
        let mut bare = view("Bare", FRONT.0, FRONT.1);
        if let DrawingDefinition::View(bare) = &mut bare.definition {
            bare.scale = None;
        }
        let drawings = &mut model.ir.model.drawings;
        for drawing in drawings.iter_mut() {
            match name(drawing) {
                "Page" => {
                    if let DrawingDefinition::Sheet(sheet) = &mut drawing.definition {
                        sheet.scale = PositiveReal::new(0.1);
                        sheet.items = vec![
                            at("Group", [0.0, 0.0]),
                            at("Alone", [0.0, 0.0]),
                            at("Bare", [0.0, 0.0]),
                        ];
                    }
                }
                "Group" => {
                    if let DrawingDefinition::ProjectionGroup(group) = &mut drawing.definition {
                        group.scale_from = Some(ScaleFrom::Sheet);
                    }
                }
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
                ("Front", Some("1:10")),
                ("Right", Some("1:10")),
                ("Alone", Some("1:10")),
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
                match &mut drawing.definition {
                    DrawingDefinition::View(view) => view.scale = None,
                    DrawingDefinition::Sheet(sheet) => sheet.scale = None,
                    _ => {}
                }
            }
        }
        let settings = Options {
            effective_scale: true,
        };
        let mut report = Report::default();
        let plan = plan_with(&model, &mut report, settings);
        assert_eq!(view_named(&plan, "Front").scale.as_deref(), Some("1:2"));
        assert!(codes(&report, "Front").is_empty());
        // Without the page's scale, a view that follows the page keeps its own.
        let mut model = page_scaled_model();
        for drawing in model.ir.model.drawings.iter_mut() {
            if name(drawing) == "Page" {
                match &mut drawing.definition {
                    DrawingDefinition::View(view) => view.scale = None,
                    DrawingDefinition::Sheet(sheet) => sheet.scale = None,
                    _ => {}
                }
            }
        }
        let plan = plan_with(&model, &mut Report::default(), settings);
        assert_eq!(view_named(&plan, "Alone").scale.as_deref(), Some("2:1"));
    }

    #[test]
    fn perspective_loss_is_named_by_default() {
        let orthographic = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Far", RIGHT, [80.0, 0.0])],
        );
        let mut far = member("Far", RIGHT, [80.0, 0.0]);
        if let DrawingDefinition::View(view) = &mut far.0.definition {
            view.perspective = PositiveLength::new(400.0);
        }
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
        let mut top = member("Top", TOP, [0.0, 60.0]);
        if let DrawingDefinition::View(stated) = &mut top.0.definition {
            stated.scale = PositiveReal::new(1.0);
        }
        let model = group_model(
            Some(ProjectionAngle::Third),
            vec![member("Right", RIGHT, [80.0, 0.0]), top],
        );
        let (plan, report) = plan_of(&model);
        assert_eq!(plan.projection, Some(Angle::Third));
        let parent = front_index(&plan);
        let front = view_named(&plan, "Front");
        assert_eq!(front.projected, None);
        assert_eq!(front.position_mm, [150.0, 100.0]);
        assert_eq!(front.scale.as_deref(), Some("1:2"));
        let right = view_named(&plan, "Right");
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
        let top = view_named(&plan, "Top");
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
    fn a_view_takes_the_scale_of_its_group_or_its_sheet() {
        let mut model = group_model(Some(ProjectionAngle::Third), vec![]);
        for drawing in &mut model.ir.model.drawings {
            if let DrawingDefinition::View(stated) = &mut drawing.definition {
                stated.scale = None;
            }
        }
        // The group's scale (1:2) reaches a view with none of its own.
        let (plan, _) = plan_of(&model);
        assert_eq!(view_named(&plan, "Front").scale.as_deref(), Some("1:2"));
        // With no group scale, a view that takes the sheet's scale gets it.
        for drawing in &mut model.ir.model.drawings {
            match &mut drawing.definition {
                DrawingDefinition::ProjectionGroup(group) => group.scale = None,
                DrawingDefinition::Sheet(sheet) => sheet.scale = PositiveReal::new(0.25),
                DrawingDefinition::View(stated) => {
                    stated.scale_from = Some(ScaleFrom::Sheet);
                }
                _ => {}
            }
        }
        let (plan, _) = plan_of(&model);
        assert_eq!(view_named(&plan, "Front").scale.as_deref(), Some("1:4"));
    }

    #[test]
    fn first_angle_members_sit_on_the_other_side() {
        let model = group_model(
            Some(ProjectionAngle::First),
            vec![
                member("Right", RIGHT, [-80.0, 0.0]),
                member("Top", TOP, [0.0, -60.0]),
                member("Left", LEFT, [80.0, 0.0]),
            ],
        );
        let (plan, _) = plan_of(&model);
        assert_eq!(plan.projection, Some(Angle::First));
        let sides: Vec<_> = ["Right", "Top", "Left"]
            .iter()
            .map(|n| view_named(&plan, n).projected.map(|p| p.side))
            .collect();
        assert_eq!(
            sides,
            [Some(Side::Left), Some(Side::Below), Some(Side::Right)]
        );
    }

    #[test]
    fn the_angle_is_read_from_the_page_or_the_places() {
        let model = group_model(None, vec![member("Right", RIGHT, [-80.0, 0.0])]);
        assert_eq!(plan_of(&model).0.projection, Some(Angle::First));

        let mut model = group_model(None, vec![member("Right", RIGHT, [80.0, 0.0])]);
        if let Some(DrawingDefinition::Sheet(sheet)) = model
            .ir
            .model
            .drawings
            .first_mut()
            .map(|page| &mut page.definition)
        {
            sheet.projection = Some(ProjectionAngle::First);
        }
        let (plan, report) = plan_of(&model);
        // The page says first angle, where a right view goes on the left: this one is not.
        assert_eq!(plan.projection, None);
        assert_eq!(view_named(&plan, "Right").projected, None);
        assert!(codes(&report, "Right").contains(&code::VIEW_WRITTEN_AS_BASE));
    }

    #[test]
    fn a_rotated_member_is_projected_and_its_rotation_noted() {
        let (right, placed) = member("Right", RIGHT, [80.0, 0.0]);
        let model = group_model(
            Some(ProjectionAngle::Third),
            vec![(right, turned(placed, std::f64::consts::FRAC_PI_2))],
        );
        let (plan, report) = plan_of(&model);
        assert_eq!(
            view_named(&plan, "Right").projected.map(|p| p.side),
            Some(Side::Right)
        );
        assert!(codes(&report, "Right").contains(&code::VIEW_ROTATION_DROPPED));
    }

    /// A page holding one view of its own, `Front`, turned on the page by `turn` radians.
    fn turned_front(turn: f64) -> (Plan, Report) {
        let mut model = group_model(None, vec![]);
        model
            .ir
            .model
            .drawings
            .retain(|d| matches!(d.definition, DrawingDefinition::Sheet(_)));
        list(&mut model, vec![turned(at("Front", [100.0, 100.0]), turn)]);
        model
            .ir
            .model
            .drawings
            .push(view("Front", FRONT.0, FRONT.1));
        plan_of(&model)
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
    }

    #[test]
    fn a_view_of_its_own_carries_its_rotation_in_its_up_direction() {
        // Turned a quarter turn counterclockwise, the front view's model X (the paper's right)
        // now points up the page.
        let (plan, report) = turned_front(std::f64::consts::FRAC_PI_2);
        let front = view_named(&plan, "Front");
        assert!(close(front.direction, [0.0, 1.0, 0.0]));
        assert!(close(front.up, [1.0, 0.0, 0.0]), "{:?}", front.up);
        assert!(!codes(&report, "Front").contains(&code::VIEW_ROTATION_DROPPED));
        // Turned 30 degrees clockwise, up leans toward the paper's left.
        let (plan, _) = turned_front(-std::f64::consts::FRAC_PI_6);
        let up = view_named(&plan, "Front").up;
        assert!(close(up, [-0.5, 0.0, 3f64.sqrt() / 2.0]), "{up:?}");
        // No rotation keeps the model's Z up.
        let (plan, _) = turned_front(0.0);
        assert!(close(view_named(&plan, "Front").up, [0.0, 0.0, 1.0]));
    }

    #[test]
    fn members_that_cannot_be_projected_stay_views_of_their_own() {
        let turned = (
            view("Turned", RIGHT.0, [0.0, 0.0, 1.0]),
            at("Turned", [80.0, 0.0]),
        );
        let iso = (
            view("Iso", [1.0, -1.0, 1.0], [1.0, 1.0, 0.0]),
            at("Iso", [80.0, 80.0]),
        );
        let model = group_model(Some(ProjectionAngle::Third), vec![turned, iso]);
        let (plan, report) = plan_of(&model);
        assert_eq!(plan.projection, None);
        for name in ["Turned", "Iso"] {
            let view = view_named(&plan, name);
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
            vec![member("Right", RIGHT, [80.0, 0.0])],
        );
        let second = record(
            "Second",
            DrawingDefinition::ProjectionGroup(ProjectionGroup {
                items: vec![at("Front2", [0.0, 0.0]), at("Right2", [-80.0, 0.0])],
                anchor: Some(id("Front2")),
                projection: Some(ProjectionAngle::First),
                ..ProjectionGroup::default()
            }),
        );
        list(
            &mut model,
            vec![at("Group", [150.0, 100.0]), at("Second", [150.0, 250.0])],
        );
        model.ir.model.drawings.extend([
            second,
            view("Front2", FRONT.0, FRONT.1),
            view("Right2", RIGHT.0, RIGHT.1),
        ]);
        let (plan, report) = plan_of(&model);
        assert_eq!(plan.projection, Some(Angle::Third));
        assert!(view_named(&plan, "Right").projected.is_some());
        assert_eq!(view_named(&plan, "Right2").projected, None);
        assert!(codes(&report, "Right2").contains(&code::VIEW_WRITTEN_AS_BASE));
    }

    #[test]
    fn a_drawing_without_groups_has_no_projection_angle() {
        let (plan, report) = turned_front(0.0);
        assert_eq!(plan.projection, None);
        assert_eq!(view_named(&plan, "Front").projected, None);
        assert!(!codes(&report, "Front").contains(&code::VIEW_WRITTEN_AS_BASE));
        assert_eq!(plan.by_kind, [1, 0, 0, 0, 0]);
    }

    #[test]
    fn the_sheet_size_comes_from_the_page_or_its_template() {
        let mut model = group_model(None, vec![]);
        let (plan, report) = plan_of(&model);
        assert_eq!(plan.sheets[0].size_mm, None);
        assert_eq!(codes(&report, "Page"), [code::SHEET_SIZE_ASSUMED]);
        let size = SheetSize {
            width: PositiveLength::new(420.0).unwrap(),
            height: PositiveLength::new(297.0).unwrap(),
        };
        let template = record(
            "Template",
            DrawingDefinition::Template(Template {
                size: Some(size),
                ..Template::default()
            }),
        );
        if let Some(DrawingDefinition::Sheet(sheet)) = model
            .ir
            .model
            .drawings
            .first_mut()
            .map(|page| &mut page.definition)
        {
            sheet.template = Some(id("Template"));
        }
        model.ir.model.drawings.push(template);
        let (plan, report) = plan_of(&model);
        assert_eq!(plan.sheets[0].size_mm, Some([420.0, 297.0]));
        assert_eq!(codes(&report, "Page"), [code::TEMPLATE_NOT_CARRIED]);
    }

    #[test]
    fn views_in_a_clip_are_placed_through_it() {
        let mut model = group_model(None, vec![]);
        model.ir.model.drawings.push(record(
            "Clip",
            DrawingDefinition::Clip(Clip {
                items: vec![at("Inside", [10.0, 5.0])],
                size: None,
            }),
        ));
        model
            .ir
            .model
            .drawings
            .push(view("Inside", FRONT.0, FRONT.1));
        list(
            &mut model,
            vec![at("Group", [150.0, 100.0]), at("Clip", [100.0, 200.0])],
        );
        let (plan, _) = plan_of(&model);
        assert_eq!(view_named(&plan, "Inside").position_mm, [110.0, 205.0]);
    }

    #[test]
    fn a_cycle_of_listings_is_read_once() {
        let mut model = group_model(None, vec![]);
        if let Some(DrawingDefinition::ProjectionGroup(group)) = model
            .ir
            .model
            .drawings
            .get_mut(1)
            .map(|drawing| &mut drawing.definition)
        {
            group.items.push(at("Page", [0.0, 0.0]));
        }
        let (plan, _) = plan_of(&model);
        assert_eq!(plan.sheets[0].views.len(), 1);
    }
}
