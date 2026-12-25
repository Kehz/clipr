//! The Record tab: live preview, the big actions, capture details and recent clips.

use super::*;
use crate::theme::Kind;

const SIDE_W: f32 = 300.0;

impl ClipApp {
    pub(super) fn ui_record(&mut self, ui: &mut egui::Ui) {
        self.poll_live(ui.ctx());
        egui::ScrollArea::vertical().id_salt("page_record").auto_shrink([false, false]).show(ui, |ui| {
            let avail = ui.available_width();
            let narrow = avail < 860.0;
            let main_w = if narrow { avail } else { avail - SIDE_W - 24.0 };
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(main_w);
                    self.record_main(ui, main_w);
                });
                if !narrow {
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.set_width(SIDE_W);
                        self.record_side(ui);
                    });
                }
            });
            if narrow {
                ui.add_space(16.0);
                self.record_side(ui);
            }
            ui.add_space(12.0);
        });
    }

    /// Refresh the live picture every ~2 s and the audio meters ~8×/s while capturing.
    fn poll_live(&mut self, ctx: &egui::Context) {
        if let Some(img) = self.live.pending.lock().unwrap().take() {
            match &mut self.live.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.live.tex = Some(ctx.load_texture("live", img, egui::TextureOptions::LINEAR)),
            }
        }
        let Some(rec) = self.rec.clone() else {
            self.live.tex = None;
            self.live.last = None;
            self.meters = [0.0; 2];
            return;
        };
        // meters: peak since last frame → dB scale, fast attack / slow release
        for (is_mic, peak) in rec.audio_levels() {
            let db = if peak > 0.0 { 20.0 * peak.log10() } else { -90.0 };
            let target = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
            let m = &mut self.meters[is_mic as usize];
            *m = if target > *m { target } else { *m * 0.8 + target * 0.2 };
        }
        ctx.request_repaint_after(Duration::from_millis(125));

        let due = self.live.last.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        if due && !self.live.busy.load(Ordering::Relaxed) {
            let tools = match &*self.detect.lock().unwrap() {
                Some(Ok((t, _))) => t.clone(),
                _ => return,
            };
            if let Some(ts) = rec.latest_chunk() {
                self.live.last = Some(Instant::now());
                self.live.busy.store(true, Ordering::Relaxed);
                let (slot, busy, ctx) = (self.live.pending.clone(), self.live.busy.clone(), ctx.clone());
                std::thread::spawn(move || {
                    if let Ok(img) = ffmpeg::frame_from_ts(&tools, ts, 960) {
                        let ci = crate::preview_video::opaque_image(img.width() as usize, img.height() as usize, img.into_raw());
                        *slot.lock().unwrap() = Some(ci);
                        ctx.request_repaint();
                    }
                    busy.store(false, Ordering::Relaxed);
                });
            }
        }
    }

    fn record_main(&mut self, ui: &mut egui::Ui, w: f32) {
        // ---- preview
        // in a small window the buttons below stay in view
        let max_h = (ui.ctx().content_rect().height() - 330.0).clamp(200.0, 440.0);
        let h = (w * 9.0 / 16.0).min(max_h);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
        ui.painter().rect_filled(rect, 16.0, theme::surface());
        let det = self.detect.lock().unwrap().clone();
        let replay = self.replay_running();
        let manual = self.manual_running();
        match (&det, &self.live.tex) {
            (None, _) => theme::empty_state(ui, rect, icon::CLOCK, "Getting ready…"),
            (Some(Err(e)), _) => {
                let first = e.lines().next().unwrap_or("").to_string();
                theme::empty_state(ui, rect, icon::WARNING, &first);
            }
            (_, Some(tex)) if self.rec.is_some() => {
                // cover-fit the picture into the rounded box
                let ts = tex.resolution_vec2();
                let (ra, ta) = (rect.width() / rect.height(), ts.x / ts.y.max(1.0));
                let uv = if ta > ra {
                    let f = ra / ta;
                    egui::Rect::from_min_max(egui::pos2((1.0 - f) / 2.0, 0.0), egui::pos2((1.0 + f) / 2.0, 1.0))
                } else {
                    let f = ta / ra;
                    egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - f) / 2.0), egui::pos2(1.0, (1.0 + f) / 2.0))
                };
                egui::Image::new((tex.id(), rect.size())).uv(uv).corner_radius(16.0).paint_at(ui, rect);
            }
            _ if self.rec.is_some() => theme::empty_state(ui, rect, icon::MONITOR, "Starting capture…"),
            _ if replay && self.screen_off_since.is_none() => theme::empty_state(ui, rect, icon::MONITOR, "Starting capture…"),
            _ if replay => theme::empty_state(ui, rect, icon::MONITOR, "Paused while the screen is off"),
            _ => {
                let (c, p) = (rect.center(), ui.painter());
                p.text(c - egui::vec2(0.0, 40.0), egui::Align2::CENTER_CENTER, icon::MONITOR, theme::regular(36.0), theme::muted());
                p.text(c + egui::vec2(0.0, 4.0), egui::Align2::CENTER_CENTER, "Replay is off", theme::display(20.0), theme::text());
                p.text(
                    c + egui::vec2(0.0, 34.0),
                    egui::Align2::CENTER_CENTER,
                    "Turn it on, play, then save what just happened.",
                    theme::regular(14.0),
                    theme::muted(),
                );
            }
        }
        if self.rec.is_some() {
            let tl = rect.left_top() + egui::vec2(16.0, 16.0);
            if manual {
                let secs = self.rec_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                theme::overlay_badge(
                    ui,
                    tl,
                    egui::Align2::LEFT_TOP,
                    &format!("● REC {}:{:02}", secs / 60, secs % 60),
                    theme::semibold(12.0),
                    theme::red_text(),
                );
            } else {
                theme::overlay_badge(ui, tl, egui::Align2::LEFT_TOP, "● LIVE", theme::semibold(12.0), theme::accent());
            }
            if let Some(rec) = &self.rec {
                let bl = rect.left_bottom() + egui::vec2(16.0, -16.0);
                if replay {
                    let have = rec.buffered_secs();
                    let want = self.cfg.replay_seconds;
                    let text = if have + 1 >= want { format!("Last {} ready", fmt_len(want)) } else { format!("{have} of {want} seconds") };
                    let text = ui.painter().layout_no_wrap(text, theme::display(21.0), theme::text());
                    let size = text.size() + egui::vec2(28.0, 18.0);
                    let r = egui::Align2::LEFT_BOTTOM.anchor_size(bl, size);
                    ui.painter().rect_filled(r, 10.0, theme::scrim(0.8));
                    ui.painter().galley(r.min + egui::vec2(14.0, 9.0), text, theme::text());
                }
            }
        }

        // ---- the actions: the big one is always the next step
        ui.add_space(16.0);
        let gap = 14.0;
        let big = ((w - gap) * 0.64).floor();
        let mut act: Option<Action> = None;
        let ready = matches!(det, Some(Ok(_)));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let (glyph, label, key, action) = if replay {
                let label = format!("Save last {}", fmt_len(self.cfg.replay_seconds));
                (icon::DOWNLOAD, label, &self.cfg.hotkey_save_replay, Action::SaveReplay)
            } else {
                (icon::PLAY, "Turn on replay".to_string(), &self.cfg.hotkey_toggle_replay, Action::ToggleReplay)
            };
            if theme::action_tile(ui, big, (glyph, None), &label, key, Kind::Accent, ready).clicked() {
                act = Some(action);
            }
            // red while a recording runs; otherwise only the icon is
            let (ri, rl, rk, rc) = if manual {
                (icon::STOP, "Stop recording", Kind::Red, None)
            } else {
                (icon::RECORD, "Start recording", Kind::Dark, Some(theme::red()))
            };
            if theme::action_tile(ui, w - gap - big, (ri, rc), rl, &self.cfg.hotkey_toggle_record, rk, ready).clicked() {
                act = Some(Action::ToggleRecord);
            }
        });
        if let Some(a) = act {
            self.run_action(a);
        }
        ui.add_space(14.0);
        self.length_picker(ui);

        // ---- problems
        if let Some(e) = self.hk_error.clone() {
            ui.add_space(12.0);
            theme::card(ui, |ui| {
                ui.label(RichText::new(format!("{}  Hotkey problem", icon::KEYBOARD)).font(theme::semibold(14.0)).color(theme::amber()));
                ui.label(RichText::new(e).color(theme::subtle()));
            });
        }
        let last_err = self.log.iter().enumerate().rev().find(|(_, (_, _, err))| *err).map(|(i, (_, m, _))| (i, m.clone()));
        if let Some((i, m)) = last_err.filter(|(i, _)| *i >= self.errors_dismissed) {
            ui.add_space(12.0);
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}  Something went wrong", icon::WARNING))
                            .font(theme::semibold(14.0))
                            .color(theme::red_text()),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::icon_button(ui, icon::X, "Dismiss", Kind::Grey, true).clicked() {
                            self.errors_dismissed = i + 1;
                        }
                        if theme::icon_button(ui, icon::COPY, "Copy the details", Kind::Grey, true).clicked() {
                            ui.ctx().copy_text(m.clone());
                        }
                    });
                });
                let mut text = m.clone();
                ui.add(egui::TextEdit::multiline(&mut text).desired_width(f32::INFINITY).desired_rows(3).font(egui::TextStyle::Monospace));
            });
        }
    }

    /// How far back a replay goes: quick picks, or any number of seconds.
    fn length_picker(&mut self, ui: &mut egui::Ui) {
        const PICKS: [u32; 5] = [15, 30, 60, 120, 300];
        let frame = egui::Frame::new().fill(theme::surface()).corner_radius(14).inner_margin(egui::Margin {
            left: 18,
            right: 10,
            top: 8,
            bottom: 8,
        });
        let resp = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row = egui::vec2(ui.available_width(), 38.0);
            ui.spacing_mut().interact_size.y = row.y; // everything in the row is centred on it
            ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let secs = self.cfg.replay_seconds;
                let custom = self.custom_length || !PICKS.contains(&secs);
                // the picks go on the right: as wide as they were in the last frame
                let id = ui.scope_id().with("picks_w");
                let picks_w = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(420.0);
                let room = ui.available_width() - picks_w;
                if room > 96.0 {
                    let right = ui.max_rect().right();
                    ui.label(RichText::new("Replay length").font(theme::semibold(14.0)).color(theme::text()));
                    ui.add_space((right - picks_w - ui.cursor().left()).max(0.0));
                }
                let picks = ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 30.0;
                    if custom {
                        ui.add(egui::DragValue::new(&mut self.cfg.replay_seconds).range(5..=600).suffix(" s"));
                    }
                    // 0 = Custom
                    let mut pick = if custom { 0 } else { secs };
                    let mut options: Vec<(u32, String)> = PICKS.iter().map(|&s| (s, fmt_len(s))).collect();
                    options.push((0, "Custom".into()));
                    if theme::segmented_on_card(ui, &mut pick, &options) {
                        self.custom_length = pick == 0;
                        if pick != 0 {
                            self.cfg.replay_seconds = pick;
                        }
                    }
                });
                let now = picks.response.rect.width();
                if (now - picks_w).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(id, now));
                    ui.ctx().request_repaint();
                }
            });
        });
        if self.replay_running() {
            resp.response.on_hover_text("Changing this restarts replay.");
        }
    }

    fn target_label(&self) -> String {
        match self.cfg.target {
            CaptureTarget::Monitor if self.cfg.auto_monitor => match self.capture_monitor {
                Some(m) if self.rec.is_some() => format!("Monitor {} (auto)", m + 1),
                _ => "Auto (follows your game)".to_string(),
            },
            CaptureTarget::Monitor => format!("Monitor {}", self.cfg.monitor_index + 1),
            CaptureTarget::Window if self.cfg.window_title.is_empty() => "Window (none picked)".to_string(),
            CaptureTarget::Window => self.cfg.window_title.clone(),
        }
    }

    /// Pick what to capture: follow the game, a monitor, or one window.
    fn source_picker(&mut self, ui: &mut egui::Ui) {
        #[derive(Clone, PartialEq)]
        enum Source {
            Auto,
            Monitor(u32),
            Window(String),
        }
        let c = &self.cfg;
        let now = match c.target {
            CaptureTarget::Monitor if c.auto_monitor => Source::Auto,
            CaptureTarget::Monitor => Source::Monitor(c.monitor_index),
            CaptureTarget::Window => Source::Window(c.window_title.clone()),
        };
        let mut pick = now.clone();
        let resp =
            egui::ComboBox::from_id_salt("rec_source").width(170.0).truncate().selected_text(self.target_label()).show_ui(ui, |ui| {
                ui.set_min_width(260.0);
                ui.selectable_value(&mut pick, Source::Auto, "Auto (follows your game)");
                let known = self.monitors.len().max(1);
                for i in 0..known {
                    let label = match self.monitors.get(i) {
                        Some(m) => format!("Monitor {} · {}×{}{}", i + 1, m.width, m.height, if m.primary { " · main" } else { "" }),
                        None => format!("Monitor {}", i + 1),
                    };
                    ui.selectable_value(&mut pick, Source::Monitor(i as u32), label);
                }
                if !self.windows.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("One window").size(12.0).color(theme::muted()));
                    for w in &self.windows {
                        ui.add(egui::Button::selectable(pick == Source::Window(w.clone()), w.as_str()).truncate())
                            .clicked()
                            .then(|| pick = Source::Window(w.clone()));
                    }
                }
            });
        if resp.response.clicked() {
            self.monitors = winutil::list_monitors(); // up to date each time the list opens
            self.windows = winutil::list_windows();
        }
        if pick != now {
            let c = &mut self.cfg;
            match pick {
                Source::Auto => (c.target, c.auto_monitor) = (CaptureTarget::Monitor, true),
                Source::Monitor(i) => (c.target, c.auto_monitor, c.monitor_index) = (CaptureTarget::Monitor, false, i),
                Source::Window(w) => (c.target, c.window_title) = (CaptureTarget::Window, w),
            }
        }
    }

    /// The encoder in use, e.g. "NVIDIA · H.264".
    pub(super) fn current_encoder_label(&self) -> String {
        match &*self.detect.lock().unwrap() {
            Some(Ok((_, enc))) if self.cfg.encoder.is_empty() => ffmpeg::best_encoder(enc, self.cfg.codec)
                .or_else(|| ffmpeg::best_encoder(enc, ffmpeg::Codec::H264))
                .map(|e| settings::encoder_label(&e))
                .unwrap_or_else(|| "No encoder".into()),
            Some(Err(_)) => "FFmpeg not found".into(),
            None => "Detecting…".into(),
            _ => settings::encoder_label(&self.cfg.encoder),
        }
    }

    fn record_side(&mut self, ui: &mut egui::Ui) {
        theme::card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            theme::card_title(ui, "Capturing");
            let control = |ui: &mut egui::Ui, name: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).color(theme::muted()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| add(ui));
                });
            };
            control(ui, "Source", &mut |ui| self.source_picker(ui));
            control(ui, "Quality", &mut |ui| {
                let q = &mut self.cfg.quality;
                let name = match *q {
                    18 => "High".to_string(),
                    23 => "Balanced".to_string(),
                    28 => "Small files".to_string(),
                    q => format!("Custom ({q})"),
                };
                egui::ComboBox::from_id_salt("rec_quality").width(170.0).selected_text(name).show_ui(ui, |ui| {
                    for (v, label) in [(18, "High"), (23, "Balanced"), (28, "Small files")] {
                        ui.selectable_value(q, v, label);
                    }
                });
            });
            ui.add_space(2.0);
            ui.separator();
            let live = self.rec.is_some();
            let c = &mut self.cfg;
            let rows = [
                (&mut c.record_system_audio, "System audio", c.system_volume, self.meters[0], icon::SPEAKER, icon::SPEAKER_X),
                (&mut c.record_mic, "Microphone", c.mic_volume, self.meters[1], icon::MIC, icon::MIC),
            ];
            for (on, name, vol, level, icon_on, icon_off) in rows {
                ui.horizontal(|ui| {
                    let (glyph, tip) = if *on { (icon_on, "Turn off") } else { (icon_off, "Turn on") };
                    let r = theme::icon_button(ui, glyph, tip, if *on { Kind::Grey } else { Kind::Dark }, true);
                    if !*on && icon_on == icon_off {
                        // no crossed-out version of this icon in the font: draw the line
                        let c = r.rect.center();
                        let d = egui::vec2(7.0, 7.0);
                        ui.painter().line_segment([c - d, c + d], egui::Stroke::new(1.5, theme::text()));
                    }
                    if r.clicked() {
                        *on = !*on;
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        let state = if *on { format!("{vol}%") } else { "Off".to_string() };
                        theme::kv(ui, name, RichText::new(state).size(13.0).color(theme::muted()));
                        theme::bar(ui, if live && *on { level } else { 0.0 }, theme::accent());
                    });
                });
            }
            if self.manual_running() {
                ui.label(RichText::new("Changes apply after this recording.").size(12.0).color(theme::muted()));
            } else if self.replay_running() {
                ui.label(RichText::new("Changes restart replay.").size(12.0).color(theme::muted()));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Saving to").color(theme::muted()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let name = self.cfg.output_dir.file_name().unwrap_or_default().to_string_lossy().to_string();
                    let r = ui
                        .add(
                            egui::Label::new(RichText::new(format!("{}  {name}", icon::FOLDER)).color(theme::text()))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(format!("{}", self.cfg.output_dir.display()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() {
                        let _ = std::fs::create_dir_all(&self.cfg.output_dir);
                        open_path(&self.cfg.output_dir);
                    }
                });
            });
        });

        ui.add_space(16.0);
        let mut open: Option<PathBuf> = None;
        let mut see_all = false;
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                theme::card_title(ui, "Recent clips");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Label::new(RichText::new("See all").size(13.0).color(theme::muted())).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        see_all = true;
                    }
                });
            });
            let recent: Vec<(PathBuf, u64)> = self.clips.iter().take(3).map(|c| (c.path.clone(), c.size)).collect();
            if recent.is_empty() {
                ui.label(RichText::new("No clips yet.").color(theme::muted()));
            }
            for (p, size) in recent {
                let r = ui
                    .horizontal(|ui| {
                        let thumb = self.thumbs.get(ui.ctx(), &p);
                        match &thumb {
                            Some((tex, _)) => {
                                ui.add(egui::Image::new((tex.id(), egui::vec2(96.0, 54.0))).corner_radius(8.0));
                            }
                            None => {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(96.0, 54.0), egui::Sense::hover());
                                ui.painter().rect_filled(r, 8.0, theme::raised());
                            }
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(RichText::new(clip_title(&p)).font(theme::semibold(14.0)).color(theme::text())).truncate(),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(clip_subtitle(&self.thumbs, &p)).size(12.0).color(theme::muted()))
                                    .truncate(),
                            );
                            let dur = thumb.map(|(_, d)| fmt_duration(d) + " · ").unwrap_or_default();
                            ui.label(RichText::new(format!("{dur}{}", fmt_size(size))).size(12.0).color(theme::muted()));
                        });
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if r.hovered() {
                    ui.painter().rect_stroke(r.rect.expand(4.0), 10.0, egui::Stroke::new(1.0, theme::border2()), egui::StrokeKind::Inside);
                }
                if r.clicked() {
                    open = Some(p);
                }
            }
        });
        if let Some(p) = open {
            self.open_in_editor(&[p], false);
        }
        if see_all {
            self.go(Tab::Clips);
        }
    }
}

