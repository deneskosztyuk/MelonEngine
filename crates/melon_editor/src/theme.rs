//! Editor look, ported from the Slint mock-up's `theme.slint` design tokens.

use egui::{Color32, CornerRadius, Stroke, vec2};

/// Colour tokens.
pub mod colors {
    use egui::Color32;

    pub const CHROME: Color32 = Color32::from_rgb(0x11, 0x13, 0x16);
    pub const CHROME_RAISED: Color32 = Color32::from_rgb(0x18, 0x1b, 0x20);
    pub const SURFACE: Color32 = Color32::from_rgb(0x1c, 0x20, 0x26);
    pub const SURFACE_RAISED: Color32 = Color32::from_rgb(0x24, 0x29, 0x32);
    pub const VIEWPORT: Color32 = Color32::from_rgb(0x34, 0x3b, 0x46);
    pub const BORDER: Color32 = Color32::from_rgb(0x30, 0x36, 0x40);
    pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x41, 0x49, 0x56);
    pub const TEXT: Color32 = Color32::from_rgb(0xe1, 0xe5, 0xeb);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x89, 0x91, 0x9d);
    /// Secondary text (paths, versions, times) that keeps 4.5:1 on row fills.
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xa4, 0xab, 0xb6);
    /// Text of a missing or disabled item, between TEXT_MUTED and TEXT_SECONDARY.
    pub const TEXT_DISABLED: Color32 = Color32::from_rgb(0xa0, 0xa6, 0xb0);
    /// Small error text on row fills (ERROR is too dark there).
    pub const ERROR_TEXT: Color32 = Color32::from_rgb(0xf0, 0x80, 0x80);
    /// Hover fill of a list row, lighter than both alternating row fills.
    pub const ROW_HOVER: Color32 = Color32::from_rgb(0x45, 0x4b, 0x54);
    /// Alternating fills of the Project Manager list; ROW_HOVER and TEXT_SECONDARY were tuned against them.
    pub const PROJECT_ROWS: [Color32; 2] = [
        Color32::from_rgb(0x30, 0x34, 0x3a),
        Color32::from_rgb(0x39, 0x3d, 0x43),
    ];
    pub const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x79, 0xcf);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x3e, 0x8b, 0xe2);
    pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x23, 0x47, 0x6f);
    pub const SUCCESS: Color32 = Color32::from_rgb(0x51, 0xb3, 0x7f);
    pub const WARNING: Color32 = Color32::from_rgb(0xd9, 0xa4, 0x41);
    pub const ERROR: Color32 = Color32::from_rgb(0xe0, 0x56, 0x56);
    pub const INFO: Color32 = Color32::from_rgb(0x6c, 0xb2, 0xe6);
    /// Environment (`.env`) tiles in the Content Browser.
    pub const ENVIRONMENT: Color32 = Color32::from_rgb(0x9a, 0xc9, 0x5b);
    /// Axis labels in the inspector (X red, Y green, Z blue).
    /// Collider outlines in the Scene view (green, like Unity and Godot) and trigger outlines.
    pub const COLLIDER: Color32 = Color32::from_rgb(0x33, 0xe6, 0x4d);
    pub const COLLIDER_SENSOR: Color32 = Color32::from_rgb(0x33, 0xc8, 0xe6);
    pub const AXIS_X: Color32 = ERROR;
    pub const AXIS_Y: Color32 = SUCCESS;
    pub const AXIS_Z: Color32 = ACCENT_HOVER;
    /// Inspector category bar (one per component) and its title.
    pub const CATEGORY_FILL: Color32 = Color32::from_rgb(0x2b, 0x30, 0x38);
    pub const CATEGORY_TEXT: Color32 = TEXT;
    /// Inspector sub-section background by nesting depth.
    pub const SECTION_FILLS: [Color32; 3] = [
        Color32::from_rgb(0x22, 0x26, 0x2c),
        Color32::from_rgb(0x28, 0x2d, 0x34),
        Color32::from_rgb(0x2e, 0x33, 0x3b),
    ];
    /// Revert-to-default arrow and the "(N changes)" text.
    pub const REVERT: Color32 = WARNING;
    pub const CHANGE_COUNT: Color32 = TEXT_MUTED;
    /// Quality settings rows, alternating.
    pub const QUALITY_ROWS: [Color32; 2] = [SURFACE, SURFACE_RAISED];
    /// Per-pass colours: the row dot and its cost bar segment.
    pub const PASS_GI: Color32 = Color32::from_rgb(0x7f, 0x77, 0xdd);
    pub const PASS_AO: Color32 = Color32::from_rgb(0x1d, 0x9e, 0x75);
    pub const PASS_SHADOWS: Color32 = Color32::from_rgb(0x88, 0x87, 0x80);
    pub const PASS_AA: Color32 = Color32::from_rgb(0x37, 0x8a, 0xdd);
    pub const PASS_BLOOM: Color32 = Color32::from_rgb(0xef, 0x9f, 0x27);
    pub const PASS_CLOUDS: Color32 = Color32::from_rgb(0xd0, 0x6a, 0x8c);
}

