//! Compact, family-coloured chips for the bottom operation-history bar.
//!
//! The chips are presentation only: the engine's [`OperationHistory`](cadcraft_engine::history::OperationHistory)
//! stays untouched. Each chip classifies its command into a [`HistoryFamily`] (drawing, edit,
//! solids, booleans, organization, UI/view markers) and paints a compact tile — icon above a
//! brief name — tinted with the family colour. The family colours are interface tokens
//! ([`Tokens::history_drawing`] and siblings), never drawing-entity colours. State cues never
//! rely on colour alone: undone chips are dimmed and struck through, failed chips carry a
//! stronger tint, a thicker border and a "!" badge, and the selected chip gets an outer ring.

use egui::Color32;

use crate::theme::Tokens;

/// The chip's fixed width. Fixed strides keep the bar's virtualization arithmetic exact.
pub const CHIP_W: f32 = 64.0;
/// The chip's fixed height: icon row plus the brief-name row.
pub const CHIP_H: f32 = 40.0;
/// The horizontal gap between chips.
pub const CHIP_GAP: f32 = 4.0;
/// The icon's side inside the chip.
pub const CHIP_ICON: f32 = 16.0;
/// The brief name's font size.
pub const NAME_FONT: f32 = 10.0;
/// The brief name's maximum length before it is ellipsized.
pub const NAME_MAX_CHARS: usize = 10;

/// The fixed horizontal stride of one chip (width + gap): the virtualization unit.
pub fn stride() -> f32 {
    CHIP_W + CHIP_GAP
}

/// The operation families the history chips are coloured by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryFamily {
    /// Entity creation and annotation commands (line, circle, hatch, text, dimensions...).
    Drawing,
    /// Transformations and edits of existing entities (move, copy, trim, erase, grips...).
    Edit,
    /// Solid primitives, extrusions and other 3D construction (box, extrude, revolve...).
    Solid,
    /// Boolean combinations of solids (union, subtract, intersect).
    Boolean,
    /// Organization and property commands (layers, properties, blocks, styles, UCS...).
    Organize,
    /// UI-only markers and view commands (workspace switches, zoom, pan): neutral colour.
    Marker,
}

/// Classify a recorded command id into its chip family. Unknown commands default to
/// [`HistoryFamily::Drawing`], the most common case in the log.
pub fn family_of(cmd: &str) -> HistoryFamily {
    // Booleans first: they combine solids but are their own family.
    if matches!(cmd, "union" | "subtract" | "intersect" | "solid.union" | "solid.subtract" | "solid.intersect") {
        return HistoryFamily::Boolean;
    }
    // Transformations of solids are edits, not primitives: they precede the `solid.` rule.
    if matches!(cmd, "solid.translate" | "solid.rotate" | "solid.scale" | "solid.mirror") {
        return HistoryFamily::Edit;
    }
    if cmd.starts_with("solid.")
        || cmd.starts_with("plane.")
        || matches!(
            cmd,
            "box"
                | "cylinder"
                | "sphere"
                | "cone"
                | "wedge"
                | "torus"
                | "pyramid"
                | "polysolid"
                | "extrude"
                | "dmextrude"
                | "revolve"
                | "sweep"
                | "loft"
                | "presspull"
                | "helix"
                | "plane"
                | "3dface"
        )
    {
        return HistoryFamily::Solid;
    }
    if cmd.starts_with("ui.") || cmd.starts_with("workspace") || is_view_command(cmd) {
        return HistoryFamily::Marker;
    }
    if is_edit_command(cmd) {
        return HistoryFamily::Edit;
    }
    if is_organize_command(cmd) {
        return HistoryFamily::Organize;
    }
    HistoryFamily::Drawing
}

/// View, zoom and inquiry commands: they never edit the drawing, so their chips (when recorded
/// at all) stay neutral.
fn is_view_command(cmd: &str) -> bool {
    cmd.starts_with("zoom")
        || cmd.starts_with("pan")
        || cmd.starts_with("view.")
        || cmd.starts_with("query.")
        || matches!(
            cmd,
            "3dorbit"
                | "plan"
                | "redraw"
                | "regen"
                | "regenall"
                | "preview"
                | "list"
                | "dist"
                | "area"
                | "measure"
                | "measuregeom"
                | "massprop"
                | "id"
                | "time"
                | "status"
                | "getvar"
                | "setvar"
                | "document.switch"
                | "grid"
                | "snap"
                | "ortho"
                | "osnap"
                | "otrack"
                | "dynmode"
                | "isodraft"
                | "isoplane"
                | "selectioncycling"
                | "pickstyle"
                | "qpmode"
                | "vpoint"
        )
}

