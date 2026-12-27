//! The approved demo's look: its colour tokens for light and dark, IBM Plex fonts and the few
//! widgets egui does not draw that way itself.
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Theme, Visuals,
};
use vault_forge_engine::Appearance;

/// At or below this window width the sidebar folds into a menu.
pub const NARROW: f32 = 900.0;
/// At or below this width the sheet's padding tightens, the top bar shows only the name and its
/// new-version notice keeps only its dot and link.
pub const PHONE: f32 = 600.0;

/// The demo's colour tokens.
pub struct Palette {
    pub ground: Color32,
    pub surface: Color32,
    pub border: Color32,
    pub raised: Color32,
    hover: Color32,
    active: Color32,
    pub rule: Color32,
    panel: Color32,
    field: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub muted: Color32,
    primary: Color32,
    primary_hover: Color32,
    on_primary: Color32,
    pub control: Color32,
    toggle_off: Color32,
    pub accent: Color32,
    pub accent_pale: Color32,
    pub negative: Color32,
    pub negative_edge: Color32,
    pub negative_wash: Color32,
    pub warning: Color32,
    pub warning_wash: Color32,
    pub warning_edge: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const LIGHT: Palette = Palette {
    ground: hex(0xf6f8f9),
    surface: hex(0xffffff),
    border: hex(0xe8eaec),
    raised: hex(0xf4f6f8),
    hover: hex(0xeceef0),
    active: hex(0xe6e9eb),
    rule: hex(0xf0f1f2),
    panel: hex(0xfafafa),
    field: hex(0xffffff),
    text: hex(0x131416),
    text2: hex(0x3b3d3f),
    muted: hex(0x5d5f60),
    primary: hex(0x1d1f20),
    primary_hover: hex(0x3a3d3f),
    on_primary: hex(0xffffff),
    control: hex(0xcdced1),
    toggle_off: hex(0xb9bcbf),
    accent: hex(0x1b6c80),
    accent_pale: hex(0xe3eff2),
    negative: hex(0xc4242a),
    negative_edge: hex(0xefc4c2),
    negative_wash: hex(0xfff8f7),
    warning: hex(0x92400e),
    warning_wash: hex(0xfffbeb),
    warning_edge: hex(0xfde68a),
};

pub const DARK: Palette = Palette {
    ground: hex(0x0f1011),
    surface: hex(0x17181a),
    border: hex(0x2a2c2e),
    raised: hex(0x202123),
    hover: hex(0x1c1d1f),
    active: hex(0x2a2c2e),
    rule: hex(0x222325),
    panel: hex(0x1d1e20),
    field: hex(0x141517),
    text: hex(0xf2f3f4),
    text2: hex(0xd0d2d4),
    muted: hex(0xb0b3b6),
    primary: hex(0xf2f3f4),
    primary_hover: hex(0xd0d2d4),
    on_primary: hex(0x111213),
    control: hex(0x45474a),
    toggle_off: hex(0x55585b),
    accent: hex(0x5fb8cc),
    accent_pale: hex(0x163038),
    negative: hex(0xef6b6b),
    negative_edge: hex(0x5a2a2c),
    negative_wash: hex(0x211517),
    warning: hex(0xe8b45a),
    warning_wash: hex(0x2b2213),
    warning_edge: hex(0x5a4520),
};

pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// Embedded IBM Plex fonts, text sizes and both palettes. Call once on the app's context.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            "plex-sans",
            &include_bytes!("../fonts/IBMPlexSans-Regular.ttf")[..],
        ),
        (
            "plex-sans-medium",
            &include_bytes!("../fonts/IBMPlexSans-Medium.ttf")[..],
        ),
        (
            "plex-sans-semibold",
            &include_bytes!("../fonts/IBMPlexSans-SemiBold.ttf")[..],
        ),
        (
            "plex-mono",
            &include_bytes!("../fonts/IBMPlexMono-Regular.ttf")[..],
        ),
        (
            "plex-mono-medium",
            &include_bytes!("../fonts/IBMPlexMono-Medium.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    // The marks the converter puts before its log lines. egui's own emoji font lacks some of
    // them, such as the error mark. Scaled as egui scales that font, to sit within a text line.
    let emoji = FontData::from_static(include_bytes!("../fonts/NotoEmoji-Regular.ttf"));
    fonts.font_data.insert(
        "noto-emoji".into(),
        Arc::new(emoji.tweak(egui::FontTweak {
            scale: 0.81,
            ..Default::default()
        })),
    );
    for family in fonts.families.values_mut() {
        family.push("noto-emoji".into());
    }
    // egui's own fonts stay behind Plex as fallbacks for glyphs Plex lacks.
    let sans = fonts.families[&FontFamily::Proportional].clone();
    for weight in ["medium", "semibold"] {
        let mut family = vec![format!("plex-sans-{weight}")];
        family.extend(sans.iter().cloned());
        fonts
            .families
            .insert(FontFamily::Name(weight.into()), family);
    }
    let mut mono_medium = vec!["plex-mono-medium".to_owned()];
    mono_medium.extend(fonts.families[&FontFamily::Monospace].iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name("mono-medium".into()), mono_medium);
    for (family, font) in [
        (FontFamily::Proportional, "plex-sans"),
        (FontFamily::Monospace, "plex-mono"),
    ] {
        fonts
            .families
            .get_mut(&family)
            .unwrap()
            .insert(0, font.into());
    }
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(22.0, FontFamily::Name("semibold".into())),
            ),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        // Set here, as the screens' gaps are measured from it and egui's own default moves.
        style.spacing.item_spacing = egui::vec2(8.0, 3.0);
    });
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, Visuals::light()));
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, Visuals::dark()));
}

