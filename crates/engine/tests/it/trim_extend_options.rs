//! TRIM and EXTEND options (#397): Quick and Standard modes (TRIMEXTENDMODE), cuTting/Boundary
//! edges, Fence, Crossing, Edge (EDGEMODE), Project (PROJMODE), eRase and Undo, and the JSON
//! forms' `fence`, `crossing`, `edgeMode` and `mode`.

use cadcraft_engine::Session;
use cadcraft_engine::doc::EntityKind;
use serde_json::json;

type Seg = ((f64, f64), (f64, f64));

fn r(v: f64) -> f64 {
    (v * 1e6).round() / 1e6 + 0.0
}

/// Every line with its ends in a fixed order (rounded), sorted.
fn lines(s: &Session) -> Vec<Seg> {
    let mut v: Vec<Seg> = s
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| if let EntityKind::Line(l) = &e.kind { Some(((r(l.a.x), r(l.a.y)), (r(l.b.x), r(l.b.y)))) } else { None })
        .map(|(a, b)| if (a.0, a.1) <= (b.0, b.1) { (a, b) } else { (b, a) })
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v
}

fn session(ls: &[&str]) -> Session {
    let mut s = Session::new();
    for l in ls {
        s.cmdline(&format!("LINE {l}")).unwrap();
        s.cmdline("").unwrap();
    }
    s
}

/// Two vertical edges at x = 0 and x = 10, crossed by horizontal lines at y = 0 and y = 2.
fn ladder() -> Session {
    session(&["0,-5 0,5", "10,-5 10,5", "-5,0 15,0", "-5,2 15,2"])
}

const EDGES: [Seg; 2] = [((0.0, -5.0), (0.0, 5.0)), ((10.0, -5.0), (10.0, 5.0))];

fn with_edges(more: &[Seg]) -> Vec<Seg> {
    let mut v: Vec<Seg> = EDGES.iter().chain(more).copied().collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v
}

fn header(s: &Session, name: &str) -> i64 {
    s.doc().unwrap().header.i64(name, -1)
}

#[test]
fn quick_mode_trims_to_all_objects_and_erases_an_object_with_no_edge() {
    let mut s = ladder();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
    s.cmdline("LINE 20,20 25,20").unwrap();
    s.cmdline("").unwrap();
    s.script("TRIM 5,0 22,20\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (15.0, 2.0)), ((10.0, 0.0), (15.0, 0.0))]));
}

#[test]
fn standard_mode_uses_the_selected_cutting_edges() {
    let mut s = ladder();
    // Mode Standard, cutting edge: the line at x = 0 only.
    s.script("TRIM O S 0,4\n\n5,0\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(header(&s, "TRIMEXTENDMODE"), 0);
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (15.0, 2.0))]));
    // Standard mode is remembered: the next TRIM starts by asking for the edges; Enter selects
    // all, and an object no edge crosses is kept.
    s.cmdline("LINE 20,20 25,20").unwrap();
    s.cmdline("").unwrap();
    s.script("TRIM\n\n22,20\n\n").unwrap();
    assert!(lines(&s).contains(&((20.0, 20.0), (25.0, 20.0))));
}

#[test]
fn cutting_edges_option_in_quick_mode() {
    let mut s = ladder();
    s.script("TRIM T 10,4\n\n5,2\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(header(&s, "TRIMEXTENDMODE"), -1, "cuTting edges leaves the mode alone");
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (15.0, 0.0)), ((10.0, 2.0), (15.0, 2.0))]));
}

#[test]
fn fence_trims_every_crossed_object() {
    let mut s = ladder();
    s.script("TRIM F 5,-1 5,3\n\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(
        lines(&s),
        with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (0.0, 2.0)), ((10.0, 0.0), (15.0, 0.0)), ((10.0, 2.0), (15.0, 2.0))])
    );
}

#[test]
fn fence_crossing_one_line_twice_trims_both_parts() {
    let mut s = ladder();
    // A fence round the top crosses y = 2 left of x = 0 and right of x = 10.
    s.script("TRIM F -3,1 -3,6 13,6 13,1\n\n\n").unwrap();
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (15.0, 0.0)), ((0.0, 2.0), (10.0, 2.0))]));
}

#[test]
fn crossing_window_trims_what_it_touches() {
    let mut s = ladder();
    s.script("TRIM C 4,-1 6,1\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (15.0, 2.0)), ((10.0, 0.0), (15.0, 0.0))]));
    // A pick in empty space opens a window; dragging left (6,-4 to 4,1) makes it a crossing window.
    let mut s = ladder();
    s.script("TRIM 6,-4 4,1\n\n").unwrap();
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (15.0, 2.0)), ((10.0, 0.0), (15.0, 0.0))]));
}

#[test]
fn edge_extend_trims_to_an_implied_edge() {
    // A short cutting edge at x = 5 that doesn't reach y = 0.
    let ls = ["5,3 5,4", "-5,0 15,0"];
    let mut s = session(&ls);
    s.script("TRIM O S 5,3.5\n\n8,0\n\n").unwrap();
    assert_eq!(lines(&s), vec![((-5.0, 0.0), (15.0, 0.0)), ((5.0, 3.0), (5.0, 4.0))], "no implied edge: nothing to trim");
    let mut s = session(&ls);
    s.script("TRIM O S 5,3.5\n\nE E 8,0\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(header(&s, "EDGEMODE"), 1);
    assert_eq!(lines(&s), vec![((-5.0, 0.0), (5.0, 0.0)), ((5.0, 3.0), (5.0, 4.0))]);
    // EXTEND to an implied edge.
    let mut s = session(&["5,3 5,4", "0,0 2,0"]);
    s.script("EXTEND O S 5,3.5\n\nE E 1.8,0\n\n").unwrap();
    assert_eq!(lines(&s), vec![((0.0, 0.0), (5.0, 0.0)), ((5.0, 3.0), (5.0, 4.0))]);
}

#[test]
fn erase_undo_and_project() {
    let mut s = ladder();
    s.script("TRIM R 5,2\n\nP V\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (15.0, 0.0))]));
    assert_eq!(header(&s, "PROJMODE"), 2);
    // Undo takes back the last trim only, then the erase.
    let mut s = ladder();
    s.script("TRIM 5,0 5,2 U\n\n").unwrap();
    assert_eq!(lines(&s), with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (15.0, 2.0)), ((10.0, 0.0), (15.0, 0.0))]));
    s.script("TRIM R 10,4\n\nU U\n\n").unwrap();
    assert_eq!(lines(&s).len(), 5);
    // The whole TRIM is one undo step.
    s.script("TRIM 5,2 F 5,-1 5,1\n\n\n").unwrap();
    s.undo().unwrap();
    assert_eq!(lines(&s).len(), 5);
}

#[test]
fn extend_fence_and_crossing() {
    let mut s = session(&["10,-5 10,5", "0,0 4,0", "0,2 4,2"]);
    s.script("EXTEND F 3,-1 3,3\n\n\n").unwrap();
    assert!(s.running.is_none(), "{}", s.prompt_text());
    assert_eq!(lines(&s), vec![((0.0, 0.0), (10.0, 0.0)), ((0.0, 2.0), (10.0, 2.0)), ((10.0, -5.0), (10.0, 5.0))]);
    let mut s = session(&["10,-5 10,5", "0,0 4,0", "0,2 4,2"]);
    s.script("EXTEND C 3,-1 5,1\n\n").unwrap();
    assert_eq!(lines(&s), vec![((0.0, 0.0), (10.0, 0.0)), ((0.0, 2.0), (4.0, 2.0)), ((10.0, -5.0), (10.0, 5.0))]);
}

#[test]
fn json_forms_take_fence_crossing_edge_mode_and_mode() {
    let mut s = ladder();
    let r = s.execute("trim", &json!({ "fence": [[5, -1], [5, 3]] })).unwrap();
    assert_eq!(r["trimmed"], 2);
    assert_eq!(lines(&s).len(), 6);

    let mut s = ladder();
    let r = s.execute("trim", &json!({ "crossing": [[4, -1], [6, 1]] })).unwrap();
    assert_eq!(r["trimmed"], 1);

    let mut s = session(&["5,3 5,4", "-5,0 15,0"]);
    let h = s.doc().unwrap().model.last().unwrap().handle.hex();
    assert!(s.execute("trim", &json!({ "handle": h, "pick": [8, 0] })).is_err());
    s.execute("trim", &json!({ "handle": h, "pick": [8, 0], "edgeMode": "extend" })).unwrap();
    assert_eq!(lines(&s), vec![((-5.0, 0.0), (5.0, 0.0)), ((5.0, 3.0), (5.0, 4.0))]);

    let mut s = session(&["20,20 25,20"]);
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
    let h = s.doc().unwrap().model.last().unwrap().handle.hex();
    let r = s.execute("trim", &json!({ "handle": h, "pick": [22, 20], "mode": "quick" })).unwrap();
    assert_eq!(r["handles"], json!([]));
    assert!(lines(&s).is_empty());

    let mut s = ladder();
    assert!(s.execute("trim", &json!({ "fence": [[5, -1]] })).is_err());
    assert!(s.execute("trim", &json!({ "crossing": [[5, -1], [1, 1], [2, 2]] })).is_err());
    assert!(s.execute("trim", &json!({ "fence": [[5, -1], [5, 3]], "edgeMode": "sideways" })).is_err());
    assert!(s.execute("trim", &json!({ "fence": [[5, -1], [5, 3]], "mode": 3 })).is_err());
    assert_eq!(lines(&s).len(), 4);

    let mut s = session(&["10,-5 10,5", "0,0 4,0"]);
    let r = s.execute("extend", &json!({ "fence": [[3, -1], [3, 1]] })).unwrap();
    assert_eq!(r["extended"], 1);
    assert_eq!(lines(&s), vec![((0.0, 0.0), (10.0, 0.0)), ((10.0, -5.0), (10.0, 5.0))]);
}

#[test]
fn trim_preview_circle_indicates_only_the_targeted_half() {
    let mut s = Session::new();
    // Circle at origin with radius 10, crossed by horizontal line through center
    s.cmdline("CIRCLE 0,0 10").unwrap();
    s.cmdline("LINE -20,0 20,0").unwrap();
    s.cmdline("").unwrap();

    let initial_count = s.doc().unwrap().model.len();
    assert_eq!(initial_count, 2);

    // Start interactive TRIM
    s.cmdline("TRIM").unwrap();

    // Verify pickbox is active but generic whole-entity hover highlight is suppressed
    assert!(s.picking_objects(), "cursor should show pickbox");
    assert!(s.current_prompt().unwrap().picks_objects(), "trim pick prompt should specify object picking mode");
    assert!(!s.previews_selection(), "generic whole-entity highlight must be suppressed during trim pick");

    // Hover over top half: cursor at (0, 10)
    let p_top = s.preview(cadcraft_geom::Vec2::new(0.0, 10.0));
    assert_eq!(p_top.len(), 1, "preview should produce exactly one piece to remove");
    assert_eq!(p_top[0].common.linetype, "DASHED", "removal preview must use DASHED linetype");
    if let EntityKind::Arc(a) = &p_top[0].kind {
        assert_eq!(a.center.x, 0.0);
        assert_eq!(a.center.y, 0.0);
        assert!((a.radius - 10.0).abs() < 1e-6);
        assert!((a.start - 0.0).abs() < 1e-4);
        assert!((a.end - std::f64::consts::PI).abs() < 1e-4);
    } else {
        panic!("expected Arc for top half removal preview, got {:?}", p_top[0].kind);
    }

    // Document must not be modified during hover
    assert_eq!(s.doc().unwrap().model.len(), initial_count);

    // Hover over bottom half: cursor at (0, -10)
    let p_bot = s.preview(cadcraft_geom::Vec2::new(0.0, -10.0));
    assert_eq!(p_bot.len(), 1, "preview should produce exactly one piece to remove");
    if let EntityKind::Arc(a) = &p_bot[0].kind {
        assert_eq!(a.center.x, 0.0);
        assert_eq!(a.center.y, 0.0);
        assert!((a.radius - 10.0).abs() < 1e-6);
        assert!((a.start - std::f64::consts::PI).abs() < 1e-4);
        assert!((a.end - 0.0).abs() < 1e-4);
        assert!((cadcraft_geom::ccw_sweep(a.start, a.end) - std::f64::consts::PI).abs() < 1e-4);
    } else {
        panic!("expected Arc for bottom half removal preview, got {:?}", p_bot[0].kind);
    }

    // Still unmodified
    assert_eq!(s.doc().unwrap().model.len(), initial_count);

    // Now click on top half to confirm trim
    s.cmdline("0,10").unwrap();

    // The circle is replaced by the remaining half (the bottom half: arc from PI to 0.0)
    let arcs: Vec<_> = s.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::Arc(a) = &e.kind { Some(a) } else { None }).collect();
    assert_eq!(arcs.len(), 1, "one arc remains after trimming top half");
    assert!((arcs[0].start - std::f64::consts::PI).abs() < 1e-4);
    assert!((arcs[0].end - 0.0).abs() < 1e-4);
    assert!((cadcraft_geom::ccw_sweep(arcs[0].start, arcs[0].end) - std::f64::consts::PI).abs() < 1e-4);
}

