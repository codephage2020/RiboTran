//! Click or use the keyboard to pick a value without moving to another window.
use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Pixels,
    Point, Render, ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use ribotran_core::language::Lang;

use crate::components::glyph;
use crate::glass;
use crate::theme::{self as ui, theme};

const ROW: f32 = 34.;
const INSET: f32 = 7.;

pub struct Choice {
    value: String,
    title: SharedString,
    detail: SharedString,
    icon: Option<&'static str>,
    checked: bool,
}

impl Choice {
    pub fn new(value: impl Into<String>, title: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
            detail: SharedString::default(),
            icon: None,
            checked: false,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

pub struct Choices {
    columns: usize,
    items: Vec<Choice>,
}

impl Choices {
    pub fn list(items: Vec<Choice>) -> Self {
        Self { columns: 1, items }
    }

    /// Use a familiar name for the reader and keep the original language value
    /// for the translation engines. Some native names are ambiguous across scripts.
    pub fn languages(current: &str, omit: Option<Lang>) -> Self {
        let selected = Lang::from_name(current);
        let mut langs = vec![
            Lang::ZhCn,
            Lang::En,
            Lang::Ja,
            Lang::Ko,
            Lang::ZhTw,
            Lang::Yue,
        ];
        for lang in Lang::ALL {
            if lang != Lang::Auto && !langs.contains(&lang) {
                langs.push(lang);
            }
        }
        let mut items: Vec<_> = langs
            .into_iter()
            .filter(|&l| Some(l) != omit)
            .map(|lang| {
                let value = if Lang::from_name(lang.display_name()) == Some(lang) {
                    lang.display_name()
                } else {
                    lang.code()
                };
                Choice::new(value, language_title(lang))
                    .detail(lang.code().replace('_', "-").to_uppercase())
                    .checked(selected == Some(lang))
            })
            .collect();
        items.insert(
            5,
            Choice::new("", "自定义…")
                .icon("icons/pen.svg")
                .checked(selected.is_none()),
        );
        Self { columns: 2, items }
    }
}

fn language_title(lang: Lang) -> &'static str {
    match lang {
        Lang::Auto => "自动识别",
        Lang::ZhCn => "简体中文",
        Lang::ZhTw => "繁体中文",
        Lang::Yue => "粤语",
        Lang::En => "英语",
        Lang::Ja => "日语",
        Lang::Ko => "韩语",
        Lang::Fr => "法语",
        Lang::Es => "西班牙语",
        Lang::Ru => "俄语",
        Lang::De => "德语",
        Lang::It => "意大利语",
        Lang::Tr => "土耳其语",
        Lang::PtPt => "葡萄牙语",
        Lang::PtBr => "巴西葡语",
        Lang::Vi => "越南语",
        Lang::Id => "印尼语",
        Lang::Th => "泰语",
        Lang::Ms => "马来语",
        Lang::Ar => "阿拉伯语",
        Lang::Hi => "印地语",
        Lang::MnCy => "西里尔蒙古语",
        Lang::MnMo => "传统蒙古语",
        Lang::Km => "高棉语",
        Lang::NbNo => "书面挪威语",
        Lang::NnNo => "新挪威语",
        Lang::Fa => "波斯语",
        Lang::Uk => "乌克兰语",
        Lang::He => "希伯来语",
        Lang::Pl => "波兰语",
        Lang::Nl => "荷兰语",
        Lang::Sv => "瑞典语",
        Lang::Da => "丹麦语",
        Lang::Fi => "芬兰语",
        Lang::Cs => "捷克语",
        Lang::El => "希腊语",
        Lang::Hu => "匈牙利语",
        Lang::Ro => "罗马尼亚语",
        Lang::Sk => "斯洛伐克语",
        Lang::Bg => "保加利亚语",
        Lang::Hr => "克罗地亚语",
        Lang::Lt => "立陶宛语",
        Lang::Lv => "拉脱维亚语",
        Lang::Et => "爱沙尼亚语",
        Lang::Sl => "斯洛文尼亚语",
    }
}

type PickHandler = Box<dyn Fn(&Option<String>, &mut Window, &mut App)>;

pub struct Picker {
    choices: Choices,
    origin: Point<Pixels>,
    active: usize,
    handle: ScrollHandle,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    selecting: bool,
    pick: PickHandler,
}

impl Picker {
    pub fn open(
        click: &ClickEvent,
        choices: Choices,
        window: &mut Window,
        pick: impl Fn(&Option<String>, &mut Window, &mut App) + 'static,
        cx: &mut App,
    ) -> Entity<Self> {
        Self::at(click.position(), choices, window, pick, cx)
    }

    pub fn at(
        origin: Point<Pixels>,
        choices: Choices,
        window: &mut Window,
        pick: impl Fn(&Option<String>, &mut Window, &mut App) + 'static,
        cx: &mut App,
    ) -> Entity<Self> {
        let previous = window.focused(cx);
        let focus = cx.focus_handle();
        window.focus(&focus);
        let active = choices.items.iter().position(|v| v.checked).unwrap_or(0);
        let handle = ScrollHandle::new();
        handle.scroll_to_item(active / choices.columns);
        cx.new(|_| Self {
            choices,
            origin,
            active,
            handle,
            focus,
            previous,
            selecting: false,
            pick: Box::new(pick),
        })
    }

    fn finish(&self, index: Option<usize>, window: &mut Window, cx: &mut App) {
        if let Some(focus) = &self.previous {
            window.focus(focus);
        }
        let value = index
            .and_then(|i| self.choices.items.get(i))
            .map(|item| item.value.clone());
        (self.pick)(&value, window, cx);
    }