/// A clip's file name split up: "Deadlock_2026-12-15_01-11-08_edit.mp4" →
/// name "Deadlock", when 2026-12-15 01:11:08, edited.
pub(super) struct ClipName {
    pub name: String,
    pub when: Option<chrono::NaiveDateTime>,
    pub edited: bool,
}

pub(super) fn parse_clip_name(p: &Path) -> ClipName {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let edited = stem.ends_with("_edit");
    let base = stem.strip_suffix("_edit").unwrap_or(&stem);
    let parts: Vec<&str> = base.rsplitn(3, '_').collect(); // [time, date, name]
    if parts.len() == 3
        && let (Ok(d), Ok(t)) =
            (chrono::NaiveDate::parse_from_str(parts[1], "%Y-%m-%d"), chrono::NaiveTime::parse_from_str(parts[0], "%H-%M-%S"))
    {
        return ClipName { name: parts[2].to_string(), when: Some(d.and_time(t)), edited };
    }
    ClipName { name: base.to_string(), when: None, edited }
}

/// The clip's name, as shown in big letters ("Deadlock", "Insane flick").
pub(super) fn clip_title(p: &Path) -> String {
    parse_clip_name(p).name
}

/// "Today, 1:11 AM" / "Yesterday, 9:02 PM" / "Dec 12, 8:15 PM" for when the clip was made.
pub(super) fn clip_when(p: &Path) -> String {
    let when = parse_clip_name(p).when.or_else(|| {
        let m = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
        Some(chrono::DateTime::<chrono::Local>::from(m).naive_local())
    });
    let Some(w) = when else { return String::new() };
    let today = chrono::Local::now().date_naive();
    let day = if w.date() == today {
        "Today".to_string()
    } else if Some(w.date()) == today.pred_opt() {
        "Yesterday".to_string()
    } else {
        w.format("%b %-d").to_string()
    };
    format!("{day}, {}", w.format("%-I:%M %p"))
}

