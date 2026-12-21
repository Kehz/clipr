//! The Settings page: a list of topics on the left, one topic at a time on the right.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    Clips,
    Capture,
    Quality,
    Sound,
    Mic,
    Hotkeys,
    Theme,
    Startup,
    Updates,
    Advanced,
}

impl SettingsTab {
    const ALL: [SettingsTab; 10] = [
        Self::Clips,
        Self::Capture,
        Self::Quality,
        Self::Sound,
        Self::Mic,
        Self::Hotkeys,
        Self::Theme,
        Self::Startup,
        Self::Updates,
        Self::Advanced,
    ];

    /// Icon and name.
    fn info(self) -> (&'static str, &'static str) {
        match self {
            Self::Clips => (icon::FILM, "Clips"),
            Self::Capture => (icon::MONITOR, "Capture"),
            Self::Quality => (icon::SLIDERS, "Quality"),
            Self::Sound => (icon::SPEAKER, "Game sound"),
            Self::Mic => (icon::MIC, "Microphone"),
            Self::Hotkeys => (icon::KEYBOARD, "Hotkeys"),
            Self::Theme => (icon::PALETTE, "Theme"),
            Self::Startup => (icon::POWER, "Startup"),
            Self::Updates => (icon::REFRESH, "Updates"),
            Self::Advanced => (icon::GEAR, "Advanced"),
        }
    }

    /// Whether these settings are part of a running capture.
    fn restarts_buffer(self) -> bool {
        matches!(self, Self::Capture | Self::Quality | Self::Sound | Self::Mic | Self::Advanced)
    }
}

impl ClipApp {
    pub(super) fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        // a narrow window shows only the icons
        let compact = full.width() < 760.0;
        let nav_w = if compact { 44.0 } else { 180.0 };
        let gap = if compact { 18.0 } else { 28.0 };

