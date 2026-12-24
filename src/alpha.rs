//! Alpha exports of the TS SDK (`@alpha` in sdk.d.ts; DECISIONS Q8): their
//! shape may change with the TS SDK.

mod fork_copy;
mod managed;
mod models;
pub(crate) mod netpath;
mod policy;
mod remote_control;
mod schema;
mod settings;
mod usage_stats;
mod warm;

pub use fork_copy::{
    copy_subagents_for_fork, copy_transcript_for_fork, ForkCopyOptions, ForkCopyPlan,
    ForkCopyResult,
};
pub use models::{match_denied_models, DeniedModelsMatch};
pub use policy::{MachinePolicySource, ReadRegistryPolicy, RegistryPolicy};
pub use remote_control::{
    load_remote_control_host, AbortSignal, ApiError, CancelTimer, EnvironmentCall,
    EnvironmentCalls, FolderOffer, FolderToolHost, MintAnswer, OpenAnswer, RemoteControlHost,
    SessionsWatch, SessionsWatchApi, SessionsWatchClock, SessionsWatchDeps, SessionsWatchEnd,
    SessionsWatchFrame, SessionsWatchListener, SessionsWatchState, SessionsWatchTiming,
    UnsafeIdError, WorkSecret, WorkSecretShapeError,
};
pub use settings::{
    filter_escalating_default_mode, resolve_settings, MachinePolicy, ManagedSettingsOverrideReport,
    ProvenanceEntry, ResolveSettingsOptions, ResolvedSettingSource, ResolvedSettings,
    ResolvedSettingsSource,
};
pub use usage_stats::{
    read_usage_stats, DailyActivity, DailyModelTokens, LongestSession, RecentDay, RecentUsage,
    UsageStats, UsageStatsOptions, UsageStatsTokens, UsageStreaks,
};
pub(crate) use warm::StartupHooks;
pub use warm::{
    prewarm, prewarm_with_transport, startup, startup_with_transport, ClaimError, ClaimInfo,
    ClaimOptions, SpareProcess, WarmQuery,
};
