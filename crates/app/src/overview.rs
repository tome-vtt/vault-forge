//! The profile view's Overview tab: one status line each for the game data, the books, the vault
//! and the last run, each with its action. A profile never converted shows its first three as
//! numbered steps that tick off. What it shows comes from the Engine's events.
use std::time::Duration;

use eframe::egui;
use vault_forge_engine::{DataState, LastRun, Profile, Rules};

use crate::app::thousands;
use crate::game_data::{date, size};
use crate::{last_run, theme};

/// A section of the Settings tab an action opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    GameData,
    Books,
    Vault,
}

/// What the person pressed on the Overview.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Settings(Section),
    CheckForUpdate,
    Update,
    CancelDownload,
    LookForVault,
    OpenInObsidian,
    LastRun,
}

/// The profile's status, as the Engine last reported it.
pub struct Status<'a> {
    pub profile: &'a Profile,
    pub data: Option<&'a DataState>,
    /// The last game data check could not reach the server.
    pub check_failed: bool,
    pub vault_missing: bool,
    pub run: Option<&'a LastRun>,
    /// The step this profile's running conversion is on, and the time so far.
    pub converting: Option<(&'a str, Duration)>,
}

/// What a status line shows in its middle.
type Value = Box<dyn FnOnce(&mut egui::Ui)>;

/// One status line: its value, then its actions left to right.
type Line = (Value, Vec<(String, Action)>);

/// A line's name, its step number and whether that step is done (none once converted), and the
/// line itself.
type Row = (&'static str, Option<(usize, bool)>, Line);

pub fn show(ui: &mut egui::Ui, status: &Status) -> Option<Action> {
    let p = theme::palette(ui);
    let converted = status.run.is_some();
    let narrow = ui.ctx().content_rect().width() <= theme::NARROW;
    let data_done = status.data.is_some_and(DataState::can_convert);
    let books = status.profile.book_count();
    // A profile never converted shows its parts as numbered steps that tick off.
    let step = |n: usize, done: bool| (!converted).then_some((n, done));
    let rows: [Row; 4] = [
        (
            "Game data",
            step(1, data_done),
            game_data(status, converted),
        ),
        ("Books", step(2, books > 0), books_line(status)),
        (
            "Vault",
            step(3, !status.vault_missing),
            vault(status, converted),
        ),
        ("Last run", None, run_line(status)),
    ];
    let mut action = None;
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, (label, step, (value, actions))) in rows.into_iter().enumerate() {
                if i > 0 {
                    let y = ui.cursor().top();
                    let rule = egui::Stroke::new(1.0, p.rule);
                    ui.painter().hline(ui.max_rect().x_range(), y, rule);
                }
                let pressed = row(ui, label, narrow, |ui| key(ui, step, label), value, actions);
                action = action.or(pressed);
            }
        });
    if status.converting.is_none() {
        ui.add_space(16.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            shield(ui);
            ui.weak(
                "Converting works in a separate folder. Your vault changes only when it succeeds.",
            );
        });
    }
    action
}

/// The demo's grid row: the key 180 wide, the value filling the middle and the actions at the
/// right, 24 apart and centred on the row; a narrow window puts the value on a line of its own.
fn row(
    ui: &mut egui::Ui,
    salt: &str,
    narrow: bool,
    key: impl FnOnce(&mut egui::Ui),
    value: Box<dyn FnOnce(&mut egui::Ui)>,
    actions: Vec<(String, Action)>,
) -> Option<Action> {
    let mut pressed = None;
    let mut buttons = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        // Right to left: the last action is added first.
        for (label, action) in actions.iter().rev() {
            if ui.button(label.as_str()).clicked() {
                pressed = Some(*action);
            }
        }
    };
    let values = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        value(ui);
    };
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let right = egui::Layout::right_to_left(egui::Align::Center);
            if narrow {
                ui.horizontal(|ui| {
                    key(ui);
                    ui.with_layout(right, &mut buttons);
                });
                ui.add_space(4.0);
                ui.vertical(values);
                return;
            }
            // The row's height from the last frame, so the key and actions centre on it.
            let id = ui.scope_id().with(("status_row", salt));
            let height = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
            let size = egui::vec2(ui.available_width(), height);
            let centred = egui::Layout::left_to_right(egui::Align::Center);
            let shown = ui.allocate_ui_with_layout(size, centred, |ui| {
                ui.spacing_mut().item_spacing.x = 24.0;
                ui.allocate_ui_with_layout(egui::vec2(180.0, height), centred, |ui| {
                    ui.set_width(180.0);
                    key(ui);
                });
                ui.with_layout(right, |ui| {
                    buttons(ui);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), values);
                });
            });
            let used = shown.response.rect.height();
            if (used - height).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(id, used));
                ui.ctx().request_discard("status row measured");
            }
        });
    pressed
}

