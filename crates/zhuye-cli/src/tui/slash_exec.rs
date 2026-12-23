//! TUI slash 命令单一穷举分发与本地执行器。
//!
//! 统一承接 `crate::slash::ParsedSlashCommand`，消除双通道拷贝与假绿分支。

use super::key_router::TerminalOps;
use super::overlay;
use super::submission::{
    emit_op, spawn_submission, spawn_user_text_submission, submit_prompt_action,
};
use crate::adapter::{self, UiEvent, UiEventKind, UiHistoryItem};
use crate::events::{LocalConfirm, LocalOverlay, LoopState, UiState};
use crate::history_render;
use crate::slash::{
    CommandStatus, EffortArg, GoalArg, LoopArg, ModeArg, ParsedSlashCommand, ParsedSlashDetail,
    PromptSlashAction, RawArg, SlashCommandId, SplitArg, help_lines, spec_of,
};
use crate::views::transcript_pager::TranscriptPager;
use std::env;
use std::sync::Arc;
use tokio::sync::mpsc;
use zhuye_core::AgentThread;
use zhuye_protocol::Submission;

/// 统一输出未接入分发命令的兜底提示（顶部守卫与匹配尾部共用，避免生产 panic）。
fn push_unimplemented_notice(state: &mut UiState, name: &str, has_args: bool) {
    let suffix = if has_args { "（带参数）" } else { "" };
    state.history.push(UiHistoryItem::Notice(format!(
        "/{name}: 此命令{suffix}在当前构建中尚未接入分发"
    )));
}

