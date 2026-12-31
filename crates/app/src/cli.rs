//! The command line half of the executable. It runs the checks that need a terminal and
//! never starts the interface. Configuration lives in the Settings window.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::{Args, Parser, Subcommand};
use ribotran_core::keychain;
use ribotran_core::provider::{self, CheckRecord};
use ribotran_core::store::Store;
use serde_json::{Value, json};

use crate::api::{self, Output, Tool};

pub const EXIT_OK: i32 = 0;
pub const EXIT_CONFIG: i32 = 64;
pub const EXIT_CHECK: i32 = 69;
pub const EXIT_IO: i32 = 74;

/// Keep the macOS command's established `/tmp` default; Windows has no `/tmp`, so use a
/// path beside the working directory instead of inventing a drive-specific location.
#[cfg(target_os = "macos")]
const DEFAULT_CARD_PATH: &str = "/tmp/ribotran-card.png";
#[cfg(target_os = "windows")]
const DEFAULT_CARD_PATH: &str = "ribotran-card.png";

#[derive(Parser, Debug)]
#[command(name = "ribotran", version, about, long_about = None)]
pub struct Cli {
    /// Output stable JSON instead of text for people.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Args, Debug)]
pub struct TextInput {
    /// Source text. Reads UTF-8 from stdin when omitted.
    text: Option<String>,
    /// Service ID from the services command.
    #[arg(long)]
    service: Option<String>,
    #[arg(long)]
    local_only: bool,
}

impl TextInput {
    fn args(self, mut options: Value) -> Value {
        options["text"] = json!(self.text);
        options["service"] = json!(self.service);
        options["local_only"] = json!(self.local_only);
        options
    }
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Configuration moved to the Settings window.
    #[command(hide = true)]
    Config {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<String>,
    },
    /// Send one real request with the current configuration and report the result.
    Check {
        /// List the actual request and the provider's raw reply when the check fails.
        #[arg(long)]
        verbose: bool,
    },
    /// List service IDs, defaults and local model requirements.
    Services {
        /// Check optional local model files and runtimes without downloading.
        #[arg(long)]
        check: bool,
        #[arg(long)]
        local_only: bool,
    },
    /// Print the agent skill with this executable's path for direct local use.
    Skill,
    /// Start a Model Context Protocol server over stdin/stdout. Local services only by default.
    Mcp {
        /// Allow the client to use configured remote services.
        #[arg(long)]
        allow_remote: bool,
        /// Expose the wordbook write tool. The configured collector can send data off device.
        #[arg(long, requires = "allow_remote")]
        allow_collection: bool,
    },
    /// Translate text from the argument or stdin.
    Translate {
        text: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        service: Option<String>,
        #[arg(long)]
        local_only: bool,
    },
    /// Translate a JSON array of strings from the argument or stdin.
    Batch {
        texts: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        service: Option<String>,
        #[arg(long)]
        local_only: bool,
    },
    /// Detect the language locally and suggest a translation target.
    Detect { text: Option<String> },
    /// Follow the dictionary in Settings. Use --service ecdict for a fixed offline lookup.
    Lookup {
        #[command(flatten)]
        input: TextInput,
        #[arg(long)]
        to: Option<String>,
    },
    /// Compare two to four translation services, e.g. --services qwen3,qwen3-small.
    Compare {
        text: Option<String>,
        #[arg(long, required = true, value_delimiter = ',')]
        services: Vec<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        local_only: bool,
    },
    /// Improve text or run a writing template or a saved action by ID.
    Action {
        #[command(flatten)]
        input: TextInput,
        /// improve, summarize, proofread, email or a saved ID.
        #[arg(long, default_value = "improve")]
        action: String,
    },
    /// Explain a phrase in context in Simplified Chinese.
    Explain {
        #[command(flatten)]
        input: TextInput,
        #[arg(long)]
        selection: Option<String>,
        /// Existing translation for context.
        #[arg(long)]
        draft: Option<String>,
    },
    /// Revise a draft. Defaults to a shorter version.
    Rewrite {
        #[command(flatten)]
        input: TextInput,
        #[arg(long, value_parser = ["brief", "formal", "casual", "custom"])]
        style: Option<String>,
        #[arg(long)]
        instruction: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Draft an outgoing reply. Supply a message or accept, details, later or decline.
    Reply {
        #[command(flatten)]
        input: TextInput,
        /// Incoming message for context. Only on-device writing engines receive it.
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Translate a document or subtitle file. PDF text is exported to Markdown.
    Document {
        path: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        service: Option<String>,
        /// Export source paired with translation (TXT, Markdown, SRT, VTT, PDF).
        #[arg(long)]
        bilingual: bool,
        #[arg(long)]
        local_only: bool,
    },
    /// Decode the QR payload in an image locally.
    Qr { path: PathBuf },
    /// Add a word and translation to the configured wordbook. May send data externally.
    Collect {
        text: Option<String>,
        #[arg(long)]
        result: String,
        /// Explicitly confirm this write.
        #[arg(long, required = true)]
        save: bool,
    },
    /// Synthesize a new audio file without playing it (WAV, MP3 for Lingva).
    Tts {
        text: Option<String>,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        service: Option<String>,
        #[arg(long)]
        local_only: bool,
    },
    /// Recognize a PNG or JPEG. Follows Settings. Use --service system for system OCR or --to for translation.
    Ocr {
        #[arg(value_name = "PATH")]
        path: PathBuf,
        /// Service ID or "default" for the OCR service in Settings.
        #[arg(long, default_value = "default")]
        service: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long, requires = "to")]
        translate_service: Option<String>,
        #[arg(long)]
        local_only: bool,
    },
    /// Inspect the accessibility tree of the frontmost application.
    Ax {
        /// Read the selection the way the panel's import does, naming the answer branch.
        #[arg(long)]
        selection: bool,
    },
    /// Render the share card image for a source and result, for inspection.
    Card {
        #[arg(long)]
        source: String,
        #[arg(long)]
        result: String,
        /// Mark the result the way the panel does after a failure or a stop.
        #[arg(long, value_name = "interrupted|stopped")]
        incomplete: Option<String>,
        /// New PNG path. Existing files are preserved.
        #[arg(long, default_value = DEFAULT_CARD_PATH)]
        out: PathBuf,
    },
    /// Search, inspect, pin, or clear local translation and lookup history.
    History {
        /// Filter entries by substring in source, result, or service.
        #[arg(long)]
        search: Option<String>,
        /// Filter by kind (translate, lookup, improve, reply, rewrite, explain).
        #[arg(long)]
        kind: Option<String>,
        /// Show only pinned entries.
        #[arg(long)]
        pinned: bool,
        /// Maximum number of entries to return (default 20, 0 for all).
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Toggle pin status for one entry ID.
        #[arg(long)]
        pin: Option<String>,
        /// Delete one entry ID.
        #[arg(long)]
        delete: Option<String>,
        /// Clear history entries. Combine with --keep-pinned to preserve pinned items.
        #[arg(long)]
        clear: bool,
        /// Keep pinned entries when using --clear.
        #[arg(long)]
        keep_pinned: bool,
    },
    /// Run a local self-check of configuration, bundled assets, runtimes, and services.
    Doctor,
}

pub fn main_entry() -> ! {
    let cli = Cli::parse();
    std::process::exit(run(cli));
}

fn run(cli: Cli) -> i32 {
    match cli.command {
        Command::Config { rest } => {
            let _ = rest;
            config_moved(cli.json)
        }
        Command::Check { verbose } => check(cli.json, verbose),
        Command::Skill => match crate::agent::skill() {
            Ok(markdown) if cli.json => {
                // Keep installed instructions stable when users change the listener.
                // A CLI process can see saved settings, not the live listener state.
                let configured_http = Store::new()
                    .load()
                    .ok()
                    .filter(|settings| settings.server_enabled)
                    .map(|settings| {
                        json!({
                            "base_url":format!("http://127.0.0.1:{}", settings.server_port),
                            "auth_required":settings.server_auth_required,
                        })
                    });
                print_json(
                    &json!({"name":"ribotran", "markdown":markdown, "configured_http":configured_http}),
                    EXIT_OK,
                )
            }
            Ok(markdown) => {
                print!("{markdown}");
                EXIT_OK
            }
            Err(error) if cli.json => print_json(&json!({"error":error}), EXIT_CONFIG),
            Err(error) => {
                eprintln!("{error}");
                EXIT_CONFIG
            }
        },
        Command::Mcp {
            allow_remote,
            allow_collection,
        } => match crate::mcp::serve(allow_remote, allow_collection) {
            Ok(()) => EXIT_OK,
            Err(error) => {
                eprintln!("MCP 通信中断，{error}");
                EXIT_IO
            }
        },
        Command::Services { check, local_only } => service_command(
            cli.json,
            Tool::Services,
            json!({"check":check,"local_only":local_only}),
            None,
        ),
        Command::Translate {
            text,
            from,
            to,
            service,
            local_only,
        } => service_command(
            cli.json,
            Tool::Translate,
            json!({"text":text, "from":from,"to":to,"service":service,"local_only":local_only}),
            None,
        ),
        Command::Batch {
            texts,
            to,
            service,
            local_only,
        } => service_command(
            cli.json,
            Tool::Batch,
            json!({"texts":texts,"to":to,"service":service,"local_only":local_only}),
            None,
        ),
        Command::Detect { text } => {
            service_command(cli.json, Tool::Detect, json!({"text":text}), None)
        }
        Command::Lookup { input, to } => {
            service_command(cli.json, Tool::Lookup, input.args(json!({"to":to})), None)
        }
        Command::Compare {
            text,
            services,
            from,
            to,
            local_only,
        } => service_command(
            cli.json,
            Tool::Compare,
            json!({"text":text,"services":services,"from":from,"to":to,"local_only":local_only}),
            None,
        ),
        Command::Action { input, action } => service_command(
            cli.json,
            Tool::Action,
            input.args(json!({"action":action})),
            None,
        ),
        Command::Explain {
            input,
            selection,
            draft,
        } => service_command(
            cli.json,
            Tool::Explain,
            input.args(json!({"selection":selection,"draft":draft})),
            None,
        ),
        Command::Rewrite {
            input,
            style,
            instruction,
            to,
        } => service_command(
            cli.json,
            Tool::Rewrite,
            input.args(json!({"style":style,"instruction":instruction,"to":to})),
            None,
        ),
        Command::Reply { input, source, to } => service_command(
            cli.json,
            Tool::Reply,
            input.args(json!({"to":to,"source":source})),
            None,
        ),
        Command::Document {
            path,
            out,
            service,
            to,
            bilingual,
            local_only,
        } => {
            let content = match read_document(&path, &out) {
                Ok(data) => data,
                Err(error) if cli.json => return print_json(&json!({"error":error}), EXIT_IO),
                Err(error) => {
                    eprintln!("{error}");
                    return EXIT_IO;
                }
            };
            let format = path
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase);
            service_command(
                cli.json,
                Tool::Document,
                json!({
                    "format":format,"encoding":"base64","content":content,"to":to,
                    "service":service,"bilingual":bilingual,"local_only":local_only
                }),
                Some(&out),
            )
        }
        Command::Qr { path } => service_command(cli.json, Tool::Qr, json!({}), Some(&path)),
        Command::Collect { text, result, save } => service_command(
            cli.json,
            Tool::Collect,
            json!({"text":text,"result":result,"save":save}),
            None,
        ),
        Command::Tts {
            text,
            out,
            lang,
            service,
            local_only,
        } => service_command(
            cli.json,
            Tool::Tts,
            json!({"text":text, "lang":lang,"service":service,"local_only":local_only}),
            Some(&out),
        ),
        Command::Ocr {
            path,
            service,
            to,
            translate_service,
            local_only,
        } => {
            let tool = if to.is_some() {
                Tool::OcrTranslate
            } else {
                Tool::Ocr
            };
            let service = (service != "default").then_some(service);
            service_command(
                cli.json,
                tool,
                json!({"to":to,"service":service,"translate_service":translate_service,"local_only":local_only}),
                Some(&path),
            )
        }
        Command::Ax { selection } => {
            if selection {
                selection_diagnose()
            } else {
                ax_diagnose(cli.json)
            }
        }
        Command::Card {
            source,
            result,
            incomplete,
            out,
        } => card(cli.json, &source, &result, incomplete.as_deref(), &out),
        Command::History {
            search,
            kind,
            pinned,
            limit,
            pin,
            delete,
            clear,
            keep_pinned,
        } => history_command(
            cli.json,
            search.as_deref(),
            kind.as_deref(),
            pinned,
            limit,
            pin.as_deref(),
            delete.as_deref(),
            clear,
            keep_pinned,
        ),
        Command::Doctor => doctor_command(cli.json),
    }
}

