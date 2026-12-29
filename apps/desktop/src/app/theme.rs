use eframe::egui::{
    self, Button, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, TextEdit,
    TextStyle,
};

use crate::ThemeMode;

pub(super) const CONTROL: f32 = 30.0;
pub(super) const READ_MAX_WIDTH: f32 = 760.0;

pub(super) struct SurfacePalette {
    pub(super) canvas: Color32,
    pub(super) sidebar: Color32,
    pub(super) list: Color32,
    pub(super) toolbar: Color32,
    pub(super) editor: Color32,
    pub(super) elevated: Color32,
    pub(super) code: Color32,
    pub(super) banner: Color32,
    pub(super) conflict_bg: Color32,
    pub(super) warning_bg: Color32,
    pub(super) border: Color32,
    pub(super) border_strong: Color32,
    pub(super) accent: Color32,
    pub(super) accent_ink: Color32,
    pub(super) selection: Color32,
    pub(super) text: Color32,
    pub(super) text_secondary: Color32,
    pub(super) muted: Color32,
    pub(super) warning: Color32,
    pub(super) error: Color32,
    // Semantic Markdown & code syntax tokens (WCAG AA contrast on editor & code surfaces).
    pub(super) syn_heading: Color32,
    pub(super) syn_bold: Color32,
    pub(super) syn_italic: Color32,
    pub(super) syn_keyword: Color32,
    pub(super) syn_type: Color32,
    pub(super) syn_string: Color32,
    pub(super) syn_number: Color32,
    pub(super) syn_code: Color32,
    pub(super) syn_link: Color32,
    pub(super) syn_tag: Color32,
    pub(super) syn_tag_bg: Color32,
    pub(super) syn_quote: Color32,
    pub(super) syn_comment: Color32,
    pub(super) syn_highlight_text: Color32,
    pub(super) syn_highlight_bg: Color32,
    pub(super) syn_callout_note: Color32,
    pub(super) syn_callout_tip: Color32,
    pub(super) syn_callout_important: Color32,
}

// KnowledgeOS Mineral Slate × Jade Dark Palette (synced with docs/design/macos-desktop-mockup.html)
const DARK_SURFACES: SurfacePalette = SurfacePalette {
    canvas: Color32::from_rgb(18, 25, 28),
    sidebar: Color32::from_rgb(23, 32, 36),
    list: Color32::from_rgb(27, 37, 42),
    toolbar: Color32::from_rgb(24, 34, 38),
    editor: Color32::from_rgb(30, 42, 48),
    elevated: Color32::from_rgb(35, 49, 56),
    code: Color32::from_rgb(20, 30, 34),
    banner: Color32::from_rgb(30, 44, 50),
    conflict_bg: Color32::from_rgb(51, 31, 32),
    warning_bg: Color32::from_rgb(47, 39, 27),
    border: Color32::from_rgb(46, 62, 69),
    border_strong: Color32::from_rgb(63, 84, 92),
    accent: Color32::from_rgb(126, 224, 184),
    accent_ink: Color32::from_rgb(13, 25, 22),
    selection: Color32::from_rgb(32, 58, 52),
    text: Color32::from_rgb(236, 242, 238),
    text_secondary: Color32::from_rgb(183, 200, 196),
    muted: Color32::from_rgb(140, 161, 160),
    warning: Color32::from_rgb(242, 198, 121),
    error: Color32::from_rgb(247, 148, 134),
    syn_heading: Color32::from_rgb(126, 224, 184),
    syn_bold: Color32::from_rgb(255, 246, 224),
    syn_italic: Color32::from_rgb(196, 221, 246),
    syn_keyword: Color32::from_rgb(204, 173, 255),
    syn_type: Color32::from_rgb(130, 217, 235),
    syn_string: Color32::from_rgb(169, 227, 161),
    syn_number: Color32::from_rgb(247, 193, 130),
    syn_code: Color32::from_rgb(255, 186, 160),
    syn_link: Color32::from_rgb(136, 208, 250),
    syn_tag: Color32::from_rgb(218, 184, 255),
    syn_tag_bg: Color32::from_rgb(46, 38, 69),
    syn_quote: Color32::from_rgb(164, 204, 191),
    syn_comment: Color32::from_rgb(130, 153, 156),
    syn_highlight_text: Color32::from_rgb(255, 234, 168),
    syn_highlight_bg: Color32::from_rgb(76, 62, 24),
    syn_callout_note: Color32::from_rgb(136, 208, 250),
    syn_callout_tip: Color32::from_rgb(126, 224, 184),
    syn_callout_important: Color32::from_rgb(204, 173, 255),
};

