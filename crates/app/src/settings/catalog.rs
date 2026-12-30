//! Service list, search results and selected provider controls.
use super::*;
use ribotran_core::config::OFFLINE_DICTIONARY;

const SERVICE_ROW_HEIGHT: f32 = 49.;
const SERVICE_ROW_GAP: f32 = 3.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TranslationCatalog {
    All,
    Translators,
    Dictionaries,
}

impl TranslationCatalog {
    fn includes(self, def: &service::ServiceDefinition) -> bool {
        def.kind != ServiceKind::Translate
            || match self {
                Self::All => true,
                Self::Translators => !def.is_dictionary(),
                Self::Dictionaries => def.is_dictionary(),
            }
    }
}

/// A catalog group in the 添加服务 page: which definitions it lists, under one heading.
/// Services a list always shows (the model form, the local engines) are not offered again.
struct CatalogGroup {
    title: &'static str,
    note: &'static str,
    ids: Vec<&'static str>,
}

impl SettingsView {
    fn toggle_service_enabled(&mut self, kind: ServiceKind, id: String, cx: &mut Context<Self>) {
        let mut entry = {
            let state = self.model.read(cx);
            state.settings.service_entry(kind, &id)
        };
        if entry.id.is_empty() {
            return;
        }
        entry.enabled = !entry.enabled;
        if self.save_preference(cx, |next| next.set_service_entry(entry)) {
            self.model.read(cx).refresh_server_credentials();
        }
    }

    /// Open the add-service catalog for one list. The search field starts over so a
    /// leftover filter cannot hide everything on the next visit.
    pub(super) fn open_catalog(&mut self, kind: ServiceKind, cx: &mut Context<Self>) {
        if self.hold_service_draft(kind, cx) {
            return;
        }
        self.catalog_open.insert(kind);
        if kind == ServiceKind::Translate {
            self.translation_catalog = TranslationCatalog::All;
        }
        if let Some(input) = self.catalog_search_input.get(&kind) {
            input.update(cx, |input, cx| input.clear(cx));
        }
        self.clear_hint(cx);
        cx.notify();
    }

    /// The catalog's search field, created on first use.
    fn catalog_input(&mut self, kind: ServiceKind, cx: &mut Context<Self>) -> Entity<TextArea> {
        if let Some(input) = self.catalog_search_input.get(&kind) {
            return input.clone();
        }
        let input = cx.new(|cx| TextArea::new("查找服务", px(24.), cx));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.catalog_search_input.insert(kind, input.clone());
        input
    }

    /// Show a definition's form in the detail area; the row appears once saved.
    pub(super) fn select_definition(
        &mut self,
        kind: ServiceKind,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.selected_id(kind).as_deref() == Some(id) {
            if self.catalog_open.contains(&kind) {
                self.close_catalog(kind, cx);
            }
            return;
        }
        if self.hold_service_draft(kind, cx) {
            return;
        }
        self.catalog_open.remove(&kind);
        self.selected_services.insert(kind, id.to_string());
        if let Some(scroll) = self.service_scroll.get(&kind) {
            let added = added_definitions(&self.model.read(cx).settings, kind);
            if let Some(index) = base_service_ids(kind)
                .iter()
                .copied()
                .chain(added.iter().map(|d| d.id))
                .position(|candidate| candidate == id)
            {
                scroll.scroll_to_item(index);
            }
        }
        self.clear_hint(cx);
        self.load_service(kind, cx);
        cx.notify();
    }

    /// Close the catalog and fall back to the row that was open before it.
    fn close_catalog(&mut self, kind: ServiceKind, cx: &mut Context<Self>) {
        self.catalog_open.remove(&kind);
        self.clear_hint(cx);
        cx.notify();
    }

    /// Add a service from the catalog: save a disabled entry and open its form.
    pub(super) fn add_service(&mut self, kind: ServiceKind, id: &str, cx: &mut Context<Self>) {
        let name = service::definition(kind, id)
            .map(|definition| definition.name.to_string())
            .unwrap_or_else(|| id.to_string());
        if self.save_catalog_entry(kind, id, false, cx) {
            self.say(format!("已添加「{name}」"));
        }
    }

