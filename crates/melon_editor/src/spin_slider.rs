//! Number field of the Inspector (Godot's `EditorSpinSlider`): drag to scrub,
//! click to type an expression, optional slider line, integer arrows.
//!
//! One drag gesture must stay one undo step, so a scrub keeps egui's drag id
//! set (`History::track` waits for it) and typing is a real `TextEdit`
//! (`track` waits for its focus).

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::{Id, Key, Modifiers, PointerButton, Response, Sense, Stroke, TextFormat, Ui, vec2};

use crate::theme;

/// Scrub speed multiplier while Shift is held.
const SHIFT_FACTOR: f64 = 0.1;
/// Width of the integer arrow column.
const ARROWS: f32 = 14.0;

pub struct SpinSlider<'a> {
    value: &'a mut f64,
    min: f64,
    max: f64,
    speed: f64,
    decimals: usize,
    suffix: &'a str,
    integer: bool,
}

/// Kept in egui memory per widget id.
#[derive(Clone, Default)]
struct State {
    /// Value when the current scrub began.
    start: Option<f64>,
    /// Scrub distance so far, in value units.
    accum: f64,
    /// Esc or right click ended the scrub: ignore the rest of the drag.
    cancelled: bool,
    /// The text being typed.
    typing: Option<String>,
    /// Ask the TextEdit for focus on the next frame.
    focus: bool,
}

/// Forget every scrub and typed text, and drop focus and drag (the Inspector
/// shows another entity now).
pub fn drop_edits(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_by_type::<State>());
    ctx.stop_dragging();
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

impl<'a> SpinSlider<'a> {
    pub fn new(value: &'a mut f64) -> Self {
        Self {
            value,
            min: f64::NEG_INFINITY,
            max: f64::INFINITY,
            speed: 0.01,
            decimals: 3,
            suffix: "",
            integer: false,
        }
    }