#[allow(clippy::too_many_arguments)]
fn history_command(
    as_json: bool,
    search: Option<&str>,
    kind: Option<&str>,
    pinned_only: bool,
    limit: usize,
    pin: Option<&str>,
    delete: Option<&str>,
    clear: bool,
    keep_pinned: bool,
) -> i32 {
    let history = store().history_store();
    if clear {
        return match history.clear(keep_pinned) {
            Ok(removed) if as_json => print_json(
                &json!({"cleared": removed, "kept_pinned": keep_pinned, "remaining": history.count()}),
                EXIT_OK,
            ),
            Ok(removed) => {
                println!(
                    "已清空 {removed} 条本机历史记录（剩余 {} 条）。",
                    history.count()
                );
                EXIT_OK
            }
            Err(error) if as_json => print_json(&json!({"error": error.to_string()}), EXIT_IO),
            Err(error) => {
                eprintln!("清空历史失败：{error}");
                EXIT_IO
            }
        };
    }
    if let Some(id) = pin {
        return match history.toggle_pin(id) {
            Ok(Some(state)) if as_json => print_json(&json!({"id": id, "pinned": state}), EXIT_OK),
            Ok(Some(state)) => {
                println!(
                    "{id}：{}",
                    if state {
                        "已置顶"
                    } else {
                        "已取消置顶"
                    }
                );
                EXIT_OK
            }
            Ok(None) if as_json => {
                print_json(&json!({"error": "找不到该历史记录 ID。"}), EXIT_CONFIG)
            }
            Ok(None) => {
                eprintln!("找不到该历史记录 ID：{id}");
                EXIT_CONFIG
            }
            Err(error) if as_json => print_json(&json!({"error": error.to_string()}), EXIT_IO),
            Err(error) => {
                eprintln!("更新置顶失败：{error}");
                EXIT_IO
            }
        };
    }
    if let Some(id) = delete {
        return match history.remove(id) {
            Ok(true) if as_json => print_json(&json!({"deleted": id}), EXIT_OK),
            Ok(true) => {
                println!("已删除历史记录 {id}。");
                EXIT_OK
            }
            Ok(false) if as_json => {
                print_json(&json!({"error": "找不到该历史记录 ID。"}), EXIT_CONFIG)
            }
            Ok(false) => {
                eprintln!("找不到该历史记录 ID：{id}");
                EXIT_CONFIG
            }
            Err(error) if as_json => print_json(&json!({"error": error.to_string()}), EXIT_IO),
            Err(error) => {
                eprintln!("删除历史失败：{error}");
                EXIT_IO
            }
        };
    }
    let entries = history.query(search, kind, pinned_only, limit);
    if as_json {
        return print_json(
            &json!({
                "path": history.path().display().to_string(),
                "total": history.count(),
                "entries": entries,
            }),
            EXIT_OK,
        );
    }
    if entries.is_empty() {
        println!("暂无匹配的本机历史记录。");
        return EXIT_OK;
    }
    for entry in &entries {
        let mark = if entry.pinned { "★ " } else { "" };
        let src = entry.source.lines().next().unwrap_or("");
        let dst = entry.result.lines().next().unwrap_or("");
        println!(
            "{mark}[{}] ({} · {}) {} => {}",
            &entry.id[..entry.id.len().min(8)],
            entry.kind,
            entry.service,
            src,
            dst
        );
    }
    EXIT_OK
}

