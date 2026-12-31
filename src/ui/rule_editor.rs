//! The naming rules of a project: the list, and the form for one rule.

use eframe::egui::{
    Align, Align2, Button, CollapsingHeader, DragAndDrop, DragValue, FontId, Grid, Id, Layout,
    Margin, Rect, Response, RichText, Role, Sense, Stroke, TextEdit, Ui, WidgetInfo, pos2, vec2,
};

use super::{
    glass,
    theme::{self, Palette},
    widgets::{checkbox, choice, combo, section_title},
};
use crate::{
    core::naming_engine::{
        CATEGORY, Case, Dictionary, NumberStyle, Replacement, Rule, TakeFrom, Template, WordOrder,
        describe,
    },
    database::models::Category,
};

/// Which part of the template is open in the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selected {
    Rule(usize),
    /// The words that count for every rule.
    Shared,
}

impl Default for Selected {
    fn default() -> Self {
        Self::Rule(0)
    }
}

/// A rule on its way to another place in the list.
struct DraggedRule(usize);

const CASES: [(Case, &str); 4] = [
    (Case::Upper, "UPPERCASE"),
    (Case::Lower, "lowercase"),
    (Case::Title, "Title Case"),
    (Case::Preserve, "As written"),
];
const NUMBERS: [(NumberStyle, &str); 4] = [
    (NumberStyle::Words, "Words: TWENTY THREE"),
    (NumberStyle::Original, "Digits: 23"),
    (NumberStyle::Roman, "Roman: XXIII"),
    (NumberStyle::Drop, "Leave out"),
];
const ORDERS: [(WordOrder, &str); 3] = [
    (WordOrder::WordsThenNumbers, "Words, then numbers"),
    (WordOrder::NumbersThenWords, "Numbers, then words"),
    (WordOrder::AsWritten, "As in the filename"),
];

/// Draws list and form. Returns the rule that the user wants to delete.
pub fn show(
    ui: &mut Ui,
    palette: Palette,
    selected: &mut Selected,
    template: &mut Template,
    categories: &[Category],
) -> Option<usize> {
    if let Selected::Rule(index) = *selected
        && index >= template.rules.len()
    {
        *selected = match template.rules.len() {
            0 => Selected::Shared,
            count => Selected::Rule(count - 1),
        };
    }
    let delete = list(ui, palette, selected, template);
    ui.add_space(10.0);
    match *selected {
        Selected::Shared => {
            section_title(ui, palette, "Words for every rule");
            ui.label(
                RichText::new("A rule's own words win over these.").small().color(palette.muted),
            );
            ui.push_id("shared", |ui| dictionary(ui, palette, &mut template.words));
        }
        Selected::Rule(index) => {
            ui.push_id(("rule", index), |ui| {
                if form(ui, palette, &mut template.rules[index], categories) {
                    let model = template.rules[index].clone();
                    for rule in &mut template.rules {
                        rule.case = model.case;
                        rule.numbers = model.numbers;
                        rule.separator.clone_from(&model.separator);
                        rule.word_separator.clone_from(&model.word_separator);
                    }
                }
            });
        }
    }
    delete
}