fn visuals(p: &Palette, base: Visuals) -> Visuals {
    let mut v = base;
    v.panel_fill = p.ground;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(12);
    v.window_shadow = Shadow {
        offset: [0, 16],
        blur: 48,
        spread: 0,
        color: Color32::from_black_alpha(46),
    };
    v.faint_bg_color = p.panel;
    v.extreme_bg_color = p.field;
    v.code.bg_color = p.raised;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.negative;
    v.weak_text_color = Some(p.muted);
    // A selected row is marked in grey and ink; keyboard focus is `focus_ring`'s.
    v.selection.bg_fill = p.active;
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.text_cursor.stroke = Stroke::new(2.0, p.text);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.rule);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (state, fill, ink) in [
        (&mut w.inactive, p.surface, p.text2),
        (&mut w.hovered, p.raised, p.text),
        (&mut w.active, p.active, p.text),
        (&mut w.open, p.active, p.text),
    ] {
        state.weak_bg_fill = fill;
        state.bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, p.control);
        state.fg_stroke = Stroke::new(1.0, ink);
        state.corner_radius = CornerRadius::same(6);
        state.expansion = 0.0;
    }
    v
}

/// The sheet the work sits on, for a window this wide. When the window is narrow it is square and
/// edge to edge, and the caller draws its one edge, along the top.
pub fn sheet(ui: &egui::Ui, width: f32) -> egui::Frame {
    let p = palette(ui);
    let frame = egui::Frame::new().fill(p.surface);
    if width <= PHONE {
        frame.inner_margin(Margin::symmetric(16, 20))
    } else if width <= NARROW {
        frame.inner_margin(24)
    } else {
        frame
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(16)
            .outer_margin(Margin {
                left: 0,
                right: 8,
                top: 0,
                bottom: 8,
            })
            .inner_margin(24)
    }
}

/// The demo's dialog: no edge, 12px corners, 24 padding and a soft shadow.
pub fn dialog(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style())
        .stroke(Stroke::NONE)
        .inner_margin(24)
}

/// The dialog's content width for this window: the demo's `min(480px, 100vw - 32px)` less its
/// padding.
pub fn dialog_width(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - 32.0).min(480.0) - 48.0
}

/// The dialog's heading: 18px SemiBold on a 26px line, with 8px below.
pub fn dialog_title(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let title = ui.label(
        egui::RichText::new(text)
            .font(FontId::new(18.0, FontFamily::Name("semibold".into())))
            .line_height(Some(26.0)),
    );
    ui.add_space(8.0 - ui.spacing().item_spacing.y);
    title
}

