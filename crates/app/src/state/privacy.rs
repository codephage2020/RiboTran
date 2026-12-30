//! Apply the same content policy before the desktop starts work and when
//! showing the destination. A configured gateway is never assumed local.
use super::*;

/// A short description for the global shortcut and the tray. Never put
/// custom endpoint URLs or credentials into system menu items.
pub(crate) fn capture_destination(settings: &Settings) -> String {
    match service::definition(ServiceKind::Recognize, &settings.recognize_service) {
        Some(service) if service.is_local() => format!("本机识别 · {}", service.name),
        Some(_) if settings.local_only => "仅限本机 · 请选择本机识别".into(),
        Some(service) => format!("图片发至 {}", service.name),
        None => "请选择识别服务".into(),
    }
}

pub(crate) fn writing_label(settings: &Settings, engine: Option<WritingService>) -> String {
    match engine {
        Some(WritingService::Model) if settings.local_only => "自选模型已暂停".into(),
        Some(WritingService::Model) => settings
            .model
            .endpoint_url()
            .and_then(|url| url.host_str().map(|host| format!("自选 · {host}")))
            .unwrap_or_else(|| "自选模型".into()),
        Some(local) => format!("本机 · {}", local.label()),
        None if settings.local_only => "仅限本机 · 请选择可用模型".into(),
        None => "选择引擎".into(),
    }
}

/// Show the chosen host (never credentials, path, query or fragment) for
/// gateways that can send the user's content to a custom endpoint.
pub(crate) fn service_label(settings: &Settings, kind: ServiceKind, id: &str) -> String {
    let Some(def) = service::definition(kind, id) else {
        return "请选择服务".into();
    };
    if !settings.permits_service(kind, id) {
        return format!("仅限本机 · {}已暂停", def.name);
    }
    if def.is_local() {
        return format!("本机 · {}", def.name);
    }
    let entry = settings
        .services
        .iter()
        .find(|s| s.kind == kind && s.id == id);
    let host = entry.and_then(|e| e.endpoint_host(def));
    if let Some(host) = host {
        format!("发送至 · {}（{host}）", def.name)
    } else {
        format!("发送至 · {}", def.name)
    }
}

/// Documents and overlays only run the preferred service, even in parallel mode.
pub(crate) fn single_translation(settings: &Settings, has_key: bool) -> String {
    if settings.translate_service == MODEL_SERVICE {
        writing_label(
            settings,
            crate::writing::for_action(settings, has_key, TRANSLATE_ID),
        )
    } else {
        service_label(
            settings,
            ServiceKind::Translate,
            &settings.translate_service,
        )
    }
}

pub(crate) fn processing_label(
    settings: &Settings,
    mode: &str,
    engine: &str,
    has_key: bool,
) -> String {
    if mode != TRANSLATE_ID {
        return writing_label(
            settings,
            crate::writing::for_action(settings, has_key, mode),
        );
    }
    let kind = ServiceKind::Translate;
    let mut routes = vec![];
    if engine == MODEL_SERVICE {
        let provider = crate::writing::for_action(settings, has_key, mode);
        if provider.is_some() || !settings.parallel_translation {
            routes.push(writing_label(settings, provider));
        }
    }
    let mut add = |id: &str| {
        if service::definition(kind, id).is_none() {
            return;
        }
        if settings.permits_service(kind, id) {
            let label = service_label(settings, kind, id);
            if !routes.contains(&label) {
                routes.push(label);
            }
        }
    };
    add(engine);
    if settings.parallel_translation {
        for entry in &settings.services {
            if entry.enabled && entry.kind == kind {
                add(&entry.id);
            }
        }
    }
    if routes.is_empty() {
        return if settings.local_only {
            "仅限本机 · 当前引擎已暂停"
        } else {
            "选择引擎"
        }
        .into();
    }
    // Remote recipients come first, even when the primary answer is local.
    routes.sort_by_key(|s| s.starts_with("本机"));
    routes.join("、")
}

impl AppState {
    pub fn set_local_only(&mut self, enabled: bool, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let mut next = self.settings.clone();
        next.local_only = enabled;
        if enabled {
            next.server_lan = false;
            next.http_collection = false;
        }
        self.store.save_change(&self.settings, &next)?;
        self.stop_content_jobs(cx);
        self.settings = next;
        self.reconcile_server(cx);
        cx.notify();
        Ok(())
    }

    /// Do not let a job queued under one policy resume with another policy.
    pub(super) fn stop_content_jobs(&mut self, cx: &mut Context<Self>) {
        // Speech, model checks and wordbook jobs share the policy's flag.
        self.check_running = false;
        std::mem::take(&mut self.policy_cancel).store(true, Ordering::Release);
        self.cancel_selection_reads();
        self.resume_panel = None;
        self.pending_source = None;
        self.pending_submit = false;
        self.last_imported_selection = None;
        self.improvement = None;
        self.review = None;
        self.stop(cx);
        self.stop_document(cx);
        self.hide_layer(cx);
        if let Some(cancel) = self.capture_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        if let Some(panel) = &self.panel {
            let _ = panel.update(cx, |view, cx| view.stop_assistant(cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_discloses_external_image_processing_before_the_picker_opens() {
        let mut s = Settings {
            recognize_service: "system".into(),
            ..Default::default()
        };
        assert!(capture_destination(&s).starts_with("本机识别"));
        s.recognize_service = "baidu".into();
        assert_eq!(capture_destination(&s), "图片发至 百度 OCR");
        s.local_only = true;
        assert!(capture_destination(&s).contains("请选择本机识别"));
    }

    #[test]
    fn reports_parallel_recipients_and_removes_blocked_services() {
        let mut s = Settings {
            parallel_translation: true,
            translate_service: "qwen3".into(),
            ..Default::default()
        };
        let mut google = s.service_entry(ServiceKind::Translate, "google");
        google.enabled = true;
        s.set_service_entry(google);
        let label = processing_label(&s, TRANSLATE_ID, "qwen3", false);
        assert!(label.starts_with("发送至 · Google") && label.contains("本机"));
        s.local_only = true;
        let label = processing_label(&s, TRANSLATE_ID, "qwen3", false);
        assert!(label.starts_with("本机") && !label.contains("Google"));
        assert!(processing_label(&s, TRANSLATE_ID, "google", false).contains("暂停"));
    }

    #[test]
    fn custom_receivers_never_expose_sensitive_parts_of_urls() {
        let mut settings = Settings {
            translate_service: "google".into(),
            parallel_translation: true,
            ..Settings::default()
        };
        let mut entry = settings.service_entry(ServiceKind::Translate, "google");
        entry.options.insert(
            "custom_url".into(),
            "https://user:password@translate.example.org/secret?key=hidden#token".into(),
        );
        settings.set_service_entry(entry);
        let mut second = settings.service_entry(ServiceKind::Translate, "qwen3");
        second.enabled = true;
        settings.set_service_entry(second);
        let label = single_translation(&settings, false);
        assert_eq!(label, "发送至 · Google（translate.example.org）");
        assert!(processing_label(&settings, TRANSLATE_ID, "google", false).contains("本机"));
        settings.local_only = true;
        assert!(single_translation(&settings, false).contains("已暂停"));
    }

    #[test]
    fn display_only_the_host_of_a_model_endpoint() {
        let mut s = Settings::default();
        s.model.endpoint = "https://api.example.org/private/path?hidden=1".into();
        assert_eq!(
            writing_label(&s, Some(WritingService::Model)),
            "自选 · api.example.org"
        );
    }
}
