use crate::error::{ClaudeSDKError, Result};
use crate::types::ClaudeAgentOptions;

pub fn validate_session_store_options(options: &ClaudeAgentOptions) -> Result<()> {
    if options.can_use_tool.is_some() && options.permission_prompt_tool_name.is_some() {
        return Err(ClaudeSDKError::Other(
            "can_use_tool callback cannot be used with permission_prompt_tool_name. \
             Please use one or the other."
                .to_string(),
        ));
    }

    if options
        .supported_dialog_kinds
        .as_ref()
        .is_some_and(|kinds| !kinds.is_empty())
        && options.on_user_dialog.is_none()
    {
        return Err(ClaudeSDKError::Other(
            "supported_dialog_kinds requires an on_user_dialog callback -- declaring dialog \
             kinds without a handler would park dialogs nothing can answer. Provide \
             on_user_dialog, or omit supported_dialog_kinds."
                .to_string(),
        ));
    }

    if let (Some(model), Some(fallback)) = (&options.model, &options.fallback_model) {
        if !model.is_empty() && model == fallback {
            return Err(ClaudeSDKError::Other(
                "Fallback model cannot be the same as the main model. \
                 Please specify a different model for fallback_model."
                    .to_string(),
            ));
        }
    }

    if options
        .managed_settings
        .as_ref()
        .is_some_and(|settings| !settings.is_object())
    {
        return Err(ClaudeSDKError::Other(
            "managed_settings must be a JSON object".to_string(),
        ));
    }

    let Some(store) = &options.session_store else {
        return Ok(());
    };

    if options.continue_conversation && options.resume.is_none() && !store.supports_list_sessions()
    {
        return Err(ClaudeSDKError::Other(
            "continue_conversation with session_store requires the store to implement list_sessions()"
                .to_string(),
        ));
    }

    if !options.persist_session {
        return Err(ClaudeSDKError::Other(
            "session_store cannot be used with persist_session = false: the store \
             mirrors local writes. To avoid keeping a local copy, set CLAUDE_CONFIG_DIR \
             in env to a new private directory and delete it when the session ends."
                .to_string(),
        ));
    }

    if options.enable_file_checkpointing {
        return Err(ClaudeSDKError::Other(
            "session_store cannot be combined with enable_file_checkpointing \
             (checkpoints are local-disk only and would diverge from the mirrored transcript)"
                .to_string(),
        ));
    }

    Ok(())
}