/// 单一穷举执行已解析的 `ParsedSlashCommand`；返回 `Ok(true)` 表示应退出 TUI。
pub(crate) fn execute_slash<T: TerminalOps>(
    parsed: ParsedSlashCommand,
    state: &mut UiState,
    guard: &mut T,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) -> anyhow::Result<bool> {
    let spec = spec_of(parsed.id);
    if matches!(spec.status, CommandStatus::Unimplemented) {
        push_unimplemented_notice(state, spec.name, parsed.raw_args.is_some());
        return Ok(false);
    }

    match parsed.id {
        SlashCommandId::Model => match parsed.raw_args {
            None => spawn_model_catalog_listing(state, event_tx),
            Some(model) => {
                let outcome = match (state.model_registry.as_ref(), state.zhuye_config.as_ref()) {
                    (Some(reg), Some(cfg)) => match resolve_model_switch(reg, cfg, &model) {
                        Some(spec_str) => {
                            thread.config().set_model(spec_str.clone());
                            state.status_model = Some(spec_str.clone());
                            format!("/model: switched to '{spec_str}' (effective next turn).")
                        }
                        None => {
                            format!(
                                "/model: '{model}' 不可用(provider 无匹配客户端);保持当前模型。"
                            )
                        }
                    },
                    _ => format!("/model: 未加载模型注册表 / 配置,无法切换到 '{model}'。"),
                };
                state.history.push(UiHistoryItem::Notice(outcome));
            }
        },
        SlashCommandId::Permissions => {
            emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
        }
        SlashCommandId::Vim => {
            let now_enabled = state.composer.toggle_vim_enabled();
            state.vim_enabled = now_enabled;
            let msg = if now_enabled {
                "Vim mode enabled — composer now in NORMAL. Press i to enter INSERT."
            } else {
                "Vim mode disabled — composer back to standard editing."
            };
            state.history.push(UiHistoryItem::Notice(msg.into()));
        }
        SlashCommandId::Skills => {
            if matches!(
                parsed.raw_args.as_deref().map(str::trim),
                Some("reload" | "rescan")
            ) {
                rescan_skills_and_extensions(state, thread, event_tx);
            } else {
                overlay::open_skills_hub(state);
            }
        }
        SlashCommandId::Hooks => handle_hooks_slash(state, parsed.raw_args.as_deref()),
        SlashCommandId::Rewind => overlay::open_rewind_select(state),
        SlashCommandId::Compact => submit_compact(state, thread, event_tx, parsed.raw_args),
        SlashCommandId::Plan => match parsed.raw_args {
            Some(task) => emit_op(thread, event_tx, zhuye_protocol::Op::EnterPlanMode { task }),
            None => state.history.push(UiHistoryItem::Notice(
                "/plan: usage: /plan <task description>  (e.g. /plan refactor auth module)".into(),
            )),
        },
        SlashCommandId::Goal => {
            if let ParsedSlashDetail::Goal(goal_arg) = parsed.detail {
                match goal_arg {
                    GoalArg::Show => {
                        let text = match thread.goal_snapshot() {
                            Some(gs) => crate::views::goal_state_view::format_goal_state(&gs),
                            None => "/goal: 当前无活跃目标。用法:/goal <objective>".to_string(),
                        };
                        state.history.push(UiHistoryItem::Notice(text));
                    }
                    GoalArg::Clear => {
                        let goal_enabled = state.plugin_capabilities.as_ref().is_none_or(|caps| {
                            caps.profile.is_empty()
                                || caps.active_plugins.iter().any(|p| p == "goal-mode")
                        });
                        emit_op(thread, event_tx, zhuye_protocol::Op::ExitGoalMode);
                        if goal_enabled {
                            state
                                .history
                                .push(UiHistoryItem::Notice("/goal: Goal mode cleared.".into()));
                        }
                    }
                    GoalArg::Enter {
                        goal,
                        verify_command,
                        token_budget,
                    } => {
                        let goal_enabled = state.plugin_capabilities.as_ref().is_none_or(|caps| {
                            caps.profile.is_empty()
                                || caps.active_plugins.iter().any(|p| p == "goal-mode")
                        });
                        let mut notice = String::from("/goal: Goal mode entered.");
                        if let Some(cmd) = &verify_command {
                            notice.push_str(&format!(" (verify: {cmd})"));
                        }
                        if let Some(b) = token_budget {
                            notice.push_str(&format!(" (budget: {b} tokens)"));
                        }
                        emit_op(
                            thread,
                            event_tx,
                            zhuye_protocol::Op::EnterGoalMode {
                                goal,
                                verify_command,
                                token_budget,
                            },
                        );
                        if goal_enabled {
                            state.history.push(UiHistoryItem::Notice(notice));
                        }
                    }
                    GoalArg::InvalidUsage => {
                        state.history.push(UiHistoryItem::Notice(
                            crate::views::goal_state_view::GOAL_USAGE.to_string(),
                        ));
                    }
                }
            }
        }
        SlashCommandId::Loop => {
            if let ParsedSlashDetail::Loop(loop_arg) = parsed.detail {
                match loop_arg {
                    LoopArg::MissingUsage => state.history.push(UiHistoryItem::Notice(
                        "/loop: usage: /loop <secs> <cmd>  (e.g. /loop 30 /status)  /loop stop to cancel".into(),
                    )),
                    LoopArg::InvalidInterval(first) => state.history.push(UiHistoryItem::Notice(
                        format!("/loop: invalid interval '{first}'. Use /loop <secs> <cmd> (secs must be >= 1)"),
                    )),
                    LoopArg::MissingCommand => state.history.push(UiHistoryItem::Notice(
                        "/loop: missing command. Use /loop <secs> <cmd>".into(),
                    )),
                    LoopArg::Stop => {
                        if let Some(prev) = state.loop_state.take() {
                            state.history.push(UiHistoryItem::Notice(format!(
                                "/loop: stopped (was: {} every {}s)",
                                prev.command, prev.interval_secs
                            )));
                        } else {
                            state.history.push(UiHistoryItem::Notice(
                                "/loop: no active loop to stop".into(),
                            ));
                        }
                    }
                    LoopArg::Schedule {
                        interval_secs,
                        command,
                    } => {
                        let next_fire =
                            std::time::Instant::now() + std::time::Duration::from_secs(interval_secs);
                        if let Some(prev) = state.loop_state.replace(LoopState {
                            interval_secs,
                            command: command.clone(),
                            next_fire,
                        }) {
                            state.history.push(UiHistoryItem::Notice(format!(
                                "/loop: replaced previous ({} every {}s) with new ({} every {}s)",
                                prev.command, prev.interval_secs, command, interval_secs
                            )));
                        } else {
                            state.history.push(UiHistoryItem::Notice(format!(
                                "/loop: started — running `{}` every {}s. /loop stop to cancel.",
                                command, interval_secs
                            )));
                        }
                    }
                }
            }
        }
        SlashCommandId::Side | SlashCommandId::Btw => {
            handle_side_slash(state, thread, event_tx, parsed.raw_args);
        }
        SlashCommandId::Diff => overlay::open_diff_overlay(state),
        SlashCommandId::Status => push_status_notice(state, thread, event_tx),
        SlashCommandId::Usage => {
            let input = state.context_usage.last_input_tokens.unwrap_or(0);
            let cached = state.context_usage.last_cached_tokens.unwrap_or(0);
            let window = state
                .context_usage
                .window_size
                .map(|w| format!(" / window: {} tokens", w))
                .unwrap_or_default();
            state.history.push(UiHistoryItem::Notice(format!(
                "/usage: input: {} tokens, cached: {} tokens{}",
                input, cached, window
            )));
        }
        SlashCommandId::Mcp => {
            if matches!(parsed.raw_args.as_deref(), Some("verbose" | "config")) {
                state
                    .history
                    .push(UiHistoryItem::Notice(format_configured_mcp_servers()));
            } else {
                let lines = crate::picker::mcp_overlay::load_mcp_status(&state.mcp_servers);
                let mut pager = TranscriptPager::new(lines);
                pager.title = crate::picker::mcp_overlay::OVERLAY_TITLE.into();
                state.overlay = Some(LocalOverlay::Transcript(pager));
            }
        }
        SlashCommandId::Lsp => {
            state
                .history
                .push(UiHistoryItem::Notice(format_lsp_diagnostics(state)));
        }
        SlashCommandId::Todo => {
            state
                .history
                .push(UiHistoryItem::Notice(format_todo_checklist(thread)));
        }
        SlashCommandId::Plugins => overlay::open_plugin_overlay(state),
        SlashCommandId::Prompt => {
            if let ParsedSlashDetail::Prompt(action) = parsed.detail {
                if matches!(action, PromptSlashAction::Picker) {
                    overlay::open_prompt_picker(state, thread);
                } else {
                    submit_prompt_action(thread, action.into_protocol());
                }
            }
        }
        SlashCommandId::Quit | SlashCommandId::Exit => {
            state
                .history
                .push(UiHistoryItem::Notice("/exit: Exiting...".into()));
            return Ok(true);
        }
        SlashCommandId::Ps => {
            let tasks = thread.background_tasks().snapshot();
            state.history.push(UiHistoryItem::Notice(format_ps_notice(
                &state.bg_tasks,
                &tasks,
            )));
        }
        SlashCommandId::Stop => {
            stop_background_tasks(thread, event_tx, state, parsed.raw_args.as_deref());
        }
        SlashCommandId::Clear => {
            state.confirm = Some(LocalConfirm::Clear);
            state.history.push(UiHistoryItem::Notice(
                "⚠ Clear scrollback? This will erase all conversation history. [Y]es / [N]o".into(),
            ));
        }
        SlashCommandId::MultiAgents => {
            if state.agents.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/subagents: 当前无活跃子 agent。任务派发的子 agent 会出现在这里。".into(),
                ));
            } else {
                let mut lines = String::from("/subagents: 活跃子 agent 列表\n");
                for a in &state.agents {
                    lines.push_str(&format!("  • {} — {}\n", a.id, a.label));
                }
                state.history.push(UiHistoryItem::Notice(lines));
            }
        }
        SlashCommandId::Help => {
            let lines = help_lines();
            state.overlay = Some(LocalOverlay::Transcript(TranscriptPager::new(lines)));
        }
        SlashCommandId::Mode => {
            if let ParsedSlashDetail::Mode(mode_arg) = parsed.detail {
                match mode_arg {
                    ModeArg::Cycle => {
                        emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
                    }
                    ModeArg::Set(mode) => {
                        emit_op(
                            thread,
                            event_tx,
                            zhuye_protocol::Op::SetPermissionMode { mode },
                        );
                    }
                    ModeArg::Unknown(arg) => {
                        state.history.push(UiHistoryItem::Notice(format!(
                            "/mode: unknown mode '{arg}'. Try: auto(默认) / prompt(Ask) / plan;已弃用: accept_edits / bubble / deny / bypass(仍可直达)"
                        )));
                    }
                }
            }
        }
        SlashCommandId::Cost => {
            if let Some(cost) = state.context_usage.total_cost_usd {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/cost: Session cost — ${:.4} USD",
                    cost
                )));
            } else {
                state.history.push(UiHistoryItem::Notice(
                    "/cost: No cost data available for this session.".into(),
                ));
            }
        }
        SlashCommandId::Tasks => overlay::open_tasks_overlay(state),
        SlashCommandId::Effort => {
            if let ParsedSlashDetail::Effort(effort_arg) = parsed.detail {
                match effort_arg {
                    EffortArg::Missing => state.history.push(UiHistoryItem::Notice(
                        "/effort: usage: /effort <low|medium|high>".into(),
                    )),
                    EffortArg::Set(effort) => {
                        emit_op(
                            thread,
                            event_tx,
                            zhuye_protocol::Op::SetEffort {
                                effort: effort.to_mirror(),
                            },
                        );
                        state.history.push(UiHistoryItem::Notice(format!(
                            "/effort: reasoning effort set to {}.",
                            effort.as_str()
                        )));
                    }
                    EffortArg::Unknown(arg) => state.history.push(UiHistoryItem::Notice(format!(
                        "/effort: unknown effort '{arg}'. Try: low / medium / high"
                    ))),
                }
            }
        }
        SlashCommandId::ExitPlan => emit_op(thread, event_tx, zhuye_protocol::Op::ExitPlanMode),
        SlashCommandId::Split => {
            if let ParsedSlashDetail::Split(split_arg) = parsed.detail {
                match split_arg {
                    SplitArg::Open => overlay::open_split_overlay(state),
                    SplitArg::Close => {
                        if matches!(state.overlay, Some(LocalOverlay::Split(_))) {
                            state.overlay = None;
                            guard.leave_alt_screen()?;
                            state
                                .history
                                .push(UiHistoryItem::Notice("/split: split view closed.".into()));
                        } else {
                            state
                                .history
                                .push(UiHistoryItem::Notice("/split: no split view open.".into()));
                        }
                    }
                    SplitArg::InvalidArg(other) => {
                        state.history.push(UiHistoryItem::Notice(format!(
                            "/split: unknown argument '{other}'. Usage: /split [on|off]"
                        )));
                    }
                }
            }
        }
        // ── D 类 10 条命令与 Phase 3b 转正命令（/ref、/rm-session 已并入 Mention/Delete 别名） ──
        SlashCommandId::Retry => {
            let Some(last) = state.history.iter().rev().find_map(|item| match item {
                UiHistoryItem::User(t) => Some(t.clone()),
                _ => None,
            }) else {
                state.history.push(UiHistoryItem::Notice(
                    "/retry: no previous user prompt to retry.".into(),
                ));
                return Ok(false);
            };
            state
                .history
                .push(UiHistoryItem::Notice("↻ retrying last prompt…".into()));
            state.history.push(UiHistoryItem::User(last.clone()));
            spawn_user_text_submission(thread, event_tx, &state.plugin_runtime, last);
        }
        SlashCommandId::Think => {
            let now = !state.show_thinking;
            state.show_thinking = now;
            state.history.push(UiHistoryItem::Notice(format!(
                "Thinking blocks: {}",
                if now { "shown" } else { "hidden" }
            )));
        }
        SlashCommandId::Version => show_version(state),
        SlashCommandId::Doctor => run_doctor(state),
        SlashCommandId::History => {
            let n = match parsed.detail {
                ParsedSlashDetail::OptionalCount(n) => n.unwrap_or(10),
                _ => 10,
            };
            show_input_history(state, n);
        }
        SlashCommandId::Files => show_git_files(state),
        SlashCommandId::Branch => show_branch(state, parsed.raw_args.as_deref()),
        SlashCommandId::Image => {
            overlay::open_image_picker(state);
            if let Some(a) = parsed.raw_args {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/image: Picker opened (arg: {a})."
                )));
            } else {
                state.history.push(UiHistoryItem::Notice(
                    "/image: Picker opened (Esc to close, ↑↓ to navigate, Enter to attach).".into(),
                ));
            }
        }
        SlashCommandId::Checkpoint => {
            overlay::open_checkpoint_overlay(state);
            state.history.push(UiHistoryItem::Notice(
                "/checkpoint: Overlay opened (Esc/q to close, c create, r rewind).".into(),
            ));
        }
        SlashCommandId::Traces => {
            let lines = crate::picker::traces_overlay::load_recent_traces();
            let mut pager = TranscriptPager::new(lines);
            pager.title = format!(
                "{} (Esc / Ctrl+T to close · /traces)",
                crate::picker::traces_overlay::OVERLAY_TITLE
            );
            state.overlay = Some(LocalOverlay::Transcript(pager));
        }
        SlashCommandId::Ide => {
            state
                .history
                .push(UiHistoryItem::Notice(format_ide_snapshot(state)));
        }
        SlashCommandId::Keymap => {
            overlay::open_keymap_picker(state);
            state.history.push(UiHistoryItem::Notice(
                "/keymap: Picker opened (Esc to close；仅当前会话生效，display only).".into(),
            ));
        }
        SlashCommandId::Review => {
            let prompt = parsed
                .raw_args
                .unwrap_or_else(|| "Please review my current changes and find issues.".to_string());
            state.history.push(UiHistoryItem::User(prompt.clone()));
            spawn_submission(thread, event_tx, Submission::user_input(prompt));
        }
        SlashCommandId::Rename => {
            if let Some(n) = parsed.raw_args {
                match state.session_id {
                    Some(tid) => {
                        let base = zhuye_rollout::path::default_base();
                        if matches!(
                            std::fs::symlink_metadata(&base),
                            Err(ref e) if e.kind() == std::io::ErrorKind::NotFound
                        ) {
                            let _ = std::fs::create_dir_all(&base);
                        }
                        match zhuye_rollout::index::rename_session(&base, tid, &n) {
                            Ok(()) => state.history.push(UiHistoryItem::Notice(format!(
                                "/rename: renamed current session → '{n}'."
                            ))),
                            Err(e) => state
                                .history
                                .push(UiHistoryItem::Error(format!("/rename: failed: {e}"))),
                        }
                    }
                    None => state.history.push(UiHistoryItem::Error(
                        "/rename: current session id unavailable.".into(),
                    )),
                }
            } else {
                let entries = overlay::load_session_entries(state.session_id);
                overlay::open_session_overlay(state, entries);
                state.history.push(UiHistoryItem::Notice(
                    "/rename: Open session overlay.".into(),
                ));
            }
        }
        SlashCommandId::New => {
            overlay::open_session_overlay(state, Vec::new());
            state.history.push(UiHistoryItem::Notice(
                "/new: Open session overlay (use Ctrl+C to cancel).".into(),
            ));
        }
        SlashCommandId::Archive => {
            state.confirm = Some(LocalConfirm::Archive);
            state.history.push(UiHistoryItem::Notice(
                "Archive current session? Renames it with '[archived]' prefix, then exits. (y/n)"
                    .into(),
            ));
        }
        SlashCommandId::Delete => {
            state.confirm = Some(LocalConfirm::Delete);
            state.history.push(UiHistoryItem::Notice(
                "Permanently delete current session files and exit? This cannot be undone. (y/n)"
                    .into(),
            ));
        }
        SlashCommandId::Resume => {
            let entries = overlay::load_session_entries(state.session_id);
            if let Some(target_id) = parsed.raw_args.as_deref() {
                if entries.iter().any(|s| s.id == target_id) {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "↩ To resume '{target_id}': exit and run `zhuye-cli --resume {target_id}` (or `-c` for the latest session)."
                    )));
                } else {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/resume: session '{target_id}' not found in rollout index (overlay opened)."
                    )));
                }
            } else {
                state.history.push(UiHistoryItem::Notice(
                    "/resume: listing sessions. Pick one, then exit and `zhuye-cli --resume <id>`."
                        .into(),
                ));
            }
            overlay::open_session_overlay(state, entries);
        }
        SlashCommandId::Fork => {
            if let Some(n) = parsed.raw_args {
                if !overlay::open_fork_select_with_name(state, Some(n.clone())) {
                    let entries = overlay::load_session_entries(state.session_id);
                    overlay::open_session_overlay(state, entries);
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/fork: no turns in current session yet — session overlay opened (requested branch '{n}')."
                    )));
                } else {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/fork: select turn to fork into branch '{n}' (Enter confirms, Esc cancels)."
                    )));
                }
            } else {
                overlay::open_fork_select(state);
            }
        }
        SlashCommandId::Init => {
            let prompt = "Create an AGENTS.md file with project instructions for ZhuYe.";
            state.history.push(UiHistoryItem::User(prompt.to_string()));
            spawn_submission(thread, event_tx, Submission::user_input(prompt.to_string()));
        }
        SlashCommandId::Copy => {
            let n = match parsed.detail {
                ParsedSlashDetail::OptionalCount(n) => n,
                _ => None,
            };
            copy_reply_n(n, state);
        }
        SlashCommandId::Raw => {
            if let ParsedSlashDetail::Raw(raw_arg) = parsed.detail {
                match raw_arg {
                    RawArg::Toggle | RawArg::Set(_) => {
                        let now = match raw_arg {
                            RawArg::Set(v) => v,
                            _ => !state.raw_output,
                        };
                        state.raw_output = now;
                        state.history.push(UiHistoryItem::Notice(format!(
                            "Raw output mode: {}",
                            if now { "ON" } else { "OFF" }
                        )));
                    }
                    RawArg::InvalidUsage => {
                        state.history.push(UiHistoryItem::Notice(
                            "/raw: usage: /raw [on|off] (omit to toggle)".into(),
                        ));
                    }
                }
            }
        }
        SlashCommandId::Mention => {
            let text = match parsed.raw_args {
                Some(p) => format!("@{p} "),
                None => "@".to_string(),
            };
            state.composer.handle_paste(text);
        }
        SlashCommandId::Statusline => {
            overlay::open_statusline_picker(state);
            state.history.push(UiHistoryItem::Notice(
                "/statusline: Picker opened (Esc to close, Tab section, Enter toggle；仅当前会话生效，display only).".into(),
            ));
        }
        SlashCommandId::Theme => match parsed.raw_args.as_deref() {
            None | Some("picker") => {
                overlay::open_theme_picker(state, None);
                state.history.push(UiHistoryItem::Notice(
                    "/theme: Open theme picker (Esc to close；仅当前会话生效，display only)."
                        .into(),
                ));
            }
            Some("ls") => {
                state.history.push(UiHistoryItem::Notice(
                        "/theme: Available themes: dark, light, no-color (open picker for selection；仅当前会话生效，display only)."
                            .into(),
                    ));
                overlay::open_theme_picker(state, None);
            }
            Some(name) => {
                overlay::open_theme_picker(state, Some(name));
                state.history.push(UiHistoryItem::Notice(format!(
                    "/theme: Highlighted '{name}' in picker (仅当前会话生效，display only)."
                )));
            }
        },
        SlashCommandId::Personality => {
            let arg = parsed.raw_args;
            let action = match arg.as_deref() {
                None => zhuye_protocol::PromptAction::List,
                Some(name) => zhuye_protocol::PromptAction::Switch {
                    layer: Some(personality_layer_name(name)),
                },
            };
            submit_prompt_action(thread, action);
            let msg = match arg.as_deref() {
                None => "/personality: querying prompt layers — available + active layers follow as a notice.".to_string(),
                Some(name) => format!(
                    "/personality: requested layer '{}' — engine rescanned the prompt library; the layer focuses only once the engine honors the switch slot (see /prompt list for available + active layers).",
                    personality_layer_name(name)
                ),
            };
            state.history.push(UiHistoryItem::Notice(msg));
        }
        SlashCommandId::Memories => {
            state
                .history
                .push(UiHistoryItem::Notice(format_memories_slash(
                    state,
                    parsed.raw_args.as_deref(),
                )));
        }
        SlashCommandId::Agent => {
            handle_agent_slash(state, thread, event_tx, parsed.raw_args);
        }
        SlashCommandId::DebugConfig => open_debug_config_pager(state),
        SlashCommandId::Title => handle_title_slash(state, parsed.raw_args),
        // 以上列举完所有 CommandStatus != Unimplemented 及已转正的命令；
        // 其余未接入变体已由函数顶部的 `CommandStatus::Unimplemented` 守卫处理。
        SlashCommandId::ElevateSandbox
        | SlashCommandId::SandboxReadRoot
        | SlashCommandId::Experimental
        | SlashCommandId::AutoReview
        | SlashCommandId::Import
        | SlashCommandId::App
        | SlashCommandId::Pets
        | SlashCommandId::Apps
        | SlashCommandId::Logout
        | SlashCommandId::Feedback
        | SlashCommandId::Rollout
        | SlashCommandId::TestApproval
        | SlashCommandId::MemoryDrop
        | SlashCommandId::MemoryUpdate => {
            push_unimplemented_notice(state, spec.name, parsed.raw_args.is_some());
        }
    }
    Ok(false)
}

