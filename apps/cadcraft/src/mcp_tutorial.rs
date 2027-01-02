//! Optional, non-intrusive onboarding tutorial for connecting MCP-compatible AI clients.

use cadcraft_ui_egui::{tf, tl};
use serde_json::Value;

pub(crate) const TOTAL_STEPS: usize = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TutorialClient {
    #[default]
    Perplexity,
    ChatGpt,
    Other,
}

impl TutorialClient {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Perplexity => "Perplexity",
            Self::ChatGpt => "ChatGPT",
            Self::Other => "Other MCP-compatible client",
        }
    }

    pub(crate) fn translated_label(self) -> &'static str {
        match self {
            Self::Perplexity => tl!("Perplexity"),
            Self::ChatGpt => tl!("ChatGPT"),
            Self::Other => tl!("Other MCP-compatible client"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TutorialState {
    // Persistent historical state (stored in axialcad-native-mcp).
    pub(crate) welcome_seen: bool,
    pub(crate) completed: bool,
    // Temporary UI state (never persisted across restarts).
    pub(crate) open: bool,
    pub(crate) step: usize,
    pub(crate) client: TutorialClient,
    pub(crate) reveal_key: bool,
    pub(crate) manual_remote_confirmed: bool,
    pub(crate) manual_client_confirmed: bool,
}

impl TutorialState {
    pub(crate) fn load_from_config(config: &Value) -> Self {
        let flag = |name| config.get(name).and_then(Value::as_bool).unwrap_or(false);
        Self { welcome_seen: flag("tutorial_welcome_seen"), completed: flag("tutorial_completed"), ..Self::default() }
    }

    pub(crate) fn configure_ai(&mut self) {
        self.welcome_seen = true;
        self.open = true;
        self.step = 0;
        self.reveal_key = false;
        self.manual_remote_confirmed = false;
        self.manual_client_confirmed = false;
    }

    pub(crate) fn dismiss_welcome(&mut self) {
        self.welcome_seen = true;
        self.open = false;
        self.reveal_key = false;
    }

    pub(crate) fn reopen(&mut self) {
        self.welcome_seen = true;
        self.open = true;
        self.step = 0;
        self.reveal_key = false;
        self.manual_remote_confirmed = false;
        self.manual_client_confirmed = false;
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.reveal_key = false;
    }

    pub(crate) fn next_step(&mut self) {
        if self.step + 1 < TOTAL_STEPS {
            self.step += 1;
        }
    }

    pub(crate) fn prev_step(&mut self) {
        self.step = self.step.saturating_sub(1);
    }

    pub(crate) fn finish(&mut self) {
        self.welcome_seen = true;
        self.completed = true;
        self.open = false;
        self.reveal_key = false;
    }

    pub(crate) fn toggle_reveal_key(&mut self) {
        self.reveal_key = !self.reveal_key;
    }

    pub(crate) fn displayed_key<'a>(&self, token: &'a str) -> &'a str {
        if self.reveal_key { token } else { "••••••••••••" }
    }
}

pub(crate) struct TutorialContext<'a> {
    pub(crate) running: bool,
    pub(crate) port: u16,
    pub(crate) token: Option<&'a str>,
    pub(crate) edit: bool,
    pub(crate) destructive: bool,
    pub(crate) check_in_flight: bool,
    pub(crate) notice: &'a str,
}

#[derive(Default)]
pub(crate) struct TutorialActions {
    pub(crate) verify_local: bool,
    pub(crate) state_changed: bool,
}

pub(crate) fn show_welcome_banner(ui: &mut egui::Ui, state: &mut TutorialState) -> bool {
    if state.welcome_seen {
        return false;
    }
    let mut changed = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong(tl!("AI connection tutorial"));
        ui.label(tl!(
            "Would you like a guided setup for connecting an AI client? It never changes permissions, network settings, or credentials automatically."
        ));
        ui.horizontal(|ui| {
            if ui.button(tl!("Configure an AI")).clicked() {
                state.configure_ai();
                changed = true;
            }
            if ui.button(tl!("Not now")).clicked() {
                state.dismiss_welcome();
                changed = true;
            }
        });
    });
    ui.separator();
    changed
}