    pub(super) fn save_catalog_entry(
        &mut self,
        kind: ServiceKind,
        id: &str,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        // Quick Start can add a service directly, bypassing open_catalog.
        if self.hold_service_draft(kind, cx) {
            return false;
        }
        let result = self.model.update(cx, |state, cx| {
            let settings = catalog_settings(&state.settings, kind, id, primary);
            state.store.save_change(&state.settings, &settings)?;
            state.settings = settings;
            // The keychain can outlive a configuration file. A newly listed
            // service must show the same saved fields as it would after restart.
            if service::definition(kind, id).is_some_and(|d| d.fields.iter().any(|f| f.secret)) {
                state.reload_service_secrets();
            }
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = result {
            self.fail(format!("服务保存失败：{error}"));
            cx.notify();
            return false;
        }
        self.select_definition(kind, id, cx);
        if let Some(scroll) = self.service_scroll.get(&kind) {
            scroll.scroll_to_bottom();
        }
        true
    }

    /// Remove an added service: its entry, its selection and its secrets. A service the
    /// list always shows (the model form, the local engines) cannot be removed.
    fn remove_service(&mut self, kind: ServiceKind, id: &str, cx: &mut Context<Self>) {
        if is_base_service(kind, id) || self.hold_service_draft(kind, cx) {
            return;
        }
        if kind == ServiceKind::Translate && self.model.read(cx).settings.writing_service.id() == id
        {
            self.fail("此模型也用于写作，请先在「动作」中切换写作模型。");
            cx.notify();
            return;
        }
        let name = service::definition(kind, id)
            .map(|definition| definition.name.to_string())
            .unwrap_or_else(|| id.to_string());
        let had_secret = self
            .model
            .read(cx)
            .service_secrets
            .keys()
            .any(|(service_kind, service_id, _)| *service_kind == kind && service_id == id);
        let mut secrets = keychain::SecretChanges::default();
        if let Some(definition) = service::definition(kind, id) {
            for field in definition.fields.iter().filter(|field| field.secret) {
                secrets.remove_service_field(kind, id, field.key);
            }
        }
        let result = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.remove_service(kind, id);
            secrets.save_change(&state.store, &state.settings, &next)?;
            state.settings = next;
            state.reload_service_secrets();
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = result {
            self.fail(format!("移除服务失败，{error}"));
            cx.notify();
            return;
        }
        self.selected_services
            .insert(kind, initial_selection(&self.model.read(cx).settings, kind));
        self.service_scroll.remove(&kind);
        self.load_service(kind, cx);
        self.say(if had_secret {
            format!("已移除「{}」，密钥也删了", name)
        } else {
            format!("已移除「{}」", name)
        });
        cx.notify();
    }

    /// Choose the service a kind uses by default. The wordbook has no entry of its own:
    /// pressing it again turns 「收藏」 off in the panel.
    pub(super) fn set_primary_service(
        &mut self,
        kind: ServiceKind,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let saved = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            match kind {
                ServiceKind::Translate => next.set_translation_default(&id),
                ServiceKind::Recognize => next.recognize_service = id.clone(),
                ServiceKind::Tts => next.tts_service = id.clone(),
                ServiceKind::Collection => {
                    next.collection_service = if next.collection_service == id {
                        String::new()
                    } else {
                        id.clone()
                    };
                }
            }
            state.store.save_change(&state.settings, &next).map(|_| {
                state.settings = next;
                cx.notify();
            })
        });
        if let Err(error) = saved {
            self.fail(format!("设置默认服务失败，{error}"));
            cx.notify();
            return;
        }
        self.clear_hint(cx);
    }

    fn toggle_parallel_translation(&mut self, cx: &mut Context<Self>) {
        self.save_preference(cx, |next| {
            next.parallel_translation = !next.parallel_translation
        });
    }

