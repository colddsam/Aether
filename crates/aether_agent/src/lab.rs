//! The tools that export games and test them on virtual devices. Both take minutes, so they run
//! in the background: a call waits for a while and then says how it is going, and another call
//! with the number of the job goes on waiting.

use std::path::Path;

use aether_build::{BuildTarget, ExportConfig, Exported};
use aether_core::{CommandBus, CommandSource};
use aether_vm::lab::{self, End, Job, Lab, Phase, Plan, State};
use aether_vm::setup::{Readiness, readiness};
use aether_vm::{DeviceProfile, TestResult};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::protocol::{AgentReply, AgentResult};

/// Shorter than typical time limits of clients.
const USUAL_WAIT: u32 = 50;
const LONGEST_WAIT: u32 = 900;
const LONGEST_TEST: u32 = 600;

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuildExportParams {
    /// One of windows-x64, linux-x64, linux-arm64, macos-universal, web-wasm, android-apk,
    /// android-aab (for Google Play) and ios-project. Required, except with `job`.
    #[serde(default)]
    pub target: Option<String>,
    /// Name of the game. Omit it to use the name of the scene's file.
    #[serde(default)]
    pub title: Option<String>,
    /// Such as 1.0.
    #[serde(default)]
    pub version: Option<String>,
    /// Identifies the app on phones and Macs, such as com.example.game.
    #[serde(default)]
    pub app_id: Option<String>,
    /// Go on waiting for this earlier job instead of starting one.
    #[serde(default)]
    pub job: Option<u32>,
    /// How long to wait for the result, up to 900 seconds (default 50).
    #[serde(default)]
    pub wait_seconds: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VmTestRunParams {
    /// Ids from vm_list_profiles. They are tested one after the other. Required, except with
    /// `job`.
    #[serde(default)]
    pub profiles: Vec<String>,
    /// How long each device measures, up to 600 seconds (default 20).
    #[serde(default)]
    pub seconds: Option<u32>,
    /// Go on waiting for this earlier job instead of starting one.
    #[serde(default)]
    pub job: Option<u32>,
    /// How long to wait for the result, up to 900 seconds (default 50).
    #[serde(default)]
    pub wait_seconds: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VmSetupParams {
    /// Ids from vm_list_profiles. Required, except with `job`.
    #[serde(default)]
    pub profiles: Vec<String>,
    /// Go on waiting for this earlier job instead of starting one.
    #[serde(default)]
    pub job: Option<u32>,
    /// How long to wait for the result, up to 900 seconds (default 50).
    #[serde(default)]
    pub wait_seconds: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListProfilesParams {}

#[derive(Clone, Debug)]
pub enum LabRequest {
    Export(BuildExportParams),
    Test(VmTestRunParams),
    SetUp(VmSetupParams),
}

impl LabRequest {
    pub(crate) fn wait_seconds(&self) -> u32 {
        let (Self::Export(BuildExportParams { wait_seconds, .. })
        | Self::Test(VmTestRunParams { wait_seconds, .. })
        | Self::SetUp(VmSetupParams { wait_seconds, .. })) = self;
        wait_seconds.unwrap_or(USUAL_WAIT).min(LONGEST_WAIT)
    }
}

/// Starts a job, or finds the one that is asked for. `file` is where the scene is saved.
pub fn handle(
    bus: &mut CommandBus,
    request: &LabRequest,
    file: Option<&Path>,
    lab: &mut Lab,
) -> AgentResult {
    let (tool, result) = match request {
        LabRequest::Export(params) => ("build_export", start_export(bus, params, file, lab)),
        LabRequest::Test(params) => ("vm_test_run", start_test(bus, params, file, lab)),
        LabRequest::SetUp(params) => ("vm_setup", start_setup(params, lab)),
    };
    match &result {
        Ok(_) => bus.note(CommandSource::Agent, tool, false),
        Err(error) => bus.note(CommandSource::Agent, format!("{tool} failed: {error}"), true),
    }
    result.map(AgentReply::Job)
}

fn earlier(lab: &Lab, id: u32) -> Result<Job, String> {
    let latest = lab.job().filter(|j| j.id() == id).cloned();
    latest.ok_or_else(|| format!("job {id} does not exist, or a later one has replaced it"))
}

fn saved(file: Option<&Path>) -> Result<(&Path, String), String> {
    let file = file.ok_or("the scene has to be saved first: ask the user to do that")?;
    let title = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Ok((file, title))
}

fn start_export(
    bus: &CommandBus,
    params: &BuildExportParams,
    file: Option<&Path>,
    lab: &mut Lab,
) -> Result<Job, String> {
    if let Some(id) = params.job {
        return earlier(lab, id);
    }
    let ids = || BuildTarget::ALL.map(BuildTarget::id).join(", ");
    let name = params.target.as_deref().unwrap_or_default();
    let target = BuildTarget::from_id(name)
        .ok_or_else(|| format!("target has to be one of {}, not {name:?}", ids()))?;
    let (file, title) = saved(file)?;
    let mut config = ExportConfig::new(target, params.title.as_ref().unwrap_or(&title), file);
    if let Some(title) = &params.title {
        config.title.clone_from(title);
    }
    config.version = params.version.clone().unwrap_or(config.version);
    config.app_id = params.app_id.clone().unwrap_or(config.app_id);
    lab.export(bus.document(), config)
}

fn start_test(
    bus: &CommandBus,
    params: &VmTestRunParams,
    file: Option<&Path>,
    lab: &mut Lab,
) -> Result<Job, String> {
    if let Some(id) = params.job {
        return earlier(lab, id);
    }
    let profiles = find_profiles(&params.profiles)?;
    let seconds = params.seconds.unwrap_or(20);
    if !(1..=LONGEST_TEST).contains(&seconds) {
        return Err(format!("seconds has to be from 1 to {LONGEST_TEST}"));
    }
    let (file, title) = saved(file)?;
    lab.test(bus.document(), Plan { file: file.to_owned(), title, profiles, seconds })
}

fn start_setup(params: &VmSetupParams, lab: &mut Lab) -> Result<Job, String> {
    match params.job {
        Some(id) => earlier(lab, id),
        None => lab.set_up(find_profiles(&params.profiles)?),
    }
}

fn find_profiles(ids: &[String]) -> Result<Vec<&'static DeviceProfile>, String> {
    let unknown = |id| format!("unknown profile {id:?}: see vm_list_profiles");
    ids.iter().map(|id| DeviceProfile::from_id(id).ok_or_else(|| unknown(id))).collect()
}

/// All profiles, with what is missing for them. Starts programs, so it takes a moment.
pub fn profiles() -> Value {
    let profiles: Vec<_> = DeviceProfile::ALL
        .iter()
        .map(|profile| {
            let mut value = json!(profile);
            let state = match readiness(profile) {
                Readiness::Ready => "ready",
                Readiness::NeedsSetup(needs) => {
                    value["download_megabytes"] = json!(needs.bytes() / 1_000_000);
                    value["user_must_accept_licence"] = json!(needs.licence);
                    value["windows_asks_for_permission"] = json!(needs.virtualization);
                    "needs setup"
                }
                Readiness::Obstacle(problem) => {
                    value["problem"] = json!(problem);
                    "unavailable"
                }
            };
            value["state"] = json!(state);
            value["target"] = json!(profile.target());
            value
        })
        .collect();
    json!({ "profiles": profiles })
}

/// How a job is going, or how it has ended, and pictures from the devices.
pub(crate) fn describe(job: &Job) -> (Result<Value, String>, Vec<Vec<u8>>) {
    job.read(|state| {
        let mut value = json!({ "job": job.id() });
        if let Some(exported) = &state.exported {
            value["export"] = about_export(exported);
        }
        if !state.runs.is_empty() {
            value["tests"] = state
                .runs
                .iter()
                .map(|run| match &run.result {
                    Some(result) => about_test(result),
                    None => json!({ "profile": run.profile.id, "phase": phase(run.phase) }),
                })
                .collect();
            let passed = |r: &lab::Run| r.result.as_ref().is_some_and(|r| r.passed);
            value["all_passed"] = json!(state.runs.iter().all(passed));
        }
        match &state.end {
            None => {
                value["status"] = json!("running");
                value["seconds"] = json!(job.seconds() as u32);
                value["doing"] = json!(state.status);
                if let Some((done, total)) = state.progress {
                    let megabytes = |bytes| bytes / 1_000_000;
                    value["downloaded_megabytes"] = json!([megabytes(done), megabytes(total)]);
                }
                value["latest_output"] = json!(latest(state, 5));
                value["next"] = json!("Call this tool again with only `job` to go on waiting.");
                // Pictures come with the final answer, not with each one.
                (Ok(value), Vec::new())
            }
            Some(End::Done) => {
                value["status"] = json!("done");
                let results = state.runs.iter().filter_map(|r| r.result.as_ref());
                (Ok(value), results.filter_map(|r| r.screenshot.clone()).collect())
            }
            Some(End::Failed(reason)) => (Err(reason.clone()), Vec::new()),
            Some(End::Cancelled) => (Err("the user cancelled it".to_owned()), Vec::new()),
        }
    })
}

fn latest(state: &State, count: usize) -> Vec<&String> {
    state.log.iter().skip(state.log.len().saturating_sub(count)).collect()
}

const fn phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Waiting => "waiting",
        Phase::SettingUp => "setting up",
        Phase::Building => "building",
        Phase::Testing => "testing",
        Phase::Finished => "finished",
    }
}

