//! Operations that combine existing desktop services. No UI, clipboard, path or URL input.
use super::*;
use crate::writing::{self, Query, Task};
use ribotran_core::config::{IMPROVE_ID, TextAction, WritingService};
use ribotran_core::document::{self, Document, Format};

pub(super) fn detect(settings: &Settings, text: &str) -> Value {
    let source = language::detect_lang(text);
    let (my, foreign) = settings.request_languages();
    let target = if language::matches_my_language(text, source, &my) {
        foreign
    } else {
        my
    };
    json!({"code":source.map(Lang::code), "language":source.map(Lang::display_name),
        "target":Lang::from_name(&target).map(Lang::code).unwrap_or(&target)})
}

pub(super) fn lookup(
    settings: &mut Settings,
    text: &str,
    to: Option<&str>,
    service: Option<&str>,
    local_only: bool,
    credentials: Option<Context<'_>>,
) -> Result<Value, String> {
    if let Some(credentials) = credentials {
        credentials.ensure_current()?;
    }
    let target = to.map(target_language).transpose()?.unwrap_or(Lang::ZhCn);
    // An explicitly requested dictionary still returns that dictionary's entry.
    if service.is_none()
        && let Some(answer) = ribotran_core::glossary::Matcher::new(&settings.glossary, target)
            .prepare(text)
            .and_then(|p| p.local())
    {
        return Ok(json!({"word":text, "service":"glossary", "text":answer,
            "pronunciations":[], "definitions":[{"part":"个人术语","meanings":[answer]}],
            "associations":[], "sentences":[]}));
    }
    let preferred = settings.dictionary_service.clone();
    let id = service.unwrap_or(&preferred);
    if !service::definition(ServiceKind::Translate, id).is_some_and(|d| d.is_dictionary()) {
        return Err("请选择词典服务。".into());
    }
    select(settings, ServiceKind::Translate, Some(id), local_only)?;
    if id == "ecdict" && target != Lang::ZhCn {
        return Err("ECDICT 提供简体中文释义。".into());
    }
    let def = settings
        .translate_service_definition()
        .ok_or("请选择词典服务。")?;
    let entry = settings.service_entry(def.kind, id);
    let result = translate::translate_with_cancel(
        def,
        &entry,
        &ServiceSecrets::new(),
        text,
        Lang::En,
        target,
        None,
        &operation_cancel(credentials),
    )
    .map_err(|error| error.explanation())?;
    let pronunciations: Vec<_> = result
        .pronunciations
        .iter()
        .map(|p| json!({"region":p.region,"symbol":p.symbol}))
        .collect();
    let definitions: Vec<_> = result
        .explanations
        .iter()
        .map(|e| json!({"part":e.trait_name,"meanings":e.explains}))
        .collect();
    Ok(
        json!({"word": text, "service":id, "text":result.text, "pronunciations":pronunciations,
        "definitions":definitions, "associations":result.associations,"sentences":result.sentences}),
    )
}

pub(super) fn compare(
    settings: &Settings,
    text: &str,
    services: &Value,
    from: Option<&str>,
    to: Option<&str>,
    local_only: bool,
    credentials: Option<Context<'_>>,
) -> Result<Value, String> {
    let ids = services
        .as_array()
        .filter(|ids| (2..=4).contains(&ids.len()))
        .ok_or("请在 services 列出 2 到 4 个翻译服务。")?;
    // Validate the complete set before sending anything, even to the first service.
    let mut jobs: Vec<Settings> = Vec::with_capacity(ids.len());
    for value in ids {
        let id = value
            .as_str()
            .map(str::trim)
            .ok_or("服务 ID 应为字符串。")?;
        if jobs.iter().any(|s| s.translate_service == id) {
            return Err("请移除重复的翻译服务。".into());
        }
        let mut job = settings.clone();
        select(&mut job, ServiceKind::Translate, Some(id), local_only)?;
        jobs.push(job);
    }
    if let Some(target) = to {
        target_language(target)?;
    }
    if from.is_some_and(|name| Lang::from_name(name).is_none()) {
        return Err("这个服务不支持源语言".into());
    }
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = jobs
            .iter()
            .map(|job| {
                scope.spawn(move || {
                    translate_text_with_credentials(job, text, from, to, credentials)
                })
            })
            .collect();
        jobs.iter()
            .zip(workers)
            .map(|(job, worker)| {
                let id = &job.translate_service;
                match worker.join() {
                    Ok(Ok(text)) => json!({"service":id, "text":text}),
                    Ok(Err(message)) => json!({"service":id,"error":message}),
                    Err(_) => json!({"service":id,"error":"翻译中断。"}),
                }
            })
            .collect::<Vec<_>>()
    });
    Ok(json!({"results":results}))
}

