//! Public constant lists of TS `sdk.d.ts` (values from the 0.3.350 bundle).

/// Names of built-in tools, as permission rules, hook matchers, `tools` and
/// `disallowed_tools` spell them (TS `BUILTIN_TOOL_NAMES`, alpha). Not every
/// tool: the `tools` of a session's `system/init` message lists what it has.
pub const BUILTIN_TOOL_NAMES: &[&str] = &[
    "Agent",
    "Artifact",
    "AskUserQuestion",
    "Bash",
    "ClaudeDesign",
    "CronCreate",
    "CronDelete",
    "CronList",
    "Edit",
    "EndConversation",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "Glob",
    "Grep",
    "ListAgents",
    "ListMcpResourcesTool",
    "LSP",
    "Monitor",
    "NotebookEdit",
    "OfferChromeSetup",
    "PowerShell",
    "Projects",
    "propose_skills",
    "PushNotification",
    "Read",
    "ReadMcpResourceDirTool",
    "ReadMcpResourceTool",
    "ReadNotifications",
    "RemoteTrigger",
    "ReportFindings",
    "ScheduleWakeup",
    "SendFeedback",
    "SendMessage",
    "SendUserFile",
    "SendUserMessage",
    "SetGoal",
    "ShareOnboardingGuide",
    "ShowOnboardingRolePicker",
    "Skill",
    "SubagentHandback",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskStop",
    "TaskUpdate",
    "TodoWrite",
    "ToolSearch",
    "WaitForMcpServers",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "Write",
];

/// Former tool names that rules, matchers, `tools` and `disallowed_tools`
/// still accept, each with the tool's current name (TS
/// `LEGACY_TOOL_NAME_ALIASES`, alpha), as `(former, current)` pairs.
pub const LEGACY_TOOL_NAME_ALIASES: &[(&str, &str)] = &[
    ("Task", "Agent"),
    ("KillShell", "TaskStop"),
    ("KillBash", "TaskStop"),
    ("ListPeers", "ListAgents"),
    ("Brief", "SendUserMessage"),
    ("ListMcpResources", "ListMcpResourcesTool"),
    ("ReadMcpResource", "ReadMcpResourceTool"),
    ("ReadMcpResourceDir", "ReadMcpResourceDirTool"),
    ("ProposeGoal", "SetGoal"),
];

/// `SessionEnd` hook reasons (TS `EXIT_REASONS`).
pub const EXIT_REASONS: &[&str] = &["clear", "resume", "logout", "prompt_input_exit", "other"];

/// Error-text prefixes of an exhausted usage limit (TS
/// `USAGE_LIMIT_ERROR_PREFIXES`, alpha).
pub const USAGE_LIMIT_ERROR_PREFIXES: &[&str] = &[
    "You've hit your",
    "You've reached your",
    "You're out of usage credits",
    "Your org is out of usage · add funds to continue",
    "Your org is out of usage · contact your admin",
    "Your seat type doesn't include usage credits",
    "Your seat type doesn't include usage",
    "Your usage allocation has been disabled by your admin",
    "Your group's usage limit is set to $0",
    "Fable 5 requires usage credits",
    "You're out of extra usage",
    "Your seat type doesn't include extra usage",
];

/// Error-text prefixes of an org policy on the usage-limit path: show them as
/// org-disabled, not as a usage limit (TS `ORG_POLICY_LIMIT_PREFIXES`, alpha).
pub const ORG_POLICY_LIMIT_PREFIXES: &[&str] = &["This service is disabled for your org"];

/// Warning-text prefixes of a nearly used-up limit (TS
/// `USAGE_WARNING_PREFIXES`, alpha).
pub const USAGE_WARNING_PREFIXES: &[&str] = &["You've used", "You're close to"];

/// Notice-text prefixes of a switch to usage credits (TS
/// `USAGE_TRANSITION_PREFIXES`, alpha).
pub const USAGE_TRANSITION_PREFIXES: &[&str] = &[
    "You're now using usage credits",
    "You're now using your usage allocation",
    "Now using your usage allocation",
    "Now using usage credits",
    "Now using credits",
    "You're now using extra usage",
    "Now using extra usage",
];
