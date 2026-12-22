//! Floating layers: toast, confirmations, the LGR deductions drawer and the settings modal.
use crate::icons;
use crate::kit::{self, fill, galley, hline};
use crate::theme::{Palette, Weight, mono, sans};
use crate::{Controlab, PendingUpdateInstall, ToastKind};
use blocklab_gui::i18n::tr;
use controlab_updater::{
    AvailableUpdate, EnvironmentInfo, FailureStage, IntegrityStatus, SignatureStatus, UpdaterState,
    format_bytes_pt_br,
};
use eframe::egui::{self, Color32, Rect, Sense, Stroke, pos2, vec2};

impl Controlab {
    pub(crate) fn overlays(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        if self.page == "lgr" && self.analyses["lgr"].deductions {
            self.deductions_drawer(ctx, &p);
        }
        if self.settings {
            self.settings_modal(ctx, &p);
        }
        if let Some((title, message)) = self.confirm.clone() {
            match modal_confirm(ctx, &p, &title, &message, "Confirmar") {
                Some(true) => {
                    self.confirm = None;
                    if let Some(i) = self.pending_close.take() {
                        self.close_document(i);
                    } else if let Some(i) = self.pending_save.take() {
                        let path = self.documents[i].path.clone();
                        self.write_document(i, path, true);
                    } else if let Some(pending) = self.pending_update_install.take() {
                        match pending {
                            PendingUpdateInstall::DownloadAndInstall(update) => {
                                self.trigger_update_download(update, true);
                            }
                            PendingUpdateInstall::InstallReady {
                                update,
                                file_path,
                                integrity,
                                signature,
                            } => {
                                self.trigger_update_install(
                                    update, file_path, integrity, signature,
                                );
                            }
                        }
                    }
                }
                Some(false) => {
                    self.confirm = None;
                    self.pending_close = None;
                    self.pending_save = None;
                    self.pending_update_install = None;
                }
                None => {}
            }
        }
        if self.quit_confirm {
            match modal_confirm(
                ctx,
                &p,
                "Alterações não salvas",
                "Há documentos com alterações não salvas. Deseja descartá-las e sair?",
                "Descartar e sair",
            ) {
                Some(true) => {
                    self.allow_close = true;
                    self.quit_confirm = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Some(false) => self.quit_confirm = false,
                None => {}
            }
        }
        self.toast_layer(ctx, &p);
    }

    /// `.toast`: bottom bar with an icon, 2.8 s by default.
    fn toast_layer(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((text, kind, until)) = self.toast.clone() else {
            return;
        };
        if self.now > until {
            self.toast = None;
            return;
        }
        let screen = ctx.content_rect();
        let phone = self.layout.mode == crate::Mode::Phone;
        let width = if phone {
            (screen.width() - 32.0).max(160.0)
        } else {
            (screen.width() - 108.0).max(200.0)
        };
        let text_width = (width - 65.0).max(80.0);
        let text = tr(ctx, &text);
        let g = ctx.fonts_mut(|f| {
            let mut job = kit::job(&text, sans(14.7, Weight::SemiBold), p.text, 0.0);
            job.wrap.max_width = text_width;
            f.layout_job(job)
        });
        let height = (g.size().y + 22.0).max(46.0);
        let bottom = if phone && !self.layout.keyboard_open {
            (3.5 + if self.in_app() { 4.0 } else { 0.0 }) * crate::MEASURED_REM + 12.0
        } else if phone {
            12.0
        } else {
            43.0
        };
        egui::Area::new(egui::Id::new("toast"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos2(
                screen.center().x - width / 2.0,
                screen.bottom() - bottom - height,
            ))
            .interactable(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                fill(ui, rect, 10, p.toast, Stroke::new(1.0, p.border));
                let (icon, color) = match kind {
                    ToastKind::Success => (icons::CHECK, Color32::from_rgb(16, 185, 129)),
                    ToastKind::Error => (icons::INFO, Color32::from_rgb(244, 63, 94)),
                    ToastKind::Info => (icons::INFO, Color32::from_rgb(56, 189, 248)),
                };
                icons::paint(
                    ui,
                    Rect::from_center_size(
                        pos2(rect.left() + 28.0, rect.center().y),
                        vec2(16.0, 16.0),
                    ),
                    icon,
                    color,
                );
                ui.painter().galley(
                    pos2(rect.left() + 46.0, rect.center().y - g.size().y / 2.0),
                    g,
                    p.text,
                );
            });
    }

    /// `.memorial-sidebar`: 580 px drawer over a dimmed page.
    fn deductions_drawer(&mut self, ctx: &egui::Context, p: &Palette) {
        let screen = ctx.content_rect();
        let backdrop = egui::Area::new(egui::Id::new("deductions-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0,
                    if p.light {
                        Color32::from_rgba_unmultiplied(14, 20, 27, 115)
                    } else {
                        Color32::from_rgba_unmultiplied(3, 7, 18, 184)
                    },
                );
                response.clicked()
            });
        let width = 580.0f32.min(screen.width());
        let mut close = backdrop.inner;
        let mut filter = self.analyses["lgr"].deduction_filter;
        let result = self.analyses["lgr"].result.clone();
        egui::Area::new(egui::Id::new("deductions"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(screen.right() - width, screen.top()))
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(width, screen.height()), Sense::click());
                fill(ui, rect, 0, p.surface, Stroke::NONE);
                kit::vline(ui, rect.left(), rect.y_range(), p.border_strong);
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                let ui = &mut child;
                ui.spacing_mut().item_spacing.y = 0.0;
                let (head, _) = ui.allocate_exact_size(vec2(width, 86.0), Sense::hover());
                hline(ui, head.x_range(), head.bottom() - 1.0, p.border);
                let g = galley(
                    ui,
                    "Dedução Passo a Passo",
                    sans(18.0, Weight::SemiBold),
                    p.text,
                    0.0,
                );
                ui.painter()
                    .galley(pos2(head.left() + 21.0, head.top() + 17.0), g, p.text);
                let g = kit::ellipsized(
                    ui,
                    "Desenvolvimento algébrico formal até o resultado",
                    sans(13.0, Weight::Regular),
                    p.muted,
                    0.0,
                    width - 80.0,
                );
                ui.painter()
                    .galley(pos2(head.left() + 21.0, head.top() + 48.0), g, p.muted);
                let close_rect = Rect::from_min_size(
                    pos2(head.right() - 54.0, head.top() + 23.0),
                    vec2(34.0, 40.0),
                );
                let response = ui.interact(close_rect, ui.id().with("close"), Sense::click());
                fill(
                    ui,
                    close_rect,
                    6,
                    if response.hovered() {
                        p.header
                    } else {
                        p.surface
                    },
                    Stroke::new(1.0, p.border),
                );
                icons::paint(
                    ui,
                    close_rect.shrink2(vec2(8.0, 11.0)),
                    icons::X_THIN,
                    p.text,
                );
                if response.clicked() {
                    close = true;
                }
                let (nav, _) = ui.allocate_exact_size(vec2(width, 63.0), Sense::hover());
                hline(ui, nav.x_range(), nav.bottom() - 1.0, p.border);
                let mut x = nav.left() + 21.0;
                for (i, label) in [
                    "Todos", "1, 2, 3", "Passo 4", "Passo 5", "Passo 6", "Passo 7",
                ]
                .iter()
                .enumerate()
                {
                    let value = [0, 1, 4, 5, 6, 7][i];
                    let active = filter == value;
                    let g = galley(
                        ui,
                        label,
                        sans(12.5, Weight::SemiBold),
                        if active { p.accent } else { p.muted },
                        0.0,
                    );
                    let pill = Rect::from_min_size(
                        pos2(x, nav.center().y - 14.0),
                        vec2(g.size().x + 14.0, 28.0),
                    );
                    let r = ui.interact(pill, ui.id().with(("nav", i)), Sense::click());
                    if active || r.hovered() {
                        fill(
                            ui,
                            pill,
                            6,
                            if active {
                                p.accent.gamma_multiply(0.12)
                            } else {
                                p.header
                            },
                            Stroke::NONE,
                        );
                    }
                    ui.painter().galley(
                        pos2(pill.left() + 7.0, pill.center().y - g.size().y / 2.0),
                        g,
                        if active { p.accent } else { p.muted },
                    );
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        filter = value;
                    }
                    x = pill.right() + 8.0;
                }
                egui::ScrollArea::vertical()
                    .id_salt("deductions-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 22,
                                right: 22,
                                top: 20,
                                bottom: 20,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                crate::results::lgr_deductions(
                                    ui,
                                    p,
                                    &mut self.formulas,
                                    &result,
                                    filter,
                                );
                            });
                    });
            });
        let a = self.analyses.get_mut("lgr").unwrap();
        a.deduction_filter = filter;
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            a.deductions = false;
        }
    }

    /// `#modal-settings`: appearance, updates, repository and credits.
    fn settings_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("settings-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0,
                    if p.light {
                        Color32::from_rgba_unmultiplied(14, 20, 27, 115)
                    } else {
                        Color32::from_rgba_unmultiplied(3, 7, 18, 184)
                    },
                );
                if response.clicked() {
                    self.settings = false;
                }
            });
        let small = screen.width() < 380.0;
        let width = 678.0f32.min(screen.width() - if small { 12.0 } else { 32.0 });
        let compact = screen.width() < 600.0;
        let body_pad = if small {
            8.0
        } else if compact {
            16.0
        } else {
            24.0
        };
        let mut language = self.prefs.language.clone();
        let mut theme_choice = None;
        let mut scale_choice = None;
        let mut auto_check_toggled: Option<bool> = None;
        let mut updater_action = UpdaterUiAction::None;
        let mut open_url = None;
        let top = (screen.height() * 0.07).clamp(16.0, 72.0);
        egui::Area::new(egui::Id::new("settings")).order(egui::Order::Foreground).fixed_pos(pos2(screen.center().x - width / 2.0, screen.top() + top)).show(ctx, |ui| {
            let shadow = egui::Shadow { offset: [0, 20], blur: 45, spread: 0, color: Color32::from_black_alpha(if p.light { 40 } else { 140 }) };
            egui::Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.border_strong)).corner_radius(6).shadow(shadow).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                let (head, _) = ui.allocate_exact_size(vec2(width, 87.0), Sense::hover());
                fill(ui, head, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, p.header, Stroke::NONE);
                hline(ui, head.x_range(), head.bottom() - 1.0, p.border);
                let title_x = head.left() + if small { 12.0 } else { 76.0 };
                if !small {
                    let icon = Rect::from_min_size(pos2(head.left() + 24.0, head.center().y - 19.0), vec2(38.0, 38.0));
                    fill(ui, icon, 6, p.accent.gamma_multiply(0.12), Stroke::new(1.0, p.accent.gamma_multiply(0.3)));
                    icons::paint(ui, icon.shrink(9.0), icons::GEAR, p.accent);
                }
                let close = Rect::from_center_size(pos2(head.right() - if small { 23.0 } else { 42.0 }, head.center().y), vec2(32.0, 32.0));
                let text_width = (close.left() - title_x - 6.0).max(1.0);
                let g = kit::ellipsized(ui, "Configurações & Sobre", sans(if small { 15.0 } else { 18.5 }, Weight::Bold), p.text, 0.0, text_width);
                ui.painter().galley(pos2(title_x, head.center().y - 20.0), g, p.text);
                let g = kit::ellipsized(ui, concat!("ControLAB v", env!("CARGO_PKG_VERSION"), " • Engenharia de Controle"), sans(12.5, Weight::Regular), p.muted, 0.0, text_width);
                ui.painter().galley(pos2(title_x, head.center().y + 5.0), g, p.muted);
                let r = ui.interact(close, ui.id().with("close-settings"), Sense::click()).on_hover_text(tr(ui.ctx(), "Fechar"));
                if r.hovered() {
                    fill(ui, close, 4, p.inset, Stroke::NONE);
                }
                icons::paint(ui, close.shrink(7.0), icons::CLEAR, p.muted);
                if r.clicked() {
                    self.settings = false;
                }
                let body_height = (screen.height() - top * 2.0 - 87.0).max(40.0);
                egui::ScrollArea::vertical().id_salt("settings-body").max_height(body_height).min_scrolled_height(body_height.min(760.0)).show(ui, |ui| {
                    egui::Frame::new().inner_margin(body_pad).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        section(ui, p, None, "Aparência");
                        card(ui, p, |ui| {
                            ui.spacing_mut().item_spacing.y = 12.0;
                            row(ui, p, "Idioma do aplicativo", |ui| {
                                ui.set_max_width(ui.available_width().min(170.0));
                                kit::select_with(ui, p, egui::Id::new("settings-language"), &[["pt-BR".into(), "Português (Brasil)".into()], ["en".into(), "English".into()]], &mut language, sans(15.0, Weight::Regular), 42.0);
                            });
                            kit::paragraph(ui, "A escolha de idioma é salva neste dispositivo.", sans(14.6, Weight::Regular), p.text);
                            let theme = self.prefs.theme.clone();
                            row(ui, p, "Tema", |ui| {
                                if let Some(v) = joined(ui, p, "theme", &[("light", "Claro"), ("dark", "Escuro"), ("system", "Sistema")], &theme) {
                                    theme_choice = Some(v);
                                }
                            });
                            let scale = self.prefs.scale.to_string();
                            row(ui, p, "Tamanho da interface", |ui| {
                                if let Some(v) = joined(ui, p, "scale", &[("90", "90%"), ("100", "100%"), ("110", "110%"), ("125", "125%"), ("150", "150%")], &scale) {
                                    scale_choice = v.parse::<u32>().ok();
                                }
                            });
                        });
                        ui.add_space(24.0);
                        section(ui, p, Some(icons::EXPORT), "Atualizações do Aplicativo");
                        let env_info = self.updater_env.clone();
                        let channel = self.updater_channel;
                        let policy = self.updater_policy.clone();
                        let current_state = self.updater_state.clone();
                        let mut auto_check = self.prefs.auto_check_updates;
                        card(ui, p, |ui| {
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), 0.0),
                                if compact {
                                    egui::Layout::top_down(egui::Align::Min)
                                } else {
                                    egui::Layout::left_to_right(egui::Align::Center)
                                },
                                |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_max_width(if compact {
                                            ui.available_width()
                                        } else {
                                            (width - 48.0 - 30.0 - 195.0).max(160.0)
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            kit::text(ui, "Versão Instalada", sans(13.0, Weight::Regular), p.muted);
                                            badge(
                                                ui,
                                                concat!("v", env!("CARGO_PKG_VERSION")),
                                                mono(13.6, Weight::Bold),
                                                p.text,
                                                p.header,
                                                p.border,
                                            );
                                            badge(
                                                ui,
                                                &format!("Canal: {}", tr(ui.ctx(),channel.display_pt_br())),
                                                sans(11.5, Weight::SemiBold),
                                                p.muted,
                                                p.header,
                                                p.border,
                                            );
                                        });
                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            badge(
                                                ui,
                                                &env_info.summary_badge(),
                                                sans(11.5, Weight::SemiBold),
                                                p.accent,
                                                p.accent.gamma_multiply(0.1),
                                                p.accent.gamma_multiply(0.35),
                                            );
                                        });
                                        ui.add_space(6.0);
                                        let capability = if policy.trusted_keys.is_empty() {
                                            "Consulta e download disponíveis. Instalação automática sem chave confiável bloqueada."
                                        } else if env_info.install_format == controlab_updater::InstallFormat::LinuxPortable {
                                            "Nesta instalação portátil, baixe o AppImage e faça a substituição manualmente."
                                        } else {
                                            "A instalação exige um pacote compatível com SHA-256 e assinatura Ed25519 válidos."
                                        };
                                        kit::paragraph(ui, capability, sans(12.8, Weight::Regular), p.muted);
                                    });
                                    ui.allocate_ui_with_layout(
                                        vec2(ui.available_width(), 40.0),
                                        if compact {
                                            egui::Layout::left_to_right(egui::Align::Center)
                                        } else {
                                            egui::Layout::right_to_left(egui::Align::Center)
                                        },
                                        |ui| {
                                            let busy = current_state.is_busy();
                                            let label = match &current_state {
                                                UpdaterState::Checking => "Verificando...",
                                                UpdaterState::Idle => "Verificar Atualizações",
                                                _ => "Verificar Novamente",
                                            };
                                            if action_button(ui, p, icons::REFRESH, label, !busy).clicked() {
                                                updater_action = UpdaterUiAction::Check;
                                            }
                                        },
                                    );
                                },
                            );
                            ui.add_space(10.0);
                            if ui
                                .checkbox(
                                    &mut auto_check,
                                    egui::RichText::new(tr(ui.ctx(), "Verificar atualizações automaticamente ao iniciar"))
                                        .font(sans(13.0, Weight::Regular))
                                        .color(p.text),
                                )
                                .changed()
                            {
                                auto_check_toggled = Some(auto_check);
                            }
                            if !matches!(current_state, UpdaterState::Idle) {
                                ui.add_space(12.0);
                                update_box(
                                    ui,
                                    p,
                                    &current_state,
                                    &env_info,
                                    &policy,
                                    compact,
                                    &mut updater_action,
                                    &mut open_url,
                                );
                            }
                            ui.add_space(12.0);
                            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                            hline(ui, line.x_range(), line.top(), p.border);
                            ui.add_space(10.0);
                            if link(ui, p, "Ver histórico completo de versões e notas de lançamento (Releases)").clicked() {
                                open_url = Some(format!("{REPOSITORY}/releases"));
                            }
                        });
                        ui.add_space(24.0);
                        section(ui, p, Some(icons::GITHUB), "Repositório no GitHub");
                        card(ui, p, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                kit::paragraph(ui, "enthonyaraujo/controlab", crate::theme::mono(if small { 11.0 } else { 14.0 }, Weight::Bold), p.text);
                                ui.add_space(6.0);
                                badge(ui, "Open Source • MIT", sans(11.5, Weight::SemiBold), p.stable.fg, p.stable.bg, p.stable.border);
                            });
                            ui.add_space(8.0);
                            kit::paragraph(ui, "Código-fonte oficial, documentação, rastreamento de melhorias e instaladores para Linux, Windows e Android.", sans(13.0, Weight::Regular), p.muted);
                            ui.add_space(12.0);
                            ui.with_layout(if compact{egui::Layout::top_down(egui::Align::Min)}else{egui::Layout::left_to_right(egui::Align::Center)},|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if secondary_button(ui, p, icons::GITHUB, "Acessar Repositório").clicked() {
                                    open_url = Some(REPOSITORY.to_owned());
                                }
                                if secondary_button(ui, p, icons::INFO, "Reportar Erro (Issues)").clicked() {
                                    open_url = Some(format!("{REPOSITORY}/issues"));
                                }
                            });
                        });
                        ui.add_space(24.0);
                        let column_width = if small { ui.available_width() } else { (ui.available_width() - 10.0) / 2.0 };
                        ui.with_layout(if small { egui::Layout::top_down(egui::Align::Min) } else { egui::Layout::left_to_right(egui::Align::Min) }, |ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0,10.0);
                            for (label, value) in [("Desenvolvedor", "Enthony Araujo"), ("Licença", "MIT License")] {
                                kit::frame(p.surface, p.border, 4, egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                                    ui.set_width(column_width - 26.0);
                                    ui.vertical(|ui| {
                                        kit::spaced(ui, &label.to_uppercase(), sans(11.5, Weight::Bold), p.muted, 0.5);
                                        ui.add_space(4.0);
                                        kit::text(ui, value, sans(13.6, Weight::SemiBold), p.text);
                                    });
                                });
                            }
                        });
                    });
                });
            });
        });
        self.change_language(ctx, language);
        if let Some(theme) = theme_choice {
            self.prefs.theme = theme;
            self.apply_theme(ctx);
            self.save_preferences();
        }
        if let Some(scale) = scale_choice {
            self.prefs.scale = scale;
            ctx.request_repaint();
            self.save_preferences();
        }
        if let Some(enabled) = auto_check_toggled {
            self.prefs.auto_check_updates = enabled;
            self.save_preferences();
        }
        match updater_action {
            UpdaterUiAction::None => {}
            UpdaterUiAction::Check => self.trigger_update_check(),
            UpdaterUiAction::Download(update) => self.trigger_update_download(update, false),
            UpdaterUiAction::RequestDownloadAndInstall(update) => {
                let dirty_warn = if self.has_unsaved_work() {
                    format!(
                        "\n\n{}",
                        tr(
                            ctx,
                            "Salve os scripts e diagramas modificados antes de continuar."
                        )
                    )
                } else {
                    String::new()
                };
                let ver = update.version.clone();
                self.pending_update_install =
                    Some(PendingUpdateInstall::DownloadAndInstall(update));
                self.confirm = Some((
                    format!("Instalar ControLAB v{ver}"),
                    tr(
                        ctx,
                        &format!(
                            "Deseja baixar, verificar a integridade SHA-256 + assinatura Ed25519 e instalar o ControLAB v{ver} agora?"
                        ),
                    ) + &dirty_warn,
                ));
            }
            UpdaterUiAction::RequestInstallReady {
                update,
                file_path,
                integrity,
                signature,
            } => {
                let dirty_warn = if self.has_unsaved_work() {
                    format!(
                        "\n\n{}",
                        tr(
                            ctx,
                            "Salve os scripts e diagramas modificados antes de continuar."
                        )
                    )
                } else {
                    String::new()
                };
                let ver = update.version.clone();
                self.pending_update_install = Some(PendingUpdateInstall::InstallReady {
                    update,
                    file_path,
                    integrity,
                    signature,
                });
                self.confirm = Some((
                    format!("Confirmar instalação da v{ver}"),
                    tr(
                        ctx,
                        &format!(
                            "O instalador da versão v{ver} foi verificado. Deseja iniciar a instalação nativa agora?"
                        ),
                    ) + &dirty_warn,
                ));
            }
            UpdaterUiAction::Cancel => self.cancel_update(),
            UpdaterUiAction::Restart => self.request_restart(ctx),
            UpdaterUiAction::OpenAndroidUnknownSources => {
                if let Some(ref updater) = self.updater
                    && let Err(err) = updater.open_android_unknown_sources()
                {
                    self.toast(err, ToastKind::Error);
                }
            }
            UpdaterUiAction::ExportAndroidBackup => {
                #[cfg(target_os = "android")]
                match crate::android::updater::export_user_data_backup() {
                    Ok(path) => {
                        self.toast(format!("Backup exportado em: {path}"), ToastKind::Success)
                    }
                    Err(err) => self.toast(err, ToastKind::Error),
                }
                #[cfg(not(target_os = "android"))]
                self.toast(
                    "Backup Android disponível apenas no dispositivo Android.",
                    ToastKind::Info,
                );
            }
        }
        if let Some(url) = open_url {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.settings = false;
        }
    }
}