// KnowledgeOS Warm Paper × Deep Jade Light Palette (WCAG AA contrast on #FAFBF9 / #FFFFFF)
const LIGHT_SURFACES: SurfacePalette = SurfacePalette {
    canvas: Color32::from_rgb(250, 251, 249),
    sidebar: Color32::from_rgb(238, 242, 240),
    list: Color32::from_rgb(244, 247, 245),
    toolbar: Color32::from_rgb(238, 243, 241),
    editor: Color32::from_rgb(255, 255, 255),
    elevated: Color32::from_rgb(229, 236, 232),
    code: Color32::from_rgb(241, 245, 243),
    banner: Color32::from_rgb(237, 244, 241),
    conflict_bg: Color32::from_rgb(252, 238, 237),
    warning_bg: Color32::from_rgb(253, 245, 230),
    border: Color32::from_rgb(213, 223, 218),
    border_strong: Color32::from_rgb(183, 199, 192),
    accent: Color32::from_rgb(20, 122, 91),
    accent_ink: Color32::from_rgb(255, 255, 255),
    selection: Color32::from_rgb(217, 242, 231),
    text: Color32::from_rgb(22, 33, 30),
    text_secondary: Color32::from_rgb(55, 75, 69),
    muted: Color32::from_rgb(95, 116, 110),
    warning: Color32::from_rgb(156, 91, 0),
    error: Color32::from_rgb(184, 50, 39),
    syn_heading: Color32::from_rgb(16, 108, 80),
    syn_bold: Color32::from_rgb(15, 26, 23),
    syn_italic: Color32::from_rgb(29, 78, 137),
    syn_keyword: Color32::from_rgb(109, 40, 217),
    syn_type: Color32::from_rgb(14, 116, 144),
    syn_string: Color32::from_rgb(21, 128, 61),
    syn_number: Color32::from_rgb(180, 83, 9),
    syn_code: Color32::from_rgb(176, 56, 36),
    syn_link: Color32::from_rgb(11, 102, 195),
    syn_tag: Color32::from_rgb(102, 56, 184),
    syn_tag_bg: Color32::from_rgb(239, 232, 255),
    syn_quote: Color32::from_rgb(47, 94, 79),
    syn_comment: Color32::from_rgb(102, 122, 117),
    syn_highlight_text: Color32::from_rgb(110, 74, 0),
    syn_highlight_bg: Color32::from_rgb(255, 242, 190),
    syn_callout_note: Color32::from_rgb(11, 102, 195),
    syn_callout_tip: Color32::from_rgb(16, 108, 80),
    syn_callout_important: Color32::from_rgb(109, 40, 217),
};

pub(super) fn palette(mode: ThemeMode) -> &'static SurfacePalette {
    match mode {
        ThemeMode::Light => &LIGHT_SURFACES,
        ThemeMode::Dark => &DARK_SURFACES,
    }
}

pub(super) fn theme_mode(ctx: &egui::Context) -> ThemeMode {
    if ctx.theme() == egui::Theme::Light {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

pub(super) fn toggle_theme(ctx: &egui::Context) {
    let next = match theme_mode(ctx) {
        ThemeMode::Dark => ThemeMode::Light,
        ThemeMode::Light => ThemeMode::Dark,
    };
    apply_theme_mode(ctx, next);
}

pub(super) fn surfaces(ctx: &egui::Context) -> &'static SurfacePalette {
    palette(theme_mode(ctx))
}

pub(super) fn field<'a>(ctx: &egui::Context, value: &'a mut String) -> TextEdit<'a> {
    let pal = surfaces(ctx);
    TextEdit::singleline(value)
        .align(egui::Align2::LEFT_CENTER)
        .background_color(pal.editor)
        .margin(Margin::symmetric(10, 4))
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

pub(super) fn primary<'a>(ctx: &egui::Context, label: &'a str, width: f32) -> Button<'a> {
    let pal = surfaces(ctx);
    Button::new(RichText::new(label).strong().color(pal.accent_ink))
        .fill(pal.accent)
        .stroke(Stroke::new(1.0, pal.accent))
        .corner_radius(CornerRadius::same(7))
        .min_size(egui::vec2(width, CONTROL))
}

