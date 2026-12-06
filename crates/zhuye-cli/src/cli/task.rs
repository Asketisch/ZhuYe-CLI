//! `zhuye-cli task` 与 `zhuye-cli task team` —— 直连 `TaskManager` 的任务与团队管理。

use std::sync::Arc;
use std::time::SystemTime;

use anyhow::{Context, anyhow};
use zhuye_task::model::{Task, TaskStatus, TeamFile};
use zhuye_task::{FileTaskStore, FileTeamStore, TaskError, TaskManager, TaskPatch};

use super::util::truncate_chars;

fn build_manager() -> anyhow::Result<TaskManager> {
    let task_store =
        FileTaskStore::with_default_home().map_err(|e| anyhow!("FileTaskStore init: {e}"))?;
    let team_store =
        FileTeamStore::with_default_home().map_err(|e| anyhow!("FileTeamStore init: {e}"))?;
    Ok(TaskManager::new(Arc::new(task_store), Arc::new(team_store)))
}

fn zhuye_home() -> anyhow::Result<std::path::PathBuf> {
    zhuye_config::data_dir().ok_or_else(|| anyhow!("HOME unset"))
}

/// 列出全部或指定列表下的任务。
pub async fn ls(list: Option<&str>, include_deleted: bool) -> anyhow::Result<()> {
    let m = build_manager()?;
    let lists = if let Some(l) = list {
        vec![l.to_string()]
    } else {
        discover_lists(&m)?
    };
    if lists.is_empty() {
        println!("(no task lists under ~/.zhuye/tasks/)");
        return Ok(());
    }
    println!(
        "{:<6}  {:<40}  {:<14}  {:<14}  list",
        "id", "subject", "status", "owner"
    );
    let mut any = false;
    for l in &lists {
        let tasks = m
            .list_tasks(l, include_deleted)
            .await
            .with_context(|| format!("list_tasks({l})"))?;
        for t in tasks {
            any = true;
            println!(
                "{:<6}  {:<40}  {:<14}  {:<14}  {}",
                t.id,
                truncate_chars(&t.subject, 40),
                t.status,
                t.owner.as_deref().unwrap_or("-"),
                t.list_id,
            );
        }
    }
    if !any {
        println!("(no tasks found)");
    }
    Ok(())
}

/// 显示单条任务详情。
pub async fn show(list: &str, task_id: u32) -> anyhow::Result<()> {
    let m = build_manager()?;
    let t = m
        .get_task(&list.into(), task_id, true)
        .await
        .map_err(|e| match e {
            TaskError::NotFound { .. } => anyhow!("task not found: list={list} id={task_id}"),
            other => anyhow!("get_task failed: {other}"),
        })?;
    print_task_detail(&t);
    Ok(())
}

/// 创建任务。
pub async fn create(
    subject: &str,
    description: &str,
    list: &str,
    active_form: Option<&str>,
) -> anyhow::Result<()> {
    if subject.trim().is_empty() {
        return Err(anyhow!("--subject cannot be empty"));
    }
    let m = build_manager()?;
    let task = m
        .create_task(
            &list.into(),
            subject.to_string(),
            description.to_string(),
            active_form.map(String::from),
            None,
            serde_json::Value::Null,
        )
        .await
        .map_err(|e| anyhow!("create_task failed: {e}"))?;
    println!("Created task #{} (list: {})", task.id, task.list_id);
    Ok(())
}

/// 更新任务状态或标题。
pub async fn update(
    task_id: u32,
    list: &str,
    status: Option<&str>,
    subject: Option<&str>,
) -> anyhow::Result<()> {
    let mut patch = TaskPatch::default();
    if let Some(s) = status {
        patch.status = Some(parse_status(s)?);
    }
    if let Some(s) = subject {
        if s.trim().is_empty() {
            return Err(anyhow!("--subject cannot be empty"));
        }
        patch.subject = Some(s.to_string());
    }
    if patch.status.is_none() && patch.subject.is_none() {
        return Err(anyhow!("no-op update; pass --status or --subject"));
    }
    let m = build_manager()?;
    let outcome = m
        .update_task(&list.into(), task_id, patch)
        .await
        .map_err(|e| match e {
            TaskError::NotFound { .. } => anyhow!("task not found: list={list} id={task_id}"),
            other => anyhow!("update_task failed: {other}"),
        })?;
    println!(
        "Task #{} updated. Fields: {}",
        outcome.task.id,
        if outcome.updated_fields.is_empty() {
            "(none)".to_string()
        } else {
            outcome.updated_fields.join(", ")
        }
    );
    if let Some((from, to)) = outcome.status_change {
        println!("  status: {from} → {to}");
    }
    Ok(())
}