const REPOSITORY: &str = "https://github.com/enthonyaraujo/controLAB";

enum UpdaterUiAction {
    None,
    Check,
    Download(AvailableUpdate),
    RequestDownloadAndInstall(AvailableUpdate),
    RequestInstallReady {
        update: AvailableUpdate,
        file_path: std::path::PathBuf,
        integrity: IntegrityStatus,
        signature: SignatureStatus,
    },
    Cancel,
    Restart,
    OpenAndroidUnknownSources,
    ExportAndroidBackup,
}

#[allow(clippy::too_many_arguments)]
fn update_box(
    ui: &mut egui::Ui,
    p: &Palette,
    state: &UpdaterState,
    env_info: &EnvironmentInfo,
    policy: &controlab_updater::AuthenticityPolicy,
    compact: bool,
    action: &mut UpdaterUiAction,
    open_url: &mut Option<String>,
) {
    let (tone, title) = match state {
        UpdaterState::Idle => return,
        UpdaterState::Checking => (None, "Consultando lançamentos no GitHub...".to_owned()),
        UpdaterState::UpToDate {
            current_version, ..
        } => (
            Some(p.stable),
            format!("Você já está com a versão mais recente (v{current_version})!"),
        ),
        UpdaterState::Available(upd) => (
            Some(p.dependent),
            format!(
                "Nova versão disponível: v{}{}",
                upd.version,
                if upd.published_date_br.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", upd.published_date_br)
                }
            ),
        ),
        UpdaterState::Downloading { update, .. } => (
            Some(p.dependent),
            format!("Baixando ControLAB v{}...", update.version),
        ),
        UpdaterState::Verifying { update, .. } => (
            Some(p.dependent),
            format!(
                "Verificando integridade e assinatura da v{}...",
                update.version
            ),
        ),
        UpdaterState::ReadyToInstall {
            update,
            integrity,
            signature,
            ..
        } => {
            if policy.authorize_install(integrity, signature).is_ok() {
                (
                    Some(p.stable),
                    format!("ControLAB v{} pronto para instalar", update.version),
                )
            } else {
                (
                    Some(p.dependent),
                    format!("ControLAB v{} baixado", update.version),
                )
            }
        }
        UpdaterState::Installing { update, .. } => (
            Some(p.dependent),
            format!("Instalando ControLAB v{}...", update.version),
        ),
        UpdaterState::Completed { version, .. } => (
            Some(p.stable),
            if version.is_empty() {
                "Atualização concluída com sucesso!".to_owned()
            } else {
                format!("ControLAB v{version} instalado com sucesso!")
            },
        ),
        UpdaterState::Failed { stage, .. } => (
            Some(p.marginal),
            match stage {
                FailureStage::Check => "Não foi possível consultar atualizações".to_owned(),
                FailureStage::Download => "Falha no download da atualização".to_owned(),
                FailureStage::Verify => "Falha na verificação de segurança".to_owned(),
                FailureStage::Install => "Instalação não concluída".to_owned(),
            },
        ),
    };

    let (bg, border) = tone.map_or((p.inset, p.border), |t| (t.bg, t.border));
    kit::frame(bg, border, 4, 12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !title.is_empty() {
            kit::paragraph(
                ui,
                &title,
                sans(13.6, Weight::Bold),
                tone.map_or(p.text, |t| t.fg),
            );
            ui.add_space(6.0);
        }

        match state {
            UpdaterState::Idle => {}
            UpdaterState::Checking => {
                kit::paragraph(
                    ui,
                    "Consultando metadados de release, manifesto assinado e pacotes compatíveis...",
                    sans(13.0, Weight::Regular),
                    p.text,
                );
            }
            UpdaterState::UpToDate { .. } => {
                kit::paragraph(
                    ui,
                    &format!(
                        "Não há uma versão mais recente para {}.",
                        env_info.summary_badge()
                    ),
                    sans(13.0, Weight::Regular),
                    p.text,
                );
            }
            UpdaterState::Available(upd) => {
                render_available_details(ui, p, upd, policy, compact, action, open_url);
            }
            UpdaterState::Downloading {
                update,
                downloaded_bytes,
                total_bytes,
                speed_bps,
                ..
            } => {
                let pct = if *total_bytes > 0 {
                    ((*downloaded_bytes as f32 / *total_bytes as f32) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                progress_bar(ui, p, pct / 100.0);
                ui.add_space(6.0);
                let size_text = if *total_bytes > 0 {
                    format!(
                        "{:.0}% • {} / {}",
                        pct,
                        format_bytes_pt_br(*downloaded_bytes),
                        format_bytes_pt_br(*total_bytes)
                    )
                } else {
                    format!("{} baixados", format_bytes_pt_br(*downloaded_bytes))
                };
                let speed_text = if *speed_bps > 0 {
                    format!(" ({}/s)", format_bytes_pt_br(*speed_bps))
                } else {
                    String::new()
                };
                kit::paragraph(
                    ui,
                    &format!("{size_text}{speed_text}"),
                    mono(12.2, Weight::SemiBold),
                    p.text,
                );
                if let Some(ref art) = update.artifact {
                    ui.add_space(2.0);
                    kit::paragraph(ui, &art.filename, sans(12.0, Weight::Regular), p.muted);
                }
                ui.add_space(8.0);
                if secondary_button(ui, p, icons::CLEAR, "Cancelar").clicked() {
                    *action = UpdaterUiAction::Cancel;
                }
            }
            UpdaterState::Verifying { .. } => {
                kit::paragraph(
                    ui,
                    "Calculando SHA-256 e validando assinatura criptográfica Ed25519...",
                    sans(13.0, Weight::Regular),
                    p.text,
                );
            }
            UpdaterState::ReadyToInstall {
                update,
                file_path,
                integrity,
                signature,
            } => {
                render_verification_badges(ui, p, integrity, signature);
                ui.add_space(6.0);
                kit::paragraph(
                    ui,
                    &format!("Arquivo verificado: {}", file_path.display()),
                    mono(11.8, Weight::Regular),
                    p.muted,
                );
                if let Some(ref warn) = update.compatibility_warning {
                    ui.add_space(6.0);
                    kit::paragraph(ui, warn, sans(12.5, Weight::SemiBold), p.marginal.fg);
                }
                let can_install = policy.authorize_install(integrity, signature).is_ok();
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if action_button(ui, p, icons::EXPORT, "Instalar Atualização", can_install)
                        .clicked()
                    {
                        *action = UpdaterUiAction::RequestInstallReady {
                            update: (**update).clone(),
                            file_path: file_path.clone(),
                            integrity: integrity.clone(),
                            signature: signature.clone(),
                        };
                    }
                    if env_info.platform == controlab_updater::Platform::Android
                        && update.compatibility_warning.is_some()
                        && secondary_button(ui, p, icons::SAVE, "Exportar Backup").clicked()
                    {
                        *action = UpdaterUiAction::ExportAndroidBackup;
                    }
                });
                if !can_install {
                    ui.add_space(6.0);
                    kit::paragraph(
                        ui,
                        "Instalação automática bloqueada porque a assinatura Ed25519 não pôde ser validada. Use o link do GitHub Releases para inspeção manual.",
                        sans(12.2, Weight::Regular),
                        p.marginal.fg,
                    );
                }
                ui.add_space(8.0);
                if link(ui, p, "Abrir Release no GitHub →").clicked() {
                    *open_url = Some(update.release_url.clone());
                }
            }
            UpdaterState::Installing { message, .. } => {
                kit::paragraph(ui, message, sans(13.0, Weight::Regular), p.text);
            }
            UpdaterState::Completed {
                restart_required,
                message,
                ..
            } => {
                kit::paragraph(ui, message, sans(13.0, Weight::Regular), p.text);
                if *restart_required {
                    ui.add_space(10.0);
                    if action_button(ui, p, icons::REFRESH, "Reiniciar ControLAB", true).clicked() {
                        *action = UpdaterUiAction::Restart;
                    }
                }
            }
            UpdaterState::Failed {
                error,
                fallback_file,
                release_url,
                manual_instructions,
                needs_unknown_sources_permission,
                ..
            } => {
                kit::paragraph(
                    ui,
                    &error.user_message_pt_br(),
                    sans(13.0, Weight::Regular),
                    p.text,
                );
                if let Some(instructions) = manual_instructions {
                    ui.add_space(6.0);
                    kit::paragraph(ui, instructions, mono(11.8, Weight::Regular), p.text);
                } else if let Some(path) = fallback_file {
                    ui.add_space(6.0);
                    kit::paragraph(
                        ui,
                        &format!("Instalador verificado salvo em: {}", path.display()),
                        mono(11.8, Weight::Regular),
                        p.muted,
                    );
                }
                if *needs_unknown_sources_permission {
                    ui.add_space(8.0);
                    if action_button(
                        ui,
                        p,
                        icons::GEAR,
                        "Autorizar fontes externas no Android",
                        true,
                    )
                    .clicked()
                    {
                        *action = UpdaterUiAction::OpenAndroidUnknownSources;
                    }
                }
                if matches!(error, controlab_updater::UpdateError::SignatureConflict(_))
                    && env_info.platform == controlab_updater::Platform::Android
                {
                    ui.add_space(8.0);
                    if secondary_button(ui, p, icons::SAVE, "Exportar backup dos meus dados")
                        .clicked()
                    {
                        *action = UpdaterUiAction::ExportAndroidBackup;
                    }
                }
                ui.add_space(8.0);
                if link(ui, p, "Acessar Releases no GitHub").clicked() {
                    *open_url = Some(
                        release_url
                            .clone()
                            .unwrap_or_else(|| format!("{REPOSITORY}/releases")),
                    );
                }
            }
        }
    });
}