fn doctor_command(as_json: bool) -> i32 {
    let config_store = store();
    let config_path = config_store.path().display().to_string();
    let settings = match config_store.load() {
        Ok(settings) => settings,
        Err(error) => {
            if as_json {
                return print_json(
                    &json!({"ok": false, "config": {"path": config_path, "ok": false, "error": error.to_string()}}),
                    EXIT_CONFIG,
                );
            }
            eprintln!("配置异常：{error}");
            return EXIT_CONFIG;
        }
    };
    let rapid_ok = ribotran_core::rapid::check_files().is_ok();
    let ecdict_ok = ribotran_core::service::definition(
        ribotran_core::service::ServiceKind::Translate,
        ribotran_core::config::OFFLINE_DICTIONARY,
    )
    .is_some_and(|def| {
        ribotran_core::translate::translate(
            def,
            &ribotran_core::ServiceEntry::new(
                ribotran_core::service::ServiceKind::Translate,
                ribotran_core::config::OFFLINE_DICTIONARY,
            ),
            &ribotran_core::keychain::ServiceSecrets::new(),
            "apple",
            ribotran_core::language::Lang::En,
            ribotran_core::language::Lang::ZhCn,
        )
        .is_ok()
    });
    let on_device_ai = crate::local_ai::available();
    let http_live = settings.server_enabled
        && crate::server::test_local_endpoint(settings.server_port, None, "GET", "/", None)
            .is_ok_and(|(status, _, body)| status == 200 && body.contains("RiboTran"));
    let history_count = config_store.history_store().count();
    let mut tips = Vec::new();
    if settings.translate_service == ribotran_core::config::MODEL_SERVICE
        && !settings.is_model_service_complete(true)
        && !on_device_ai
    {
        tips.push("当前未配置整句翻译模型，且本机 AI 不可用；可在「设置 → 翻译」选择 Google、配置大模型 API Key，或安装 Ollama 本机模型（qwen3:1.7b）。");
    }
    if settings.server_enabled && !http_live {
        tips.push("配置已开启 HTTP 开放服务，但当前端口未监听；请确认 RiboTran 桌面端正在运行。");
    }
    if settings.server_enabled && !settings.server_auth_required && !settings.local_only {
        tips.push("HTTP 服务未开启访问令牌保护；如需限制本机进程或浏览器调用，可在「开放服务 → 连接与安全」启用访问令牌。");
    }
    let report = json!({
        "ok": rapid_ok && ecdict_ok,
        "version": env!("CARGO_PKG_VERSION"),
        "config": {
            "path": config_path,
            "exists": config_store.exists(),
            "local_only": settings.local_only,
            "save_history": settings.save_history,
            "languages": {
                "my": settings.my_language,
                "foreign": settings.foreign_language,
            },
        },
        "defaults": {
            "translate": settings.translate_service,
            "dictionary": settings.dictionary_service,
            "recognize": settings.recognize_service,
            "tts": settings.tts_service,
            "writing": settings.writing_service.id(),
            "collection": if settings.collection_service.is_empty() { Value::Null } else { json!(settings.collection_service) },
        },
        "bundled": {
            "ecdict_ready": ecdict_ok,
            "rapid_ocr_ready": rapid_ok,
        },
        "runtimes": {
            "apple_foundation_models": on_device_ai,
        },
        "open_service": {
            "enabled": settings.server_enabled,
            "port": settings.server_port,
            "lan": settings.server_lan,
            "auth_required": settings.server_auth_required,
            "listening": http_live,
        },
        "history": {
            "enabled": settings.save_history,
            "entries": history_count,
        },
        "tips": tips,
    });
    if as_json {
        return print_json(
            &report,
            if rapid_ok && ecdict_ok {
                EXIT_OK
            } else {
                EXIT_CHECK
            },
        );
    }
    let mark = |ok: bool| if ok { "✓" } else { "✗" };
    println!("RiboTran {} 环境自检", env!("CARGO_PKG_VERSION"));
    println!(
        "  {} 配置文件：{}",
        mark(true),
        config_store.path().display()
    );
    println!(
        "  {} 处理策略：{}（{} ↔ {}）",
        mark(true),
        if settings.local_only {
            "仅限本机处理"
        } else {
            "允许外部服务"
        },
        settings.my_language,
        settings.foreign_language
    );
    println!(
        "  {} 内置资产：离线英汉词典 {} · Rapid OCR {}",
        mark(ecdict_ok && rapid_ok),
        if ecdict_ok { "就绪" } else { "异常" },
        if rapid_ok { "就绪" } else { "异常" }
    );
    println!(
        "  {} 本机系统 AI：{}",
        mark(on_device_ai),
        if on_device_ai { "可用" } else { "不可用" }
    );
    println!(
        "  · 默认服务：翻译={} · 查词={} · 识别={} · 朗读={} · 写作={}",
        settings.translate_service,
        settings.dictionary_service,
        settings.recognize_service,
        settings.tts_service,
        settings.writing_service.id()
    );
    println!(
        "  · 开放服务：{}（端口 {}，{}，{}）",
        if settings.server_enabled {
            "已开启"
        } else {
            "已关闭"
        },
        settings.server_port,
        if http_live { "监听中" } else { "未监听" },
        if settings.server_auth_required {
            "令牌保护"
        } else {
            "无令牌"
        }
    );
    println!(
        "  · 本机历史：{}（{} 条）",
        if settings.save_history {
            "已开启"
        } else {
            "已暂停"
        },
        history_count
    );
    if !tips.is_empty() {
        println!("\n建议：");
        for tip in tips {
            println!("  - {tip}");
        }
    }
    if rapid_ok && ecdict_ok {
        EXIT_OK
    } else {
        EXIT_CHECK
    }
}