/// Size tokens, in points.
pub mod sizes {
    pub const ABOUT_LOGO: f32 = 96.0;
    pub const MENU_HEIGHT: f32 = 28.0;
    pub const TOOL_BUTTON: egui::Vec2 = egui::vec2(32.0, 26.0);
    pub const TOOLBAR_HEIGHT: f32 = 38.0;
    pub const PANEL_HEADER_HEIGHT: f32 = 30.0;
    pub const STATUS_HEIGHT: f32 = 23.0;
    pub const SPACING: f32 = 6.0;
    pub const RADIUS: u8 = 3;
    pub const INPUT_HEIGHT: f32 = 24.0;
    pub const ROW_HEIGHT: f32 = 26.0;
    /// Inspector property rows: share of the width the label column takes,
    /// and the indent of a nested section.
    pub const LABEL_FRACTION: f32 = 0.4;
    /// Right end of the label column kept for the revert arrow.
    pub const REVERT_SLOT: f32 = 16.0;
    pub const INDENT: f32 = 10.0;
    pub const LEFT_PANE: f32 = 220.0;
    /// Narrowest the Inspector pane may be dragged.
    pub const INSPECTOR_MIN_WIDTH: f32 = 280.0;
    pub const RIGHT_PANE: f32 = 260.0;
    pub const BOTTOM_PANE: f32 = 200.0;
    /// Project manager: window, minimum window, project row height, New Project
    /// dialog width, build log height.
    pub const MANAGER_WINDOW: egui::Vec2 = egui::vec2(960.0, 600.0);
    pub const MANAGER_MIN: egui::Vec2 = egui::vec2(720.0, 440.0);
    pub const MANAGER_ROW: f32 = 56.0;
    pub const DIALOG_NEW: f32 = 520.0;
    pub const BUILD_LOG_HEIGHT: f32 = 260.0;
    pub const SETTINGS_WINDOW: egui::Vec2 = egui::vec2(720.0, 420.0);
    pub const SETTINGS_SECTIONS: f32 = 140.0;
    pub const SETTINGS_NAME: f32 = 140.0;
    /// Quality rows: cost and tag columns, dropdown width, colour dot.
    pub const QUALITY_COST: f32 = 54.0;
    pub const QUALITY_TAG: f32 = 56.0;
    pub const QUALITY_DROPDOWN: f32 = 112.0;
    pub const QUALITY_DOT: f32 = 8.0;
    pub const QUALITY_BAR_HEIGHT: f32 = 10.0;
    /// Content Browser folder tree width (default).
    pub const CONTENT_TREE: f32 = 200.0;
    /// Content Browser tile sizes; below `TILE_LIST_BELOW` the view is a list.
    pub const TILE_MIN: f32 = 32.0;
    pub const TILE_DEFAULT: f32 = 72.0;
    pub const TILE_MAX: f32 = 128.0;
    pub const TILE_LIST_BELOW: f32 = 48.0;
    pub const CONTENT_TREE_MIN: f32 = 120.0;
    /// How long a pinged browser item flashes, and its outline width.
    pub const PING_SECONDS: f64 = 1.0;
    pub const PING_STROKE: f32 = 2.0;
    /// Content Drawer: share of the window height, and its slide-in time.
    pub const DRAWER_HEIGHT_SHARE: f32 = 0.4;
    pub const DRAWER_SLIDE_SECONDS: f32 = 0.15;
    /// Largest share of the Content Browser width the folder tree takes.
    pub const CONTENT_TREE_MAX_SHARE: f32 = 0.5;
    /// Folder tree indent per depth level.
    pub const CONTENT_TREE_INDENT: f32 = 2.0 * SPACING;
    /// Space a folder without sub-folders leaves where the arrow would be.
    pub const CONTENT_TREE_ARROW: f32 = 3.0 * SPACING;
    /// Tile glyph size as a share of the tile width.
    pub const TILE_ICON_SCALE: f32 = 0.5;
    pub const CONTENT_SEARCH: f32 = 160.0;
    /// Height of the name line under a tile.
    pub const TILE_LABEL: f32 = 18.0;
    /// Console: search box width, details strip default height, row text
    /// inset (horizontal) and padding (vertical, split above and below).
    pub const CONSOLE_SEARCH: f32 = 180.0;
    pub const CONSOLE_DETAILS: f32 = 90.0;
    pub const CONSOLE_ROW_INSET: f32 = 4.0;
    pub const CONSOLE_ROW_PAD: f32 = 4.0;
}