/// The dialog's buttons: at the right, 8px apart, 20px below the content. `add` adds them in
/// reading order, the main action last, so Tab moves left to right.
pub fn dialog_actions(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(20.0 - ui.spacing().item_spacing.y);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        // Pushed right by the buttons' width from the pass before, or not at all before it is
        // known. A pass that measures a new width is discarded and redrawn within the same
        // frame, so the first frame shown has them in place. A modal sizes itself from what it
        // drew before, so buttons pushed past its edge would move the whole dialog: the caller
        // gives each kind of dialog its own modal, and so its own stored width.
        let id = ui.scope_id().with("actions_width");
        let stored = ui.data(|d| d.get_temp::<f32>(id));
        let push = stored.map_or(0.0, |width| ui.available_width() - width);
        ui.add_space(push.max(0.0));
        let start = ui.cursor().min.x;
        add(ui);
        let width = ui.cursor().min.x - start - ui.spacing().item_spacing.x;
        if stored != Some(width) {
            ui.data_mut(|d| d.insert_temp(id, width));
            ui.ctx().request_discard("dialog buttons measured");
        }
    });
}

/// The near-black main action; grey and muted while it cannot be pressed.
pub fn primary_button(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    let p = palette(ui);
    let (rest, ink) = if enabled {
        (p.primary, p.on_primary)
    } else {
        (p.active, p.muted)
    };
    ui.scope(|ui| {
        let v = ui.visuals_mut();
        // Drawn in its own disabled colours rather than faded.
        v.disabled_alpha = 1.0;
        let w = &mut v.widgets;
        for (state, fill) in [
            (&mut w.inactive, rest),
            (&mut w.hovered, p.primary_hover),
            (&mut w.active, p.primary_hover),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, fill);
            state.fg_stroke = Stroke::new(1.0, ink);
        }
        ui.add_enabled(enabled, egui::Button::new(medium(text)))
    })
    .inner
}

/// The app's mark and name at the head of the sidebar and the menu, in a row of its own: 36
/// tall, 8px in, the name 10px after the mark.
pub fn brand(ui: &mut egui::Ui) {
    ui.set_min_height(36.0);
    ui.add_space(8.0);
    ui.spacing_mut().item_spacing.x = 10.0;
    let (mark, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
    let painter = ui.painter();
    // The demo's mark is the same teal in both palettes.
    painter.rect_filled(mark.shrink(1.0), 5, LIGHT.accent);
    // An open book: two pages meeting at the spine.
    let ink = Stroke::new(1.4, Color32::WHITE);
    let at = |x: f32, y: f32| mark.min + egui::vec2(x, y);
    for edge in [6.0, 16.0] {
        let page = vec![at(11.0, 7.1), at(edge, 6.5), at(edge, 15.7), at(11.0, 16.5)];
        painter.add(egui::Shape::line(page, ink));
    }
    painter.line_segment([at(11.0, 7.1), at(11.0, 16.5)], ink);
    ui.label(
        egui::RichText::new("Vault Forge")
            .font(FontId::new(15.0, FontFamily::Name("semibold".into()))),
    );
}

/// Text in IBM Plex Sans Medium, the demo's weight 500 for labels and emphasis.
pub fn medium(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).family(FontFamily::Name("medium".into()))
}

/// A code in IBM Plex Mono Medium at `size` points, as the demo shows chosen books' codes.
pub fn mono_medium(text: impl Into<String>, size: f32) -> egui::RichText {
    egui::RichText::new(text).font(FontId::new(size, FontFamily::Name("mono-medium".into())))
}

/// The demo's text field: 40 tall, filling the width it is given, with a 1px edge and 10px
/// corners.
pub fn input(ui: &mut egui::Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    field(ui, edit, CornerRadius::same(10), 40.0)
}

/// The demo's smaller field, 32 tall with 8px corners, as the Books search is.
pub fn small_input(ui: &mut egui::Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    field(ui, edit, CornerRadius::same(8), 32.0)
}

/// One Setup section with its own left column (title, description and anything else), 340 wide,
/// and its panel on the right. A narrow window stacks the description above the panel.
pub fn section_with(
    ui: &mut egui::Ui,
    describe: impl FnOnce(&mut egui::Ui),
    panel: impl FnOnce(&mut egui::Ui),
) {
    let narrow = ui.ctx().content_rect().width() <= NARROW;
    let layout = if narrow {
        egui::Layout::top_down(egui::Align::Min)
    } else {
        egui::Layout::left_to_right(egui::Align::Min)
    };
    ui.with_layout(layout, |ui| {
        let width = if narrow { ui.available_width() } else { 340.0 };
        let column = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(egui::vec2(width, 0.0), column, |ui| {
            ui.set_width(width);
            describe(ui);
        });
        if narrow {
            ui.add_space(12.0 - ui.spacing().item_spacing.y);
        } else {
            ui.add_space(24.0 - ui.spacing().item_spacing.x);
        }
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .corner_radius(16.0)
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // The row around it is horizontal; the panel's contents stack.
                ui.vertical(panel);
            });
    });
}