fn render_available_details(
    ui: &mut egui::Ui,
    p: &Palette,
    upd: &AvailableUpdate,
    policy: &controlab_updater::AuthenticityPolicy,
    compact: bool,
    action: &mut UpdaterUiAction,
    open_url: &mut Option<String>,
) {
    if let Some(ref art) = upd.artifact {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            badge(
                ui,
                &format!("Pacote: {}", art.format.label()),
                sans(11.5, Weight::SemiBold),
                p.text,
                p.header,
                p.border,
            );
            if art.size > 0 {
                badge(
                    ui,
                    &format!("Tamanho: {}", format_bytes_pt_br(art.size)),
                    mono(11.5, Weight::SemiBold),
                    p.text,
                    p.header,
                    p.border,
                );
            }
        });
        ui.add_space(6.0);
        kit::paragraph(ui, &art.filename, mono(11.8, Weight::Regular), p.muted);
    } else {
        kit::paragraph(
            ui,
            "Nenhum instalador compatível com esta plataforma/arquitetura foi encontrado nesta release.",
            sans(12.8, Weight::SemiBold),
            p.marginal.fg,
        );
    }

    ui.add_space(6.0);
    render_verification_badges(ui, p, &upd.integrity, &upd.signature);

    if let Some(ref warn) = upd.compatibility_warning {
        ui.add_space(6.0);
        kit::paragraph(ui, warn, sans(12.5, Weight::SemiBold), p.marginal.fg);
    }

    if !upd.release_notes.trim().is_empty() {
        ui.add_space(8.0);
        kit::frame(p.surface, p.border, 4, 8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::text(ui, "Notas de lançamento", sans(12.0, Weight::Bold), p.muted);
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt(("release-notes", &upd.version))
                .max_height(if compact { 110.0 } else { 140.0 })
                .show(ui, |ui| {
                    kit::paragraph(
                        ui,
                        upd.release_notes.trim(),
                        sans(12.4, Weight::Regular),
                        p.text,
                    );
                });
        });
    }

    if let Some(ref art) = upd.artifact {
        let can_auto_install = art.sha256.is_some()
            && policy
                .authorize_install(
                    &IntegrityStatus::Verified {
                        sha256: String::new(),
                        size: art.size,
                    },
                    &upd.signature,
                )
                .is_ok();
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().item_spacing.y = 8.0;
            if action_button(ui, p, icons::EXPORT, "Baixar e Instalar", can_auto_install).clicked()
            {
                *action = UpdaterUiAction::RequestDownloadAndInstall(upd.clone());
            }
            if secondary_button(ui, p, icons::EXPORT, "Baixar Atualização").clicked() {
                *action = UpdaterUiAction::Download(upd.clone());
            }
        });
        if !can_auto_install {
            ui.add_space(6.0);
            kit::paragraph(
                ui,
                "Instalação automática indisponível para esta release (manifesto sem assinatura Ed25519 confiável). Você ainda pode baixar ou abrir a página no GitHub Releases.",
                sans(12.0, Weight::Regular),
                p.muted,
            );
        }
    }

    ui.add_space(8.0);
    if link(ui, p, "Abrir Release no GitHub →").clicked() {
        *open_url = Some(upd.release_url.clone());
    }
}

