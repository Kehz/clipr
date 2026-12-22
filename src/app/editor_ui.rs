//! The editor: preview, transport, timeline (drag to select, accent-coloured IN/OUT handles), audio and export.

use super::*;
use crate::theme::Kind;

const SIDE_W: f32 = 300.0;
/// Height of the timeline's thumbnails.
const STRIP_H: u32 = 72;
/// The biggest file Discord takes without Nitro.
const DISCORD_MB: f64 = 20.0;
/// The closest the timeline zooms in, in seconds across.
const MIN_VIEW: f64 = 2.0;

impl ClipApp {
    pub(super) fn ui_editor(&mut self, ui: &mut egui::Ui) {
        if self.opening.is_some() {
            // the clip's details are being read in the background
            let rect = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(rect.center(), egui::vec2(240.0, 80.0))), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(egui::Spinner::new().size(28.0).color(theme::muted()));
                    ui.add_space(10.0);
                    ui.label(RichText::new("Opening clip…").size(14.0).color(theme::muted()));
                });
            });
            return;
        }
        if self.ed.tl.pieces.is_empty() {
            self.tab = Tab::Clips; // nothing to edit
            return;
        }
        let total = self.ed.tl.duration();
        let mut want: Vec<&str> = Vec::new();
        // Some(true) = ask where to save
        let mut export_click: Option<bool> = None;
        let clicked = self.ed.header_click.take();
        let (back, rename_click) = (clicked == Some("back"), clicked == Some("rename"));
        want.extend(clicked.filter(|c| matches!(*c, "undo" | "redo")));
        let mut copy_result: Option<PathBuf> = None;

        // Esc clears the selection first; with nothing selected it goes back to the clips.
        let dialog_open = self.renaming.is_some() || self.pending_delete.is_some() || self.tray_notice;
        let esc = !dialog_open && !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let selecting = self.ed.mark_in.is_some() || self.ed.mark_out.is_some();
        if back || esc && !selecting {
            self.go(Tab::Clips);
            return;
        }
        if esc {
            want.push("clear");
        }

        let ed = &mut self.ed;

        // ---------------- playback clock: follows the audio actually played when there is audio
        if ed.playing {
            match &ed.audio {
                Some(a) => {
                    ed.playhead = a.position();
                    if a.finished() {
                        ed.playing = false;
                    }
                }
                None => ed.playhead += ed.last_tick.elapsed().as_secs_f64(),
            }
            if ed.playhead >= total {
                ed.playhead = total;
                ed.playing = false;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        ed.last_tick = Instant::now();
        ed.playhead = ed.playhead.clamp(0.0, total);

        // ---------------- keyboard
        let fps = ed.tl.sources[0].info.fps.max(1.0);
        if !ui.ctx().egui_wants_keyboard_input() {
            ui.input(|i| {
                let step = if i.modifiers.shift { 1.0 } else { 1.0 / fps };
                if i.key_pressed(egui::Key::ArrowLeft) {
                    ed.playhead -= step;
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    ed.playhead += step;
                }
                if i.key_pressed(egui::Key::Space) {
                    want.push("play");
                }
                if i.key_pressed(egui::Key::I) {
                    want.push("in");
                }
                if i.key_pressed(egui::Key::O) {
                    want.push("out");
                }
                if i.key_pressed(egui::Key::Delete) {
                    want.push("cut");
                }
                if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                    want.push(if i.modifiers.shift { "redo" } else { "undo" });
                }
                if i.modifiers.command && i.key_pressed(egui::Key::Y) {
                    want.push("redo");
                }
            });
        }

        // ---------------- preview frame: continuous decode while playing, single frames when scrubbing
        if let (true, Some(v)) = (ed.playing, &ed.video) {
            if let Some(img) = v.frame_for(ed.playhead) {
                match &mut ed.texture {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => ed.texture = Some(ui.ctx().load_texture("preview", img, egui::TextureOptions::LINEAR)),
                }
            }
            ed.last_req = None; // fetch an exact frame again once playback stops
        } else if let Some((piece, src_t)) = ed.tl.locate(ed.playhead.min(total - 0.001)) {
            let key = (piece, (src_t * 20.0).round() / 20.0);
            if ed.last_req != Some(key) {
                ed.last_req = Some(key);
                ed.frame_gen += 1;
                ed.scrub_req = ed.drag.is_some();
                let src = &ed.tl.sources[ed.tl.pieces[piece].src];
                let (w, h) = crate::preview_video::preview_size(src.info.width, src.info.height, ed.preview_h);
                let _ = ed.req_tx.send((src.file.clone(), src_t, ed.frame_gen, w, h));
            }
        }
        if let Some((g, img)) = ed.frame.lock().unwrap().take()
            && g > ed.shown_gen
        {
            ed.shown_gen = g;
            match &mut ed.texture {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => ed.texture = Some(ui.ctx().load_texture("preview", img, egui::TextureOptions::LINEAR)),
            }
        }

        // ---------------- while scrubbing, the nearest timeline thumbnail stands in until the exact frame arrives
        let scrub_hint = if !ed.playing && ed.scrub_req && ed.shown_gen < ed.frame_gen {
            ed.tl.locate(ed.playhead.min(total - 0.001)).and_then(|(piece, src_t)| {
                let src = &ed.tl.sources[ed.tl.pieces[piece].src];
                let tex = ed.thumb_tex.get(&src.file)?;
                let [tw, th] = tex.resolution();
                let aspect = src.info.width.max(1) as f32 / src.info.height.max(1) as f32;
                let count = ((tw as f32 / (th as f32 * aspect).round().max(1.0)).round() as usize).max(1);
                let idx = ((src_t / src.info.duration.max(0.001) * count as f64) as usize).min(count - 1);
                let uv =
                    egui::Rect::from_min_max(egui::pos2(idx as f32 / count as f32, 0.0), egui::pos2((idx + 1) as f32 / count as f32, 1.0));
                Some((tex.id(), uv, aspect))
            })
        } else {
            None
        };

        // ---------------- timeline thumbnails: request any missing strips, upload finished ones
        for src in &ed.tl.sources {
            let mut map = ed.thumbs.lock().unwrap();
            if !map.contains_key(&src.file) {
                map.insert(src.file.clone(), None);
                let (file, dur, slot) = (src.file.clone(), src.info.duration, ed.thumbs.clone());
                let (w, h, max_side) = (src.info.width, src.info.height, ui.ctx().input(|i| i.max_texture_side));
                let (det, ctx) = (self.detect.clone(), ui.ctx().clone());
                std::thread::spawn(move || {
                    let tools = match det.lock().unwrap().clone() {
                        Some(Ok((t, _))) => t,
                        _ => return,
                    };
                    let count = ffmpeg::strip_count(dur, w, h, STRIP_H, max_side);
                    if let Ok(img) = ffmpeg::thumb_strip(&tools, &file, dur, count, STRIP_H) {
                        let ci = crate::preview_video::opaque_image(img.width() as usize, img.height() as usize, img.into_raw());
                        slot.lock().unwrap().insert(file, Some(ci));
                        ctx.request_repaint();
                    }
                });
            } else if !ed.thumb_tex.contains_key(&src.file)
                && let Some(Some(img)) = map.get_mut(&src.file).map(|o| o.take())
            {
                let tex = ui.ctx().load_texture(format!("thumbs:{}", src.file.display()), img, egui::TextureOptions::LINEAR);
                ed.thumb_tex.insert(src.file.clone(), tex);
            }
        }

        // ---------------- layout: main column + sidebar
        let avail = ui.available_width();
        let side_w = if avail < 1000.0 { 290.0 } else { SIDE_W };
        let main_w = avail - side_w - 24.0;
        let mut add_clicked = false;
        let folder = ed.export_game().unwrap_or_else(|| crate::config::DESKTOP_DIR.to_string());
        let export_to = format!("{EDITED_DIR} / {folder}");
        let mut piece_action: Option<(usize, i32)> = None;
        let mut export_cancel = false;
        let mut open_result: Option<(PathBuf, bool)> = None;

        egui::ScrollArea::vertical().id_salt("page_editor").auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(main_w);
                    // ---- preview
                    let max_h =
                        (ui.ctx().content_rect().height() - if has_overview(ed, total) { 440.0 } else { 418.0 }).clamp(200.0, 560.0);
                    let h = (main_w * 9.0 / 16.0).min(max_h);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(main_w, h), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 14.0, Color32::BLACK);
                    // decode at a size that suits the preview on screen: sharper on big windows
                    let px = rect.height() * ui.ctx().pixels_per_point();
                    let want_h = if px <= 400.0 {
                        360
                    } else if px <= 600.0 {
                        540
                    } else {
                        720
                    };
                    if want_h != ed.preview_h {
                        ed.preview_h = want_h;
                        ed.last_req = None; // fetch the current frame again at the new size
                    }
                    if let Some((tex, uv, aspect)) = scrub_hint {
                        let s = egui::vec2(aspect, 1.0);
                        let scale = (rect.height() / s.y).min(rect.width() / s.x);
                        let r = egui::Rect::from_center_size(rect.center(), s * scale);
                        ui.painter().image(tex, r, uv, Color32::WHITE);
                    } else if let Some(t) = &ed.texture {
                        let s = t.resolution_vec2();
                        let scale = (rect.height() / s.y).min(rect.width() / s.x);
                        let r = egui::Rect::from_center_size(rect.center(), s * scale);
                        egui::Image::new((t.id(), r.size()))
                            .corner_radius(if (r.width() - rect.width()).abs() < 2.0 { 14.0 } else { 0.0 })
                            .paint_at(ui, r);
                    }

                    // ---- transport
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::click());
                        let fill = if resp.hovered() { theme::accent() } else { theme::text() };
                        ui.painter().circle_filled(r.center(), 20.0, fill);
                        let glyph = if ed.playing { icon::PAUSE } else { icon::PLAY };
                        ui.painter().text(
                            r.center() + egui::vec2(if ed.playing { 0.0 } else { 1.0 }, 0.0),
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            theme::icon_fill(17.0),
                            theme::bg(),
                        );
                        if resp.on_hover_text("Play / pause (Space)").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            want.push("play");
                        }
                        ui.add_space(4.0);
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new(fmt_time(ed.playhead)).font(theme::semibold(15.0)).color(theme::text()));
                        ui.label(RichText::new(format!("/ {}", fmt_time(total))).size(15.0).color(theme::muted()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // zoom around the playhead, or the middle when it's out of view
                            let half = total / ed.zoom / 2.0;
                            let mid = ed.view_start + half;
                            let around = if (ed.playhead - mid).abs() <= half { ed.playhead } else { mid };
                            if theme::button(ui, None, "+", Kind::Grey, ed.zoom < max_zoom(total))
                                .on_hover_text("Zoom in on the timeline (Ctrl + scroll)")
                                .clicked()
                            {
                                zoom_timeline(ed, total, 2.0, around);
                            }
                            if theme::button(ui, None, "−", Kind::Grey, ed.zoom > 1.0).on_hover_text("Zoom out (Ctrl + scroll)").clicked()
                            {
                                zoom_timeline(ed, total, 0.5, around);
                            }
                            ui.add_space(6.0);
                            if ui.available_width() < 300.0 {
                                return; // narrow window: no room for the text
                            }
                            match (ed.mark_in, ed.mark_out) {
                                (Some(a), Some(b)) => {
                                    ui.label(
                                        RichText::new(format!("{:.1} s", (b - a).abs())).font(theme::semibold(13.0)).color(theme::text()),
                                    );
                                    ui.label(
                                        RichText::new(format!("Selection {} – {} ·", fmt_time(a.min(b)), fmt_time(a.max(b))))
                                            .size(13.0)
                                            .color(theme::muted()),
                                    );
                                }
                                (Some(a), None) => {
                                    ui.label(
                                        RichText::new(format!("IN at {} · press O to set OUT", fmt_time(a)))
                                            .size(13.0)
                                            .color(theme::muted()),
                                    );
                                }
                                (None, Some(b)) => {
                                    ui.label(
                                        RichText::new(format!("OUT at {} · press I to set IN", fmt_time(b)))
                                            .size(13.0)
                                            .color(theme::muted()),
                                    );
                                }
                                _ => {}
                            }
                        });
                    });

                    // ---- timeline card
                    ui.add_space(10.0);
                    egui::Frame::new()
                        .fill(theme::surface())
                        .corner_radius(14)
                        .inner_margin(egui::Margin { left: 16, right: 16, top: 12, bottom: 14 })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            timeline(ui, ed, total, &mut want);
                            ui.add_space(8.0);
                            let wide = ui.available_width() > 500.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                ui.set_min_height(36.0);
                                match (ed.mark_in, ed.mark_out) {
                                    (Some(a), Some(b)) => {
                                        let keep = format!("Keep {:.1} s", (b - a).abs());
                                        if theme::button(ui, Some(icon::CHECK), &keep, Kind::Accent, true)
                                            .on_hover_text("Keep only the selected part (double-click the selection)")
                                            .clicked()
                                        {
                                            want.push("keep");
                                        }
                                        if theme::button(ui, Some(icon::SCISSORS), "Cut it out", Kind::Grey, true)
                                            .on_hover_text("Remove the selected part (Delete)")
                                            .clicked()
                                        {
                                            want.push("cut");
                                        }
                                    }
                                    (None, None) => {
                                        ui.label(RichText::new("Drag to select").size(13.0).color(theme::muted()));
                                    }
                                    _ => {}
                                }
                                if (ed.mark_in.is_some() || ed.mark_out.is_some())
                                    && theme::icon_button(ui, icon::X, "Clear the selection (Esc)", Kind::Grey, true).clicked()
                                {
                                    want.push("clear");
                                }
                                if wide {
                                    // on the right, where they stay put when a selection comes and goes
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        trim_button(ui, false, &mut want);
                                        trim_button(ui, true, &mut want);
                                    });
                                } else {
                                    trim_button(ui, true, &mut want);
                                    trim_button(ui, false, &mut want);
                                }
                            });
                        });
                });

                // ---------------- sidebar
                let mut side = |ui: &mut egui::Ui| {
                    ui.set_width(side_w);
                    let tracks = ed.tl.audio_tracks();
                    ed.volumes.resize(tracks.len(), 1.0);
                    ed.muted_from.resize(tracks.len(), None);

                    // export
                    theme::card(ui, |ui| {
                        theme::card_title(ui, "Export");
                        #[derive(Clone, PartialEq)]
                        enum P {
                            Original,
                            Discord,
                            Custom,
                        }
                        let mut p = match ed.preset {
                            Preset::Original => P::Original,
                            Preset::Mb(_) => P::Discord,
                            _ => P::Custom,
                        };
                        if theme::segmented_on_card(
                            ui,
                            &mut p,
                            &[(P::Original, "Original".into()), (P::Discord, "Discord".into()), (P::Custom, "Custom".into())],
                        ) {
                            ed.preset = match p {
                                P::Original => Preset::Original,
                                P::Discord => Preset::Mb(DISCORD_MB),
                                P::Custom => Preset::Custom,
                            };
                            if p != P::Custom {
                                ed.fast_copy = false;
                            }
                        }
                        match p {
                            P::Original => {
                                ui.label(RichText::new("Quality").color(theme::muted()));
                                theme::segmented_on_card(
                                    ui,
                                    &mut ed.quality,
                                    &[(18, "High".into()), (23, "Good".into()), (28, "Small".into())],
                                );
                            }
                            P::Discord => {}
                            P::Custom => {
                                theme::checkbox(ui, &mut ed.fast_copy, "Fast (cuts are less exact)");
                                ui.add_enabled_ui(!ed.fast_copy, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Target size").color(theme::muted()));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.add(egui::DragValue::new(&mut ed.custom_mb).range(1.0..=4000.0).suffix(" MB"));
                                        });
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Resolution").color(theme::muted()));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            egui::ComboBox::from_id_salt("eh")
                                                .width(120.0)
                                                .selected_text(if ed.height == 0 { "Source".into() } else { format!("{}p", ed.height) })
                                                .show_ui(ui, |ui| {
                                                    for h in [0, 1440, 1080, 720, 480] {
                                                        ui.selectable_value(
                                                            &mut ed.height,
                                                            h,
                                                            if h == 0 { "Source".into() } else { format!("{h}p") },
                                                        );
                                                    }
                                                });
                                        });
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Frame rate").color(theme::muted()));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            egui::ComboBox::from_id_salt("ef")
                                                .width(120.0)
                                                .selected_text(if ed.fps == 0 { "Source".into() } else { format!("{} fps", ed.fps) })
                                                .show_ui(ui, |ui| {
                                                    for f in [0, 60, 30] {
                                                        ui.selectable_value(
                                                            &mut ed.fps,
                                                            f,
                                                            if f == 0 { "Source".into() } else { format!("{f} fps") },
                                                        );
                                                    }
                                                });
                                        });
                                    });
                                });
                            }
                        }
                        let size = match ed.preset {
                            _ if ed.fast_copy => {
                                // the video is copied as it is, so the clips' own bitrates tell
                                let mb = ed.tl.pieces.iter().map(|pc| {
                                    let s = &ed.tl.sources[pc.src].info;
                                    s.size_bytes as f64 / s.duration.max(0.1) * pc.len() / 1e6
                                });
                                Some(format!("≈ {:.0} MB", mb.sum::<f64>().max(1.0)))
                            }
                            Preset::Mb(m) => Some(format!("≤ {m:.0} MB")),
                            _ => None,
                        };
                        if let Some(size) = size {
                            theme::kv(ui, "Size", size);
                        }
                        if tracks.len() > 1 {
                            ui.add_enabled_ui(!ed.fast_copy, |ui| {
                                theme::checkbox(ui, &mut ed.separate_tracks, "Keep separate audio tracks")
                            })
                            .inner
                            .on_hover_text("Track 1 is always the mix; the separate tracks follow it.");
                        }

                        let st = ed.export.lock().unwrap();
                        let label =
                            if ed.tl.used_files().len() > 1 { "Delete the original clips after" } else { "Delete the original after" };
                        ui.add_enabled_ui(!st.running, |ui| theme::checkbox(ui, &mut self.cfg.copy_export, "Copy to clipboard"))
                            .inner
                            .on_hover_text("Puts the finished video on your clipboard, ready to paste in a chat or folder.");
                        ui.add_enabled_ui(!st.running, |ui| theme::checkbox(ui, &mut self.cfg.delete_original, label))
                            .inner
                            .on_hover_text("Moves it to the Recycle Bin once the export is saved.");
                        if st.running {
                            ui.add_space(4.0);
                            theme::kv(ui, "Exporting", format!("{:.0}%", st.progress * 100.0));
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::ProgressBar::new(st.progress).desired_width(ui.available_width() - 48.0).fill(theme::accent()),
                                );
                                if theme::icon_button(ui, icon::X, "Cancel the export", Kind::Grey, true).clicked() {
                                    export_cancel = true;
                                }
                            });
                        } else {
                            ui.add_space(2.0);
                            if theme::wide_button(ui, icon::EXPORT, "Export").clicked() {
                                export_click = Some(false);
                            }
                            ui.horizontal(|ui| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let link = RichText::new("Save as…").font(theme::semibold(13.0)).color(theme::accent());
                                    if ui
                                        .add(egui::Label::new(link).sense(egui::Sense::click()))
                                        .on_hover_text("Export, but pick the folder and name")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        export_click = Some(true);
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        let to = RichText::new(format!("{}  {export_to}", icon::FOLDER)).size(13.0).color(theme::muted());
                                        ui.add(egui::Label::new(to).truncate());
                                    });
                                });
                            });
                            // an earlier export of another clip says nothing about this one
                            let result = st.result.as_ref().filter(|_| ed.export_of.as_ref() == ed.tl.sources.first().map(|s| &s.file));
                            match result {
                                Some(Ok(p)) => {
                                    let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                                    ui.add_space(4.0);
                                    let done = if matches!(st.copied, Some(Ok(()))) { "Saved and copied" } else { "Saved" };
                                    let saved = format!("{}  {done} · {}", icon::CHECK_CIRCLE, fmt_size(size));
                                    ui.label(RichText::new(saved).size(13.0).color(theme::accent())).on_hover_text(p.display().to_string());
                                    if let Some(Err(e)) = &st.copied {
                                        ui.label(RichText::new("Couldn't copy it").size(13.0).color(theme::amber())).on_hover_text(e);
                                    }
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if theme::button(ui, Some(icon::PLAY), "Play", Kind::Grey, true).clicked() {
                                            open_result = Some((p.clone(), false));
                                        }
                                        if theme::button(ui, Some(icon::FOLDER), "Show", Kind::Grey, true).clicked() {
                                            open_result = Some((p.clone(), true));
                                        }
                                        if theme::button(ui, Some(icon::COPY), "Copy", Kind::Grey, true)
                                            .on_hover_text("Copy the clip")
                                            .clicked()
                                        {
                                            copy_result = Some(p.clone());
                                        }
                                    });
                                }
                                Some(Err(e)) => {
                                    ui.label(RichText::new(format!("{}  Export failed", icon::WARNING)).color(theme::red_text()))
                                        .on_hover_text(e.as_str());
                                }
                                None => {}
                            }
                        }
                    });

                    // audio
                    if !tracks.is_empty() {
                        ui.add_space(16.0);
                        theme::card(ui, |ui| {
                            theme::card_title(ui, "Audio");
                            ui.add_space(2.0);
                            for (k, name) in tracks.iter().enumerate() {
                                let muted = ed.volumes[k] <= 0.0;
                                ui.horizontal(|ui| {
                                    let kind = if muted { Kind::Dark } else { Kind::Grey };
                                    let r = theme::icon_button(
                                        ui,
                                        if muted { icon::SPEAKER_X } else { icon::SPEAKER },
                                        if muted { "Unmute" } else { "Mute" },
                                        kind,
                                        !ed.fast_copy,
                                    );
                                    if r.clicked() {
                                        if muted {
                                            ed.volumes[k] = ed.muted_from[k].take().filter(|v| *v > 0.0).unwrap_or(1.0);
                                        } else {
                                            ed.muted_from[k] = Some(ed.volumes[k]);
                                            ed.volumes[k] = 0.0;
                                        }
                                    }
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        let val = if muted {
                                            RichText::new("Muted").color(theme::amber())
                                        } else {
                                            RichText::new(format!("{:.0}%", ed.volumes[k] * 100.0)).color(theme::muted())
                                        };
                                        theme::kv(ui, name, val.size(13.0));
                                        ui.spacing_mut().slider_width = ui.available_width() - 4.0;
                                        let mut pct = ed.volumes[k] * 100.0;
                                        if ui
                                            .add_enabled(!ed.fast_copy, egui::Slider::new(&mut pct, 0.0..=200.0).show_value(false))
                                            .changed()
                                        {
                                            ed.volumes[k] = pct / 100.0;
                                            ed.muted_from[k] = None; // a manual change replaces the remembered volume
                                        }
                                    });
                                });
                            }
                            if ed.fast_copy {
                                ui.label(RichText::new("Fast export keeps the audio as it is.").size(12.0).color(theme::muted()));
                            }
                        });
                    }

                    // clips on the timeline
                    ui.add_space(16.0);
                    theme::card(ui, |ui| {
                        ui.horizontal(|ui| {
                            theme::card_title(ui, "Clips on timeline");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if theme::icon_button(ui, icon::PLUS, "Add another clip to the end", Kind::Grey, true).clicked() {
                                    add_clicked = true;
                                }
                            });
                        });
                        for (i, p) in ed.tl.pieces.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, piece_color(p.src));
                                let name = super::record::clip_title(&ed.tl.sources[p.src].file);
                                ui.label(
                                    RichText::new(format!("{name}  {}–{}", fmt_time(p.start), fmt_time(p.end)))
                                        .size(12.5)
                                        .color(theme::subtle()),
                                );
                                if ed.tl.pieces.len() > 1 {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button(icon::X).on_hover_text("Remove").clicked() {
                                            piece_action = Some((i, 0));
                                        }
                                        if ui.small_button("▼").on_hover_text("Move later").clicked() {
                                            piece_action = Some((i, 1));
                                        }
                                        if ui.small_button("▲").on_hover_text("Move earlier").clicked() {
                                            piece_action = Some((i, -1));
                                        }
                                    });
                                }
                            });
                        }
                    });
                };
                ui.add_space(16.0);
                ui.vertical(|ui| side(ui));
            });
        });

        let ed = &mut self.ed;
        match piece_action {
            Some((i, -1)) => ed.tl.move_piece(i, true),
            Some((i, 1)) => ed.tl.move_piece(i, false),
            Some((i, _)) => ed.tl.delete_piece(i),
            None => {}
        }
        if piece_action.is_some() {
            ed.last_req = None;
        }
        if export_cancel {
            editor::cancel(&ed.export);
        }
        if let Some((p, show)) = open_result {
            if show { reveal_path(&p) } else { open_path(&p) }
        }

        // ---------------- apply actions
        let total = ed.tl.duration();
        for w in want {
            let ph = ed.playhead;
            match w {
                "play" => {
                    if ed.playhead >= total - 0.01 {
                        ed.playhead = 0.0;
                    }
                    ed.playing = !ed.playing;
                    ed.audio = None;
                    ed.video = None;
                    if ed.playing {
                        let det = self.detect.lock().unwrap().clone();
                        if let Some(Ok((tools, _))) = det {
                            // Audio for the rest of the timeline from the playhead, with export volumes.
                            let mut segs = Vec::new();
                            let mut vsegs = Vec::new();
                            if let Some((first, src_t)) = ed.tl.locate(ed.playhead) {
                                let offsets = ed.tl.piece_offsets();
                                for (i, p) in ed.tl.pieces.iter().enumerate().skip(first) {
                                    let src = &ed.tl.sources[p.src];
                                    let start = if i == first { src_t } else { p.start };
                                    let tracks = (0..src.info.audio_tracks.len())
                                        .map(|k| (k, ed.volumes.get(k).copied().unwrap_or(1.0)))
                                        .filter(|(_, v)| *v > 0.0)
                                        .collect();
                                    segs.push(crate::preview_audio::Seg { file: src.file.clone(), start, len: p.end - start, tracks });
                                    // smooth picture: decode continuously from the playhead
                                    vsegs.push(crate::preview_video::Seg {
                                        file: src.file.clone(),
                                        start,
                                        len: p.end - start,
                                        tl_start: offsets[i] + (start - p.start),
                                        src_w: src.info.width,
                                        src_h: src.info.height,
                                    });
                                }
                            }
                            ed.video = Some(crate::preview_video::VideoPreview::start(&tools, vsegs, ed.preview_h, ui.ctx().clone()));
                            match crate::preview_audio::AudioPreview::start(&tools, segs, ed.playhead) {
                                Ok(a) => ed.audio = Some(a),
                                Err(e) => self.log.push((Instant::now(), format!("Preview audio unavailable: {e}"), true)),
                            }
                        }
                    }
                }
                "in" => {
                    ed.mark_in = Some(ph);
                    if ed.mark_out.is_some_and(|o| o <= ph) {
                        ed.mark_out = None; // IN set past OUT: start a new selection
                    }
                }
                "out" => {
                    ed.mark_out = Some(ph);
                    if ed.mark_in.is_some_and(|i| i >= ph) {
                        ed.mark_in = None;
                    }
                }
                "cut" => {
                    if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
                        ed.tl.remove_range(a, b);
                        ed.playhead = a.min(b);
                        ed.mark_in = None;
                        ed.mark_out = None;
                    }
                }
                "keep" => {
                    if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
                        let (a, b) = (a.min(b), a.max(b));
                        ed.tl.remove_range(b, total);
                        ed.tl.remove_range(0.0, a);
                        ed.playhead = 0.0;
                        ed.mark_in = None;
                        ed.mark_out = None;
                    }
                }
                "trim_start" => {
                    ed.tl.remove_range(0.0, ph);
                    ed.playhead = 0.0;
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
                "trim_end" => {
                    ed.tl.remove_range(ph, total);
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
                "clear" => {
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
                "undo" => ed.tl.undo(),
                "redo" => ed.tl.redo(),
                _ => {}
            }
            if w != "play" && w != "in" && w != "out" && w != "clear" {
                ed.playing = false; // the timeline changed under the playback
            }
            ed.last_req = None;
        }
        if !ed.playing {
            ed.audio = None;
            ed.video = None;
        }

        if let Some(ask) = export_click {
            self.export(ui.ctx(), ask);
        }
        if rename_click && let Some(s) = self.ed.tl.sources.first() {
            let f = s.file.clone();
            self.start_rename(&f);
        }
        if let Some(p) = copy_result {
            self.copy_clips(&[p]);
        }
        if add_clicked && let Some(files) = rfd::FileDialog::new().add_filter("Video", &["mp4", "mkv", "mov", "webm", "ts"]).pick_files() {
            self.open_in_editor(&files, true);
        }
    }

    /// The editor's part of the top bar: back, the clip's name, undo and redo.
    pub(super) fn ui_editor_header(&mut self, ui: &mut egui::Ui) {
        let mut click = None;
        if theme::icon_button(ui, icon::REDO, "Redo (Ctrl+Y)", Kind::Dark, self.ed.tl.can_redo()).clicked() {
            click = Some("redo");
        }
        if theme::icon_button(ui, icon::UNDO, "Undo (Ctrl+Z)", Kind::Dark, self.ed.tl.can_undo()).clicked() {
            click = Some("undo");
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            if theme::icon_button(ui, icon::BACK, "Back to clips (Esc)", Kind::Grey, true).clicked() {
                click = Some("back");
            }
            ui.add_space(4.0);
            let srcs = &self.ed.tl.sources;
            let label = |text: String| egui::Label::new(RichText::new(text).font(theme::display(20.0)).color(theme::text()));
            if srcs.len() != 1 {
                let names: Vec<String> =
                    srcs.iter().map(|s| s.file.file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
                ui.add(label(format!("{} clips joined", srcs.len())).truncate()).on_hover_text(names.join("\n"));
                return;
            }
            let (file, i) = (&srcs[0].file, &srcs[0].info);
            // the tags read when the clip was opened: they don't change when it's renamed
            let tags = crate::thumbs::Tags { game: i.game.clone(), source: i.source.clone() };
            let when = super::record::subtitle_with(Some(tags), file);
            // room for the pencil and, if the window is wide enough, the date
            let when_w = ui.painter().layout_no_wrap(when.clone(), theme::regular(13.0), theme::muted()).size().x + 16.0;
            let room = ui.available_width() - 28.0;
            let show_when = room - when_w > 140.0;
            let title_w = if show_when { room - when_w } else { room };
            let title = super::record::clip_title(file);
            let w = ui.painter().layout_no_wrap(title.clone(), theme::display(20.0), theme::text()).size().x;
            let r = ui
                .add_sized([w.ceil().min(title_w).max(1.0), 28.0], label(title).truncate().sense(egui::Sense::click()))
                .on_hover_text(format!("Click to rename\n{}×{} · {:.0} fps", i.width, i.height, i.fps))
                .on_hover_cursor(egui::CursorIcon::Text);
            let pencil = ui
                .add(egui::Label::new(RichText::new(icon::PENCIL).size(15.0).color(theme::muted())).sense(egui::Sense::click()))
                .on_hover_text("Rename this clip")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked() || pencil.clicked() {
                click = Some("rename");
            }
            if show_when {
                ui.add_space(4.0);
                ui.label(RichText::new(when).size(13.0).color(theme::muted()));
            }
        });
        if click.is_some() {
            self.ed.header_click = click;
        }
    }

    /// Export with the chosen settings, into the game's folder in `Edited`. `ask` = let the user
    /// pick the place and name instead.
    fn export(&mut self, ctx: &egui::Context, ask: bool) {
        let ed = &mut self.ed;
        if ed.tl.pieces.is_empty() {
            return;
        }
        let first = &ed.tl.sources[ed.tl.pieces[0].src].file;
        let game = ed.export_game();
        let dir = make_game_folder(&self.cfg.output_dir.join(EDITED_DIR), game.as_deref());
        let mut out = free_export_path(&dir, first);
        if ask {
            let name = out.file_name().unwrap_or_default().to_string_lossy().to_string();
            let Some(p) = rfd::FileDialog::new().set_directory(&dir).set_file_name(name).add_filter("MP4", &["mp4"]).save_file() else {
                let _ = std::fs::remove_dir(&dir); // cancelled: only goes away if it's empty
                return;
            };
            out = p;
        }
        // FFmpeg can't read and replace a file at the same time: the clip would be lost
        let same = |f: &Path| f == out || matches!((f.canonicalize(), out.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if ed.tl.sources.iter().any(|s| same(&s.file)) {
            return self.msg("That's the clip you're editing. Pick another name for the export.", true);
        }
        let det = self.detect.lock().unwrap().clone();
        if let Some(Ok((tools, encs))) = det {
            // Exports default to H.264 so they play everywhere (Discord, phones).
            let encoder = ffmpeg::best_encoder(&encs, ffmpeg::Codec::H264).unwrap_or("libx264".into());
            let opts = ExportOpts {
                out,
                encoder,
                size: match ed.preset {
                    Preset::Original => SizeMode::Quality(ed.quality),
                    Preset::Mb(m) => SizeMode::TargetMb(m),
                    Preset::Custom => SizeMode::TargetMb(ed.custom_mb),
                },
                // never blown up past the source, same as the Export card says
                height: if ed.preset == Preset::Custom { ed.height.min(ed.tl.sources[0].info.height) } else { 0 },
                fps: if ed.preset == Preset::Custom { ed.fps } else { 0 },
                volumes: ed.volumes.clone(),
                separate_tracks: ed.separate_tracks,
                audio_kbps: self.cfg.audio_bitrate_k.min(160),
                fast_copy: ed.fast_copy,
                game,
                source: ed.tl.sources[ed.tl.pieces[0].src].info.source.clone(),
                copy_after: self.cfg.copy_export,
                delete_after: if self.cfg.delete_original { ed.tl.used_files() } else { Vec::new() },
            };
            ed.export_of = ed.tl.sources.first().map(|s| s.file.clone());
            editor::start_export(&tools, &ed.tl, opts, ed.export.clone(), ctx.clone());
        }
    }
}

impl EditorUi {
    /// The game whose folder an export goes in: the one the Clips tab lists the clip under.
    fn export_game(&self) -> Option<String> {
        let src = &self.tl.sources[self.tl.pieces.first()?.src];
        let tags = crate::thumbs::Tags { game: src.info.game.clone(), source: src.info.source.clone() };
        clips::clip_game(Some(tags), &src.file)
    }
}

/// The name for an export of `clip` in `dir`: "Deadlock_<date>_<time>_edit.mp4", or "Deadlock
/// (2)_…" and so on when that's taken, so an export never replaces an earlier one. The number goes
/// with the name because the end has to stay readable as the clip's date and time.
fn free_export_path(dir: &Path, clip: &Path) -> PathBuf {
    let stem = clip.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let stem = stem.split("_edit").next().unwrap_or(&stem);
    let name = super::record::parse_clip_name(Path::new(&format!("{stem}.mp4"))).name;
    let stamp = &stem[name.len()..];
    // an export of "Deadlock (2)" is the next number, not "Deadlock (2) (2)"
    let base = name
        .strip_suffix(')')
        .and_then(|n| n.rsplit_once(" ("))
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or(name.as_str(), |(b, _)| b);
    let mut out = dir.join(format!("{name}{stamp}_edit.mp4"));
    let mut n = 2;
    while out.exists() {
        out = dir.join(format!("{base} ({n}){stamp}_edit.mp4"));
        n += 1;
    }
    out
}

/// "Trim start" / "Trim end": remove everything before / after the playhead.
fn trim_button(ui: &mut egui::Ui, start: bool, want: &mut Vec<&str>) {
    let (glyph, label, tip, action) = if start {
        (icon::TRIM_START, "Trim start", "Remove everything before the playhead", "trim_start")
    } else {
        (icon::TRIM_END, "Trim end", "Remove everything after the playhead", "trim_end")
    };
    if theme::button(ui, Some(glyph), label, Kind::Grey, true).on_hover_text(tip).clicked() {
        want.push(action);
    }
}

fn piece_color(src: usize) -> Color32 {
    // told apart from each other, so the same in every theme
    [
        Color32::from_rgb(0x5B, 0x9D, 0xF5),
        Color32::from_rgb(0xE8, 0xB2, 0x3A),
        Color32::from_rgb(0x4F, 0xB8, 0x74),
        Color32::from_rgb(0xB0, 0x78, 0xEE),
    ][src % 4]
}

/// How far the timeline zooms in: never below `MIN_VIEW` seconds across.
fn max_zoom(total: f64) -> f64 {
    (total / MIN_VIEW).max(1.0)
}

/// Multiply the zoom by `factor`, keeping the time `around` where it is on screen. 0 = zoom all
/// the way out.
fn zoom_timeline(ed: &mut EditorUi, total: f64, factor: f64, around: f64) {
    let old = total / ed.zoom;
    ed.zoom = (ed.zoom * factor).clamp(1.0, max_zoom(total));
    let new = total / ed.zoom;
    let at = (around - ed.view_start) / old.max(1e-9);
    ed.view_start = (around - at * new).clamp(0.0, total - new);
}

/// Zoomed timelines have the overview strip. Long clips always do, as a hint that they can zoom.
fn has_overview(ed: &EditorUi, total: f64) -> bool {
    ed.zoom > 1.0 || total > 60.0
}

/// The strip above a zoomed timeline: which part of the whole is in view. Drag it to move.
fn overview(ui: &mut egui::Ui, ed: &mut EditorUi, total: f64) {
    let (full, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 14.0), egui::Sense::click_and_drag());
    let bar =
        egui::Rect::from_min_max(egui::pos2(full.left() + 7.0, full.top() + 2.0), egui::pos2(full.right() - 7.0, full.bottom() - 2.0));
    let x_of = |t: f64| bar.left() + (t / total) as f32 * bar.width();
    let len = total / ed.zoom;
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let t = ((pos.x - bar.left()) / bar.width()) as f64 * total;
        ed.view_start = (t - len / 2.0).clamp(0.0, total - len);
    }
    let p = ui.painter();
    p.rect_filled(bar, 5.0, theme::bg());
    if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
        let r = egui::Rect::from_x_y_ranges(x_of(a.min(b))..=x_of(a.max(b)), bar.y_range());
        p.rect_filled(r, 2.0, theme::accent().gamma_multiply(0.35));
    }
    let (l, r) = (x_of(ed.view_start), x_of(ed.view_start + len));
    let mid = ((l + r) / 2.0).clamp(bar.left() + 9.0, bar.right() - 9.0);
    let half = ((r - l) / 2.0).max(9.0); // always wide enough to grab
    let view = egui::Rect::from_x_y_ranges((mid - half)..=(mid + half), bar.y_range());
    let on = resp.hovered() || resp.dragged();
    p.rect(
        view,
        5.0,
        theme::muted().gamma_multiply(if on { 0.55 } else { 0.35 }),
        egui::Stroke::new(1.0, theme::muted()),
        egui::StrokeKind::Inside,
    );
    p.vline(x_of(ed.playhead), bar.y_range(), egui::Stroke::new(1.5, theme::text()));
    resp.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("The part of the clip shown below. Drag to move.");
}