/// What a clip shows next to its date: the game stored in the file, else what was captured
/// ("Monitor 1"). Both live inside the file, so renaming the clip doesn't change them. Only
/// older clips with no tags at all fall back to the name they were saved under (unless that's
/// just "Replay"/"Recording"). None while the tags are still being read.
pub(super) fn clip_origin(tags: Option<crate::thumbs::Tags>, p: &Path) -> Option<String> {
    let t = tags?;
    t.game.clone().or(t.source.clone()).or_else(|| {
        let n = parse_clip_name(p).name;
        (!matches!(n.as_str(), "Replay" | "Recording") && parse_clip_name(p).when.is_some()).then_some(n)
    })
}

/// Second line under a clip: "Deadlock · Today, 1:11 AM", or "Monitor 1 · Today, 1:11 AM" for
/// a screen recording with no game in front. Just the time when the clip is named after the game.
pub(super) fn clip_subtitle(thumbs: &crate::thumbs::Thumbs, p: &Path) -> String {
    subtitle_with(thumbs.tags(p), p)
}

/// `clip_subtitle` with the clip's tags already known (e.g. read when it was opened).
pub(super) fn subtitle_with(tags: Option<crate::thumbs::Tags>, p: &Path) -> String {
    match clip_origin(tags, p).filter(|g| *g != clip_title(p)) {
        Some(g) => format!("{g} · {}", clip_when(p)),
        None => clip_when(p),
    }
}