/// The demo's path line: a field joined to the button that fills it, as one 40-tall control.
/// Returns the field's response and the button's.
pub fn pathline(
    ui: &mut egui::Ui,
    edit: egui::TextEdit<'_>,
    button: &str,
    enabled: bool,
) -> (egui::Response, egui::Response) {
    let p = palette(ui);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 40.0), layout, |ui| {
        // The two overlap by a pixel, so they share one edge between them.
        ui.spacing_mut().item_spacing.x = -1.0;
        let right = CornerRadius {
            ne: 10,
            se: 10,
            ..CornerRadius::ZERO
        };
        let button = ui.add_enabled(
            enabled,
            egui::Button::new(button)
                .corner_radius(right)
                .min_size(egui::vec2(0.0, 40.0)),
        );
        ring_corners(&button, right);
        let left = CornerRadius {
            nw: 10,
            sw: 10,
            ..CornerRadius::ZERO
        };
        let field = field(ui, edit, left, 40.0);
        // The button has no left edge of its own: the shared edge is the field's.
        let edge = button.rect.left() + 0.5;
        ui.painter().vline(
            edge,
            button.rect.y_range().shrink(1.0),
            Stroke::new(1.0, p.border),
        );
        (field, button)
    })
    .inner
}

fn field(
    ui: &mut egui::Ui,
    edit: egui::TextEdit<'_>,
    corners: CornerRadius,
    height: f32,
) -> egui::Response {
    let p = palette(ui);
    ui.scope(|ui| {
        // The edge stays as it is while focused; `focus_ring` marks the focus. It is set on the
        // frame, not through `selection.stroke`, which also colours the selected letters.
        let edge = Stroke::new(1.0, p.border);
        // 12 by (height - 20) / 2 inside the edge, less the edge's own pixel.
        let frame = egui::Frame::new()
            .fill(ui.visuals().text_edit_bg_color())
            .stroke(edge)
            .corner_radius(corners)
            .inner_margin(Margin::symmetric(11, ((height - 22.0) / 2.0) as i8));
        let field = ui.add(
            edit.frame(frame)
                .desired_width(f32::INFINITY)
                .min_size(egui::vec2(0.0, height))
                .align(egui::Align2::LEFT_CENTER),
        );
        ring_corners(&field, corners);
        field
    })
    .inner
}

/// The demo's keyboard focus mark: a 2px accent outline, 2px outside the focused control. Call
/// once a frame, after everything else is drawn.
pub fn focus_ring(ctx: &egui::Context) {
    let Some(focused) = ctx
        .memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
    else {
        return;
    };
    // The outline follows the control's corners out; a square corner stays square.
    let corners = ctx
        .data(|d| d.get_temp::<CornerRadius>(focused.id))
        .unwrap_or(CornerRadius::same(6));
    let out = |r: u8| if r == 0 { 0 } else { r + 2 };
    let corners = CornerRadius {
        nw: out(corners.nw),
        ne: out(corners.ne),
        sw: out(corners.sw),
        se: out(corners.se),
    };
    let accent = ctx.global_style().visuals.hyperlink_color;
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("focus_ring"));
    ctx.layer_painter(layer).rect_stroke(
        focused.rect.expand(2.0),
        corners,
        Stroke::new(2.0, accent),
        egui::StrokeKind::Outside,
    );
}

/// Tells `focus_ring` the corners of a control not drawn with the usual 6px ones.
fn ring_corners(response: &egui::Response, corners: CornerRadius) {
    response
        .ctx
        .data_mut(|d| d.insert_temp(response.id, corners));
}

/// The demo's 16px sidebar icons.
#[derive(Clone, Copy)]
pub enum Icon {
    Folder,
    Plus,
    /// A page with a tick, for Obsidian setup.
    Checklist,
    /// A circled i, for About.
    Info,
}

/// The demo paints its sidebar icons in this grey in both appearances.
const ICON_GREY: Color32 = hex(0x5d5f60);