pub(super) fn actions(settings: &Settings) -> Vec<Value> {
    let mut actions: Vec<_> = settings
        .actions
        .iter()
        .filter(|a| a.id != TRANSLATE_ID)
        .map(|a| json!({"id":a.id, "name":a.name}))
        .collect();
    if !settings
        .actions
        .iter()
        .any(|action| action.id == IMPROVE_ID)
    {
        actions.push(json!({"id":IMPROVE_ID,"name":"改进"}));
    }
    for item in writing::TEMPLATES {
        if !settings.actions.iter().any(|a| a.id == item.id) {
            actions.push(json!({"id":item.id,"name":item.name,"template":true}));
        }
    }
    actions
}

fn action(
    mut settings: Settings,
    id: &str,
    source: &str,
    engine: WritingService,
    credentials: Option<Context<'_>>,
) -> Result<String, String> {
    if id == TRANSLATE_ID {
        return Err("翻译请使用 translate。".into());
    }
    if !settings.actions.iter().any(|a| a.id == id) && id != IMPROVE_ID {
        let item = writing::TEMPLATES
            .iter()
            .find(|item| item.id == id)
            .ok_or("请选择 services 中列出的动作 ID。")?;
        settings.actions.push(TextAction {
            id: id.into(),
            name: item.name.into(),
            prompt: item.prompt.into(),
        });
    }
    let (my, foreign) = settings.request_languages();
    let request = ProcessingRequest::panel(source.into(), id.into(), my, foreign);
    let cancel = operation_cancel(credentials);
    let result = if engine == WritingService::Model {
        let mut text = String::new();
        let key = model_key(&settings, credentials)?;
        provider::send_recovering_length(&request, &settings, &key, &cancel, &mut |delta| {
            text.push_str(delta)
        })
        .map_err(|e| e.explanation())?;
        text
    } else {
        crate::local_ai::run_action(&request, &settings, &cancel, |_| {})?
    };
    if result.trim().is_empty() {
        return Err("模型没有返回内容，请重试。".into());
    }
    Ok(result.trim().into())
}