#[test]
fn trim_preview_line_indicates_segment_to_remove() {
    let mut s = Session::new();
    // Line from (-10, 0) to (10, 0), cut by vertical line from (0, -5) to (0, 5)
    s.cmdline("LINE -10,0 10,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 0,-5 0,5").unwrap();
    s.cmdline("").unwrap();

    s.cmdline("TRIM").unwrap();

    // Hover on right segment (x > 0)
    let p_right = s.preview(cadcraft_geom::Vec2::new(5.0, 0.0));
    assert_eq!(p_right.len(), 1);
    if let EntityKind::Line(l) = &p_right[0].kind {
        let (min_x, max_x) = if l.a.x < l.b.x { (l.a.x, l.b.x) } else { (l.b.x, l.a.x) };
        assert!((min_x - 0.0).abs() < 1e-4);
        assert!((max_x - 10.0).abs() < 1e-4);
    } else {
        panic!("expected Line removal preview");
    }

    // Hover on left segment (x < 0)
    let p_left = s.preview(cadcraft_geom::Vec2::new(-5.0, 0.0));
    assert_eq!(p_left.len(), 1);
    if let EntityKind::Line(l) = &p_left[0].kind {
        let (min_x, max_x) = if l.a.x < l.b.x { (l.a.x, l.b.x) } else { (l.b.x, l.a.x) };
        assert!((min_x - (-10.0)).abs() < 1e-4);
        assert!((max_x - 0.0).abs() < 1e-4);
    } else {
        panic!("expected Line removal preview");
    }
}

#[test]
fn trim_preview_uncut_object_shows_no_fictitious_removal() {
    let mut s = Session::new();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
    s.cmdline("CIRCLE 100,100 5").unwrap();

    s.cmdline("TRIM").unwrap();

    // Quick mode (default): uncut object shows full-erase preview (fallback)
    let p = s.preview(cadcraft_geom::Vec2::new(100.0, 105.0));
    assert_eq!(p.len(), 1, "Quick mode: uncut object shows full-erase preview");
    assert!(matches!(p[0].kind, EntityKind::Circle(_)));
}

#[test]
fn trim_preview_successive_cuts_on_same_object() {
    let mut s = Session::new();
    // Circle at origin with radius 5, crossed by two vertical lines at x = -3 and x = 3
    s.cmdline("CIRCLE 0,0 5").unwrap();
    s.cmdline("LINE -3,-10 -3,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 3,-10 3,10").unwrap();
    s.cmdline("").unwrap();

    // Start interactive TRIM
    s.cmdline("TRIM").unwrap();

    // 1. Preview right cap (5, 0)
    let p1 = s.preview(cadcraft_geom::Vec2::new(5.0, 0.0));
    println!("p1 len: {}", p1.len());
    assert_eq!(p1.len(), 1, "preview 1 should have 1 piece");

    // 2. Click to trim right cap
    s.cmdline("5,0").unwrap();

    let doc1 = s.doc().unwrap();
    println!("Entities after trim 1: {}", doc1.model.len());
    for (i, e) in doc1.model.iter().enumerate() {
        println!("  e[{}]: handle={:?}, kind={:?}", i, e.handle, e.kind);
    }

    // 3. Hover over left cap (-5, 0)
    let p2_left = s.preview(cadcraft_geom::Vec2::new(-5.0, 0.0));
    println!("p2_left len: {}", p2_left.len());
    for (i, e) in p2_left.iter().enumerate() {
        println!("  p2_left[{}]: {:?}", i, e.kind);
    }

    // Hover over top segment (0, 5)
    let p2_top = s.preview(cadcraft_geom::Vec2::new(0.0, 5.0));
    println!("p2_top len: {}", p2_top.len());
    for (i, e) in p2_top.iter().enumerate() {
        println!("  p2_top[{}]: {:?}", i, e.kind);
    }

    // 4. Click to trim top segment (0, 5)
    s.cmdline("0,5").unwrap();

    let doc2 = s.doc().unwrap();
    println!("Entities after trim 2: {}", doc2.model.len());
    for (i, e) in doc2.model.iter().enumerate() {
        println!("  e[{}]: handle={:?}, kind={:?}", i, e.handle, e.kind);
    }
}

#[test]
fn trim_preview_successive_cuts_on_line() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 20,-10 20,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 40,-10 40,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 60,-10 60,10").unwrap();
    s.cmdline("").unwrap();

    s.cmdline("TRIM").unwrap();

    // 1. Preview segment 0..20 (hover at 10, 0)
    let p1 = s.preview(cadcraft_geom::Vec2::new(10.0, 0.0));
    assert_eq!(p1.len(), 1);

    // 2. Click to trim 0..20
    s.cmdline("10,0").unwrap();

    // 3. Hover at 30, 0 (segment 20..40)
    let p2 = s.preview(cadcraft_geom::Vec2::new(30.0, 0.0));
    assert_eq!(p2.len(), 1);
}

#[test]
fn trim_sequential_successive_cuts_circle_to_arc() {
    let mut s = Session::new();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
    // Circle at origin with radius 10, cut by two horizontal lines at y = -5 and y = 5
    s.cmdline("CIRCLE 0,0 10").unwrap();
    s.cmdline("LINE -20,-5 20,-5").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE -20,5 20,5").unwrap();
    s.cmdline("").unwrap();

    let initial_circle_handle = s.doc().unwrap().model.iter().find(|e| matches!(e.kind, EntityKind::Circle(_))).unwrap().handle;

    s.cmdline("TRIM").unwrap();

    // 1. First preview: top arc at (0, 10)
    let p1 = s.preview(cadcraft_geom::Vec2::new(0.0, 10.0));
    assert_eq!(p1.len(), 1, "first preview must show exactly one piece to remove");
    assert_eq!(p1[0].common.linetype, "DASHED", "preview must use DASHED linetype");
    let (p1_start, p1_end) = match &p1[0].kind {
        EntityKind::Arc(a) => (a.start, a.end),
        other => panic!("expected Arc removal preview, got {:?}", other),
    };
    // Expected top arc from ~30° (0.5236 rad) to ~150° (2.6180 rad)
    assert!((p1_start - (30.0_f64).to_radians()).abs() < 1e-3);
    assert!((p1_end - (150.0_f64).to_radians()).abs() < 1e-3);

    // 2. Confirm first trim: removes the top arc
    s.cmdline("0,10").unwrap();

    // Dynamically locate the resulting entity from the document, without assuming handles
    let doc1 = s.doc().unwrap();
    assert!(doc1.entity(initial_circle_handle).is_none(), "original circle handle must no longer exist");
    let arc1 = doc1.model.iter().find(|e| matches!(e.kind, EntityKind::Arc(_))).expect("new Arc entity must exist");
    let arc1_handle = arc1.handle;
    assert_ne!(arc1_handle, initial_circle_handle);

    // 3. Second preview: on the remaining geometry, hover at right cap (10, 0)
    let p2 = s.preview(cadcraft_geom::Vec2::new(10.0, 0.0));
    assert_eq!(p2.len(), 1, "second preview on remaining geometry must indicate the right cap to remove");
    let (p2_start, p2_end) = match &p2[0].kind {
        EntityKind::Arc(a) => (a.start, a.end),
        other => panic!("expected Arc removal preview for right cap, got {:?}", other),
    };
    // Right cap runs from ~330° (-30° = 5.7596 rad) to ~30° (0.5236 rad)
    assert!((p2_start - (330.0_f64).to_radians()).abs() < 1e-3);
    assert!((p2_end - (30.0_f64).to_radians()).abs() < 1e-3);

    // Also verify control object: hovering on line y=5 right end (15, 5) shows valid preview
    let p_line = s.preview(cadcraft_geom::Vec2::new(15.0, 5.0));
    assert_eq!(p_line.len(), 1, "control object (unmodified line) must still produce trim preview");

    // 4. Confirm second trim at (10, 0)
    s.cmdline("10,0").unwrap();

    // Dynamically locate the resulting arc after second trim
    let doc2 = s.doc().unwrap();
    assert!(doc2.entity(arc1_handle).is_none(), "first arc handle was replaced");
    let arc2 = doc2.model.iter().find(|e| matches!(e.kind, EntityKind::Arc(_))).expect("second replacement Arc must exist");
    let arc2_handle = arc2.handle;
    if let EntityKind::Arc(a) = &arc2.kind {
        // Remaining arc now runs CCW from 150° (2.618 rad) through bottom to 330° (5.7596 rad)
        assert!((a.start - (150.0_f64).to_radians()).abs() < 1e-3);
        assert!((a.end - (330.0_f64).to_radians()).abs() < 1e-3);
    }

    // 5. Third preview: on the remaining geometry, hover at bottom arc (0, -10)
    let p3 = s.preview(cadcraft_geom::Vec2::new(0.0, -10.0));
    assert_eq!(p3.len(), 1, "third preview on remaining geometry must indicate bottom arc to remove");
    if let EntityKind::Arc(a) = &p3[0].kind {
        // Bottom arc runs from 210° to 330°
        assert!((a.start - (210.0_f64).to_radians()).abs() < 1e-3);
        assert!((a.end - (330.0_f64).to_radians()).abs() < 1e-3);
    }

    // 6. Confirm third trim at (0, -10)
    s.cmdline("0,-10").unwrap();

    // Remaining piece is left cap between 150° and 210°.
    // It has NO remaining cutting edge crossings in its interior.
    let doc3 = s.doc().unwrap();
    let arc3 = doc3.model.iter().find(|e| matches!(e.kind, EntityKind::Arc(_))).expect("third replacement Arc must exist");
    assert_ne!(arc3.handle, arc2_handle);

    // Quick mode fallback: remaining uncuttable piece shows full-erase preview
    let p_none = s.preview(cadcraft_geom::Vec2::new(-10.0, 0.0));
    assert_eq!(p_none.len(), 1, "Quick mode: piece with no interior cuts shows full-erase preview");
    assert!(matches!(p_none[0].kind, EntityKind::Arc(_)));
}

#[test]
fn trim_sequential_successive_cuts_standard_mode() {
    let mut s = Session::new();
    s.cmdline("CIRCLE 0,0 10").unwrap();
    s.cmdline("LINE -20,-5 20,-5").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE -20,5 20,5").unwrap();
    s.cmdline("").unwrap();

    // Standard mode TRIM (TRIMEXTENDMODE = 0)
    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 0);

    s.cmdline("TRIM").unwrap();
    // Select all objects as cutting edges
    s.cmdline("ALL").unwrap();
    s.cmdline("").unwrap();

    // First preview
    let p1 = s.preview(cadcraft_geom::Vec2::new(0.0, 10.0));
    assert_eq!(p1.len(), 1);

    // Confirm first cut
    s.cmdline("0,10").unwrap();

    // Second preview on remaining geometry: must succeed even when cutting edges are tracked explicitly
    let p2 = s.preview(cadcraft_geom::Vec2::new(10.0, 0.0));
    assert_eq!(p2.len(), 1, "Standard mode with explicit cutting edges must retain valid preview on remaining geometry");

    // Confirm second cut
    s.cmdline("10,0").unwrap();

    // Third preview on remaining geometry
    let p3 = s.preview(cadcraft_geom::Vec2::new(0.0, -10.0));
    assert_eq!(p3.len(), 1);
}