fn store() -> Store {
    Store::new()
}

fn print_json(value: &Value, exit_code: i32) -> i32 {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            exit_code
        }
        Err(error) => {
            eprintln!("无法输出 JSON：{error}");
            EXIT_IO
        }
    }
}

fn config_moved(as_json: bool) -> i32 {
    if as_json {
        return print_json(
            &json!({
                "error": "configuration-moved",
                "message": "配置已移到设置的「翻译」页。",
            }),
            EXIT_CONFIG,
        );
    }
    let shortcut = if cfg!(target_os = "windows") {
        "Ctrl+,"
    } else {
        "⌘,"
    };
    eprintln!(
        "配置已移到设置的「翻译」页（{shortcut}）：端点、格式、模型、API Key 和高级参数都在那里填写并保存。"
    );
    EXIT_CONFIG
}

fn card(
    as_json: bool,
    source: &str,
    result: &str,
    incomplete: Option<&str>,
    out: &std::path::Path,
) -> i32 {
    let fail = |message: String, code| {
        if as_json {
            print_json(
                &json!({"path": out.display().to_string(), "error": message}),
                code,
            )
        } else {
            eprintln!("{message}");
            code
        }
    };
    let incomplete = match incomplete {
        Some("interrupted") => Some(crate::platform::share_card::Incomplete::Interrupted),
        Some("stopped") => Some(crate::platform::share_card::Incomplete::Stopped),
        Some(other) => {
            return fail(
                format!("--incomplete 只接受 interrupted 或 stopped，收到「{other}」。"),
                EXIT_CONFIG,
            );
        }
        None => None,
    };
    let destination = match output_file(out) {
        Ok(file) => file,
        Err(error) => return fail(format!("{error} 请用 --out 指定新的 PNG 路径。"), EXIT_IO),
    };
    let cjk = ribotran_core::language::typography(result)
        == Some(ribotran_core::language::Language::Chinese);
    match crate::platform::share_card::render(source, result, incomplete, cjk) {
        Ok(card) => {
            if let Err(error) = save_output(destination, out, &card.png) {
                return fail(error, EXIT_IO);
            }
            if as_json {
                print_json(
                    &json!({
                        "path": out.display().to_string(),
                        "width": card.width,
                        "height": card.height,
                        "png_bytes": card.png.len(),
                        "tiff_bytes": card.tiff.len(),
                    }),
                    EXIT_OK,
                )
            } else {
                println!(
                    "已生成 {}（{:.0}×{:.0}）",
                    out.display(),
                    card.width,
                    card.height
                );
                EXIT_OK
            }
        }
        Err(error) => fail(error.to_string(), EXIT_CHECK),
    }
}

