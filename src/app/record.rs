//! The Record tab: live preview, the three big actions, capture details and recent clips.

use super::*;
use crate::theme::Kind;

const SIDE_W: f32 = 300.0;

impl ClipApp {
    pub(super) fn ui_record(&mut self, ui: &mut egui::Ui) {
        self.poll_live(ui.ctx());
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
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
                        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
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
        let h = (w * 9.0 / 16.0).clamp(220.0, 440.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
        ui.painter().rect_filled(rect, 16.0, theme::SURFACE);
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
            _ => theme::empty_state(ui, rect, icon::MONITOR, "Replay buffer is off. Start it to see a live preview."),
        }
        if self.rec.is_some() {
            let tl = rect.left_top() + egui::vec2(16.0, 16.0);
            let badge = if manual {
                let secs = self.rec_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                theme::overlay_badge(
                    ui,
                    tl,
                    egui::Align2::LEFT_TOP,
                    &format!("● REC {}:{:02}", secs / 60, secs % 60),
                    theme::semibold(12.0),
                    theme::RED_TEXT,
                )
            } else {
                theme::overlay_badge(ui, tl, egui::Align2::LEFT_TOP, "● LIVE", theme::semibold(12.0), theme::GREEN)
            };
            theme::overlay_badge(
                ui,
                badge.right_top() + egui::vec2(8.0, 0.0),
                egui::Align2::LEFT_TOP,
                &format!("{} · {} fps", self.target_label(), self.cfg.fps),
                theme::regular(12.0),
                theme::TEXT,
            );
            if let Some(rec) = &self.rec {
                let bl = rect.left_bottom() + egui::vec2(16.0, -16.0);
                if replay {
                    let have = rec.buffered_secs();
                    let want = self.cfg.replay_seconds;
                    let (top, big) = if have + 1 >= want {
                        ("Replay buffer", format!("Last {want} seconds ready"))
                    } else {
                        ("Replay buffer filling", format!("{have} of {want} seconds"))
                    };
                    let g1 = ui.painter().layout_no_wrap(top.into(), theme::regular(12.0), theme::SUBTLE);
                    let g2 = ui.painter().layout_no_wrap(big, theme::display(21.0), theme::TEXT);
                    let size = egui::vec2(g1.size().x.max(g2.size().x) + 28.0, g1.size().y + g2.size().y + 20.0);
                    let r = egui::Align2::LEFT_BOTTOM.anchor_size(bl, size);
                    ui.painter().rect_filled(r, 10.0, theme::scrim(0.8));
                    let gh = g1.size().y;
                    ui.painter().galley(r.min + egui::vec2(14.0, 9.0), g1, theme::SUBTLE);
                    ui.painter().galley(r.min + egui::vec2(14.0, 11.0 + gh), g2, theme::TEXT);
                }
                let mb = rec.buffer_bytes() as f64 / 1e6;
                theme::overlay_badge(
                    ui,
                    rect.right_bottom() + egui::vec2(-16.0, -16.0),
                    egui::Align2::RIGHT_BOTTOM,
                    &format!("{mb:.0} MB in memory"),
                    theme::regular(12.0),
                    theme::SUBTLE,
                );
            }
        }

        // ---- the three actions
        ui.add_space(16.0);
        let gap = 14.0;
        let tw = (w - gap * 2.0) / 3.0;
        let mut act: Option<Action> = None;
        let ready = matches!(det, Some(Ok(_)));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let save = format!("Save last {} s", self.cfg.replay_seconds);
            if theme::action_tile(ui, tw, icon::DOWNLOAD, &save, &self.cfg.hotkey_save_replay, Kind::Light, replay)
                .on_disabled_hover_text("Start the replay buffer first.")
                .clicked()
            {
                act = Some(Action::SaveReplay);
            }
            let (ri, rl) = if manual { (icon::STOP, "Stop recording") } else { (icon::RECORD, "Start recording") };
            if theme::action_tile(ui, tw, ri, rl, &self.cfg.hotkey_toggle_record, Kind::Red, ready).clicked() {
                act = Some(Action::ToggleRecord);
            }
            let (bi, bl) = if replay { (icon::STOP, "Stop buffer") } else { (icon::PLAY, "Start buffer") };
            if theme::action_tile(ui, tw, bi, bl, &self.cfg.hotkey_toggle_replay, Kind::Dark, ready).clicked() {
                act = Some(Action::ToggleReplay);
            }
        });
        if let Some(a) = act {
            self.run_action(a);
        }

        // ---- replay length
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Replay length").color(theme::MUTED));
            ui.add(egui::Slider::new(&mut self.cfg.replay_seconds, 5..=600).suffix(" s"));
            if self.replay_running() {
                ui.label(RichText::new("changing it restarts the buffer").size(12.0).color(theme::MUTED));
            }
        });

        // ---- problems
        if let Some(e) = self.hk_error.clone() {
            ui.add_space(12.0);
            theme::card(ui, |ui| {
                ui.label(RichText::new(format!("{}  Hotkey problem", icon::KEYBOARD)).font(theme::semibold(14.0)).color(theme::AMBER));
                ui.label(RichText::new(e).color(theme::SUBTLE));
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
                            .color(theme::RED_TEXT),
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

        ui.add_space(12.0);
        egui::CollapsingHeader::new(RichText::new("Log").color(theme::MUTED)).default_open(false).show(ui, |ui| {
            if ui
                .add(
                    egui::Label::new(RichText::new(format!("{}  Open the full log file", icon::OPEN)).size(12.0).color(theme::BLUE))
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(crate::logfile::path().display().to_string())
                .clicked()
            {
                reveal_path(&crate::logfile::path());
            }
            egui::ScrollArea::vertical().id_salt("log").max_height(220.0).stick_to_bottom(true).show(ui, |ui| {
                for (t, m, err) in &self.log {
                    let c = if *err { theme::RED_TEXT } else { theme::MUTED };
                    ui.label(RichText::new(format!("[{:>4}s ago] {m}", t.elapsed().as_secs())).color(c).monospace().size(12.0));
                }
            });
        });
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

    fn current_encoder_label(&self) -> String {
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
            theme::kv(ui, "Source", self.target_label());
            theme::kv(ui, "Encoder", self.current_encoder_label());
            let q = match self.cfg.quality {
                18 => "High".to_string(),
                23 => "Balanced".to_string(),
                28 => "Small files".to_string(),
                q => format!("Custom ({q})"),
            };
            theme::kv(ui, "Quality", format!("{q} · {} fps", self.cfg.fps));
            ui.add_space(2.0);
            ui.separator();
            let live = self.rec.is_some();
            let rows = [
                (self.cfg.record_system_audio, "System audio".to_string(), self.cfg.system_volume, self.meters[0]),
                (
                    self.cfg.record_mic,
                    if self.cfg.mic_noise_suppression { "Microphone · noise filter".to_string() } else { "Microphone".to_string() },
                    self.cfg.mic_volume,
                    self.meters[1],
                ),
            ];
            let mut any = false;
            for (on, name, vol, level) in rows {
                if !on {
                    continue;
                }
                any = true;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    theme::kv(ui, &name, RichText::new(format!("{vol}%")).size(13.0).color(theme::MUTED));
                    theme::bar(ui, if live { level } else { 0.0 }, theme::GREEN);
                });
            }
            if !any {
                ui.label(RichText::new("No audio is being recorded.").color(theme::MUTED));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Saving to").color(theme::MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let name = self.cfg.output_dir.file_name().unwrap_or_default().to_string_lossy().to_string();
                    let r = ui
                        .add(
                            egui::Label::new(RichText::new(format!("{}  {name}", icon::FOLDER)).color(theme::TEXT))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(format!("{}\nClick to open", self.cfg.output_dir.display()))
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
                        .add(egui::Label::new(RichText::new("See all").size(13.0).color(theme::MUTED)).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        see_all = true;
                    }
                });
            });
            let recent: Vec<(PathBuf, u64)> = self.clips.iter().take(3).map(|c| (c.path.clone(), c.size)).collect();
            if recent.is_empty() {
                ui.label(RichText::new("Clips you save show up here.").color(theme::MUTED));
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
                                ui.painter().rect_filled(r, 8.0, theme::RAISED);
                            }
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(RichText::new(clip_title(&p)).font(theme::semibold(14.0)).color(theme::TEXT)).truncate(),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(clip_subtitle(&self.thumbs, &p)).size(12.0).color(theme::MUTED)).truncate(),
                            );
                            let dur = thumb.map(|(_, d)| fmt_duration(d) + " · ").unwrap_or_default();
                            ui.label(RichText::new(format!("{dur}{}", fmt_size(size))).size(12.0).color(theme::MUTED));
                        });
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Open in the editor");
                if r.hovered() {
                    ui.painter().rect_stroke(r.rect.expand(4.0), 10.0, egui::Stroke::new(1.0, theme::BORDER2), egui::StrokeKind::Inside);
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
/// a screen recording with no game in front.
pub(super) fn clip_subtitle(thumbs: &crate::thumbs::Thumbs, p: &Path) -> String {
    subtitle_with(thumbs.tags(p), p)
}

/// `clip_subtitle` with the clip's tags already known (e.g. read when it was opened).
pub(super) fn subtitle_with(tags: Option<crate::thumbs::Tags>, p: &Path) -> String {
    match clip_origin(tags, p) {
        Some(g) => format!("{g} · {}", clip_when(p)),
        None => clip_when(p),
    }
}