/// `/status` 的共享渲染入口。
pub(crate) fn push_status_notice(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    let model = state.status_model.clone().unwrap_or_else(|| {
        env::var("ZHUYE_MODEL_DISPLAY")
            .or_else(|_| env::var("OPENAI_MODEL"))
            .or_else(|_| env::var("ANTHROPIC_MODEL"))
            .unwrap_or_else(|_| "zhuye".to_string())
    });
    let cwd = env::current_dir()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| ".".to_string());
    let branch =
        history_render::statusline::detect_git_branch().unwrap_or_else(|| "(none)".to_string());
    let vim = if state.vim_enabled { "ON" } else { "OFF" };
    let cost = state
        .context_usage
        .total_cost_usd
        .map(|c| format!("${:.4}", c))
        .unwrap_or_else(|| "N/A".to_string());
    let tokens = state
        .context_usage
        .last_input_tokens
        .map(|t| format!("{} tokens", t))
        .unwrap_or_else(|| "N/A".to_string());
    let context_window = state
        .context_usage
        .window_size
        .map(|w| format!("{} tokens", w))
        .unwrap_or_else(|| "N/A".to_string());
    let hit_model = state
        .context_usage
        .last_model
        .clone()
        .unwrap_or_else(|| "N/A".to_string());
    let sandbox = zhuye_sandbox::OsSandbox::from_env().status_line();
    let (profile_label, routing_on, smart_switch_on, coord_on, bg_watch_on) = state
        .zhuye_config
        .as_ref()
        .map_or(("standard".to_string(), true, true, false, true), |c| {
            let profile = state
                .plugin_capabilities
                .as_ref()
                .filter(|caps| !caps.profile.is_empty())
                .and_then(|caps| caps.profile.parse::<zhuye_protocol::PluginProfile>().ok())
                .unwrap_or(c.plugins.profile);
            let mr = zhuye_plugin::bundled_plugin_enabled_with_profile(
                "model-routing",
                profile,
                &c.plugins.enabled_plugins,
                &c.plugins.disabled_plugins,
            );
            let ss = zhuye_plugin::bundled_plugin_enabled_with_profile(
                "smart-switch",
                profile,
                &c.plugins.enabled_plugins,
                &c.plugins.disabled_plugins,
            );
            let co = zhuye_task::coordinator::CoordinatorConfig::from_env_or_config(
                c.coordinator
                    .as_ref()
                    .unwrap_or(&zhuye_config::CoordinatorSection::default()),
            )
            .enabled;
            let bw = zhuye_plugin::bundled_plugin_enabled_with_profile(
                "background-watch",
                profile,
                &c.plugins.enabled_plugins,
                &c.plugins.disabled_plugins,
            );
            (profile.as_str().to_string(), mr, ss, co, bw)
        });
    let flag = |b: bool| if b { "on" } else { "off" };
    let bg_active = state
        .bg_tasks
        .iter()
        .filter(|t| !t.status.is_terminal())
        .count();

    let status = format!(
        "/status:\n  model: {model}\n  hit model: {hit_model}\n  cwd: {cwd}\n  git: {branch}\n  mode: {}\n  vim: {vim}\n  cost: {cost}\n  tokens: {tokens}\n  context window: {context_window}\n  sandbox: {sandbox}\n  plugins: profile={profile_label}\n  routing: model-routing={} · smart-switch={} · coordinator={}\n  background: watch={} · active={bg_active}\n  busy: {}",
        state.permission_mode.as_str(),
        flag(routing_on),
        flag(smart_switch_on),
        flag(coord_on),
        flag(bg_watch_on),
        state.busy,
    );
    state.history.push(UiHistoryItem::Notice(status));
    if !state.context_usage.per_model.is_empty() {
        let mut detail = String::from("per-model usage:");
        for m in &state.context_usage.per_model {
            detail.push_str(&format!(
                "\n  {} · {} call(s) · {} input token(s)",
                m.model, m.calls, m.input_tokens
            ));
        }
        state.history.push(UiHistoryItem::Notice(detail));
    }
    if let Some(comp) =
        history_render::statusline::format_composition(&state.context_usage.composition)
    {
        state.history.push(UiHistoryItem::Notice(comp));
    }
    emit_op(thread, event_tx, zhuye_protocol::Op::QueryGuardStats);
}

