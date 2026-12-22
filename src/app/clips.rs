//! The Clips tab: a grid of big thumbnails with search, sort, join and delete.

use super::record::clip_title;
use super::*;
use crate::theme::Kind;

const TILE_MIN_W: f32 = 250.0;
const GAP: f32 = 22.0;
/// The toolbar, and the bar that takes its place while clips are selected.
const BAR_H: f32 = 44.0;

#[derive(Default)]
struct TileActions {
    open: bool,
    play: bool,
    toggle: bool,
    show: bool,
    delete: bool,
    copy: bool,
    rename: bool,
    hovered: bool,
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
        let mut edit = false;
        let mut copy = false;
        if !sel.is_empty() {
            let clear;
            (clear, edit, copy, delete, merge) = self.selection_bar(ui, &sel);
            if clear {
                for c in &mut self.clips {
                    c.selected = false;
                }
            }
        } else {
            ui.horizontal(|ui| {
                ui.set_min_height(BAR_H);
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
                    let name = |s: SortBy| match s {
                        SortBy::Newest => "Newest",
                        SortBy::Oldest => "Oldest",
                        SortBy::Largest => "Largest",
                    };
                    ui.menu_button(format!("{}  {}", icon::SORT, name(self.clip_sort)), |ui| {
                        for s in [SortBy::Newest, SortBy::Oldest, SortBy::Largest] {
                            if ui.selectable_label(self.clip_sort == s, name(s)).clicked() {
                                self.clip_sort = s;
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text("Sort by");
                    let sw = if compact { 150.0 } else { 210.0 };
                    ui.allocate_ui_with_layout(egui::vec2(sw, 36.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        egui::Frame::new()
                            .fill(theme::surface())
                            .stroke(egui::Stroke::new(1.0, theme::border2()))
                            .corner_radius(10)
                            .inner_margin(egui::Margin::symmetric(10, 3))
                            .show(ui, |ui| {
                                ui.set_width(sw - 22.0);
                                ui.label(RichText::new(icon::SEARCH).color(theme::muted()));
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
                                        .add(egui::Label::new(RichText::new(icon::X).color(theme::muted())).sense(egui::Sense::click()))
                                        .clicked()
                                {
                                    self.clip_search.clear();
                                }
                            });
                    });
                });
            });
        }
        ui.add_space(10.0);

        // ---- filter by game
        let view = self.clips_edited_view;
        let games: Vec<Option<String>> = self
            .clips
            .iter()
            .map(|c| {
                self.thumbs.want_tags(&c.path);
                clip_game(self.thumbs.tags(&c.path), &c.path)
            })
            .collect();
        let shown = self.clips.iter().zip(&games).filter(|(c, _)| c.edited == view).map(|(_, g)| g.as_deref());
        let (counts, other) = count_games(shown);
        let gone = match &self.clip_game {
            GameFilter::All => false,
            GameFilter::Game(g) => !counts.iter().any(|(n, _)| n == g),
            GameFilter::Other => other == 0,
        };
        if gone {
            self.clip_game = GameFilter::All; // its last clip was deleted, or it's the other sub-tab
        }
        if counts.len() + usize::from(other > 0) >= 2 {
            let before = self.clip_game.clone();
            self.ui_game_filter(ui, &counts, other);
            if self.clip_game != before {
                for c in &mut self.clips {
                    c.selected = false; // never act on selected clips that are now hidden
                }
            }
            ui.add_space(8.0);
        }

        // ---- which clips, in what order
        let q = self.clip_search.trim().to_lowercase();
        let mut idx: Vec<usize> = (0..self.clips.len())
            .filter(|&i| self.clips[i].edited == view)
            .filter(|&i| match &self.clip_game {
                GameFilter::All => true,
                GameFilter::Game(g) => games[i].as_ref() == Some(g),
                GameFilter::Other => games[i].is_none(),
            })
            .filter(|&i| {
                q.is_empty() || self.clips[i].search.contains(&q) || games[i].as_ref().is_some_and(|g| g.to_lowercase().contains(&q))
            })
            .collect();
        match self.clip_sort {
            SortBy::Newest => idx.sort_by(|&a, &b| self.clips[b].taken.cmp(&self.clips[a].taken)),
            SortBy::Oldest => idx.sort_by(|&a, &b| self.clips[a].taken.cmp(&self.clips[b].taken)),
            SortBy::Largest => idx.sort_by(|&a, &b| self.clips[b].size.cmp(&self.clips[a].size)),
        }

        let mut actions: Vec<(usize, TileActions)> = Vec::new();
        if idx.is_empty() {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 260.0), egui::Sense::hover());
            let line = if !q.is_empty() {
                "No clips found."
            } else if view {
                "No edited clips yet."
            } else {
                "No recordings yet."
            };
            theme::empty_state(ui, rect, icon::FILM, line);
        } else {
            egui::ScrollArea::vertical().id_salt("page_clips").auto_shrink([false, false]).show(ui, |ui| {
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
                        ui.label(RichText::new(label).size(13.0).color(theme::muted()));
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
                                let playing = self.hover.as_ref().filter(|h| h.path() == self.clips[i].path);
                                let a = clip_tile(
                                    ui,
                                    &self.thumbs,
                                    playing.and_then(|h| h.texture()),
                                    &self.clips[i],
                                    w,
                                    any_selected,
                                    !label.is_empty(),
                                );
                                actions.push((i, a));
                            }
                        });
                        ui.add_space(GAP - 8.0);
                    }
                    ui.add_space(6.0);
                }
            });
        }

        // ---- the quick look at the clip under the mouse
        // not while another window, like a game, is in use
        let focused = ui.input(|i| i.viewport().focused != Some(false));
        let hovered = actions.iter().filter(|_| focused).find(|(_, a)| a.hovered).map(|(i, _)| self.clips[*i].path.clone());
        match hovered {
            Some(p) => {
                if self.hover.as_ref().is_none_or(|h| h.path() != p) {
                    self.hover = Some(crate::hover_preview::HoverPreview::new(&p));
                }
                let tools = self.detect.lock().unwrap().as_ref().and_then(|d| d.as_ref().ok().map(|(t, _)| t.clone()));
                if let (Some(h), Some(tools), Some((tex, dur))) = (&mut self.hover, tools, self.thumbs.get(ui.ctx(), &p)) {
                    h.tick(ui.ctx(), &tools, dur, tex.resolution());
                }
            }
            None => self.hover = None,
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
        let keys = !sel.is_empty() && self.renaming.is_none() && !ui.ctx().egui_wants_keyboard_input();
        if copy || keys && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.copy_clips(&sel);
        }
        if edit {
            self.open_in_editor(&sel, false);
        }
        if merge {
            // oldest first feels natural for joining
            let mut m: Vec<&ClipEntry> = self.clips.iter().filter(|c| c.selected && c.edited == view).collect();
            m.sort_by_key(|c| c.taken);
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

    /// What to do with the selected clips. Returns the clicks: clear, edit, copy, delete, join.
    fn selection_bar(&self, ui: &mut egui::Ui, sel: &[PathBuf]) -> (bool, bool, bool, bool, bool) {
        let size: u64 = self.clips.iter().filter(|c| sel.contains(&c.path)).map(|c| c.size).sum();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), BAR_H), egui::Sense::hover());
        ui.painter().rect_filled(rect, 12.0, theme::surface2());
        let free = self.renaming.is_none() && self.pending_delete.is_none() && !egui::Popup::is_any_open(ui.ctx());
        let mut clear = free && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let (mut edit, mut copy, mut delete, mut join) = (false, false, false, false);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(4.0, 0.0))), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // one clip opens on its own, several open joined
                if sel.len() == 1 {
                    edit = theme::button(ui, Some(icon::SCISSORS), "Edit", Kind::Accent, true).clicked();
                } else {
                    join = theme::button(ui, Some(icon::MERGE), "Join", Kind::Accent, true)
                        .on_hover_text("Open them one after another in the editor")
                        .clicked();
                }
                delete = theme::button(ui, Some(icon::TRASH), "Delete", Kind::Delete, true)
                    .on_hover_text("Move them to the Recycle Bin")
                    .clicked();
                copy = theme::button(ui, Some(icon::COPY), "Copy", Kind::Grey, true)
                    .on_hover_text("Copy, to paste in a folder or a chat (Ctrl+C)")
                    .clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    clear |= theme::icon_button(ui, icon::X, "Clear the selection (Esc)", Kind::Grey, true).clicked();
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("{} selected", sel.len())).font(theme::semibold(14.0)).color(theme::text()));
                    ui.label(RichText::new(fmt_size(size)).color(theme::muted()));
                });
            });
        });
        (clear, edit, copy, delete, join)
    }

    /// One button per game, most clips first. Games that don't fit in the row go in a menu.
    fn ui_game_filter(&mut self, ui: &mut egui::Ui, counts: &[(String, usize)], other: usize) {
        let mut items = vec![(GameFilter::All, "All games".to_string())];
        items.extend(counts.iter().map(|(g, n)| {
            let short =
                if g.chars().count() > 24 { format!("{}…", g.chars().take(23).collect::<String>().trim_end()) } else { g.clone() };
            (GameFilter::Game(g.clone()), format!("{short} · {n}"))
        }));
        if other > 0 {
            items.push((GameFilter::Other, format!("{} · {other}", crate::config::DESKTOP_DIR)));
        }
        let mut pick = None;
        ui.horizontal(|ui| {
            const MORE_W: f32 = 90.0;
            let width = |ui: &egui::Ui, label: &str| {
                let g = ui.painter().layout_no_wrap(label.to_string(), theme::semibold(13.0), theme::text());
                g.size().x + 28.0 + ui.spacing().item_spacing.x
            };
            let widths: Vec<f32> = items.iter().map(|(_, l)| width(ui, l)).collect();
            let room = ui.available_width();
            let fits = if widths.iter().sum::<f32>() <= room {
                items.len()
            } else {
                let mut used = MORE_W;
                widths
                    .iter()
                    .take_while(|w| {
                        used += **w;
                        used <= room
                    })
                    .count()
                    .max(1)
            };
            for (f, label) in &items[..fits] {
                if theme::chip(ui, label, self.clip_game == *f).clicked() {
                    pick = Some(f.clone());
                }
            }
            if fits < items.len() {
                let hidden_on = items[fits..].iter().any(|(f, _)| *f == self.clip_game);
                let label =
                    RichText::new("More").font(theme::semibold(13.0)).color(if hidden_on { theme::accent() } else { theme::subtle() });
                ui.menu_button(label, |ui| {
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for (f, label) in &items[fits..] {
                            if ui.selectable_label(self.clip_game == *f, label).clicked() {
                                pick = Some(f.clone());
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
        if let Some(f) = pick {
            self.clip_game = f;
        }
    }

    /// "Delete these clips?" dialog. Clips go to the Recycle Bin so a mistake can be undone.
    pub(super) fn ui_delete_confirm(&mut self, ui: &mut egui::Ui) {
        let Some(paths) = self.pending_delete.clone() else { return };
        let total: u64 = self.clips.iter().filter(|c| paths.contains(&c.path)).map(|c| c.size).sum();
        let mut choice: Option<bool> = None;
        let modal = theme::dialog(ui, "delete_confirm", |ui| {
            ui.set_max_width(440.0);
            let what = if paths.len() == 1 { "this clip".to_string() } else { format!("these {} clips", paths.len()) };
            ui.label(RichText::new(format!("Delete {what}?")).font(theme::display(20.0)).color(theme::text()));
            ui.add_space(4.0);
            for p in paths.iter().take(8) {
                ui.label(RichText::new(format!("•  {}", clip_title(p))).color(theme::subtle()));
            }
            if paths.len() > 8 {
                ui.label(RichText::new(format!("…and {} more", paths.len() - 8)).color(theme::muted()));
            }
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
                        self.forget_clips(&paths);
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

    /// These clips are gone: nothing may point at them any more.
    fn forget_clips(&mut self, paths: &[PathBuf]) {
        for p in paths {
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
    }

    /// After an export with "Delete the original" on: move the originals to the Recycle Bin.
    /// Tried a few times, as the preview can still have the file open for a moment.
    pub(super) fn delete_originals(&mut self) {
        let done = {
            let mut st = self.ed.export.lock().unwrap();
            let out = st.result.as_ref().and_then(|r| r.as_ref().ok()).cloned();
            out.and_then(|out| st.originals.take().zip(Some(out)))
        };
        match done {
            Some((Ok(paths), out)) => self.originals = Some((paths, out, Instant::now(), 0)),
            Some((Err(why), _)) => self.msg(format!("Original kept: {why}."), true),
            None => {}
        }
        let Some((paths, out, at, tries)) = self.originals.take() else { return };
        if self.ed.tl.sources.iter().any(|s| paths.contains(&s.file)) {
            self.ed.playing = false;
            self.ed.audio = None;
            self.ed.video = None;
        }
        if Instant::now() < at {
            self.ctx.request_repaint_after(Duration::from_millis(100));
            self.originals = Some((paths, out, at, tries));
            return;
        }
        let left: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).cloned().collect();
        let res = if left.is_empty() { Ok(()) } else { trash::delete_all(&left) };
        match res {
            Ok(()) => {
                let editing = self.tab == Tab::Editor && self.ed.tl.sources.iter().any(|s| paths.contains(&s.file));
                self.forget_clips(&paths);
                if editing {
                    // nothing left to edit: show the export in the list instead
                    self.clips_edited_view = true;
                    self.tab = Tab::Clips;
                }
                self.toast = Some((out, Instant::now()));
                let what = if paths.len() == 1 { "the original" } else { "the originals" };
                let copied = match &self.ed.export.lock().unwrap().copied {
                    Some(Ok(())) => " Copied, too.",
                    Some(Err(_)) => " Couldn't copy it.",
                    None => "",
                };
                self.msg(format!("Exported, and moved {what} to the Recycle Bin.{copied}"), false);
                self.refresh_clips();
            }
            Err(_) if tries < 5 => {
                self.originals = Some((paths, out, Instant::now() + Duration::from_millis(400), tries + 1));
                self.ctx.request_repaint_after(Duration::from_millis(400));
            }
            Err(e) => {
                self.msg(format!("Exported, but couldn't delete the original: {e}. Is it open in another program?"), true);
                self.refresh_clips();
            }
        }
    }
}

/// The game a clip is from. Clips from before Kept stored it fall back to the name they were
/// saved under. None for screen recordings, and while the tags are still being read.
pub(super) fn clip_game(tags: Option<crate::thumbs::Tags>, p: &Path) -> Option<String> {
    let t = tags?;
    match t {
        crate::thumbs::Tags { game: Some(g), .. } => Some(g),
        crate::thumbs::Tags { source: Some(_), .. } => None,
        t => super::record::clip_origin(Some(t), p),
    }
}

/// Where a clip lying loose in the clips folder or in `Edited` belongs: its game's folder
/// there, or `Desktop`. None = it stays (not one of Kept's: the folder can hold other apps' videos too).
fn sorted_path(dir: &Path, file: &Path, tags: crate::thumbs::Tags) -> Option<PathBuf> {
    let base = file.parent()?;
    let ours = super::record::parse_clip_name(file).when.is_some() || (base == dir.join(EDITED_DIR) && tags.source.is_some());
    let folder = crate::config::game_folder(base, clip_game(Some(tags), file).as_deref());
    ours.then(|| folder.join(file.file_name().unwrap_or_default()))
}

/// Move the clips from before game folders existed into them (in the background, once). Clips
/// that can't be moved now, e.g. open in another program, are tried again at the next start.
pub(super) fn sort_into_folders(dir: &Path, detect: &crate::thumbs::Detect, events: &Sender<Event>) {
    let Some(tools) = crate::thumbs::wait_for_tools(detect) else { return };
    let edited = dir.join(EDITED_DIR);
    let (mut moved, mut failed) = (0, 0);
    for (old, _) in find_clips(dir) {
        if !old.parent().is_some_and(|p| p == dir || p == edited) {
            continue; // already in a folder
        }
        let Some(new) = crate::thumbs::read_tags(&tools, &old).and_then(|t| sorted_path(dir, &old, t)) else { continue };
        if new.exists() {
            let _ = events.send(Event::Info(format!(
                "Left {} where it is: there's already one with that name in {}.",
                old.display(),
                new.parent().unwrap_or(dir).display()
            )));
            continue;
        }
        let res = std::fs::create_dir_all(new.parent().unwrap_or(dir)).and_then(|()| std::fs::rename(&old, &new));
        match res {
            Ok(()) => {
                moved += 1;
                let _ = events.send(Event::ClipMoved(old, new));
            }
            Err(e) => {
                failed += 1;
                crate::logfile::write(&format!("Couldn't move {} to its folder: {e}", old.display()), true);
            }
        }
    }
    if moved > 0 {
        let _ = events.send(Event::Info(format!("Moved {moved} clip{} into folders.", if moved == 1 { "" } else { "s" })));
    }
    if failed == 0 {
        let _ = events.send(Event::ClipsSorted);
    }
}

/// Clips per game (most first, then by name), and how many have no game.
fn count_games<'a>(games: impl Iterator<Item = Option<&'a str>>) -> (Vec<(String, usize)>, usize) {
    let (mut by_game, mut other) = (std::collections::BTreeMap::<&str, usize>::new(), 0);
    for g in games {
        match g {
            Some(g) => *by_game.entry(g).or_default() += 1,
            None => other += 1,
        }
    }
    let mut v: Vec<(String, usize)> = by_game.into_iter().map(|(g, n)| (g.to_string(), n)).collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n)); // stable: ties stay in name order
    (v, other)
}

/// "Today", "Yesterday" or e.g. "Mon, Dec 12".
pub(super) fn day_label(day: chrono::NaiveDate) -> String {
    let today = chrono::Local::now().date_naive();
    if day == today {
        "Today".into()
    } else if Some(day) == today.pred_opt() {
        "Yesterday".into()
    } else {
        day.format("%a, %b %-d").to_string()
    }
}

/// One clip in the grid. Click opens it in the editor (or toggles selection while selecting).
/// `preview`: the moving picture to show instead of the thumbnail.
fn clip_tile(
    ui: &mut egui::Ui,
    thumbs: &crate::thumbs::Thumbs,
    preview: Option<&egui::TextureHandle>,
    c: &ClipEntry,
    w: f32,
    selecting: bool,
    by_day: bool,
) -> TileActions {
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
            egui::Image::new((preview.unwrap_or(tex).id(), img.size())).corner_radius(12.0).paint_at(ui, img);
        }
        None => {
            ui.painter().rect_filled(img, 12.0, theme::raised());
            ui.painter().text(img.center(), egui::Align2::CENTER_CENTER, icon::FILM, theme::regular(28.0), theme::muted());
        }
    }
    if let Some((_, d)) = &thumb {
        theme::overlay_badge(
            ui,
            img.right_top() + egui::vec2(-8.0, 8.0),
            egui::Align2::RIGHT_TOP,
            &fmt_duration(*d),
            theme::semibold(12.0),
            theme::text(),
        );
    }

    // hover: Edit and Play in the bottom corners, clear of the picture
    let mut on_button = false;
    if hovered {
        a.hovered = true;
        let edit_r = egui::Align2::LEFT_BOTTOM.anchor_size(img.left_bottom() + egui::vec2(8.0, -8.0), egui::vec2(80.0, 34.0));
        let play_r = egui::Align2::RIGHT_BOTTOM.anchor_size(img.right_bottom() - egui::vec2(8.0, 8.0), egui::vec2(34.0, 34.0));
        let er = ui.interact(edit_r, id.with("edit"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let pr = ui
            .interact(play_r, id.with("play"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Play in your video player");
        ui.painter().rect_filled(edit_r, 10.0, if er.hovered() { theme::accent_hover() } else { theme::accent() });
        ui.painter().text(
            edit_r.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}  Edit", icon::SCISSORS),
            theme::semibold(14.0),
            theme::on_accent(),
        );
        ui.painter().rect_filled(play_r, 10.0, if pr.hovered() { theme::bg() } else { theme::scrim(0.85) });
        ui.painter().text(play_r.center(), egui::Align2::CENTER_CENTER, icon::PLAY, theme::icon_fill(16.0), theme::text());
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
            ui.painter().circle_filled(cr.center(), 12.0, theme::accent());
            ui.painter().text(cr.center(), egui::Align2::CENTER_CENTER, icon::CHECK, theme::semibold(14.0), theme::on_accent());
        } else {
            ui.painter().circle_filled(cr.center(), 12.0, theme::scrim(0.7));
            ui.painter().circle_stroke(
                cr.center(),
                11.0,
                egui::Stroke::new(1.5, if r.hovered() { theme::text() } else { theme::subtle() }),
            );
        }
        a.toggle |= r.clicked();
    }
    if c.selected {
        ui.painter().rect_stroke(img.expand(3.0), 15.0, egui::Stroke::new(2.0, theme::accent()), egui::StrokeKind::Outside);
    }

    // Twitch-style: clip name, then game · when (size on the right)
    let ty = img.bottom() + 10.0;
    let elide = |text: String, font: egui::FontId, color: Color32, width: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.painter().layout_job(job)
    };
    let size_g = ui.painter().layout_no_wrap(fmt_size(c.size), theme::regular(12.0), theme::muted());
    let title = elide(c.title.clone(), theme::semibold(15.0), theme::text(), w);
    // under a day's heading the time is enough
    let when = match c.when.rsplit_once(", ") {
        Some((day, time)) if by_day && c.day.ends_with(day) => time,
        _ => c.when.as_str(),
    };
    let sub = match super::record::clip_origin(thumbs.tags(&c.path), &c.path).filter(|g| *g != c.title) {
        Some(g) => format!("{g} · {when}"),
        None => when.to_string(),
    };
    let sub = elide(sub, theme::regular(12.5), theme::muted(), w - size_g.size().x - 12.0);
    let th2 = title.size().y;
    ui.painter().galley(egui::pos2(img.left(), ty), title, theme::text());
    ui.painter().galley(egui::pos2(img.left(), ty + th2 + 3.0), sub, theme::muted());
    ui.painter().galley(egui::pos2(img.right() - size_g.size().x, ty + th2 + 3.0), size_g, theme::muted());

    // clicks on the tile itself
    let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.shift);
    if resp.clicked() && !on_button {
        if selecting || ctrl {
            a.toggle = true;
        } else {
            a.open = true;
        }
    }
    let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.rect_contains_pointer(img) {
        // the file name, but not over the playing preview
        resp = resp.on_hover_text(c.path.file_name().unwrap_or_default().to_string_lossy());
    }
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
        if ui.button(RichText::new(format!("{}  Delete", icon::TRASH)).color(theme::red_text())).clicked() {
            a.delete = true;
            ui.close();
        }
    });
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thumbs::Tags;
    /// Real files with real tags: only Kept's own clips move, and nothing is replaced.
    #[test]
    fn old_clips_move_into_game_folders() {
        let Ok(tools) = Tools::locate("") else { return }; // no FFmpeg on this PC
        let dir = std::env::temp_dir().join(format!("kept_sort_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Edited")).unwrap();
        std::fs::create_dir_all(dir.join("Taken")).unwrap();
        let clip = |name: &str, game: Option<&str>, source: Option<&str>| {
            let ok = std::process::Command::new(&tools.ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i", "color=size=64x64:duration=0.1"])
                .args(ffmpeg::clip_tag_args(game, source))
                .arg(dir.join(name))
                .status()
                .unwrap()
                .success();
            assert!(ok, "making {name}");
        };
        clip("Flick_2026-12-15_01-11-08.mp4", Some("Half-Life: Alyx"), Some("Monitor 1"));
        clip("Deadlock_2026-12-15_01-11-08.mp4", None, None); // from before tags
        clip("Replay_2026-12-15_01-11-08.mp4", None, Some("Monitor 1"));
        clip("movie.mp4", Some("Action"), None); // not Kept's
        clip("A_2026-12-15_01-11-08.mp4", Some("Taken"), None);
        std::fs::write(dir.join("Taken/A_2026-12-15_01-11-08.mp4"), b"keep me").unwrap();
        clip("Edited/montage.mp4", Some("Deadlock"), Some("Window"));

        let detect: crate::thumbs::Detect = Arc::new(Mutex::new(Some(Ok((tools.clone(), Vec::new())))));
        let (tx, rx) = unbounded();
        sort_into_folders(&dir, &detect, &tx);
        let there = |p: &str| dir.join(p).is_file();
        let all = [
            "Half-Life Alyx/Flick_2026-12-15_01-11-08.mp4",
            "Deadlock/Deadlock_2026-12-15_01-11-08.mp4",
            "Desktop/Replay_2026-12-15_01-11-08.mp4",
            "movie.mp4",
            "A_2026-12-15_01-11-08.mp4",
            "Edited/Deadlock/montage.mp4",
        ]
        .map(there);
        let kept = std::fs::read(dir.join("Taken/A_2026-12-15_01-11-08.mp4")).unwrap();
        let events: Vec<Event> = rx.try_iter().collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(all, [true; 6]);
        assert_eq!(kept, b"keep me");
        assert_eq!(events.iter().filter(|e| matches!(e, Event::ClipMoved(..))).count(), 4);
        assert!(matches!(events.last(), Some(Event::ClipsSorted)));
    }

    #[test]
    fn games_come_from_tags_even_after_a_rename() {
        let tags = |g: Option<&str>, s: Option<&str>| Some(Tags { game: g.map(Into::into), source: s.map(Into::into) });
        let renamed = Path::new("/c/Insane flick_2026-12-15_01-11-08.mp4");
        assert_eq!(clip_game(tags(Some("Deadlock"), Some("Monitor 1")), renamed).as_deref(), Some("Deadlock"));
        assert_eq!(clip_game(tags(None, Some("Monitor 1")), renamed), None);
        assert_eq!(clip_game(tags(None, None), Path::new("/c/Deadlock_2026-12-15_01-11-08.mp4")).as_deref(), Some("Deadlock"));
        assert_eq!(clip_game(tags(None, None), Path::new("/c/Replay_2026-12-15_01-11-08.mp4")), None);
        assert_eq!(clip_game(None, renamed), None);
        let (v, other) = count_games([Some("B"), Some("A"), None, Some("C"), Some("C")].into_iter());
        assert_eq!(v, [("C".to_string(), 2), ("A".to_string(), 1), ("B".to_string(), 1)]);
        assert_eq!(other, 1);
    }
}
