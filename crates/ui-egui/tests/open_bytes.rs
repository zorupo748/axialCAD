//! Opening a drawing from its contents, where the file has no path (the web's File > Open… picker
//! and files dropped on the page, #55).

use cadcraft_engine::Session;
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use cadcraft_engine::doc::Drawing;
use cadcraft_ui_egui::{CadApp, Services};

#[test]
fn open_bytes_opens_the_named_drawing_and_reports_failures() {
    // A reader that only accepts what a DXF starts with: proves the bytes arrive unchanged.
    set_io(IoHooks {
        read: |b, _| if b.starts_with(b"0\nSECTION\n") { Ok(Drawing::new_imperial()) } else { Err("not a drawing".into()) },
        write: |_, _| Ok(Vec::new()),
        plot: None,
    });
    let mut app = CadApp::new(Session::empty(), Services::default());
    app.ui.start_tab = true;

    app.open_bytes("Bracket.dwg", b"0\nSECTION\n2\nHEADER\n");
    assert_eq!(app.session.docs.len(), 1);
    assert_eq!(app.session.state().map(|s| s.title.clone()).ok().as_deref(), Some("Bracket.dwg"));
    assert!(!app.ui.start_tab && app.canvas.zoom_pending, "shown and zoomed like a drawing opened from a path");

    // A file the reader rejects: nothing opens; the error reaches the command line and status bar.
    app.open_bytes("junk.dxf", b"junk");
    assert_eq!(app.session.docs.len(), 1);
    assert!(app.session.log.last().is_some_and(|l| l.contains("not a drawing")), "{:?}", app.session.log.last());
    assert!(app.status.as_ref().is_some_and(|(s, _)| s.contains("not a drawing")));

    // Too large to hold in memory: refused before anything is read, with the limit named.
    assert!(CadApp::open_size_error("big.dwg", CadApp::MAX_OPEN_BYTES).is_none());
    let e = CadApp::open_size_error("huge.dwg", CadApp::MAX_OPEN_BYTES * 2);
    assert_eq!(e.as_deref(), Some("Open: huge.dwg is 512.0 MB, larger than the 256 MB axialCAD opens in the browser"));
    app.open_failed(e.unwrap_or_default());
    assert_eq!(app.session.log.last().map(String::as_str), Some("Open: huge.dwg is 512.0 MB, larger than the 256 MB axialCAD opens in the browser"));
    assert_eq!(app.session.docs.len(), 1);
}

#[test]
fn pick_async_is_nonblocking_and_handles_selection_cancel_and_duplicate() {
    use cadcraft_ui_egui::{CadApp, FileDialogSpec, Services};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let pending_tx: Arc<Mutex<Option<std::sync::mpsc::Sender<Option<String>>>>> = Arc::new(Mutex::new(None));

    let calls_c = Arc::clone(&calls);
    let pending_tx_c = Arc::clone(&pending_tx);
    let services = Services {
        pick_async: Some(Box::new(move |_spec: FileDialogSpec, tx| {
            calls_c.fetch_add(1, Ordering::SeqCst);
            *pending_tx_c.lock().unwrap() = Some(tx);
        })),
        ..Default::default()
    };

    let mut app = CadApp::new(cadcraft_engine::Session::new(), services);
    // 1. Non-blocking dispatch: returns immediately without blocking.
    app.run("ui.open", serde_json::Value::Null).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(pending_tx.lock().unwrap().is_some());

    // 2. Duplicate-dialog guard: second call while pending does not spawn another dialog.
    app.run("ui.open", serde_json::Value::Null).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 3. Cancellation (`None`) clears the pending picker so a new dialog can open.
    pending_tx.lock().unwrap().take().unwrap().send(None).unwrap();
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(Default::default(), |ui| {
        app.ui(ui);
    });
    out.textures_delta.clear();

    // 4. Selection (`Some(path)`) invokes the callback on the next frame.
    let tmp = std::env::temp_dir().join("bug001_async_pick_test.dxf");
    std::fs::write(&tmp, "0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n").unwrap();
    app.run("ui.open", serde_json::Value::Null).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    pending_tx.lock().unwrap().take().unwrap().send(Some(tmp.to_string_lossy().into_owned())).unwrap();
    let mut out = ctx.run_ui(Default::default(), |ui| {
        app.ui(ui);
    });
    out.textures_delta.clear();
    let _ = std::fs::remove_file(&tmp);
}
