//! Alpha exports of the TS SDK (`@alpha` in sdk.d.ts; DECISIONS Q8): their
//! shape may change with the TS SDK.

mod fork_copy;
mod managed;
mod models;
pub(crate) mod netpath;
mod policy;
mod schema;
mod settings;
mod warm;

pub use fork_copy::{
    copy_subagents_for_fork, copy_transcript_for_fork, ForkCopyOptions, ForkCopyPlan,
    ForkCopyResult,
};
pub use models::{match_denied_models, DeniedModelsMatch};
pub use policy::{MachinePolicySource, ReadRegistryPolicy, RegistryPolicy};
pub use settings::{
    filter_escalating_default_mode, resolve_settings, MachinePolicy, ManagedSettingsOverrideReport,
    ProvenanceEntry, ResolveSettingsOptions, ResolvedSettingSource, ResolvedSettings,
    ResolvedSettingsSource,
};
pub(crate) use warm::StartupHooks;
pub use warm::{
    prewarm, prewarm_with_transport, startup, startup_with_transport, ClaimError, ClaimInfo,
    ClaimOptions, SpareProcess, WarmQuery,
};