pub(crate) fn show_tutorial_window(ctx: &egui::Context, state: &mut TutorialState, info: &TutorialContext<'_>) -> TutorialActions {
    let mut actions = TutorialActions::default();
    if !state.open {
        return actions;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.close();
        return actions;
    }

    let mut open = true;
    egui::Window::new(tl!("MCP connection tutorial")).open(&mut open).default_width(520.0).resizable(true).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.strong(tf!("Step {current} of {total}", current = state.step + 1, total = TOTAL_STEPS));
            if state.completed {
                ui.label(tl!("· Completed previously"));
            }
        });
        ui.separator();

        match state.step {
            0 => show_step_client(ui, state),
            1 => show_step_architecture(ui),
            2 => show_step_permissions(ui, info),
            3 => show_step_prepare(ui, ctx, state, info),
            4 => show_step_configure_client(ui, state, info),
            5 => show_step_check(ui, state, info, &mut actions),
            _ => show_step_troubleshooting(ui),
        }

        ui.separator();
        ui.horizontal(|ui| {
            if ui.add_enabled(state.step > 0, egui::Button::new(tl!("Back"))).clicked() {
                state.prev_step();
            }
            if state.step + 1 < TOTAL_STEPS {
                if ui.button(tl!("Next")).clicked() {
                    state.next_step();
                }
            } else if ui.button(tl!("Finish tutorial")).clicked() {
                state.finish();
                actions.state_changed = true;
            }
            if ui.button(tl!("Close")).clicked() {
                state.close();
            }
        });
    });

    if !open {
        state.close();
    }
    actions
}

fn show_step_client(ui: &mut egui::Ui, state: &mut TutorialState) {
    ui.heading(tl!("1. Choose an AI client"));
    ui.label(tl!(
        "Select the client you plan to connect. Client instructions are based on official documentation and are not live-tested by this tutorial."
    ));
    ui.add_space(4.0);
    for (client, desc) in [
        (TutorialClient::Perplexity, tl!("Web or desktop app with custom remote MCP connectors (Pro, Max, Enterprise).")),
        (TutorialClient::ChatGpt, tl!("Web app with Developer Mode custom MCP connectors (Plus, Pro, Team, Enterprise, Edu).")),
        (TutorialClient::Other, tl!("Local or remote client supporting Streamable HTTP and Bearer authentication.")),
    ] {
        ui.radio_value(&mut state.client, client, client.translated_label());
        ui.indent(client.label(), |ui| {
            ui.small(desc);
        });
    }
}

fn show_step_architecture(ui: &mut egui::Ui) {
    ui.heading(tl!("2. Network access, transport, and authentication"));
    ui.label(tl!("axialCAD separates these three layers so local data stays under your control:"));
    ui.add_space(4.0);
    ui.strong(tl!("Network access"));
    ui.label(tl!("axialCAD listens only on local loopback (127.0.0.1). Local clients on this computer can reach it directly. Cloud clients (Perplexity, ChatGPT web) cannot reach 127.0.0.1 and require an external HTTPS endpoint."));
    ui.add_space(4.0);
    ui.strong(tl!("MCP transport"));
    ui.label(tl!("axialCAD exposes Streamable HTTP at the /mcp path (http://127.0.0.1:<port>/mcp)."));
    ui.add_space(4.0);
    ui.strong(tl!("Authentication"));
    ui.label(tl!("Local requests require Authorization: Bearer <pairing key>. Remote HTTPS endpoints must enforce their own remote authentication (such as OAuth or a remote Bearer token), separate from the local pairing key."));
    ui.add_space(4.0);
    ui.small(tl!(
        "Note: the experimental OpenAI tunnel in the panel's advanced section is a prototype and is not recommended in this main setup flow."
    ));
}

fn show_step_permissions(ui: &mut egui::Ui, info: &TutorialContext<'_>) {
    ui.heading(tl!("3. Choose permissions"));
    ui.label(tl!("This tutorial never changes permissions automatically. Review and adjust them in the MCP panel:"));
    ui.add_space(4.0);
    ui.label(tl!(
        "• Read-only (recommended): inspects the drawing, queries entities, lists commands, and renders previews without modifying the file."
    ));
    ui.label(tl!("• Drawing edits (opt-in): allows creating/modifying entities and exporting STL into the default or chosen export folder. Enable 'Allow drawing edits' only for clients you trust."));
    ui.label(tl!("STL export uses the axialCAD-export folder in the system documents folder by default; the MCP panel shows the active path and lets you choose another folder."));
    ui.label(tl!("• Destructive operations (opt-in): allows deleting, purging, or resetting drawing state. Keep 'Allow destructive operations' off unless explicitly needed."));
    ui.add_space(4.0);
    let status = match (info.edit, info.destructive) {
        (false, false) => tl!("Read-only"),
        (true, false) => tl!("Drawing edits enabled"),
        (true, true) => tl!("Drawing edits and destructive operations enabled"),
        (false, true) => tl!("Read-only (destructive flag set without edits)"),
    };
    ui.label(tf!("Current MCP panel permissions: {status}", status = status));
}