impl Icon {
    /// The icon as a 16px atom, stroked 1.5px as the demo's SVGs are.
    fn atom(self) -> egui::Atom<'static> {
        egui::Atom::paint(egui::vec2(16.0, 16.0), move |ui, args| {
            let stroke = Stroke::new(1.5, ICON_GREY);
            // Points in the demo's 16px viewBox.
            let at = |x: f32, y: f32| args.rect.min + egui::vec2(x, y);
            let painter = ui.painter();
            match self {
                Icon::Plus => {
                    painter.line_segment([at(8.0, 3.0), at(8.0, 13.0)], stroke);
                    painter.line_segment([at(3.0, 8.0), at(13.0, 8.0)], stroke);
                }
                // The 1px corner arcs are cut straight; at 16px they look the same.
                Icon::Folder => {
                    let points = [
                        (2.5, 4.5),
                        (3.5, 3.5),
                        (6.5, 3.5),
                        (8.0, 5.0),
                        (12.5, 5.0),
                        (13.5, 6.0),
                        (13.5, 12.0),
                        (12.5, 13.0),
                        (3.5, 13.0),
                        (2.5, 12.0),
                    ];
                    painter.add(egui::Shape::closed_line(
                        points.map(|(x, y)| at(x, y)).to_vec(),
                        stroke,
                    ));
                }
                Icon::Checklist => {
                    let page = [
                        (3.0, 2.5),
                        (9.5, 2.5),
                        (13.0, 6.0),
                        (13.0, 13.5),
                        (3.0, 13.5),
                    ];
                    painter.add(egui::Shape::closed_line(
                        page.map(|(x, y)| at(x, y)).to_vec(),
                        stroke,
                    ));
                    let tick = [at(5.5, 9.0), at(7.3, 10.8), at(10.5, 7.5)];
                    painter.add(egui::Shape::line(tick.to_vec(), stroke));
                }
                Icon::Info => {
                    painter.circle_stroke(at(8.0, 8.0), 5.5, stroke);
                    painter.line_segment([at(8.0, 7.2), at(8.0, 11.0)], stroke);
                    // The demo's dot is a round-capped 0.1px line: a 1.5px disc.
                    painter.circle_filled(at(8.0, 5.0), 0.75, ICON_GREY);
                }
            }
        })
    }
}

/// A sidebar row: full width, with an optional icon before the text and an optional tag such as
/// the profile's rules on the right.
pub fn nav_row(
    ui: &mut egui::Ui,
    selected: bool,
    icon: Option<Icon>,
    text: &str,
    tag: &str,
) -> egui::Response {
    let p = palette(ui);
    let ink = if selected { p.text } else { p.text2 };
    let text = egui::RichText::new(text).color(ink);
    row(ui, selected, icon, text, tag)
}

/// The sidebar's quieter row that adds something, such as New profile, after a plus.
pub fn add_row(ui: &mut egui::Ui, selected: bool, text: &str) -> egui::Response {
    let p = palette(ui);
    let text = egui::RichText::new(text).color(p.muted);
    row(ui, selected, Some(Icon::Plus), text, "")
}

fn row(
    ui: &mut egui::Ui,
    selected: bool,
    icon: Option<Icon>,
    text: egui::RichText,
    tag: &str,
) -> egui::Response {
    let p = palette(ui);
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 10.0;
        let w = &mut ui.visuals_mut().widgets;
        // No border in the style itself: egui takes a styled border's width off the padding,
        // even when the button overrides the border away.
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.bg_stroke = Stroke::NONE;
        }
        w.hovered.weak_bg_fill = p.hover;
        w.hovered.bg_fill = p.hover;
        let button = match icon {
            Some(icon) => egui::Button::selectable(selected, (icon.atom(), text)),
            None => egui::Button::selectable(selected, text),
        }
        // The demo's 10px gap after the icon.
        .gap(10.0)
        .corner_radius(8)
        .min_size(egui::vec2(ui.available_width(), 32.0));
        // The tag is part of the row's name for screen readers, so an empty one is left out.
        let row = ui.add(match tag {
            "" => button.right_text(egui::Atom::grow()),
            tag => button.right_text(egui::RichText::new(tag).small().color(p.muted)),
        });
        ring_corners(&row, CornerRadius::same(8));
        row
    })
    .inner
}