fn list(
    ui: &mut Ui,
    palette: Palette,
    selected: &mut Selected,
    template: &mut Template,
) -> Option<usize> {
    let mut delete = None;
    let mut moved = None;
    let mut copied = None;
    ui.horizontal(|ui| {
        section_title(ui, palette, "Rules");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Add rule").clicked() {
                // First, because a new rule is usually an exception.
                template.rules.insert(0, Rule::default());
                *selected = Selected::Rule(0);
            }
        });
    });
    ui.label(
        RichText::new("The first rule that fits a sample names it.").small().color(palette.muted),
    );
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for index in 0..template.rules.len() {
            let hidden = template.rules[..index].iter().find(|r| r.hides(&template.rules[index]));
            let hidden = hidden.map(|rule| rule.name.clone());
            let rule = &mut template.rules[index];
            let is_selected = *selected == Selected::Rule(index);
            let row = rule_row(ui, palette, index, rule, is_selected, hidden.as_deref());
            if row.clicked() || row.drag_started() || row.secondary_clicked() {
                *selected = Selected::Rule(index);
            }
            row.dnd_set_drag_payload(DraggedRule(index));
            if let Some(dragged) = row.dnd_hover_payload::<DraggedRule>()
                && dragged.0 != index
            {
                let below = dragged.0 < index;
                let y = if below { row.rect.bottom() } else { row.rect.top() };
                ui.painter().hline(row.rect.x_range(), y, Stroke::new(2.0, palette.accent));
            }
            if let Some(dropped) = row.dnd_release_payload::<DraggedRule>() {
                moved = Some((dropped.0, index));
            }
            let count = template.rules.len();
            row.context_menu(|ui| {
                if ui.add_enabled(index > 0, Button::new("Move up")).clicked() {
                    moved = Some((index, index - 1));
                    ui.close();
                }
                if ui.add_enabled(index + 1 < count, Button::new("Move down")).clicked() {
                    moved = Some((index, index + 1));
                    ui.close();
                }
                if ui.button("Duplicate").clicked() {
                    copied = Some(index);
                    ui.close();
                }
                if ui.button("Delete…").clicked() {
                    delete = Some(index);
                    ui.close();
                }
            });
        }
        let shared = plain_row(ui, palette, "Words for every rule", *selected == Selected::Shared);
        if shared.clicked() {
            *selected = Selected::Shared;
        }
    });
    if let Selected::Rule(index) = *selected {
        ui.horizontal(|ui| {
            let count = template.rules.len();
            if ui.add_enabled(index > 0, Button::new("Move up")).clicked() {
                moved = Some((index, index - 1));
            }
            if ui.add_enabled(index + 1 < count, Button::new("Move down")).clicked() {
                moved = Some((index, index + 1));
            }
            if ui.button("Delete…").clicked() {
                delete = Some(index);
            }
        });
    }
    if let Some(index) = copied {
        let mut copy = template.rules[index].clone();
        copy.name.push_str(" copy");
        template.rules.insert(index + 1, copy);
        *selected = Selected::Rule(index + 1);
    }
    if let Some((from, to)) = moved {
        let rule = template.rules.remove(from);
        template.rules.insert(to, rule);
        *selected = Selected::Rule(to);
    }
    // While dragging, the pointer shows that something is held.
    if DragAndDrop::has_payload_of_type::<DraggedRule>(ui.ctx()) {
        ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
    }
    delete
}

fn rule_row(
    ui: &mut Ui,
    palette: Palette,
    index: usize,
    rule: &mut Rule,
    selected: bool,
    hidden_by: Option<&str>,
) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let tick = checkbox(ui, &mut rule.enabled, "");
        let label = format!("Use rule {}: {}", index + 1, rule.name);
        tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, rule.enabled, &label));
        let size = vec2(ui.available_width(), 28.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        row_background(ui, palette, rect, &response, selected);
        let color = if rule.enabled { palette.text } else { palette.muted };
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let font = if selected { theme::strong(14.0) } else { FontId::proportional(14.0) };
        let left = pos2(rect.left() + 8.0, rect.center().y);
        let name = painter.text(left, Align2::LEFT_CENTER, &rule.name, font, color);
        let (note, color) = match hidden_by {
            Some(other) if rule.enabled => {
                (format!("never used, “{other}” comes first"), palette.warning)
            }
            _ => (describe(rule), palette.muted),
        };
        painter.text(
            pos2(name.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            &note,
            FontId::proportional(12.0),
            color,
        );
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &rule.name));
        response.on_hover_text(format!("{note}\nDrag to change the order."))
    })
    .inner
}

fn plain_row(ui: &mut Ui, palette: Palette, text: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    row_background(ui, palette, rect, &response, selected);
    let font = if selected { theme::strong(14.0) } else { FontId::proportional(14.0) };
    let left = pos2(rect.left() + 8.0, rect.center().y);
    ui.painter().text(left, Align2::LEFT_CENTER, text, font, palette.text);
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, text));
    response
}

fn row_background(ui: &Ui, palette: Palette, rect: Rect, response: &Response, selected: bool) {
    glass::row(ui.painter(), palette, rect, response, selected);
    if selected {
        glass::marker(ui.painter(), palette, rect);
    }
}