/// The line's name, after its step number or tick when the profile was never converted. Screen
/// readers hear whether the step is done.
fn key(ui: &mut egui::Ui, step: Option<(usize, bool)>, label: &str) {
    ui.spacing_mut().item_spacing.x = 10.0;
    let Some((n, done)) = step else {
        ui.label(theme::medium(label));
        return;
    };
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
    let painter = ui.painter();
    if done {
        painter.circle_filled(rect.center(), 11.0, p.accent);
        // The demo's 12px tick, centred.
        let at = |x: f32, y: f32| rect.center() + egui::vec2(x - 6.0, y - 6.0);
        let tick = vec![at(2.5, 6.2), at(4.8, 8.5), at(9.5, 3.6)];
        painter.add(egui::Shape::line(tick, egui::Stroke::new(1.8, p.surface)));
    } else {
        painter.circle_stroke(rect.center(), 10.25, egui::Stroke::new(1.5, p.control));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            n.to_string(),
            egui::FontId::new(12.0, egui::FontFamily::Name("medium".into())),
            p.muted,
        );
    }
    let name = ui.label(theme::medium(label));
    let heard = format!("{label}, {}", if done { "done" } else { "to do" });
    name.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &heard));
}

/// A line of a pill and figures beside it, wrapping as one.
fn pill_line(ui: &mut egui::Ui, pill: Option<(theme::Pill, &str)>, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some((kind, label)) = pill {
            theme::pill(ui, kind, label);
        }
        if !text.is_empty() {
            ui.label(text);
        }
    });
}

/// The line's muted 13px note, its marked parts in monospace.
fn note(ui: &mut egui::Ui, parts: &[(&str, bool)]) {
    let mut job = egui::text::LayoutJob::default();
    let muted = ui.visuals().weak_text_color();
    for (text, mono) in parts {
        let text = egui::RichText::new(*text).color(muted).size(13.0);
        let text = if *mono { text.monospace() } else { text };
        text.append_to(
            &mut job,
            ui.style(),
            egui::FontSelection::Default,
            egui::Align::Center,
        );
    }
    ui.add(egui::Label::new(job).wrap());
}

fn kind(rules: Rules) -> &'static str {
    match rules {
        Rules::Dnd5e => "5eTools",
        Rules::Pf2e => "Pf2eTools",
    }
}