/// A Setup screen section, as the demo lays it out: title and description on the left, the
/// controls in a panel on the right.
pub fn section(ui: &mut egui::Ui, title: &str, about: &str, add: impl FnOnce(&mut egui::Ui)) {
    section_with(
        ui,
        |ui| {
            ui.label(medium(title).size(16.0));
            ui.weak(about);
        },
        add,
    );
}

/// The demo's on/off switch: its label on the left and the track on the right, the whole row
/// clickable. Screen readers hear it as a switch, as the demo marks it.
pub fn switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let p = palette(ui);
    let track = egui::vec2(32.0, 18.0);
    let galley = egui::WidgetText::from(medium(label)).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        ui.available_width() - track.x - 16.0,
        TextStyle::Body,
    );
    let size = egui::vec2(ui.available_width(), galley.size().y.max(track.y));
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, *on, label));
    if ui.is_rect_visible(rect) {
        // The demo's knob slides over 120 ms.
        let knob = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
        let top_right = egui::pos2(rect.right() - track.x, rect.top() + 1.0);
        let bar = egui::Rect::from_min_size(top_right, track);
        let painter = ui.painter();
        painter.rect_filled(bar, 9.0, if *on { p.primary } else { p.toggle_off });
        let x = egui::lerp(bar.left() + 9.0..=bar.right() - 9.0, knob);
        painter.circle_filled(egui::pos2(x, bar.center().y), 7.0, p.surface);
        if response.has_focus() {
            let ring = ui.visuals().selection.stroke;
            painter.rect_stroke(bar.expand(2.0), 11.0, ring, egui::StrokeKind::Outside);
        }
        painter.galley(rect.left_top(), galley, p.text);
    }
    response
}

/// A button for an action that removes something.
pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = palette(ui);
    ui.add(
        egui::Button::new(egui::RichText::new(text).color(p.negative))
            .stroke(Stroke::new(1.0, p.negative_edge)),
    )
}

/// How a segmented switch is sized: the demo's `.seg`, its `.seg.small`, or stretched across
/// the available width in small type, as the sidebar's Appearance switch is.
#[derive(Clone, Copy, PartialEq)]
pub enum Seg {
    Normal,
    Small,
    Fill,
}

/// The demo's segmented switch: a grey track with the chosen option on a field-coloured chip.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    choices: &[(T, &str)],
    size: Seg,
) {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.active)
        .corner_radius(8)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (width, height) = match size {
                Seg::Fill => {
                    let gaps = 2.0 * (choices.len() - 1) as f32;
                    ((ui.available_width() - gaps) / choices.len() as f32, 28.0)
                }
                Seg::Small => {
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 4.0);
                    (0.0, 26.0)
                }
                Seg::Normal => (0.0, 30.0),
            };
            ui.horizontal(|ui| {
                for (choice, label) in choices {
                    let chosen = *value == *choice;
                    let mut text = if chosen {
                        medium(*label).color(p.text)
                    } else {
                        egui::RichText::new(*label).color(p.muted)
                    };
                    if size != Seg::Normal {
                        text = text.small();
                    }
                    let mut button = egui::Button::selectable(chosen, text)
                        .corner_radius(6)
                        .stroke(Stroke::NONE)
                        .min_size(egui::vec2(width, height));
                    if chosen {
                        button = button.fill(p.field);
                    }
                    if ui.add(button).clicked() {
                        *value = *choice;
                    }
                }
            });
        });
}

const REDUCE_MOTION: &str = "reduce motion";

/// Records whether the OS asks for reduced motion, which stills the progress track.
pub fn set_reduce_motion(ctx: &egui::Context, reduce: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(REDUCE_MOTION), reduce));
}

/// The demo's progress track: an accent bar sliding along a thin grey track, for work whose
/// length is not known. With reduced motion it is a still, faint full bar, as the demo's is.
pub fn track(ui: &mut egui::Ui) {
    let p = palette(ui);
    let size = egui::vec2(ui.available_width(), 6.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3, p.active);
    if ui.data(|d| d.get_temp(egui::Id::unique(REDUCE_MOTION))) == Some(true) {
        painter.rect_filled(rect, 3, p.accent.gamma_multiply(0.35));
        return;
    }
    // The demo's slide: 28% wide, from -100% to 360% of its width, ease-in-out over 1.4 s.
    let width = rect.width() * 0.28;
    let t = (ui.input(|i| i.time) / 1.4).fract() as f32;
    let eased = t * t * (3.0 - 2.0 * t);
    let bar = egui::Rect::from_min_size(
        egui::pos2(rect.left() + width * (4.6 * eased - 1.0), rect.top()),
        size * egui::vec2(0.28, 1.0),
    );
    painter.rect_filled(bar, 3, p.accent);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(16));
}