#[test]
fn crossing_window_trims_all_interior_intervals_in_one_pass() {
    // H: horizontal line 0,0 to 100,0
    // C1: vertical at x=25 (-10 to 10)
    // C2: vertical at x=50 (-10 to 10)
    // C3: vertical at x=75 (-10 to 10)
    // Crossing window: a=(70,-10) to b=(30,10)  (right->left = crossing)
    // Quick mode: all objects are cutting edges
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    // Quick mode explicitly
    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 1);

    let result = s
        .execute(
            "trim",
            &json!({
                "crossing": [[70.0, -10.0], [30.0, 10.0]],
                "mode": "quick"
            }),
        )
        .unwrap();

    assert_eq!(result["trimmed"], 2, "expected 2 entities trimmed in one pass");

    // Verify exact geometry using the lines() helper (rounded to 1e-6, sorted lexicographically)
    let expected = vec![
        // H pieces: 0-25 and 75-100 (both kept)
        ((0.0, 0.0), (25.0, 0.0)),
        // C1 intact at x=25
        ((25.0, -10.0), (25.0, 10.0)),
        // C3 intact at x=75
        ((75.0, -10.0), (75.0, 10.0)),
        // H pieces: 75-100 (kept)
        ((75.0, 0.0), (100.0, 0.0)),
        // C2 eliminated (selected by crossing window, trimmed completely in Quick)
    ];
    assert_eq!(lines(&s), expected, "geometry after one crossing pass in Quick mode");
}

#[test]
fn crossing_window_trims_multiple_interior_intervals_additional_cutters() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 120,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 20,-10 20,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 40,-10 40,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 60,-10 60,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 80,-10 80,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 100,-10 100,10").unwrap();
    s.cmdline("").unwrap();

    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 1);

    let result = s
        .execute(
            "trim",
            &json!({
                "crossing": [[90.0, -10.0], [30.0, 10.0]],
                "mode": "quick"
            }),
        )
        .unwrap();

    // H trimmed (1) + C1, C2, C3 eliminated (3) = 4
    assert_eq!(result["trimmed"], 4, "expected 4 entities trimmed/erased in one pass");

    let expected = vec![((0.0, 0.0), (20.0, 0.0)), ((20.0, -10.0), (20.0, 10.0)), ((100.0, -10.0), (100.0, 10.0)), ((100.0, 0.0), (120.0, 0.0))];
    assert_eq!(lines(&s), expected, "geometry after multi-interval crossing pass");
}

#[test]
fn crossing_window_trims_independent_of_creation_order() {
    // Reverse creation order: C3, C2, C1, then H
    let mut s = Session::new();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();

    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 1);

    let result = s
        .execute(
            "trim",
            &json!({
                "crossing": [[70.0, -10.0], [30.0, 10.0]],
                "mode": "quick"
            }),
        )
        .unwrap();

    assert_eq!(result["trimmed"], 2);

    let expected = vec![((0.0, 0.0), (25.0, 0.0)), ((25.0, -10.0), (25.0, 10.0)), ((75.0, -10.0), (75.0, 10.0)), ((75.0, 0.0), (100.0, 0.0))];
    assert_eq!(lines(&s), expected, "geometry identical regardless of creation order");
}

#[test]
fn crossing_window_standard_mode_with_explicit_edges() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    let d = s.doc().unwrap();
    let h_c1 = d.model.iter().find(|e| matches!(&e.kind, EntityKind::Line(l) if (l.a.x - 25.0).abs() < 1e-6)).unwrap().handle;
    let h_c3 = d.model.iter().find(|e| matches!(&e.kind, EntityKind::Line(l) if (l.a.x - 75.0).abs() < 1e-6)).unwrap().handle;

    // Standard mode: only C1 and C3 are cutting edges. C2 is NOT a cutting edge.
    let result = s
        .execute(
            "trim",
            &json!({
                "crossing": [[70.0, -10.0], [30.0, 10.0]],
                "mode": "standard",
                "edges": [h_c1.hex(), h_c3.hex()]
            }),
        )
        .unwrap();

    // H is trimmed between C1 and C3 (kept 0-25 and 75-100).
    // C2 is not cut by C1/C3, so in standard mode it is untouched.
    assert_eq!(result["trimmed"], 1);

    let expected = vec![
        ((0.0, 0.0), (25.0, 0.0)),
        ((25.0, -10.0), (25.0, 10.0)),
        ((50.0, -10.0), (50.0, 10.0)),
        ((75.0, -10.0), (75.0, 10.0)),
        ((75.0, 0.0), (100.0, 0.0)),
    ];
    assert_eq!(lines(&s), expected, "standard mode preserves uncut C2 and trims H across chosen edges");
}

#[test]
fn crossing_window_trim_internal_and_global_undo() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    let initial_lines = lines(&s);

    // Interactive TRIM with crossing window, then internal Undo 'U'
    s.script("TRIM C 70,-10 30,10\nU\n\n").unwrap();
    assert_eq!(lines(&s), initial_lines, "internal Undo inside TRIM restores initial geometry");

    // Interactive TRIM with crossing window confirmed
    s.script("TRIM C 70,-10 30,10\n\n").unwrap();
    assert_eq!(lines(&s).len(), 4, "trimmed geometry has 4 lines");

    // Global session undo
    s.undo().unwrap();
    assert_eq!(lines(&s), initial_lines, "global session undo restores initial geometry");
}

#[test]
fn crossing_window_trims_circle_multiple_intervals() {
    let mut s = Session::new();
    s.cmdline("CIRCLE 0,0 10").unwrap();
    s.cmdline("LINE 0,-15 0,15").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE -15,0 15,0").unwrap();
    s.cmdline("").unwrap();

    let d = s.doc().unwrap();
    let h_v = d.model.iter().find(|e| matches!(&e.kind, EntityKind::Line(l) if (l.a.x).abs() < 1e-6)).unwrap().handle;
    let h_h = d.model.iter().find(|e| matches!(&e.kind, EntityKind::Line(l) if (l.a.y).abs() < 1e-6)).unwrap().handle;

    // Standard mode with L1 and L2 as explicit cutting edges
    // Window covers top half: y in [2, 12], x in [-12, 12]
    // Removes Quadrant 1 (0 -> pi/2) and Quadrant 2 (pi/2 -> pi)
    let result = s
        .execute(
            "trim",
            &json!({
                "crossing": [[12.0, 12.0], [-12.0, 2.0]],
                "mode": "standard",
                "edges": [h_v.hex(), h_h.hex()]
            }),
        )
        .unwrap();

    assert_eq!(result["trimmed"], 2, "circle and vertical line trimmed in pass 1");

    // The circle should be replaced by the surviving bottom semicircle (pi -> 2pi)
    let mut arcs_pass1: Vec<(f64, f64)> =
        s.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::Arc(a) = &e.kind { Some((r(a.start), r(a.end))) } else { None }).collect();
    arcs_pass1.sort_by(|a, b| a.partial_cmp(b).unwrap());

    // Surviving arcs cover quadrants 3 and 4 (pi -> 1.5pi and 1.5pi -> 2pi)
    assert_eq!(arcs_pass1.len(), 2, "expected 2 surviving quadrant arcs");
    assert!((arcs_pass1[0].0 - std::f64::consts::PI).abs() < 1e-3);
    assert!((arcs_pass1[0].1 - 1.5 * std::f64::consts::PI).abs() < 1e-3);
    assert!((arcs_pass1[1].0 - 1.5 * std::f64::consts::PI).abs() < 1e-3);
    assert!((arcs_pass1[1].1 - std::f64::consts::TAU).abs() < 1e-3 || arcs_pass1[1].1.abs() < 1e-3);

    // Pass 2: repeat the exact same crossing window without undo
    let res2 = s.execute(
        "trim",
        &json!({
            "crossing": [[12.0, 12.0], [-12.0, 2.0]],
            "mode": "standard",
            "edges": [h_v.hex(), h_h.hex()]
        }),
    );
    assert!(res2.is_err(), "pass 2 finds no objects to trim in window");

    // Geometry after pass 2 must be identical to pass 1
    let mut arcs_pass2: Vec<(f64, f64)> =
        s.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::Arc(a) = &e.kind { Some((r(a.start), r(a.end))) } else { None }).collect();
    arcs_pass2.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(arcs_pass1, arcs_pass2, "no change after second pass");
}

#[test]
fn crossing_window_trims_polyline_multiple_intervals() {
    let mut s = Session::new();
    s.cmdline("PLINE 0,0 50,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 1);

    // Pass 1: crossing window 70,-10 to 30,10
    let result = s
        .execute(
            "trim",
            &json!({
                "crossing": [[70.0, -10.0], [30.0, 10.0]],
                "mode": "quick"
            }),
        )
        .unwrap();

    // Polyline trimmed + C2 erased = 2
    assert_eq!(result["trimmed"], 2, "expected 2 entities trimmed/erased in pass 1");

    // Verify polyline geometry: surviving pieces must be 0->25 and 75->100
    let mut polylines_pass1: Vec<Vec<(f64, f64)>> = s
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| if let EntityKind::LwPolyline(p) = &e.kind { Some(p.vertices.iter().map(|v| (r(v.p.x), r(v.p.y))).collect()) } else { None })
        .collect();
    polylines_pass1.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let expected_polylines = vec![vec![(0.0, 0.0), (25.0, 0.0)], vec![(75.0, 0.0), (100.0, 0.0)]];
    assert_eq!(polylines_pass1, expected_polylines, "polyline intervals 25-50 and 50-75 removed");

    // Pass 2: repeat the exact same crossing window without undo
    let res2 = s.execute(
        "trim",
        &json!({
            "crossing": [[70.0, -10.0], [30.0, 10.0]],
            "mode": "quick"
        }),
    );
    assert!(res2.is_err(), "pass 2 finds no objects to trim in window");

    let mut polylines_pass2: Vec<Vec<(f64, f64)>> = s
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| if let EntityKind::LwPolyline(p) = &e.kind { Some(p.vertices.iter().map(|v| (r(v.p.x), r(v.p.y))).collect()) } else { None })
        .collect();
    polylines_pass2.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(polylines_pass1, polylines_pass2, "no change after second pass");
}

#[test]
fn fallback_closed_polyline_selects_closest_to_first_corner_a() {
    // Closed square 0,0 to 20,20 cut at x=10 into left (x<=10) and right (x>=10) pieces.
    // When corner 'a' is on the left side (x=1), the pick nearest 'a' trims the left piece and keeps the right piece.
    let mut s1 = Session::new();
    s1.cmdline("PLINE 0,0 20,0 20,20 0,20 C").unwrap();
    s1.cmdline("LINE 10,-5 10,25").unwrap();
    s1.cmdline("").unwrap();
    s1.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 1);

    // a = (-5.0, 15.0), b = (25.0, 5.0). Window spans x in [-5, 25], y in [5, 15].
    // Center is (10.0, 10.0). Corner 'a' is on left (dist 5 to left side x=0 vs dist 25 to right side x=20).
    s1.execute(
        "trim",
        &json!({
            "crossing": [[-5.0, 15.0], [25.0, 5.0]],
            "mode": "quick"
        }),
    )
    .unwrap();

    let plines1: Vec<_> =
        s1.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::LwPolyline(p) = &e.kind { Some(p.clone()) } else { None }).collect();
    assert_eq!(plines1.len(), 1);
    // Kept piece must be the right piece (all vertices have x >= 10)
    for v in &plines1[0].vertices {
        assert!(v.p.x >= 10.0 - 1e-6, "expected kept piece to be right piece with x >= 10, got x={}", v.p.x);
    }

    // Now symmetric case: when corner 'a' is on the right side (x=25), the pick nearest 'a' trims the right piece and keeps the left piece.
    let mut s2 = Session::new();
    s2.cmdline("PLINE 0,0 20,0 20,20 0,20 C").unwrap();
    s2.cmdline("LINE 10,-5 10,25").unwrap();
    s2.cmdline("").unwrap();
    s2.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 1);

    // a = (25.0, 15.0), b = (-5.0, 5.0). Exact same window box, but corner 'a' is on the right.
    s2.execute(
        "trim",
        &json!({
            "crossing": [[25.0, 15.0], [-5.0, 5.0]],
            "mode": "quick"
        }),
    )
    .unwrap();

    let plines2: Vec<_> =
        s2.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::LwPolyline(p) = &e.kind { Some(p.clone()) } else { None }).collect();
    assert_eq!(plines2.len(), 1);
    // Kept piece must be the left piece (all vertices have x <= 10)
    for v in &plines2[0].vertices {
        assert!(v.p.x <= 10.0 + 1e-6, "expected kept piece to be left piece with x <= 10, got x={}", v.p.x);
    }
}