fn game_data(status: &Status, converted: bool) -> Line {
    // Before the first conversion, the step's button opens its section of Settings.
    let or_settings = |action| match converted {
        true => action,
        false => Action::Settings(Section::GameData),
    };
    let kind = kind(status.profile.rules);
    let (value, actions): (Value, _) = match status.data.cloned() {
        Some(DataState::Ready { books, .. }) if status.check_failed => (
            Box::new(move |ui| {
                let count = format!("{} books and adventures", books.len());
                pill_line(ui, Some((theme::Pill::Warn, "Couldn't check")), &count);
                note(
                    ui,
                    &[(
                        "No internet connection. The data you already have still works, so \
                         you can convert.",
                        false,
                    )],
                );
            }),
            vec![("Try again", Action::CheckForUpdate)],
        ),
        Some(DataState::Ready {
            books,
            downloaded,
            newer,
            ..
        }) => {
            let (pill, label, action) = match newer {
                true => ((theme::Pill::Warn, "Newer data"), "Update", Action::Update),
                false => (
                    (theme::Pill::Ok, "Up to date"),
                    "Check for update",
                    Action::CheckForUpdate,
                ),
            };
            (
                Box::new(move |ui| {
                    let count = format!("{} books and adventures", books.len());
                    pill_line(ui, Some(pill), &count);
                    let when = format!("Downloaded {}, checked today", date(downloaded));
                    note(ui, &[(&when, false)]);
                }),
                vec![(label, or_settings(action))],
            )
        }
        Some(
            state @ (DataState::Downloading { .. } | DataState::Unpacking | DataState::Stopping),
        ) => (
            Box::new(move |ui| {
                let so_far = match state {
                    DataState::Downloading { bytes, elapsed } => {
                        let secs = elapsed.as_secs();
                        format!("{} so far, {} m {} s", size(bytes), secs / 60, secs % 60)
                    }
                    _ => "Unpacking".into(),
                };
                pill_line(ui, Some((theme::Pill::Neutral, "Downloading")), &so_far);
                ui.add_space(6.0);
                theme::track(ui);
            }),
            vec![("Cancel", Action::CancelDownload)],
        ),
        Some(DataState::NotGameData) => (
            Box::new(move |ui| {
                let text = format!("That download isn't {kind} data.");
                pill_line(ui, Some((theme::Pill::Bad, "Not game data")), &text);
                note(
                    ui,
                    &[("Check the address you pasted and download again.", false)],
                );
            }),
            vec![("Fix address", Action::Settings(Section::GameData))],
        ),
        Some(DataState::Missing { .. }) => (
            Box::new(move |ui| {
                pill_line(ui, Some((theme::Pill::Neutral, "Not downloaded")), "");
                note(
                    ui,
                    &[("Paste the address and download it under Settings.", false)],
                );
            }),
            vec![("Download", Action::Settings(Section::GameData))],
        ),
        None => (
            Box::new(|_| {}),
            vec![("Check for update", or_settings(Action::CheckForUpdate))],
        ),
    };
    let actions = actions
        .into_iter()
        .map(|(l, a)| (l.to_owned(), a))
        .collect();
    (value, actions)
}

fn books_line(status: &Status) -> Line {
    let profile = status.profile;
    let n = profile.book_count();
    let action = |label: &str| vec![(label.to_owned(), Action::Settings(Section::Books))];
    if n == 0 {
        let value = |ui: &mut egui::Ui| {
            pill_line(ui, None, "No books chosen yet");
            note(ui, &[("Tick the books and adventures you own.", false)]);
        };
        return (Box::new(value), action("Choose books"));
    }
    let list = match status.data {
        Some(DataState::Ready { books, .. }) => books.as_slice(),
        _ => &[],
    };
    let sources = &profile.config.sources;
    let names: Vec<String> = sources
        .book
        .iter()
        .chain(&sources.adventure)
        .take(3)
        .map(|code| match list.iter().find(|b| b.code == *code) {
            Some(b) if b.year.is_empty() => b.name.clone(),
            Some(b) => format!("{} ({})", b.name, b.year),
            None => code.clone(),
        })
        .collect();
    let more = match n > 3 {
        true => format!(", and {} more", n - 3),
        false => String::new(),
    };
    let chosen = format!("{n} book{} chosen", if n == 1 { "" } else { "s" });
    let named = format!("{}{more}", names.join(", "));
    let value = move |ui: &mut egui::Ui| {
        pill_line(ui, None, &chosen);
        note(ui, &[(&named, false)]);
    };
    (Box::new(value), action("Change books"))
}