    pub fn range(mut self, min: f64, max: f64) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = speed;
        self
    }

    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    pub fn suffix(mut self, suffix: &'a str) -> Self {
        self.suffix = suffix;
        self
    }

    pub fn integer(mut self, integer: bool) -> Self {
        self.integer = integer;
        self
    }

    /// Draw the field; `changed()` is true on any committed or live change.
    pub fn show(self, ui: &mut Ui, id: Id) -> Response {
        let Self {
            value,
            min,
            max,
            speed,
            decimals,
            suffix,
            integer,
        } = self;
        // An inverted or NaN range is no range; drawing never edits the value.
        let (min, max) = if min <= max {
            (min, max)
        } else {
            (f64::NEG_INFINITY, f64::INFINITY)
        };
        let decimals = if integer { 0 } else { decimals };
        let step = if integer { 1.0 } else { speed };
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), theme::sizes::INPUT_HEIGHT));
        let mut response = ui.interact(rect, id, Sense::click_and_drag());
        let mut state: State = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let mut changed = false;
        let mut set = |value: &mut f64, v: f64| {
            let v = limit(v, min, max, integer);
            if v != *value && !v.is_nan() {
                *value = v;
                changed = true;
            }
        };
        // Scrub. Esc makes egui drop the drag itself, so a scrub that was on
        // last frame and is gone now with Esc down is a cancel too.
        if let Some(start) = state.start
            && !state.cancelled
            && ui.input_mut(|i| {
                i.pointer.button_pressed(PointerButton::Secondary)
                    || i.consume_key(Modifiers::NONE, Key::Escape)
            })
        {
            state.cancelled = true;
            ui.ctx().stop_dragging();
            set(value, start);
        }
        if response.drag_started() {
            state.start = Some(*value);
            state.accum = 0.0;
            state.cancelled = false;
        }
        if response.dragged()
            && !state.cancelled
            && let Some(start) = state.start
        {
            // The first frame counts the whole dead zone.
            let dx = if response.drag_started() {
                ui.input(
                    |i| match (i.pointer.interact_pos(), i.pointer.press_origin()) {
                        (Some(now), Some(origin)) => now.x - origin.x,
                        _ => 0.0,
                    },
                )
            } else {
                response.drag_delta().x
            };
            let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.ctrl));
            let factor = if shift { SHIFT_FACTOR } else { 1.0 };
            state.accum += f64::from(dx) * speed * factor;
            let v = start + state.accum;
            set(value, if ctrl { v.round() } else { v });
        }
        if !response.dragged() {
            state.start = None;
            state.cancelled = false;
        }

        // Typing starts on the click; focus is requested a frame later,
        // since the click's own release would take it from a new TextEdit.
        let edit_id = id.with("edit");
        let mut fresh = false;
        if response.clicked() && state.typing.is_none() {
            state.typing = Some(format_number(*value, decimals));
            state.focus = true;
            fresh = true;
        } else if state.focus {
            state.focus = false;
            ui.memory_mut(|m| m.request_focus(edit_id));
            fresh = true;
        }

        if let Some(mut text) = state.typing.take() {
            let (esc, up, down) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::Escape),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                )
            });
            if esc {
                ui.memory_mut(|m| m.surrender_focus(edit_id));
            } else {
                let mut reselect = fresh;
                if (up || down)
                    && let Some(v) = eval_expr(&text)
                {
                    set(value, v + if up { step } else { -step });
                    text = format_number(*value, decimals);
                    reselect = true;
                }
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                let mut output = egui::TextEdit::singleline(&mut text)
                    .id(edit_id)
                    .desired_width(rect.width())
                    .horizontal_align(egui::Align::Center)
                    .show(&mut child);
                if reselect {
                    let end = CCursor::new(text.chars().count());
                    output
                        .state
                        .cursor
                        .set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
                    output.state.store(ui.ctx(), edit_id);
                }
                if !fresh && !output.response.has_focus() {
                    if let Some(v) = eval_expr(&text) {
                        set(value, v);
                    }
                } else {
                    state.typing = Some(text);
                }
            }
        } else {
            paint(ui, &response, rect, *value, min, max, decimals, suffix);
        }

        if integer && state.typing.is_none() {
            let half = vec2(ARROWS, rect.height() / 2.0);
            let up = egui::Rect::from_min_size(rect.right_top() - vec2(ARROWS, 0.0), half);
            let down = up.translate(vec2(0.0, half.y));
            for (rect, sign, name) in [(up, 1.0, "up"), (down, -1.0, "down")] {
                let arrow = ui.interact(rect, id.with(name), Sense::click());
                let c = rect.center();
                let h = 2.0 * sign as f32;
                let color = if arrow.hovered() {
                    theme::colors::TEXT
                } else {
                    theme::colors::TEXT_MUTED
                };
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![c + vec2(0.0, -h), c + vec2(3.0, h), c + vec2(-3.0, h)],
                    color,
                    Stroke::NONE,
                ));
                if arrow.clicked() {
                    set(value, *value + sign);
                }
            }
        }

        ui.data_mut(|d| d.insert_temp(id, state));
        if changed {
            response.mark_changed();
        }
        response
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &Ui,
    response: &Response,
    rect: egui::Rect,
    value: f64,
    min: f64,
    max: f64,
    decimals: usize,
    suffix: &str,
) {
    let visuals = ui.style().interact(response);
    ui.painter()
        .rect_filled(rect, visuals.corner_radius, visuals.bg_fill);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = LayoutJob::default();
    job.append(
        &format_number(value, decimals),
        0.0,
        TextFormat::simple(font.clone(), theme::colors::TEXT),
    );
    if !suffix.is_empty() {
        job.append(
            suffix,
            2.0,
            TextFormat::simple(font, theme::colors::TEXT_MUTED),
        );
    }
    let galley = ui.painter().layout_job(job);
    let pos = rect.center() - galley.size() / 2.0 - vec2(0.0, 1.0);
    ui.painter().galley(pos, galley, theme::colors::TEXT);
    if shows_slider(min, max) {
        let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0) as f32;
        let y = rect.bottom() - 3.0;
        let (left, right) = (rect.left() + 4.0, rect.right() - 4.0);
        let knob = left + (right - left) * fraction;
        let painter = ui.painter();
        painter.line_segment(
            [egui::pos2(left, y), egui::pos2(right, y)],
            Stroke::new(2.0, theme::colors::BORDER_STRONG),
        );
        painter.line_segment(
            [egui::pos2(left, y), egui::pos2(knob, y)],
            Stroke::new(2.0, theme::colors::ACCENT),
        );
        painter.circle_filled(egui::pos2(knob, y), 3.0, theme::colors::ACCENT_HOVER);
    }
}

/// `v` clamped to the range (and to `i32` for integers, rounded).
fn limit(v: f64, min: f64, max: f64, integer: bool) -> f64 {
    if integer {
        v.round()
            .clamp(min.max(f64::from(i32::MIN)), max.min(f64::from(i32::MAX)))
    } else {
        v.clamp(min, max)
    }
}

