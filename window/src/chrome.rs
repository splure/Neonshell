//! Everything around the terminal: the tab row and the settings panel.

use std::fmt::Debug;
use std::hash::Hash;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    Align2, Color32, CursorIcon, Id, Painter, Pos2, Rect, Response, RichText, Role, ScrollArea, Sense,
    Stroke, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use crate::session::Session;
use crate::settings::{Discord, Settings};
use crate::theme;

pub enum Action {
    Select(usize),
    Close(usize),
    New,
    ToggleSettings,
}

/// Clickable without taking keyboard focus, which would steal Tab and Space from the shell.
fn button(ui: &Ui, rect: Rect, id: impl Hash + Debug, label: &str) -> Response {
    let response = ui.interact(rect, Id::unique(id), Sense::CLICK).on_hover_cursor(CursorIcon::Default);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    response
}

fn icon_button(ui: &Ui, rect: Rect, id: &str, tip: &str, active: bool) -> (Response, Color32) {
    let response = button(ui, rect, id, tip);
    let colors = theme::current();
    if response.hovered() || active {
        ui.painter().rect_filled(rect, theme::RADIUS, colors.raised);
    }
    let color = if active {
        colors.accent
    } else if response.hovered() {
        colors.foreground
    } else {
        theme::dim(colors.foreground)
    };
    (response.on_hover_text(tip), color)
}

pub fn tab_row(ui: &Ui, row: Rect, tabs: &[Session], active: usize, settings: bool) -> Option<Action> {
    let colors = theme::current();
    let painter = ui.painter();
    let mut action = None;
    let row = row.shrink2(vec2(theme::GAP, (theme::TAB_ROW - theme::TAB_HEIGHT) / 2.0));
    let square = Vec2::splat(theme::TAB_HEIGHT);

    let settings_rect = Rect::from_min_size(pos2(row.max.x - square.x, row.min.y), square);
    let room = settings_rect.min.x - row.min.x - square.x - 2.0 * theme::GAP;
    let width = (room / tabs.len().max(1) as f32).min(theme::TAB_WIDTH);

    for (i, tab) in tabs.iter().enumerate() {
        let min = pos2(row.min.x + i as f32 * width, row.min.y);
        let rect = Rect::from_min_size(min, vec2((width - theme::GAP / 2.0).max(1.0), row.height()));
        let response = button(ui, rect, ("tab", i), &tab.title);
        let hovered = ui.rect_contains_pointer(rect);
        if i == active || hovered {
            painter.rect_filled(rect, theme::RADIUS, colors.raised);
        }

        let mut text_right = rect.max.x - theme::GAP;
        // Narrow tabs would be all close button, so only the active one keeps it.
        if (hovered || i == active) && (i == active || width > 64.0) && width > 32.0 {
            let center = pos2(rect.max.x - theme::GAP - 6.0, rect.center().y);
            let close = Rect::from_center_size(center, Vec2::splat(20.0));
            text_right = close.min.x;
            let response = button(ui, close, ("close", i), "Close tab");
            let color =
                if response.hovered() { colors.foreground } else { theme::dim(colors.foreground) };
            cross(painter, center, color);
            if response.clicked() {
                action = Some(Action::Close(i));
            }
        }

        let color = if i == active { colors.foreground } else { theme::dim(colors.foreground) };
        let left = rect.min.x + theme::GAP;
        elided(painter, pos2(left, rect.center().y), text_right - left, tab.label(), color);

        if response.middle_clicked() {
            action = Some(Action::Close(i));
        } else if response.is_pointer_button_down_on() && i != active && action.is_none() {
            action = Some(Action::Select(i));
        }
        response.on_hover_text(&tab.title);
    }

    let new = Rect::from_min_size(pos2(row.min.x + tabs.len() as f32 * width, row.min.y), square);
    let (response, color) = icon_button(ui, new, "new", "New tab (Ctrl+Shift+T)", false);
    let stroke = Stroke::new(1.2, color);
    painter.hline(new.center().x - 5.0..=new.center().x + 5.0, new.center().y, stroke);
    painter.vline(new.center().x, new.center().y - 5.0..=new.center().y + 5.0, stroke);
    if response.clicked() {
        action = Some(Action::New);
    }

    let (response, color) =
        icon_button(ui, settings_rect, "settings", "Settings (Ctrl+,)", settings);
    sliders(painter, settings_rect.center(), color);
    if response.clicked() {
        action = Some(Action::ToggleSettings);
    }
    action
}

