//! The glossary has its own draft. An engine change or visiting the OCR pane
//! must never save a partially typed line.
use super::*;
use ribotran_core::glossary::{EnglishSpelling, Term, format_entries, parse};

/// Show the same validation while editing and at commit time. In particular,
/// keep a draft based on an older file until the user chooses how to merge it.
fn validate_draft(
    input: &str,
    saved: &str,
    current: &[Term],
    target: &str,
) -> Result<Vec<Term>, String> {
    if saved != format_entries(current) {
        return Err("术语已在外部更新。请先复制草稿，再点「放弃」载入最新术语。".into());
    }
    parse(input, target)
}

impl SettingsView {
    pub(super) fn glossary_editor(
        model: &Entity<AppState>,
        cx: &mut Context<Self>,
    ) -> (String, Entity<TextArea>) {
        let saved = format_entries(&model.read(cx).settings.glossary);
        let editor = cx.new(|cx| {
            TextArea::new("code review = 代码评审", px(198.), cx)
                .accessibility("个人术语，每行一条", false)
        });
        editor.update(cx, |input, cx| input.set_text(saved.clone(), cx));
        cx.observe(&editor, |this, _, cx| {
            if this.glossary_dirty(cx) {
                if this.tab == SettingsTab::Translate
                    && this.translation_section == TranslationSection::Glossary
                {
                    this.clear_hint(cx);
                }
            } else if this.glossary_saved != format_entries(&this.model.read(cx).settings.glossary)
            {
                // The user undid their last edit after an external change.
                this.load_glossary(cx);
            }
            cx.notify();
        })
        .detach();
        (saved, editor)
    }

    pub(super) fn glossary_dirty(&self, cx: &App) -> bool {
        self.glossary_input.read(cx).text() != self.glossary_saved
    }

    pub(super) fn load_glossary(&mut self, cx: &mut Context<Self>) {
        self.glossary_saved = format_entries(&self.model.read(cx).settings.glossary);
        self.glossary_input.update(cx, |input, cx| {
            input.set_text(self.glossary_saved.clone(), cx)
        });
    }

    pub(super) fn save_glossary(&mut self, cx: &mut Context<Self>) -> bool {
        let settings = &self.model.read(cx).settings;
        let (target, _) = settings.request_languages();
        let terms = match validate_draft(
            self.glossary_input.read(cx).text(),
            &self.glossary_saved,
            &settings.glossary,
            &target,
        ) {
            Ok(terms) => terms,
            Err(error) => {
                self.fail(error);
                cx.notify();
                return false;
            }
        };
        let count = terms.len();
        let result = self.model.update(cx, |state, cx| {
            let mut next = state.settings.clone();
            next.glossary = terms;
            state.store.save_change(&state.settings, &next)?;
            state.settings = next;
            cx.notify();
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = result {
            self.fail(format!("保存术语失败，{error}"));
            cx.notify();
            return false;
        }
        self.load_glossary(cx);
        self.say(format!("已保存 {count} 条术语"));
        cx.notify();
        true
    }

    pub(super) fn glossary_section(
        &self,
        theme: &Theme,
        list: gpui::Div,
        settings: &ribotran_core::Settings,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (target, _) = settings.request_languages();
        let input = self.glossary_input.read(cx).text();
        let draft_count = if input == self.glossary_saved {
            Ok(settings.glossary.len())
        } else {
            validate_draft(input, &self.glossary_saved, &settings.glossary, &target)
                .map(|terms| terms.len())
        };
        let tip = |text: &str| {
            accessible::description(
                div()
                    .relative()
                    .text_size(px(ui::CAPTION))
                    .line_height(px(19.))
                    .text_color(theme.text_secondary)
                    .child(text.to_string()),
                text.to_owned(),
            )
        };
        use EnglishSpelling::*;
        let side = list.child(
            div()
                .p(px(10.))
                .flex()
                .flex_col()
                .gap_2()
                .child(group_title(theme, "匹配规则"))
                .child(tip("长词优先。含大写字母时区分大小写，如 US。"))
                .child(tip("整段命中在本机翻译。句中术语先用编号替代，译后还原。"))
                .child(div().mt(px(6.)).child(group_title(theme, "英文译文拼写")))
                .child(
                    glass::rail(theme).justify_around().children(
                        [
                            (Original, "as-is", "原样"),
                            (American, "us", "美式"),
                            (British, "gb", "英式"),
                        ]
                        .map(|(style, id, label)| {
                            TextButton::new(id, label)
                                .keyboard()
                                .variant(TextButtonVariant::Segment)
                                .selected(settings.english_spelling == style)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.save_preference(cx, |s| s.english_spelling = style) {
                                        this.say(format!("英文拼写已设为{label}，下次翻译时生效"));
                                        cx.notify();
                                    }
                                }))
                        }),
                    ),
                )
                .child(tip("仅调整小写词，如 color 和 colour。个人术语优先。")),
        );
        let detail = div()
            .flex_1()
            .min_w(px(0.))
            .my(px(14.))
            .border_l_1()
            .border_color(theme.border)
            .px(px(16.))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(group_title(theme, "个人术语"))
                    .when_some(draft_count.as_ref().ok(), |row, count| {
                        row.child(tip(&format!("{count} / 500 条")))
                    }),
            )
            .child(tip(&draft_count.err().unwrap_or_else(|| {
                format!("每行写「原词 = 译法」，默认译成{target}。用 [en] 等标记指定目标语言。")
            })))
            .child(Field {
                input: self.glossary_input.clone(),
                kind: FieldKind::Prompt,
            })
            .child(tip(
                "示例　[zh_cn] code review = 代码评审　　[en] 发版 = release",
            ))
            .child(tip("保存在本机设置中，适用于面板、文档和接口翻译。"));
        glass::pane(theme)
            .flex()
            .child(side)
            .child(detail)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_glossary_edits_require_reloading_before_reapplying_a_draft() {
        let original = parse("alpha = 甲", "zh").unwrap();
        let saved = format_entries(&original);
        let draft = format!("{saved}\nbeta = 乙");
        let external = parse("alpha = 甲一", "zh").unwrap();
        let error = validate_draft(&draft, &saved, &external, "zh").unwrap_err();
        assert!(error.contains("复制草稿") && error.contains("放弃"));
        let latest = format_entries(&external);
        let merged =
            validate_draft(&format!("{latest}\nbeta = 乙"), &latest, &external, "zh").unwrap();
        assert_eq!(merged[0], external[0]);
        assert_eq!(merged[1].translation, "乙");
    }

    #[test]
    fn a_draft_uses_the_selected_target_only_for_untagged_lines() {
        let draft = validate_draft(
            "[en] 发版 = release\ncode review = 代码评审",
            "",
            &[],
            "简体中文",
        )
        .unwrap();
        assert_eq!(draft[0].to, "en");
        assert_eq!(draft[1].to, "zh_cn");
        assert!(
            validate_draft("unfinished", "", &[], "en")
                .unwrap_err()
                .contains("第 1 行")
        );
    }
}