pub(super) fn write(
    tool: Tool,
    mut settings: Settings,
    text: &str,
    args: &Value,
    local_only: bool,
    credentials: Option<Context<'_>>,
) -> Result<Value, String> {
    let field = |name: &str| args[name].as_str().map(str::trim);
    if let Some(id) = field("service") {
        settings.writing_service = WritingService::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .ok_or("请从 services 列表选择写作模型。")?;
    }
    // Resolve against non-secret configuration first. A local-only call must never
    // prompt for a key or silently route a failed local operation to the network.
    let resolve = || -> Result<WritingService, String> {
        if local_only && settings.writing_service == WritingService::Model {
            return Err("仅限本机处理，请指定本机写作模型。".into());
        }
        let engine = writing::resolve(&settings, true, tool != Tool::Action)
            .ok_or("请指定可用的写作模型，例如 qwen3 或 qwen3-small。")?;
        if local_only && engine == WritingService::Model {
            return Err("仅限本机处理，请指定本机写作模型。".into());
        }
        Ok(engine)
    };
    if tool == Tool::Action {
        let id = field("action").unwrap_or(IMPROVE_ID);
        let engine = resolve()?;
        let output = action(settings, id, text, engine, credentials)?;
        return Ok(json!({"text":output,"action":id,"service":engine.id()}));
    }

    let selection = field("selection").unwrap_or_default();
    let draft = field("draft").unwrap_or(text);
    let instruction = field("instruction").unwrap_or_default();
    let mut query = match tool {
        Tool::Explain => {
            if !text.contains(selection) || selection.chars().count() > 38 {
                return Err("选词应与原文完全一致，最多 38 个字符。".into());
            }
            Query::new(Task::Read, "简体中文", text, draft, selection, "", false)
        }
        Tool::Rewrite => {
            let style = field("style").unwrap_or(if instruction.is_empty() {
                "brief"
            } else {
                "custom"
            });
            let task = match (style, instruction.is_empty()) {
                ("brief", true) => Task::Brief,
                ("formal", true) => Task::Formal,
                ("casual", true) => Task::Casual,
                ("custom", false) => Task::Custom,
                _ => {
                    return Err(
                        "请指定 brief、formal、casual 之一，或单独提供 instruction。".into(),
                    );
                }
            };
            let target = field("to")
                .map(target_language)
                .transpose()?
                .or_else(|| language::detect_lang(text))
                .ok_or("请在 to 指定改写语言。")?;
            Query::new(
                task,
                target.display_name(),
                text,
                text,
                "",
                instruction,
                false,
            )
        }
        Tool::Reply => {
            let (_, foreign) = settings.request_languages();
            let target = target_language(field("to").unwrap_or(&foreign))?;
            let message = ["accept", "details", "later", "decline"]
                .iter()
                .position(|&id| id == text)
                .map(|index| writing::REPLY_PRESETS[index].1)
                .unwrap_or(text);
            Query::new(
                Task::Reply,
                target.display_name(),
                field("source").unwrap_or_default(),
                "",
                "",
                message,
                true,
            )
        }
        _ => unreachable!("only writing tools use this dispatcher"),
    };
    if let Some(reply) = query.preset() {
        if local_only && field("service") == Some(MODEL_SERVICE) {
            return Err("仅限本机处理，请指定本机写作模型。".into());
        }
        return Ok(json!({"text":reply,"service":"preset"}));
    }
    let engine = resolve()?;
    let local = engine != WritingService::Model;
    let key = if local {
        String::new()
    } else {
        model_key(&settings, credentials)?
    };
    let offer_translation = tool == Tool::Explain
        && local
        && selection.is_empty()
        && text.chars().count() <= 500
        && !language::is_my_language(text, "简体中文");
    query.offer_translation = offer_translation;
    let output = query.run(
        engine,
        settings,
        &key,
        &operation_cancel(credentials),
        |_| {},
    )?;
    if tool == Tool::Explain {
        let reading = writing::reading(
            &output,
            text,
            field("draft").unwrap_or(""),
            selection,
            local,
            offer_translation,
        );
        let (phrase, meaning) = reading
            .note
            .ok_or("未能定位原文短语，请在 selection 指定选词。")?;
        return Ok(
            json!({"phrase":phrase,"text":meaning,"translation":reading.alternative,"service":engine.id()}),
        );
    }
    Ok(json!({"text":output,"service":engine.id()}))
}

pub(super) fn writing_catalog(
    settings: &Settings,
    translators: &[Value],
    local_only: bool,
    check: bool,
) -> Vec<Value> {
    let action = writing::resolve(settings, true, false);
    let assistant = writing::resolve(settings, true, true);
    WritingService::ALL.into_iter().filter_map(|engine| {
        let mut item = match engine {
            WritingService::Auto => return None,
            WritingService::Model => {
                if local_only || !settings.is_model_service_complete(true) {
                    return None;
                }
                json!({"id":engine.id(),"name":engine.label(),"local":false})
            }
            WritingService::System => {
                if !crate::local_ai::available() {
                    return None;
                }
                let mut item = json!({"id":engine.id(),"name":engine.label(),"local":true,"runtime":"Apple Foundation Models"});
                if check { item["ready"] = json!(true); }
                item
            }
            _ => translators.iter().find(|item| item["id"] == engine.id())?.clone(),
        };
        item["default"] = json!(Some(engine) == action);
        item["assistant_default"] = json!(Some(engine) == assistant);
        Some(item)
    }).collect()
}