fn copy_reply_n(n: Option<usize>, state: &mut UiState) {
    let agent_replies: Vec<String> = adapter::agent_replies_in_order(&state.history);
    if agent_replies.is_empty() {
        state
            .history
            .push(UiHistoryItem::Notice("/copy: no agent reply yet.".into()));
        return;
    }

    if n.is_none()
        && agent_replies.len() > 1
        && let Some(overlay) = crate::picker::copy_history::populate_from_history(&state.history)
    {
        state.overlay = Some(LocalOverlay::CopyHistory(overlay));
        state.history.push(UiHistoryItem::Notice(format!(
            "/copy: choose from {} replies (↑↓ · Enter copy · Esc cancel)",
            agent_replies.len()
        )));
        return;
    }

    let idx = n.unwrap_or(agent_replies.len()).saturating_sub(1);
    let Some(text) = agent_replies.get(idx) else {
        state.history.push(UiHistoryItem::Notice(format!(
            "/copy: only {} agent replies available; /copy {} out of range.",
            agent_replies.len(),
            idx + 1
        )));
        return;
    };
    match crate::tui_core::clipboard_copy::copy_to_clipboard(text) {
        Ok(lease) => {
            state.clipboard_lease = lease;
            state.history.push(UiHistoryItem::Notice(format!(
                "/copy: copied reply #{} ({} chars) to clipboard.",
                idx + 1,
                text.chars().count()
            )));
        }
        Err(e) => {
            state
                .history
                .push(UiHistoryItem::Notice(format!("/copy failed: {e}")));
        }
    }
}

fn show_version(state: &mut UiState) {
    let version = env!("CARGO_PKG_VERSION");
    let git_sha = std::process::Command::new("git")
        .args(["rev-parse", "--short", "--quiet", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let target = env::consts::ARCH;
    let os = env::consts::OS;
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "rustc unavailable".to_string());
    let msg = format!(
        "/version: ZhuYe-CLI v{version}\n  git: {git_sha}\n  target: {target}-{os}\n  {rustc}"
    );
    state.history.push(UiHistoryItem::Notice(msg));
}

fn run_doctor(state: &mut UiState) {
    let mut lines: Vec<String> = vec!["/doctor: ZhuYe-CLI environment check".into()];
    let git_ok = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    lines.push(format!(
        "  • git: {}",
        if git_ok { "OK" } else { "NOT FOUND" }
    ));
    let in_repo = std::process::Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);
    lines.push(format!(
        "  • git repo: {}",
        if in_repo { "yes" } else { "no" }
    ));
    let cwd = env::current_dir().ok();
    let cwd_writable = cwd
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| !m.permissions().readonly())
        .unwrap_or(false);
    lines.push(format!(
        "  • cwd writable: {}",
        if cwd_writable { "yes" } else { "no" }
    ));
    lines.push("  • zhuye-protocol: Op::Compact available".into());
    lines.push("  • plan mode: supported (--plan-mode, /plan, /exit-plan)".into());
    lines.push("  • permission mode: supported (/mode, Shift+Tab)".into());
    state.history.push(UiHistoryItem::Notice(lines.join("\n")));
}

fn show_input_history(state: &mut UiState, n: usize) {
    use std::collections::VecDeque;

    let mut user_count = 0usize;
    let mut recent: VecDeque<&str> = VecDeque::with_capacity(n);
    for h in &state.history {
        if let UiHistoryItem::User(t) = h {
            user_count += 1;
            if n > 0 {
                if recent.len() == n {
                    recent.pop_front();
                }
                recent.push_back(t.as_str());
            }
        }
    }
    let mut msg =
        format!("/history: {user_count} user messages in current session (showing last {n}).");
    for t in recent {
        msg.push_str("\n  • ");
        if let Some((cutoff, _)) = t.char_indices().nth(57)
            && t.chars().count() > 60
        {
            msg.push_str(&t[..cutoff]);
            msg.push('…');
        } else {
            msg.push_str(t);
        }
    }
    state.history.push(UiHistoryItem::Notice(msg));
}