/// Draws the form in 3 progressive-disclosure sections so beatmakers aren't hit
/// with a 15-field wall. Returns whether to give its style to every rule.
fn form(ui: &mut Ui, palette: Palette, rule: &mut Rule, categories: &[Category]) -> bool {
    let mut spread = false;
    // Live rule summary strip at top of the rule inspector.
    let summary = describe(rule);
    if !summary.is_empty() {
        ui.label(RichText::new(summary).small().color(palette.accent));
        ui.add_space(4.0);
    }

    let section_hdr =
        |title: &str| RichText::new(title).font(theme::strong(13.5)).color(palette.text);

    // Section 1: Match & Format (open by default — covers 90% of edits).
    CollapsingHeader::new(section_hdr("Match & Format"))
        .id_salt("rule_match_format")
        .default_open(true)
        .show(ui, |ui| {
            field(ui, palette, "Rule name", "", |ui| text(ui, &mut rule.name, ""));
            let every = "Every category";
            field(ui, palette, "Category", "", |ui| {
                let shown = rule.category.clone().unwrap_or_else(|| every.to_owned());
                let width = ui.available_width();
                combo(ui, "category", "Category", &shown, width, |ui| {
                    choice(ui, &mut rule.category, None, every);
                    let known = categories.iter().any(|c| Some(&c.name) == rule.category.as_ref());
                    for category in categories {
                        let value = Some(category.name.clone());
                        choice(ui, &mut rule.category, value, &category.name);
                    }
                    if let Some(other) = rule.category.clone().filter(|_| !known) {
                        choice(ui, &mut rule.category, Some(other.clone()), &other);
                    }
                })
            });
            let hint = "Used as typed. {category} becomes the category's name.";
            field(ui, palette, "Prefix", hint, |ui| text(ui, &mut rule.prefix, "None"));
            let hint = format!("Added at the end as typed. Spaces and {CATEGORY} work here too.");
            field(ui, palette, "Suffix", &hint, |ui| text(ui, &mut rule.suffix, "None"));
            options(ui, palette, "Letters", &mut rule.case, &CASES);
            options(ui, palette, "Numbers", &mut rule.numbers, &NUMBERS);
        });

    ui.add_space(4.0);
    // Section 2: Separators & Word Limits (collapsed by default).
    CollapsingHeader::new(section_hdr("Separators & Word Limits"))
        .id_salt("rule_separators_limits")
        .default_open(false)
        .show(ui, |ui| {
            word_list(
                ui,
                palette,
                "Only names with",
                "Any name, or for example: open",
                &mut rule.only_with,
            );
            field(ui, palette, "Between prefix and name", "Spaces count.", |ui| {
                text(ui, &mut rule.separator, "Nothing")
            });
            let blank = !rule.word_separator.is_empty() && rule.word_separator.trim().is_empty();
            let label = if blank { "Between words (a space)" } else { "Between words" };
            field(ui, palette, label, "Spaces count.", |ui| {
                text(ui, &mut rule.word_separator, "Nothing")
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Quick:").small().color(palette.muted));
                for (lbl, val) in [("Space", " "), ("-", "-"), ("_", "_")] {
                    if ui.selectable_label(rule.word_separator == val, lbl).clicked() {
                        rule.word_separator = val.to_owned();
                    }
                }
            });
            checkbox(ui, &mut rule.drop_category_words, "Leave out words that repeat the category")
                .on_hover_text("“Clap” in a clap's name, for example.");
            ui.horizontal(|ui| {
                let mut limited = rule.max_words.is_some();
                if checkbox(ui, &mut limited, "Keep at most").changed() {
                    rule.max_words = limited.then_some(1);
                }
                let mut count = rule.max_words.unwrap_or(1);
                let drag = DragValue::new(&mut count).range(0..=20).speed(0.05);
                let drag = ui.add_enabled(limited, drag);
                drag.widget_info(|| WidgetInfo::labeled(Role::SpinButton, limited, "Word limit"));
                if drag.changed() {
                    rule.max_words = Some(count);
                }
                ui.label(if count == 1 { "word" } else { "words" });
            });
            if rule.max_words.is_some() {
                let ends =
                    [(TakeFrom::Start, "Start of the name"), (TakeFrom::End, "End of the name")];
                options(ui, palette, "Take them from the", &mut rule.take_from, &ends);
            }
            options(ui, palette, "Order", &mut rule.order, &ORDERS);
            if ui
                .button("Use this style in every rule")
                .on_hover_text("Copies letters, numbers and both separators to all rules.")
                .clicked()
            {
                spread = true;
            }
        });

    ui.add_space(4.0);
    // Section 3: Word Cleanup (collapsed by default, with live count badge).
    let cleanup_count = rule.words.preserve.len()
        + rule.words.remove.len()
        + rule.words.priority.len()
        + rule.words.replace.len();
    let cleanup_title = if cleanup_count > 0 {
        format!("Word Cleanup ({cleanup_count})")
    } else {
        "Word Cleanup".to_owned()
    };
    CollapsingHeader::new(section_hdr(&cleanup_title))
        .id_salt("rule_word_cleanup")
        .default_open(false)
        .show(ui, |ui| {
            dictionary(ui, palette, &mut rule.words);
        });
    spread
}