/// 物理删除任务文件。
pub async fn stop(list: &str, task_id: u32) -> anyhow::Result<()> {
    let m = build_manager()?;
    m.delete_task(&list.into(), task_id)
        .await
        .map_err(|e| match e {
            TaskError::NotFound { .. } => anyhow!("task not found: list={list} id={task_id}"),
            other => anyhow!("delete_task failed: {other}"),
        })?;
    println!("Stopped task #{task_id} (list: {list})");
    Ok(())
}

/// 清空整个 team / list 任务目录。
pub fn purge(team: Option<&str>, list: Option<&str>, yes: bool) -> anyhow::Result<()> {
    let target = team
        .or(list)
        .ok_or_else(|| anyhow!("specify --team <name> or --list <id>"))?;
    let dir = zhuye_home()?.join("tasks").join(target);
    if !dir.exists() {
        println!("(nothing to purge at {})", dir.display());
        return Ok(());
    }
    if !yes {
        eprint!("Purge all tasks under {}? [y/N] ", dir.display());
        std::io::Write::flush(&mut std::io::stderr()).ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok();
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("aborted");
            return Ok(());
        }
    }
    std::fs::remove_dir_all(&dir).with_context(|| format!("remove_dir_all {}", dir.display()))?;
    println!("Purged tasks for '{target}'");
    Ok(())
}

fn build_subagent_factory() -> zhuye_subagent::SubAgentFactory {
    use tokio_util::sync::CancellationToken;
    use zhuye_llm::ModelRegistry;
    use zhuye_tools::ToolRegistry;

    let registry = Arc::new(ModelRegistry::new());
    let parent_tools = Arc::new(ToolRegistry::default());
    zhuye_subagent::SubAgentFactory::new(
        zhuye_protocol::ThreadId::new(),
        String::from("openai/gpt-4o"),
        registry,
        None,
        parent_tools,
        CancellationToken::new(),
        None,
    )
}

/// 同步团队成员 spec 到 `SubAgentFactory` 并展示结果。
pub async fn team_sync(list_specs_only: bool) -> anyhow::Result<()> {
    let m = build_manager()?;
    let factory = build_subagent_factory();
    let count = m
        .sync_team_specs(&factory)
        .await
        .map_err(|e| anyhow!("sync_team_specs failed: {e}"))?;

    if list_specs_only {
        let pairs = factory.list_specs();
        if pairs.is_empty() {
            println!("(no dynamic specs; sync injected {count} member spec(s) from teams)");
            return Ok(());
        }
        println!("{:<24}  name", "role");
        for (role, name) in pairs {
            println!("{role:<24}  {name}");
        }
        return Ok(());
    }

    println!("Synced {count} team member spec(s) into SubAgentFactory.dynamic_specs.");
    let pairs = factory.list_specs();
    if !pairs.is_empty() {
        println!("Active specs ({}):", pairs.len());
        for (role, name) in pairs {
            println!("  {role} → {name}");
        }
    }
    Ok(())
}

/// 列出全部团队。
pub async fn team_ls() -> anyhow::Result<()> {
    let m = build_manager()?;
    let teams = m.list_teams().await.context("list_teams")?;
    if teams.is_empty() {
        println!("(no teams under ~/.zhuye/teams/)");
        return Ok(());
    }
    println!("{:<24}  {:<18}  {:<8}  members", "name", "lead", "count");
    for t in &teams {
        let names: Vec<&str> = t.members.iter().map(|m| m.name.as_str()).collect();
        println!(
            "{:<24}  {:<18}  {:<8}  {}",
            t.name,
            t.lead_agent_id,
            t.members.len(),
            names.join(", "),
        );
    }
    Ok(())
}

/// 查看单个团队详情。
pub async fn team_show(name: &str) -> anyhow::Result<()> {
    let m = build_manager()?;
    let t = m.get_team(name).await.map_err(|e| match e {
        TaskError::TeamNotFound(_) => anyhow!("team '{name}' not found"),
        other => anyhow!("get_team failed: {other}"),
    })?;
    print_team_detail(&t);
    Ok(())
}

/// 创建仅包含 team-lead 的新团队。
pub async fn team_create(name: &str, description: Option<&str>) -> anyhow::Result<()> {
    let lead = zhuye_task::lead_agent_id_for(name);
    let now = SystemTime::now();
    let t = TeamFile {
        name: name.into(),
        description: description.map(String::from),
        lead_agent_id: lead,
        lead_session_id: None,
        members: vec![zhuye_task::model::TeamMemberSpec {
            agent_id: format!("team-lead@{name}"),
            name: "team-lead".into(),
            role: "team-lead".into(),
            model: None,
            system_prompt:
                "You are the team lead. Coordinate team members and own the team-level task list."
                    .into(),
            allowed_tools: vec![],
            color: None,
            joined_at: now,
            session_id: None,
            subscriptions: vec![],
        }],
        created_at: now,
    };
    let m = build_manager()?;
    m.upsert_team(t.clone())
        .await
        .map_err(|e| anyhow!("upsert_team failed: {e}"))?;
    println!(
        "Team '{}' created ({} members, lead: {}).",
        t.name,
        t.members.len(),
        t.lead_agent_id
    );
    Ok(())
}

