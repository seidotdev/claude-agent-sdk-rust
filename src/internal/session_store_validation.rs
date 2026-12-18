use crate::error::{ClaudeSDKError, Result};
use crate::types::ClaudeAgentOptions;

/// The option checks TS makes before it spawns the CLI, in its order: `vU`
/// (session store, `pse`), then the argv builder (`canUseTool` with
/// `permissionPromptToolName`, fallback model). Messages are TS's.
pub fn validate_session_store_options(options: &ClaudeAgentOptions) -> Result<()> {
    let fail = |message: &str| Err(ClaudeSDKError::Other(message.to_string()));
    let store = options.session_store.as_ref();

    if store.is_some() && !options.persist_session {
        return fail(
            "sessionStore cannot be used with persistSession: false -- the storage adapter \
             requires local writes to mirror from. To avoid keeping a local copy, pass env: { \
             ...process.env, CLAUDE_CONFIG_DIR: dir }, where dir is a new private directory such \
             as fs.mkdtempSync(path.join(os.tmpdir(), 'claude-')), and delete dir when the query \
             ends.",
        );
    }

    // TS `pse`.
    if options
        .supported_dialog_kinds
        .as_ref()
        .is_some_and(|kinds| !kinds.is_empty())
        && options.on_user_dialog.is_none()
    {
        return fail(
            "supportedDialogKinds requires an onUserDialog callback -- declaring dialog kinds \
             without a handler would park dialogs nothing can answer. Provide onUserDialog, or \
             omit supportedDialogKinds.",
        );
    }

    // `continue && !resume`: an empty `resume` is falsy.
    if store.is_some_and(|store| !store.supports_list_sessions())
        && options.continue_conversation
        && options.resume.as_deref().unwrap_or_default().is_empty()
    {
        return fail(
            "Options.continue with sessionStore requires store.listSessions to be implemented",
        );
    }

    if store.is_some() && options.enable_file_checkpointing {
        return fail(
            "enableFileCheckpointing is not yet supported with sessionStore (backup blobs are \
             not mirrored, so rewindFiles() fails after a store-backed resume).",
        );
    }

    // Not in TS, whose type allows only an object here.
    if options
        .managed_settings
        .as_ref()
        .is_some_and(|settings| !settings.is_object())
    {
        return fail("managed_settings must be a JSON object");
    }

    if options.can_use_tool.is_some() && options.permission_prompt_tool_name.is_some() {
        return fail(
            "canUseTool callback cannot be used with permissionPromptToolName. Please use one or \
             the other.",
        );
    }

    if let (Some(model), Some(fallback)) = (&options.model, &options.fallback_model) {
        if !fallback.is_empty() && !model.is_empty() && model == fallback {
            return fail(
                "Fallback model cannot be the same as the main model. Please specify a different \
                 model for fallbackModel option.",
            );
        }
    }

    Ok(())
}
