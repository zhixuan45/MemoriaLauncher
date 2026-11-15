use crate::{
    ai::{Message, State},
    ai_tools::{PendingPlan, PlanStatus},
    api_client::Role,
    assets::{icon, Icon},
    motion_renderer::Element,
    theme::{self, bold, label, GREEN, MUTED, WHITE},
    workspace::{ConversationInfo, Project},
};
use iced::{
    widget::{button, column, container, pick_list, row, scrollable, text_input, tooltip, Space},
    Alignment, Fill,
};

pub fn view<'a>(
    state: &'a State,
    info: &'a ConversationInfo,
    cards: f32,
    projects: Vec<Project>,
) -> Element<'a, Message> {
    let empty = state.messages.is_empty()
        && state.pending.is_none()
        && state.failed.is_none()
        && !state.attachments.has_content()
        && !state.attachments.menu_open
        && state.crash_log.is_none()
        && state.pending_plans.is_empty();
    let composer: Element<'_, Message> = container(
        scrollable(composer(state, info, projects))
            .direction(theme::scroll_direction())
            .height(iced::Length::Shrink),
    )
    .max_height(350)
    .width(Fill)
    .into();
    let body: Element<'_, Message> = if empty {
        column![
            Space::new().height(iced::Length::FillPortion(3)),
            container(
                column![
                    bold(
                        info.project.as_ref().map_or_else(
                            || "你想让我们做些什么？".to_string(),
                            |project| format!("你想让我们在{}内做些什么？", project.name),
                        ),
                        if info.project.as_ref().is_some_and(|p| p.name.chars().count() > 20) {
                            26.
                        } else {
                            30.
                        },
                    )
                    .align_x(Alignment::Center),
                    label("围绕你的 Minecraft 实例，开始一次对话", 14.).color(MUTED),
                    Space::new().height(16),
                    composer,
                ]
                .spacing(14)
                .align_x(Alignment::Center)
            )
            .max_width(820)
            .width(Fill),
            Space::new().height(iced::Length::FillPortion(4)),
        ]
        .align_x(Alignment::Center)
        .height(Fill)
        .into()
    } else {
        let mut transcript = iced::widget::keyed::Column::new().spacing(26).width(Fill);
        for (index, message) in state.messages.iter().enumerate() {
            let key = (info.id, index, message.role == Role::User);
            transcript = transcript.push(
                key,
                crate::motion::reveal(key, bubble(&message.content, message.role == Role::User)),
            );
        }
        if let Some(prompt) = &state.pending {
            transcript = transcript.push(
                (info.id, state.messages.len(), true),
                crate::motion::reveal(
                    ("pending", info.id, state.messages.len()),
                    bubble(prompt, true),
                ),
            );
            if !state.streaming_reply.is_empty() {
                let stream_key = (info.id, state.messages.len() + 10_000, false);
                transcript = transcript.push(
                    stream_key,
                    crate::motion::reveal(stream_key, bubble(&state.streaming_reply, false)),
                );
            }
            let status_text = state
                .tool_status
                .as_deref()
                .unwrap_or(if state.streaming_reply.is_empty() {
                    "正在回复…"
                } else {
                    "正在生成…"
                });
            transcript = transcript.push(
                    (info.id, state.messages.len(), false),
                    crate::motion::reveal_with(
                        ("reply-loading", info.id, state.messages.len()),
                        crate::motion::LOADING_DURATION,
                        label(status_text, 12.).color(MUTED),
                    ),
                );
        }
        if !state.pending_plans.is_empty() {
            for (idx, plan) in state.pending_plans.iter().enumerate() {
                let plan_key = (info.id, 20_000 + idx, false);
                transcript = transcript.push(
                    plan_key,
                    crate::motion::reveal(plan_key, plan_card(plan, state.plan_busy.as_deref())),
                );
            }
        }
        if let Some(prompt) = &state.failed {
            let failed_prompt_key = (info.id, state.messages.len(), true);
            let failed_retry_key = (info.id, state.messages.len(), false);
            transcript = transcript
                .push(
                    failed_prompt_key,
                    crate::motion::reveal(failed_prompt_key, bubble(prompt, true)),
                )
                .push(
                    failed_retry_key,
                    crate::motion::reveal(
                        failed_retry_key,
                        button(label("重试发送", 12.))
                            .padding(8)
                            .style(theme::quiet)
                            .on_press_maybe(
                                (!state.busy && !state.loading_log).then_some(Message::Retry),
                            ),
                    ),
                );
        }
        column![
            scrollable(
                container(transcript)
                    .padding([24, 10])
                    .max_width(820)
                    .width(Fill)
            )
            .id("ai-transcript")
            .direction(theme::scroll_direction())
            .height(Fill)
            .width(Fill),
            container(composer).max_width(820).width(Fill),
        ]
        .spacing(18)
        .align_x(Alignment::Center)
        .height(Fill)
        .into()
    };
    container(crate::motion::pop(body, cards, true))
        .padding([20, 32])
        .width(Fill)
        .height(Fill)
        .into()
}