    /// The services of one kind: a list of added rows, and the form of the open row beside
    /// it. The list ends with 「添加服务」, which turns the detail area into a catalog of
    /// the services not added yet.
    pub(super) fn service_section(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        kind: ServiceKind,
        viewport: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let primary = primary_service_id(settings, kind);
        let state = self.model.read(cx);
        let model_ready = kind == ServiceKind::Translate
            && (settings.is_model_service_complete(
                !state.api_key.is_empty() || state.credential_issues.model.is_some(),
            ) || crate::api::is_local(settings, ServiceKind::Translate, MODEL_SERVICE));
        let is_default = |id: &str| {
            (id == primary && (id != MODEL_SERVICE || model_ready))
                || (kind == ServiceKind::Translate && id == settings.dictionary_service)
        };
        let selected = self.selected_id(kind);
        let mut list = div()
            .w(px(LIST_WIDTH))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .p(px(6.));

        if matches!(kind, ServiceKind::Translate | ServiceKind::Recognize) {
            use TranslationSection::{Engines, Glossary, Recognition};
            let modes = [
                (Engines, "engines", "引擎"),
                (Recognition, "screenshots", "截图"),
                (Glossary, "glossary", "术语"),
            ];
            list = list.child(
                glass::rail(theme)
                    .mb(px(3.))
                    .justify_around()
                    .children(modes.map(|(mode, key, label)| {
                        let draft = match mode {
                            Engines => {
                                self.is_service_dirty(ServiceKind::Translate, cx)
                                    || self.is_model_dirty(cx)
                            }
                            Recognition => self.is_service_dirty(ServiceKind::Recognize, cx),
                            Glossary => self.glossary_dirty(cx),
                        };
                        let title = if draft && mode != self.translation_section {
                            format!("{label} •")
                        } else {
                            label.to_string()
                        };
                        TextButton::new(key, title)
                            .keyboard()
                            .variant(TextButtonVariant::Segment)
                            .selected(self.translation_section == mode)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.translation_section = mode;
                                window.focus(&this.focus_handle);
                                this.clear_hint(cx);
                                cx.notify();
                            }))
                    })),
            );
            if self.translation_section == Glossary {
                return self.glossary_section(theme, list, settings, cx);
            }
        }

        // Long service lists scroll inside their column. Keep the mode switch and
        // add button reachable while the details remain next to the selected row.
        let added = added_definitions(settings, kind);
        let base = base_service_ids(kind);
        let outside_list = match kind {
            ServiceKind::Translate => 259.,
            ServiceKind::Recognize => 220.,
            ServiceKind::Tts | ServiceKind::Collection => 168.,
        };
        let list_height = (viewport - outside_list).max(SERVICE_ROW_HEIGHT);
        let scroll = self.service_scroll.entry(kind).or_insert_with(|| {
            let handle = gpui::ScrollHandle::new();
            if let Some(index) = base
                .iter()
                .copied()
                .chain(added.iter().map(|d| d.id))
                .position(|id| Some(id) == selected.as_deref())
            {
                // scroll_to_item needs a previous layout. Seed the first frame from
                // the fixed row size and reveal only as much of the list as needed.
                let bottom =
                    SERVICE_ROW_HEIGHT + index as f32 * (SERVICE_ROW_HEIGHT + SERVICE_ROW_GAP);
                handle.set_offset(gpui::point(px(0.), px((list_height - bottom).min(0.))));
            }
            handle
        });
        let mut rows = div()
            .id(gpui::ElementId::Name(
                format!("services-{}", kind.key()).into(),
            ))
            .max_h(px(list_height))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .flex()
            .flex_col()
            .gap(px(SERVICE_ROW_GAP));
        for id in base {
            let (name, note) = if *id == MODEL_SERVICE && !model_ready {
                ("大模型", "待配置")
            } else {
                base_row_text(kind, id)
            };
            let id_owned = id.to_string();
            rows = rows.child(service_row(
                theme,
                kind,
                ServiceRow {
                    id,
                    name,
                    note,
                    in_use: is_default(id),
                    read_failed: state.credential_issues.for_service(kind, id).is_some(),
                    selected: !self.catalog_open.contains(&kind)
                        && selected.as_deref() == Some(*id),
                },
                cx.listener(move |this, _, _, cx| {
                    this.select_definition(kind, &id_owned, cx);
                }),
            ));
        }
        for definition in added {
            let id = definition.id.to_string();
            let in_use = is_default(definition.id);
            let note = service_caption(definition);
            let name = match definition.id {
                "translategemma" => "TranslateGemma",
                _ => definition.name,
            };
            rows = rows.child(service_row(
                theme,
                kind,
                ServiceRow {
                    id: definition.id,
                    name,
                    note,
                    in_use,
                    read_failed: state
                        .credential_issues
                        .for_service(kind, definition.id)
                        .is_some(),
                    selected: !self.catalog_open.contains(&kind)
                        && selected.as_deref() == Some(definition.id),
                },
                cx.listener(move |this, _, _, cx| this.select_definition(kind, &id, cx)),
            ));
        }
        list = list.child(rows);
        if kind == ServiceKind::Translate {
            // 并行翻译 applies to the whole list, so it sits under it, not inside one row.
            let parallel = settings.parallel_translation;
            list = list.child(
                div()
                    .id("parallel-translation")
                    .px(px(9.))
                    .h(px(36.))
                    .rounded(px(ui::RADIUS))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .tooltip(tooltip("同时向已启用的翻译服务发送原文"))
                    .hover(|style| style.bg(theme.surface_dim))
                    .active(|style| style.opacity(ui::PRESS))
                    .tab_index(0)
                    .focus(|s| s.border_2().border_color(theme.accent))
                    .map(|el| {
                        accessible::button(
                            el,
                            if parallel {
                                "关闭并行翻译"
                            } else {
                                "开启并行翻译，同时向已启用的翻译服务发送原文"
                            },
                            cx.listener(|this, _, _, cx| this.toggle_parallel_translation(cx)),
                        )
                    })
                    .child(div().text_size(px(ui::ROW_TITLE)).child("并行翻译"))
                    .child(toggle_switch(theme, "parallel-translation", parallel)),
            );
        }
        let catalog_open = self.catalog_open.contains(&kind);
        let add_text = if catalog_open {
            theme.accent_text
        } else {
            theme.text_secondary
        };
        list = list.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("add-service-{}", kind.key()).into(),
                ))
                .relative()
                .text_size(px(ui::LABEL))
                .child(crate::components::selection(
                    gpui::ElementId::Name(format!("catalog-pill-{}", kind.key()).into()),
                    catalog_open,
                    theme,
                    ui::RADIUS,
                ))
                .px(px(9.))
                .h(px(36.))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_color(add_text)
                .rounded(px(ui::RADIUS))
                .cursor_pointer()
                .hover(|style| style.bg(theme.surface_dim))
                .active(|style| style.opacity(ui::PRESS))
                .tab_index(0)
                .focus(|s| s.border_2().border_color(theme.accent))
                .map(|el| {
                    accessible::button(
                        el,
                        if catalog_open {
                            "关闭服务目录"
                        } else {
                            "添加服务"
                        },
                        cx.listener(move |this, _, _, cx| {
                            // The row is the catalog's one open/close control.
                            if this.catalog_open.contains(&kind) {
                                this.close_catalog(kind, cx);
                            } else {
                                this.open_catalog(kind, cx);
                            }
                        }),
                    )
                })
                .child(
                    gpui::svg()
                        .path("icons/plus.svg")
                        .size(px(14.))
                        .text_color(add_text),
                )
                .child("添加服务"),
        );

        let detail = if catalog_open {
            Some(self.service_catalog(theme, settings, kind, cx))
        } else {
            selected
                .filter(|id| !id.is_empty())
                .map(|id| self.service_detail(theme, settings, kind, &id, cx))
        };

        glass::pane(theme)
            .flex()
            .when(detail.is_none(), |row| row.w(px(LIST_WIDTH)))
            .child(list)
            .when_some(detail, |element, detail| {
                let key = if catalog_open {
                    "catalog".to_string()
                } else {
                    self.selected_id(kind).unwrap_or_default()
                };
                element.child(fade_in(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .my(px(12.))
                        .border_l_1()
                        .border_color(theme.border)
                        .px(px(16.))
                        .child(detail),
                    gpui::ElementId::Name(format!("service-detail-{}-{key}", kind.key()).into()),
                    FADE,
                ))
            })
            .into_any_element()
    }

    /// The add-service catalog: search, then every service this list does not show yet,
    /// grouped into free interfaces and ones that need an account.
    fn service_catalog(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        kind: ServiceKind,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let query = self
            .catalog_search_input
            .get(&kind)
            .map(|input| input.read(cx).text())
            .unwrap_or_default();
        let query = query.trim().to_lowercase();
        let groups = catalog_groups(kind);
        let added = added_definitions(settings, kind);
        let mut column = div().flex().flex_col().gap_4();
        let mut found_any = false;
        for group in groups {
            let matches: Vec<&service::ServiceDefinition> = group
                .ids
                .iter()
                .filter_map(|id| service::definition(kind, id))
                .filter(|definition| self.translation_catalog.includes(definition))
                .filter(|definition| added.iter().all(|added| added.id != definition.id))
                .filter(|definition| {
                    query.is_empty()
                        || definition.id == query
                        || definition.name.to_lowercase().contains(&query)
                        || definition.note.to_lowercase().contains(&query)
                })
                .collect();
            if matches.is_empty() {
                continue;
            }
            found_any = true;
            let mut grid = div().flex().flex_row().flex_wrap().gap_2();
            for definition in matches {
                let id = definition.id.to_string();
                grid = grid.child(
                    glass::raised(theme, ui::RADIUS)
                        .id(gpui::ElementId::Name(
                            format!("catalog-{}-{}", kind.key(), definition.id).into(),
                        ))
                        .tab_index(0)
                        .focus(|s| s.border_2().border_color(theme.accent))
                        .px(px(12.))
                        .py(px(8.))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.accent_soft))
                        .active(|style| style.opacity(ui::PRESS))
                        .map(|el| {
                            accessible::button(
                                el,
                                format!(
                                    "添加{}，{}",
                                    definition.name,
                                    if definition.is_local() {
                                        "本机"
                                    } else {
                                        "外部"
                                    }
                                ),
                                cx.listener(move |this, _, _, cx| this.add_service(kind, &id, cx)),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(ui::LABEL))
                                .text_color(theme.text_primary)
                                .child(definition.name.to_string()),
                        ),
                );
            }
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap_2()
                            .child(group_title(theme, group.title))
                            .child(
                                div()
                                    .text_size(px(ui::CAPTION))
                                    .text_color(theme.text_tertiary)
                                    .child(group.note),
                            ),
                    )
                    .child(grid),
            );
        }
        if !found_any {
            column = column.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_tertiary)
                    .child(if query.is_empty() {
                        "可用服务均已添加。请在左侧列表选择。"
                    } else {
                        "没有符合的服务。"
                    }),
            );
        }

        div()
            .py(px(5.))
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_size(px(ui::ROW_TITLE))
                    .font_weight(FontWeight::MEDIUM)
                    .child(match (kind, self.translation_catalog) {
                        (ServiceKind::Translate, TranslationCatalog::Dictionaries) => {
                            "添加词典".to_owned()
                        }
                        (ServiceKind::Translate, TranslationCatalog::Translators) => {
                            "添加翻译服务".to_owned()
                        }
                        _ => format!("添加{}", kind.title()),
                    }),
            )
            .child(self.catalog_search_shell(kind, cx))
            .child(column)
            .into_any_element()
    }

    /// The catalog's search field: the find icon sits inside the shell, and the whole shell
    /// takes the click. The 「添加服务」 row above is the only way back out.
    fn catalog_search_shell(
        &mut self,
        kind: ServiceKind,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let input = self.catalog_input(kind, cx);
        Field {
            input,
            kind: FieldKind::Search,
        }
        .into_any_element()
    }

    fn service_detail(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        kind: ServiceKind,
        id: &str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if kind == ServiceKind::Translate && id == MODEL_SERVICE {
            return self.model_detail(theme, settings, cx);
        }
        match service::definition(kind, id) {
            Some(definition) => self.service_editor(theme, settings, definition, cx),
            None => div().into_any_element(),
        }
    }

    fn service_editor(
        &mut self,
        theme: &Theme,
        settings: &ribotran_core::config::Settings,
        definition: &'static service::ServiceDefinition,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kind = definition.kind;
        let entry = settings.service_entry(kind, definition.id);
        let dictionary = definition.is_dictionary();
        let primary = if dictionary {
            settings.dictionary_service == definition.id
        } else {
            primary_service_id(settings, kind) == definition.id
        };
        let secrets = self.model.read(cx).service_secrets.clone();
        let has_fields = !definition.fields.is_empty();

        let mut editor = div().py(px(2.)).flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(ui::ROW_TITLE))
                        .font_weight(FontWeight::MEDIUM)
                        .child(definition.name),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .when(kind == ServiceKind::Translate, |element| {
                            let enabled = entry.enabled;
                            element.child(
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("service-enabled-{}-{}", kind.key(), definition.id)
                                            .into(),
                                    ))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .active(|style| style.opacity(ui::PRESS))
                                    .on_click(cx.listener({
                                        let id = definition.id.to_string();
                                        move |this, _, _, cx| {
                                            this.toggle_service_enabled(kind, id.clone(), cx)
                                        }
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(ui::CAPTION))
                                            .text_color(if enabled {
                                                theme.accent_text
                                            } else {
                                                theme.text_secondary
                                            })
                                            .child("并行时使用"),
                                    )
                                    .child(toggle_switch(
                                        theme,
                                        &format!(
                                            "service-enabled-{}-{}",
                                            kind.key(),
                                            definition.id
                                        ),
                                        enabled,
                                    )),
                            )
                        })
                        .when(primary && kind != ServiceKind::Collection, |element| {
                            // Only the wordbook can switch off by pressing its own row;
                            // everywhere else 「使用中」 is a state, not a button.
                            element.child(in_use_mark(
                                theme,
                                match kind {
                                    ServiceKind::Translate if dictionary => "默认查词",
                                    ServiceKind::Translate => "默认翻译",
                                    _ => "使用中",
                                },
                            ))
                        })
                        .when(!primary || kind == ServiceKind::Collection, |element| {
                            element.child(
                                TextButton::new(
                                    gpui::ElementId::Name(
                                        format!("service-primary-{}-{}", kind.key(), definition.id)
                                            .into(),
                                    ),
                                    match kind {
                                        ServiceKind::Translate if dictionary => "设为默认词典",
                                        ServiceKind::Translate => "设为默认翻译",
                                        _ if primary => "使用中",
                                        _ => "设为默认",
                                    },
                                )
                                .keyboard()
                                .on_click(cx.listener({
                                    let id = definition.id.to_string();
                                    move |this, _, _, cx| {
                                        this.set_primary_service(kind, id.clone(), cx)
                                    }
                                })),
                            )
                        })
                        .when(!is_base_service(kind, definition.id), |element| {
                            element.child(
                                TextButton::icon_only(
                                    gpui::ElementId::Name(
                                        format!("service-remove-{}-{}", kind.key(), definition.id)
                                            .into(),
                                    ),
                                    "icons/delete.svg",
                                    "移除服务",
                                )
                                .on_click(cx.listener({
                                    let id = definition.id.to_string();
                                    move |this, _, _, cx| this.remove_service(kind, &id, cx)
                                })),
                            )
                        }),
                ),
        );

        if has_fields {
            let label_width = definition
                .fields
                .iter()
                .map(|f| match f.label.chars().count() {
                    0..=7 => 62.,
                    8..=10 => 86.,
                    _ => 118.,
                })
                .fold(62_f32, f32::max);
            let mut fields = div().flex().flex_col().gap_2();
            for field in definition.fields {
                let Some(input) = self.service_input(kind, definition.id, field) else {
                    continue;
                };
                let saved_secret = secrets.contains_key(&(
                    definition.kind,
                    definition.id.to_string(),
                    field.key.to_string(),
                ));
                let detail = if field.secret {
                    if self
                        .model
                        .read(cx)
                        .credential_issues
                        .for_service(kind, definition.id)
                        .is_some()
                    {
                        Some("请先重试读取已保存的密钥。".to_string())
                    } else if saved_secret {
                        Some("已保存在系统凭据中，留空沿用。".to_string())
                    } else {
                        Some("密钥仅保存在系统凭据中。".to_string())
                    }
                } else if field.default.is_empty() || input.read(cx).text() == field.default {
                    None
                } else {
                    Some(format!("默认：{}", field.default))
                };
                let control = if field.secret {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div().flex_1().min_w(px(0.)).child(
                                Field {
                                    input,
                                    kind: FieldKind::Line,
                                }
                                .into_any_element(),
                            ),
                        )
                        .when(saved_secret, |element| {
                            element.child(
                                TextButton::new(
                                    gpui::ElementId::Name(
                                        format!(
                                            "clear-secret-{}-{}-{}",
                                            kind.key(),
                                            definition.id,
                                            field.key
                                        )
                                        .into(),
                                    ),
                                    "清除",
                                )
                                .on_click(cx.listener({
                                    let field = *field;
                                    move |this, _, _, cx| {
                                        this.clear_service_secret(kind, &field, cx)
                                    }
                                })),
                            )
                        })
                        .into_any_element()
                } else {
                    Field {
                        input,
                        kind: FieldKind::Line,
                    }
                    .into_any_element()
                };
                fields = fields.child(field_row_with_width(
                    theme,
                    field.label,
                    label_width,
                    control,
                    detail,
                ));
            }
            editor = editor.child(fields);
        }

        if !has_fields || definition.is_local() {
            editor = editor.child(
                div()
                    .text_size(px(ui::CAPTION))
                    .line_height(px(ui::CAPTION_LINE))
                    .text_color(theme.text_secondary)
                    .child(if definition.id == OFFLINE_DICTIONARY {
                        "已内置，可直接离线查询英文单词和短语。更换默认词典后，整句和文档翻译仍沿用默认翻译服务。"
                    } else {
                        definition.note
                    }),
            );
        }
        if service_forms::is_optional_model(definition) {
            editor = editor.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.model_button(definition, settings, false, cx))
                    .when_some(definition.ollama_model(), |row, model| {
                        row.child(
                            div()
                                .text_size(px(ui::CAPTION))
                                .text_color(theme.text_secondary)
                                .child(model),
                        )
                    }),
            );
        }
        editor.into_any_element()
    }
}