        let nav = egui::Rect::from_min_size(full.min, egui::vec2(nav_w, full.height()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(nav), |ui| {
            egui::ScrollArea::vertical().id_salt("settings_nav").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for tab in SettingsTab::ALL {
                    if nav_row(ui, tab, self.settings_tab == tab, compact).clicked() && self.settings_tab != tab {
                        self.cancel_hotkey_capture();
                        self.settings_tab = tab;
                    }
                }
            });
        });

        let tab = self.settings_tab;
        let (_, name) = tab.info();
        let page = egui::Rect::from_min_max(egui::pos2(nav.right() + gap, full.top()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| {
            egui::ScrollArea::vertical().id_salt(("settings_page", name)).show(ui, |ui| {
                // keep a readable column on wide windows
                ui.set_max_width(ui.available_width().min(760.0));
                if compact {
                    // the list shows only icons here, so say which topic this is
                    ui.label(RichText::new(name).font(theme::display(20.0)).color(theme::text()));
                    ui.add_space(4.0);
                }
                match tab {
                    SettingsTab::Theme => self.settings_theme(ui),
                    _ => settings_card(ui, |ui| match tab {
                        SettingsTab::Clips => self.settings_clips(ui),
                        SettingsTab::Capture => self.settings_capture(ui),
                        SettingsTab::Quality => self.settings_quality(ui),
                        SettingsTab::Sound => self.settings_sound(ui),
                        SettingsTab::Mic => self.settings_mic(ui),
                        SettingsTab::Hotkeys => self.settings_hotkeys(ui),
                        SettingsTab::Startup => self.settings_startup(ui),
                        SettingsTab::Updates => self.settings_updates(ui),
                        SettingsTab::Advanced => self.settings_advanced(ui),
                        SettingsTab::Theme => {}
                    }),
                }
                if tab.restarts_buffer() {
                    let note = if self.manual_running() {
                        "Changes apply once the current recording finishes."
                    } else if self.replay_running() {
                        "Changing these restarts the replay buffer."
                    } else {
                        ""
                    };
                    ui.add_space(4.0);
                    ui.label(RichText::new(note).size(13.0).color(theme::muted()));
                }
                ui.add_space(16.0);
            });
        });
        self.capture_hotkey(ui);
    }

    fn settings_clips(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        row(ui, "Save clips to", &c.output_dir.display().to_string(), true, |ui| {
            if theme::button(ui, None, "Change folder", theme::Kind::Grey, true).clicked()
                && let Some(d) = rfd::FileDialog::new().set_directory(&c.output_dir).pick_folder()
            {
                c.output_dir = d;
            }
        });
        toggle(ui, "Name clips after the game", "", true, &mut c.name_clips_after_game);
        toggle(ui, "Show a pop-up in the game", "Exclusive-fullscreen games cover it.", true, &mut c.game_popup);
    }

    fn settings_capture(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        row(ui, "Source", "", true, |ui| {
            theme::segmented_on_card(
                ui,
                &mut c.target,
                &[(CaptureTarget::Monitor, "Full monitor".into()), (CaptureTarget::Window, "Single window".into())],
            );
        });
        match c.target {
            CaptureTarget::Monitor => {
                toggle(ui, "Follow my game", "Records whichever monitor a fullscreen game is on.", true, &mut c.auto_monitor);
                let title = if c.auto_monitor { "Monitor when no game is running" } else { "Monitor" };
                row(ui, title, "", true, |ui| {
                    if self.monitors.is_empty() {
                        let mut n = c.monitor_index + 1;
                        ui.add(egui::DragValue::new(&mut n).range(1..=8).prefix("Monitor "));
                        c.monitor_index = n - 1;
                    } else {
                        let label = |i: usize| match self.monitors.get(i) {
                            Some(m) => format!("Monitor {} · {}×{}{}", i + 1, m.width, m.height, if m.primary { " · main" } else { "" }),
                            None => format!("Monitor {} (not connected)", i + 1),
                        };
                        egui::ComboBox::from_id_salt("monitor").width(230.0).selected_text(label(c.monitor_index as usize)).show_ui(
                            ui,
                            |ui| {
                                for i in 0..self.monitors.len() {
                                    ui.selectable_value(&mut c.monitor_index, i as _, label(i));
                                }
                            },
                        );
                    }
                    if refresh(ui, "Look for monitors again") {
                        self.monitors = winutil::list_monitors();
                    }
                });
            }
            CaptureTarget::Window => {
                row(ui, "Window", "", true, |ui| {
                    egui::ComboBox::from_id_salt("win")
                        .width(280.0)
                        .truncate()
                        .selected_text(if c.window_title.is_empty() { "Pick a window…" } else { c.window_title.as_str() })
                        .show_ui(ui, |ui| {
                            for w in &self.windows {
                                ui.selectable_value(&mut c.window_title, w.clone(), w);
                            }
                        });
                    if refresh(ui, "Refresh the window list") || self.windows.is_empty() {
                        self.windows = winutil::list_windows();
                    }
                });
            }
        }
        toggle(ui, "Show the mouse cursor", "", true, &mut c.draw_mouse);
    }

    fn settings_quality(&mut self, ui: &mut egui::Ui) {
        let encs = self.found_encoders();
        let c = &mut self.cfg;
        row(ui, "Resolution", "", true, |ui| {
            let sizes = [0, 1440, 1080, 720].map(|h| (h, if h == 0 { "Native".to_string() } else { format!("{h}p") }));
            theme::segmented_on_card(ui, &mut c.output_height, &sizes);
        });
        row(ui, "Frame rate", "", true, |ui| {
            theme::segmented_on_card(ui, &mut c.fps, &[30, 60, 120].map(|f| (f, format!("{f} fps"))));
        });
        let custom = if [18, 23, 28].contains(&c.quality) { String::new() } else { format!("Fine-tuned to {} in Advanced.", c.quality) };
        row(ui, "Quality", &custom, true, |ui| {
            theme::segmented_on_card(ui, &mut c.quality, &[(18, "High".into()), (23, "Balanced".into()), (28, "Small files".into())]);
        });
        let about = match c.codec {
            ffmpeg::Codec::H264 => "Plays everywhere.",
            ffmpeg::Codec::Hevc => "About 35% smaller. Discord may not preview it.",
            ffmpeg::Codec::Av1 => "About 45% smaller. Needs an RTX 40, RX 7000 or Arc card, or newer.",
        };
        row(ui, "Format", about, true, |ui| {
            egui::Frame::new().fill(theme::input()).corner_radius(10).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for codec in [ffmpeg::Codec::H264, ffmpeg::Codec::Hevc, ffmpeg::Codec::Av1] {
                        let have = ffmpeg::best_encoder(&encs, codec).is_some();
                        ui.add_enabled_ui(have || encs.is_empty(), |ui| {
                            let r = theme::seg_button(ui, codec.label(), c.codec == codec);
                            if r.on_disabled_hover_text("This PC can't record in this format.").clicked() {
                                c.codec = codec;
                            }
                        });
                    }
                });
            });
        });
    }

    fn settings_sound(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        let on = c.record_system_audio;
        toggle(ui, "Record system sound", "", true, &mut c.record_system_audio);
        row(ui, "Output device", "", on, |ui| {
            device_combo(ui, "sysdev", &mut c.system_device, &self.out_devices, "Default output");
            if refresh(ui, "Refresh devices") {
                self.out_devices = audio::list_devices(Kind::System);
            }
        });
        row(ui, "Volume", "", on, |ui| {
            ui.add(egui::Slider::new(&mut c.system_volume, 0..=200).suffix("%"));
        });
        if c.record_system_audio && c.record_mic {
            row(ui, "Audio tracks", "Separate lets you turn the mic down later in the editor.", true, |ui| {
                theme::segmented_on_card(
                    ui,
                    &mut c.audio_layout,
                    &[(AudioLayout::Separate, "Separate".into()), (AudioLayout::Mixed, "One mixed track".into())],
                );
            });
        }
    }

    fn settings_mic(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        let on = c.record_mic;
        toggle(ui, "Record my microphone", "", true, &mut c.record_mic);
        row(ui, "Input device", "", on, |ui| {
            device_combo(ui, "micdev", &mut c.mic_device, &self.in_devices, "Default microphone");
            if refresh(ui, "Refresh devices") {
                self.in_devices = audio::list_devices(Kind::Mic);
            }
        });
        row(ui, "Volume", "", on, |ui| {
            ui.add(egui::Slider::new(&mut c.mic_volume, 0..=400).suffix("%"));
        });
        toggle(ui, "Remove background noise", "", on, &mut c.mic_noise_suppression);
    }

    fn settings_hotkeys(&mut self, ui: &mut egui::Ui) {
        for (i, (name, _)) in HOTKEY_NAMES.iter().enumerate() {
            let waiting = self.capturing_hotkey == Some(i);
            let hint = if waiting { "Press the new keys, or Esc to cancel." } else { "" };
            row(ui, name, hint, true, |ui| {
                let current = hotkey_slot(&mut self.cfg, i).clone();
                let (keys, col) = if waiting {
                    let m = ui.input(|inp| inp.modifiers);
                    let held: String =
                        [(m.ctrl, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+")].iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
                    (format!("{held}…"), theme::amber())
                } else if current.is_empty() {
                    ("None".to_string(), theme::muted())
                } else {
                    (current, theme::text())
                };
                egui::Frame::new()
                    .fill(theme::input())
                    .stroke(egui::Stroke::new(1.0, theme::border2()))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| ui.label(RichText::new(keys).font(theme::semibold(13.0)).color(col)));
                if theme::button(ui, None, "Change", theme::Kind::Grey, !waiting).clicked() {
                    self.capturing_hotkey = Some(i);
                    self.unregister_hotkeys(); // otherwise Windows swallows the combo
                }
                if theme::button(ui, None, "Clear", theme::Kind::Grey, !waiting).clicked() {
                    hotkey_slot(&mut self.cfg, i).clear();
                }
            });
        }
        if let Some(e) = &self.hk_error {
            ui.label(RichText::new(e).color(theme::amber()));
            ui.add_space(14.0);
        }
    }

    fn settings_theme(&mut self, ui: &mut egui::Ui) {
        let gap = 14.0;
        let columns = if ui.available_width() < 520.0 { 2 } else { 3 };
        let w = ((ui.available_width() - gap * (columns - 1) as f32) / columns as f32).floor();
        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
        for themes in theme::Theme::ALL.chunks(columns) {
            ui.horizontal(|ui| {
                for &t in themes {
                    if theme::theme_card(ui, t, w, self.cfg.theme == t).clicked() {
                        self.cfg.theme = t;
                        theme::apply(ui.ctx(), t);
                        ui.ctx().request_repaint();
                    }
                }
            });
        }
    }

    fn settings_startup(&mut self, ui: &mut egui::Ui) {
        let mut on = self.autostart;
        if toggle(ui, "Start Kept when I sign in to Windows", "Opens in the tray, without a window.", true, &mut on) {
            match winutil::set_autostart(on) {
                Ok(()) => {
                    self.autostart = on;
                    self.autostart_error = None;
                }
                Err(e) => self.autostart_error = Some(e),
            }
        }
        if let Some(e) = &self.autostart_error {
            ui.label(RichText::new(e).color(theme::red_text()));
            ui.add_space(10.0);
        }
        toggle(ui, "Start the replay buffer when Kept opens", "", true, &mut self.cfg.start_replay_on_launch);
        toggle(
            ui,
            "Keep running when I close the window",
            "Right-click the tray icon to quit.",
            self.tray.is_some(),
            &mut self.cfg.close_to_tray,
        );
    }

    fn settings_updates(&mut self, ui: &mut egui::Ui) {
        let (status, checking) = match &*self.update.lock().unwrap() {
            UpdateState::Checking => ("Checking…".to_string(), true),
            UpdateState::UpToDate => ("You're up to date.".to_string(), false),
            UpdateState::Available(r) => (format!("Version {} is available.", r.version), false),
            UpdateState::Failed(e) => (e.clone(), false),
            _ => (String::new(), false),
        };
        let mut check = false;
        row(ui, &format!("Version {}", updater::current_version()), &status, true, |ui| {
            check = theme::button(ui, None, "Check now", theme::Kind::Grey, !checking).clicked();
        });
        if check {
            self.check_updates_now();
        }
        let about = if updater::is_installed() { "" } else { "Updates need the setup version of Kept. This copy can only link to it." };
        toggle(ui, "Check for updates automatically", about, true, &mut self.cfg.check_updates);
    }

    fn settings_advanced(&mut self, ui: &mut egui::Ui) {
        let encs = self.found_encoders();
        let auto = if self.cfg.encoder.is_empty() { format!("Automatic ({})", self.current_encoder_label()) } else { String::new() };
        let c = &mut self.cfg;
        row(ui, "Video encoder", "", true, |ui| {
            egui::ComboBox::from_id_salt("enc")
                .width(230.0)
                .selected_text(if c.encoder.is_empty() { auto } else { encoder_label(&c.encoder) })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut c.encoder, String::new(), "Automatic");
                    for e in encs {
                        ui.selectable_value(&mut c.encoder, e.clone(), encoder_label(&e));
                    }
                });
        });
        row(ui, "Fine-tune quality", "Lower looks better but makes bigger files.", true, |ui| {
            ui.add(egui::Slider::new(&mut c.quality, 15..=35));
        });
        row(ui, "Audio bitrate", "", true, |ui| {
            theme::segmented_on_card(ui, &mut c.audio_bitrate_k, &[128, 160, 192, 256, 320].map(|b| (b, format!("{b}k"))));
        });
        row(ui, "FFmpeg folder", "", true, |ui| {
            ui.add(egui::TextEdit::singleline(&mut c.ffmpeg_dir).hint_text("Automatic").desired_width(190.0));
            if theme::button(ui, None, "Browse", theme::Kind::Grey, true).clicked()
                && let Some(d) = rfd::FileDialog::new().pick_folder()
            {
                c.ffmpeg_dir = d.display().to_string();
            }
        });
        row(ui, "Log file", "", true, |ui| {
            if theme::button(ui, None, "Show", theme::Kind::Grey, true).clicked() {
                reveal_path(&crate::logfile::path());
            }
        });
    }

    /// The video encoders FFmpeg can use on this PC (empty while still checking).
    fn found_encoders(&self) -> Vec<String> {
        match &*self.detect.lock().unwrap() {
            Some(Ok((_, e))) => e.clone(),
            _ => vec![],
        }
    }

    /// Stop waiting for a new hotkey and turn the hotkeys back on.
    pub(super) fn cancel_hotkey_capture(&mut self) {
        if self.capturing_hotkey.take().is_some() {
            self.register_hotkeys();
        }
    }

    /// While a hotkey is being changed: take the next key press as the new one.
    fn capture_hotkey(&mut self, ui: &mut egui::Ui) {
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
                self.cancel_hotkey_capture();
            }
        }
    }
}