fn vault(status: &Status, converted: bool) -> Line {
    let profile = status.profile;
    let path = profile.vault.display().to_string();
    let name = profile
        .vault
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    let settings = Action::Settings(Section::Vault);
    if status.vault_missing {
        let value = move |ui: &mut egui::Ui| {
            pill_line(ui, Some((theme::Pill::Bad, "Can't find it")), &name);
            note(
                ui,
                &[
                    ("The folder ", false),
                    (&path, true),
                    (
                        " isn't there. If it's on a drive that's unplugged, plug it in and look \
                         again.",
                        false,
                    ),
                ],
            );
        };
        let actions = vec![
            ("Look again".to_owned(), Action::LookForVault),
            ("Choose vault".to_owned(), settings),
        ];
        return (Box::new(value), actions);
    }
    let folder = |f: &str| f.trim_end_matches('/').to_owned();
    let paths = &profile.config.paths;
    let (compendium, rules) = (folder(&paths.compendium), folder(&paths.rules));
    let value = move |ui: &mut egui::Ui| {
        pill_line(ui, None, &name);
        note(
            ui,
            &[
                ("Notes go into ", false),
                (&compendium, true),
                (" and ", false),
                (&rules, true),
                (". Nothing else in the vault is touched.", false),
            ],
        );
    };
    let action = match converted {
        true => ("Open in Obsidian", Action::OpenInObsidian),
        false => ("Change vault", settings),
    };
    (Box::new(value), vec![(action.0.to_owned(), action.1)])
}

fn run_line(status: &Status) -> Line {
    let details = |label: &str| vec![(label.to_owned(), Action::LastRun)];
    if let Some((step, elapsed)) = status.converting {
        let secs = elapsed.as_secs();
        let now = format!("{step} · {} m {} s", secs / 60, secs % 60);
        let value = move |ui: &mut egui::Ui| {
            pill_line(ui, Some((theme::Pill::Neutral, "Converting")), &now);
            ui.add_space(6.0);
            theme::track(ui);
            note(
                ui,
                &[(
                    "Working in a separate folder. Your vault changes only when this finishes.",
                    false,
                )],
            );
        };
        return (Box::new(value), details("See progress"));
    }
    let Some(run) = status.run.cloned() else {
        let value = |ui: &mut egui::Ui| {
            pill_line(ui, Some((theme::Pill::Neutral, "Not converted yet")), "");
            note(
                ui,
                &[("Press Convert when the steps above are done.", false)],
            );
        };
        return (Box::new(value), Vec::new());
    };
    let when = last_run::date_time(run.started);
    if !run.converted {
        let value = move |ui: &mut egui::Ui| {
            pill_line(ui, Some((theme::Pill::Bad, "Failed")), &when);
            note(ui, &[(&run.message, false)]);
        };
        return (Box::new(value), details("See what happened"));
    }
    let warnings = run.warnings.len();
    let written = format!(
        "{} notes written, {warnings} warning{}",
        thousands(run.notes()),
        if warnings == 1 { "" } else { "s" }
    );
    let value = move |ui: &mut egui::Ui| {
        pill_line(ui, Some((theme::Pill::Ok, "Converted")), &when);
        note(ui, &[(&written, false)]);
    };
    (Box::new(value), details("See details"))
}

/// The demo's 16px accent shield with a tick, before the promise line.
fn shield(ui: &mut egui::Ui) {
    let accent = theme::palette(ui).accent;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    let at = |x: f32, y: f32| rect.min + egui::vec2(x, y);
    let stroke = egui::Stroke::new(1.5, accent);
    // The demo's curves, as straight runs: at 16px they look the same.
    let outline = [
        (8.0, 1.8),
        (13.0, 3.7),
        (13.0, 7.7),
        (12.0, 10.8),
        (8.0, 14.2),
        (4.0, 10.8),
        (3.0, 7.7),
        (3.0, 3.7),
    ];
    let painter = ui.painter();
    painter.add(egui::Shape::closed_line(
        outline.map(|(x, y)| at(x, y)).to_vec(),
        stroke,
    ));
    let tick = vec![at(5.8, 8.0), at(7.4, 9.6), at(10.3, 6.6)];
    painter.add(egui::Shape::line(tick, stroke));
}
