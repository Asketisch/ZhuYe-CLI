//! `zhuye-cli pipeline` —— 运行 DAG 流水线与团队四阶段预设流水线。

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use tokio_util::sync::CancellationToken;
use zhuye_llm::ModelRegistry;
use zhuye_pipeline::{FailurePolicy, Pipeline, PipelineContext, PipelineReport};
use zhuye_protocol::ThreadId;
use zhuye_subagent::SubAgentFactory;
use zhuye_task::{FileTaskStore, FileTeamStore, TaskManager, TeamFile};
use zhuye_tools::ToolRegistry;

/// CLI 场景下通过标准输入交互式确认人工审批门控节点。
struct StdinHumanGate;

#[async_trait::async_trait]
impl zhuye_pipeline::pipeline::HumanGateCallback for StdinHumanGate {
    async fn approve(&self, node: &str, message: &str) -> bool {
        eprint!("⏸ human gate [{node}]: {message} [y/N] ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_err() {
            return false;
        }
        matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    }
}

/// `zhuye-cli pipeline run -c <pipeline.toml> --topic <t> ...`
pub async fn run(
    config: &Path,
    topic: &str,
    failure_policy: Option<&str>,
    output: Option<&Path>,
    raw_inputs: &[String],
) -> anyhow::Result<()> {
    let inputs = parse_inputs(raw_inputs)?;
    let toml_src = std::fs::read_to_string(config)
        .with_context(|| format!("read pipeline config {}", config.display()))?;
    let manager = build_manager()?;
    let teams = manager.list_teams().await.context("list_teams")?;
    let team_index: HashMap<String, TeamFile> =
        teams.into_iter().map(|t| (t.name.clone(), t)).collect();

    let mut pipeline = build_pipeline_from_toml(&toml_src, &team_index)?;
    if let Some(fp) = failure_policy {
        let policy = FailurePolicy::parse(fp).map_err(|e| anyhow!("{e}"))?;
        pipeline = pipeline.with_failure_policy(policy);
    }

    let manager_arc = Arc::new(manager);
    let factory = Arc::new(build_factory(Arc::clone(&manager_arc)).await?);
    let ctx = PipelineContext {
        topic: topic.to_string(),
        inputs,
        factory,
        manager: manager_arc,
        cancel: CancellationToken::new(),
        human_gate: Some(Arc::new(StdinHumanGate)),
    };
    let report = pipeline
        .run(ctx)
        .await
        .map_err(|e| anyhow!("pipeline run failed: {e}"))?;

    print_and_save_report(&report, output)?;
    if report.status == "failed" {
        bail!("pipeline finished with status 'failed'");
    }
    Ok(())
}

/// `zhuye-cli pipeline team <name> --topic <t>` —— 跑团队四阶段预设流水线。
pub async fn run_team(team_name: &str, topic: &str) -> anyhow::Result<()> {
    let manager = Arc::new(build_manager()?);
    let factory = Arc::new(build_factory(Arc::clone(&manager)).await?);
    let cancel = CancellationToken::new();
    let report =
        zhuye_pipeline::run_team_pipeline(manager, team_name, topic.to_string(), factory, cancel)
            .await
            .map_err(|e| anyhow!("team pipeline failed: {e}"))?;
    let has_failed = report.nodes.iter().any(|n| n.status != "success");
    println!(
        "Team pipeline '{team_name}' completed: {} ({} ms)",
        report.status, report.total_elapsed_ms
    );
    for node in &report.nodes {
        println!(
            "  - {}: {} ({} ms){}",
            node.name,
            node.status,
            node.elapsed_ms,
            node.error
                .as_deref()
                .map(|e| format!(" — {e}"))
                .unwrap_or_default()
        );
    }
    if has_failed || report.status == "failed" {
        bail!("team pipeline finished with status '{}'", report.status);
    }
    Ok(())
}

fn print_and_save_report(report: &PipelineReport, output: Option<&Path>) -> anyhow::Result<()> {
    println!(
        "Pipeline '{}' completed: {} ({} ms, policy={})",
        report.topic, report.status, report.total_elapsed_ms, report.failure_policy
    );
    for node in &report.nodes {
        println!(
            "  - {}: {} ({} ms){}",
            node.name,
            node.status,
            node.elapsed_ms,
            node.error
                .as_deref()
                .map(|e| format!(" — {e}"))
                .unwrap_or_default()
        );
    }
    if let Some(out_path) = output {
        let json = serde_json::to_string_pretty(report)?;
        zhuye_fs::write_atomic(out_path, json.as_bytes())
            .with_context(|| format!("write report {}", out_path.display()))?;
        println!("Report written to {}", out_path.display());
    }
    Ok(())
}

fn parse_inputs(raw: &[String]) -> anyhow::Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    for item in raw {
        let Some((k, v)) = item.split_once('=') else {
            bail!("invalid --input '{item}': expected KEY=VALUE");
        };
        if k.trim().is_empty() {
            bail!("invalid --input '{item}': key cannot be empty");
        }
        map.insert(k.to_string(), v.to_string());
    }
    Ok(map)
}

async fn build_factory(_manager: Arc<TaskManager>) -> anyhow::Result<SubAgentFactory> {
    let cfg = zhuye_config::load_default();
    let registry = Arc::new(ModelRegistry::new());
    cfg.apply_to_registry(&registry)
        .map_err(|e| anyhow!("build provider from config: {e}"))?;
    let model = zhuye_config::resolve_model_spec(&cfg, &registry)
        .await
        .map_err(|e| anyhow!("resolve model: {e}"))?
        .unwrap_or_else(|| "openai/gpt-4o".to_string());
    let parent_tools = Arc::new(ToolRegistry::default());
    Ok(SubAgentFactory::new(
        ThreadId::new(),
        model,
        registry,
        None,
        parent_tools,
        CancellationToken::new(),
        None,
    ))
}

fn build_pipeline_from_toml(
    toml_src: &str,
    team_index: &HashMap<String, TeamFile>,
) -> anyhow::Result<Pipeline> {
    Pipeline::from_toml(toml_src, |label, runner, params| {
        zhuye_pipeline::nodes::default_runner_for(label, runner, params, |team_name| {
            match team_index.get(team_name) {
                Some(t) => Some(t.clone()),
                None => {
                    eprintln!(
                        "warn: pipeline node '{label}' requires team '{team_name}' (use `zhuye-cli task team create`)"
                    );
                    None
                }
            }
        })
    })
    .map_err(Into::into)
}

fn build_manager() -> anyhow::Result<TaskManager> {
    let task_store =
        FileTaskStore::with_default_home().map_err(|e| anyhow!("FileTaskStore init: {e}"))?;
    let team_store =
        FileTeamStore::with_default_home().map_err(|e| anyhow!("FileTeamStore init: {e}"))?;
    Ok(TaskManager::new(Arc::new(task_store), Arc::new(team_store)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_inputs_and_shell_pipeline() {
        let m = parse_inputs(&["audience=engineers".into(), "x=a=b".into()]).unwrap();
        assert_eq!(m.get("audience").map(String::as_str), Some("engineers"));
        assert_eq!(m.get("x").map(String::as_str), Some("a=b"));
        assert!(parse_inputs(&["nokey".into()]).is_err());

        let toml = r#"
[nodes.build]
runner = "shell"

[nodes.build.params]
command = "echo ok"
"#;
        let p = build_pipeline_from_toml(toml, &HashMap::new()).unwrap();
        assert_eq!(p.node_count(), 1);
    }
}