fn show_git_files(state: &mut UiState) {
    use std::fmt::Write as _;
    let Ok(out) = std::process::Command::new("git")
        .args(["ls-files"])
        .output()
    else {
        state
            .history
            .push(UiHistoryItem::Notice("/files: git not available.".into()));
        return;
    };
    if !out.status.success() {
        state.history.push(UiHistoryItem::Notice(
            "/files: not inside a git work tree.".into(),
        ));
        return;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let mut n = 0usize;
    let mut body = String::new();
    for f in s.lines() {
        if n < 50 {
            let _ = write!(body, "\n  • {f}");
        }
        n += 1;
    }
    let mut msg = format!("/files: {n} tracked files (showing first 50):{body}");
    if n > 50 {
        let _ = write!(msg, "\n  … ({} more)", n - 50);
    }
    state.history.push(UiHistoryItem::Notice(msg));
}

fn is_safe_git_ref_arg(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.contains('\0')
}

fn show_branch(state: &mut UiState, arg: Option<&str>) {
    match arg {
        None | Some("list") | Some("ls") => {
            let Ok(out) = std::process::Command::new("git")
                .args(["branch", "--list", "--no-color"])
                .output()
            else {
                state
                    .history
                    .push(UiHistoryItem::Notice("/branch: git not available.".into()));
                return;
            };
            if !out.status.success() {
                state.history.push(UiHistoryItem::Notice(
                    "/branch: not inside a git work tree.".into(),
                ));
                return;
            }
            let s = String::from_utf8_lossy(&out.stdout);
            let branches: Vec<&str> = s
                .lines()
                .filter(|l| !l.is_empty())
                .map(|l| l.trim_start_matches("* "))
                .collect();
            let current = std::process::Command::new("git")
                .args(["rev-parse", "--abbrev-ref", "--quiet", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty() && s != "HEAD")
                .unwrap_or_else(|| "(detached)".to_string());
            let mut msg = format!("/branch: {} branches, current = {current}", branches.len());
            for b in branches.iter().take(20) {
                msg.push('\n');
                msg.push_str("  • ");
                msg.push_str(b);
            }
            if branches.len() > 20 {
                msg.push_str(&format!("\n  … ({} more)", branches.len() - 20));
            }
            state.history.push(UiHistoryItem::Notice(msg));
        }
        Some(name) if name.starts_with("create ") => {
            let new_branch = name.trim_start_matches("create ").trim();
            if new_branch.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/branch create: missing branch name.".into(),
                ));
                return;
            }
            if !is_safe_git_ref_arg(new_branch) {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/branch create: invalid branch name '{new_branch}' (must not start with '-')."
                )));
                return;
            }
            match std::process::Command::new("git")
                .args(["branch", "--", new_branch])
                .output()
            {
                Ok(o) if o.status.success() => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/branch: created branch '{new_branch}' (not checked out)."
                    )));
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/branch create failed: {}",
                        err.trim()
                    )));
                }
                Err(_) => {
                    state.history.push(UiHistoryItem::Notice(
                        "/branch create: git not available.".into(),
                    ));
                }
            }
        }
        Some(name) => {
            if !is_safe_git_ref_arg(name) {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/branch: invalid branch name '{name}' (must not start with '-')."
                )));
                return;
            }
            let Ok(out) = std::process::Command::new("git")
                .args(["log", "-1", "--oneline", "--", name])
                .output()
            else {
                state
                    .history
                    .push(UiHistoryItem::Notice("/branch: git not available.".into()));
                return;
            };
            if !out.status.success() {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/branch: no branch '{name}'."
                )));
                return;
            }
            let s = String::from_utf8_lossy(&out.stdout);
            let first = s.lines().next().unwrap_or("(empty)");
            state
                .history
                .push(UiHistoryItem::Notice(format!("/branch: {name} → {first}")));
        }
    }
}

fn format_configured_mcp_servers() -> String {
    let Some(home) = zhuye_config::data_dir() else {
        return "/mcp: 无法定位 ZhuYe 配置目录（ZHUYE_HOME / HOME 均未设置）".into();
    };
    let path = home.join("config.toml");
    let Ok(content) = std::fs::read_to_string(&path) else {
        return format!(
            "/mcp: 未找到配置文件 {}\n  示例配置: [mcp_servers.filesystem]\n  command = \"npx\"\n  args = [\"-y\", \"@modelcontextprotocol/server-filesystem\", \"$HOME\"]",
            path.display()
        );
    };
    let mut servers: Vec<&str> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[mcp_servers.")
            && let Some(name) = rest.strip_suffix(']')
        {
            servers.push(name);
        }
    }
    if servers.is_empty() {
        return format!(
            "/mcp: 配置文件中未注册任何 MCP server\n  路径: {}\n  示例: 在 config.toml 添加 [mcp_servers.filesystem] 段\n  详见 /debug-config",
            path.display()
        );
    }
    let mut out = format!("/mcp: 已配置 {} 个 MCP server\n", servers.len());
    for s in &servers {
        out.push_str(&format!("  • {s}\n"));
    }
    out.push_str(&format!("\n  配置文件: {}", path.display()));
    out.push_str(
        "\n  提示: 连接状态与工具清单由后端 agent 运行时管理；用 /debug-config 查看完整配置层。",
    );
    out
}

fn submit_compact(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    instructions: Option<String>,
) {
    let cleaned = instructions
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let notice = match &cleaned {
        Some(focus) => {
            format!(
                "/compact: Context compaction requested (focus: {focus}). Next turn will compact."
            )
        }
        None => "/compact: Context compaction requested. Next turn will compact.".to_string(),
    };
    emit_op(
        thread,
        event_tx,
        zhuye_protocol::Op::Compact {
            instructions: cleaned,
        },
    );
    state.history.push(UiHistoryItem::Notice(notice));
}

pub(crate) fn format_ps_notice(
    recorded: &[crate::events::BackgroundTaskView],
    live_queue: &[zhuye_core::background_tasks::BackgroundTask],
) -> String {
    let mut merged: Vec<crate::events::BackgroundTaskView> = recorded.to_vec();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    for t in live_queue {
        let elapsed_ms = t
            .finished_at_ms
            .unwrap_or(now_ms)
            .saturating_sub(t.started_at_ms);
        let status = match t.status {
            zhuye_core::background_tasks::BackgroundTaskStatus::Pending => {
                crate::events::BgTaskStatus::Pending
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Running => {
                crate::events::BgTaskStatus::Running
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Completed => {
                crate::events::BgTaskStatus::Completed
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Failed => {
                crate::events::BgTaskStatus::Failed
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Killed => {
                crate::events::BgTaskStatus::Killed
            }
        };
        let view = crate::events::BackgroundTaskView {
            task_id: t.id.clone(),
            kind: t.kind.clone(),
            command: t.payload.clone(),
            status,
            exit_code: t.exit_code,
            elapsed_ms,
            output_preview: t.result.clone(),
            auto_wake: t.notify_on_finish,
        };
        if let Some(slot) = merged.iter_mut().find(|m| m.task_id == t.id) {
            *slot = view;
        } else {
            merged.push(view);
        }
    }
    if merged.is_empty() {
        return "/ps: no background tasks.".to_string();
    }
    let active = merged.iter().filter(|t| !t.status.is_terminal()).count();
    let mut lines = vec![format!(
        "/ps: background tasks ({} total, {active} active):",
        merged.len()
    )];
    for t in &merged {
        let exit = t
            .exit_code
            .map(|c| format!(" exit={c}"))
            .unwrap_or_default();
        let single_cmd: String = t.command.split_whitespace().collect::<Vec<_>>().join(" ");
        let cmd_preview: String = single_cmd.chars().take(60).collect();
        lines.push(format!(
            "  {} [{}] {}{exit} · {} · {}ms · {cmd_preview}",
            t.status.glyph(),
            t.task_id,
            t.status.label(),
            t.kind,
            t.elapsed_ms,
        ));
    }
    lines.join("\n")
}

fn stop_background_tasks(
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    state: &mut UiState,
    target_id: Option<&str>,
) {
    let tasks = thread.background_tasks().snapshot();
    if let Some(wanted) = target_id {
        match tasks.iter().find(|t| t.id == wanted) {
            None => match state.bg_tasks.iter().find(|t| t.task_id == wanted) {
                Some(recorded) if recorded.status.is_terminal() => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/stop: background task '{wanted}' already {}.",
                        recorded.status.label()
                    )));
                }
                _ => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/stop: background task '{wanted}' not found."
                    )));
                }
            },
            Some(t) if t.status.is_terminal() => {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/stop: background task '{wanted}' already {}.",
                    t.status.as_str()
                )));
            }
            Some(t) => {
                let tid = t.id.clone();
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::KillBackgroundTask {
                        task_id: tid.clone(),
                    },
                );
                state.history.push(UiHistoryItem::Notice(format!(
                    "/stop: stopping background task [{tid}] ({}).",
                    t.kind
                )));
            }
        }
        return;
    }

    let active_ids: Vec<String> = tasks
        .into_iter()
        .filter(|t| !t.status.is_terminal())
        .map(|t| t.id)
        .collect();
    if active_ids.is_empty() {
        state.history.push(UiHistoryItem::Notice(
            "/stop: no running background tasks.".into(),
        ));
        return;
    }
    for tid in &active_ids {
        emit_op(
            thread,
            event_tx,
            zhuye_protocol::Op::KillBackgroundTask {
                task_id: tid.clone(),
            },
        );
    }
    state.history.push(UiHistoryItem::Notice(format!(
        "/stop: stopping {} background task(s): {}",
        active_ids.len(),
        active_ids.join(", ")
    )));
}

fn format_todo_checklist(thread: &Arc<AgentThread>) -> String {
    let raw = thread.config().todos_slot.read().clone();
    match raw
        .as_deref()
        .and_then(crate::views::todo_view::format_checklist)
    {
        Some(text) => text,
        None => "/todo: 当前没有待办清单(agent 尚未调用 TodoWrite)。".to_string(),
    }
}

