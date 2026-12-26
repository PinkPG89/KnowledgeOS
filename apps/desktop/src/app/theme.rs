use eframe::egui::{self, Button, Color32, CornerRadius, Margin, RichText, Stroke, TextEdit};

pub(super) const CANVAS: Color32 = Color32::from_rgb(17, 25, 29);
pub(super) const SIDEBAR: Color32 = Color32::from_rgb(22, 32, 36);
pub(super) const LIST: Color32 = Color32::from_rgb(26, 37, 41);
pub(super) const TOOLBAR_BG: Color32 = Color32::from_rgb(24, 35, 39);
pub(super) const EDITOR_BG: Color32 = Color32::from_rgb(31, 44, 49);
pub(super) const CODE_BG: Color32 = Color32::from_rgb(20, 30, 34);
pub(super) const BANNER_BG: Color32 = Color32::from_rgb(31, 45, 49);
pub(super) const CONFLICT_BG: Color32 = Color32::from_rgb(52, 33, 32);
pub(super) const BORDER: Color32 = Color32::from_rgb(53, 68, 72);
pub(super) const ACCENT: Color32 = Color32::from_rgb(180, 229, 207);
pub(super) const SELECTION: Color32 = Color32::from_rgb(41, 70, 61);
pub(super) const TEXT: Color32 = Color32::from_rgb(233, 241, 236);
pub(super) const MUTED: Color32 = Color32::from_rgb(171, 191, 189);
pub(super) const WARNING: Color32 = Color32::from_rgb(245, 206, 134);
pub(super) const ERROR: Color32 = Color32::from_rgb(255, 170, 151);

// Syntax & keyword highlighting tokens (WCAG AA contrast on EDITOR_BG & CODE_BG).
pub(super) const SYN_HEADING: Color32 = Color32::from_rgb(180, 229, 207);
pub(super) const SYN_BOLD: Color32 = Color32::from_rgb(255, 246, 224);
pub(super) const SYN_ITALIC: Color32 = Color32::from_rgb(196, 221, 246);
pub(super) const SYN_KEYWORD: Color32 = Color32::from_rgb(204, 173, 255);
pub(super) const SYN_TYPE: Color32 = Color32::from_rgb(130, 217, 235);
pub(super) const SYN_STRING: Color32 = Color32::from_rgb(169, 227, 161);
pub(super) const SYN_NUMBER: Color32 = Color32::from_rgb(247, 193, 130);
pub(super) const SYN_CODE: Color32 = Color32::from_rgb(255, 186, 160);
pub(super) const SYN_LINK: Color32 = Color32::from_rgb(136, 208, 250);
pub(super) const SYN_TAG: Color32 = Color32::from_rgb(218, 184, 255);
pub(super) const SYN_TAG_BG: Color32 = Color32::from_rgb(47, 39, 68);
pub(super) const SYN_QUOTE: Color32 = Color32::from_rgb(164, 204, 191);
pub(super) const SYN_COMMENT: Color32 = Color32::from_rgb(130, 153, 156);
pub(super) const SYN_HIGHLIGHT_TEXT: Color32 = Color32::from_rgb(255, 234, 168);
pub(super) const SYN_HIGHLIGHT_BG: Color32 = Color32::from_rgb(76, 62, 24);
pub(super) const SYN_CALLOUT_NOTE: Color32 = Color32::from_rgb(136, 208, 250);
pub(super) const SYN_CALLOUT_TIP: Color32 = Color32::from_rgb(180, 229, 207);
pub(super) const SYN_CALLOUT_IMPORTANT: Color32 = Color32::from_rgb(204, 173, 255);

pub(super) const CONTROL: f32 = 32.0;

pub(super) fn field(value: &mut String) -> TextEdit<'_> {
    TextEdit::singleline(value)
        .align(egui::Align2::LEFT_CENTER)
        .background_color(EDITOR_BG)
        .margin(Margin::symmetric(9, 3))
        .min_size(egui::vec2(0.0, CONTROL))
}

pub(super) fn leading_label(ui: &mut egui::Ui, width: f32, text: RichText) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(width, CONTROL),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| ui.add(egui::Label::new(text).truncate()),
    )
    .inner
}

pub(super) fn primary(label: &str, width: f32) -> Button<'_> {
    Button::new(RichText::new(label).strong().color(CANVAS))
        .fill(ACCENT)
        .min_size(egui::vec2(width, CONTROL))
}

pub(super) fn login_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    password: bool,
) -> egui::Response {
    let label = ui.label(RichText::new(label).color(MUTED));
    let response = ui.add(field(value).desired_width(f32::INFINITY).password(password));
    if password && let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
        state.clear_undoer();
        TextEdit::store_state(ui.ctx(), response.id, state);
    }
    ui.add_space(2.0);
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
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.selection.bg_fill = SELECTION;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.inactive.bg_fill = BORDER;
    ctx.set_theme(egui::Theme::Dark);
    visuals.widgets.inactive.weak_bg_fill = BANNER_BG;
    visuals.widgets.hovered.weak_bg_fill = BORDER;
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.corner_radius = CornerRadius::same(7);
    }
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.interact_size.y = CONTROL;
        style.spacing.item_spacing = egui::vec2(6.0, 5.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
    });
}
