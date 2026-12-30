//! A draft never owns a write. Only the explicit review action can consume
//! its one-shot target, after checking the current document and selection.
use super::*;
use crate::platform::{app, ax::SelectionTarget, keys, pasteboard};
use ribotran_core::review::Changes;

pub(super) struct ImprovementJob {
    pub result_id: u64,
    pub pid: i32,
    pub source: String,
    pub target: Option<SelectionTarget>,
    pub config_revision: u64,
}

pub(crate) struct Review {
    job: ImprovementJob,
    revision: u64,
    pub draft: String,
    pub changes: Changes,
}

impl Review {
    pub fn source(&self) -> &str {
        &self.job.source
    }
    pub fn id(&self) -> u64 {
        self.job.result_id
    }

    pub fn can_replace(&self) -> bool {
        self.job.target.is_some()
    }

    fn current(&self, state: &AppState) -> bool {
        state.panel_mode == PanelMode::Full
            && state.active_action == IMPROVE_ID
            && self.job.config_revision == state.config_revision
            && state.result.as_ref().is_some_and(|r| {
                r.id == self.id()
                    && r.revision == self.revision
                    && r.phase == ResultPhase::Completed
                    && r.text == self.draft
                    && !r.stale(self.source(), IMPROVE_ID, &state.settings)
            })
    }
}

fn target_current(pid: i32, target: &SelectionTarget) -> bool {
    !keys::secure_input_enabled()
        && app::frontmost_application().is_some_and(|a| a.pid == pid && !a.is_self())
        && target.is_current()
}

fn preserve_edges(selected: &str, draft: &str) -> String {
    let start = selected.len() - selected.trim_start().len();
    let end = selected.trim_end().len().max(start);
    format!("{}{}{}", &selected[..start], draft.trim(), &selected[end..])
}

/// A second paste may arrive while the first restore timer is running. Keep
/// that timer's snapshot intact until the platform confirms a change of owner.
fn stage_paste<S>(
    pending: &mut Option<(S, isize)>,
    current: isize,
    capture: impl FnOnce() -> Option<(S, isize)>,
    write: impl FnOnce(isize) -> Option<(isize, bool)>,
    verify_and_send: impl FnOnce(isize) -> bool,
) -> Option<(isize, bool)> {
    let fresh = if pending.as_ref().is_some_and(|(_, count)| *count == current) {
        None
    } else {
        Some(capture()?)
    };
    let observed = fresh.as_ref().map_or(current, |(_, count)| *count);
    let (owned, written) = write(observed)?;
    if owned == observed {
        return None;
    }
    if let Some((snapshot, _)) = fresh {
        *pending = Some((snapshot, owned));
    } else if let Some((_, count)) = pending.as_mut() {
        *count = owned;
    }
    Some((owned, written && verify_and_send(owned)))
}

/// The platform can advance the receipt only to a generation it acquired
/// itself while restoring. A subsequent user copy supersedes that receipt.
fn restore_pending<S>(
    pending: &mut Option<(S, isize)>,
    count: impl Fn() -> isize,
    restore: impl FnOnce(&S, &mut isize) -> bool,
) -> Option<isize> {
    let (snapshot, expected) = pending.as_mut()?;
    let restored = count() == *expected && restore(snapshot, expected);
    let current = count();
    if restored || current != *expected {
        *pending = None;
    }
    restored.then_some(current)
}