/// Walk the same branch the panel's import walks, and say which one answered.
fn selection_diagnose() -> i32 {
    use crate::platform::ax::SelectionAnswer;
    if !crate::platform::permissions::accessibility_trusted() {
        eprintln!("辅助功能：未授权");
        return EXIT_CHECK;
    }
    let Some(application) = crate::platform::app::frontmost_application() else {
        eprintln!("前台应用：不能读取");
        return EXIT_CHECK;
    };
    println!(
        "前台应用：{} pid={}",
        application.name.as_deref().unwrap_or("?"),
        application.pid
    );
    match crate::platform::ax::read_selection(application.pid) {
        SelectionAnswer::Selection(text) => {
            println!("分支：Selection（{text:?}）");
        }
        SelectionAnswer::Withheld => println!("分支：Withheld"),
        SelectionAnswer::NothingSelected(element) => {
            let preview = element
                .as_deref()
                .map(|text| text.chars().take(80).collect::<String>());
            println!("分支：NothingSelected（元素文本：{preview:?}）");
            match crate::platform::pasteboard::copy_selection() {
                Some(copied) => {
                    let contained = element
                        .as_ref()
                        .is_some_and(|element| element.contains(&copied));
                    println!(
                        "复制：{} 字符（{:?}）；包含检查：元素包含复制内容 = {contained}",
                        copied.chars().count(),
                        copied.chars().take(60).collect::<String>(),
                    );
                }
                None => println!("复制：失败"),
            }
        }
        SelectionAnswer::Unreadable(code) => {
            println!("分支：Unreadable({code})");
            match crate::platform::pasteboard::copy_selection() {
                Some(copied) => println!(
                    "复制：{} 字符（{:?}）",
                    copied.chars().count(),
                    copied.chars().take(60).collect::<String>()
                ),
                None => println!("复制：失败"),
            }
        }
    }
    EXIT_OK
}