fn show_step_prepare(ui: &mut egui::Ui, ctx: &egui::Context, state: &mut TutorialState, info: &TutorialContext<'_>) {
    ui.heading(tl!("4. Prepare the connection"));
    if info.running
        && let Some(token) = info.token
    {
        let url = format!("http://127.0.0.1:{}/mcp", info.port);
        ui.label(tl!("Local MCP server status: running"));
        ui.monospace(&url);
        ui.horizontal(|ui| {
            if ui.button(tl!("Copy URL")).clicked() {
                ctx.copy_text(url);
            }
        });
        ui.add_space(4.0);
        ui.label(tl!("Pairing key (hidden by default):"));
        ui.monospace(state.displayed_key(token));
        ui.horizontal(|ui| {
            if ui.button(if state.reveal_key { tl!("Hide pairing key") } else { tl!("Reveal pairing key") }).clicked() {
                state.toggle_reveal_key();
            }
            if ui.button(tl!("Copy pairing key")).clicked() {
                ctx.copy_text(token.to_string());
            }
        });
    } else {
        ui.label(tl!("Local MCP server status: stopped"));
        ui.label(tl!(
            "This tutorial will not start the server automatically. To start it manually, enable 'Enable local MCP' and click Start in the MCP panel."
        ));
    }
}

fn show_step_configure_client(ui: &mut egui::Ui, state: &TutorialState, info: &TutorialContext<'_>) {
    ui.heading(tl!("5. Configure your client"));
    ui.label(tf!("Selected client: {client}", client = state.client.translated_label()));
    ui.add_space(4.0);
    match state.client {
        TutorialClient::Perplexity => {
            ui.label(tl!("1. In Perplexity, open Settings or Connectors and choose Add custom connector → Add MCP connector."));
            ui.label(tl!(
                "2. Enter a Name (for example, axialCAD) and your public HTTPS MCP URL (127.0.0.1 is not reachable from cloud Perplexity)."
            ));
            ui.label(tl!("3. Under Advanced, set Transport to Streamable HTTP and Authentication to OAuth or API Key (Bearer token)."));
            ui.label(tl!("4. Acknowledge the custom connector security notice and select Add."));
        }
        TutorialClient::ChatGpt => {
            ui.label(tl!("1. In ChatGPT on the web, open Settings → Apps & Connectors (or Advanced settings) and enable Developer Mode."));
            ui.label(tl!("2. Open Connectors / Create an MCP app and choose Add custom MCP server."));
            ui.label(tl!(
                "3. Enter a Name, Description, and your public HTTPS Server URL ending in /mcp (127.0.0.1 is not reachable from ChatGPT web)."
            ));
            ui.label(tl!("4. Choose your remote Authentication method (such as OAuth), acknowledge the risk notice, and select Create."));
            ui.small(tl!("Note: do not use the experimental OpenAI tunnel prototype in this main setup flow."));
        }
        TutorialClient::Other => {
            ui.label(tl!("1. Add a Streamable HTTP MCP server in your client."));
            ui.label(tf!(
                "2. For a local client on this computer, use http://127.0.0.1:{port}/mcp. For a remote client, use your public HTTPS endpoint.",
                port = info.port
            ));
            ui.label(tl!("3. Set the HTTP header Authorization: Bearer <pairing key> (or your remote endpoint's authentication)."));
        }
    }
}

fn show_step_check(ui: &mut egui::Ui, state: &mut TutorialState, info: &TutorialContext<'_>, actions: &mut TutorialActions) {
    ui.heading(tl!("6. Check the connection"));
    ui.label(tl!("1. Local server check: tests only http://127.0.0.1:<port>/mcp on this computer."));
    ui.horizontal(|ui| {
        if ui.add_enabled(info.running && !info.check_in_flight, egui::Button::new(tl!("Test local server"))).clicked() {
            actions.verify_local = true;
        }
        if !info.running {
            ui.label(tl!("(Start the local server first)"));
        }
    });
    if !info.notice.is_empty() {
        ui.label(info.notice);
    }
    ui.add_space(4.0);
    ui.label(tl!("2. [Manual confirmation] Remote HTTPS access & authentication (required only for cloud clients):"));
    ui.checkbox(&mut state.manual_remote_confirmed, tl!("Manual confirmation: I verified my external HTTPS endpoint and authentication"));
    ui.add_space(4.0);
    ui.label(tl!("3. [Manual confirmation] Real client call:"));
    ui.checkbox(&mut state.manual_client_confirmed, tl!("Manual confirmation: I ran a read-only tool call from my AI client"));
    ui.add_space(4.0);
    ui.small(tl!("Completing this tutorial does not verify an external client connection."));
}