impl AppState {
    /// Write the improved text through the clipboard and paste it. Platforms without a way
    /// to write a selection directly take this path; the clipboard is put back once the
    /// paste has landed, and the write is registered so the watcher ignores it.
    fn paste_improvement(
        &mut self,
        pid: i32,
        target: &SelectionTarget,
        improved: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        #[cfg(target_os = "macos")]
        if !keys::can_post_events() {
            return false;
        }
        let attempt = stage_paste(
            &mut self.clipboard_restore,
            pasteboard::change_count(),
            || {
                let snapshot = pasteboard::PasteboardSnapshot::take();
                let count = snapshot.change_count;
                snapshot.is_complete().then_some((snapshot, count))
            },
            |observed| {
                if !target_current(pid, target) {
                    return None;
                }
                pasteboard::write_text_if_unchanged(improved, observed)
            },
            |expected| {
                pasteboard::read_text().as_deref() == Some(improved)
                    && target_current(pid, target)
                    && pasteboard::change_count() == expected
                    && keys::send_command_v(pid)
            },
        );
        let Some((expected, sent)) = attempt else {
            return false;
        };
        self.clipboard_seen = expected;
        self.clipboard_echo = Some((improved.to_string(), Instant::now()));
        if !sent {
            self.restore_pasteboard();
        }
        let Some(mut receipt) = self.clipboard_restore.as_ref().map(|(_, n)| *n) else {
            return sent;
        };
        cx.spawn(async move |this, cx| {
            for delay in [if sent { 800 } else { 100 }, 200, 400] {
                Timer::after(Duration::from_millis(delay)).await;
                let next = this.update(cx, |state, _| {
                    if state.clipboard_restore.as_ref()?.1 != receipt {
                        return None;
                    }
                    state.restore_pasteboard();
                    state.clipboard_restore.as_ref().map(|(_, count)| *count)
                });
                let Ok(Some(owned)) = next else {
                    break;
                };
                receipt = owned;
            }
        })
        .detach();
        sent
    }

    pub fn restore_pasteboard(&mut self) {
        if let Some(count) = restore_pending(
            &mut self.clipboard_restore,
            pasteboard::change_count,
            #[cfg(target_os = "macos")]
            pasteboard::restore_staged,
            #[cfg(not(target_os = "macos"))]
            |snapshot, expected| pasteboard::restore_if_unchanged(snapshot, *expected),
        ) {
            self.clipboard_seen = count;
        }
    }

    pub(super) fn finish_improvement(&mut self, cx: &mut Context<Self>) {
        let Some(mut job) = self.improvement.take() else {
            return;
        };
        let Some(result) = self.result.as_mut().filter(|r| r.id == job.result_id) else {
            return;
        };
        let note = if result.phase != ResultPhase::Completed || result.text.trim().is_empty() {
            let reason = result.note().unwrap_or_else(|| "请重试".into());
            Some(format!("已保留原文 · {reason}"))
        } else if result.text.trim() == job.source.trim() {
            Some("内容一致，已保留原文".to_string())
        } else {
            None
        };
        if job.config_revision != self.config_revision {
            job.target = None;
        }
        let review = note.is_none().then(|| Review {
            changes: Changes::compare(&job.source, &result.text),
            draft: result.text.clone(),
            revision: result.revision,
            job,
        });
        result.replacement_note = note;
        self.pending_source = Some(result.source.clone());
        self.pending_submit = false;
        self.show_panel(false, cx);
        self.set_active_action(IMPROVE_ID.to_string(), cx);
        if self.panel_mode == PanelMode::Full {
            self.review = review;
        }
        cx.notify();
    }

    /// A draft made from the panel has no external selection to write to.
    pub fn compare_improvement(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.panel_mode != PanelMode::Full || self.active_action != IMPROVE_ID {
            return;
        }
        let Some(result) = self.result.as_ref().filter(|r| {
            r.id == id
                && r.mode == IMPROVE_ID
                && r.phase == ResultPhase::Completed
                && !r.text.trim().is_empty()
                && r.text.trim() != r.source.trim()
        }) else {
            return;
        };
        self.review = Some(Review {
            job: ImprovementJob {
                result_id: id,
                source: result.source.clone(),
                pid: app::self_pid(),
                target: None,
                config_revision: self.config_revision,
            },
            changes: Changes::compare(&result.source, &result.text),
            draft: result.text.clone(),
            revision: result.revision,
        });
        self.close_copy_menu(cx);
        cx.notify();
    }