fn ax_diagnose(as_json: bool) -> i32 {
    let trusted = crate::platform::permissions::accessibility_trusted();
    let application = crate::platform::app::frontmost_application();
    let mut blocks = Vec::new();
    let mut window = None;
    if trusted && let Some(application) = &application {
        window = crate::platform::ax::focused_window_rect(application.pid);
        blocks = crate::platform::ax::window_text_blocks(application.pid, 12);
    }
    if as_json {
        let value = json!({
            "accessibility": trusted,
            "frontmost": application.as_ref().map(|application| json!({
                "pid": application.pid,
                "bundle_id": application.bundle_id,
                "name": application.name,
            })),
            "window": window.map(|window| json!({
                "x": window.x, "y": window.y, "width": window.width, "height": window.height
            })),
            "blocks": blocks.iter().map(|block| json!({
                "text": block.text,
                "x": block.rect.x,
                "y": block.rect.y,
                "width": block.rect.width,
                "height": block.rect.height,
            })).collect::<Vec<_>>(),
        });
        return print_json(&value, if trusted { EXIT_OK } else { EXIT_CHECK });
    }
    println!("辅助功能：{}", if trusted { "已授权" } else { "未授权" });
    if let Some(application) = &application {
        println!(
            "前台应用：{} ({}) pid={}",
            application.name.as_deref().unwrap_or("未知"),
            application.bundle_id.as_deref().unwrap_or("无 Bundle ID"),
            application.pid
        );
    } else {
        println!("前台应用：不能读取");
    }
    if let Some(window) = window {
        println!(
            "窗口：{:.0},{:.0} {:.0}×{:.0}",
            window.x, window.y, window.width, window.height
        );
    }
    for block in blocks {
        println!(
            "[{:.0},{:.0} {:.0}×{:.0}] {}",
            block.rect.x, block.rect.y, block.rect.width, block.rect.height, block.text
        );
    }
    if trusted { EXIT_OK } else { EXIT_CHECK }
}

fn read_document(path: &Path, out: &Path) -> Result<String, String> {
    use ribotran_core::document::Format;
    let format = Format::from_path(path).ok_or("请提供支持的文档格式。")?;
    if Format::from_path(out).is_none_or(|target| {
        target.output_extension() != format.output_extension() || target == Format::Pdf
    }) {
        return Err(format!(
            "译文文件请使用 .{} 扩展名。",
            format.output_extension()
        ));
    }
    if !path.is_file() {
        return Err("请提供可读取的文档。".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|_| "无法读取文档，请检查路径和权限。")?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("接口文档上限为 8 MB。".into());
    }
    Ok(STANDARD.encode(bytes))
}