/// Transformations and edits of existing entities.
fn is_edit_command(cmd: &str) -> bool {
    // Interactive grip edits finish through Session::finish, which records the lowercased
    // command LABEL ("Grip Edit" -> "grip edit"), not the Running id "grip"; the JSON
    // grip.* commands record their spec id. Cover all three spellings.
    (cmd == "grip" || cmd == "grip edit" || cmd.starts_with("grip."))
        || cmd.starts_with("array")
        || cmd.starts_with("dimedit")
        || cmd.starts_with("dimtedit")
        || cmd.starts_with("mleaderedit")
        || matches!(
            cmd,
            "move"
                | "copy"
                | "ncopy"
                | "copybase"
                | "copyclip"
                | "cutclip"
                | "pasteclip"
                | "pasteblock"
                | "pasteorig"
                | "rotate"
                | "scale"
                | "mirror"
                | "align"
                | "offset"
                | "trim"
                | "extend"
                | "fillet"
                | "chamfer"
                | "blend"
                | "explode"
                | "erase"
                | "erase.selection"
                | "stretch"
                | "break"
                | "breakatpoint"
                | "breakline"
                | "join"
                | "lengthen"
                | "pedit"
                | "splinedit"
                | "hatchedit"
                | "overkill"
                | "flatten"
                | "reverse"
                | "attedit"
                | "-attedit"
                | "eattext"
                | "tabledit"
                | "refedit"
        )
}

/// Organization and property commands: layers, properties, blocks, styles, groups, xrefs,
/// layouts, UCS, constraints and display order.
fn is_organize_command(cmd: &str) -> bool {
    cmd.starts_with("layer")
        || cmd.starts_with("lay")
        || cmd.starts_with("style")
        || cmd.starts_with("dimstyle")
        || cmd.starts_with("tablestyle")
        || cmd.starts_with("layout")
        || cmd.starts_with("ucs")
        || cmd.starts_with("draworder")
        || cmd.starts_with("annovisible")
        || cmd.starts_with("browser.folder")
        || cmd.starts_with("blocks.")
        || cmd.starts_with("layerstate")
        || cmd.starts_with("constraint")
        || cmd.starts_with("table.")
        || matches!(
            cmd,
            "linetype"
                | "-linetype"
                | "lweight"
                | "lwdisplay"
                | "ltscale"
                | "color"
                | "properties"
                | "properties.set"
                | "chprop"
                | "matchprop"
                | "block"
                | "-block"
                | "bmake"
                | "insert"
                | "wblock"
                | "burst"
                | "attdef"
                | "attdisp"
                | "attsync"
                | "battman"
                | "rename"
                | "group"
                | "-group"
                | "groupedit"
                | "ungroup"
                | "groups.list"
                | "xref"
                | "-xref"
                | "xattach"
                | "xbind"
                | "xopen"
                | "refclose"
                | "refset"
                | "attach"
                | "purge"
                | "audit"
                | "stylesmanager"
                | "mleaderstyle"
                | "mlstyle"
                | "mspace"
                | "pspace"
                | "chspace"
                | "vplayer"
                | "vpclip"
                | "mview"
                | "mview.polygonal"
                | "isolateobjects"
                | "unisolateobjects"
                | "hideobjects"
                | "transparencydisplay"
                | "annoupdate"
                | "annoreset"
                | "aiobjectscaleadd"
                | "aiobjectscaleremove"
                | "units"
                | "bedit"
                | "bclose"
                | "geomconstraint"
                | "dimconstraint"
                | "delconstraint"
                | "autoconstrain"
                | "constraints.dof"
                | "constraints.inspect"
                | "constraintinfer"
                | "parameters"
                | "datalink"
                | "datalinkupdate"
                | "dataextraction"
                | "table.cellstyle"
                | "tablestyle.cellstyle"
        )
}

/// The family colour of a chip from the active theme's tokens.
pub fn family_color(family: HistoryFamily, t: &Tokens) -> Color32 {
    match family {
        HistoryFamily::Drawing => t.history_drawing,
        HistoryFamily::Edit => t.history_edit,
        HistoryFamily::Solid => t.history_solid,
        HistoryFamily::Boolean => t.history_boolean,
        HistoryFamily::Organize => t.history_organize,
        // Neutral blue-grey, already contrast-checked in both themes.
        HistoryFamily::Marker => t.cmd_border,
    }
}

