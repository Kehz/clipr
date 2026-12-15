//! The Settings tab.

use super::*;

impl ClipApp {
    pub(super) fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let label_w = 170.0;
        let mut set_clicked = None;
        let mut check_now = false;
        let mut clear_clicked = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            // keep a readable column on wide windows
            let width = ui.available_width().min(780.0);
            ui.vertical(|ui| {
                ui.set_max_width(width);
                let c = &mut self.cfg;

                section(ui, "General", |ui| {
                    egui::Grid::new("general").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Save clips to");
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(c.output_dir.display().to_string()).monospace());
                            if ui.button("Change…").clicked()
                                && let Some(d) = rfd::FileDialog::new().set_directory(&c.output_dir).pick_folder() {
                                    c.output_dir = d;
                                }
                        });
                        ui.end_row();
                        ui.label("Clip names");
                        ui.vertical(|ui| {
                            ui.checkbox(&mut c.name_clips_after_game, "Name clips after the game")
                                .on_hover_text("Uses the name of the game in front when you press the hotkey.");
                            let example = if c.name_clips_after_game { "Marvel Rivals_2026-12-14_20-47-11.mp4" } else { "Replay_2026-12-14_20-47-11.mp4" };
                            ui.label(RichText::new(format!("e.g. {example}")).size(12.0).color(theme::MUTED));
                        });
                        ui.end_row();
                        ui.label("Startup");
                        ui.vertical(|ui| {
                            let mut on = self.autostart;
                            if ui.checkbox(&mut on, "Start Clipr when I sign in to Windows").on_hover_text("Starts quietly in the system tray, with no window.").changed() {
                                match winutil::set_autostart(on) {
                                    Ok(()) => {
                                        self.autostart = on;
                                        self.autostart_error = None;
                                    }
                                    Err(e) => self.autostart_error = Some(e),
                                }
                            }
                            if let Some(e) = &self.autostart_error {
                                ui.label(RichText::new(e).color(theme::RED_TEXT));
                            }
                            ui.checkbox(&mut c.start_replay_on_launch, "Start the replay buffer when Clipr opens");
                            if self.autostart && !c.start_replay_on_launch {
                                ui.label(RichText::new("Tip: turn this on too, so clips are ready as soon as you sign in.").size(12.0).color(theme::MUTED));
                            }
                        });
                        ui.end_row();
                        ui.label("Closing the window");
                        ui.vertical(|ui| {
                            ui.add_enabled(self.tray.is_some(), egui::Checkbox::new(&mut c.close_to_tray, "Keep Clipr running in the system tray"));
                            ui.label(RichText::new("Hotkeys keep working. Right-click the tray icon to quit.").size(12.0).color(theme::MUTED));
                        });
                        ui.end_row();
                        ui.label("Updates");
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(format!("Version {}", updater::current_version()));
                                let checking = matches!(*self.update.lock().unwrap(), UpdateState::Checking);
                                if ui.add_enabled(!checking, egui::Button::new("Check now")).clicked() {
                                    check_now = true;
                                }
                                let status = match &*self.update.lock().unwrap() {
                                    UpdateState::Checking => Some(("Checking…".to_string(), None)),
                                    UpdateState::UpToDate => Some(("You're up to date.".to_string(), None)),
                                    UpdateState::Available(r) => Some((format!("Version {} is available (see the bar at the top).", r.version), None)),
                                    UpdateState::Failed(e) => Some((e.clone(), Some(theme::RED_TEXT))),
                                    _ => None,
                                };
                                if let Some((t, c)) = status {
                                    let mut rt = RichText::new(t).small();
                                    if let Some(c) = c { rt = rt.color(c) } else { rt = rt.weak() }
                                    ui.label(rt);
                                }
                            });
                            ui.checkbox(&mut c.check_updates, "Check for updates automatically");
                            if !updater::is_installed() {
                                ui.label(RichText::new("Installed with the setup program, Clipr can update itself. This copy can only link to the download.").size(12.0).color(theme::MUTED));
                            }
                        });
                        ui.end_row();
                    });
                });

                section(ui, "Video", |ui| {
                    egui::Grid::new("video").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Capture");
                        theme::segmented_on_card(ui, &mut c.target, &[(CaptureTarget::Monitor, format!("{}  Full monitor", icon::MONITOR)), (CaptureTarget::Window, format!("{}  Single window", icon::WINDOW))]);
                        ui.end_row();
                        match c.target {
                            CaptureTarget::Monitor => {
                                ui.label("Monitor");
                                ui.horizontal(|ui| {
                                    if self.monitors.is_empty() {
                                        let mut n = c.monitor_index + 1;
                                        ui.add(egui::DragValue::new(&mut n).range(1..=8).prefix("Monitor "));
                                        c.monitor_index = n - 1;
                                    } else {
                                        ui.add_enabled_ui(!c.auto_monitor, |ui| {
                                        let label = |i: usize| match self.monitors.get(i) {
                                            Some(m) => format!("Monitor {} · {}×{}{}", i + 1, m.width, m.height, if m.primary { " · main" } else { "" }),
                                            None => format!("Monitor {} (not connected)", i + 1),
                                        };
                                        egui::ComboBox::from_id_salt("monitor").width(260.0).selected_text(label(c.monitor_index as usize)).show_ui(ui, |ui| {
                                            for i in 0..self.monitors.len() {
                                                ui.selectable_value(&mut c.monitor_index, i as _, label(i));
                                            }
                                        });
                                        });
                                    }
                                    if ui.button(icon::REFRESH).on_hover_text("Look for monitors again").clicked() {
                                        self.monitors = winutil::list_monitors();
                                    }
                                });
                                ui.end_row();
                                ui.label("");
                                ui.vertical(|ui| {
                                    ui.checkbox(&mut c.auto_monitor, "Follow my game")
                                        .on_hover_text("Capture whichever monitor a fullscreen game is on. The monitor above is used when no game is running.");
                                    if c.auto_monitor {
                                        ui.label(RichText::new("When a game goes fullscreen on another monitor, the replay buffer restarts there.").size(12.0).color(theme::MUTED));
                                    }
                                });
                                ui.end_row();
                            }
                            CaptureTarget::Window => {
                                ui.label("Window");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("win")
                                        .width(340.0)
                                        .selected_text(if c.window_title.is_empty() { "Pick a window…" } else { c.window_title.as_str() })
                                        .show_ui(ui, |ui| {
                                            for w in &self.windows {
                                                ui.selectable_value(&mut c.window_title, w.clone(), w);
                                            }
                                        });
                                    if ui.button(icon::REFRESH).on_hover_text("Refresh window list").clicked() || self.windows.is_empty() {
                                        self.windows = winutil::list_windows();
                                    }
                                });
                                ui.end_row();
                            }
                        }
                        ui.label("Frame rate");
                        theme::segmented_on_card(ui, &mut c.fps, &[30, 60, 120].map(|f| (f, format!("{f} fps"))));
                        ui.end_row();
                        ui.label("Resolution");
                        theme::segmented_on_card(ui, &mut c.output_height, &[0, 1440, 1080, 720].map(|h| (h, if h == 0 { "Native".to_string() } else { format!("{h}p") })));
                        ui.end_row();
                        ui.label("Quality");
                        ui.horizontal(|ui| {
                            theme::segmented_on_card(ui, &mut c.quality, &[(18, "High".into()), (23, "Balanced".into()), (28, "Small files".into())]);
                            if ![18, 23, 28].contains(&c.quality) {
                                ui.label(RichText::new(format!("custom ({})", c.quality)).color(theme::MUTED));
                            }
                        });
                        ui.end_row();
                        ui.label("Format");
                        let encs = match &*self.detect.lock().unwrap() {
                            Some(Ok((_, e))) => e.clone(),
                            _ => vec![],
                        };
                        egui::Frame::new().fill(theme::BG).corner_radius(10).inner_margin(egui::Margin::same(4)).show(ui, |ui| ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (codec, hint) in [
                                (ffmpeg::Codec::H264, "Plays everywhere"),
                                (ffmpeg::Codec::Hevc, "~35% smaller files. Plays in most players; Discord previews may not."),
                                (ffmpeg::Codec::Av1, "~45% smaller files. Needs a recent GPU (RTX 40 / RX 7000 / Arc)."),
                            ] {
                                let have = ffmpeg::best_encoder(&encs, codec).is_some();
                                let label = if have { codec.label().to_string() } else { format!("{} (n/a)", codec.label()) };
                                ui.add_enabled_ui(have || encs.is_empty(), |ui| {
                                    if theme::seg_button(ui, &label, c.codec == codec).on_hover_text(hint).clicked() {
                                        c.codec = codec;
                                    }
                                });
                            }
                        }));
                        ui.end_row();
                        ui.label("Mouse cursor");
                        ui.checkbox(&mut c.draw_mouse, "Show in recordings");
                        ui.end_row();
                    });
                });

                section(ui, "Audio", |ui| {
                    egui::Grid::new("audio").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.checkbox(&mut c.record_system_audio, RichText::new("System audio").font(theme::semibold(14.0)));
                        ui.horizontal(|ui| {
                            device_combo(ui, "sysdev", &mut c.system_device, &self.out_devices, "Default output");
                            if ui.button(icon::REFRESH).on_hover_text("Refresh devices").clicked() {
                                self.out_devices = audio::list_devices(Kind::System);
                                self.in_devices = audio::list_devices(Kind::Mic);
                            }
                        });
                        ui.end_row();
                        ui.label("      Volume");
                        ui.add_enabled(c.record_system_audio, egui::Slider::new(&mut c.system_volume, 0..=200).suffix("%"));
                        ui.end_row();

                        ui.checkbox(&mut c.record_mic, RichText::new("Microphone").font(theme::semibold(14.0)));
                        device_combo(ui, "micdev", &mut c.mic_device, &self.in_devices, "Default microphone");
                        ui.end_row();
                        ui.label("      Volume");
                        ui.add_enabled(c.record_mic, egui::Slider::new(&mut c.mic_volume, 0..=400).suffix("%"));
                        ui.end_row();
                        ui.label("      Noise suppression");
                        ui.add_enabled(c.record_mic, egui::Checkbox::new(&mut c.mic_noise_suppression, "Remove background noise"));
                        ui.end_row();

                        if c.record_system_audio && c.record_mic {
                            ui.label("Tracks");
                            theme::segmented_on_card(ui, &mut c.audio_layout, &[(AudioLayout::Separate, "Separate (mix + system + mic)".into()), (AudioLayout::Mixed, "One mixed track".into())]);
                            ui.end_row();
                        }
                    });
                });

                section(ui, "Hotkeys", |ui| {
                    egui::Grid::new("hk").num_columns(3).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        for (i, (name, _)) in HOTKEY_NAMES.iter().enumerate() {
                            ui.label(*name);
                            let current = match i {
                                0 => &c.hotkey_save_replay,
                                1 => &c.hotkey_toggle_record,
                                _ => &c.hotkey_toggle_replay,
                            };
                            if self.capturing_hotkey == Some(i) {
                                let m = ui.input(|inp| inp.modifiers);
                                let mut held = String::new();
                                if m.ctrl { held += "Ctrl+"; }
                                if m.alt { held += "Alt+"; }
                                if m.shift { held += "Shift+"; }
                                let t = if held.is_empty() { "Press a key combo… (Esc cancels)".to_string() } else { format!("{held}…") };
                                ui.label(RichText::new(t).color(theme::AMBER));
                            } else {
                                egui::Frame::new().fill(theme::SURFACE2).stroke(egui::Stroke::new(1.0, theme::BORDER2)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
                                    ui.label(RichText::new(if current.is_empty() { "(none)" } else { current.as_str() }).font(theme::semibold(13.0)).color(theme::TEXT));
                                });
                            }
                            ui.horizontal(|ui| {
                                if ui.button("Change").clicked() {
                                    set_clicked = Some(i);
                                }
                                if ui.button("Clear").clicked() {
                                    clear_clicked = Some(i);
                                }
                            });
                            ui.end_row();
                        }
                    });
                    if let Some(e) = &self.hk_error {
                        ui.colored_label(theme::AMBER, e);
                    }
                });

                ui.add_space(10.0);
                egui::CollapsingHeader::new(RichText::new("Advanced").font(theme::display(16.0)).color(theme::TEXT)).default_open(false).show(ui, |ui| {
                    theme::card(ui, |ui| {
                        egui::Grid::new("adv").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                            ui.label("FFmpeg folder");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut c.ffmpeg_dir).hint_text("automatic").desired_width(300.0));
                                if ui.button("Browse…").clicked()
                                    && let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        c.ffmpeg_dir = d.display().to_string();
                                    }
                            });
                            ui.end_row();
                            ui.label("Video encoder");
                            let encs = match &*self.detect.lock().unwrap() {
                                Some(Ok((_, e))) => e.clone(),
                                _ => vec![],
                            };
                            egui::ComboBox::from_id_salt("enc")
                                .selected_text(if c.encoder.is_empty() { "Automatic".to_string() } else { encoder_label(&c.encoder) })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut c.encoder, String::new(), "Automatic");
                                    for e in encs {
                                        ui.selectable_value(&mut c.encoder, e.clone(), encoder_label(&e));
                                    }
                                });
                            ui.end_row();
                            ui.label("Quality (custom)");
                            ui.add(egui::Slider::new(&mut c.quality, 15..=35).text("lower = better, bigger files"));
                            ui.end_row();
                            ui.label("Audio bitrate");
                            theme::segmented_on_card(ui, &mut c.audio_bitrate_k, &[128, 160, 192, 256, 320].map(|b| (b, format!("{b}k"))));
                            ui.end_row();
                        });
                    });
                });
                if self.manual_running() {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Capture settings apply once the current recording finishes.").color(theme::MUTED));
                } else if self.replay_running() {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Changing a capture setting restarts the replay buffer automatically.").color(theme::MUTED));
                }
                ui.add_space(16.0);
            });
        });
        if let Some(i) = clear_clicked {
            *hotkey_slot(&mut self.cfg, i) = String::new();
        }
        if check_now {
            self.check_updates_now();
        }
        if let Some(i) = set_clicked {
            self.capturing_hotkey = Some(i);
            self.unregister_hotkeys(); // otherwise Windows swallows the combo
        }

        // Hotkey capture
        if let Some(i) = self.capturing_hotkey {
            let mut done: Option<Option<String>> = None;
            ui.input(|inp| {
                for e in &inp.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
                        use egui::Key as K;
                        // Modifier keys arrive as their own key presses: keep waiting for the main key.
                        if matches!(
                            key,
                            K::ShiftLeft
                                | K::ShiftRight
                                | K::ControlLeft
                                | K::ControlRight
                                | K::AltLeft
                                | K::AltRight
                                | K::SuperLeft
                                | K::SuperRight
                        ) {
                            continue;
                        }
                        if *key == egui::Key::Escape {
                            done = Some(None);
                            break;
                        }
                        let mut parts = Vec::new();
                        if modifiers.ctrl {
                            parts.push("Ctrl".to_string());
                        }
                        if modifiers.alt {
                            parts.push("Alt".to_string());
                        }
                        if modifiers.shift {
                            parts.push("Shift".to_string());
                        }
                        parts.push(key.name().to_string());
                        done = Some(Some(parts.join("+")));
                        break;
                    }
                }
            });
            if let Some(res) = done {
                if let Some(s) = res {
                    if HotKey::from_str(&s).is_ok() {
                        *hotkey_slot(&mut self.cfg, i) = s;
                    } else {
                        self.msg(format!("\"{s}\" can't be used as a global hotkey."), true);
                    }
                }
                self.capturing_hotkey = None;
                self.register_hotkeys();
            }
        }
    }
}