#[derive(Clone, Copy)]
pub enum Pill {
    Ok,
    Warn,
    Bad,
    Neutral,
}

/// The demo's rounded status label, in its light and dark colours.
pub fn pill(ui: &mut egui::Ui, kind: Pill, text: &str) {
    let [bg, fg] = match (kind, ui.visuals().dark_mode) {
        (Pill::Ok, false) => [0xdcfae5, 0x04250e],
        (Pill::Ok, true) => [0x172a1d, 0x5fd393],
        (Pill::Warn, false) => [0xfffbeb, 0x92400e],
        (Pill::Warn, true) => [0x2b2213, 0xe8b45a],
        (Pill::Bad, false) => [0xffedea, 0x831c1e],
        (Pill::Bad, true) => [0x2c1a1c, 0xf08a8a],
        (Pill::Neutral, false) => [0xebedee, 0x353736],
        (Pill::Neutral, true) => [0x2a2c2e, 0xd0d2d4],
    };
    egui::Frame::new()
        .fill(hex(bg))
        .corner_radius(10.0)
        .inner_margin(egui::vec2(8.0, 2.0))
        .show(ui, |ui| {
            ui.label(medium(text).size(12.0).color(hex(fg)));
        });
}

/// The demo's tab: its label and anything `beside` it, such as a pill, over a 2px accent line
/// when chosen. Screen readers hear it as a tab named `label`.
pub fn tab(
    ui: &mut egui::Ui,
    chosen: bool,
    label: &str,
    beside: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let p = palette(ui);
    let text = if chosen {
        egui::RichText::new(label)
            .font(FontId::new(14.0, FontFamily::Name("semibold".into())))
            .color(p.text)
    } else {
        egui::RichText::new(label).color(p.muted)
    };
    let shown = egui::Frame::new()
        .inner_margin(Margin::symmetric(0, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(egui::Label::new(text).selectable(false));
                beside(ui);
            });
        });
    let rect = shown.response.rect;
    let tab = ui.interact(
        rect,
        ui.scope_id().with(("tab", label)),
        egui::Sense::click(),
    );
    tab.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, chosen, label));
    if chosen {
        let line = egui::Rect::from_x_y_ranges(rect.x_range(), rect.bottom() - 2.0..=rect.bottom());
        ui.painter().rect_filled(line, 0, p.accent);
    }
    tab
}

/// The engine's appearance choice as egui's theme preference.
pub fn preference(appearance: Appearance) -> egui::ThemePreference {
    match appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Light => egui::ThemePreference::Light,
        Appearance::Dark => egui::ThemePreference::Dark,
    }
}

/// A file or folder name as the demo marks code: monospace on a raised chip. In a wrapping row it
/// moves whole onto the next line, and breaks only when longer than a line.
pub fn code(ui: &mut egui::Ui, text: &str) {
    let margin = egui::vec2(5.0, 1.0);
    let line = ui.max_rect().width() - 2.0 * margin.x;
    let text = egui::WidgetText::from(egui::RichText::new(text).monospace());
    let galley = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        line,
        TextStyle::Monospace,
    );
    // A frame alone is placed before its size is known, so the row cannot move it.
    ui.allocate_ui(galley.size() + 2.0 * margin, |ui| {
        egui::Frame::new()
            .fill(palette(ui).raised)
            .corner_radius(4)
            .inner_margin(margin)
            .show(ui, |ui| ui.label(galley));
    });
}