/// The service each kind uses by default.
pub(super) fn primary_service_id(
    settings: &ribotran_core::config::Settings,
    kind: ServiceKind,
) -> &str {
    match kind {
        ServiceKind::Translate => &settings.translate_service,
        ServiceKind::Recognize => &settings.recognize_service,
        ServiceKind::Tts => &settings.tts_service,
        ServiceKind::Collection => &settings.collection_service,
    }
}

/// Which row a list opens on: the kind's default service when it has been added, and the
/// first base row otherwise. A saved id from an older build is not trusted to exist.
pub(super) fn initial_selection(
    settings: &ribotran_core::config::Settings,
    kind: ServiceKind,
) -> String {
    let primary = primary_service_id(settings, kind);
    let known = if is_base_service(kind, primary) {
        true
    } else {
        settings
            .services
            .iter()
            .any(|entry| entry.kind == kind && entry.id == primary)
    };
    if known {
        return primary.to_string();
    }
    base_service_ids(kind)
        .first()
        .map(|id| id.to_string())
        .unwrap_or_default()
}

pub(super) fn is_base_service(kind: ServiceKind, id: &str) -> bool {
    base_service_ids(kind).contains(&id)
}

// Keep long explanations in the service detail view and the catalog.
fn service_caption(definition: &service::ServiceDefinition) -> &'static str {
    match (definition.kind, definition.id) {
        (ServiceKind::Recognize, SYSTEM_OCR) => "本机识别",
        (ServiceKind::Recognize, "rapid") => "内置 · 离线识别",
        (ServiceKind::Tts, "system") => "本机离线朗读",
        (ServiceKind::Translate, OFFLINE_DICTIONARY) => "查词和短语 · 本机",
        (ServiceKind::Translate, "translategemma") => "本机 · 4B 专用翻译",
        (ServiceKind::Translate, "qwen3") => "本机 · 翻译和写作",
        (ServiceKind::Translate, "qwen3-small") => "本机 · 短句和校对",
        (ServiceKind::Recognize, "glm-ocr") => "本机 · 复杂版面",
        (ServiceKind::Tts, "phonon") => "本机 · 英文朗读",
        (ServiceKind::Tts, "kokoro") => "本机 · 多语朗读",
        (ServiceKind::Translate, "google") => "免费接口 · 可自建",
        (ServiceKind::Translate, "bing") => "使用 Azure 密钥",
        (ServiceKind::Translate, "deepl") => "Free、Pro 和 DeepLX",
        (ServiceKind::Translate, "transmart") => "腾讯接口 · 可自建",
        (ServiceKind::Translate | ServiceKind::Tts, "lingva") => "使用可信实例",
        (ServiceKind::Recognize, "qrcode") => "本机解码二维码",
        (ServiceKind::Recognize, "xfyun") => "中英文混排识别",
        (ServiceKind::Recognize, "ocrspace") => "免费文字识别",
        (ServiceKind::Recognize, "baidu_img" | "tencent_img") => "识别并翻译图片",
        (ServiceKind::Collection, "anki") => "通过 AnkiConnect 写入",
        (ServiceKind::Collection, "webhook") => "发送 JSON 到自建地址",
        _ => definition.note,
    }
}