fn service_command(as_json: bool, tool: Tool, mut args: Value, path: Option<&Path>) -> i32 {
    let fail = |message: String, code: i32| {
        if as_json {
            let mut error = json!({"error":message});
            if let Some(path) = path {
                error["path"] = json!(path);
            }
            print_json(&error, code)
        } else {
            eprintln!("{message}");
            code
        }
    };
    let input = if tool == Tool::Batch { "texts" } else { "text" };
    if args.get(input).is_some_and(Value::is_null) {
        let limit = if tool == Tool::Batch {
            api::MAX_BODY
        } else {
            api::MAX_TEXT * 4
        };
        if std::io::stdin().is_terminal() {
            return fail(
                "请在命令中提供文字，或通过标准输入传入。".into(),
                EXIT_CONFIG,
            );
        }
        let mut text = String::new();
        if std::io::stdin()
            .take((limit + 1) as u64)
            .read_to_string(&mut text)
            .is_err()
        {
            return fail("无法读取标准输入，请使用 UTF-8 文本。".into(), EXIT_IO);
        }
        if text.len() > limit {
            return fail("输入过长，请分段请求。".into(), EXIT_CONFIG);
        }
        args[input] = json!(text);
    }
    if tool == Tool::Batch {
        let Ok(texts) = serde_json::from_str::<Value>(args["texts"].as_str().unwrap_or_default())
        else {
            return fail("请提供 JSON 字符串数组。".into(), EXIT_CONFIG);
        };
        args["texts"] = texts;
    }
    args.as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    // Verify a writable, new destination before calling a provider.
    let destination = if matches!(tool, Tool::Tts | Tool::Document) {
        let path = path.expect("output path");
        match output_file(path) {
            Ok(file) => Some((path, file)),
            Err(error) => return fail(error, EXIT_IO),
        }
    } else {
        None
    };
    let outcome = if matches!(tool, Tool::Ocr | Tool::OcrTranslate | Tool::Qr) {
        let path = path.expect("OCR input path");
        tool.call_with_image(args, None, &|| {
            if !path.is_file() {
                return Err("请提供可读取的图片文件。".into());
            }
            std::fs::read(path).map_err(|_| "无法读取图片，请检查文件路径和权限。".into())
        })
    } else {
        tool.call(
            args,
            api::Access {
                local_only: false,
                allow_collection: tool == Tool::Collect,
            },
        )
    };
    let result = match outcome {
        Ok(Output::Data(Value::String(text))) => {
            let mut result = json!({"text":text});
            if let Some(path) = path {
                result["path"] = json!(path);
            }
            result
        }
        Ok(Output::Data(mut data)) if tool == Tool::Document => {
            let (path, file) = destination.expect("document output file");
            let Value::String(content) = data["content"].take() else {
                return fail("文档导出失败。".into(), EXIT_IO);
            };
            let bytes = if data["encoding"] == "base64" {
                match STANDARD.decode(content) {
                    Ok(bytes) => bytes,
                    Err(_) => return fail("文档编码错误。".into(), EXIT_IO),
                }
            } else {
                content.into_bytes()
            };
            if let Err(error) = save_output(file, path, &bytes) {
                return fail(error, EXIT_IO);
            }
            data.as_object_mut().unwrap().remove("content");
            data["path"] = json!(path);
            data["bytes"] = json!(bytes.len());
            data
        }
        Ok(Output::Data(data)) => data,
        Ok(Output::Png(_)) => unreachable!("CLI cards render directly to their output path"),
        Ok(Output::Audio(speech)) => {
            let (path, file) = destination.expect("TTS output file");
            if let Err(error) = save_output(file, path, &speech.audio) {
                return fail(error, EXIT_IO);
            }
            json!({"path":path,"mime_type":speech.media_type,"bytes":speech.audio.len()})
        }
        Err(message) => return fail(message, EXIT_CHECK),
    };
    if as_json
        || matches!(
            tool,
            Tool::Services | Tool::Batch | Tool::Detect | Tool::Compare
        )
    {
        print_json(&result, EXIT_OK)
    } else {
        if let Some(text) = result["text"].as_str().or_else(|| result["path"].as_str()) {
            println!("{text}");
        }
        EXIT_OK
    }
}