/// The demo's text button: accent, medium weight, no frame.
pub fn text_button(ui: &mut egui::Ui, text: &str) -> bool {
    let text = medium(text).color(palette(ui).accent);
    ui.add(egui::Button::new(text).frame(false)).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// The colour of every glyph vertex in painted "Hello", searched through nested shapes.
    fn glyph_colours(shape: &egui::Shape, out: &mut Vec<Color32>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| glyph_colours(s, out)),
            egui::Shape::Text(text) if text.galley.text() == "Hello" => {
                for row in &text.galley.rows {
                    let range = row.visuals.glyph_vertex_range.clone();
                    out.extend(row.visuals.mesh.vertices[range].iter().map(|v| v.color));
                }
            }
            _ => {}
        }
    }

    /// The track's accent bars, as painted with the OS's reduced motion `reduce`d or not.
    fn track_bars(reduce: bool) -> (egui::Rect, Vec<(egui::Rect, Color32)>) {
        let mut harness = Harness::builder()
            .with_theme(Theme::Light)
            .with_size([400.0, 100.0])
            .with_context_setup(move |ctx| {
                install(ctx);
                set_reduce_motion(ctx, reduce);
            })
            .build_ui(track);
        harness.step();
        let mut track_rect = egui::Rect::NOTHING;
        let mut bars = Vec::new();
        for clipped in &harness.output().shapes {
            if let egui::Shape::Rect(r) = &clipped.shape {
                if r.fill == LIGHT.active {
                    track_rect = r.rect;
                } else if r.fill == LIGHT.accent || r.fill == LIGHT.accent.gamma_multiply(0.35) {
                    bars.push((r.rect, r.fill));
                }
            }
        }
        (track_rect, bars)
    }

    /// When egui changes its fonts, change their licences in `FONT_LICENCES` in
    /// `crates/bundle/src/main.rs` too: each must ship with the app.
    #[test]
    fn eguis_own_fonts_are_the_ones_whose_licences_ship() {
        let fonts = FontDefinitions::default().font_data;
        let names: Vec<_> = fonts.keys().collect();
        assert_eq!(names, ["Hack", "Ubuntu-Light", "egui-icons"]);
    }

    #[test]
    fn a_pill_is_20_tall_and_fully_rounded_in_12px_medium_type() {
        let mut harness = Harness::builder()
            .with_theme(Theme::Light)
            .with_size([400.0, 100.0])
            .with_context_setup(install)
            .build_ui(|ui| pill(ui, Pill::Ok, "Ready"));
        harness.step();
        let mut background = None;
        let mut font = None;
        for clipped in &harness.output().shapes {
            match &clipped.shape {
                egui::Shape::Rect(r) if r.fill == hex(0xdcfae5) => background = Some(r.clone()),
                egui::Shape::Text(t) => {
                    font = Some(t.galley.job.sections[0].format.font_id.clone())
                }
                _ => {}
            }
        }
        let background = background.expect("the pill's pale green");
        assert_eq!(background.rect.height(), 20.0);
        assert_eq!(background.corner_radius, CornerRadius::same(10));
        assert_eq!(
            font,
            Some(FontId::new(12.0, FontFamily::Name("medium".into())))
        );
    }

    #[test]
    fn with_reduced_motion_the_track_is_a_still_faint_full_bar() {
        let (track_rect, bars) = track_bars(true);
        assert_eq!(bars, [(track_rect, LIGHT.accent.gamma_multiply(0.35))]);
    }

    #[test]
    fn without_reduced_motion_the_track_slides_a_bar_28_percent_wide() {
        let (track_rect, bars) = track_bars(false);
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].1, LIGHT.accent);
        assert_eq!(bars[0].0.width(), track_rect.width() * 0.28);
    }

    #[test]
    fn selected_text_in_every_shared_field_is_drawn_in_ink_in_both_appearances() {
        type Field = fn(&mut egui::Ui, egui::TextEdit<'_>) -> egui::Response;
        let fields: [(&str, Field); 3] = [
            ("input", input),
            ("small_input", small_input),
            ("pathline", |ui, edit| pathline(ui, edit, "Browse", true).0),
        ];
        for (theme, colours_of) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
            for (name, field) in fields {
                let mut harness = Harness::builder()
                    .with_theme(theme)
                    .with_context_setup(install)
                    .build_ui_state(
                        |ui, text: &mut String| {
                            let label = ui.label("Address");
                            field(ui, egui::TextEdit::singleline(text)).labelled_by(label.id);
                        },
                        "Hello".to_owned(),
                    );
                harness.run();
                harness.get_by_label("Address").focus();
                harness.run();
                harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
                harness.run();

                let mut colours = Vec::new();
                for clipped in &harness.output().shapes {
                    glyph_colours(&clipped.shape, &mut colours);
                }
                assert!(!colours.is_empty(), "{name} in {theme:?} painted no text");
                for colour in colours {
                    assert_eq!(colour, colours_of.text, "{name} in {theme:?}");
                }
            }
        }
    }
}