fn render_verification_badges(
    ui: &mut egui::Ui,
    p: &Palette,
    integrity: &IntegrityStatus,
    signature: &SignatureStatus,
) {
    let (sig_fg, sig_bg, sig_border) = match signature {
        SignatureStatus::Verified { .. } => (p.stable.fg, p.stable.bg, p.stable.border),
        SignatureStatus::UnsignedLegacy => (p.muted, p.header, p.border),
        SignatureStatus::UntrustedKey { .. } | SignatureStatus::Invalid { .. } => {
            (p.marginal.fg, p.marginal.bg, p.marginal.border)
        }
    };
    let (int_fg, int_bg, int_border) = match integrity {
        IntegrityStatus::Verified { .. } => (p.stable.fg, p.stable.bg, p.stable.border),
        IntegrityStatus::Pending | IntegrityStatus::Unavailable => (p.muted, p.header, p.border),
        IntegrityStatus::Failed { .. } => (p.marginal.fg, p.marginal.bg, p.marginal.border),
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        badge(
            ui,
            &signature.display_pt_br(),
            sans(11.5, Weight::SemiBold),
            sig_fg,
            sig_bg,
            sig_border,
        );
        badge(
            ui,
            &integrity.display_pt_br(),
            sans(11.5, Weight::SemiBold),
            int_fg,
            int_bg,
            int_border,
        );
    });
}