/// The list row of a base service. The model service has no ServiceDefinition.
fn base_row_text(kind: ServiceKind, id: &str) -> (&'static str, &'static str) {
    if kind == ServiceKind::Translate && id == MODEL_SERVICE {
        return ("大模型", "翻译、解读与改写");
    }
    match service::definition(kind, id) {
        Some(definition) => (definition.name, service_caption(definition)),
        None => ("", ""),
    }
}

fn catalog_settings(
    current: &ribotran_core::config::Settings,
    kind: ServiceKind,
    id: &str,
    primary: bool,
) -> ribotran_core::config::Settings {
    let mut settings = current.clone();
    let entry = settings.service_entry(kind, id);
    settings.set_service_entry(entry);
    if primary && kind == ServiceKind::Translate {
        settings.set_translation_default(id);
    }
    settings
}

/// The services the user added, in configuration order.
pub(super) fn added_definitions(
    settings: &ribotran_core::config::Settings,
    kind: ServiceKind,
) -> Vec<&'static service::ServiceDefinition> {
    settings
        .services
        .iter()
        .filter(|entry| entry.kind == kind)
        .filter_map(|entry| service::definition(kind, &entry.id))
        .filter(|definition| !is_base_service(kind, definition.id))
        .collect()
}

/// Keep local models together and separate from free online services.
fn catalog_groups(kind: ServiceKind) -> Vec<CatalogGroup> {
    let offered = |definition: &&service::ServiceDefinition| !is_base_service(kind, definition.id);
    let local: Vec<_> = service::definitions(kind)
        .iter()
        .filter(|def| def.is_local() && offered(def))
        .map(|def| def.id)
        .collect();
    let free: Vec<&'static str> = service::definitions(kind)
        .iter()
        .filter(|definition| definition.free && !definition.is_local() && offered(definition))
        .map(|definition| definition.id)
        .collect();
    let keyed: Vec<&'static str> = service::definitions(kind)
        .iter()
        .filter(|definition| !definition.free && offered(definition))
        .map(|definition| definition.id)
        .collect();
    let mut groups = Vec::new();
    if !local.is_empty() {
        groups.push(CatalogGroup {
            title: "本机处理",
            note: "模型按需下载",
            ids: local,
        });
    }
    if !free.is_empty() {
        groups.push(CatalogGroup {
            title: "免费使用",
            note: "不需要账号或密钥",
            ids: free,
        });
    }
    if !keyed.is_empty() {
        groups.push(CatalogGroup {
            title: "需要密钥",
            note: "在服务官网申请后填进来",
            ids: keyed,
        });
    }
    groups
}