/// The number with at most `decimals` decimals, trailing zeros trimmed.
fn format_number(v: f64, decimals: usize) -> String {
    let text = format!("{v:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// A slider line is drawn only for a finite range.
pub fn shows_slider(min: f64, max: f64) -> bool {
    min.is_finite() && max.is_finite() && min < max
}

/// Evaluate `+ - * /`, parentheses, unary minus and decimals (`.` or `,`).
/// `None` for invalid text or a non-finite result.
pub fn eval_expr(text: &str) -> Option<f64> {
    let chars: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == ',' { '.' } else { c })
        .collect();
    let mut at = 0;
    let v = sum(&chars, &mut at)?;
    (at == chars.len() && v.is_finite()).then_some(v)
}

fn sum(s: &[char], at: &mut usize) -> Option<f64> {
    let mut v = product(s, at)?;
    while let Some(&c) = s.get(*at) {
        if c != '+' && c != '-' {
            break;
        }
        *at += 1;
        let rhs = product(s, at)?;
        v = if c == '+' { v + rhs } else { v - rhs };
    }
    Some(v)
}

fn product(s: &[char], at: &mut usize) -> Option<f64> {
    let mut v = unary(s, at)?;
    while let Some(&c) = s.get(*at) {
        if c != '*' && c != '/' {
            break;
        }
        *at += 1;
        let rhs = unary(s, at)?;
        v = if c == '*' { v * rhs } else { v / rhs };
    }
    Some(v)
}

fn unary(s: &[char], at: &mut usize) -> Option<f64> {
    match s.get(*at)? {
        '-' => {
            *at += 1;
            unary(s, at).map(|v| -v)
        }
        '+' => {
            *at += 1;
            unary(s, at)
        }
        '(' => {
            *at += 1;
            let v = sum(s, at)?;
            (s.get(*at) == Some(&')')).then(|| *at += 1)?;
            Some(v)
        }
        _ => {
            let start = *at;
            while s.get(*at).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                *at += 1;
            }
            s[start..*at].iter().collect::<String>().parse().ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        ctx: egui::Context,
        time: f64,
        value: f64,
        min: f64,
        max: f64,
        speed: f64,
        integer: bool,
    }

    fn id() -> Id {
        Id::new("spin")
    }

    impl Harness {
        fn new(value: f64) -> Self {
            let mut h = Self {
                ctx: egui::Context::default(),
                time: 0.0,
                value,
                min: f64::NEG_INFINITY,
                max: f64::INFINITY,
                speed: 0.1,
                integer: false,
            };
            h.frame(vec![], Modifiers::NONE);
            h
        }

        /// One frame; true when the widget reported a change.
        fn frame(&mut self, events: Vec<egui::Event>, modifiers: Modifiers) -> bool {
            self.time += 0.05;
            let input = egui::RawInput {
                time: Some(self.time),
                events,
                modifiers,
                ..Default::default()
            };
            let mut changed = false;
            let _ = self.ctx.run_ui(input, |ui| {
                let slider = SpinSlider::new(&mut self.value)
                    .range(self.min, self.max)
                    .speed(self.speed)
                    .integer(self.integer);
                changed = slider.show(ui, id()).changed();
            });
            changed
        }

        fn center(&self, id: Id) -> egui::Pos2 {
            self.ctx.read_response(id).expect("drawn").rect.center()
        }

        fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
            egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }
        }

        /// Press at the centre and move right by `dx` in 5 steps; the button stays down.
        fn scrub(&mut self, dx: f32, modifiers: Modifiers) -> egui::Pos2 {
            let start = self.center(id());
            self.frame(vec![egui::Event::PointerMoved(start)], modifiers);
            self.frame(vec![Self::button(start, true)], modifiers);
            let mut pos = start;
            for _ in 0..5 {
                pos.x += dx / 5.0;
                self.frame(vec![egui::Event::PointerMoved(pos)], modifiers);
            }
            pos
        }

        fn release(&mut self, pos: egui::Pos2) {
            self.frame(vec![Self::button(pos, false)], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
        }

        fn key(key: Key) -> egui::Event {
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }
        }

        /// Click the field, then type `text` over the selection and press Enter.
        fn type_text(&mut self, text: &str) {
            let pos = self.center(id());
            self.frame(vec![egui::Event::PointerMoved(pos)], Modifiers::NONE);
            self.frame(vec![Self::button(pos, true)], Modifiers::NONE);
            self.frame(vec![Self::button(pos, false)], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
            self.frame(vec![egui::Event::Text(text.to_string())], Modifiers::NONE);
            self.frame(vec![Self::key(Key::Enter)], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
        }
    }

    #[test]
    fn scrub_moves_value_by_speed() {
        let mut h = Harness::new(1.0);
        let end = h.scrub(40.0, Modifiers::NONE);
        assert!((h.value - 5.0).abs() < 1e-6, "{}", h.value);
        h.release(end);
        assert!((h.value - 5.0).abs() < 1e-6, "release changes nothing");
    }

    #[test]
    fn shift_scrub_is_ten_times_finer() {
        let mut h = Harness::new(1.0);
        h.scrub(40.0, Modifiers::SHIFT);
        assert!((h.value - 1.4).abs() < 1e-6, "{}", h.value);
    }

    #[test]
    fn ctrl_scrub_rounds() {
        let mut h = Harness::new(1.0);
        h.scrub(33.0, Modifiers::CTRL);
        assert_eq!(h.value, 4.0, "1 + 3.3 rounded");
    }

    #[test]
    fn escape_during_drag_restores_start_value() {
        let mut h = Harness::new(1.0);
        let pos = h.scrub(40.0, Modifiers::NONE);
        assert!(h.value > 4.0);
        let changed = h.frame(vec![Harness::key(Key::Escape)], Modifiers::NONE);
        assert!(changed, "the restore is a change the caller must apply");
        assert_eq!(h.value, 1.0);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.ctx.dragged_id().is_none(), "the drag is over");
        // The rest of the drag does nothing.
        h.frame(
            vec![egui::Event::PointerMoved(pos + vec2(30.0, 0.0))],
            Modifiers::NONE,
        );
        assert_eq!(h.value, 1.0);
        h.release(pos);
        assert_eq!(h.value, 1.0);
        assert!(h.ctx.dragged_id().is_none());
    }

    #[test]
    fn right_click_during_drag_cancels_and_ends_the_drag() {
        let mut h = Harness::new(1.0);
        let pos = h.scrub(40.0, Modifiers::NONE);
        let right = egui::Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        };
        assert!(h.frame(vec![right], Modifiers::NONE));
        assert_eq!(h.value, 1.0);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.ctx.dragged_id().is_none(), "the drag is over");
        h.frame(
            vec![egui::Event::PointerMoved(pos + vec2(30.0, 0.0))],
            Modifiers::NONE,
        );
        assert_eq!(h.value, 1.0);
    }

    #[test]
    fn drag_sets_egui_dragged_id() {
        let mut h = Harness::new(1.0);
        let pos = h.scrub(40.0, Modifiers::NONE);
        assert_eq!(h.ctx.dragged_id(), Some(id()));
        h.release(pos);
        assert_eq!(h.ctx.dragged_id(), None);
    }

    #[test]
    fn click_types_expression() {
        let mut h = Harness::new(1.0);
        h.type_text("2*3+1");
        assert_eq!(h.value, 7.0);
    }

    #[test]
    fn invalid_or_non_finite_text_keeps_value() {
        for text in ["abc", "1/0", "nan", "inf", ""] {
            let mut h = Harness::new(3.0);
            h.type_text(text);
            assert_eq!(h.value, 3.0, "{text:?}");
        }
    }

    #[test]
    fn up_down_while_typing_steps() {
        let mut h = Harness::new(1.0);
        h.speed = 0.5;
        let pos = h.center(id());
        h.frame(vec![egui::Event::PointerMoved(pos)], Modifiers::NONE);
        h.frame(vec![Harness::button(pos, true)], Modifiers::NONE);
        h.frame(vec![Harness::button(pos, false)], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.frame(vec![Harness::key(Key::ArrowUp)], Modifiers::NONE));
        assert_eq!(h.value, 1.5);
        h.frame(vec![Harness::key(Key::ArrowDown)], Modifiers::NONE);
        h.frame(vec![Harness::key(Key::ArrowDown)], Modifiers::NONE);
        assert_eq!(h.value, 0.5);
    }

    #[test]
    fn escape_while_typing_cancels() {
        let mut h = Harness::new(3.0);
        let pos = h.center(id());
        h.frame(vec![egui::Event::PointerMoved(pos)], Modifiers::NONE);
        h.frame(vec![Harness::button(pos, true)], Modifiers::NONE);
        h.frame(vec![Harness::button(pos, false)], Modifiers::NONE);
        h.frame(vec![egui::Event::Text("9".into())], Modifiers::NONE);
        h.frame(vec![Harness::key(Key::Escape)], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.value, 3.0);
    }

    #[test]
    fn int_arrows_step_one_and_clamp_at_i32_max() {
        let mut h = Harness::new(5.0);
        h.integer = true;
        h.frame(vec![], Modifiers::NONE);
        let click = |h: &mut Harness, name: &str| {
            let pos = h.center(id().with(name));
            h.frame(vec![egui::Event::PointerMoved(pos)], Modifiers::NONE);
            h.frame(vec![Harness::button(pos, true)], Modifiers::NONE);
            h.frame(vec![Harness::button(pos, false)], Modifiers::NONE);
        };
        click(&mut h, "up");
        assert_eq!(h.value, 6.0);
        click(&mut h, "down");
        click(&mut h, "down");
        assert_eq!(h.value, 4.0);
        h.value = f64::from(i32::MAX);
        click(&mut h, "up");
        assert_eq!(h.value, f64::from(i32::MAX));
        h.min = 0.0;
        h.value = 0.0;
        click(&mut h, "down");
        assert_eq!(h.value, 0.0);
    }

    #[test]
    fn value_clamped_to_range() {
        let mut h = Harness::new(1.0);
        h.min = 0.0;
        h.max = 2.0;
        h.scrub(100.0, Modifiers::NONE);
        assert_eq!(h.value, 2.0);
        let mut h = Harness::new(1.0);
        h.max = 2.0;
        h.type_text("50");
        assert_eq!(h.value, 2.0);
    }

    #[test]
    fn slider_only_with_finite_range() {
        assert!(shows_slider(0.0, 1.0));
        assert!(!shows_slider(f64::NEG_INFINITY, 1.0));
        assert!(!shows_slider(1.0, 1.0));
    }

    #[test]
    fn eval_expr_cases() {
        assert_eq!(eval_expr("-(2+3)*2"), Some(-10.0));
        assert_eq!(eval_expr("1,5+1"), Some(2.5));
        assert_eq!(eval_expr("2*3+1"), Some(7.0));
        assert_eq!(eval_expr("2+"), None);
        assert_eq!(eval_expr("(1"), None);
        assert_eq!(eval_expr("1/0"), None);
    }

    #[test]
    fn numbers_trim_trailing_zeros() {
        assert_eq!(format_number(2.0, 3), "2");
        assert_eq!(format_number(0.25, 3), "0.25");
        assert_eq!(format_number(-0.0004, 3), "-0");
    }

    #[test]
    fn hostile_text_keeps_value() {
        let long = "9".repeat(400);
        for text in [
            "1e400",
            "5-",
            "5--",
            "((",
            ")",
            "1/(1-1)",
            "0*inf",
            long.as_str(),
        ] {
            let mut h = Harness::new(3.0);
            h.type_text(text);
            assert!(h.value.is_finite(), "{text:?} -> {}", h.value);
            assert!(
                h.value == 3.0 || eval_expr(text).is_some(),
                "{text:?} -> {}",
                h.value
            );
        }
        let mut h = Harness::new(3.0);
        h.type_text("--5");
        assert!(h.value.is_finite());
    }

    #[test]
    fn integer_scrub_at_bounds_clamps_without_panic() {
        // u32 field: min 0 .. max u32::MAX
        let mut h = Harness::new(0.0);
        h.integer = true;
        h.min = 0.0;
        h.max = f64::from(u32::MAX);
        h.speed = 1.0;
        h.scrub(-40.0, Modifiers::NONE);
        assert_eq!(h.value, 0.0);
        let mut h = Harness::new(f64::from(i32::MAX));
        h.integer = true;
        h.speed = 1.0;
        h.scrub(400.0, Modifiers::NONE);
        assert_eq!(h.value, f64::from(i32::MAX));
    }

    #[test]
    fn nan_stored_is_left_alone_and_does_not_panic() {
        let mut h = Harness::new(f64::NAN);
        h.min = 0.0;
        h.max = 1.0;
        assert!(!h.frame(vec![], Modifiers::NONE));
        assert!(h.value.is_nan());
    }

    #[test]
    fn inverted_range_does_not_panic() {
        let mut h = Harness::new(0.0);
        h.min = 5.0;
        h.max = 1.0;
        h.frame(vec![], Modifiers::NONE);
    }

    #[test]
    fn drawing_does_not_clamp_a_stored_value() {
        let mut h = Harness::new(5.0);
        h.min = 0.0;
        h.max = 1.0;
        assert!(!h.frame(vec![], Modifiers::NONE));
        assert_eq!(h.value, 5.0);
    }
}