/// `a` moved the fraction `f` towards `b` (per channel, in sRGB space).
fn mix(a: Color32, b: Color32, f: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * f).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Everything the bar needs to paint one chip, resolved from the entry's state and family.
/// State cues never rely on colour alone: `strike` (undone), `badge` (failed) and the selected
/// chip's outer ring (painted by the bar) are shape cues as well.
#[derive(Clone, Copy, Debug)]
pub struct ChipStyle {
    /// The chip's background fill.
    pub bg: Color32,
    /// The family- or state-coloured border (thicker for failed operations).
    pub border: Color32,
    /// The border width in points.
    pub border_w: f32,
    /// The brief name's colour.
    pub fg: Color32,
    /// Paint the icon dimmed (undone operations).
    pub dim_icon: bool,
    /// Strike the brief name through (undone operations).
    pub strike: bool,
    /// Paint the "!" badge (failed operations).
    pub badge: bool,
}

/// Resolve a chip's style. `selected` and `hovered` only shift the background; the selected
/// chip's outer ring is painted by the bar itself.
pub fn chip_style(cmd: &str, failed: bool, undone: bool, ui_only: bool, selected: bool, hovered: bool, t: &Tokens) -> ChipStyle {
    let family = if ui_only { HistoryFamily::Marker } else { family_of(cmd) };
    // The state colour wins over the family colour: failed and undone chips must never be
    // mistaken for a successful operation of their family.
    let accent = if failed {
        t.history_failed
    } else if undone {
        t.text_faint
    } else {
        family_color(family, t)
    };
    // The name keeps the theme's high-contrast text colour; the family identity is carried by
    // the tinted background and the coloured border, so legibility never depends on the hue.
    let (bg, border_w, fg, dim_icon, strike, badge) = if failed {
        // Failed operations stand out, never blend in: stronger tint, thicker border, badge.
        (mix(t.panel, accent, 0.30), 2.0, t.text, false, false, true)
    } else if undone {
        // Undone operations recede: grey, dimmed icon, struck-through name.
        (mix(t.panel, accent, 0.12), 1.0, t.text_dim, true, true, false)
    } else {
        (mix(t.panel, accent, 0.20), 1.0, t.text, false, false, false)
    };
    let bg = if selected {
        mix(bg, accent, 0.30)
    } else if hovered {
        mix(bg, t.control_hover, 0.45)
    } else {
        bg
    };
    ChipStyle { bg, border: accent, border_w, fg, dim_icon, strike, badge }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_classify_the_recorded_commands() {
        // Drawing.
        for cmd in [
            "line",
            "pline",
            "circle",
            "circle.2p",
            "arc",
            "rectang",
            "polygon",
            "ellipse",
            "spline",
            "hatch",
            "gradient",
            "region",
            "boundary",
            "text",
            "mtext",
            "mleader",
            "table",
            "dimlinear",
            "qdim",
            "tolerance",
            "point",
            "xline",
            "ray",
            "donut",
            "revcloud",
            "wipeout",
            "centerline",
            "leader",
        ] {
            assert_eq!(family_of(cmd), HistoryFamily::Drawing, "{cmd}");
        }
        // Edit / transformations.
        for cmd in [
            "move",
            "copy",
            "rotate",
            "scale",
            "mirror",
            "offset",
            "trim",
            "extend",
            "fillet",
            "chamfer",
            "explode",
            "erase",
            "stretch",
            "break",
            "join",
            "array",
            "arrayrect",
            "arraypolar",
            "grip",
            "grip edit",
            "grip.move",
            "grip.stretch",
            "pedit",
            "overkill",
            "solid.translate",
            "solid.rotate",
            "solid.scale",
            "solid.mirror",
            "pasteclip",
        ] {
            assert_eq!(family_of(cmd), HistoryFamily::Edit, "{cmd}");
        }
        // Solids and extrusions.
        for cmd in [
            "solid.box",
            "solid.cylinder",
            "solid.sphere",
            "solid.extrude",
            "box",
            "cylinder",
            "sphere",
            "extrude",
            "dmextrude",
            "revolve",
            "sweep",
            "loft",
            "presspull",
            "helix",
            "plane",
            "plane.xy",
            "cone",
            "torus",
            "wedge",
            "pyramid",
        ] {
            assert_eq!(family_of(cmd), HistoryFamily::Solid, "{cmd}");
        }
        // Booleans.
        for cmd in ["union", "subtract", "intersect", "solid.union", "solid.subtract", "solid.intersect"] {
            assert_eq!(family_of(cmd), HistoryFamily::Boolean, "{cmd}");
        }
        // Organization and properties.
        for cmd in [
            "layer",
            "layer.new",
            "layoff",
            "layon",
            "properties",
            "properties.set",
            "matchprop",
            "block",
            "insert",
            "rename",
            "group",
            "ungroup",
            "xref",
            "xattach",
            "purge",
            "style",
            "dimstyle",
            "layout",
            "layout.new",
            "ucs",
            "ucs.world",
            "draworder",
            "isolateobjects",
            "units",
            "linetype",
            "color",
            "constraintsettings",
            "geomconstraint",
            "vplayer",
            "bedit",
        ] {
            assert_eq!(family_of(cmd), HistoryFamily::Organize, "{cmd}");
        }
        // UI markers and view commands.
        for cmd in [
            "workspace.switch",
            "ui.workspace.modeling3d",
            "ui.toggle.historybar",
            "zoom",
            "zoom.extents",
            "pan",
            "view.set",
            "3dorbit",
            "query.solid",
            "document.switch",
        ] {
            assert_eq!(family_of(cmd), HistoryFamily::Marker, "{cmd}");
        }
        // Unknown commands default to drawing.
        assert_eq!(family_of("future.command"), HistoryFamily::Drawing);
    }

    #[test]
    fn chip_styles_keep_state_cues_distinct() {
        let t = Tokens::DARK;
        let normal = chip_style("line", false, false, false, false, false, &t);
        let failed = chip_style("line", true, false, false, false, false, &t);
        let undone = chip_style("line", false, true, false, false, false, &t);
        let marker = chip_style("workspace.switch", false, false, true, false, false, &t);
        // Failed: thicker border, badge, no strikethrough; undone: dimmed and struck through.
        assert!(failed.border_w > normal.border_w);
        assert!(failed.badge && !failed.strike && !failed.dim_icon);
        assert!(undone.strike && undone.dim_icon && !undone.badge);
        assert!(!normal.strike && !normal.badge && !normal.dim_icon);
        // Each family tint differs from the others and from the failed/undone states.
        let edge = |s: &ChipStyle| (s.border.r(), s.border.g(), s.border.b());
        assert_ne!(edge(&normal), edge(&failed));
        assert_ne!(edge(&normal), edge(&undone));
        assert_ne!(edge(&normal), edge(&marker));
        let solid = chip_style("solid.box", false, false, false, false, false, &t);
        let boolean = chip_style("union", false, false, false, false, false, &t);
        let organize = chip_style("layer", false, false, false, false, false, &t);
        let edit = chip_style("move", false, false, false, false, false, &t);
        for (a, b) in [
            (normal, solid),
            (normal, boolean),
            (normal, organize),
            (normal, edit),
            (solid, boolean),
            (solid, organize),
            (boolean, organize),
            (edit, solid),
        ] {
            assert_ne!(edge(&a), edge(&b), "family borders must differ");
        }
        // Selected and hovered only shift the background, never the state cues.
        let selected = chip_style("line", false, false, false, true, false, &t);
        assert_ne!(selected.bg, normal.bg);
        assert_eq!(selected.border, normal.border);
        assert!(!selected.strike && !selected.badge);
    }

    #[test]
    fn family_colours_contrast_with_their_tinted_backgrounds() {
        // The brief name uses the theme's text colour on the family-tinted background: check the
        // worst cases in both themes keep a readable contrast ratio (WCAG AA for small text is
        // 4.5; we assert 4.0 to stay robust across tint arithmetic).
        for t in [Tokens::DARK, Tokens::LIGHT] {
            for cmd in ["line", "move", "solid.box", "union", "layer"] {
                let s = chip_style(cmd, false, false, false, false, false, &t);
                let ratio = contrast(s.fg, s.bg);
                assert!(ratio >= 4.0, "{cmd}: contrast {ratio:.2} too low");
            }
            let failed = chip_style("line", true, false, false, false, false, &t);
            assert!(contrast(failed.fg, failed.bg) >= 4.0, "failed contrast too low");
        }
    }

    #[test]
    fn chips_are_compact() {
        // The redesign's point: many more operations visible at once than the old 140 pt chips
        // (144 pt stride). The stride is a fn call so the assertion stays a runtime check.
        assert!(stride() < 80.0, "stride {} is not compact", stride());
    }

    /// The WCAG contrast ratio between two colours.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let f = |x: u8| {
                let s = f32::from(x) / 255.0;
                if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        };
        let (la, lb) = (lum(a), lum(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }
}