/// A titled card used to group settings.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(18.0);
    ui.label(RichText::new(title).font(theme::display(17.0)).color(theme::TEXT));
    ui.add_space(4.0);
    theme::card(ui, add);
}

pub(super) fn encoder_label(e: &str) -> String {
    if e.is_empty() {
        return "Automatic".into();
    }
    let vendor = if e.ends_with("_nvenc") {
        "NVIDIA"
    } else if e.ends_with("_amf") {
        "AMD"
    } else if e.ends_with("_qsv") {
        "Intel"
    } else {
        "CPU"
    };
    format!("{vendor} · {}", ffmpeg::codec_of(e).label())
}

fn hotkey_slot(c: &mut Config, i: usize) -> &mut String {
    match i {
        0 => &mut c.hotkey_save_replay,
        1 => &mut c.hotkey_toggle_record,
        _ => &mut c.hotkey_toggle_replay,
    }
}

fn device_combo(ui: &mut egui::Ui, id: &str, value: &mut String, list: &[String], default: &str) {
    egui::ComboBox::from_id_salt(id).width(300.0).selected_text(if value.is_empty() { default } else { value.as_str() }).show_ui(
        ui,
        |ui| {
            ui.selectable_value(value, String::new(), default);
            for d in list {
                ui.selectable_value(value, d.clone(), d);
            }
        },
    );
}