    pub fn copy_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = &self.review {
            self.copy_text(review.draft.clone(), cx);
        }
    }

    pub fn keep_original(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = self.review.take()
            && review.can_replace()
            && let Some(result) = self.result.as_mut().filter(|r| r.id == review.id())
        {
            result.replacement_note = Some("已保留原文".into());
        }
        cx.notify();
    }

    pub fn confirm_improvement(&mut self, id: u64, cx: &mut Context<Self>) {
        if self
            .review
            .as_ref()
            .is_none_or(|review| review.id() != id || !review.can_replace())
        {
            return;
        }
        let Some(review) = self.review.take() else {
            return;
        };
        let valid = review.current(self);
        let pid = review.job.pid;
        // Release keyboard focus before verifying the external field. Never
        // activate another application on the user's behalf.
        self.close_copy_menu(cx);
        self.hide_panel(cx);
        let mut note = "选区或设置已变，请复制草稿".to_string();
        let mut sent = false;
        if valid
            && let Some(target) = &review.job.target
            && target_current(pid, target)
        {
            let improved = preserve_edges(&target.text, &review.draft);
            #[cfg(target_os = "macos")]
            let paste_allowed = {
                use crate::platform::ax::Replacement;
                let before = target.field_text();
                let offset = before.as_deref().and_then(|old| target.byte_offset(old));
                // An inconsistent range is unsafe for both AX and Command-V.
                let status =
                    if (before.is_none() || offset.is_some()) && target_current(pid, target) {
                        target.replace(&improved)
                    } else {
                        Replacement::Unavailable
                    };
                if matches!(status, Replacement::Written | Replacement::Uncertain) {
                    sent = true;
                    let confirmed = if let Some(old) = before
                        && let Some(offset) = offset
                        && let Some(new) = target.field_text()
                    {
                        replacement_matches(&old, &new, offset, &target.text, &improved)
                    } else {
                        false
                    };
                    note = if confirmed {
                        format!("已替换 · {}Z 撤销", crate::theme::PRIMARY_MOD)
                    } else {
                        "请检查原文 · 替换结果未确认".into()
                    };
                }
                status == Replacement::NeedsPaste
            };
            #[cfg(not(target_os = "macos"))]
            let paste_allowed = true;
            // A delayed AX write can still arrive after its client timeout.
            if paste_allowed && self.paste_improvement(pid, target, &improved, cx) {
                sent = true;
                note = "已请求粘贴，请检查原文".into();
            }
        }
        if let Some(result) = self.result.as_mut().filter(|r| r.id == id) {
            result.replacement_note = Some(note);
        }
        if !sent {
            self.pending_source = Some(review.job.source);
            self.pending_submit = false;
            self.show_panel(false, cx);
            self.set_active_action(IMPROVE_ID.to_string(), cx);
        }
        cx.notify();
    }

    pub fn improve_selection(&mut self, cx: &mut Context<Self>) {
        if self.capture_running {
            return;
        }
        if self.improvement.take().is_some() {
            self.stop(cx);
            return;
        }
        if self.review.is_some() {
            self.keep_original(cx);
            return;
        }
        if !crate::platform::permissions::accessibility_trusted() {
            crate::platform::permissions::request_accessibility();
            self.set_toast("请先在系统设置里授权辅助功能".to_string(), cx);
            self.show_panel(false, cx);
            return;
        }
        let Some(application) = app::frontmost_application().filter(|a| !a.is_self()) else {
            return;
        };
        if keys::secure_input_enabled() {
            return;
        }
        let pid = application.pid;
        let target = SelectionTarget::capture(pid);
        let source = match &target {
            Some(target) => target.text.trim().to_owned(),
            None => match crate::platform::ax::read_selection(pid) {
                crate::platform::ax::SelectionAnswer::Selection(text) => text,
                _ => {
                    self.set_toast("请先选中要改进的文字".to_string(), cx);
                    self.show_panel(false, cx);
                    return;
                }
            },
        };
        self.start_request(
            source,
            IMPROVE_ID.to_string(),
            self.settings.clone(),
            Some((pid, target)),
            cx,
        );
    }
}