fn show_step_troubleshooting(ui: &mut egui::Ui) {
    ui.heading(tl!("7. Common issues"));
    ui.label(tl!("• Server stopped or connection refused: enable local MCP in the panel and click Start."));
    ui.label(tl!("• Cloud client cannot reach 127.0.0.1: localhost only works on this computer; cloud clients need an external HTTPS endpoint."));
    ui.label(tl!("• 401 Unauthorized: check the Bearer pairing key or remote OAuth session; if you clicked Revoke pairing, copy the new key."));
    ui.label(tl!("• Permission denied on edit or STL export: keep read-only for inspection, or explicitly enable 'Allow drawing edits'. The default STL export folder is created automatically."));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn welcome_choices_persist_only_historical_flags() {
        let mut state = TutorialState::load_from_config(&json!({}));
        assert!(!state.welcome_seen);
        assert!(!state.completed);
        assert!(!state.open);

        state.configure_ai();
        assert!(state.welcome_seen);
        assert!(state.open);
        assert_eq!(state.step, 0);
        assert!(!state.completed);

        let mut other = TutorialState::default();
        other.dismiss_welcome();
        assert!(other.welcome_seen);
        assert!(!other.open);
        assert!(!other.completed);
    }

    #[test]
    fn seven_step_navigation_close_and_reopen() {
        let mut state = TutorialState::default();
        state.configure_ai();
        for expected in 1..TOTAL_STEPS {
            state.next_step();
            assert_eq!(state.step, expected);
        }
        // Clamped at the last step.
        state.next_step();
        assert_eq!(state.step, TOTAL_STEPS - 1);

        state.prev_step();
        assert_eq!(state.step, TOTAL_STEPS - 2);

        state.toggle_reveal_key();
        assert!(state.reveal_key);
        state.close();
        assert!(!state.open);
        assert!(!state.reveal_key);
        assert!(!state.completed);

        state.reopen();
        assert!(state.open);
        assert_eq!(state.step, 0);
        assert!(!state.reveal_key);

        for _ in 0..TOTAL_STEPS {
            state.next_step();
        }
        state.finish();
        assert!(state.completed);
        assert!(!state.open);
        assert!(!state.reveal_key);
    }

    #[test]
    fn pairing_key_is_hidden_by_default_and_revealed_explicitly() {
        let mut state = TutorialState::default();
        assert!(!state.reveal_key);
        assert_eq!(state.displayed_key("secret-token-123"), "••••••••••••");
        state.toggle_reveal_key();
        assert_eq!(state.displayed_key("secret-token-123"), "secret-token-123");
        state.close();
        assert!(!state.reveal_key);
        assert_eq!(state.displayed_key("secret-token-123"), "••••••••••••");
    }

    #[test]
    fn temporary_fields_are_not_loaded_from_persisted_config() {
        let config = json!({
            "tutorial_welcome_seen": true,
            "tutorial_completed": true,
            "tutorial_step": 5,
            "tutorial_open": true,
            "tutorial_reveal_key": true
        });
        let loaded = TutorialState::load_from_config(&config);
        assert!(loaded.welcome_seen);
        assert!(loaded.completed);
        assert!(!loaded.open);
        assert_eq!(loaded.step, 0);
        assert_eq!(loaded.client, TutorialClient::Perplexity);
        assert!(!loaded.reveal_key);
    }

    #[test]
    fn ui_renders_all_seven_steps_hides_key_and_closes_on_escape() {
        let ctx = egui::Context::default();
        let mut state = TutorialState::default();
        state.configure_ai();

        let info = TutorialContext {
            running: true,
            port: 7978,
            token: Some("super-secret-pairing-token"),
            edit: false,
            destructive: false,
            check_in_flight: false,
            notice: "",
        };

        for step in 0..TOTAL_STEPS {
            state.step = step;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let actions = show_tutorial_window(ui.ctx(), &mut state, &info);
                assert!(!actions.verify_local);
            });
            out.textures_delta.clear();
        }

        // Pressing Escape closes the tutorial without marking it completed and hides the key.
        state.toggle_reveal_key();
        assert!(state.reveal_key);
        let esc = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(esc, |ui| {
            let _ = show_tutorial_window(ui.ctx(), &mut state, &info);
        });
        out.textures_delta.clear();
        assert!(!state.open);
        assert!(!state.reveal_key);
        assert!(!state.completed);
    }

    #[test]
    fn spanish_translations_exist_for_tutorial_strings() {
        for source in [
            "Configure an AI",
            "Not now",
            "Connection tutorial",
            "MCP connection tutorial",
            "Finish tutorial",
            "Reveal pairing key",
            "Hide pairing key",
            "Completing this tutorial does not verify an external client connection.",
            "STL export uses the axialCAD-export folder in the system documents folder by default; the MCP panel shows the active path and lets you choose another folder.",
        ] {
            let translated = cadcraft_ui_egui::i18n::tr("es", source);
            assert_ne!(translated, source, "missing Spanish translation for {source}");
        }
    }
}
