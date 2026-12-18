//! Alpha exports of the TS SDK (`@alpha` in sdk.d.ts; DECISIONS Q8): their
//! shape may change with the TS SDK.

mod managed;
mod models;
#[cfg(unix)]
pub(crate) mod netpath;
mod policy;
mod schema;
mod settings;
mod warm;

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