    fn navigate(&mut self, delta: isize, cx: &mut Context<Self>) {
        let last = self.choices.items.len().saturating_sub(1);
        self.active = self.active.saturating_add_signed(delta).min(last);
        self.handle
            .scroll_to_item(self.active / self.choices.columns);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let columns = self.choices.columns as isize;
        match event.keystroke.key.as_str() {
            "left" => self.navigate(-1, cx),
            "right" => self.navigate(1, cx),
            "up" => self.navigate(-columns, cx),
            "down" => self.navigate(columns, cx),
            "tab" if event.keystroke.modifiers.shift => self.navigate(-1, cx),
            "tab" => self.navigate(1, cx),
            "home" => self.navigate(-(self.active as isize), cx),
            "end" => self.navigate(self.choices.items.len() as isize, cx),
            "escape" => self.finish(None, window, cx),
            // A focusable trigger handles Enter/Space on key up. Keep focus
            // here through release so that selecting cannot reopen the menu.
            "space" | "enter" => self.selecting = true,
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(window.appearance());
        let size = window.viewport_size();
        let columns = self.choices.columns;
        let rows = self.choices.items.len().div_ceil(columns);
        let width = (if columns > 1 { 350_f32 } else { 268. }).min(f32::from(size.width) - 20.);
        let height = (ROW * rows.min(8) as f32 + 2. * INSET)
            .min(f32::from(size.height) - 20.)
            .max(ROW);
        let left = (f32::from(self.origin.x) - width * 0.44)
            .clamp(10., (f32::from(size.width) - width - 10.).max(10.));
        let y = f32::from(self.origin.y);
        let top = if y + height + 26. > f32::from(size.height) && y >= height + 26. {
            y - height - 16.
        } else {
            (y + 16.)
                .min(f32::from(size.height) - height - 10.)
                .max(10.)
        };
        let menu = glass::pane(&t)
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .bg(t.paper.alpha(0.99))
            .occlude()
            .p(px(INSET))
            .child(
                div()
                    .id("choice-items")
                    .size_full()
                    .track_scroll(&self.handle)
                    .overflow_y_scroll()
                    .children(self.choices.items.chunks(columns).enumerate().map(
                        |(row, group)| {
                            div().flex().h(px(ROW)).w_full().flex_shrink_0().children(
                                group.iter().enumerate().map(|(column, item)| {
                                    let i = row * columns + column;
                                    let ink = if item.checked {
                                        t.accent_text
                                    } else {
                                        t.text_primary
                                    };
                                    div()
                                        .id(("choice", i))
                                        .w(px((width - 2. * INSET) / columns as f32))
                                        .flex()
                                        .h_full()
                                        .items_center()
                                        .gap(px(6.))
                                        .px(px(10.))
                                        .rounded(px(ui::RADIUS))
                                        .text_size(px(ui::LABEL))
                                        .text_color(ink)
                                        .when(i == self.active, |el| el.bg(t.accent_soft))
                                        .when(item.checked, |el| {
                                            el.font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.surface_dim))
                                        .map(|el| {
                                            crate::settings::accessible::button(
                                                el,
                                                format!(
                                                    "{} {}{}",
                                                    item.title,
                                                    item.detail,
                                                    if item.checked { "，已选中" } else { "" }
                                                ),
                                                cx.listener(move |this, _, window, cx| {
                                                    this.finish(Some(i), window, cx);
                                                }),
                                            )
                                        })
                                        .when_some(item.icon, |el, icon| {
                                            el.child(glyph(icon, 16., ink))
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .truncate()
                                                .child(item.title.clone()),
                                        )
                                        .when(item.checked, |el| {
                                            el.child(glyph("icons/check.svg", 15., ink))
                                        })
                                        .when(!item.checked && !item.detail.is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(t.text_tertiary)
                                                    .child(item.detail.clone()),
                                            )
                                        })
                                }),
                            )
                        },
                    )),
            );
        gpui::deferred(
            div()
                .absolute()
                .inset_0()
                .on_children_prepainted(|_, window, cx| {
                    crate::settings::accessible::publish(window, cx, true)
                })
                .key_context("ChoicePicker")
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key))
                .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
                    if this.selecting && matches!(event.keystroke.key.as_str(), "space" | "enter") {
                        this.selecting = false;
                        cx.stop_propagation();
                        window.prevent_default();
                        this.finish(Some(this.active), window, cx);
                    }
                }))
                .on_action(
                    cx.listener(|this, _: &crate::panel::HidePanel, window, cx| {
                        this.finish(None, window, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &crate::panel::Submit, window, cx| {
                    this.finish(Some(this.active), window, cx)
                }))
                .on_action(
                    cx.listener(|this, _: &crate::panel::NextAction, _, cx| this.navigate(1, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &crate::panel::PreviousAction, _, cx| {
                        this.navigate(-1, cx)
                    }),
                )
                .child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.finish(None, window, cx);
                    }),
                ))
                .child(menu),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_destination_round_trips_once_and_the_source_is_excluded() {
        for source in [None, Some(Lang::ZhCn), Some(Lang::En)] {
            let options = Choices::languages("日本語", source);
            assert_eq!(options.items.iter().filter(|c| c.checked).count(), 1);
            assert_eq!(
                options.items.iter().filter(|c| c.value.is_empty()).count(),
                1
            );
            let langs: Vec<_> = options
                .items
                .iter()
                .filter_map(|c| Lang::from_name(&c.value))
                .collect();
            for lang in Lang::ALL {
                let count = langs.iter().filter(|&&v| v == lang).count();
                assert_eq!(
                    count,
                    usize::from(lang != Lang::Auto && Some(lang) != source),
                    "{lang:?}"
                );
            }
        }
    }
}