pub(super) fn document(
    settings: &Settings,
    args: &Value,
    credentials: Option<Context<'_>>,
) -> Result<Value, String> {
    let extension = args["format"]
        .as_str()
        .filter(|ext| document::EXTENSIONS.contains(ext))
        .ok_or("请指定文件格式 txt、md、srt、vtt、docx、epub 或 pdf。")?;
    let format = Format::from_path(std::path::Path::new(&format!("input.{extension}")))
        .ok_or("文档格式无效。")?;
    let binary = matches!(format, Format::Docx | Format::Epub | Format::Pdf);
    let content = args["content"].as_str().ok_or("请提供文档内容 content。")?;
    let bytes = match args["encoding"]
        .as_str()
        .unwrap_or(if binary { "base64" } else { "utf8" })
    {
        "utf8" if !binary => content.as_bytes().to_vec(),
        "base64" => STANDARD
            .decode(content.trim())
            .map_err(|_| "请提供完整的 Base64 文档。")?,
        _ => return Err("文本可用 utf8 或 base64，二进制文档请使用 base64。".into()),
    };
    let document = std::panic::catch_unwind(|| Document::from_bytes(format, bytes))
        .map_err(|_| "文档解析失败，请检查文件。")?
        .map_err(|e| e.to_string())?;
    let mut places = Vec::new();
    let mut texts = Vec::new();
    let mut chars = 0;
    for (i, text) in document.translation_segments() {
        chars += text.chars().count();
        if chars > 256 * 1024 || texts.len() >= PAGE_MAX_TEXTS {
            return Err("请将文档拆分为每份 2000 段、262144 个字符以内。".into());
        }
        places.push(i);
        texts.push(text.to_owned());
    }
    if texts.is_empty() {
        return Err("文档中没有需要翻译的段落。".into());
    }
    let (target, output) = translate_passages(
        settings,
        texts,
        args["to"].as_str().map(str::trim),
        credentials,
    )?;
    let segments = places.chunk_by(|left, right| left == right).count();
    let mut translated = document.translations();
    for (i, text) in places.into_iter().zip(output) {
        translated.push(&document, i, text);
    }
    let bilingual = args["bilingual"].as_bool().unwrap_or(false);
    let data = if bilingual {
        document.render_bilingual(&translated)
    } else {
        document.render_translations(&translated)
    }
    .map_err(|e| e.to_string())?;
    if data.len() > 11 * 1024 * 1024 {
        return Err("导出文档超过 11 MB，请分段翻译。".into());
    }
    let (encoding, content) = if matches!(format, Format::Docx | Format::Epub) {
        ("base64", STANDARD.encode(data))
    } else {
        (
            "utf8",
            String::from_utf8(data).map_err(|_| "导出文本编码错误。")?,
        )
    };
    Ok(
        json!({"format":format.output_extension(),"encoding":encoding,"content":content,
        "segments":segments,"to":target,"service":settings.translate_service}),
    )
}

pub(super) fn card(text: &str, result: &str) -> Result<Vec<u8>, String> {
    let cjk = language::typography(result) == Some(language::Language::Chinese);
    crate::platform::share_card::render(text, result, None, cjk)
        .map(|card| card.png)
        .map_err(|error| error.to_string())
}

pub(super) fn collect(
    settings: &Settings,
    text: &str,
    result: &str,
    credentials: Option<Context<'_>>,
) -> Result<Value, String> {
    let kind = ServiceKind::Collection;
    let def = service::definition(kind, &settings.collection_service)
        .ok_or("请先在「动作」里选用一个生词本。")?;
    let entry = settings.service_entry(kind, def.id);
    let secrets = service_secrets(settings, kind, def.id, credentials)?;
    let cancel = operation_cancel(credentials);
    let message = ribotran_core::collection::collect_with_cancel(
        def, &entry, &secrets, text, result, &cancel,
    )
    .map_err(|_| {
        if cancel.load(Ordering::Acquire) {
            "设置已更改，请检查生词本。"
        } else {
            "生词本写入失败，请检查服务及授权。"
        }
    })?;
    Ok(json!({"text":message,"service":def.id,"saved":true}))
}