/// One row in the service list; only the default service gets a status label.
struct ServiceRow<'a> {
    id: &'static str,
    name: &'a str,
    note: &'a str,
    in_use: bool,
    read_failed: bool,
    selected: bool,
}

fn service_row(
    theme: &Theme,
    kind: ServiceKind,
    row: ServiceRow<'_>,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let ServiceRow {
        id,
        name,
        note,
        in_use,
        read_failed,
        selected,
    } = row;
    let note = if read_failed {
        "密钥读取失败"
    } else if in_use && kind == ServiceKind::Translate {
        match service::definition(kind, id) {
            Some(def) if def.is_dictionary() && def.is_local() => "默认查词 · 本机",
            Some(def) if def.is_dictionary() => "默认查词 · 外部",
            Some(def) if def.is_local() => "默认翻译 · 本机",
            Some(_) => "默认翻译 · 外部",
            None => "默认翻译",
        }
    } else {
        note
    };
    // The same service id can be listed under two kinds (百度 translate and 百度 OCR), so
    // the element carries the kind too.
    div()
        .id(gpui::ElementId::Name(
            format!("service-row-{}-{id}", kind.key()).into(),
        ))
        .tab_index(0)
        .focus(|s| s.border_2().border_color(theme.accent))
        .when(
            name.chars().count() > 8 || note.chars().count() > 9,
            |row| row.tooltip(tooltip(format!("{name} · {note}"))),
        )
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .px(px(8.))
        .h(px(SERVICE_ROW_HEIGHT))
        .rounded(px(ui::RADIUS))
        .relative()
        .cursor_pointer()
        .hover(|style| style.bg(theme.surface_dim))
        .active(|style| style.opacity(ui::PRESS))
        .map(|el| {
            accessible::button(
                el,
                format!("{name}，{note}{}", if selected { "，已选中" } else { "" }),
                listener,
            )
        })
        .child(crate::components::selection(
            gpui::ElementId::Name(format!("service-pill-{}-{id}", kind.key()).into()),
            selected,
            theme,
            ui::RADIUS,
        ))
        .child(glyph(
            match kind {
                ServiceKind::Translate
                    if matches!(
                        id,
                        MODEL_SERVICE
                            | "gemini"
                            | "chatglm"
                            | "qwen3"
                            | "qwen3-small"
                            | "translategemma"
                    ) =>
                {
                    "icons/model.svg"
                }
                ServiceKind::Translate if id.ends_with("dict") => "icons/book.svg",
                ServiceKind::Translate => "icons/globe.svg",
                ServiceKind::Recognize if id == "rapid" => "icons/bolt.svg",
                ServiceKind::Recognize if id == "qrcode" => "icons/qr.svg",
                ServiceKind::Recognize if id.ends_with("_img") => "icons/picture.svg",
                ServiceKind::Recognize => "icons/scan.svg",
                ServiceKind::Tts => "icons/voice.svg",
                ServiceKind::Collection => "icons/bookmark.svg",
            },
            17.,
            if selected {
                theme.accent_text
            } else {
                theme.text_secondary
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(ui::ROW_TITLE))
                        .line_height(px(19.))
                        .truncate()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected {
                            theme.accent_text
                        } else {
                            theme.text_primary
                        })
                        .child(name.to_string()),
                )
                .child(
                    div()
                        .text_size(px(ui::CAPTION))
                        .line_height(px(17.))
                        .truncate()
                        .text_color(theme.text_secondary)
                        .child(note.to_string()),
                ),
        )
        .when(in_use, |element| {
            element.child(
                gpui::svg()
                    .path("icons/check.svg")
                    .size(px(15.))
                    .flex_shrink_0()
                    .text_color(theme.accent_text),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_a_dictionary_keeps_the_sentence_engine() {
        let s = catalog_settings(
            &ribotran_core::Settings::default(),
            ServiceKind::Translate,
            "google",
            true,
        );
        let s = catalog_settings(&s, ServiceKind::Translate, "bing_dict", true);
        assert_eq!(s.translate_service, "google");
        assert_eq!(s.dictionary_service, "bing_dict");
        assert!(is_base_service(ServiceKind::Translate, OFFLINE_DICTIONARY));
    }

    #[test]
    fn a_service_list_opens_on_its_default_and_survives_a_stale_id() {
        let settings = ribotran_core::config::Settings::default();
        assert_eq!(
            initial_selection(&settings, ServiceKind::Translate),
            MODEL_SERVICE
        );
        // The default speech service ships added, so the list opens on it.
        assert_eq!(
            initial_selection(&settings, ServiceKind::Tts),
            settings.tts_service
        );

        // A saved id that was never added falls back to the first base row.
        let mut stale = settings.clone();
        stale.tts_service = "gone".to_string();
        assert_eq!(
            initial_selection(&stale, ServiceKind::Tts),
            base_service_ids(ServiceKind::Tts)[0]
        );
        assert_eq!(
            initial_selection(&stale, ServiceKind::Translate),
            MODEL_SERVICE
        );
    }

    #[test]
    fn screenshot_list_opens_on_bundled_rapid_or_the_saved_engine() {
        let kind = ServiceKind::Recognize;
        let mut settings = ribotran_core::Settings::default();
        assert_eq!(initial_selection(&settings, kind), "rapid");
        assert_eq!(
            base_row_text(kind, "rapid"),
            ("Rapid OCR", "内置 · 离线识别")
        );
        for id in [SYSTEM_OCR, "rapid", "qrcode"] {
            assert!(is_base_service(kind, id));
            settings.recognize_service = id.into();
            assert_eq!(initial_selection(&settings, kind), id);
        }
        settings.set_service_entry(service::ServiceEntry::new(kind, "glm-ocr"));
        settings.recognize_service = "glm-ocr".into();
        assert_eq!(initial_selection(&settings, kind), "glm-ocr");
    }

    #[test]
    fn quick_start_persists_a_single_default_without_parallel_requests() {
        let settings =
            catalog_settings(&Default::default(), ServiceKind::Translate, "google", true);
        let settings =
            catalog_settings(&settings, ServiceKind::Translate, "google", true).normalized();
        assert_eq!(settings.translate_service, "google");
        assert_eq!(
            added_definitions(&settings, ServiceKind::Translate).len(),
            1
        );
        assert!(settings.enabled_services(ServiceKind::Translate).is_empty());
    }

    #[test]
    fn a_service_is_offered_once_added_and_gone_once_removed() {
        let mut settings = ribotran_core::config::Settings::default();
        assert!(added_definitions(&settings, ServiceKind::Translate).is_empty());

        settings = catalog_settings(&settings, ServiceKind::Translate, "deepl", false);
        assert_eq!(
            added_definitions(&settings, ServiceKind::Translate)
                .iter()
                .map(|definition| definition.id)
                .collect::<Vec<_>>(),
            vec!["deepl"]
        );

        assert!(settings.remove_service(ServiceKind::Translate, "deepl"));
        assert!(added_definitions(&settings, ServiceKind::Translate).is_empty());

        // The base rows are neither offered by the catalog nor removable.
        assert!(!settings.remove_service(ServiceKind::Translate, MODEL_SERVICE));
        assert!(is_base_service(ServiceKind::Translate, MODEL_SERVICE));
        assert!(
            !catalog_groups(ServiceKind::Translate)
                .iter()
                .any(|group| group.ids.contains(&MODEL_SERVICE))
        );
    }

    #[test]
    fn removing_a_default_service_falls_back_to_the_base_one() {
        let mut settings = ribotran_core::config::Settings {
            translate_service: "deepl".to_string(),
            ..Default::default()
        };
        settings.set_service_entry(service::ServiceEntry::new(ServiceKind::Translate, "deepl"));

        assert!(settings.remove_service(ServiceKind::Translate, "deepl"));
        assert_eq!(settings.translate_service, MODEL_SERVICE);

        settings.recognize_service = "baidu".to_string();
        settings.set_service_entry(service::ServiceEntry::new(ServiceKind::Recognize, "baidu"));
        assert!(settings.remove_service(ServiceKind::Recognize, "baidu"));
        assert_eq!(
            settings.recognize_service,
            ribotran_core::config::DEFAULT_OCR
        );
    }

    #[test]
    fn service_center_catalog_filters_translators_and_dictionaries_by_kind() {
        let t = service::definition(ServiceKind::Translate, "qwen3").unwrap();
        let d = service::definition(ServiceKind::Translate, "bing_dict").unwrap();
        let ocr = service::definition(ServiceKind::Recognize, "system").unwrap();
        assert!(TranslationCatalog::Translators.includes(t));
        assert!(!TranslationCatalog::Translators.includes(d));
        assert!(!TranslationCatalog::Dictionaries.includes(t));
        assert!(TranslationCatalog::Dictionaries.includes(d));
        assert!(TranslationCatalog::All.includes(t));
        assert!(TranslationCatalog::All.includes(d));
        assert!(TranslationCatalog::Dictionaries.includes(ocr));
    }

    #[test]
    fn the_catalog_splits_free_services_from_ones_needing_a_key() {
        for kind in KIND_ORDER {
            for group in catalog_groups(kind) {
                assert!(!group.ids.is_empty());
                for id in group.ids {
                    let definition = service::definition(kind, id).expect(id);
                    assert!(!is_base_service(kind, id));
                    assert_eq!(
                        group.title != "需要密钥",
                        definition.free,
                        "{} 在 {} 组",
                        id,
                        group.title
                    );
                    assert_eq!(group.title == "本机处理", definition.is_local());
                }
            }
        }
        // Every non-base service is offered exactly once.
        for kind in KIND_ORDER {
            let count: usize = catalog_groups(kind)
                .iter()
                .map(|group| group.ids.len())
                .sum();
            assert_eq!(
                count,
                service::definitions(kind)
                    .iter()
                    .filter(|definition| !is_base_service(kind, definition.id))
                    .count()
            );
        }
    }
}
