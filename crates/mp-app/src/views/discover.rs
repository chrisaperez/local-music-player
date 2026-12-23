//! The Discover Mix screen (`renderDiscover`).

use super::onrepeat::Mix;
use crate::state::AppState;
use crate::widgets;

#[derive(Default)]
pub struct State {
    mix: Mix,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    state.mix.update(app, &app.discover);
    let mix = &state.mix;
    widgets::page(ui, app, |ui, app| {
        mix.header(
            ui,
            app,
            "Discover Mix",
            "Recommended from the less-played half of your library · refreshes weekly, or refresh manually",
        );
        widgets::detail_actions(ui, app, |ui, app| {
            if !mix.rows.is_empty() {
                mix.play_buttons(ui, app);
            }
            let p = app.theme;
            if widgets::button(ui, &p, "Refresh", false).clicked() {
                app.refresh_discover();
            }
        });
        if mix.rows.is_empty() {
            widgets::empty_state(ui, &app.theme, "No recommendations yet", "");
            return;
        }
        mix.table(ui, app);
    });
}
