//! The monitor widget's numbers: a built-in plugin (docs/builtin-plugins.md). Its widget asks for a sample with
//! the command `sample`; only system-wide counters are read, never a list of processes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use duolo_plugin_api::protocol::{CommandRunParams, ErrorCode, InitializeResult};
use duolo_plugin_api::{HostApi, NativeEntry, NativePlugin, PluginError};
use serde::Serialize;
use serde_json::Value;
use sysinfo::System;

pub const PLUGIN_ID: &str = "duolo.monitor";
const SAMPLE: &str = "sample";
/// Counters change slowly; asking more often returns the last sample.
const FRESH: Duration = Duration::from_secs(1);

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry { id: PLUGIN_ID.into(), manifest: None, make: Arc::new(|| Box::new(Monitor::default())) }
}

/// CPU use in percent, and memory in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Sample {
    pub cpu: f32,
    pub used: u64,
    pub total: u64,
}

#[derive(Default)]
struct Monitor {
    system: Option<System>,
    previous: Option<(Instant, Sample)>,
}

impl Monitor {
    fn sample(&mut self) -> Sample {
        if let Some((at, value)) = self.previous {
            if at.elapsed() < FRESH {
                return value;
            }
        }
        let system = self.system.get_or_insert_with(System::new);
        system.refresh_cpu_usage();
        system.refresh_memory();
        let value = Sample { cpu: system.global_cpu_usage(), used: system.used_memory(), total: system.total_memory() };
        self.previous = Some((Instant::now(), value));
        value
    }
}

impl NativePlugin for Monitor {
    fn activate(&mut self, _host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        Ok(InitializeResult { commands: vec![SAMPLE.into()], hooks: vec![], events: vec![] })
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        if params.command != SAMPLE {
            return Err(PluginError::new(ErrorCode::UnknownMethod, params.command));
        }
        serde_json::to_value(self.sample()).map_err(|e| PluginError::new(ErrorCode::CommandFailed, e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHost;
    impl HostApi for NoHost {
        fn call(&self, _: &str, _: Value) -> Result<Value, PluginError> {
            unreachable!("the monitor asks Duolo for nothing")
        }
    }

    fn run(plugin: &mut Monitor, command: &str) -> Result<Value, PluginError> {
        plugin.command(CommandRunParams { command: command.into(), task: None, agent: None, args: vec![] })
    }

    #[test]
    fn samples_memory_and_reuses_a_fresh_sample() {
        let mut plugin = Monitor::default();
        plugin.activate(Arc::new(NoHost)).unwrap();
        let first = run(&mut plugin, SAMPLE).unwrap();
        assert!(first["total"].as_u64().unwrap() > 0);
        assert!(first["used"].as_u64().unwrap() <= first["total"].as_u64().unwrap());
        assert_eq!(run(&mut plugin, SAMPLE).unwrap(), first, "within a second the same sample");
        assert!(run(&mut plugin, "processes").is_err());
    }
}