fn output_file(path: &Path) -> Result<tempfile::NamedTempFile, String> {
    match path.symlink_metadata() {
        Ok(_) => return Err("目标文件已存在，请更换文件名。".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(_) => return Err("无法检查目标文件，请检查路径和写入权限。".into()),
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::NamedTempFile::new_in(parent).map_err(|_| "无法在目标目录创建文件。".into())
}

fn save_output(mut temp: tempfile::NamedTempFile, path: &Path, bytes: &[u8]) -> Result<(), String> {
    temp.write_all(bytes)
        .map_err(|_| "写入失败，请检查磁盘空间。")?;
    temp.persist_noclobber(path)
        .map_err(|e| match e.error.kind() {
            std::io::ErrorKind::AlreadyExists => "目标文件已存在，请更换文件名。",
            _ => "无法保存文件，请检查路径和写入权限。",
        })?;
    Ok(())
}

fn now_string() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

fn check(as_json: bool, verbose: bool) -> i32 {
    let store = store();
    let settings = match store.load() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("{error}");
            return EXIT_CONFIG;
        }
    };
    if settings.local_only {
        let reason = "仅限本机处理，已暂停自选模型。";
        if as_json {
            return print_json(
                &json!({"ok":false, "reason":reason, "elapsed_ms":0, "status":null}),
                EXIT_CHECK,
            );
        }
        eprintln!("{reason}");
        return EXIT_CHECK;
    }
    let api_key = match keychain::load_model_key(&settings.model) {
        Ok(key) => key.unwrap_or_default(),
        Err(error) => {
            eprintln!("{}", error.guidance());
            return EXIT_IO;
        }
    };
    let report = provider::check(&settings, &api_key);
    let fingerprint = settings.model_service_fingerprint(&api_key);
    let record = CheckRecord {
        fingerprint,
        ok: report.ok,
        checked_at: now_string(),
        reason: report.error.as_ref().map(|error| error.reason()),
    };
    if store.save_check_record(&record).is_err() {
        eprintln!("无法保存检查结果，请检查配置目录的写入权限。");
    }

    if as_json {
        let mut object = json!({
            "ok": report.ok,
            "elapsed_ms": report.elapsed.as_millis() as u64,
            "endpoint": report.endpoint,
            "model": report.model,
            "status": report.status,
            "reply": report.reply,
            "reason": report.error.as_ref().map(|error| error.reason()),
        });
        if verbose && let Some(map) = object.as_object_mut() {
            map.insert(
                "request".to_string(),
                json!({
                    "method": "POST",
                    "url": report.url,
                    "headers": report
                        .display_headers
                        .iter()
                        .map(|header| (header.name.clone(), Value::String(header.value.clone())))
                        .collect::<serde_json::Map<String, Value>>(),
                    "body": report.body,
                }),
            );
            map.insert(
                "transcript".to_string(),
                Value::String(report.transcript.clone()),
            );
            if let Some(text) = report
                .error
                .as_ref()
                .and_then(|error| error.provider_text())
            {
                map.insert("provider_text".to_string(), Value::String(text.to_string()));
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&object).unwrap_or_default()
        );
    } else if report.ok {
        println!("检查通过。");
        println!("模型：{}", settings.model.summary());
        println!("耗时：{} ms", report.elapsed.as_millis());
        println!("回复：{}", report.reply.trim());
    } else {
        println!("检查未通过。");
        println!("模型：{}", settings.model.summary());
        println!("耗时：{} ms", report.elapsed.as_millis());
        if let Some(error) = &report.error {
            println!("原因：{}", error.reason());
            if let Some(status) = report.status {
                println!("状态：{status}");
            }
        }
        if verbose {
            println!("请求：POST {}", report.url);
            if !report.display_headers.is_empty() {
                println!("请求头：");
                for header in &report.display_headers {
                    println!("  {}: {}", header.name, header.value);
                }
            }
            if let Some(body) = &report.body {
                let text = serde_json::to_string_pretty(body).unwrap_or_default();
                println!("请求体：\n{text}");
            }
            if !report.transcript.is_empty() {
                println!("服务商返回：\n{}", report.transcript.trim_end());
            }
        }
    }

    if report.ok { EXIT_OK } else { EXIT_CHECK }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn audio_export_publishes_new_files_without_overwriting_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("语音.wav");
        let second = output_file(&path).unwrap();
        save_output(output_file(&path).unwrap(), &path, b"first").unwrap();
        assert!(output_file(&path).is_err());
        assert!(output_file(&dir.path().join("missing/voice.wav")).is_err());
        assert!(save_output(second, &path, b"second").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn service_commands_accept_piped_inputs_and_follow_the_saved_ocr_default() {
        Cli::command().debug_assert();
        assert!(matches!(
            Cli::try_parse_from(["ribotran", "translate", "--local-only"])
                .unwrap()
                .command,
            Command::Translate {
                text: None,
                local_only: true,
                ..
            }
        ));
        assert!(
            matches!(Cli::try_parse_from(["ribotran","ocr","card.png"]).unwrap().command, Command::Ocr{service,..} if service == "default")
        );
        assert!(
            matches!(Cli::try_parse_from(["ribotran","ocr","card.png","--service","system"]).unwrap().command, Command::Ocr{service,..} if service == "system")
        );
        assert!(Cli::try_parse_from(["ribotran", "tts", "hello"]).is_err());
        assert!(
            Cli::try_parse_from([
                "ribotran",
                "ocr",
                "card.png",
                "--translate-service",
                "qwen3"
            ])
            .is_err()
        );
    }
}