/// 物理删除团队定义文件（不删除其任务文件）。
pub async fn team_delete(name: &str, yes: bool) -> anyhow::Result<()> {
    let m = build_manager()?;
    let prior = m.get_team(name).await.ok();
    let Some(prior) = prior else {
        return Err(anyhow!("team '{name}' not found"));
    };
    if !yes {
        eprint!(
            "delete team '{name}' ({} members)? [y/N] ",
            prior.members.len()
        );
        std::io::Write::flush(&mut std::io::stderr()).ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("aborted");
            return Ok(());
        }
    }
    m.delete_team(name)
        .await
        .map_err(|e| anyhow!("delete_team failed: {e}"))?;
    println!(
        "Team '{}' deleted (was {} members; tasks not removed — use `zhuye-cli task purge --team {}`).",
        name,
        prior.members.len(),
        name
    );
    Ok(())
}

fn discover_lists(_m: &TaskManager) -> anyhow::Result<Vec<String>> {
    let base = zhuye_home()?.join("tasks");
    if !base.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&base).with_context(|| format!("read_dir {}", base.display()))? {
        let entry = entry?;
        if !entry.file_type().ok().is_some_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with('.') {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

fn parse_status(s: &str) -> anyhow::Result<TaskStatus> {
    match s.to_lowercase().as_str() {
        "pending" => Ok(TaskStatus::Pending),
        "in_progress" | "in-progress" | "inprogress" => Ok(TaskStatus::InProgress),
        "completed" | "done" => Ok(TaskStatus::Completed),
        "deleted" => Ok(TaskStatus::Deleted),
        other => Err(anyhow!(
            "unknown status '{other}'; accepted: pending | in_progress | completed | deleted"
        )),
    }
}

fn print_task_detail(t: &Task) {
    println!("Task #{}  (list: {})", t.id, t.list_id);
    println!("  subject      : {}", t.subject);
    println!("  description  : {}", t.description);
    println!("  status       : {}", t.status);
    println!(
        "  owner        : {}",
        t.owner.as_deref().unwrap_or("(unassigned)")
    );
    println!(
        "  active_form  : {}",
        t.active_form.as_deref().unwrap_or("(none)")
    );
    println!("  blocks       : {:?}", t.blocks);
    println!("  blocked_by   : {:?}", t.blocked_by);
    if let Some(p) = &t.output_path {
        println!("  output_path  : {}", p.display());
    }
    println!(
        "  created_at   : {:?}",
        t.created_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    );
    println!(
        "  updated_at   : {:?}",
        t.updated_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    );
}

fn print_team_detail(t: &TeamFile) {
    println!("Team '{}'", t.name);
    println!(
        "  description  : {}",
        t.description.as_deref().unwrap_or("(none)")
    );
    println!("  lead         : {}", t.lead_agent_id);
    println!("  members      : {}", t.members.len());
    for (i, m) in t.members.iter().enumerate() {
        println!(
            "    [{}] agent_id={:<24}  role={:<14}  model={}",
            i,
            m.agent_id,
            m.role,
            m.model.as_deref().unwrap_or("(default)"),
        );
    }
    println!(
        "  created_at   : {:?}",
        t.created_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::util::test_home::lock_home;
    use tempfile::TempDir;

    #[test]
    fn parse_status_validates_inputs() {
        assert_eq!(parse_status("in-progress").unwrap(), TaskStatus::InProgress);
        assert_eq!(parse_status("done").unwrap(), TaskStatus::Completed);
        assert!(parse_status("bogus").is_err());
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn task_and_team_crud_round_trip() {
        let home = TempDir::new().unwrap();
        let _guard = lock_home(home.path());

        create("write tests", "add unit tests", "sess-1", None)
            .await
            .unwrap();
        update(1, "sess-1", Some("in_progress"), None)
            .await
            .unwrap();
        show("sess-1", 1).await.unwrap();
        ls(Some("sess-1"), false).await.unwrap();
        stop("sess-1", 1).await.unwrap();
        purge(Some("sess-1"), None, true).unwrap();

        team_create("rocket", Some("Build rocket")).await.unwrap();
        team_show("rocket").await.unwrap();
        team_sync(true).await.unwrap();
        team_delete("rocket", true).await.unwrap();
    }
}