/// Apply the editor theme (dark) to every egui style.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        let radius = CornerRadius::same(sizes::RADIUS);
        style.spacing.item_spacing = vec2(sizes::SPACING, sizes::SPACING);
        style.spacing.button_padding = vec2(8.0, 3.0);
        style.spacing.interact_size.y = sizes::INPUT_HEIGHT;

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(colors::TEXT);
        v.weak_text_color = Some(colors::TEXT_MUTED);
        v.panel_fill = colors::SURFACE;
        v.window_fill = colors::SURFACE_RAISED;
        v.window_stroke = Stroke::new(1.0, colors::BORDER_STRONG);
        v.window_corner_radius = radius;
        v.menu_corner_radius = radius;
        v.extreme_bg_color = colors::CHROME;
        v.faint_bg_color = colors::CHROME_RAISED;
        v.code_bg_color = colors::CHROME_RAISED;
        v.hyperlink_color = colors::INFO;
        v.warn_fg_color = colors::WARNING;
        v.error_fg_color = colors::ERROR;
        v.selection.bg_fill = colors::ACCENT_SOFT;
        v.selection.stroke = Stroke::new(1.0, colors::ACCENT);

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = colors::SURFACE;
        w.noninteractive.weak_bg_fill = colors::SURFACE;
        w.noninteractive.bg_stroke = Stroke::new(1.0, colors::BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, colors::TEXT);
        for (state, fill) in [
            (&mut w.inactive, colors::SURFACE_RAISED),
            (&mut w.hovered, colors::BORDER_STRONG),
            (&mut w.active, colors::ACCENT),
            (&mut w.open, colors::SURFACE_RAISED),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.corner_radius = radius;
            state.fg_stroke = Stroke::new(1.0, colors::TEXT);
        }
        w.inactive.bg_stroke = Stroke::NONE;
        w.hovered.bg_stroke = Stroke::new(1.0, colors::ACCENT_HOVER);
        w.active.bg_stroke = Stroke::new(1.0, colors::ACCENT_HOVER);
        w.open.bg_stroke = Stroke::new(1.0, colors::BORDER_STRONG);
    });
}

/// Colour for a log/status level: error, warning, info, success.
pub fn level_color(level: tracing::Level) -> Color32 {
    match level {
        tracing::Level::ERROR => colors::ERROR,
        tracing::Level::WARN => colors::WARNING,
        tracing::Level::INFO => colors::TEXT,
        _ => colors::TEXT_MUTED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_match_theme_slint() {
        assert_eq!(colors::CHROME, egui::Color32::from_rgb(0x11, 0x13, 0x16));
        assert_eq!(colors::ACCENT, egui::Color32::from_rgb(0x2f, 0x79, 0xcf));
        assert_eq!(colors::ERROR, egui::Color32::from_rgb(0xe0, 0x56, 0x56));
        assert_eq!(sizes::MENU_HEIGHT, 28.0);
        assert_eq!(sizes::STATUS_HEIGHT, 23.0);
    }

    #[test]
    fn inspector_tokens() {
        assert_eq!(sizes::LABEL_FRACTION, 0.4);
        assert_eq!(sizes::INDENT, 10.0);
        assert_eq!(sizes::INSPECTOR_MIN_WIDTH, 280.0);
        assert_eq!(colors::SECTION_FILLS.len(), 3);
        assert_eq!(colors::CATEGORY_TEXT, colors::TEXT);
        assert_eq!(colors::REVERT, colors::WARNING);
    }

    #[test]
    fn apply_sets_panel_fill_and_accent() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let style = ctx.global_style();
        assert_eq!(style.visuals.panel_fill, colors::SURFACE);
        assert_eq!(style.visuals.selection.bg_fill, colors::ACCENT_SOFT);
        assert_eq!(style.spacing.item_spacing, egui::vec2(6.0, 6.0));
    }
}