pub(super) fn status_pill(label: &str, tone: Color32, fill: Color32) -> Button<'_> {
    Button::new(RichText::new(label).size(12.0).strong().color(tone))
        .fill(fill)
        .stroke(Stroke::new(1.0, tone.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(14))
        .min_size(egui::vec2(0.0, CONTROL))
}

pub(super) fn segmented_frame(ctx: &egui::Context) -> egui::Frame {
    let pal = surfaces(ctx);
    egui::Frame::new()
        .fill(pal.toolbar)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(2))
}

pub(super) fn login_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    password: bool,
) -> egui::Response {
    let pal = surfaces(ui.ctx());
    let label = ui.label(RichText::new(label).size(12.5).color(pal.muted));
    let response = ui.add(
        field(ui.ctx(), value)
            .desired_width(f32::INFINITY)
            .password(password),
    );
    if password && let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
        state.clear_undoer();
        TextEdit::store_state(ui.ctx(), response.id, state);
    }
    ui.add_space(4.0);
    response.labelled_by(label.id)
}

pub(super) fn row(ui: &mut egui::Ui, label: &str, selected: bool, enabled: bool) -> bool {
    let pal = surfaces(ui.ctx());
    let text = if selected {
        RichText::new(label).strong().color(pal.text)
    } else {
        RichText::new(label).color(pal.text_secondary)
    };
    let mut btn = Button::selectable(selected, text)
        .corner_radius(CornerRadius::same(7))
        .min_size(egui::vec2(ui.available_width(), 32.0))
        .truncate();
    if selected {
        btn = btn
            .fill(pal.selection)
            .stroke(Stroke::new(1.0, pal.accent.gamma_multiply(0.45)));
    }
    ui.add_enabled(enabled, btn).on_hover_text(label).clicked()
}

pub(super) fn panel_frame(fill: Color32, padding: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(padding, 12))
}

pub(super) fn toolbar_frame(ctx: &egui::Context) -> egui::Frame {
    let pal = surfaces(ctx);
    egui::Frame::new()
        .fill(pal.toolbar)
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(Margin::symmetric(14, 9))
}

pub(super) fn card_frame(ctx: &egui::Context, fill: Color32) -> egui::Frame {
    let pal = surfaces(ctx);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(24, 22))
}

pub(super) fn banner_frame(fill: Color32, stroke: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 9))
}

pub(super) fn apply_theme_mode(ctx: &egui::Context, mode: ThemeMode) {
    let pal = palette(mode);
    let mut visuals = match mode {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => egui::Visuals::light(),
    };
    let hover_bg = match mode {
        ThemeMode::Dark => Color32::from_rgb(43, 60, 68),
        ThemeMode::Light => Color32::from_rgb(218, 229, 224),
    };
    visuals.override_text_color = Some(pal.text);
    visuals.weak_text_color = Some(pal.muted);
    visuals.panel_fill = pal.canvas;
    visuals.extreme_bg_color = pal.editor;
    visuals.faint_bg_color = pal.sidebar;
    visuals.code_bg_color = pal.code;
    visuals.window_fill = pal.sidebar;
    visuals.window_stroke = Stroke::new(1.0, pal.border_strong);
    visuals.window_corner_radius = CornerRadius::same(10);

    visuals.selection.bg_fill = pal.selection;
    visuals.selection.stroke = Stroke::new(1.5, pal.accent);

    visuals.widgets.noninteractive.bg_fill = pal.sidebar;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);

    visuals.widgets.inactive.bg_fill = pal.elevated;
    visuals.widgets.inactive.weak_bg_fill = pal.elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);

    visuals.widgets.hovered.bg_fill = hover_bg;
    visuals.widgets.hovered.weak_bg_fill = hover_bg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.text);

    visuals.widgets.active.bg_fill = pal.selection;
    visuals.widgets.active.weak_bg_fill = pal.selection;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.text);

    visuals.widgets.open.bg_fill = pal.elevated;
    visuals.widgets.open.weak_bg_fill = pal.elevated;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, pal.accent.gamma_multiply(0.6));

    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(7);
    }

    ctx.set_theme(match mode {
        ThemeMode::Dark => egui::Theme::Dark,
        ThemeMode::Light => egui::Theme::Light,
    });
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.interact_size.y = CONTROL;
        style.spacing.item_spacing = egui::vec2(6.0, 5.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(20.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(14.5, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        );
    });
}
