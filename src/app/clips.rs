//! The Clips tab: a grid of big thumbnails with search, sort, merge and delete.

use super::record::clip_title;
use super::*;
use crate::theme::Kind;

const TILE_MIN_W: f32 = 250.0;
const GAP: f32 = 22.0;

#[derive(Default)]
struct TileActions {
    open: bool,
    play: bool,
    toggle: bool,
    show: bool,
    delete: bool,
    copy: bool,
    rename: bool,
}

impl ClipApp {
    pub(super) fn ui_clips(&mut self, ui: &mut egui::Ui) {
        let today = chrono::Local::now().date_naive();
        if self.clips_labels_day != Some(today) {
            self.clips_labels_day = Some(today);
            for c in &mut self.clips {
                c.labels();
            }
        }
        let n_rec = self.clips.iter().filter(|c| !c.edited).count();
        let n_ed = self.clips.len() - n_rec;
        let view = self.clips_edited_view;
        let sel: Vec<PathBuf> = self.clips.iter().filter(|c| c.selected && c.edited == view).map(|c| c.path.clone()).collect();

        // ---- toolbar
        let mut merge = false;
        let mut delete = false;
        let mut open_other = false;
        ui.horizontal(|ui| {
            let mut v = self.clips_edited_view;
            if theme::segmented(ui, &mut v, &[(false, format!("Recordings · {n_rec}")), (true, format!("Edited · {n_ed}"))]) {
                self.clips_edited_view = v;
                for c in &mut self.clips {
                    c.selected = false; // selections belong to the sub-tab they were made in
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let compact = ui.available_width() < 760.0;
                ui.menu_button(RichText::new(icon::LIST).size(16.0), |ui| {
                    if ui.button(format!("{}  Refresh", icon::REFRESH)).clicked() {
                        self.refresh_clips();
                        ui.close();
                    }
                    if ui.button(format!("{}  Open clips folder", icon::FOLDER)).clicked() {
                        let _ = std::fs::create_dir_all(&self.cfg.output_dir);
                        open_path(&self.cfg.output_dir);
                        ui.close();
                    }
                    if ui.button(format!("{}  Open a video file…", icon::OPEN)).clicked() {
                        open_other = true;
                        ui.close();
                    }
                })
                .response
                .on_hover_text("More");
                let del_label = if compact {
                    String::new()
                } else if sel.is_empty() {
                    "Delete".to_string()
                } else {
                    format!("Delete {}", sel.len())
                };
                if theme::button(ui, Some(icon::TRASH), &del_label, Kind::Dark, !sel.is_empty())
                    .on_hover_text("Move the selected clips to the Recycle Bin")
                    .on_disabled_hover_text("Select clips first: click the circle on a clip, or Ctrl+click it.")
                    .clicked()
                {
                    delete = true;
                }
                if theme::button(ui, Some(icon::MERGE), if compact { "" } else { "Merge" }, Kind::Dark, sel.len() >= 2)
                    .on_hover_text("Open the selected clips one after another in the editor")
                    .on_disabled_hover_text("Select two or more clips to merge them.")
                    .clicked()
                {
                    merge = true;
                }
                let sort_label = match self.clip_sort {
                    SortBy::Newest => "Newest",
                    SortBy::Oldest => "Oldest",
                    SortBy::Largest => "Largest",
                };
                if theme::button(ui, Some(icon::SORT), if compact { "" } else { sort_label }, Kind::Dark, true)
                    .on_hover_text(format!("Sorted by: {sort_label}. Click to change."))
                    .clicked()
                {
                    self.clip_sort = match self.clip_sort {
                        SortBy::Newest => SortBy::Oldest,
                        SortBy::Oldest => SortBy::Largest,
                        SortBy::Largest => SortBy::Newest,
                    };
                }
                let sw = if compact { 150.0 } else { 210.0 };
                ui.allocate_ui_with_layout(egui::vec2(sw, 36.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    egui::Frame::new()
                        .fill(theme::SURFACE)
                        .stroke(egui::Stroke::new(1.0, theme::BORDER2))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(10, 3))
                        .show(ui, |ui| {
                            ui.set_width(sw - 22.0);
                            ui.label(RichText::new(icon::SEARCH).color(theme::MUTED));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.clip_search)
                                    .hint_text("Search clips")
                                    .frame(egui::Frame::NONE)
                                    .desired_width(sw - 70.0)
                                    .align(egui::Align2::LEFT_CENTER)
                                    .min_size(egui::vec2(0.0, 28.0)),
                            );
                            if !self.clip_search.is_empty()
                                && ui
                                    .add(egui::Label::new(RichText::new(icon::X).color(theme::MUTED)).sense(egui::Sense::click()))
                                    .clicked()
                            {
                                self.clip_search.clear();
                            }
                        });
                });
            });
        });
        ui.add_space(10.0);

        // ---- which clips, in what order
        let q = self.clip_search.trim().to_lowercase();
        let mut idx: Vec<usize> = (0..self.clips.len())
            .filter(|&i| self.clips[i].edited == view)
            .filter(|&i| q.is_empty() || self.clips[i].search.contains(&q))
            .collect();
        match self.clip_sort {
            SortBy::Newest => idx.sort_by(|&a, &b| self.clips[b].modified.cmp(&self.clips[a].modified)),
            SortBy::Oldest => idx.sort_by(|&a, &b| self.clips[a].modified.cmp(&self.clips[b].modified)),
            SortBy::Largest => idx.sort_by(|&a, &b| self.clips[b].size.cmp(&self.clips[a].size)),
        }

        let mut actions: Vec<(usize, TileActions)> = Vec::new();
        if idx.is_empty() {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 260.0), egui::Sense::hover());
            let line = if !q.is_empty() {
                "No clips match your search."
            } else if view {
                "Nothing yet. Clips you export from the editor show up here."
            } else {
                "No recordings yet. Start the replay buffer on the Record tab."
            };
            theme::empty_state(ui, rect, icon::FILM, line);
        } else {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let avail = ui.available_width() - 14.0; // leave room for the scroll bar
                let cols = (((avail + GAP) / (TILE_MIN_W + GAP)).floor() as usize).max(1);
                let w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;
                let any_selected = !sel.is_empty();
                // group by day unless sorted by size
                let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
                for i in idx {
                    let label = if self.clip_sort == SortBy::Largest { "" } else { self.clips[i].day.as_str() };
                    match groups.last_mut() {
                        Some((l, v)) if *l == label => v.push(i),
                        _ => groups.push((label, vec![i])),
                    }
                }
                let row_h = w * 9.0 / 16.0 + 52.0; // a tile's height (see clip_tile)
                ui.add_space(4.0);
                for (label, items) in groups {
                    if !label.is_empty() {
                        ui.label(RichText::new(label).size(13.0).color(theme::MUTED));
                        ui.add_space(2.0);
                    }
                    for row in items.chunks(cols) {
                        // Rows scrolled out of view only take up their space: no layout, text
                        // or thumbnail work for clips nobody can see.
                        let row_rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), row_h));
                        if !ui.is_rect_visible(row_rect) {
                            ui.add_space(row_h + ui.spacing().item_spacing.y);
                            ui.add_space(GAP - 8.0);
                            continue;
                        }
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = GAP;
                            for &i in row {
                                let a = clip_tile(ui, &self.thumbs, &self.clips[i], w, any_selected);
                                actions.push((i, a));
                            }
                        });
                        ui.add_space(GAP - 8.0);
                    }
                    ui.add_space(6.0);
                }
            });
        }

        let mut open: Option<PathBuf> = None;
        for (i, a) in actions {
            let p = self.clips[i].path.clone();
            if a.toggle {
                self.clips[i].selected = !self.clips[i].selected;
            }
            if a.open {
                open = Some(p.clone());
            }
            if a.play {
                open_path(&p);
            }
            if a.show {
                reveal_path(&p);
            }
            if a.delete {
                self.pending_delete = Some(vec![p.clone()]);
            }
            if a.copy {
                // right-clicking a selected clip copies the whole selection
                let sel: Vec<PathBuf> = self.clips.iter().filter(|c| c.selected && c.edited == view).map(|c| c.path.clone()).collect();
                let paths = if self.clips[i].selected && sel.len() > 1 { sel } else { vec![p.clone()] };
                self.copy_clips(&paths);
            }
            if a.rename {
                self.start_rename(&p);
            }
        }
        if let Some(p) = open {
            self.open_in_editor(&[p], false);
        }
        // Ctrl+C copies the selected clips
        if !sel.is_empty()
            && self.renaming.is_none()
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
        {
            self.copy_clips(&sel);
        }
        if merge {
            // oldest first feels natural for merging
            let mut m: Vec<&ClipEntry> = self.clips.iter().filter(|c| c.selected && c.edited == view).collect();
            m.sort_by_key(|c| c.modified);
            let files: Vec<PathBuf> = m.into_iter().map(|c| c.path.clone()).collect();
            self.open_in_editor(&files, false);
        }
        if delete {
            self.pending_delete = Some(sel);
        }
        if open_other && let Some(files) = rfd::FileDialog::new().add_filter("Video", &["mp4", "mkv", "mov", "webm", "ts"]).pick_files() {
            self.open_in_editor(&files, false);
        }
    }

    /// "Delete these clips?" dialog. Clips go to the Recycle Bin so a mistake can be undone.
    pub(super) fn ui_delete_confirm(&mut self, ui: &mut egui::Ui) {
        let Some(paths) = self.pending_delete.clone() else { return };
        let total: u64 = self.clips.iter().filter(|c| paths.contains(&c.path)).map(|c| c.size).sum();
        let mut choice: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::unique("delete_confirm")).show(ui.ctx(), |ui| {
            ui.set_max_width(440.0);
            let what = if paths.len() == 1 { "this clip".to_string() } else { format!("these {} clips", paths.len()) };
            ui.label(RichText::new(format!("Delete {what}?")).font(theme::display(20.0)).color(theme::TEXT));
            ui.add_space(4.0);
            for p in paths.iter().take(8) {
                ui.label(RichText::new(format!("•  {}", clip_title(p))).color(theme::SUBTLE));
            }
            if paths.len() > 8 {
                ui.label(RichText::new(format!("…and {} more", paths.len() - 8)).color(theme::MUTED));
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("{} will be moved to the Recycle Bin, so you can restore it from there.", fmt_size(total)))
                    .color(theme::MUTED),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if theme::button(ui, Some(icon::TRASH), "Move to Recycle Bin", Kind::Red, true).clicked() {
                    choice = Some(true);
                }
                if theme::button(ui, None, "Cancel", Kind::Grey, true).clicked() {
                    choice = Some(false);
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => {
                self.pending_delete = None;
                match trash::delete_all(&paths) {
                    Ok(()) => {
                        for p in &paths {
                            self.thumbs.forget(p);
                        }
                        // Don't leave the editor pointing at files that are gone.
                        if self.ed.tl.sources.iter().any(|s| paths.contains(&s.file)) {
                            self.ed.tl = Timeline::default();
                            self.ed.playing = false;
                            self.ed.audio = None;
                            self.ed.video = None;
                            self.ed.mark_in = None;
                            self.ed.mark_out = None;
                        }
                        if self.last_saved.as_ref().is_some_and(|p| paths.contains(p)) {
                            self.last_saved = None;
                        }
                        let n = paths.len();
                        self.msg(
                            format!("Moved {n} clip{} ({}) to the Recycle Bin.", if n == 1 { "" } else { "s" }, fmt_size(total)),
                            false,
                        );
                    }
                    Err(e) => self.msg(format!("Couldn't delete: {e}. Is the clip open in another program?"), true),
                }
                self.refresh_clips();
            }
            Some(false) => self.pending_delete = None,
            None => {}
        }
    }
}

