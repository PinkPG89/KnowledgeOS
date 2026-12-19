use eframe::egui::{self, Button, Color32, CornerRadius, Margin, RichText, Stroke, TextEdit};

pub(super) const CANVAS: Color32 = Color32::from_rgb(17, 25, 29);
pub(super) const SIDEBAR: Color32 = Color32::from_rgb(22, 32, 36);
pub(super) const LIST: Color32 = Color32::from_rgb(26, 37, 41);
pub(super) const EDITOR_BG: Color32 = Color32::from_rgb(20, 30, 34);
pub(super) const BANNER_BG: Color32 = Color32::from_rgb(31, 45, 49);
pub(super) const CONFLICT_BG: Color32 = Color32::from_rgb(52, 33, 32);
pub(super) const BORDER: Color32 = Color32::from_rgb(53, 68, 72);
pub(super) const ACCENT: Color32 = Color32::from_rgb(180, 229, 207);
pub(super) const SELECTION: Color32 = Color32::from_rgb(41, 70, 61);
pub(super) const TEXT: Color32 = Color32::from_rgb(233, 241, 236);
pub(super) const MUTED: Color32 = Color32::from_rgb(171, 191, 189);
pub(super) const WARNING: Color32 = Color32::from_rgb(245, 206, 134);
pub(super) const ERROR: Color32 = Color32::from_rgb(255, 170, 151);

pub(super) fn login_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    password: bool,
) -> egui::Response {
    let label = ui.label(RichText::new(label).color(MUTED));
    let response = ui.add_sized(
        [ui.available_width(), 34.0],
        TextEdit::singleline(value).password(password),
    );
    if password && let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
        state.clear_undoer();
        TextEdit::store_state(ui.ctx(), response.id, state);
    }
    ui.add_space(5.0);
    response.labelled_by(label.id)
}

pub(super) fn row(ui: &mut egui::Ui, label: &str, selected: bool, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        Button::selectable(selected, label)
            .min_size(egui::vec2(ui.available_width(), 33.0))
            .truncate(),
    )
    .on_hover_text(label)
    .clicked()
}

pub(super) fn panel_frame(fill: Color32, padding: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(padding, 13))
}

pub(super) fn banner_frame(fill: Color32, stroke: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
}

pub(super) fn apply_theme(ctx: &egui::Context) {
    crate::platform::install_korean_fallback_font(ctx);
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = CANVAS;
    visuals.extreme_bg_color = CANVAS;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.selection.bg_fill = SELECTION;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.inactive.bg_fill = BORDER;
    visuals.widgets.inactive.weak_bg_fill = LIST;
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals(visuals);
}