fn format_lsp_diagnostics(state: &UiState) -> String {
    let Some(reg) = state.lsp_diagnostics.as_ref() else {
        return "/lsp: 未启动任何语言服务(LSP 未配置或未连接)。".to_string();
    };
    let docs = reg.document_count();
    let diags = reg.diagnostic_count();
    if docs == 0 {
        return format!(
            "/lsp: 语言服务已连接,但尚未收到诊断。\n  {}",
            reg.status_line()
        );
    }
    format!(
        "/lsp: {}\n  诊断文档: {docs} · 诊断条数: {diags}",
        reg.status_line()
    )
}

fn format_ide_snapshot(state: &UiState) -> String {
    match state.lsp_diagnostics.as_ref() {
        Some(reg) => format!(
            "/ide: IDE integration status\n  servers: launched from [lsp_servers] config at startup (runtime start/stop is not supported by the engine)\n  lifecycle: started/failed events stream into this session as notices\n  diagnostics: {} docs, {} entries cached\n  tips: /lsp shows diagnostic details; edit [lsp_servers] in ~/.zhuye/config.toml and restart to change servers",
            reg.document_count(),
            reg.diagnostic_count()
        ),
        None => "/ide: no language server connected (LSP not configured or not started).\n  servers come from the [lsp_servers] section of ~/.zhuye/config.toml at startup;\n  runtime start/stop is not supported by the engine. /lsp shows diagnostics once a server is connected.".to_string(),
    }
}

fn personality_layer_name(name: &str) -> String {
    let normalized = name
        .trim()
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    format!("personality-{normalized}")
}

fn resolve_model_switch(
    registry: &zhuye_llm::ModelRegistry,
    cfg: &zhuye_config::ZhuyeConfig,
    input: &str,
) -> Option<String> {
    let spec = if input.contains('/') {
        input.to_string()
    } else {
        let provider = cfg.active_group()?;
        format!("{provider}/{input}")
    };
    registry.next_for(&spec, &[]).map(|_| spec)
}

fn spawn_model_catalog_listing(state: &UiState, event_tx: &mpsc::UnboundedSender<UiEvent>) {
    let (Some(reg), Some(cfg)) = (state.model_registry.clone(), state.zhuye_config.clone()) else {
        let _ = event_tx.send(UiEvent {
            kind: UiEventKind::Notice("/model: 未加载模型注册表 / 配置,无法列出模型清单。".into()),
        });
        return;
    };
    let provider = cfg.active_group().unwrap_or_default();
    let section = cfg.model_discovery.clone().unwrap_or_default();
    let timeout_secs = section
        .timeout_secs
        .unwrap_or(zhuye_config::DEFAULT_DISCOVERY_TIMEOUT_SECS);
    let rules = section.rules();
    let current = state.status_model.clone();
    let tx = event_tx.clone();
    tokio::spawn(async move {
        let text = match zhuye_config::fetch_catalog(reg.as_ref(), &provider, timeout_secs).await {
            Ok(catalog) => crate::views::model_list::format_catalog(
                &provider,
                &catalog.models,
                &rules,
                current.as_deref(),
            ),
            Err(e) => format!("/model: 无法获取 provider '{provider}' 的模型清单:{e}"),
        };
        let _ = tx.send(UiEvent {
            kind: UiEventKind::Notice(text),
        });
    });
}

/// 触发本地 `SkillsCatalog` 重扫 + 引擎 `Op::RescanExtensions`。
pub(crate) fn rescan_skills_and_extensions(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    if let Some(catalog) = state.skills_catalog.as_ref() {
        let dirs = zhuye_config::default_skill_dirs(&state.cwd);
        let refs: Vec<&std::path::Path> = dirs.iter().map(std::path::PathBuf::as_path).collect();
        catalog.rescan(&refs);
        if state
            .zhuye_config
            .as_ref()
            .is_some_and(|c| c.active.bundled_skills)
        {
            zhuye_skills::merge_bundled(catalog);
        }
    }
    emit_op(
        thread,
        event_tx,
        zhuye_protocol::Op::RescanExtensions {
            skills: true,
            commands: true,
        },
    );
    state.history.push(UiHistoryItem::Notice(
        "/skills: 已重扫技能与扩展目录（本地 catalog 与引擎扩展同步更新）。".into(),
    ));
}

/// `/hooks [ls|enable <name>|disable <name>]` —— 查看与切换生命周期 hook。
fn handle_hooks_slash(state: &mut UiState, raw_args: Option<&str>) {
    let trimmed = raw_args.map(str::trim).unwrap_or("");
    if trimmed.is_empty() || matches!(trimmed, "ls" | "list") {
        let mut lines = Vec::new();
        if let Some(engine) = state.hook_engine.as_ref() {
            let summaries = engine.hook_summaries();
            lines.push(format!("/hooks: {} hook(s) registered:", summaries.len()));
            for (name, desc) in summaries {
                let tag = if engine.is_disabled(&name) {
                    "disabled"
                } else {
                    "enabled"
                };
                if desc.is_empty() {
                    lines.push(format!("  • [{tag}] {name}"));
                } else {
                    lines.push(format!("  • [{tag}] {name} — {desc}"));
                }
            }
        } else {
            let cfg = state
                .zhuye_config
                .clone()
                .unwrap_or_else(zhuye_config::load_default);
            let engine =
                zhuye_hooks::config::HooksConfig::from_zhuye_section(&cfg.hooks).build_engine();
            let summaries = engine.hook_summaries();
            lines.push(format!("/hooks: {} configured hook(s):", summaries.len()));
            for (name, desc) in summaries {
                let tag = if engine.is_disabled(&name) {
                    "disabled"
                } else {
                    "enabled"
                };
                if desc.is_empty() {
                    lines.push(format!("  • [{tag}] {name}"));
                } else {
                    lines.push(format!("  • [{tag}] {name} — {desc}"));
                }
            }
        }
        lines.push("用法: /hooks enable <name> | /hooks disable <name>".to_string());
        state.history.push(UiHistoryItem::Notice(lines.join("\n")));
        return;
    }

    let mut parts = trimmed.split_whitespace();
    let verb = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let disable = match verb {
        "disable" | "off" => true,
        "enable" | "on" => false,
        _ => {
            state.history.push(UiHistoryItem::Notice(
                "/hooks: usage: /hooks [ls | enable <name> | disable <name>]".into(),
            ));
            return;
        }
    };
    if target.is_empty() || parts.next().is_some() {
        state.history.push(UiHistoryItem::Notice(format!(
            "/hooks: usage: /hooks {verb} <name>"
        )));
        return;
    }

    let live_changed = if let Some(engine) = state.hook_engine.as_ref() {
        if !engine.hook_names().iter().any(|n| n == target) {
            state.history.push(UiHistoryItem::Notice(format!(
                "/hooks: unknown hook '{target}' (run /hooks to list registered names)."
            )));
            return;
        }
        if disable {
            engine.disable(target)
        } else {
            engine.enable(target)
        }
    } else {
        false
    };

    match crate::cli::hooks::change_disabled(target, disable) {
        Ok(persisted) => {
            let act = if disable { "disabled" } else { "enabled" };
            let detail = match (live_changed, persisted) {
                (true, true) => "live + config.toml updated",
                (true, false) => "live state updated",
                (false, true) => "config.toml updated",
                (false, false) => "already in target state",
            };
            state.history.push(UiHistoryItem::Notice(format!(
                "/hooks: {act} `{target}` ({detail})."
            )));
        }
        Err(e) => state.history.push(UiHistoryItem::Notice(format!(
            "/hooks: `{target}` config update failed: {e}"
        ))),
    }
}

/// `/side [ls | cancel <id> | @<agent> <msg> | <msg>]` —— 侧边代理调度与查询。
fn handle_side_slash(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    raw_args: Option<String>,
) {
    let Some(raw) = raw_args
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        state.history.push(UiHistoryItem::Notice(
            "/side: 用法 /side <message> | /side @<agent> <message> | /side ls | /side cancel <id>"
                .into(),
        ));
        return;
    };

    if matches!(raw.as_str(), "ls" | "list") {
        let items = thread
            .config()
            .side_channel_driver
            .as_ref()
            .map(|d| d.list())
            .unwrap_or_default();
        if items.is_empty() {
            state.history.push(UiHistoryItem::Notice(
                "/side: 当前会话暂无侧边对话。用法: /side <message>".into(),
            ));
            return;
        }
        let mut lines = vec![format!("/side: {} side-channel(s):", items.len())];
        for c in items {
            let dur = c
                .duration_ms
                .map(|ms| format!(" · {ms}ms"))
                .unwrap_or_default();
            let preview: String = c.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = preview.chars().take(50).collect();
            lines.push(format!(
                "  • [{}] {:?} ({agent}{dur}): {short}",
                c.id,
                c.status,
                agent = c.agent_name,
            ));
        }
        state.history.push(UiHistoryItem::Notice(lines.join("\n")));
        return;
    }

    if let Some(rest) = raw.strip_prefix("cancel ") {
        let id = rest.trim().to_string();
        if id.is_empty() {
            state.history.push(UiHistoryItem::Notice(
                "/side: usage: /side cancel <id>".into(),
            ));
            return;
        }
        emit_op(
            thread,
            event_tx,
            zhuye_protocol::Op::CancelSideChannel { id: id.clone() },
        );
        state.history.push(UiHistoryItem::Notice(format!(
            "/side: cancel requested for side-channel '{id}'."
        )));
        return;
    }

    if let Some(after_at) = raw.strip_prefix('@') {
        let mut parts = after_at.splitn(2, char::is_whitespace);
        let agent = parts.next().unwrap_or("").trim();
        let prompt = parts.next().unwrap_or("").trim();
        if !agent.is_empty() && !prompt.is_empty() {
            emit_op(
                thread,
                event_tx,
                zhuye_protocol::Op::StartSideChannel {
                    agent: agent.to_string(),
                    prompt: prompt.to_string(),
                },
            );
            return;
        }
    }

    emit_op(
        thread,
        event_tx,
        zhuye_protocol::Op::StartSideChannel {
            agent: state.agent_name.clone(),
            prompt: raw,
        },
    );
}

