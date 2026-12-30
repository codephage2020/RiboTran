//! Additional senses for short selections in meetings, product work and code.
//! Exact aliases keep these readings scoped to a word or a complete phrase.

use super::Explanation;

pub(super) fn lookup(query: &str) -> Option<Explanation> {
    let (domain, meaning) = match query {
        // Team communication.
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
        "budget" | "budgets" => ("项目", "预算，为项目预留的经费、时间或资源额度"),
        "over budget" | "over-budget" => ("项目", "超出预算"),
        "under budget" | "under-budget" => ("项目", "花费低于预算"),
        "eta" | "estimated time of arrival" => {
            ("职场", "预计到达时间。询问任务进度时也指预计完成时间")
        }
        "eod" | "end of day" | "end of the day" => ("职场", "当天结束，工作安排中常指下班前"),
        "ooo" | "out of office" | "out of the office" => {
            ("职场", "不在办公室，通常指因休假或外出暂时无法处理工作")
        }

        // Product planning and delivery.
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
        "user story" | "user stories" => ("产品", "用户故事，从用户角度描述需求及其价值"),
        "acceptance criteria" | "acceptance criterion" => {
            ("产品", "验收标准，判断需求是否完成的具体条件")
        }
        "mvp" | "minimum viable product" => {
            ("产品", "最小可行产品，用核心功能验证用户需求的产品版本")
        }
        "poc" | "proof of concept" | "proof-of-concept" => {
            ("研发", "概念验证，用小规模试验判断方案的可行性")
        }
        "okr" | "okrs" | "objectives and key results" => {
            ("管理", "目标与关键结果，用可衡量的结果跟踪目标进展")
        }
        "a/b test" | "a/b testing" | "ab test" => {
            ("产品", "A/B 测试，比较不同版本对同一指标的影响")
        }
        "ship" | "shipped" | "shipping" => ("研发", "发布产品或功能，向用户交付可用版本"),
        "go live" | "go-live" => ("研发", "正式上线，开始向用户提供服务"),
        "roll out" | "rollout" | "roll-out" => ("研发", "推出新功能或版本，常指分阶段上线"),
        "roll back" | "rollback" | "roll-back" => ("研发", "回滚，将系统或数据恢复到之前的状态"),

        // Engineering.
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
        "ci" | "continuous integration" => ("研发", "持续集成，频繁合并代码并自动构建和测试"),
        "ci/cd" | "ci cd" | "ci-cd" => ("研发", "持续集成与持续交付或持续部署"),
        "unit test" | "unit tests" | "unit testing" => {
            ("研发", "单元测试，单独验证函数或组件的行为")
        }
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
        "oauth" | "oauth2" | "oauth 2" | "oauth 2.0" | "oauth2.0" => {
            ("授权", "开放授权框架，让应用在获准的范围内代表用户访问资源")
        }
        "access token" | "access tokens" => ("授权", "访问令牌，调用服务时用来表明访问权限的凭据"),
        "latency" => ("研发", "延迟，从发出请求到获得响应所经历的时间"),
        "throughput" => ("研发", "吞吐量，系统在单位时间内处理的数据量或请求数"),

        // Machine learning.
        "llm" | "llms" | "large language model" | "large language models" => (
            "AI",
            "大语言模型（Large Language Model），用于理解和生成自然语言的模型",
        ),
        "ll.m" | "ll.m." | "l.l.m" | "l.l.m." => ("法律", "法学硕士（Master of Laws）"),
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
