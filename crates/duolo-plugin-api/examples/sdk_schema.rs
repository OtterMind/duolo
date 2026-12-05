//! Emits the public wire types used by the TypeScript SDK.
use duolo_plugin_api::{protocol::*, CommandResult, Overview};
use schemars::r#gen::SchemaGenerator;

fn main() {
    let mut generator = SchemaGenerator::default();
    macro_rules! export {
        ($($ty:ty),+ $(,)?) => {
            $(generator.subschema_for::<$ty>();)+
        };
    }
    export!(
        Overview,
        CommandResult,
        InitializeParams,
        InitializeResult,
        EventParams,
        CommandRunParams,
        TaskCreateBefore,
        AgentPromptBefore,
        HookRunParams,
        HookDecision,
        ScheduleFireParams,
        LocaleChangedParams,
        EventsSinceParams,
        ExecuteParams,
        TerminalOpenParams,
        TerminalWriteParams,
        StorageKey,
        StorageSetParams,
        StorageValue,
        StorageKeys,
        NotifyParams,
        LogParams,
        ActionStateParams,
        ErrorCode,
        ToolCallParams,
        BotToolRunParams,
        GrantsGetParams,
        ProjectGrants,
        TaskGrants,
        GrantSetParams,
        GrantInheritParams,
        SecretSetParams,
        SecretValue,
    );
    println!("{}", serde_json::to_string(&generator.into_root_schema_for::<Overview>()).unwrap());
}