/// `/memories [project|user|session|topics|prefs]` —— 查看三层持久记忆与用户偏好状态。
fn format_memories_slash(state: &UiState, raw_args: Option<&str>) -> String {
    use zhuye_memory::MemoryScope;

    let arg = raw_args.map(str::trim).unwrap_or("").to_ascii_lowercase();
    let agent = state.agent_name.as_str();
    let fallback_store: Arc<dyn zhuye_memory::MemoryStore>;
    let store: &dyn zhuye_memory::MemoryStore = match state.memory_store.as_ref() {
        Some(s) => s.as_ref(),
        None => {
            let stack = zhuye_memory::bootstrap_stack(
                &state.cwd,
                &zhuye_config::data_path_or_relative(&[]),
            );
            fallback_store = stack.store;
            fallback_store.as_ref()
        }
    };

    let render_scope = |scope: MemoryScope, label: &str| -> String {
        let body = store.load(scope, agent).unwrap_or_default();
        let topics = store.list_topics(scope, agent).unwrap_or_default();
        if body.trim().is_empty() && topics.is_empty() {
            return format!("/memories ({label}, agent={agent}): (empty)");
        }
        let truncated = zhuye_memory::truncate_for_injection(&body);
        let mut out = format!(
            "/memories ({label}, agent={agent}, {} chars, {} topic(s)):",
            body.chars().count(),
            topics.len()
        );
        if !topics.is_empty() {
            out.push_str(&format!("\n  topics: {}", topics.join(", ")));
        }
        if !truncated.trim().is_empty() {
            out.push('\n');
            out.push_str(&truncated);
        }
        out
    };

    match arg.as_str() {
        "project" => render_scope(MemoryScope::Project, "project"),
        "user" => render_scope(MemoryScope::User, "user"),
        "session" => render_scope(MemoryScope::Session, "session"),
        "topics" => {
            let p_topics = store
                .list_topics(MemoryScope::Project, agent)
                .unwrap_or_default();
            let u_topics = store
                .list_topics(MemoryScope::User, agent)
                .unwrap_or_default();
            format!(
                "/memories topics (agent={agent}):\n  project ({}): {}\n  user ({}): {}",
                p_topics.len(),
                if p_topics.is_empty() {
                    "(none)".into()
                } else {
                    p_topics.join(", ")
                },
                u_topics.len(),
                if u_topics.is_empty() {
                    "(none)".into()
                } else {
                    u_topics.join(", ")
                },
            )
        }
        "prefs" | "preferences" => {
            let path = zhuye_config::data_path_or_relative(&["preferences.json"]);
            match zhuye_memory::load_preferences(&path) {
                Ok(ps) => {
                    let all = ps.all();
                    if all.is_empty() {
                        "/memories preferences: (none recorded)".into()
                    } else {
                        let mut lines = vec![format!("/memories preferences ({}):", all.len())];
                        for p in all.iter().take(20) {
                            lines.push(format!(
                                "  • [{}] {} = {} (obs={})",
                                p.status.as_str(),
                                p.key,
                                p.value,
                                p.observations
                            ));
                        }
                        lines.push(
                            "  CLI: `zhuye-cli preference accept|reject|forget <key>`".into(),
                        );
                        lines.join("\n")
                    }
                }
                Err(e) => format!("/memories preferences: read error: {e}"),
            }
        }
        _ => {
            let mut lines = vec![format!(
                "/memories: agent='{agent}' · backend={:?}",
                zhuye_memory::backend_from_env()
            )];
            for (scope, label) in [
                (MemoryScope::Project, "project"),
                (MemoryScope::User, "user"),
                (MemoryScope::Session, "session"),
            ] {
                let body = store.load(scope, agent).unwrap_or_default();
                let topics = store.list_topics(scope, agent).unwrap_or_default();
                let agents = store.list_agent_types(scope).unwrap_or_default();
                lines.push(format!(
                    "  • {label:<7}: {} chars · {} topic(s) · agent_types={}",
                    body.chars().count(),
                    topics.len(),
                    if agents.is_empty() {
                        "-".into()
                    } else {
                        agents.join(",")
                    }
                ));
            }
            let pref_path = zhuye_config::data_path_or_relative(&["preferences.json"]);
            if let Ok(ps) = zhuye_memory::load_preferences(&pref_path) {
                let total = ps.all().len();
                let active = ps
                    .all()
                    .iter()
                    .filter(|p| matches!(p.status, zhuye_memory::PreferenceStatus::Active))
                    .count();
                lines.push(format!("  • prefs  : {total} recorded ({active} active)"));
            }
            lines.push("用法: /memories [project|user|session|topics|prefs]".into());
            lines.join("\n")
        }
    }
}

/// `/agent [<name> [<prompt>]]` —— 浏览 agent 定义或在旁路执行指定 agent。
fn handle_agent_slash(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    raw_args: Option<String>,
) {
    let ws_agents = state.cwd.join(".zhuye").join("agents");
    let home_agents = zhuye_config::data_path_or_relative(&["agents"]);
    let mut defs = zhuye_agent_def::load_agents_dir(&ws_agents).unwrap_or_default();
    if let Ok(home_defs) = zhuye_agent_def::load_agents_dir(&home_agents) {
        for (k, v) in home_defs {
            defs.entry(k).or_insert(v);
        }
    }

    let trimmed = raw_args.as_deref().map(str::trim).unwrap_or("");
    if trimmed.is_empty() || matches!(trimmed, "ls" | "list") {
        let mut names: Vec<String> = defs.keys().cloned().collect();
        names.sort();
        let mut lines = vec![format!("/agent: active = '{}'", state.agent_name)];
        if names.is_empty() {
            lines.push(
                "  profiles: (none under .zhuye/agents or ~/.zhuye/agents; using builtin default)"
                    .into(),
            );
        } else {
            lines.push(format!("  profiles ({}):", names.len()));
            for name in &names {
                if let Some(def) = defs.get(name) {
                    let ro = if def.readonly { " [readonly]" } else { "" };
                    lines.push(format!("    • {name}{ro} — {}", def.description));
                }
            }
        }
        let subagents = state
            .zhuye_config
            .as_ref()
            .map(|c| c.subagents.len())
            .unwrap_or(0);
        lines.push(format!(
            "  configured subagents: {subagents} · 启动指定主 agent: `zhuye-cli --agent <name>`"
        ));
        lines.push("  用法: /agent <name> <prompt> (在旁路会话运行该 agent)".into());
        state.history.push(UiHistoryItem::Notice(lines.join("\n")));
        return;
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let target = parts.next().unwrap_or("").trim();
    let prompt = parts.next().map(str::trim).unwrap_or("");
    if !prompt.is_empty() {
        emit_op(
            thread,
            event_tx,
            zhuye_protocol::Op::StartSideChannel {
                agent: target.to_string(),
                prompt: prompt.to_string(),
            },
        );
        return;
    }

    if let Some(def) = defs.get(target) {
        let tools_desc = if def.tools.is_empty() {
            "all builtins".to_string()
        } else {
            def.tools.join(", ")
        };
        state.history.push(UiHistoryItem::Notice(format!(
            "/agent '{target}': {}\n  model: {} · readonly: {} · tools: {tools_desc}\n  prompt: {} chars (run `/agent {target} <prompt>` or restart with `zhuye-cli --agent {target}`)",
            def.description,
            def.model.as_deref().unwrap_or("inherit"),
            def.readonly,
            def.system_prompt.chars().count()
        )));
    } else {
        state.history.push(UiHistoryItem::Notice(format!(
            "/agent: profile '{target}' not found under .zhuye/agents/ or ~/.zhuye/agents/. Usage: /agent [<name> <prompt>]"
        )));
    }
}

/// `/debug-config` —— 以 `TranscriptPager` 展示脱敏后的生效配置 JSON 与实时运行态。
fn open_debug_config_pager(state: &mut UiState) {
    let cfg = state
        .zhuye_config
        .clone()
        .unwrap_or_else(zhuye_config::load_default);
    let dump = crate::cli::doctor::dump_effective_config(&cfg);
    let pretty = serde_json::to_string_pretty(&dump).unwrap_or_else(|_| "{}".into());

    let mut lines: Vec<ratatui::text::Line<'static>> = vec![
        ratatui::text::Line::from("── Live TUI Runtime ──"),
        ratatui::text::Line::from(format!("  agent: {}", state.agent_name)),
        ratatui::text::Line::from(format!(
            "  model: {}",
            state.status_model.as_deref().unwrap_or("(unset)")
        )),
        ratatui::text::Line::from(format!(
            "  permission_mode: {}",
            state.permission_mode.as_str()
        )),
        ratatui::text::Line::from(format!("  cwd: {}", state.cwd.display())),
        ratatui::text::Line::from(format!(
            "  session_id: {}",
            state
                .session_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "(none)".into())
        )),
        ratatui::text::Line::from(format!(
            "  vim: {} · raw_output: {} · show_thinking: {} · custom_title: {}",
            state.vim_enabled,
            state.raw_output,
            state.show_thinking,
            state.custom_title.as_deref().unwrap_or("(default)")
        )),
        ratatui::text::Line::from(""),
        ratatui::text::Line::from("── Effective Config (redacted) ──"),
    ];
    for line in pretty.lines() {
        lines.push(ratatui::text::Line::from(line.to_string()));
    }
    let mut pager = TranscriptPager::new(lines);
    pager.title = "Debug Config (Esc / Ctrl+T to close)".into();
    state.overlay = Some(LocalOverlay::Transcript(pager));
}