fn about_export(exported: &Exported) -> Value {
    let mut value = json!(exported);
    value["megabytes"] = json!((exported.bytes as f64 / 1e5).round() / 10.0);
    value
}

fn about_test(result: &TestResult) -> Value {
    let mut value = json!(result);
    let Some(fields) = value.as_object_mut() else { return value };
    // One line per second would drown the rest.
    fields.remove("samples");
    if result.passed {
        fields.remove("log");
    }
    fields.insert("has_screenshot".to_owned(), json!(result.screenshot.is_some()));
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_checked_before_anything_starts() {
        let (mut bus, mut lab) = (CommandBus::default(), Lab::default());
        let export = |target: &str| BuildExportParams {
            target: Some(target.to_owned()),
            ..BuildExportParams::default()
        };
        let test = |id: &str, seconds| VmTestRunParams {
            profiles: vec![id.to_owned()],
            seconds: Some(seconds),
            ..VmTestRunParams::default()
        };
        let file = Path::new("a/b.aether");
        for (request, file, reason) in [
            (LabRequest::Export(BuildExportParams::default()), Some(file), "windows-x64"),
            (LabRequest::Export(export("amiga")), Some(file), "\"amiga\""),
            (LabRequest::Export(export("web-wasm")), None, "saved first"),
            (LabRequest::Export(BuildExportParams { job: Some(0), ..export("") }), None, "job 0"),
            (
                LabRequest::Export(BuildExportParams {
                    title: Some("../x".to_owned()),
                    ..export("web-wasm")
                }),
                Some(file),
                "file name",
            ),
            (LabRequest::Test(VmTestRunParams::default()), Some(file), "at least one"),
            (LabRequest::SetUp(VmSetupParams::default()), None, "at least one"),
            (
                LabRequest::SetUp(VmSetupParams {
                    profiles: vec!["toaster".to_owned()],
                    ..VmSetupParams::default()
                }),
                None,
                "\"toaster\"",
            ),
            (LabRequest::Test(test("toaster", 5)), Some(file), "\"toaster\""),
            (LabRequest::Test(test("web-desktop-webgpu", 0)), Some(file), "1 to 600"),
            (LabRequest::Test(test("web-desktop-webgpu", 5)), None, "saved first"),
        ] {
            let error = handle(&mut bus, &request, file, &mut lab).unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert!(lab.job().is_none());
        }
        assert_eq!(LabRequest::Test(VmTestRunParams::default()).wait_seconds(), USUAL_WAIT);
    }

    #[test]
    fn results_are_short_unless_something_failed() {
        let mut result = TestResult { passed: true, ..TestResult::default() };
        result.log.push("Booting".to_owned());
        result.samples.push(Default::default());
        let value = about_test(&result);
        assert!(value.get("samples").is_none() && value.get("log").is_none());
        result.passed = false;
        assert_eq!(about_test(&result)["log"], json!(["Booting"]));
    }
}