/// "Today", "Yesterday" or e.g. "Mon, Dec 12".
pub(super) fn day_label(t: SystemTime) -> String {
    let d: chrono::DateTime<chrono::Local> = t.into();
    let today = chrono::Local::now().date_naive();
    let day = d.date_naive();
    if day == today {
        "Today".into()
    } else if Some(day) == today.pred_opt() {
        "Yesterday".into()
    } else {
        day.format("%a, %b %-d").to_string()
    }
}

/// One clip in the grid. Click opens it in the editor (or toggles selection while selecting).
fn clip_tile(ui: &mut egui::Ui, thumbs: &crate::thumbs::Thumbs, c: &ClipEntry, w: f32, selecting: bool) -> TileActions {
    let mut a = TileActions::default();
    let th = w * 9.0 / 16.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, th + 52.0), egui::Sense::click());
    let img = egui::Rect::from_min_size(rect.min, egui::vec2(w, th));
    let id = ui.scope_id().with(&c.path);
    let thumb = thumbs.get(ui.ctx(), &c.path);
    let hovered = resp.hovered() || ui.rect_contains_pointer(img);

    // picture
    match &thumb {
        Some((tex, _)) => {
            egui::Image::new((tex.id(), img.size())).corner_radius(12.0).paint_at(ui, img);
        }
        None => {
            ui.painter().rect_filled(img, 12.0, theme::RAISED);
            ui.painter().text(img.center(), egui::Align2::CENTER_CENTER, icon::FILM, theme::regular(28.0), theme::MUTED);
        }
    }
    if let Some((_, d)) = &thumb {
        theme::overlay_badge(
            ui,
            img.right_bottom() + egui::vec2(-8.0, -8.0),
            egui::Align2::RIGHT_BOTTOM,
            &fmt_duration(*d),
            theme::semibold(12.0),
            theme::TEXT,
        );
    }

    // hover: dim + Edit / Play
    let mut on_button = false;
    if hovered {
        ui.painter().rect_filled(img, 12.0, theme::scrim(0.42));
        let edit_r = egui::Rect::from_center_size(img.center() - egui::vec2(26.0, 0.0), egui::vec2(84.0, 38.0));
        let play_r = egui::Rect::from_center_size(img.center() + egui::vec2(44.0, 0.0), egui::vec2(38.0, 38.0));
        let er = ui.interact(edit_r, id.with("edit"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let pr = ui
            .interact(play_r, id.with("play"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Play in your video player");
        ui.painter().rect_filled(edit_r, 10.0, if er.hovered() { Color32::WHITE } else { theme::TEXT });
        ui.painter().text(
            edit_r.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}  Edit", icon::SCISSORS),
            theme::semibold(14.0),
            theme::BG,
        );
        ui.painter().rect_filled(play_r, 10.0, if pr.hovered() { theme::BG } else { theme::scrim(0.85) });
        ui.painter().text(play_r.center(), egui::Align2::CENTER_CENTER, icon::PLAY, theme::icon_fill(16.0), theme::TEXT);
        on_button = er.hovered() || pr.hovered();
        a.open |= er.clicked();
        a.play |= pr.clicked();
    }

    // selection circle (top-left) while hovering, selecting, or selected
    if hovered || selecting || c.selected {
        let cr = egui::Rect::from_center_size(img.left_top() + egui::vec2(20.0, 20.0), egui::vec2(24.0, 24.0));
        let r = ui
            .interact(cr.expand(4.0), id.with("sel"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if c.selected { "Deselect" } else { "Select" });
        on_button |= r.hovered();
        if c.selected {
            ui.painter().circle_filled(cr.center(), 12.0, theme::RED);
            ui.painter().text(cr.center(), egui::Align2::CENTER_CENTER, icon::CHECK, theme::semibold(14.0), Color32::WHITE);
        } else {
            ui.painter().circle_filled(cr.center(), 12.0, theme::scrim(0.7));
            ui.painter().circle_stroke(cr.center(), 11.0, egui::Stroke::new(1.5, if r.hovered() { Color32::WHITE } else { theme::SUBTLE }));
        }
        a.toggle |= r.clicked();
    }
    if c.edited {
        theme::overlay_badge(
            ui,
            img.right_top() + egui::vec2(-8.0, 8.0),
            egui::Align2::RIGHT_TOP,
            "EDITED",
            theme::semibold(11.0),
            theme::BLUE,
        );
    }
    if c.selected {
        ui.painter().rect_stroke(img.expand(3.0), 15.0, egui::Stroke::new(2.0, theme::RED), egui::StrokeKind::Outside);
    }

    // Twitch-style: clip name, then game · when (size on the right)
    let ty = img.bottom() + 10.0;
    let elide = |text: String, font: egui::FontId, color: Color32, width: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.painter().layout_job(job)
    };
    let size_g = ui.painter().layout_no_wrap(fmt_size(c.size), theme::regular(12.0), theme::MUTED);
    let title = elide(c.title.clone(), theme::semibold(15.0), theme::TEXT, w);
    let sub = match super::record::clip_origin(thumbs.tags(&c.path), &c.path) {
        Some(g) => format!("{g} · {}", c.when),
        None => c.when.clone(),
    };
    let sub = elide(sub, theme::regular(12.5), theme::MUTED, w - size_g.size().x - 12.0);
    let th2 = title.size().y;
    ui.painter().galley(egui::pos2(img.left(), ty), title, theme::TEXT);
    ui.painter().galley(egui::pos2(img.left(), ty + th2 + 3.0), sub, theme::MUTED);
    ui.painter().galley(egui::pos2(img.right() - size_g.size().x, ty + th2 + 3.0), size_g, theme::MUTED);

    // clicks on the tile itself
    let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.shift);
    if resp.clicked() && !on_button {
        if selecting || ctrl {
            a.toggle = true;
        } else {
            a.open = true;
        }
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(c.path.file_name().unwrap_or_default().to_string_lossy());
    resp.context_menu(|ui| {
        if ui.button(format!("{}  Edit", icon::SCISSORS)).clicked() {
            a.open = true;
            ui.close();
        }
        if ui.button(format!("{}  Play", icon::PLAY)).clicked() {
            a.play = true;
            ui.close();
        }
        if ui.button(format!("{}  Copy", icon::COPY)).clicked() {
            a.copy = true;
            ui.close();
        }
        if ui.button(format!("{}  Rename…", icon::PENCIL)).clicked() {
            a.rename = true;
            ui.close();
        }
        if ui.button(format!("{}  Show in folder", icon::FOLDER)).clicked() {
            a.show = true;
            ui.close();
        }
        if ui.button(format!("{}  {}", icon::CHECK, if c.selected { "Deselect" } else { "Select" })).clicked() {
            a.toggle = true;
            ui.close();
        }
        ui.separator();
        if ui.button(RichText::new(format!("{}  Delete", icon::TRASH)).color(theme::RED_TEXT)).clicked() {
            a.delete = true;
            ui.close();
        }
    });
    a
}