/// `/title [title|reset]` —— 查看、重置或设置终端标题（并同步更新会话索引名称）。
fn handle_title_slash(state: &mut UiState, raw_args: Option<String>) {
    let model = state.status_model.as_deref().unwrap_or("zhuye");
    let cwd = state.cwd.to_string_lossy();
    let branch = history_render::statusline::detect_git_branch();

    let Some(arg) = raw_args
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        let current = super::terminal_title_for(
            model,
            &cwd,
            branch.as_deref(),
            state.permission_mode,
            state.custom_title.as_deref(),
        );
        state.history.push(UiHistoryItem::Notice(format!(
            "/title: current terminal title = '{current}'\n  用法: /title <text> | /title reset"
        )));
        return;
    };

    if matches!(
        arg.to_ascii_lowercase().as_str(),
        "reset" | "clear" | "default"
    ) {
        state.custom_title = None;
        let restored =
            super::terminal_title_for(model, &cwd, branch.as_deref(), state.permission_mode, None);
        crate::term::terminal::set_terminal_title(&restored);
        state.history.push(UiHistoryItem::Notice(format!(
            "/title: reset to default ('{restored}')."
        )));
        return;
    }

    state.custom_title = Some(arg.clone());
    let updated = super::terminal_title_for(
        model,
        &cwd,
        branch.as_deref(),
        state.permission_mode,
        Some(&arg),
    );
    crate::term::terminal::set_terminal_title(&updated);
    if let Some(tid) = state.session_id {
        let base = zhuye_rollout::path::default_base();
        if base.exists() {
            let _ = zhuye_rollout::index::rename_session(&base, tid, &arg);
        }
    }
    state.history.push(UiHistoryItem::Notice(format!(
        "/title: set terminal title to '{arg}'."
    )));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_ps_notice_merges_recorded_and_live_tasks() {
        assert_eq!(format_ps_notice(&[], &[]), "/ps: no background tasks.");

        let recorded = vec![
            crate::events::BackgroundTaskView {
                task_id: "bg-1".into(),
                kind: "bash".into(),
                command: "sleep 10".into(),
                status: crate::events::BgTaskStatus::Running,
                exit_code: None,
                elapsed_ms: 5,
                output_preview: None,
                auto_wake: false,
            },
            crate::events::BackgroundTaskView {
                task_id: "bg-2".into(),
                kind: "bash".into(),
                command: "echo done".into(),
                status: crate::events::BgTaskStatus::Completed,
                exit_code: Some(0),
                elapsed_ms: 250,
                output_preview: Some("done".into()),
                auto_wake: true,
            },
        ];
        let live = vec![zhuye_core::background_tasks::BackgroundTask {
            id: "bg-1".into(),
            kind: "bash".into(),
            payload: "sleep 10".into(),
            status: zhuye_core::background_tasks::BackgroundTaskStatus::Running,
            result: None,
            exit_code: None,
            started_at_ms: 1000,
            finished_at_ms: Some(1400),
            notify_on_finish: true,
            delivered: false,
        }];
        let out = format_ps_notice(&recorded, &live);
        assert!(out.contains("2 total, 1 active"), "计数摘要: {out}");
        assert!(out.contains("[bg-1] running"), "活跃任务: {out}");
        assert!(out.contains("400ms"), "队列实时耗时应覆盖旧投影: {out}");
        assert!(
            out.contains("[bg-2] completed exit=0"),
            "已排空终态保留: {out}"
        );
    }

    #[test]
    fn personality_layer_name_normalizes_input() {
        assert_eq!(personality_layer_name("concise"), "personality-concise");
        assert_eq!(personality_layer_name("  Concise "), "personality-concise");
        assert_eq!(personality_layer_name("My Style"), "personality-my-style");
        assert_eq!(
            personality_layer_name("Terminal  Professional"),
            "personality-terminal-professional"
        );
    }

    #[test]
    fn ide_snapshot_without_lsp_mentions_config_and_no_fake_toggle() {
        let state = UiState::default();
        let text = format_ide_snapshot(&state);
        assert!(text.contains("not supported"), "{text}");
        assert!(text.contains("[lsp_servers]"), "{text}");
        assert!(text.contains("/lsp"), "{text}");
    }

    #[test]
    fn ide_snapshot_with_registry_shows_diagnostics() {
        let mut state = UiState::default();
        state.lsp_diagnostics = Some(std::sync::Arc::new(zhuye_lsp::DiagnosticRegistry::new()));
        let text = format_ide_snapshot(&state);
        assert!(text.contains("0 docs, 0 entries cached"), "{text}");
        assert!(text.contains("not supported"), "{text}");
    }

    #[test]
    fn hooks_slash_lists_and_rejects_unknown_hook() {
        let mut state = UiState::default();
        let engine = Arc::new(zhuye_hooks::HookEngine::new());
        state.hook_engine = Some(engine);
        handle_hooks_slash(&mut state, None);
        assert!(matches!(
            state.history.last(),
            Some(UiHistoryItem::Notice(t)) if t.contains("/hooks:")
        ));

        handle_hooks_slash(&mut state, Some("disable no-such-hook"));
        assert!(matches!(
            state.history.last(),
            Some(UiHistoryItem::Notice(t)) if t.contains("unknown hook 'no-such-hook'")
        ));
    }

    #[test]
    fn memories_debug_config_and_title_handlers_produce_real_output() {
        let mut state = UiState::default();
        let mem: Arc<dyn zhuye_memory::MemoryStore> = Arc::new(zhuye_memory::InMemoryStore::new());
        mem.save(zhuye_memory::MemoryScope::Session, "default", "remember X")
            .unwrap();
        state.memory_store = Some(mem);
        let summary = format_memories_slash(&state, None);
        assert!(summary.contains("/memories:"), "{summary}");
        assert!(summary.contains("session"), "{summary}");
        let session_detail = format_memories_slash(&state, Some("session"));
        assert!(session_detail.contains("remember X"), "{session_detail}");

        open_debug_config_pager(&mut state);
        assert!(matches!(
            &state.overlay,
            Some(LocalOverlay::Transcript(p)) if p.title.contains("Debug Config")
        ));

        state.overlay = None;
        handle_title_slash(&mut state, Some("my-session".into()));
        assert_eq!(state.custom_title.as_deref(), Some("my-session"));
        handle_title_slash(&mut state, Some("reset".into()));
        assert!(state.custom_title.is_none());
    }

    #[test]
    fn slash_branch_rejects_flag_like_names() {
        let mut state = UiState::default();
        show_branch(&mut state, Some("create --upload-pack=evil"));
        assert!(matches!(
            state.history.last(),
            Some(UiHistoryItem::Notice(t)) if t.contains("invalid branch name")
        ));
        show_branch(&mut state, Some("--all"));
        assert!(matches!(
            state.history.last(),
            Some(UiHistoryItem::Notice(t)) if t.contains("invalid branch name")
        ));
    }
}
