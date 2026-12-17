//! Alpha exports of the TS SDK (`@alpha` in sdk.d.ts; DECISIONS Q8): their
//! shape may change with the TS SDK.

mod models;
mod policy;
// Until resolve_settings (settings.rs) calls parse_settings_document.
#[allow(dead_code)]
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
