use crate::theme::AudioTheme as Theme;
use eframe::egui::{
    self, text::CCursor, text::CCursorRange, Align2, FontId, Rect, Sense, Stroke, Ui,
};

#[derive(Clone, Copy, Hash)]
pub enum Parameter {
    Gain,
    Pan,
    Mix,
}

impl Parameter {
    fn label(self) -> &'static str {
        match self {
            Self::Gain => "音量",
            Self::Pan => "声像",
            Self::Mix => "混合",
        }
    }

    fn format(self, value: f32) -> String {
        match self {
            Self::Gain if value == f32::NEG_INFINITY => "−∞ dB".into(),
            Self::Gain => format!("{value:+.2} dB"),
            Self::Pan => match (value * 1000.0).round() / 10.0 {
                0.0 => "C".into(),
                position if position < 0.0 => format!("L {}", -position),
                position => format!("R {position}"),
            },
            Self::Mix => format!("{}%", (value * 1000.0).round() / 10.0),
        }
    }

    fn parse(self, text: &str) -> Option<f32> {
        let normalized = text.trim().to_ascii_lowercase().replace('−', "-");
        let number = |text: &str| text.trim().parse::<f32>().ok();
        match self {
            Self::Gain => {
                let text = normalized.trim_end_matches("db").trim();
                match text {
                    "-inf" | "-infinity" | "-∞" => Some(f32::NEG_INFINITY),
                    text => number(text).filter(|value| (-48.0..=6.0).contains(value)),
                }
            }
            Self::Pan => {
                if normalized == "c" {
                    return Some(0.0);
                }
                let text = normalized.trim_end_matches('%');
                let position = match text.strip_prefix('l').or_else(|| text.strip_prefix('r')) {
                    Some(magnitude) => {
                        let value =
                            number(magnitude).filter(|value| (0.0..=100.0).contains(value))?;
                        if normalized.starts_with('l') {
                            -value
                        } else {
                            value
                        }
                    }
                    None => number(text)?,
                };
                (-100.0..=100.0)
                    .contains(&position)
                    .then_some(position / 100.0)
            }
            Self::Mix => number(normalized.trim_end_matches('%'))
                .filter(|value| (0.0..=100.0).contains(value))
                .map(|value| value / 100.0),
        }
    }

    fn range_label(self) -> &'static str {
        match self {
            Self::Gain => "−48 ～ +6 dB · −∞",
            Self::Pan => "L100 ～ C ～ R100",
            Self::Mix => "0 ～ 100%",
        }
    }
}

#[derive(Clone)]
struct Draft {
    text: String,
    select_all: bool,
    invalid: bool,
}

pub fn show(ui: &mut Ui, rect: Rect, parameter: Parameter, value: &mut f32) -> bool {
    let id = ui.make_persistent_id(("readout", parameter));
    let edit_id = id.with("edit");
    let draft = ui.data(|data| data.get_temp::<Draft>(id));
    let font = FontId::monospace(11.0);
    if let Some(mut draft) = draft.filter(|_| ui.is_enabled() && ui.is_rect_visible(rect)) {
        if draft.select_all {
            ui.memory_mut(|memory| memory.request_focus(edit_id));
            let mut state = egui::TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(draft.text.chars().count()),
            )));
            state.store(ui.ctx(), edit_id);
            draft.select_all = false;
        }
        let mut editor = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(edit_id)
                .max_rect(rect.shrink(1.0))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        Theme::readout_well(ui, rect, true);
        let field = editor.add_sized(
            rect.shrink(1.0).size(),
            egui::TextEdit::singleline(&mut draft.text)
                .id(edit_id)
                .font(font)
                .margin(egui::Margin::symmetric(4.0, 3.0))
                .char_limit(24)
                .return_key(None)
                .frame(false),
        );
        let focused = field.has_focus();
        let (accept, cancel) = if focused {
            ui.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                )
            })
        } else {
            (false, false)
        };
        let mut changed = false;
        let mut close = cancel || !focused;
        if field.changed() {
            draft.invalid = false;
        }
        if accept {
            if let Some(next) = parameter.parse(&draft.text) {
                changed = *value != next;
                *value = next;
                close = true;
            } else {
                draft.invalid = true;
            }
        }
        if close {
            ui.data_mut(|data| data.remove::<Draft>(id));
            if accept || cancel {
                field.surrender_focus();
                ui.data_mut(|data| data.insert_temp(id.with("restore-focus"), true));
            }
            ui.ctx().request_repaint();
        } else {
            if draft.invalid {
                ui.painter()
                    .rect_stroke(rect, 2.0, Stroke::new(1.0_f32, Theme::CLIP_RED));
            }
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
        field.on_hover_text(parameter.range_label());
        return changed;
    }
    if !ui.is_enabled() || !ui.is_rect_visible(rect) {
        ui.data_mut(|data| data.remove::<Draft>(id));
    }
    let text = parameter.format(*value);
    let response = ui.interact(rect, id, Sense::click());
    if ui
        .data_mut(|data| data.remove_temp::<bool>(id.with("restore-focus")))
        .unwrap_or(false)
        && response.enabled()
        && ui.is_rect_visible(rect)
    {
        response.request_focus();
    }
    Theme::readout_well(ui, rect, response.hovered() || response.has_focus());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        &text,
        font,
        Theme::READOUT_INK,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("{} {text}", parameter.label()),
        )
    });
    if response.clicked() || response.secondary_clicked() {
        ui.data_mut(|data| {
            data.insert_temp(
                id,
                Draft {
                    text,
                    select_all: true,
                    invalid: false,
                },
            )
        });
        ui.ctx().request_repaint();
    }
    response
        .on_hover_cursor(egui::CursorIcon::Text)
        .on_hover_text(parameter.range_label());
    false
}