fn composer<'a>(
    state: &'a State,
    info: &'a ConversationInfo,
    projects: Vec<Project>,
) -> Element<'a, Message> {
    let enabled = !state.busy && !state.loading_log && !state.attachments.loading();
    let mut body = column![crate::attachments_view::view(state)]
        .spacing(12)
        .width(Fill);
    if let Some(log) = &state.crash_log {
        let preview: String = log.text.chars().take(4000).collect();
        body = body.push(
            container(
                column![
                    row![
                        bold("待发送的崩溃日志", 12.),
                        Space::new().width(Fill),
                        button(label("移除崩溃日志", 11.))
                            .padding(6)
                            .style(theme::quiet)
                            .on_press_maybe(enabled.then_some(Message::RemoveCrashLog))
                    ],
                    label(
                        format!(
                            "{} · 已遮蔽 {} 行；点击发送才会上传，日志可能包含玩家名和本地路径。",
                            log.path, log.redacted_lines
                        ),
                        10.
                    )
                    .color(MUTED),
                    scrollable(label(preview, 11.)).height(90),
                ]
                .spacing(8),
            )
            .padding(12)
            .style(theme::surface),
        );
    }
    let input = text_input("描述你的需求，或询问这个实例的问题…", &state.prompt)
        .id("ai-prompt")
        .on_input(Message::Prompt)
        .on_submit(Message::Submit)
        .padding(12)
        .size(15)
        .style(|theme, status| {
            let mut style = theme::input(theme, status);
            style.background = iced::Color::TRANSPARENT.into();
            style.border.width = 0.;
            style
        });
    let send: Element<'_, Message> = if state.busy {
        container(tooltip(
            button(icon(Icon::Pause, iced::Color::BLACK, 19.))
                .padding(11)
                .style(theme::action)
                .on_press(Message::Stop),
            "停止生成",
            tooltip::Position::Top,
        ))
        .id("ai-stop")
        .into()
    } else {
        container(tooltip(
            button(icon(
                Icon::ArrowUp,
                if enabled
                    && (!state.prompt.trim().is_empty() || !state.attachments.files.is_empty())
                {
                    iced::Color::BLACK
                } else {
                    MUTED
                },
                19.,
            ))
            .padding(11)
            .style(theme::action)
            .on_press_maybe(
                (enabled
                    && (!state.prompt.trim().is_empty() || !state.attachments.files.is_empty()))
                .then_some(Message::Submit),
            ),
            "发送",
            tooltip::Position::Top,
        ))
        .id("ai-send")
        .into()
    };
    body = body.push(
        container(
            row![
                container(tooltip(
                    button(icon(Icon::Plus, MUTED, 19.))
                        .padding(10)
                        .style(theme::quiet)
                        .on_press_maybe(
                            (!state.busy && !state.loading_log)
                                .then_some(Message::Attachments(crate::attachments::Message::Menu))
                        ),
                    "添加上下文或文件",
                    tooltip::Position::Top
                ))
                .id("ai-attach"),
                input,
                send
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([10, 12])
        .width(Fill)
        .style(theme::composer),
    );
    body = body.push(
        row![
            icon(Icon::Cube, GREEN, 14.),
            container(
                pick_list(projects, info.project.clone(), |project| {
                    Message::OpenProject(project.instance_id)
                })
                .placeholder("选择实例项目")
                .width(190)
                .text_size(11)
                .padding([4, 8])
            )
            .id("composer-project-picker"),
            label(
                info.project.as_ref()
                    .map(|p| format!("{} · {}", p.version, p.loader))
                    .unwrap_or_default(),
                10.
            ).color(MUTED),
            Space::new().width(Fill),
            button(label(state.tool_mode.label(), 10.).color(MUTED))
                .padding([4, 8])
                .style(theme::quiet)
                .on_press_maybe((!state.busy).then_some(Message::CycleToolMode)),
            button(
                row![
                    label(
                        if state.connection.config.model.is_empty() {
                            "选择模型"
                        } else {
                            &state.connection.config.model
                        },
                        11.
                    )
                    .color(MUTED),
                    icon(Icon::ChevronDown, MUTED, 12.)
                ]
                .spacing(6)
            )
            .padding(4)
            .style(theme::quiet)
            .on_press(Message::OpenSettings),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );
    if !state.notice.is_empty() && !state.busy {
        body = body.push(label(&state.notice, 11.).color(MUTED));
    }
    if info.project.is_some() {
        body = body.push(
            label("将 Mod 的 .jar 文件拖入窗口，安装至当前实例", 11.).color(MUTED),
        );
    }
    body = body.push(
        container(
            label(
                "对话保存在本机；写入计划须人工批准才会修改文件，日志需确认发送后上传。",
                10.,
            )
            .color(MUTED),
        )
        .width(Fill)
        .center_x(Fill),
    );
    body.into()
}
fn plan_card<'a>(plan: &'a PendingPlan, busy_plan: Option<&str>) -> Element<'a, Message> {
    let mut body = column![
        row![
            bold(&plan.summary, 13.),
            Space::new().width(Fill),
            label(format!("实例: {}", plan.instance_id), 10.).color(MUTED),
        ]
        .align_y(Alignment::Center),
        label(
            if plan.files.is_empty() {
                format!("计划 ID: {}", plan.plan_id)
            } else {
                format!("涉及文件：{}", plan.files.join("、"))
            },
            11.,
        )
        .color(MUTED),
    ]
    .spacing(6);
    for warning in &plan.warnings {
        body = body.push(label(format!("提示：{warning}"), 10.).color(MUTED));
    }
    let status_color = match plan.status {
        PlanStatus::Applied => GREEN,
        PlanStatus::Failed => iced::Color::from_rgb(0.92, 0.42, 0.42),
        _ => MUTED,
    };
    body = body.push(label(&plan.status_note, 11.).color(status_color));
    if plan.status == PlanStatus::Pending {
        let unlocked = busy_plan.is_none();
        body = body.push(
            row![
                button(label("批准并应用", 11.))
                    .padding([6, 12])
                    .style(theme::action)
                    .on_press_maybe(
                        unlocked.then_some(Message::ApprovePlan(plan.plan_id.clone()))
                    ),
                button(label("取消计划", 11.))
                    .padding([6, 12])
                    .style(theme::quiet)
                    .on_press_maybe(
                        unlocked.then_some(Message::CancelPlan(plan.plan_id.clone()))
                    ),
            ]
            .spacing(8),
        );
    }
    container(body)
        .padding(14)
        .width(Fill)
        .style(theme::surface)
        .into()
}
fn bubble(content: &str, user: bool) -> Element<'_, Message> {
    let text = column![
        bold(if user { "你" } else { "Memoria" }, 11.).color(if user { MUTED } else { GREEN }),
        label(content, 14.).color(WHITE)
    ]
    .spacing(10);
    let bubble = container(text)
        .padding(if user { 16 } else { 4 })
        .max_width(740)
        .style(move |theme| {
            if user {
                theme::surface(theme)
            } else {
                container::Style::default()
            }
        });
    container(bubble)
        .width(Fill)
        .align_x(if user {
            iced::alignment::Horizontal::Right
        } else {
            iced::alignment::Horizontal::Left
        })
        .into()
}