fn progress_bar(ui: &mut egui::Ui, p: &Palette, fraction: f32) {
    let fraction = fraction.clamp(0.0, 1.0);
    let width = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
    fill(ui, rect, 5, p.header, Stroke::new(1.0, p.border));
    if fraction > 0.0 {
        let filled = Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height()));
        fill(ui, filled, 5, p.accent, Stroke::NONE);
    }
}

fn card(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    kit::frame(p.surface, p.border, 4, 14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

fn row(ui: &mut egui::Ui, p: &Palette, label: &str, control: impl FnOnce(&mut egui::Ui)) {
    if ui.available_width() < 380.0 {
        kit::paragraph(ui, label, sans(14.0, Weight::Regular), p.text);
        ui.add_space(6.0);
        ui.horizontal(|ui| control(ui));
        return;
    }
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        kit::text(ui, label, sans(14.0, Weight::Regular), p.text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}

/// `.appearance-seg`: joined buttons, the pressed one tinted with the accent.
fn joined(
    ui: &mut egui::Ui,
    p: &Palette,
    id: &str,
    options: &[(&str, &str)],
    value: &str,
) -> Option<String> {
    let size = if ui.available_width() < 207.0 {
        11.0
    } else {
        13.0
    };
    let font = sans(size, Weight::Regular);
    let mut widths: Vec<f32> = options
        .iter()
        .map(|(_, l)| galley(ui, l, font.clone(), p.text, 0.0).size().x + 26.0)
        .collect();
    let factor = (ui.available_width() / widths.iter().sum::<f32>()).min(1.0);
    for width in &mut widths {
        *width *= factor;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(widths.iter().sum(), 34.0), Sense::hover());
    fill(ui, rect, 4, p.surface, Stroke::new(1.0, p.border));
    let mut x = rect.left();
    let mut chosen = None;
    for (i, (key, label)) in options.iter().enumerate() {
        let seg = Rect::from_min_size(pos2(x, rect.top()), vec2(widths[i], rect.height()));
        let active = *key == value;
        let response = ui.interact(seg, ui.id().with((id, i)), Sense::click());
        if active {
            fill(
                ui,
                seg.shrink(1.0),
                3,
                p.accent.gamma_multiply(0.12),
                Stroke::NONE,
            );
        } else if response.hovered() {
            fill(ui, seg.shrink(1.0), 3, p.inset, Stroke::NONE);
        }
        if i > 0 {
            kit::vline(ui, seg.left(), seg.y_range(), p.border);
        }
        let g = galley(
            ui,
            label,
            sans(
                size,
                if active {
                    Weight::SemiBold
                } else {
                    Weight::Regular
                },
            ),
            if active { p.accent } else { p.muted },
            0.0,
        );
        ui.painter().galley(
            seg.center() - g.size() / 2.0,
            g,
            if active { p.accent } else { p.muted },
        );
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && !active
        {
            chosen = Some((*key).to_owned());
        }
        x += widths[i];
    }
    chosen
}

fn badge(
    ui: &mut egui::Ui,
    text: &str,
    font: egui::FontId,
    fg: Color32,
    bg: Color32,
    border: Color32,
) {
    let g = kit::wrapped(ui, text, font, fg, (ui.max_rect().width() - 12.0).max(65.0));
    let (rect, _) = ui.allocate_exact_size(g.size() + vec2(12.0, 6.0), Sense::hover());
    fill(ui, rect, 3, bg, Stroke::new(1.0, border));
    ui.painter().galley(rect.min + vec2(6.0, 3.0), g, fg);
}

fn action_button(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: icons::Icon,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let g = kit::wrapped(
        ui,
        label,
        sans(13.6, Weight::SemiBold),
        Color32::WHITE,
        (ui.max_rect().width() - 53.0).max(75.0),
    );
    let (rect, response) = ui.allocate_exact_size(
        vec2(g.size().x + 53.0, (g.size().y + 8.0).max(40.0)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let bg = if !enabled {
        p.primary.gamma_multiply(0.45)
    } else if response.hovered() {
        p.primary_hover
    } else {
        p.primary
    };
    fill(ui, rect, 4, bg, Stroke::new(1.0, p.accent_border));
    let fg = if enabled {
        Color32::WHITE
    } else {
        Color32::WHITE.gamma_multiply(0.75)
    };
    icons::paint(
        ui,
        Rect::from_min_size(
            pos2(rect.left() + 16.0, rect.center().y - 7.5),
            vec2(15.0, 15.0),
        ),
        icon,
        fg,
    );
    ui.painter().galley(
        pos2(rect.left() + 38.0, rect.center().y - g.size().y / 2.0),
        g,
        fg,
    );
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn secondary_button(
    ui: &mut egui::Ui,
    p: &Palette,
    icon: icons::Icon,
    label: &str,
) -> egui::Response {
    let g = kit::wrapped(
        ui,
        label,
        sans(13.0, Weight::SemiBold),
        p.text,
        (ui.max_rect().width() - 46.0).max(75.0),
    );
    let (rect, response) = ui.allocate_exact_size(
        vec2(g.size().x + 46.0, (g.size().y + 8.0).max(36.0)),
        Sense::click(),
    );
    fill(
        ui,
        rect,
        4,
        p.header,
        Stroke::new(
            1.0,
            if response.hovered() {
                p.accent
            } else {
                p.border
            },
        ),
    );
    icons::paint(
        ui,
        Rect::from_min_size(
            pos2(rect.left() + 14.0, rect.center().y - 7.5),
            vec2(15.0, 15.0),
        ),
        icon,
        p.text,
    );
    ui.painter().galley(
        pos2(rect.left() + 35.0, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn link(ui: &mut egui::Ui, p: &Palette, label: &str) -> egui::Response {
    let g = kit::wrapped(
        ui,
        label,
        sans(13.0, Weight::SemiBold),
        p.accent,
        (ui.available_width() - 20.0).max(80.0),
    );
    let (rect, response) = ui.allocate_exact_size(g.size() + vec2(20.0, 0.0), Sense::click());
    ui.painter().galley(rect.min, g.clone(), p.accent);
    icons::paint(
        ui,
        Rect::from_min_size(
            pos2(rect.left() + g.size().x + 6.0, rect.center().y - 7.0),
            vec2(14.0, 14.0),
        ),
        icons::EXTERNAL,
        p.accent,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `.section-label`: accent uppercase caption with an optional icon.
fn section(ui: &mut egui::Ui, p: &Palette, icon: Option<icons::Icon>, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if let Some(icon) = icon {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            icons::paint(ui, r, icon, p.accent);
        }
        kit::spaced(
            ui,
            &title.to_uppercase(),
            sans(12.5, Weight::Bold),
            p.accent,
            0.6,
        );
    });
    ui.add_space(10.0);
}

/// `.studio-dialog`-style confirmation; returns the choice once made.
fn modal_confirm(
    ctx: &egui::Context,
    p: &Palette,
    title: &str,
    message: &str,
    confirm: &str,
) -> Option<bool> {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("confirm-backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.painter().rect_filled(
                Rect::from_min_size(screen.min, screen.size()),
                0,
                Color32::from_black_alpha(115),
            );
            ui.allocate_exact_size(screen.size(), Sense::click());
        });
    let mut choice = None;
    egui::Area::new(egui::Id::new("confirm"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border_strong))
                .corner_radius(4)
                .inner_margin(22)
                .show(ui, |ui| {
                    ui.set_width(376.0f32.min((screen.width() - 64.0).max(140.0)));
                    kit::paragraph(ui, title, sans(18.0, Weight::SemiBold), p.text);
                    ui.add_space(16.0);
                    kit::paragraph(ui, message, sans(13.0, Weight::Regular), p.text);
                    ui.add_space(16.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if kit::bar_button(ui, p, confirm).clicked() {
                            choice = Some(true);
                        }
                        if kit::bar_button(ui, p, "Cancelar").clicked() {
                            choice = Some(false);
                        }
                    });
                });
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        choice = Some(false);
    }
    choice
}