/// A small label above a control.
fn field(
    ui: &mut Ui,
    palette: Palette,
    label: &str,
    hint: &str,
    control: impl FnOnce(&mut Ui) -> Response,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let title = ui.label(RichText::new(label).small().color(palette.muted));
        let response = control(ui).labelled_by(title.id);
        if !hint.is_empty() {
            response.on_hover_text(hint);
        }
    });
}

fn text(ui: &mut Ui, value: &mut String, hint: &str) -> Response {
    let edit = TextEdit::singleline(value)
        .hint_text(hint)
        .margin(Margin::symmetric(8, 5))
        .desired_width(f32::INFINITY);
    ui.add(edit)
}

fn options<T: PartialEq + Copy>(
    ui: &mut Ui,
    palette: Palette,
    label: &str,
    current: &mut T,
    all: &[(T, &str)],
) {
    let shown = all.iter().find(|(value, _)| value == current).map_or("", |(_, text)| text);
    field(ui, palette, label, "", |ui| {
        let width = ui.available_width();
        combo(ui, label, label, shown, width, |ui| {
            for (value, text) in all {
                choice(ui, current, *value, text);
            }
        })
    });
}

fn dictionary(ui: &mut Ui, palette: Palette, words: &mut Dictionary) {
    let hint = "Separate with commas";
    word_list(ui, palette, "Always keep, on top of any limit", hint, &mut words.preserve);
    word_list(ui, palette, "Remove", hint, &mut words.remove);
    word_list(ui, palette, "Keep first when words are limited", hint, &mut words.priority);
    ui.label(RichText::new("Replace").small().color(palette.muted));
    let mut removed = None;
    let width = (ui.available_width() - 28.0 - 24.0 - 16.0).max(60.0) / 2.0;
    if !words.replace.is_empty() {
        Grid::new("replace").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
            for (index, entry) in words.replace.iter_mut().enumerate() {
                for (value, hint, name) in
                    [(&mut entry.from, "This", "Replace"), (&mut entry.to, "With this", "With")]
                {
                    let edit = TextEdit::singleline(value)
                        .hint_text(hint)
                        .margin(Margin::symmetric(8, 5))
                        .desired_width(width);
                    let edit = ui.add(edit);
                    let label = format!("{name}, line {}", index + 1);
                    let shown = value.clone();
                    edit.widget_info(|| {
                        let mut info = WidgetInfo::text_edit(true, &shown, &shown, hint);
                        info.label = Some(label.clone());
                        info
                    });
                }
                let remove = ui.button("×").on_hover_text("Remove this line");
                remove.widget_info(|| {
                    let label = format!("Remove line {}", index + 1);
                    WidgetInfo::labeled(Role::Button, true, label)
                });
                if remove.clicked() {
                    removed = Some(index);
                }
                ui.end_row();
            }
        });
    }
    if let Some(index) = removed {
        words.replace.remove(index);
    }
    if ui.button("Add replacement").clicked() {
        words.replace.push(Replacement::default());
    }
}

/// Edits a list as text with commas. What was typed stays as it is until the
/// field is left, so a comma or space at the end does not vanish.
fn word_list(ui: &mut Ui, palette: Palette, label: &str, hint: &str, list: &mut Vec<String>) {
    let id: Id = ui.scope_id().with(label);
    let typed: Option<String> = ui.data(|data| data.get_temp(id));
    let mut value = typed.unwrap_or_else(|| list.join(", "));
    field(ui, palette, label, "", |ui| {
        let edit = text(ui, &mut value, hint);
        if edit.changed() {
            *list = value
                .split(',')
                .map(|word| word.trim().to_owned())
                .filter(|word| !word.is_empty())
                .collect();
        }
        let typing = edit.has_focus();
        ui.data_mut(|data| {
            if typing {
                data.insert_temp(id, value.clone());
            } else {
                data.remove::<String>(id);
            }
        });
        edit
    });
}