/// Ruler + thumbnail track with the selection, handles and playhead. Handles all mouse input.
fn timeline(ui: &mut egui::Ui, ed: &mut EditorUi, total: f64, want: &mut Vec<&str>) {
    // Cuts and undo change the length: keep the zoom and view inside it.
    ed.zoom = ed.zoom.clamp(1.0, max_zoom(total));
    ed.view_start = ed.view_start.clamp(0.0, total - total / ed.zoom);
    if has_overview(ed, total) {
        overview(ui, ed, total);
    }
    let ruler_h = 18.0;
    let bar_h = 72.0;
    let (full, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ruler_h + 6.0 + bar_h), egui::Sense::click_and_drag());
    let rect =
        egui::Rect::from_min_max(egui::pos2(full.left() + 7.0, full.top() + ruler_h + 6.0), egui::pos2(full.right() - 7.0, full.bottom()));
    let painter = ui.painter_at(full.expand(2.0));

    // Ctrl + scroll zooms around the mouse, Shift + scroll moves along the timeline.
    if let Some(pos) = resp.hover_pos() {
        let (zoom, pan) = ui.input(|i| (i.zoom_delta() as f64, i.smooth_scroll_delta().x as f64));
        let len = total / ed.zoom;
        if zoom != 1.0 {
            let t = ed.view_start + ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * len;
            zoom_timeline(ed, total, zoom, t);
        } else if pan != 0.0 {
            ed.view_start = (ed.view_start - pan / rect.width() as f64 * len).clamp(0.0, total - len);
        }
    }
    let view_len = (total / ed.zoom).max(0.001);
    if ed.drag.is_some() && ed.zoom > 1.0 {
        // dragging past an edge scrolls the timeline, faster the further out
        if let Some(pos) = resp.interact_pointer_pos() {
            let over = (pos.x - rect.right()).max(0.0) + (pos.x - rect.left()).min(0.0);
            if over != 0.0 {
                let dt = ui.input(|i| i.stable_dt).min(0.05) as f64;
                let speed = (over as f64 / 40.0).clamp(-3.0, 3.0) * view_len;
                ed.view_start = (ed.view_start + speed * dt).clamp(0.0, total - view_len);
                ui.ctx().request_repaint();
            }
        }
    } else if ed.playhead != ed.last_playhead && !(ed.view_start..=ed.view_start + view_len).contains(&ed.playhead) {
        // the playhead moved out of view (playback, arrow keys, a cut): follow it
        let lead = if ed.playing { 0.05 } else { 0.5 };
        ed.view_start = (ed.playhead - view_len * lead).clamp(0.0, total - view_len);
    }
    ed.last_playhead = ed.playhead;
    let start = ed.view_start;
    let x_of = |t: f64| rect.left() + ((t - start) / view_len * rect.width() as f64) as f32;
    let t_of = |x: f32| (start + ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * view_len).clamp(0.0, total);
    let in_view = |x: f32| x >= rect.left() - 0.5 && x <= rect.right() + 0.5;

    // ruler
    let steps = [0.1, 0.2, 0.5, 1.0, 2.0, 3.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    let step = steps.iter().copied().find(|s| (s / view_len) as f32 * rect.width() >= 64.0).unwrap_or(1200.0);
    let first = (start / step - 1e-6).ceil().max(0.0) as u64;
    let last = ((start + view_len) / step + 1e-6).floor() as u64;
    for n in first..=last {
        let t = n as f64 * step;
        let x = x_of(t);
        let label = if step < 1.0 {
            format!("{}:{:04.1}", (t / 60.0) as u64, t % 60.0)
        } else {
            format!("{}:{:02}", (t / 60.0) as u64, (t % 60.0) as u64)
        };
        let anchor = if x - rect.left() < 16.0 {
            egui::Align2::LEFT_TOP
        } else if rect.right() - x < 16.0 {
            egui::Align2::RIGHT_TOP
        } else {
            egui::Align2::CENTER_TOP
        };
        painter.text(egui::pos2(x, full.top()), anchor, label, theme::regular(11.0), theme::muted());
        painter.line_segment([egui::pos2(x, full.top() + 15.0), egui::pos2(x, rect.top() - 2.0)], egui::Stroke::new(1.0, theme::border2()));
    }

    // track: thumbnails per piece
    painter.rect_filled(rect, 10.0, Color32::BLACK);
    let offsets = ed.tl.piece_offsets();
    let track_painter = painter.with_clip_rect(rect);
    for (i, p) in ed.tl.pieces.iter().enumerate() {
        let r = egui::Rect::from_x_y_ranges(x_of(offsets[i])..=x_of(offsets[i] + p.len()), rect.y_range());
        let src = &ed.tl.sources[p.src];
        if let Some(tex) = ed.thumb_tex.get(&src.file) {
            // Tile thumbnails at their real aspect ratio (never stretched): each tile shows the
            // strip frame nearest to the time at its centre.
            let d = src.info.duration.max(0.001);
            let [tw, th] = tex.resolution();
            let aspect = src.info.width.max(1) as f32 / src.info.height.max(1) as f32;
            let frame_px = (th as f32 * aspect).round().max(1.0);
            let count = ((tw as f32 / frame_px).round() as usize).max(1);
            let tile_w = (r.height() * aspect).max(8.0);
            let piece_painter = track_painter.with_clip_rect(r.intersect(rect));
            // start at the first tile that's in view
            let mut x = r.left() + ((rect.left() - r.left()).max(0.0) / tile_w).floor() * tile_w;
            while x < r.right().min(rect.right()) {
                let center_x = (x + tile_w / 2.0).min(r.right());
                let t_src = p.start + ((center_x - r.left()) / r.width().max(1.0)) as f64 * p.len();
                let idx = ((t_src / d * count as f64) as usize).min(count - 1);
                let uv =
                    egui::Rect::from_min_max(egui::pos2(idx as f32 / count as f32, 0.0), egui::pos2((idx + 1) as f32 / count as f32, 1.0));
                piece_painter.image(
                    tex.id(),
                    egui::Rect::from_min_size(egui::pos2(x, r.top()), egui::vec2(tile_w, r.height())),
                    uv,
                    Color32::WHITE,
                );
                x += tile_w;
            }
        } else {
            track_painter.rect_filled(r, 0.0, theme::raised());
        }
        if ed.tl.sources.len() > 1 {
            let strip = egui::Rect::from_x_y_ranges(r.x_range(), (r.bottom() - 3.0)..=r.bottom());
            track_painter.rect_filled(strip, 0.0, piece_color(p.src));
        }
        if i > 0 {
            track_painter.line_segment([r.left_top(), r.left_bottom()], egui::Stroke::new(2.0, Color32::BLACK));
        }
    }

    // selection: dim the outside, accent-coloured frame + handles
    let accent = theme::accent();
    if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
        let (xa, xb) = (x_of(a.min(b)), x_of(a.max(b)));
        track_painter.rect_filled(egui::Rect::from_x_y_ranges(rect.left()..=xa, rect.y_range()), 0.0, theme::scrim(0.72));
        track_painter.rect_filled(egui::Rect::from_x_y_ranges(xb..=rect.right(), rect.y_range()), 0.0, theme::scrim(0.72));
        track_painter.rect_stroke(
            egui::Rect::from_x_y_ranges(xa..=xb, rect.y_range()),
            6.0,
            egui::Stroke::new(3.0, accent),
            egui::StrokeKind::Inside,
        );
    }
    for (m, left) in [(ed.mark_in, true), (ed.mark_out, false)] {
        if let Some(t) = m
            && in_view(x_of(t))
        {
            let x = x_of(t);
            let h = egui::Rect::from_x_y_ranges((x - 7.0)..=(x + 7.0), rect.y_range());
            let cr =
                if left { egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 } } else { egui::CornerRadius { nw: 0, sw: 0, ne: 6, se: 6 } };
            painter.rect_filled(h, cr, accent);
            painter.rect_filled(egui::Rect::from_center_size(h.center(), egui::vec2(2.0, 22.0)), 1.0, theme::bg());
        }
    }
    painter.rect_stroke(rect, 10.0, egui::Stroke::new(1.0, theme::border2()), egui::StrokeKind::Outside);

    // hover guide
    if let Some(hp) = resp.hover_pos()
        && ed.drag.is_none()
        && rect.x_range().contains(hp.x)
    {
        painter.line_segment(
            [egui::pos2(hp.x, rect.top()), egui::pos2(hp.x, rect.bottom())],
            egui::Stroke::new(1.0, Color32::from_white_alpha(80)),
        );
        let tag = fmt_time(t_of(hp.x));
        let g = painter.layout_no_wrap(tag, theme::semibold(11.0), theme::text());
        let r = egui::Align2::CENTER_BOTTOM.anchor_size(egui::pos2(hp.x, rect.bottom() - 4.0), g.size() + egui::vec2(10.0, 4.0));
        painter.rect_filled(r, 5.0, theme::scrim(0.85));
        painter.galley(r.min + egui::vec2(5.0, 2.0), g, theme::text());
    }
    // playhead with a knob in the ruler
    let px = x_of(ed.playhead);
    if in_view(px) {
        painter.line_segment([egui::pos2(px, rect.top() - 4.0), egui::pos2(px, rect.bottom())], egui::Stroke::new(2.0, theme::text()));
        painter.circle_filled(egui::pos2(px, rect.top() - 5.0), 5.0, theme::text());
    }

    // Mouse on the timeline:
    //   click                      → move the playhead
    //   drag across the thumbnails → select a region (sets IN/OUT)
    //   drag the playhead / ruler  → scrub
    //   drag an accent-coloured handle        → adjust it
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        ed.playhead = t_of(pos.x);
        ed.playing = false;
    }
    // Double-click inside the selection keeps only that part (Ctrl+Z undoes).
    if resp.double_clicked()
        && let (Some(pos), Some(a), Some(b)) = (resp.interact_pointer_pos(), ed.mark_in, ed.mark_out)
    {
        let t = t_of(pos.x);
        if t >= a.min(b) && t <= a.max(b) && rect.y_range().contains(pos.y) {
            want.push("keep");
        }
    }
    if resp.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let dist = |m: Option<f64>| m.map(|t| (origin.x - x_of(t)).abs()).unwrap_or(f32::MAX);
        let (din, dout) = (dist(ed.mark_in), dist(ed.mark_out));
        let grab = 12.0;
        let on_playhead = (x_of(ed.playhead) - origin.x).abs() <= 8.0;
        let on_ruler = origin.y < rect.top();
        ed.drag = Some(if !on_ruler && din <= grab && din <= dout {
            Drag::In
        } else if !on_ruler && dout <= grab {
            Drag::Out
        } else if on_playhead || on_ruler {
            Drag::Playhead
        } else {
            Drag::Select { anchor: t_of(origin.x) }
        });
        ed.playing = false;
    }
    let min_gap = 1.0 / ed.tl.sources[0].info.fps.max(1.0);
    if let (Some(d), true, Some(pos)) = (ed.drag, resp.dragged(), resp.interact_pointer_pos()) {
        let t = t_of(pos.x);
        match d {
            Drag::Playhead => ed.playhead = t,
            // IN can't pass OUT (and vice versa); keep at least one frame between them.
            Drag::In => {
                let t = match ed.mark_out {
                    Some(o) => t.min(o - min_gap).max(0.0),
                    None => t,
                };
                ed.mark_in = Some(t);
                ed.playhead = t;
            }
            Drag::Out => {
                let t = match ed.mark_in {
                    Some(i) => t.max(i + min_gap).min(total),
                    None => t,
                };
                ed.mark_out = Some(t);
                ed.playhead = t;
            }
            Drag::Select { anchor } => {
                ed.mark_in = Some(anchor.min(t));
                ed.mark_out = Some(anchor.max(t));
                ed.playhead = t; // preview shows the edge you're dragging
            }
        }
    }
    if resp.drag_stopped() {
        // a tiny accidental drag isn't a selection
        if let (Some(Drag::Select { .. }), Some(a), Some(b)) = (ed.drag, ed.mark_in, ed.mark_out)
            && (b - a).abs() < 0.05
        {
            ed.mark_in = None;
            ed.mark_out = None;
        }
        ed.drag = None;
    }
    if let Some(hp) = resp.hover_pos() {
        let near = |m: Option<f64>| m.is_some_and(|t| (x_of(t) - hp.x).abs() <= 12.0);
        if hp.y >= rect.top() && (near(ed.mark_in) || near(ed.mark_out)) || matches!(ed.drag, Some(Drag::In | Drag::Out)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_never_replace_each_other() {
        let dir = std::env::temp_dir().join(format!("kept_names_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let next = |clip: &str| {
            let p = free_export_path(&dir, Path::new(clip));
            std::fs::write(&p, b"x").unwrap();
            p.file_name().unwrap().to_string_lossy().to_string()
        };
        let clip = "/c/Deadlock_2026-12-15_01-11-08.mp4";
        let names =
            [next(clip), next(clip), next("/c/Deadlock (2)_2026-12-15_01-11-08_edit.mp4"), next("/v/my_clip.mov"), next("/v/my_clip.mov")];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            names,
            [
                "Deadlock_2026-12-15_01-11-08_edit.mp4",
                "Deadlock (2)_2026-12-15_01-11-08_edit.mp4",
                "Deadlock (3)_2026-12-15_01-11-08_edit.mp4",
                "my_clip_edit.mp4",
                "my_clip (2)_edit.mp4",
            ]
        );
        let p = super::super::record::parse_clip_name(Path::new(&names[1]));
        assert!(p.name == "Deadlock (2)" && p.when.is_some() && p.edited);
    }
}
