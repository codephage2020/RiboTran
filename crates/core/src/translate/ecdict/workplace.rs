//! Additional senses for short selections in meetings, product work, cloud, AI and code.
//! Exact aliases keep these readings scoped to a word or a complete phrase.

use super::Explanation;

pub(super) fn lookup(query: &str) -> Option<Explanation> {
    let (domain, meaning) = match query {
        // Team communication & workplace acronyms.
        "circle back" | "circle back to" | "circle back on" | "circle back with"
        | "circling back" | "circled back" | "circles back" => {
            ("职场", "稍后再讨论，之后再联系或跟进")
        }
        "touch base" | "touch base with" | "touching base" => ("职场", "简短沟通，互相通报进展"),
        "check in" | "check in with" => ("职场", "联系对方，了解近况或进度"),
        "sync up" | "sync up with" | "sync" => ("职场", "同步进展，核对双方的理解和安排"),
        "follow up" | "follow up on" | "follow up with" | "following up" | "followed up" => {
            ("职场", "跟进某件事，向有关人员了解后续进展")
        }
        "follow-up" | "followup" | "follow-ups" => ("职场", "后续行动，跟进事项或补充沟通"),
        "heads-up" | "heads up" | "give a heads-up" | "give a heads up" => {
            ("职场", "提前提醒，预先告知可能影响对方的事情")
        }
        "push back" | "push back on" | "pushed back" | "pushing back" => {
            ("职场", "推迟日期或安排。针对意见、要求时指提出异议或反对")
        }
        "pushback" | "push-back" => ("职场", "反对意见，推进工作时遇到的阻力"),
        "sign off" | "sign off on" | "signed off" => ("职场", "正式批准，确认可以继续或交付"),
        "sign-off" | "signoff" => ("职场", "正式批准，最终确认"),
        "loop in" | "loop someone in" | "keep in the loop" => {
            ("职场", "让某人参与讨论，及时向其通报进展")
        }
        "take offline" | "take this offline" => ("职场", "会后另行讨论"),
        "deep dive" | "deep-dive" | "deep dive into" => ("职场", "深入分析或详细研究"),
        "takeaway" | "takeaways" | "key takeaway" | "key takeaways" => {
            ("职场", "从讨论或材料中得出的要点、收获")
        }
        "standup"
        | "stand-up"
        | "standups"
        | "stand-ups"
        | "standup meeting"
        | "stand-up meeting"
        | "stand up meeting"
        | "daily standup"
        | "daily stand-up"
        | "daily stand up"
        | "daily standup meeting"
        | "daily stand-up meeting" => ("职场", "站会，用来简短同步进展、计划和阻碍的会议"),
        "meeting minutes" | "minutes of the meeting" => {
            ("职场", "会议纪要，记录讨论结果和待办事项")
        }
        "action item" | "action items" => ("职场", "待办事项，会上确定由具体人员跟进的任务"),
        "blocker" | "blockers" => ("职场", "阻碍工作继续推进的问题"),
        "deliverable" | "deliverables" => ("职场", "交付物，项目约定要提交的成果"),
        "handoff" | "hand-off" | "handovers" | "handover" => {
            ("职场", "工作交接，将任务、资料和责任移交给下一位负责人")
        }
        "stakeholder" | "stakeholders" => ("职场", "利益相关方，参与决策或受项目影响的人或组织"),
        "onboarding" | "on-boarding" => ("职场", "新员工入职培训，也指引导新用户上手产品"),
        "offboarding" | "off-boarding" => ("职场", "员工离职交接，或用户退出/停用服务的流程"),
        "bandwidth" => ("职场", "精力或可用时间（技术领域指网络带宽）"),
        "alignment" | "align on" => ("职场", "对齐共识，确保各方对目标和方案理解一致"),
        "escalate" | "escalation" => ("职场", "向上升级处理，将问题提交给更高级别负责人"),
        "budget" | "budgets" => ("项目", "预算，为项目预留的经费、时间或资源额度"),
        "over budget" | "over-budget" => ("项目", "超出预算"),
        "under budget" | "under-budget" => ("项目", "花费低于预算"),
        "eta" | "estimated time of arrival" => {
            ("职场", "预计到达时间。询问任务进度时也指预计完成时间")
        }
        "eod" | "end of day" | "end of the day" => ("职场", "当天结束，工作安排中常指下班前"),
        "eow" | "end of week" | "end of the week" => ("职场", "本周结束前，通常指周五下班前"),
        "cob" | "close of business" => ("职场", "营业结束前，常指当天工作时间结束前"),
        "ooo" | "out of office" | "out of the office" => {
            ("职场", "不在办公室，通常指因休假或外出暂时无法处理工作")
        }
        "fyi" | "for your information" => ("职场", "供参考，同步信息（一般无需立刻回复）"),
        "asap" | "as soon as possible" => ("职场", "尽快，越早越好"),
        "tldr" | "tl;dr" | "tl/dr" => ("职场", "太长不看，后接核心摘要或结论"),
        "wip" | "work in progress" => ("职场", "进行中，尚未最终完成的工作或草稿"),
        "lgtm" | "looks good to me" => ("研发", "看起来没问题，代码评审中表示同意合并"),
        "ptal" | "please take a look" => ("研发", "请帮忙看一下，常用于请同事评审代码或文档"),
        "nit" | "nitpick" => ("研发", "小细节建议，代码评审中非阻塞性的微小修改意见"),
        "rfc" | "request for comments" => ("研发", "征求意见稿，正式推进技术方案前的评审文档"),
        "adr" | "architecture decision record" => {
            ("研发", "架构决策记录，记录关键架构选择及其背景")
        }
        "prd" | "product requirements document" => ("产品", "产品需求文档"),

        // Product planning, growth & business.
        "roadmap" | "road map" | "product roadmap" => {
            ("产品", "路线图，按阶段列出产品目标和主要计划")
        }
        "scope creep" => ("项目", "范围蔓延，项目需求在执行中不断超出原定范围"),
        "backlog" | "product backlog" | "sprint backlog" => {
            ("产品", "待办清单，按优先级排列的需求、问题或任务")
        }
        "sprint" | "sprints" => ("研发", "冲刺，团队集中完成一组目标的固定迭代周期"),
        "retro" | "retrospective" | "sprint retrospective" => {
            ("研发", "复盘会，回顾本次迭代并商定改进措施")
        }
        "postmortem" | "post-mortem" | "postmortems" => {
            ("研发", "故障复盘报告，总结事故根因、时间线与后续改进措施")
        }
        "user story" | "user stories" => ("产品", "用户故事，从用户角度描述需求及其价值"),
        "acceptance criteria" | "acceptance criterion" => {
            ("产品", "验收标准，判断需求是否完成的具体条件")
        }
        "mvp" | "minimum viable product" => {
            ("产品", "最小可行产品，用核心功能验证用户需求的产品版本")
        }
        "pmf" | "product-market fit" | "product market fit" => {
            ("产品", "产品市场契合度，产品精准满足真实市场需求的状态")
        }
        "north star" | "north star metric" => {
            ("产品", "北极星指标，最能代表产品长期核心价值的指标")
        }
        "churn" | "churn rate" => ("产品", "流失率，一定周期内停止使用或取消订阅的用户比例"),
        "retention" | "retention rate" => ("产品", "留存率，一段时间后仍持续使用产品的用户比例"),
        "funnel" | "conversion funnel" => {
            ("产品", "转化漏斗，衡量用户从访问到完成目标各环节的留存")
        }
        "gtm" | "go-to-market" | "go to market" => {
            ("产品", "市场推广策略，产品推向目标客户与渠道的整体计划")
        }
        "saas" | "software as a service" => ("产品", "软件即服务，按订阅通过云端提供的软件模式"),
        "poc" | "proof of concept" | "proof-of-concept" => {
            ("研发", "概念验证，用小规模试验判断方案的可行性")
        }
        "okr" | "okrs" | "objectives and key results" => {
            ("管理", "目标与关键结果，用可衡量的结果跟踪目标进展")
        }
        "kpi" | "kpis" => ("管理", "关键绩效指标，用于衡量团队或业务目标的达成情况"),
        "roi" | "return on investment" => ("管理", "投资回报率，收益与投入成本的比值"),
        "a/b test" | "a/b testing" | "ab test" => {
            ("产品", "A/B 测试，比较不同版本对同一指标的影响")
        }
        "ship" | "shipped" | "shipping" => ("研发", "发布产品或功能，向用户交付可用版本"),
        "go live" | "go-live" => ("研发", "正式上线，开始向用户提供服务"),
        "roll out" | "rollout" | "roll-out" => ("研发", "推出新功能或版本，常指分阶段上线"),
        "roll back" | "rollback" | "roll-back" => ("研发", "回滚，将系统或数据恢复到之前的状态"),

        // Software engineering, Git & testing.
        "code review" | "code reviews" | "code-review" => {
            ("研发", "代码审查，检查代码改动的正确性、可读性和潜在问题")
        }
        "pull request" | "pull requests" | "pull-request" | "pr" | "prs" => (
            "研发",
            "拉取请求（Pull Request），请求审查代码并将改动合并到目标分支",
        ),
        "merge request" | "merge requests" | "merge-request" | "mr" => (
            "研发",
            "合并请求（Merge Request），提交代码改动供审查和合并",
        ),
        "git" => ("研发", "分布式版本控制系统，用于跟踪代码变更和协作开发"),
        "commit" | "commits" => ("研发", "提交，将一组改动记录到版本历史中，也指这条记录"),
        "branch" | "branches" => ("研发", "分支，从某一版本开始独立推进的一条开发线"),
        "merge conflict" | "merge conflicts" => ("研发", "合并冲突，多个版本的改动需要人工协调"),
        "rebase" | "rebasing" => ("研发", "变基，将一组提交重新应用到新的起点上"),
        "cherry-pick" | "cherry pick" => ("研发", "拣选提交，将指定分支上的某次提交复制到当前分支"),
        "worktree" | "git worktree" => {
            ("研发", "Git 工作树，允许同一仓库同时检出多个分支到独立目录")
        }
        "monorepo" => (
            "研发",
            "单一代码仓库，把多个项目或服务统一管理在同一个仓库中",
        ),
        "refactor" | "refactoring" | "refactored" => {
            ("研发", "重构，在不改变外部行为的前提下改善代码内部结构")
        }
        "tech debt" | "technical debt" => {
            ("研发", "技术债，为赶进度采用权宜实现而留下的后续维护成本")
        }
        "boilerplate" => (
            "研发",
            "样板代码，反复出现、结构固定但缺少核心业务逻辑的代码",
        ),
        "hotfix" | "hot-fix" => ("研发", "紧急热修复，针对线上严重问题的快速补丁"),
        "workaround" | "work-around" => ("研发", "临时变通方案，在根因彻底修复前绕过问题的做法"),
        "edge case" | "edge cases" => ("研发", "边界情况，极端或罕见输入下容易暴露缺陷的场景"),
        "race condition" | "race conditions" => {
            ("研发", "竞态条件，并发执行顺序不确定导致的程序缺陷")
        }
        "deadlock" | "deadlocks" => ("研发", "死锁，多个线程或进程互相等待对方释放资源而永久阻塞"),
        "memory leak" | "memory leaks" => ("研发", "内存泄漏，已分配的内存不再使用却未能释放"),
        "ci" | "continuous integration" => ("研发", "持续集成，频繁合并代码并自动构建和测试"),
        "ci/cd" | "ci cd" | "ci-cd" => ("研发", "持续集成与持续交付或持续部署"),
        "unit test" | "unit tests" | "unit testing" => {
            ("研发", "单元测试，单独验证函数或组件的行为")
        }
        "e2e" | "end-to-end" | "end to end" => {
            ("研发", "端到端测试，从用户入口到后端全链路验证完整流程")
        }
        "tdd" | "test-driven development" => ("研发", "测试驱动开发，先写失败测试再编写实现代码"),
        "qa" | "quality assurance" => ("研发", "质量保障，负责测试验证与发布质量把关的团队或流程"),
        "uat" | "user acceptance testing" => (
            "研发",
            "用户验收测试，由业务方或最终用户在上线前进行的确认测试",
        ),
        "regression" | "regressions" => ("研发", "回归问题，原本正常的功能在改动后出现故障"),
        "regression test" | "regression testing" => {
            ("研发", "回归测试，验证已有功能在改动后仍然正常")
        }
        "deployment" | "deployments" | "deploy" | "deployed" | "deploying" => {
            ("研发", "部署，将软件或配置安装到目标环境并使其生效")
        }
        "staging" | "staging environment" => ("研发", "预发布环境，在正式上线前验证版本的环境"),
        "production" | "production environment" | "prod" => {
            ("研发", "生产环境，实际为用户提供服务的环境")
        }
        "canary" | "canary release" | "canary deployment" => (
            "研发",
            "金丝雀发布（灰度发布），先向极小比例流量放行新版本以验证稳定性",
        ),
        "blue-green" | "blue-green deployment" => (
            "研发",
            "蓝绿部署，维护两套相同环境并通过切流量实现零停机发布与秒级回滚",
        ),
        "feature flag" | "feature flags" | "feature toggle" => {
            ("研发", "功能开关，控制某项功能对哪些用户生效")
        }
        "dependency" | "dependencies" => {
            ("研发", "依赖项，程序运行或构建时需要的其他库、服务或组件")
        }
        "pipeline" | "pipelines" => ("研发", "流水线，依次执行构建、测试或数据处理等步骤的流程"),
        "api" | "apis" | "application programming interface" => {
            ("研发", "应用程序编程接口，供程序之间调用功能或交换数据")
        }
        "sdk" | "sdks" | "software development kit" => {
            ("研发", "软件开发工具包，供开发者接入某个平台或服务")
        }
        "endpoint" | "endpoints" | "api endpoint" => {
            ("研发", "接口端点，调用某个服务的具体地址或入口")
        }
        "webhook" | "webhooks" => (
            "研发",
            "网络钩子，事件发生时由服务端主动向指定 URL 推送通知的机制",
        ),
        "idempotent" | "idempotency" => (
            "研发",
            "幂等性，同一请求重复执行一次与多次产生的最终状态一致",
        ),
        "rate limit" | "rate limiting" | "rate-limit" => {
            ("研发", "限流，限制单位时间内的请求次数以保护系统稳定")
        }
        "backpressure" | "back-pressure" => (
            "研发",
            "背压，下游处理不过来时向上游反馈并放慢发送速率的流控机制",
        ),
        "debounce" | "debouncing" => ("研发", "防抖，连续触发事件时只在停止触发一段时间后执行一次"),
        "throttle" | "throttling" => ("研发", "节流，在固定时间间隔内最多只执行一次操作"),
        "memoization" => (
            "研发",
            "记忆化缓存，缓存函数输入对应的计算结果以避免重复运算",
        ),
        "hydration" => (
            "前端",
            "水合，前端框架将服务端渲染的静态 HTML 接管并绑定交互事件",
        ),
        "ssr" | "server-side rendering" => {
            ("前端", "服务端渲染，在服务器生成完整 HTML 再返回给浏览器")
        }
        "wasm" | "webassembly" => (
            "研发",
            "WebAssembly，可在浏览器和沙箱中接近原生速度运行的二进制指令格式",
        ),
        "typescript" => (
            "研发",
            "TypeScript，为 JavaScript 增加静态类型系统的编程语言",
        ),
        "rust" => (
            "研发",
            "Rust，强调内存安全、零成本抽象与高并发的系统编程语言",
        ),

        // Cloud, distributed systems & security.
        "kubernetes" | "k8s" => (
            "云原生",
            "Kubernetes，用于自动化部署、扩缩容和管理容器化应用的编排系统",
        ),
        "docker" => (
            "云原生",
            "Docker，将应用及其依赖打包为轻量级可移植容器的平台",
        ),
        "microservice" | "microservices" => (
            "架构",
            "微服务，将大型应用拆分为独立部署、松耦合的小型服务架构",
        ),
        "sharding" => (
            "架构",
            "分片，将大规模数据按规则水平拆分到多个数据库或节点存储",
        ),
        "graphql" => (
            "研发",
            "GraphQL，允许客户端按需精确查询字段的 API 查询语言与运行时",
        ),
        "grpc" => (
            "研发",
            "gRPC，基于 HTTP/2 与 Protocol Buffers 的高性能远程过程调用框架",
        ),
        "websocket" | "websockets" => (
            "研发",
            "WebSocket，支持客户端与服务端全双工持久通信的网络协议",
        ),
        "sla" => (
            "运维",
            "服务等级协议（SLA），向客户承诺的可用性、响应时间及违约补偿标准",
        ),
        "slo" => (
            "运维",
            "服务等级目标（SLO），团队内部设定的服务可靠性目标值",
        ),
        "sli" => (
            "运维",
            "服务等级指标（SLI），衡量服务实际运行质量的定量指标（如延迟、错误率）",
        ),
        "on-call" | "oncall" => (
            "运维",
            "值班待命，负责在非工作时间第一时间响应线上告警与故障",
        ),
        "incident" | "incidents" => ("运维", "线上事故，影响服务可用性或核心功能的异常事件"),
        "oauth" | "oauth2" | "oauth 2" | "oauth 2.0" | "oauth2.0" => {
            ("授权", "开放授权框架，让应用在获准的范围内代表用户访问资源")
        }
        "jwt" | "json web token" => (
            "安全",
            "JSON Web Token，自包含签名信息的紧凑型身份认证与声明令牌",
        ),
        "cors" => (
            "安全",
            "跨源资源共享（CORS），浏览器控制跨源 HTTP 请求访问权限的安全机制",
        ),
        "csrf" => (
            "安全",
            "跨站请求伪造，诱导已登录用户在不知情下向受信任站点发出恶意请求",
        ),
        "xss" => (
            "安全",
            "跨站脚本攻击，向网页注入恶意脚本并在受害者浏览器中执行",
        ),
        "zero trust" | "zero-trust" => (
            "安全",
            "零信任架构，默认不信任任何内外网主体、每次访问都需严格验证",
        ),
        "access token" | "access tokens" => ("授权", "访问令牌，调用服务时用来表明访问权限的凭据"),
        "latency" => ("研发", "延迟，从发出请求到获得响应所经历的时间"),
        "throughput" => ("研发", "吞吐量，系统在单位时间内处理的数据量或请求数"),

        // AI, LLMs & Agents.
        "llm" | "llms" | "large language model" | "large language models" => (
            "AI",
            "大语言模型（Large Language Model），用于理解和生成自然语言的模型",
        ),
        "ll.m" | "ll.m." | "l.l.m" | "l.l.m." => ("法律", "法学硕士（Master of Laws）"),
        "mcp" | "model context protocol" => (
            "AI",
            "模型上下文协议（MCP），连接 AI 模型与外部工具、数据源的开放标准协议",
        ),
        "agent" | "ai agent" | "agentic" => (
            "AI",
            "智能体（Agent），能自主规划步骤、调用工具并完成复杂任务的 AI 系统",
        ),
        "tool calling" | "function calling" => (
            "AI",
            "工具调用（函数调用），让大模型按结构化参数触发外部函数或接口",
        ),
        "transformer" => (
            "AI",
            "Transformer，基于自注意力机制的主流深度学习与大模型架构",
        ),
        "quantization" => (
            "AI",
            "量化，降低模型权重数值精度以减少显存占用并加速推理的技术",
        ),
        "lora" => (
            "AI",
            "LoRA（低秩适配），只训练少量新增参数来高效微调大模型的方法",
        ),
        "rlhf" => (
            "AI",
            "基于人类反馈的强化学习，用于让大模型输出更符合人类偏好与安全要求",
        ),
        "benchmark" | "benchmarks" => ("研发", "基准测试，用标准化数据集和指标评估系统或模型性能"),
        "embedding" | "embeddings" | "vector embedding" | "vector embeddings" => {
            ("AI", "嵌入，将文本、图像等表示为向量，也指得到的向量表示")
        }
        "word embedding" | "word embeddings" => ("AI", "词嵌入，用向量表示词语及其语义关系"),
        "prompt" | "prompts" => ("AI", "提示词，向模型提供的任务说明、问题或上下文"),
        "system prompt" | "system prompts" => {
            ("AI", "系统提示词，预先设定模型行为和任务规则的指令")
        }
        "token" | "tokens" => ("AI", "词元，模型处理文本时使用的基本单位"),
        "context window" | "context windows" => ("AI", "上下文窗口，模型一次能处理的词元范围"),
        "inference" => ("AI", "推理，使用训练好的模型对输入生成预测或回答"),
        "fine-tune" | "fine-tuning" | "fine tuning" | "finetuning" => {
            ("AI", "微调，在已有模型上继续训练以适应特定任务")
        }
        "rag" | "retrieval-augmented generation" | "retrieval augmented generation" => {
            ("AI", "检索增强生成，先检索相关资料，再让模型据此生成回答")
        }
        "hallucination" | "hallucinations" => {
            ("AI", "模型幻觉，模型生成了貌似可信却缺乏事实依据的内容")
        }
        _ => return None,
    };
    Some(Explanation {
        trait_name: format!("[{domain}]"),
        explains: vec![meaning.to_owned()],
    })
}

/// Curated tech/AI/workplace headwords for offline fuzzy "Did you mean?" suggestions.
pub(super) const SUGGESTION_HEADWORDS: &[&str] = &[
    "kubernetes",
    "docker",
    "microservice",
    "graphql",
    "grpc",
    "websocket",
    "webhook",
    "idempotent",
    "backpressure",
    "debounce",
    "throttle",
    "memoization",
    "hydration",
    "webassembly",
    "typescript",
    "monorepo",
    "worktree",
    "refactor",
    "postmortem",
    "canary",
    "sharding",
    "oauth",
    "cors",
    "csrf",
    "mcp",
    "agentic",
    "transformer",
    "quantization",
    "lora",
    "rlhf",
    "embedding",
    "hallucination",
    "standup",
    "pushback",
    "roadmap",
    "backlog",
    "stakeholder",
    "onboarding",
    "deliverable",
    "handoff",
    "takeaway",
    "workaround",
    "hotfix",
    "boilerplate",
    "deadlock",
    "benchmark",
    "latency",
    "throughput",
];