#[cfg(any(test, target_os = "macos"))]
fn replacement_matches(
    before: &str,
    after: &str,
    offset: usize,
    source: &str,
    replacement: &str,
) -> bool {
    if before == after || source.is_empty() {
        return false;
    }
    let Some((prefix, tail)) = before.split_at_checked(offset) else {
        return false;
    };
    let Some(suffix) = tail.strip_prefix(source) else {
        return false;
    };
    after
        .strip_prefix(prefix)
        .and_then(|tail| tail.strip_prefix(replacement))
        == Some(suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_snapshot_blocks_write_and_paste() {
        let mut pending: Option<(&str, isize)> = None;
        let result = stage_paste(
            &mut pending,
            12,
            || None,
            |_| panic!("snapshot missing"),
            |_| panic!("paste not allowed"),
        );
        assert_eq!(result, None);
        assert_eq!(pending, None);
    }

    #[test]
    fn second_paste_keeps_the_original_snapshot_across_focus_changes() {
        let mut pending = Some(("original", 7));
        let failed = stage_paste(
            &mut pending,
            7,
            || panic!("first restore is still pending"),
            |_| None, // Target lost focus before the write.
            |_| panic!("selection changed"),
        );
        assert_eq!(failed, None);
        assert_eq!(pending, Some(("original", 7)));

        let sent = stage_paste(
            &mut pending,
            7,
            || panic!("first restore is still pending"),
            |seq| Some((seq + 1, true)),
            |seq| seq == 8,
        );
        assert_eq!(sent, Some((8, true)));
        assert_eq!(pending, Some(("original", 8)));
    }

    #[test]
    fn failed_writes_and_verification_leave_a_retryable_restore() {
        use std::cell::Cell;
        for written in [false, true] {
            let mut pending = None;
            let attempt = stage_paste(
                &mut pending,
                8,
                || Some(("original", 8)),
                |seq| Some((seq + 1, written)),
                |_| {
                    assert!(written);
                    false // readback failed or field lost focus
                },
            );
            assert_eq!(attempt, Some((9, false)));
            assert_eq!(restore_pending(&mut pending, || 9, |_, _| false), None);
            assert_eq!(pending, Some(("original", 9)));
            let current = Cell::new(9);
            let result = restore_pending(
                &mut pending,
                || current.get(),
                |snapshot, generation| {
                    assert_eq!((*snapshot, *generation), ("original", 9));
                    current.set(10);
                    true
                },
            );
            assert_eq!(result, Some(10));
            assert_eq!(pending, None);
        }
    }

    #[test]
    fn failed_restore_keeps_only_an_explicitly_acquired_generation() {
        use std::cell::Cell;
        for user_copy in [false, true] {
            let current = Cell::new(9);
            let mut pending = Some(("original", 9));
            let first = restore_pending(
                &mut pending,
                || current.get(),
                |_, receipt| {
                    // Clearing succeeded, but writing the snapshot failed.
                    *receipt = 10;
                    current.set(if user_copy { 11 } else { 10 });
                    false
                },
            );
            assert_eq!(first, None);
            if user_copy {
                assert!(pending.is_none());
                continue;
            }
            assert_eq!(pending, Some(("original", 10)));
            let second = restore_pending(
                &mut pending,
                || current.get(),
                |snapshot, receipt| {
                    assert_eq!((*snapshot, *receipt), ("original", 10));
                    current.set(11);
                    true
                },
            );
            assert_eq!(second, Some(11));
            assert!(pending.is_none());
        }
    }

    #[test]
    fn a_user_copy_supersedes_pending_restores() {
        let mut pending = Some(("original", 7));
        let attempt = stage_paste(
            &mut pending,
            8,
            || Some(("user copy", 8)),
            |seq| Some((seq + 1, true)),
            |_| true,
        );
        assert_eq!(attempt, Some((9, true)));
        assert_eq!(pending, Some(("user copy", 9)));
        let result = restore_pending(&mut pending, || 10, |_, _| panic!("newer user copy"));
        assert_eq!(result, None);
        assert_eq!(pending, None);
    }

    #[test]
    fn preserves_boundary_whitespace_without_duplicating_it() {
        assert_eq!(
            preserve_edges(
                "	  原文
",
                "  草稿  "
            ),
            "	  草稿
"
        );
        assert_eq!(preserve_edges("Hi! ", "Hello!"), "Hello! ");
    }

    #[test]
    fn confirms_only_an_actual_selection_change() {
        assert!(replacement_matches(
            "会前 · go go",
            "会前 · go 去",
            "会前 · go ".len(),
            "go",
            "去"
        ));
        assert!(replacement_matches("aaaa", "aba", 1, "aa", "b"));
        assert!(!replacement_matches("go go", "go 去", 0, "go", "去"));
        assert!(!replacement_matches("会前", "会后", 1, "前", "后"));
        assert!(!replacement_matches("go", "go", 0, "go", "leave"));
        assert!(!replacement_matches("go a", "go b", 0, "go", "no"));
        assert!(!replacement_matches("go", "go", 0, "go", "go"));
    }
}