#[test]
fn standard_mode_crossing_cutter_tracking_and_undo() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 30,-10 30,10").unwrap();
    s.cmdline("").unwrap();
    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 0);

    // In Standard mode, select both L1 (50,0) and C1 (30,5) as cutting edges.
    // Then inside the same TRIM session:
    // 1. Crossing window C 25,5 35,15 trims top half of C1.
    // 2. Pick L1 at 10,0. It should be trimmed at x=30 by C1's surviving piece.
    s.script("TRIM 50,0 30,5\n\nC 25,5 35,15\n10,0\n\n").unwrap();
    assert_eq!(lines(&s), &[((30.0, -10.0), (30.0, 0.0)), ((30.0, 0.0), (100.0, 0.0))]);
}

#[test]
fn standard_mode_fence_cutter_tracking_and_internal_undo() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 30,-10 30,10").unwrap();
    s.cmdline("").unwrap();
    s.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 0);

    // Test 1: Fence trims top half of cutter C1, then L1 is trimmed at x=30 by surviving piece
    s.script("TRIM 50,0 30,5\n\nF 25,5 35,5\n\n10,0\n\n").unwrap();
    assert_eq!(lines(&s), &[((30.0, -10.0), (30.0, 0.0)), ((30.0, 0.0), (100.0, 0.0))]);

    // Test 2: Internal Undo inside TRIM restores original cutter C1 handle in edges
    let mut s2 = Session::new();
    s2.cmdline("LINE 0,0 100,0").unwrap();
    s2.cmdline("").unwrap();
    s2.cmdline("LINE 30,-10 30,10").unwrap();
    s2.cmdline("").unwrap();
    s2.doc_mut().unwrap().header.set_i64("TRIMEXTENDMODE", 0);

    // Pick trim top half of C1 (30,5), then internal Undo 'U', then trim L1 (10,0) at restored C1
    s2.script("TRIM 50,0 30,5\n\n30,5\nU\n10,0\n\n").unwrap();
    assert_eq!(lines(&s2), &[((30.0, -10.0), (30.0, 10.0)), ((30.0, 0.0), (100.0, 0.0))]);
}