fn cross(painter: &Painter, at: Pos2, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    painter.line_segment([at - Vec2::splat(3.5), at + Vec2::splat(3.5)], stroke);
    painter.line_segment([at + vec2(-3.5, 3.5), at + vec2(3.5, -3.5)], stroke);
}

fn sliders(painter: &Painter, at: Pos2, color: Color32) {
    for (y, knob) in [(-3.5, 2.5), (3.5, -2.5)] {
        painter.hline(at.x - 6.0..=at.x + 6.0, at.y + y, Stroke::new(1.2, color));
        painter.circle_filled(at + vec2(knob, y), 2.5, color);
    }
}

fn elided(painter: &Painter, left_center: Pos2, width: f32, text: &str, color: Color32) {
    let mut job = LayoutJob::simple_singleline(text.into(), theme::ui_font(), color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    let galley = painter.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(left_center, galley.size());
    painter.galley(rect.min, galley, color);
}

/// Where the settings panel sits: over the right side of the terminal.
pub fn panel_rect(area: Rect) -> Rect {
    let width = theme::PANEL_WIDTH.min(area.width() - 2.0 * theme::GAP);
    let min = pos2(area.max.x - theme::GAP - width, area.min.y);
    Rect::from_min_max(min, area.max - vec2(theme::GAP, theme::GAP))
}

pub fn settings_panel(
    ui: &mut Ui,
    rect: Rect,
    settings: &mut Settings,
    discord_status: &str,
    error: Option<&str>,
) {
    ui.painter().rect_filled(rect, theme::RADIUS, theme::current().raised);
    ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(theme::PADDING)), |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            heading(ui, "Theme");
            let themes: Vec<_> = theme::PALETTES.iter().map(|p| p.name).enumerate().collect();
            choices(ui, &mut settings.theme, &themes);

            heading(ui, "Text size");
            ui.horizontal(|ui| {
                if ui.button("-").clicked() {
                    settings.change_text_size(-1);
                }
                ui.label(format!("{:>2}", settings.text_size));
                if ui.button("+").clicked() {
                    settings.change_text_size(1);
                }
            });

            heading(ui, "Cursor");
            choices(ui, &mut settings.cursor, &Settings::CURSORS);
            heading(ui, "Lines to scroll back");
            choices(ui, &mut settings.scrollback, &Settings::SCROLLBACKS);
            heading(ui, "New tabs open in");
            choices(ui, &mut settings.keep_folder, &Settings::FOLDERS);
            heading(ui, "Show in Discord");
            choices(ui, &mut settings.discord, &Settings::DISCORD);
            if settings.discord != Discord::Off {
                ui.label(RichText::new(discord_status).color(theme::dim(theme::current().foreground)));
            }

            if let Some(error) = error {
                ui.add_space(theme::PADDING);
                ui.label(RichText::new(error).color(theme::current().ansi[1]));
            }
        });
    });
}

fn heading(ui: &mut Ui, text: &str) {
    if ui.min_rect().height() > 1.0 {
        ui.add_space(theme::PADDING);
    }
    ui.label(RichText::new(text).color(theme::dim(theme::current().foreground)));
}

fn choices<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) {
    ui.horizontal_wrapped(|ui| {
        for (option, name) in options {
            ui.selectable_value(value, *option, *name);
        }
    });
}