/// One topic in the list on the left.
fn nav_row(ui: &mut egui::Ui, tab: SettingsTab, on: bool, compact: bool) -> egui::Response {
    let (glyph, name) = tab.info();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, name));
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 10.0, theme::raised());
    } else if resp.hovered() || resp.has_focus() {
        p.rect_filled(rect, 10.0, theme::surface2());
    }
    let col = if on || resp.hovered() { theme::text() } else { theme::muted() };
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if compact {
        p.text(rect.center(), egui::Align2::CENTER_CENTER, glyph, theme::regular(20.0), col);
        return resp.on_hover_text(name);
    }
    p.text(rect.left_center() + egui::vec2(24.0, 0.0), egui::Align2::CENTER_CENTER, glyph, theme::regular(19.0), col);
    p.text(rect.left_center() + egui::vec2(46.0, 0.0), egui::Align2::LEFT_CENTER, name, theme::semibold(14.0), col);
    resp
}

/// The card that holds a topic's rows.
fn settings_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(theme::surface()).corner_radius(14).inner_margin(egui::Margin::symmetric(20, 3)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

/// One setting: its name and an optional explanation on the left, the control on the right (or
/// underneath, when there's no room).
fn row(ui: &mut egui::Ui, label: &str, about: &str, enabled: bool, control: impl FnOnce(&mut egui::Ui)) {
    const PAD: f32 = 12.0;
    let first = ui.min_rect().height() < 1.0;
    let avail = ui.available_width();
    // the control's size is known from the previous pass, which is what lets it sit on the right
    let id = ui.scope_id().with(("setting", label));
    let size = ui.data(|d| d.get_temp::<egui::Vec2>(id)).unwrap_or(egui::vec2(60.0, 30.0));
    let below = avail - size.x < 190.0;
    let wrap = if below { avail } else { avail - size.x - 20.0 };

    let (name_col, about_col) = if enabled { (theme::text(), theme::muted()) } else { (theme::disabled(), theme::disabled()) };
    let name = ui.painter().layout(label.to_string(), theme::medium(14.5), name_col, wrap);
    let about = (!about.is_empty()).then(|| ui.painter().layout(about.to_string(), theme::regular(12.5), about_col, wrap));
    let text_h = name.size().y + about.as_ref().map_or(0.0, |a| a.size().y + 3.0);
    let body_h = if below { text_h + 10.0 + size.y } else { text_h.max(size.y).max(34.0) };

    let (rect, _) = ui.allocate_exact_size(egui::vec2(avail, body_h + PAD * 2.0), egui::Sense::hover());
    if !first {
        ui.painter().hline(rect.x_range(), rect.top(), egui::Stroke::new(1.0, theme::raised()));
    }
    let body = rect.shrink2(egui::vec2(0.0, PAD));
    let mut at = if below { body.min } else { egui::pos2(body.left(), body.center().y - text_h / 2.0) };
    let name_h = name.size().y;
    ui.painter().galley(at, name, name_col);
    at.y += name_h + 3.0;
    if let Some(a) = about {
        ui.painter().galley(at, a, about_col);
    }

    let place = if below {
        egui::Rect::from_min_size(egui::pos2(body.left(), body.bottom() - size.y), egui::vec2(avail, size.y))
    } else {
        egui::Rect::from_min_size(egui::pos2(body.right() - size.x, body.center().y - size.y / 2.0), size)
    };
    // a separate child, so the row keeps its own height whatever the control's
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(label).max_rect(place).layout(layout));
    if !enabled {
        child.disable();
    }
    child.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
    child.spacing_mut().slider_width = 180.0;
    control(&mut child);
    let used = child.min_rect().size();
    if (used - size).abs().max_elem() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_discard("a setting's control changed size");
    }
}

/// A setting that's on or off. Returns true when it was changed.
fn toggle(ui: &mut egui::Ui, label: &str, about: &str, enabled: bool, on: &mut bool) -> bool {
    let mut changed = false;
    row(ui, label, about, enabled, |ui| changed = theme::switch(ui, on, label).changed());
    changed
}

fn refresh(ui: &mut egui::Ui, tooltip: &str) -> bool {
    theme::icon_button(ui, icon::REFRESH, tooltip, theme::Kind::Grey, true).clicked()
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
    egui::ComboBox::from_id_salt(id)
        .width(230.0)
        .truncate()
        .selected_text(if value.is_empty() { default } else { value.as_str() })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), default);
            for d in list {
                ui.selectable_value(value, d.clone(), d);
            }
        });
}