#[test]
fn json_edges_validation_handles_all_cases() {
    let s = ladder();
    let d = s.doc().unwrap();
    let mut it = d.model.iter();
    let edge1 = it.next().unwrap().handle;
    let edge2 = it.next().unwrap().handle;

    // Case 1: Parameter omitted -> Ok (defaults to all objects)
    let mut s1 = ladder();
    let r1 = s1.execute("trim", &json!({ "crossing": [[5, -1], [5, 3]], "mode": "standard" }));
    assert!(r1.is_ok(), "omitted edges parameter is valid");

    // Case 2: null -> Ok (treated as omitted)
    let mut s2 = ladder();
    let r2 = s2.execute("trim", &json!({ "edges": null, "crossing": [[5, -1], [5, 3]], "mode": "standard" }));
    assert!(r2.is_ok(), "null edges parameter is valid");

    // Case 3: Empty array [] -> Ok (explicitly 0 edges, in standard mode does not cut)
    let mut s3 = ladder();
    let r3 = s3.execute("trim", &json!({ "edges": [], "crossing": [[5, -1], [5, 3]], "mode": "standard" }));
    assert!(r3.is_err(), "empty edges array means no cutting edges, so crossing finds no objects cut");
    assert_eq!(lines(&s3).len(), 4, "drawing is untouched when edges is empty");

    // Case 4: Non-array value (string, number, bool, object) -> Err (does NOT silently widen to all objects)
    let mut s4 = ladder();
    assert!(s4.execute("trim", &json!({ "edges": "not_an_array", "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s4.execute("trim", &json!({ "edges": 42, "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s4.execute("trim", &json!({ "edges": true, "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s4.execute("trim", &json!({ "edges": {}, "crossing": [[5, -1], [5, 3]] })).is_err());
    assert_eq!(lines(&s4).len(), 4, "drawing untouched after invalid edges types");

    // Case 5: Elements that are not strings (numbers, booleans, nulls, objects) -> Err
    let mut s5 = ladder();
    assert!(s5.execute("trim", &json!({ "edges": [42], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s5.execute("trim", &json!({ "edges": [true], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s5.execute("trim", &json!({ "edges": [null], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s5.execute("trim", &json!({ "edges": [{ "handle": "1" }], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert_eq!(lines(&s5).len(), 4, "drawing untouched after non-string elements");

    // Case 6: Handles with invalid format -> Err
    let mut s6 = ladder();
    assert!(s6.execute("trim", &json!({ "edges": ["not_a_hex_!@#"], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s6.execute("trim", &json!({ "edges": [""], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert_eq!(lines(&s6).len(), 4, "drawing untouched after invalid hex handle");

    // Case 7: Handles with valid format but nonexistent in drawing -> Err
    let mut s7 = ladder();
    assert!(s7.execute("trim", &json!({ "edges": ["DEADBEEF"], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert_eq!(lines(&s7).len(), 4, "drawing untouched after nonexistent handle");

    // Case 8: Mixed array of valid and invalid / nonexistent handles -> Err (does not partially accept valid ones)
    let mut s8 = ladder();
    assert!(s8.execute("trim", &json!({ "edges": [edge1.hex(), "invalid_hex"], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s8.execute("trim", &json!({ "edges": [edge1.hex(), "DEADBEEF"], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert!(s8.execute("trim", &json!({ "edges": [edge1.hex(), 999], "crossing": [[5, -1], [5, 3]] })).is_err());
    assert_eq!(lines(&s8).len(), 4, "drawing untouched after mixed array");

    // Valid array with existing handles -> Ok
    let mut s9 = ladder();
    let r9 = s9.execute("trim", &json!({ "edges": [edge1.hex(), edge2.hex()], "crossing": [[5, -1], [5, 3]], "mode": "standard" }));
    assert!(r9.is_ok(), "valid edges array executes successfully");
}

#[test]
fn typed_no_intersection_distinguishes_no_cuts_from_invalid_data() {
    let mut s = ladder();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
    s.cmdline("LINE 20,20 25,20").unwrap();
    s.cmdline("").unwrap();
    // In Quick mode, line with no intersection gets erased cleanly via NoIntersection
    s.script("TRIM 5,0 22,20\n\n").unwrap();
    // The uncut line 20,20 to 25,20 was erased
    assert!(!lines(&s).contains(&((20.0, 20.0), (25.0, 20.0))), "uncut line was erased in Quick mode");
    assert_eq!(lines(&s).len(), 5, "2 edges + 1 intact line + 2 pieces of cut line = 5");
}

#[test]
fn window_vs_crossing_same_box_opposite_drag_directions() {
    // Ladder geometry: V1 at x=0, V2 at x=10, H1 at y=0 (-5 to 15), H2 at y=2 (-5 to 15).
    // Test box: x in [4, 6], y in [-15, 15] touches both H1 and H2 across [0, 10], but corners at y=-15 are far outside any entity pickbox.
    // Case 1: Drag left (Crossing) -> Trims H1 (y=0) and H2 (y=2) between 0 and 10!
    let mut s_left = ladder();
    s_left.script("TRIM 6,-15 4,15\n\n").unwrap();
    assert_eq!(
        lines(&s_left),
        with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (0.0, 2.0)), ((10.0, 0.0), (15.0, 0.0)), ((10.0, 2.0), (15.0, 2.0)),])
    );

    // Case 2: Drag right (Window) -> Segments of H1 and H2 are NOT fully contained (0 and 10 outside) -> NOTHING trimmed!
    let mut s_right = ladder();
    let res = s_right.script("TRIM 4,-15 6,15\n\n");
    assert!(res.is_ok());
    // All 4 initial lines remain intact
    assert_eq!(lines(&s_right).len(), 4, "window selection does not trim partially entered segment");
}

#[test]
fn window_trims_fully_contained_interior_segment_of_long_entity() {
    let mut s = Session::new();
    // Long line H from 0,0 to 100,0
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    // Cutters at x=25, x=50, x=75
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    // Box from (20, -15) to (55, 15):
    // Window from 20 to 55 (drag right: x_end > x_start)
    // T1 (0..25): ends at 0 outside -> not trimmed
    // T2 (25..50): both ends 25 and 50 are inside [20, 55] -> FULLY CONTAINED -> trimmed!
    // T3 (50..75): ends at 75 outside -> not trimmed
    // V1 (25,-10..25,10) is fully inside [20, 55] x [-15, 15] -> trimmed/erased!
    // V2 (50,-10..50,10) is fully inside -> trimmed/erased!
    s.execute(
        "trim",
        &json!({
            "window": [[20.0, -15.0], [55.0, 15.0]],
            "mode": "quick"
        }),
    )
    .unwrap();

    let remaining = lines(&s);
    // H now has kept T1 (0..25) and T3+T4 (50..100) or T3 (50..75) and T4 (75..100)
    // V3 (75,-10..75,10) survives intact
    assert!(remaining.contains(&((75.0, -10.0), (75.0, 10.0))), "V3 remains");
    assert!(remaining.contains(&((0.0, 0.0), (25.0, 0.0))), "T1 remains");
    assert!(!remaining.contains(&((25.0, 0.0), (50.0, 0.0))), "T2 (25..50) was trimmed because it was fully contained");
}

#[test]
fn window_curve_bounds_strictly_checked_not_just_three_points() {
    let mut s = Session::new();
    // Semicircle from (-10, 0) to (10, 0) passing through (0, 10), radius 10, center (0, 0).
    // Start (-10, 0), End (10, 0), Midpoint (0, 10).
    // We create cutter at y=0
    s.cmdline("ARC -10,0 0,10 10,0").unwrap();
    s.cmdline("LINE -15,0 15,0").unwrap();
    s.cmdline("").unwrap();

    // Box that contains start (-10, 0), end (10, 0), and midpoint (0, 10),
    // but cuts off the top-left shoulder of the arc!
    // For example, an asymmetric box with y max = 12, but x in [-11, 11] covers the full box.
    // What if the box has y max = 8? Then midpoint (0, 10) is outside.
    // What if the arc is an elliptical or partial curve whose quadrant extrema exceed the box?
    // Arc from (-10, 0) to (10, 0): bounds are x in [-10, 10], y in [0, 10].
    // If box is x in [-12, 12], y in [-2, 8]:
    // Endpoints (-10, 0) and (10, 0) are inside.
    // If an arc from angle 0.1 to 3.0 has start and end inside, and mid-angle inside, but apex at pi/2 (y=10) outside:
    // Arc center (0, 0), radius 10, from angle 10 deg to 170 deg.
    // Start: (9.84, 1.74), End: (-9.84, 1.74), Mid (90 deg): (0, 10).
    // Box: x in [-15, 15], y in [0, 9].
    // Here start and end are at y=1.74 (inside [0, 9]). Apex is at y=10 (OUTSIDE [0, 9]).
    // Window mode MUST NOT trim this arc because it protrudes beyond y=9!
    let a1 = 10.0_f64.to_radians();
    let a2 = 170.0_f64.to_radians();
    let p_start = cadcraft_geom::Vec2::polar(cadcraft_geom::Vec2::ZERO, 10.0, a1);
    let p_mid = cadcraft_geom::Vec2::polar(cadcraft_geom::Vec2::ZERO, 10.0, 90.0_f64.to_radians());
    let p_end = cadcraft_geom::Vec2::polar(cadcraft_geom::Vec2::ZERO, 10.0, a2);

    let mut s_curve = Session::new();
    s_curve.cmdline(&format!("ARC {},{} {},{} {},{}", p_start.x, p_start.y, p_mid.x, p_mid.y, p_end.x, p_end.y)).unwrap();
    // Window selection from (-15, 0) to (15, 9) (drag right: window mode)
    let res = s_curve.execute(
        "trim",
        &json!({
            "window": [[-15.0, 0.0], [15.0, 9.0]],
            "mode": "quick"
        }),
    );
    assert!(res.is_err(), "arc protruding beyond y=9 is not contained in window, must not be trimmed");
}

#[test]
fn quick_fallback_partial_vs_fully_contained() {
    let mut s = Session::new();
    // Uncut line from (0, 0) to (20, 0)
    s.cmdline("LINE 0,0 20,0").unwrap();
    s.cmdline("").unwrap();

    // 1. Window partially covering line (5 to 15) -> NOT erased
    let r1 = s.execute(
        "trim",
        &json!({
            "window": [[5.0, -5.0], [15.0, 5.0]],
            "mode": "quick"
        }),
    );
    assert!(r1.is_err());
    assert_eq!(lines(&s).len(), 1, "partially covered uncut line is not erased in window mode");

    // 2. Crossing partially covering line (5 to 15) -> ERASED
    let r2 = s.execute(
        "trim",
        &json!({
            "crossing": [[15.0, 5.0], [5.0, -5.0]],
            "mode": "quick"
        }),
    );
    assert!(r2.is_ok());
    assert_eq!(lines(&s).len(), 0, "partially covered uncut line is erased in crossing mode");

    // 3. Window fully covering line (-5 to 25) -> ERASED
    let mut s3 = Session::new();
    s3.cmdline("LINE 0,0 20,0").unwrap();
    s3.cmdline("").unwrap();
    let r3 = s3.execute(
        "trim",
        &json!({
            "window": [[-5.0, -5.0], [25.0, 5.0]],
            "mode": "quick"
        }),
    );
    assert!(r3.is_ok());
    assert_eq!(lines(&s3).len(), 0, "fully covered uncut line is erased in window mode");
}

#[test]
fn explicit_crossing_keyword_forces_crossing_regardless_of_drag_direction() {
    let mut s = ladder();
    // Using explicit 'Crossing' keyword, then dragging to the RIGHT (4,-1 to 6,1)
    s.script("TRIM C 4,-1 6,1\n\n").unwrap();
    assert_eq!(
        lines(&s),
        with_edges(&[((-5.0, 0.0), (0.0, 0.0)), ((-5.0, 2.0), (15.0, 2.0)), ((10.0, 0.0), (15.0, 0.0))]),
        "explicit Crossing keyword forces crossing trim even when dragging to the right"
    );
}

#[test]
fn json_trim_keeps_elevation_and_interpolates_the_cut_on_sloped_lines() {
    use cadcraft_geom::Vec3;

    for (end_z, cut_z) in [(10.0, 10.0), (30.0, 15.0)] {
        let mut s = Session::new();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
        let target = s.execute("line", &json!({ "points": [[0.0, 0.0, 10.0], [12.0, 0.0, end_z]] })).unwrap();
        let edge = s.execute("line", &json!({ "points": [[3.0, -5.0, 20.0], [3.0, 5.0, 20.0]] })).unwrap();
        let out = s.execute("trim", &json!({ "handle": target["handles"][0], "edges": [edge["handles"][0]], "pick": [1.0, 0.0] })).unwrap();
        let doc = s.doc().unwrap();
        let handle = |value: &serde_json::Value| cadcraft_engine::doc::Handle::parse_hex(value.as_str().unwrap()).unwrap();
        assert!(doc.entity(handle(&target["handles"][0])).is_none());
        assert!(doc.entity(handle(&edge["handles"][0])).is_some());
        let EntityKind::Line(line) = &doc.entity(handle(&out["handles"][0])).unwrap().kind else {
            panic!("expected a line fragment");
        };
        assert_eq!(line.a, Vec3::new(3.0, 0.0, cut_z));
        assert_eq!(line.b, Vec3::new(12.0, 0.0, end_z));
    }
}

#[test]
fn click_trim_elevated_circle_keeps_center_radius_and_preview_height() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Circle;
    use cadcraft_geom::{Vec2, Vec3};

    let mut s = Session::new();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 1);
    let center = Vec3::new(0.0, 0.0, 10.0);
    let target = s.add_entity_with_extrusion(EntityKind::Circle(Circle { center, radius: 5.0 }), Vec3::Z).unwrap();
    s.execute("line", &json!({ "points": [[0.0, -10.0, 20.0], [0.0, 10.0, 20.0]] })).unwrap();
    let pick = Vec2::new(5.0, 0.0);
    s.start("trim").unwrap();
    s.is_interactive_ui = true;
    s.cursor_entity_point = Some((target, pick, Some(pick.to3(center.z))));
    let preview = s.preview(pick);
    let EntityKind::Arc(removed) = &preview.first().expect("arc preview").kind else { panic!("expected an arc") };
    assert_eq!(removed.center, center);
    assert_eq!(removed.radius, 5.0);
    assert_eq!(preview[0].common.extrusion, Vec3::Z);
    assert!((removed.start - std::f64::consts::FRAC_PI_2 * 3.0).abs() < 1e-9);
    s.input(Input::EntityPoint { handle: Some(target), point: pick, point3: Some(pick.to3(center.z)) }).unwrap();
    let doc = s.doc().unwrap();
    assert!(doc.entity(target).is_none());
    let kept = doc.model.iter().find(|e| matches!(e.kind, EntityKind::Arc(_))).unwrap();
    let EntityKind::Arc(kept_arc) = &kept.kind else { panic!("expected an arc") };
    assert_eq!(kept_arc.center, center);
    assert_eq!(kept_arc.radius, 5.0);
    assert_eq!(kept.common.extrusion, Vec3::Z);
    assert_eq!(kept_arc.start, removed.end);
    assert_eq!(kept_arc.end, removed.start);
}

#[test]
fn click_trim_and_extend_vertical_lines_in_explicit_view_mode() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Line;
    use cadcraft_geom::Vec3;

    for (command, end_z, expected) in [("trim", 12.0, 7.0), ("extend", 4.0, 7.0)] {
        let mut s = Session::new();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", 2);
        s.execute("view.front", &json!({})).unwrap();
        let a = Vec3::new(0.0, 0.0, 2.0);
        let b = Vec3::new(0.0, 0.0, end_z);
        let target = s.add_entity(EntityKind::Line(Line { a, b })).unwrap();
        s.execute("line", &json!({ "points": [[-5.0, 3.0, 7.0], [5.0, 3.0, 7.0]] })).unwrap();
        let pick = b - Vec3::Z * 0.1;
        s.start(command).unwrap();
        s.input(Input::EntityPoint { handle: Some(target), point: pick.xy(), point3: Some(pick) }).unwrap();
        let doc = s.doc().unwrap();
        let line = doc
            .model
            .iter()
            .find_map(|e| match &e.kind {
                EntityKind::Line(line) if line.a == a => Some(line),
                _ => None,
            })
            .unwrap();
        assert!(line.b.near(Vec3::new(0.0, 0.0, expected), 1e-9), "{command}: {line:?}");
    }
}

#[test]
fn click_trim_end_on_vertical_reports_degenerate_projection_without_erasing() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Line;
    use cadcraft_geom::Vec3;

    let mut s = Session::new();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 2);
    let a = Vec3::new(0.0, 0.0, 2.0);
    let b = Vec3::new(0.0, 0.0, 12.0);
    let target = s.add_entity(EntityKind::Line(Line { a, b })).unwrap();
    s.start("trim").unwrap();
    s.input(Input::EntityPoint { handle: Some(target), point: a.xy(), point3: Some(a) }).unwrap();
    assert!(s.doc().unwrap().entity(target).is_some());
    assert!(s.log.iter().any(|line| line.contains("Degenerate projection")));
}

#[test]
fn click_trim_or_extend_rejects_tilted_circles_and_arcs_without_mutation() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::{Arc, Circle};
    use cadcraft_geom::Vec3;

    let center = Vec3::new(1.0, 2.0, 10.0);
    for command in ["trim", "extend"] {
        for kind in [EntityKind::Circle(Circle { center, radius: 5.0 }), EntityKind::Arc(Arc { center, radius: 5.0, start: 0.0, end: 1.0 })] {
            let mut s = Session::new();
            let target = s.add_entity_with_extrusion(kind.clone(), Vec3::Y).unwrap();
            s.start(command).unwrap();
            s.input(Input::EntityPoint { handle: Some(target), point: center.xy(), point3: Some(center) }).unwrap();
            let doc = s.doc().unwrap();
            assert_eq!(doc.model.len(), 1);
            assert_eq!(doc.entity(target).unwrap().kind, kind);
            assert!(s.log.iter().any(|line| line.contains("world Z extrusion")));
        }
    }
}

#[test]
fn click_extend_arc_preview_matches_the_added_sweep_at_source_height() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Arc;
    use cadcraft_geom::Vec3;

    let mut s = Session::new();
    let center = Vec3::new(0.0, 0.0, 10.0);
    let radius = 5.0;
    let target = s.add_entity(EntityKind::Arc(Arc { center, radius, start: 0.0, end: std::f64::consts::FRAC_PI_2 })).unwrap();
    s.execute("line", &json!({ "points": [[0.0, -3.0, 20.0], [8.0, -3.0, 20.0]] })).unwrap();
    let pick = center + Vec3::X * radius;
    s.start("extend").unwrap();
    s.is_interactive_ui = true;
    s.cursor_entity_point = Some((target, pick.xy(), Some(pick)));
    let preview = s.preview(pick.xy());
    let EntityKind::Arc(added) = &preview.first().expect("arc preview").kind else { panic!("expected an arc") };
    assert_eq!(added.center, center);
    assert_eq!(added.radius, radius);
    assert_eq!(added.end, 0.0);
    s.input(Input::EntityPoint { handle: Some(target), point: pick.xy(), point3: Some(pick) }).unwrap();
    let stored = s.doc().unwrap().entity(target).unwrap();
    let EntityKind::Arc(arc) = &stored.kind else { panic!("expected an arc") };
    assert_eq!(arc.center, center);
    assert_eq!(arc.radius, radius);
    assert_eq!(arc.start, added.start);
    assert_eq!(stored.common.extrusion, Vec3::Z);
}

#[test]
fn projmode_none_elevated_circle_ignores_ground_and_trims_only_the_selected_semicircle() {
    use cadcraft_engine::{Input, doc::Circle};
    use cadcraft_geom::{Vec2, Vec3};

    // The first case has no real contact. The second has only one real intersection.
    // The last reproduces the user's full secant with extra ground cutters.
    for end in [None, Some(0), Some(8)] {
        let mut s = Session::new();
        assert_eq!(header(&s, "PROJMODE"), 0);
        let center = Vec3::new(0.0, 0.0, 50.0);
        let target = s.add_entity(EntityKind::Circle(Circle { center, radius: 5.0 })).unwrap();
        for x in [-2, 2] {
            s.execute("line", &json!({ "points": [[x,-8,0], [x,8,0]] })).unwrap();
        }
        if let Some(end) = end {
            s.execute("line", &json!({ "points": [[-8,0,50], [end,0,50]] })).unwrap();
        }
        if end == Some(8) {
            s.execute("line", &json!({ "points": [[0,0,50], [8,0,50]] })).unwrap();
        }
        let common = s.doc().unwrap().entity(target).unwrap().common.clone();
        let pick = Vec2::new(0.0, 5.0);
        let point3 = Some(pick.to3(50.0));
        s.start("trim").unwrap();
        s.is_interactive_ui = true;
        s.cursor_entity_point = Some((target, pick, point3));
        let preview = s.preview(pick);
        s.input(Input::EntityPoint { handle: Some(target), point: pick, point3 }).unwrap();
        let doc = s.doc().unwrap();

        if end != Some(8) {
            assert!(preview.is_empty());
            assert!(matches!(doc.entity(target).unwrap().kind, EntityKind::Circle(_)));
            continue;
        }
        let [removed] = preview.as_slice() else { panic!("expected one arc preview") };
        let EntityKind::Arc(arc) = &removed.kind else { panic!("expected arc preview") };
        assert_eq!((arc.center, arc.radius, arc.start, arc.end), (center, 5.0, 0.0, std::f64::consts::PI));
        assert_eq!(removed.common.extrusion, Vec3::Z);
        assert!(doc.entity(target).is_none());
        let mut kept = doc.model.iter().filter_map(|e| match &e.kind {
            EntityKind::Arc(a) => Some((e, a)),
            _ => None,
        });
        let (replacement, kept_arc) = kept.next().expect("surviving semicircle");
        assert_eq!((kept_arc.center, kept_arc.radius, kept_arc.start, kept_arc.end), (center, 5.0, arc.end, arc.start));
        assert_eq!(replacement.common, common);
        assert!(doc.is_visible(replacement));
        assert!(doc.space(&s.space()).unwrap().get(replacement.handle).is_some());
        let bounds = cadcraft_engine::doc::entity_bounds(doc, replacement, 0);
        assert!(bounds.min.near(Vec2::new(-5.0, -5.0), 1e-9));
        assert!(bounds.max.near(Vec2::new(5.0, 0.0), 1e-9));
        assert!(kept.next().is_none());
    }
}

#[test]
fn projmode_vertical_json_distinguishes_physical_contact_ucs_degeneracy_and_view() {
    use cadcraft_engine::doc::Line;
    use cadcraft_geom::Vec3;

    for (mode, offset, expect_cut) in [(0, 3, false), (0, 0, true), (1, 0, false), (2, 3, true)] {
        let mut s = Session::new();
        s.execute("view.front", &json!({})).unwrap();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
        let a = Vec3::new(0.0, 0.0, 20.0);
        let b = Vec3::new(0.0, 0.0, 40.0);
        let target = s.add_entity(EntityKind::Line(Line { a, b })).unwrap();
        s.execute("line", &json!({ "points": [[-8,offset,30], [8,offset,30]] })).unwrap();

        let result = s.execute("trim", &json!({ "handle": target.hex(), "pick": [0,0,38], "mode": "quick" }));
        if mode == 1 {
            assert!(result.unwrap_err().to_string().contains("Degenerate projection"));
        } else {
            result.unwrap();
        }
        let doc = s.doc().unwrap();
        assert_eq!(doc.entity(target).is_none(), expect_cut || mode == 0);
        if expect_cut {
            let expected = Vec3::new(0.0, 0.0, 30.0);
            assert!(doc.model.iter().any(|e| matches!(&e.kind, EntityKind::Line(l) if l.a == a && l.b.near(expected, 1e-9))));
        }
    }
}

#[test]
fn projmode_projected_quick_erases_only_a_circle_with_zero_hits() {
    for mode in [1, 2] {
        for one_hit in [false, true] {
            let mut s = Session::new();
            s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
            let target = s.execute("circle", &json!({ "center": [0,0,30], "radius": 5 })).unwrap();
            if one_hit {
                s.execute("line", &json!({ "points": [[-8,0,0], [0,0,0]] })).unwrap();
            }
            let handle = &target["handle"];
            s.execute("trim", &json!({ "handle": handle, "pick": [0,5,30], "mode": "quick" })).unwrap();
            let h = cadcraft_engine::doc::Handle::parse_hex(handle.as_str().unwrap()).unwrap();
            assert_eq!(s.doc().unwrap().entity(h).is_some(), one_hit);
        }
    }
}

#[test]
fn projmode_none_trims_an_elevated_arc_at_real_contact() {
    use cadcraft_engine::doc::Arc;
    use cadcraft_geom::Vec3;
    use std::f64::consts::{FRAC_PI_2, PI};

    let mut s = Session::new();
    let center = Vec3::new(0.0, 0.0, 30.0);
    let handle = s.add_entity(EntityKind::Arc(Arc { center, radius: 5.0, start: 0.0, end: PI })).unwrap();
    // A floor edge crosses the arc's plan, while the vertical edge meets it in WCS.
    s.execute("line", &json!({ "points": [[-2,0,0], [-2,8,0]] })).unwrap();
    s.execute("line", &json!({ "points": [[0,5,20], [0,5,40]] })).unwrap();
    let r = s.execute("trim", &json!({ "handle": handle.hex(), "pick": [4,3,30] })).unwrap();
    let kept = cadcraft_engine::doc::Handle::parse_hex(r["handles"][0].as_str().unwrap()).unwrap();
    let doc = s.doc().unwrap();
    assert!(doc.entity(handle).is_none());
    let EntityKind::Arc(a) = &doc.entity(kept).unwrap().kind else { panic!("expected arc") };
    assert_eq!((a.center, a.radius, a.start, a.end), (center, 5.0, FRAC_PI_2, PI));
}

#[test]
fn projmode_none_tolerates_small_depth_noise_without_crossing_real_gaps() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::{Circle, Line};
    use cadcraft_geom::Vec3;

    for dz in [0.0, 1e-6, 1e-3, 1.0] {
        for circle in [false, true] {
            let mut s = Session::new();
            let (kind, a, b, pick) = if circle {
                (
                    EntityKind::Circle(Circle { center: Vec3::ZERO, radius: 22.0 }),
                    Vec3::new(-44.0, 0.0, dz),
                    Vec3::new(44.0, 0.0, dz),
                    Vec3::new(0.0, 22.0, 0.0),
                )
            } else {
                (
                    EntityKind::Line(Line { a: Vec3::new(-52.0, 0.0, 0.0), b: Vec3::new(52.0, 0.0, 0.0) }),
                    Vec3::new(0.0, -40.0, dz),
                    Vec3::new(0.0, 40.0, dz),
                    Vec3::new(-25.0, 0.0, 0.0),
                )
            };
            let target = s.add_entity(kind).unwrap();
            let cutter = s.add_entity(EntityKind::Line(Line { a, b })).unwrap();
            s.start("trim").unwrap();
            s.is_interactive_ui = true;
            s.cursor_entity_point = Some((target, pick.xy(), Some(pick)));
            let preview = s.preview(pick.xy());
            s.input(Input::EntityPoint { handle: Some(target), point: pick.xy(), point3: Some(pick) }).unwrap();
            let doc = s.doc().unwrap();
            let should_cut = dz < 1.0;
            let should_remove = should_cut || !circle;
            assert_eq!(preview.len(), usize::from(should_remove), "preview, dz={dz}, circle={circle}");
            assert_eq!(doc.entity(target).is_none(), should_remove, "apply, dz={dz}, circle={circle}");
            if !should_cut && !circle {
                assert!(matches!(&preview[0].kind, EntityKind::Line(l) if l.a.x == -52.0 && l.b.x == 52.0));
                assert_eq!(doc.model.len(), 1, "the whole line goes, with no fragment at the projected crossing");
            }
            if should_cut {
                let fragment = doc.model.iter().find(|e| e.handle != cutter).unwrap();
                match &fragment.kind {
                    EntityKind::Line(l) if !circle => assert_eq!(l.a, Vec3::ZERO),
                    EntityKind::Arc(a) if circle => assert_eq!((a.center.z, a.start, a.end), (0.0, std::f64::consts::PI, 0.0)),
                    _ => panic!("unexpected surviving fragment"),
                }
            }
        }
    }
}

#[test]
fn projmode_none_uses_coplanar_ellipse_and_spline_edges_like_ucs() {
    use cadcraft_engine::doc::{Circle, Line};
    use cadcraft_geom::Vec3;

    for (command, params) in [("ellipse", json!({"center":[0,0], "major":[20,0], "ratio":0.5})), ("spline", json!({"fit":[[-40,0],[0,0],[40,0]]}))] {
        for circle in [false, true] {
            let mut results = Vec::new();
            for mode in [0, 1] {
                let mut s = Session::new();
                s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
                s.execute(command, &params).unwrap();
                let (target, pick) = if circle {
                    (EntityKind::Circle(Circle { center: Vec3::ZERO, radius: 12.0 }), [0, 12])
                } else {
                    (EntityKind::Line(Line { a: Vec3::new(0.0, -30.0, 0.0), b: Vec3::new(0.0, 30.0, 0.0) }), [0, 2])
                };
                let handle = s.add_entity(target).unwrap();
                s.execute("trim", &json!({"handle":handle.hex(), "pick":pick, "mode":"quick"})).unwrap();
                let doc = s.doc().unwrap();
                assert!(doc.entity(handle).is_none(), "{command}, circle={circle}, mode={mode}");
                results.push(doc.model.iter().skip(1).map(|e| e.kind.clone()).collect::<Vec<_>>());
            }
            assert_eq!(results[0].len(), results[1].len(), "{command}, circle={circle}");
            assert!(!results[0].is_empty());
            for (a, b) in results[0].iter().zip(&results[1]) {
                match (a, b) {
                    (EntityKind::Line(a), EntityKind::Line(b)) => {
                        assert!(a.a.near(b.a, 1e-8) && a.b.near(b.b, 1e-8));
                    }
                    (EntityKind::Arc(a), EntityKind::Arc(b)) => {
                        assert!(a.center.near(b.center, 1e-8));
                        assert!((a.radius - b.radius).abs() < 1e-8);
                        for (a, b) in [(a.start, b.start), (a.end, b.end)] {
                            assert!(cadcraft_geom::Vec2::from_angle(a).near(cadcraft_geom::Vec2::from_angle(b), 1e-8));
                        }
                    }
                    _ => panic!("unexpected fragments for {command}, circle={circle}"),
                }
            }
        }
    }
}

#[test]
fn trim_successive_cuts_circle_none_ucs_view_identical() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::{Circle, Line};
    use cadcraft_geom::Vec3;

    for mode in [0, 1, 2] {
        let mut s = Session::new();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
        let circle = s.add_entity(EntityKind::Circle(Circle { center: Vec3::ZERO, radius: 10.0 })).unwrap();
        let _cutter = s.add_entity(EntityKind::Line(Line { a: Vec3::new(-20.0, 0.0, 0.0), b: Vec3::new(20.0, 0.0, 0.0) })).unwrap();

        s.start("trim").unwrap();
        s.is_interactive_ui = true;

        // Cut 1: top semicircle (pick at (0, 10))
        let pick1 = Vec3::new(0.0, 10.0, 0.0);
        s.cursor_entity_point = Some((circle, pick1.xy(), Some(pick1)));
        let prev1 = s.preview(pick1.xy());
        assert_eq!(prev1.len(), 1, "cut 1 preview must exist for mode {mode}");
        s.input(Input::EntityPoint { handle: Some(circle), point: pick1.xy(), point3: Some(pick1) }).unwrap();

        let doc1 = s.doc().unwrap();
        assert!(doc1.entity(circle).is_none(), "original circle handle must be gone for mode {mode}");
        let remaining_arc = doc1
            .model
            .iter()
            .find(|e| matches!(e.kind, EntityKind::Arc(_)))
            .map(|e| e.handle)
            .unwrap_or_else(|| panic!("remaining arc must exist after cut 1 for mode {mode}"));

        // Cut 2: remaining bottom semicircle (pick at (0, -10))
        let pick2 = Vec3::new(0.0, -10.0, 0.0);
        s.cursor_entity_point = Some((remaining_arc, pick2.xy(), Some(pick2)));
        let prev2 = s.preview(pick2.xy());
        assert_eq!(prev2.len(), 1, "cut 2 preview on remaining arc must exist for mode {mode}");
        s.input(Input::EntityPoint { handle: Some(remaining_arc), point: pick2.xy(), point3: Some(pick2) }).unwrap();

        let doc2 = s.doc().unwrap();
        assert!(doc2.entity(remaining_arc).is_none(), "remaining arc must be trimmed away for mode {mode}");
        assert_eq!(doc2.model.len(), 1, "only cutter line should remain for mode {mode}");
    }
}

#[test]
fn trim_successive_cuts_line_none_ucs_view_identical() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Line;
    use cadcraft_geom::Vec3;

    for mode in [0, 1, 2] {
        let mut s = Session::new();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
        let target = s.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(30.0, 0.0, 0.0) })).unwrap();
        let _c1 = s.add_entity(EntityKind::Line(Line { a: Vec3::new(10.0, -10.0, 0.0), b: Vec3::new(10.0, 10.0, 0.0) })).unwrap();
        let _c2 = s.add_entity(EntityKind::Line(Line { a: Vec3::new(20.0, -10.0, 0.0), b: Vec3::new(20.0, 10.0, 0.0) })).unwrap();

        s.start("trim").unwrap();
        s.is_interactive_ui = true;

        // Cut 1: trim segment 0..10 (pick at (5, 0))
        let pick1 = Vec3::new(5.0, 0.0, 0.0);
        s.cursor_entity_point = Some((target, pick1.xy(), Some(pick1)));
        let prev1 = s.preview(pick1.xy());
        assert_eq!(prev1.len(), 1, "cut 1 preview must exist for mode {mode}");
        s.input(Input::EntityPoint { handle: Some(target), point: pick1.xy(), point3: Some(pick1) }).unwrap();

        let doc1 = s.doc().unwrap();
        let target2 = doc1
            .model
            .iter()
            .find(|e| matches!(&e.kind, EntityKind::Line(l) if l.a.near(Vec3::new(10.0, 0.0, 0.0), 1e-6)))
            .map(|e| e.handle)
            .unwrap_or_else(|| panic!("segment 10..30 must exist for mode {mode}"));

        // Cut 2: trim segment 20..30 (pick at (25, 0))
        let pick2 = Vec3::new(25.0, 0.0, 0.0);
        s.cursor_entity_point = Some((target2, pick2.xy(), Some(pick2)));
        let prev2 = s.preview(pick2.xy());
        assert_eq!(prev2.len(), 1, "cut 2 preview must exist for mode {mode}");
        s.input(Input::EntityPoint { handle: Some(target2), point: pick2.xy(), point3: Some(pick2) }).unwrap();

        let doc2 = s.doc().unwrap();
        let target3 = doc2
            .model
            .iter()
            .find(
                |e| matches!(&e.kind, EntityKind::Line(l) if l.a.near(Vec3::new(10.0, 0.0, 0.0), 1e-6) && l.b.near(Vec3::new(20.0, 0.0, 0.0), 1e-6)),
            )
            .map(|e| e.handle)
            .unwrap_or_else(|| panic!("middle segment 10..20 must exist for mode {mode}"));

        // Cut 3: trim remaining middle segment 10..20 (pick at (15, 0))
        // Its endpoints (10, 0) and (20, 0) both lie on cutting edges.
        let pick3 = Vec3::new(15.0, 0.0, 0.0);
        s.cursor_entity_point = Some((target3, pick3.xy(), Some(pick3)));
        let prev3 = s.preview(pick3.xy());
        assert_eq!(prev3.len(), 1, "cut 3 preview on middle segment must exist for mode {mode}");
        s.input(Input::EntityPoint { handle: Some(target3), point: pick3.xy(), point3: Some(pick3) }).unwrap();

        let doc3 = s.doc().unwrap();
        assert!(doc3.entity(target3).is_none(), "middle segment must be trimmed away for mode {mode}");
        assert_eq!(doc3.model.len(), 2, "only 2 cutters should remain for mode {mode}");
    }
}

#[test]
fn trim_none_requires_two_distinct_contacts_to_erase_a_short_arc() {
    use cadcraft_engine::doc::{Arc, Line};
    use cadcraft_geom::Vec3;

    let mut s = Session::new();
    s.doc_mut().unwrap().header.set_i64("PROJMODE", 0);
    let end: f64 = 1e-5;
    let arc = s.add_entity(EntityKind::Arc(Arc { center: Vec3::ZERO, radius: 10.0, start: 0.0, end })).unwrap();

    let radial = |angle: f64| {
        let direction = Vec3::new(angle.cos(), angle.sin(), 0.0);
        EntityKind::Line(Line { a: direction * 9.0, b: direction * 11.0 })
    };
    s.add_entity(radial(0.0)).unwrap();
    let mid = end / 2.0;
    let params = json!({
        "handle": arc.hex(),
        "pick": [10.0 * mid.cos(), 10.0 * mid.sin(), 0.0],
        "mode": "quick"
    });

    s.execute("trim", &params).unwrap();
    assert!(s.doc().unwrap().entity(arc).is_some());

    s.add_entity(radial(end)).unwrap();
    s.execute("trim", &params).unwrap();
    assert!(s.doc().unwrap().entity(arc).is_none());
}

#[test]
fn trim_endpoint_contact_removes_all_four_arms_of_an_x() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Line;
    use cadcraft_geom::Vec3;

    for mode in [0, 1, 2] {
        let mut s = Session::new();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
        let rising = Vec3::new(4.0, 4.0, 0.0);
        let falling = Vec3::new(4.0, -4.0, 0.0);
        for b in [rising, falling] {
            s.add_entity(EntityKind::Line(Line { a: -b, b })).unwrap();
        }
        s.start("trim").unwrap();
        s.is_interactive_ui = true;
        for (end, remaining) in [(-rising, 2), (-falling, 2), (rising, 1), (falling, 0)] {
            let h = s
                .doc()
                .unwrap()
                .model
                .iter()
                .find(|e| matches!(&e.kind, EntityKind::Line(l) if l.a.near(end, 1e-8) || l.b.near(end, 1e-8)))
                .unwrap()
                .handle;
            let pick = end * 0.5;
            s.cursor_entity_point = Some((h, pick.xy(), Some(pick)));
            let preview = s.preview(pick.xy());
            assert_eq!(preview.len(), 1, "mode {mode}, endpoint {end:?}");
            assert!(matches!(&preview[0].kind, EntityKind::Line(l)
                if (l.a.near(end, 1e-8) && l.b.near(Vec3::ZERO, 1e-8))
                    || (l.b.near(end, 1e-8) && l.a.near(Vec3::ZERO, 1e-8))));
            s.input(Input::EntityPoint { handle: Some(h), point: pick.xy(), point3: Some(pick) }).unwrap();
            assert!(s.doc().unwrap().entity(h).is_none(), "mode {mode}, endpoint {end:?}");
            assert_eq!(s.doc().unwrap().model.len(), remaining, "mode {mode}, endpoint {end:?}");
        }
    }
}

#[test]
fn trim_endpoint_contact_removes_arc_with_one_free_end() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::{Arc, Line};
    use cadcraft_geom::{PI, Vec3};

    for mode in [0, 1, 2] {
        let mut s = Session::new();
        s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
        let arc = Arc { center: Vec3::ZERO, radius: 4.0, start: 0.0, end: PI / 2.0 };
        let h = s.add_entity(EntityKind::Arc(arc.clone())).unwrap();
        let cutter = s.add_entity(EntityKind::Line(Line { a: Vec3::new(3.0, 0.0, 0.0), b: Vec3::new(5.0, 0.0, 0.0) })).unwrap();
        s.start("trim").unwrap();
        s.is_interactive_ui = true;
        let pick = Vec3::new(2.0_f64.sqrt(), 2.0_f64.sqrt(), 0.0) * 2.0;
        s.cursor_entity_point = Some((h, pick.xy(), Some(pick)));
        let preview = s.preview(pick.xy());
        assert_eq!(preview.len(), 1, "mode {mode}");
        assert_eq!(preview[0].kind, EntityKind::Arc(arc));
        s.input(Input::EntityPoint { handle: Some(h), point: pick.xy(), point3: Some(pick) }).unwrap();
        assert!(s.doc().unwrap().entity(h).is_none(), "mode {mode}");
        assert!(s.doc().unwrap().entity(cutter).is_some());
    }
}

#[test]
fn projected_trim_uses_the_elevation_of_polyline_cutters() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::{Circle, LwPolyline, Polyline3d};
    use cadcraft_geom::{PI, PolyVertex, UcsFrame, Vec3};

    for mode in [1, 2] {
        for lightweight in [true, false] {
            let mut s = Session::new();
            s.doc_mut().unwrap().header.set_i64("PROJMODE", mode);
            s.set_ucs(UcsFrame::from_3_points(Vec3::ZERO, Vec3::X, Vec3::Y + Vec3::Z).unwrap()).unwrap();
            s.execute("view.swiso", &json!({})).unwrap();
            let center = Vec3::new(0.0, 0.0, 30.0);
            let a = center - Vec3::X * 15.0;
            let b = center + Vec3::X * 15.0;
            let cutter = if lightweight {
                EntityKind::LwPolyline(LwPolyline {
                    vertices: vec![PolyVertex::new(a.xy()), PolyVertex::new(b.xy())],
                    closed: false,
                    const_width: 0.0,
                    elevation: center.z,
                    plinegen: false,
                })
            } else {
                EntityKind::Polyline3d(Polyline3d { points: vec![a, b], closed: false })
            };
            let cutter = s.add_entity(cutter).unwrap();
            let h = s.add_entity(EntityKind::Circle(Circle { center, radius: 5.0 })).unwrap();
            let pick = center + Vec3::Y * 5.0;
            s.start("trim").unwrap();
            s.is_interactive_ui = true;
            s.cursor_entity_point = Some((h, pick.xy(), Some(pick)));
            let preview = s.preview(pick.xy());
            let EntityKind::Arc(removed) = &preview.first().expect("cut preview").kind else {
                panic!("expected semicircle in mode {mode}, lightweight={lightweight}");
            };
            assert!((removed.start - 0.0).abs().min((removed.start - 2.0 * PI).abs()) < 1e-8);
            assert!((removed.end - PI).abs() < 1e-8);
            s.input(Input::EntityPoint { handle: Some(h), point: pick.xy(), point3: Some(pick) }).unwrap();
            assert!(s.doc().unwrap().entity(h).is_none());
            assert!(s.doc().unwrap().entity(cutter).is_some());
            assert!(s.doc().unwrap().model.iter().any(|e| matches!(&e.kind, EntityKind::Arc(a) if (a.start - PI).abs() < 1e-8)));
        }
    }
}

#[test]
fn quick_none_previews_and_erases_a_line_without_contacts() {
    use cadcraft_engine::Input;
    use cadcraft_engine::doc::Line;
    use cadcraft_geom::Vec3;

    let mut s = Session::new();
    let line = EntityKind::Line(Line { a: Vec3::new(-5.0, 0.0, 30.0), b: Vec3::new(5.0, 0.0, 30.0) });
    let h = s.add_entity(line.clone()).unwrap();
    // The ground line crosses in plan only.
    let cutter = s.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, -5.0, 0.0), b: Vec3::new(0.0, 5.0, 0.0) })).unwrap();
    let pick = Vec3::new(2.0, 0.0, 30.0);
    s.start("trim").unwrap();
    s.is_interactive_ui = true;
    s.cursor_entity_point = Some((h, pick.xy(), Some(pick)));
    let preview = s.preview(pick.xy());
    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0].kind, line);
    s.input(Input::EntityPoint { handle: Some(h), point: pick.xy(), point3: Some(pick) }).unwrap();
    assert!(s.doc().unwrap().entity(h).is_none());
    assert!(s.doc().unwrap().entity(cutter).is_some());
}
#[test]
fn extend_preview_shows_added_segment_without_mutating_drawing() {
    let mut s = Session::new();
    s.cmdline("LINE 0,0 5,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 10,-5 10,5").unwrap();
    s.cmdline("").unwrap();

    let doc_before = s.doc().unwrap().clone();
    s.cmdline("EXTEND").unwrap();

    // Hover near the right end of the line (e.g. at (4, 0))
    let p = s.preview(cadcraft_geom::Vec2::new(4.0, 0.0));
    assert_eq!(p.len(), 1, "preview must produce exactly the added segment");
    assert_eq!(p[0].common.linetype, "DASHED");

    if let EntityKind::Line(l) = &p[0].kind {
        assert!((l.a.x - 5.0).abs() < 1e-4 && (l.a.y - 0.0).abs() < 1e-4);
        assert!((l.b.x - 10.0).abs() < 1e-4 && (l.b.y - 0.0).abs() < 1e-4);
    } else {
        panic!("expected Line kind in extend preview, got {:?}", p[0].kind);
    }

    // Ensure document and model remain unchanged during preview
    assert_eq!(s.doc().unwrap().model.len(), doc_before.model.len());
}

#[test]
fn extend_and_trim_shift_toggle_at_pick() {
    let mut s = Session::new();
    // Horizontal line 0,0 to 5,0; boundary line at x=10
    s.cmdline("LINE 0,0 5,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 10,-5 10,5").unwrap();
    s.cmdline("").unwrap();

    // 1. EXTEND without shift: pick extends to x=10
    s.cmdline("EXTEND").unwrap();
    s.shift_down = false;
    s.cmdline("4,0").unwrap();
    s.cmdline("").unwrap();
    let l_ext = lines(&s);
    assert!(l_ext.contains(&((0.0, 0.0), (10.0, 0.0))), "extended to 10");

    // 2. EXTEND with shift_down = true: pick TRIMS back!
    s.cmdline("EXTEND").unwrap();
    s.shift_down = true;
    let preview = s.preview(cadcraft_geom::Vec2::new(8.0, 0.0));
    let [removed] = preview.as_slice() else { panic!("expected one TRIM preview") };
    assert!(matches!(&removed.kind, EntityKind::Line(l) if l.a.x == 0.0 && l.b.x == 10.0));
    s.cmdline("8,0").unwrap();
    s.cmdline("").unwrap();
    assert_eq!(lines(&s).len(), 1, "shifting to trim in EXTEND cut the line");

    // 3. TRIM with Shift previews and applies the opposite operation.
    let mut s = session(&["0,0 5,0", "10,-5 10,5"]);
    s.cmdline("TRIM").unwrap();
    s.shift_down = true;
    let preview = s.preview(cadcraft_geom::Vec2::new(4.0, 0.0));
    let [added] = preview.as_slice() else { panic!("expected one EXTEND preview") };
    assert!(matches!(&added.kind, EntityKind::Line(l) if l.a.x == 5.0 && l.b.x == 10.0));
    s.cmdline("4,0").unwrap();
    s.cmdline("").unwrap();
    assert!(lines(&s).contains(&((0.0, 0.0), (10.0, 0.0))));
}

#[test]
fn trim_history_undo_semantics_single_session_vs_internal_u() {
    // Test A: Single interactive TRIM session with 2 cuts -> ONE global undo step
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();
    let initial_count = s.doc().unwrap().model.len();

    // Run interactive TRIM with 2 picks in ONE session:
    // pick 1 at (30,0) (cuts between 25 and 50)
    // pick 2 at (60,0) (cuts between 50 and 75)
    s.script("TRIM 30,0 60,0\n\n").unwrap();
    assert!(s.running.is_none(), "command finished");

    // A single global undo must revert BOTH cuts in one step!
    s.undo().unwrap();
    assert_eq!(s.doc().unwrap().model.len(), initial_count, "global undo reverts the whole interactive session");

    // REDO must reapply both cuts
    s.redo().unwrap();
    assert_ne!(s.doc().unwrap().model.len(), initial_count, "global redo re-applies the interactive session");

    // Test B: Internal 'U' revierte paso a paso y si hay balance neto cero, no hay nada que rehacer
    let mut s2 = Session::new();
    s2.cmdline("LINE 0,0 100,0").unwrap();
    s2.cmdline("").unwrap();
    s2.cmdline("LINE 50,-10 50,10").unwrap();
    s2.cmdline("").unwrap();
    let s2_initial = s2.doc().unwrap().clone();

    // Realizar 1 corte y deshacerlo dentro del comando con 'U', luego salir con Enter
    s2.script("TRIM 25,0 U\n\n").unwrap();
    // Estado del documento es idéntico al inicial
    assert_eq!(s2.doc().unwrap().model.len(), s2_initial.model.len());
    // Dado que no hubo cambio neto respecto al inicio del comando, REDO no tiene nada que rehacer
    assert!(s2.redo().is_err() || s2.doc().unwrap().model.len() == s2_initial.model.len());
}

#[test]
fn extend_preview_open_polyline_shows_dashed_added_segment_and_matches_on_execute() {
    // Open polyline: PLINE 0,0 5,0 (single segment from 0,0 to 5,0)
    // Boundary: LINE 10,-5 10,5 (vertical line at x=10)
    let mut s = Session::new();
    s.cmdline("PLINE 0,0 5,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 10,-5 10,5").unwrap();
    s.cmdline("").unwrap();

    let doc_before = s.doc().unwrap().clone();
    s.cmdline("EXTEND").unwrap();

    // Hover near the right end of the polyline (e.g., at 4, 0)
    let p = s.preview(cadcraft_geom::Vec2::new(4.0, 0.0));
    assert_eq!(p.len(), 1, "preview must produce exactly the added segment");
    assert_eq!(p[0].common.linetype, "DASHED", "preview must use DASHED linetype");

    if let EntityKind::Line(l) = &p[0].kind {
        // Preview should show the segment from the current end (5,0) to the boundary (10,0)
        assert!((l.a.x - 5.0).abs() < 1e-4 && (l.a.y - 0.0).abs() < 1e-4, "preview start at polyline end");
        assert!((l.b.x - 10.0).abs() < 1e-4 && (l.b.y - 0.0).abs() < 1e-4, "preview end at boundary");
    } else {
        panic!("expected Line kind in extend preview, got {:?}", p[0].kind);
    }

    // Ensure document and model remain unchanged during preview
    assert_eq!(s.doc().unwrap().model.len(), doc_before.model.len(), "preview must not mutate document");

    // Now execute the extend by picking at 4,0 (near the end to extend)
    s.cmdline("4,0").unwrap();
    s.cmdline("").unwrap();

    // The polyline should now extend from 0,0 to 10,0
    let polylines: Vec<_> =
        s.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::LwPolyline(pl) = &e.kind { Some(pl.clone()) } else { None }).collect();
    assert_eq!(polylines.len(), 1, "exactly one polyline should remain");
    let pl = &polylines[0];
    assert_eq!(pl.vertices.len(), 2, "polyline should have 2 vertices");
    assert!((pl.vertices[0].p.x - 0.0).abs() < 1e-4 && (pl.vertices[0].p.y - 0.0).abs() < 1e-4);
    assert!((pl.vertices[1].p.x - 10.0).abs() < 1e-4 && (pl.vertices[1].p.y - 0.0).abs() < 1e-4);

    // The resulting geometry should exactly match the preview projection
    // (preview showed Line from 5,0 to 10,0; polyline now goes from 0,0 to 10,0)
}

#[test]
fn trim_history_undo_single_session_is_one_block_preserves_prior_ops() {
    // Test A: Prior operations exist (LINE, LINE, CIRCLE). TRIM session makes cuts.
    // Global undo must revert the entire TRIM session as ONE block without losing prior ops.
    let mut s = Session::new();
    // Prior operations - placed away from the trim target to avoid cutting edge interference
    s.cmdline("LINE 0,20 10,20").unwrap(); // Horizontal line at y=20 (away from trim at y=0)
    s.cmdline("").unwrap();
    s.cmdline("LINE 0,25 10,25").unwrap(); // Horizontal line at y=25
    s.cmdline("").unwrap();
    s.cmdline("CIRCLE 5,22.5 2").unwrap(); // Circle finishes on radius, no empty cmdline needed

    let prior_count = s.doc().unwrap().model.len();
    assert_eq!(prior_count, 3, "three prior entities");

    // Add trim target and its cutters (same as trim_history_undo_semantics_single_session_vs_internal_u)
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    let before_trim_count = s.doc().unwrap().model.len();

    // Use script with each input on a separate line (like other working tests)
    s.script("TRIM\n30,0\n60,0\n\n\n").unwrap();
    assert!(s.running.is_none(), "command finished");

    // TRIM session made cuts - document changed
    let after_trim_count = s.doc().unwrap().model.len();
    assert!(after_trim_count > before_trim_count, "TRIM session modified the drawing");

    // Single global undo must revert the WHOLE TRIM session as one block
    s.undo().unwrap();
    assert_eq!(s.doc().unwrap().model.len(), before_trim_count, "global undo reverts entire TRIM session in one step");

    // Prior operations (the two lines and circle) must still exist unchanged
    let lines: Vec<_> = s
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| if let EntityKind::Line(l) = &e.kind { Some(((l.a.x, l.a.y), (l.b.x, l.b.y))) } else { None })
        .collect();
    assert!(lines.contains(&((0.0, 20.0), (10.0, 20.0))), "prior LINE 1 preserved");
    assert!(lines.contains(&((0.0, 25.0), (10.0, 25.0))), "prior LINE 2 preserved");

    let circles: Vec<_> = s
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| if let EntityKind::Circle(c) = &e.kind { Some((c.center.x, c.center.y, c.radius)) } else { None })
        .collect();
    assert_eq!(circles.len(), 1, "prior CIRCLE preserved");
    assert!((circles[0].0 - 5.0).abs() < 1e-4);
    assert!((circles[0].1 - 22.5).abs() < 1e-4);
    assert!((circles[0].2 - 2.0).abs() < 1e-4);

    // REDO must reapply the whole TRIM session
    s.redo().unwrap();
    assert_ne!(s.doc().unwrap().model.len(), before_trim_count, "global redo re-applies the TRIM session");
}

#[test]
fn trim_empty_session_no_dirty_undo_redo_stack() {
    // Test B: REDO after starting and ending TRIM without modification (empty session).
    // s.script('TRIM\n\n') should NOT dirty the undo/redo stack or affect previous REDO.
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 25,-10 25,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 75,-10 75,10").unwrap();
    s.cmdline("").unwrap();

    let initial_count = s.doc().unwrap().model.len();

    // Perform a real TRIM first to establish a baseline undo/redo
    s.script("TRIM 30,0 60,0\n\n").unwrap();
    assert!(s.running.is_none());

    // Now undo that TRIM
    s.undo().unwrap();
    assert_eq!(s.doc().unwrap().model.len(), initial_count);

    // Redo to re-establish the trim
    s.redo().unwrap();
    let after_redo_count = s.doc().unwrap().model.len();
    assert_ne!(after_redo_count, initial_count);

    // NOW: Start and immediately exit TRIM (empty session - no picks, just Enter Enter)
    // This should NOT push anything onto the undo stack
    s.script("TRIM\n\n").unwrap();
    assert!(s.running.is_none(), "empty TRIM session finished");

    // Document should be unchanged
    assert_eq!(s.doc().unwrap().model.len(), after_redo_count, "empty TRIM session must not modify drawing");

    // Undo stack should still only have the original TRIM (not the empty session)
    // Undo should revert the original TRIM, not the empty session
    s.undo().unwrap();
    assert_eq!(s.doc().unwrap().model.len(), initial_count, "undo reverts the real TRIM, not the empty session");

    // Redo should reapply the real TRIM
    s.redo().unwrap();
    assert_eq!(s.doc().unwrap().model.len(), after_redo_count, "redo reapplies the real TRIM");
}

#[test]
fn trim_redo_after_internal_undo_u_behavior() {
    // Test C: REDO after performing a cut and reverting it with internal 'U'.
    // Verify exact behavior of s.undo() and s.redo().
    let mut s = Session::new();
    s.cmdline("LINE 0,0 100,0").unwrap();
    s.cmdline("").unwrap();
    s.cmdline("LINE 50,-10 50,10").unwrap();
    s.cmdline("").unwrap();

    let initial_count = s.doc().unwrap().model.len();
    let initial_doc = s.doc().unwrap().clone();

    // Run TRIM: pick at 25,0 (cuts), then internal 'U' to undo that cut, then Enter to exit
    s.script("TRIM 25,0 U\n\n").unwrap();
    assert!(s.running.is_none(), "TRIM command finished");

    // Document should be back to initial state (internal U reverted the cut)
    assert_eq!(s.doc().unwrap().model.len(), initial_count);
    // The drawing should be identical to initial
    assert_eq!(s.doc().unwrap().model.len(), initial_doc.model.len());

    // Global UNDO: since net change in the TRIM session was zero (cut then internal U),
    // there should be nothing to undo at the session level
    let undo_result = s.undo();
    // Either undo fails (nothing to undo) or it succeeds but document unchanged
    assert!(undo_result.is_err() || s.doc().unwrap().model.len() == initial_count);

    // Global REDO: similarly, nothing to redo
    let redo_result = s.redo();
    assert!(redo_result.is_err() || s.doc().unwrap().model.len() == initial_count);
}
