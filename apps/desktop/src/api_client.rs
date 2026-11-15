//! OpenAI-compatible Responses & Chat Completions adapter with SSE streaming and bounded tool loops.
use crate::ai_tools::{self, PendingPlan, ToolContext, ToolDefinition};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApiFormat {
    #[default]
    Auto,
    Responses,
    ChatCompletions,
}
impl ApiFormat {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Responses, Self::ChatCompletions];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动识别",
            Self::Responses => "Responses API",
            Self::ChatCompletions => "Chat Completions",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedApiFormat {
    Responses,
    ChatCompletions,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}
impl ChatMessage {
    pub fn user(content: String) -> Self {
        Self {
            role: Role::User,
            content,
        }
    }
    pub fn assistant(content: String) -> Self {
        Self {
            role: Role::Assistant,
            content,
        }
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            other => Err(serde::de::Error::custom(format!("未知角色: {other}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    TextDelta(String),
    NewRound,
    ToolStatus(Option<String>),
    PlanPrepared(PendingPlan),
}

#[derive(Debug, Clone)]
pub struct AgentResponse {
    pub text: String,
    pub stopped: bool,
}

#[cfg(test)]
pub fn completion_url(endpoint: &str) -> Result<Url, String> {
    resolve_endpoint(endpoint, ApiFormat::Auto).map(|(url, _)| url)
}

pub fn resolve_endpoint(
    endpoint: &str,
    format: ApiFormat,
) -> Result<(Url, ResolvedApiFormat), String> {
    let mut url =
        Url::parse(endpoint.trim()).map_err(|_| "API 地址无效，请填写完整 URL".to_owned())?;
    if url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("API 地址不能包含用户名、密码、查询串或片段".into());
    }
    let host = url.host_str().ok_or("API 地址缺少主机名")?;
    let local = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]";
    if url.scheme() != "https" && !(local && url.scheme() == "http") {
        return Err("远程 API 必须使用 HTTPS；仅本机回环地址允许 HTTP".into());
    }
    let path = url.path().trim_end_matches('/');
    let chosen = match format {
        ApiFormat::Auto => {
            if path.ends_with("/chat/completions") {
                ResolvedApiFormat::ChatCompletions
            } else {
                ResolvedApiFormat::Responses
            }
        }
        ApiFormat::Responses => ResolvedApiFormat::Responses,
        ApiFormat::ChatCompletions => ResolvedApiFormat::ChatCompletions,
    };
    match chosen {
        ResolvedApiFormat::Responses => {
            let base = path.strip_suffix("/chat/completions").unwrap_or(path);
            if !base.ends_with("/responses") {
                let updated = if base.is_empty() || base == "/" {
                    "/v1/responses".to_owned()
                } else {
                    format!("{base}/responses")
                };
                url.set_path(&updated);
            }
        }
        ResolvedApiFormat::ChatCompletions => {
            let base = path.strip_suffix("/responses").unwrap_or(path);
            if !base.ends_with("/chat/completions") {
                let updated = if base.is_empty() || base == "/" {
                    "/v1/chat/completions".to_owned()
                } else {
                    format!("{base}/chat/completions")
                };
                url.set_path(&updated);
            }
        }
    }
    Ok((url, chosen))
}

#[cfg(test)]
#[allow(dead_code)]
pub async fn chat(
    endpoint: String,
    model: String,
    api_key: String,
    prompt: String,
    version: String,
    language: String,
) -> Result<String, String> {
    chat_with_format(
        endpoint,
        ApiFormat::Auto,
        model,
        api_key,
        prompt,
        version,
        language,
    )
    .await
}

pub async fn chat_with_format(
    endpoint: String,
    format: ApiFormat,
    model: String,
    api_key: String,
    prompt: String,
    version: String,
    language: String,
) -> Result<String, String> {
    let (_, cancel_rx) = watch::channel(false);
    let tool_ctx = ToolContext {
        game_root: std::path::PathBuf::new(),
        default_instance: None,
        mode: ai_tools::ToolMode::Off,
    };
    let result = stream_agent_conversation(
        endpoint,
        format,
        model,
        api_key,
        vec![ChatMessage::user(format!(
            "目标 Minecraft 版本: {version}\n输出语言: {language}\n用户需求:\n{prompt}"
        ))],
        vec![],
        tool_ctx,
        cancel_rx,
        |_| {},
    )
    .await?;
    Ok(result.text)
}

#[cfg(test)]
#[allow(dead_code)]
pub async fn conversation(
    endpoint: String,
    model: String,
    api_key: String,
    messages: Vec<ChatMessage>,
) -> Result<String, String> {
    conversation_with_attachments(endpoint, model, api_key, messages, vec![]).await
}

#[cfg(test)]
#[allow(dead_code)]
pub async fn conversation_with_attachments(
    endpoint: String,
    model: String,
    api_key: String,
    messages: Vec<ChatMessage>,
    attachments: Vec<crate::attachments::Attachment>,
) -> Result<String, String> {
    let (_, cancel_rx) = watch::channel(false);
    let tool_ctx = ToolContext {
        game_root: std::path::PathBuf::new(),
        default_instance: None,
        mode: ai_tools::ToolMode::Off,
    };
    let result = stream_agent_conversation(
        endpoint,
        ApiFormat::Auto,
        model,
        api_key,
        messages,
        attachments,
        tool_ctx,
        cancel_rx,
        |_| {},
    )
    .await?;
    Ok(result.text)
}

#[derive(Debug, Clone)]
struct ToolCallRequest {
    id: String,
    name: String,
    arguments: String,
}

struct TurnOutput {
    text: String,
    tool_calls: Vec<ToolCallRequest>,
    stopped: bool,
}

const MAX_TOOL_ROUNDS: usize = 8;
const MAX_TOOL_OUTPUT_BYTES: usize = 48 * 1024;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[allow(clippy::too_many_arguments)]
pub async fn stream_agent_conversation<F>(
    endpoint: String,
    format: ApiFormat,
    model: String,
    api_key: String,
    messages: Vec<ChatMessage>,
    attachments: Vec<crate::attachments::Attachment>,
    tool_ctx: ToolContext,
    mut cancel_rx: watch::Receiver<bool>,
    mut on_event: F,
) -> Result<AgentResponse, String>
where
    F: FnMut(StreamEvent),
{
    let (url, resolved_format) = resolve_endpoint(&endpoint, format)?;
    if model.trim().is_empty() {
        return Err("请填写模型名称".into());
    }
    mc_core::service::online_catalog::init_tls_crypto();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("初始化 API 客户端失败: {e}"))?;
    if messages.iter().map(|m| m.content.len()).sum::<usize>() > 192 * 1024 {
        return Err("对话内容过长，请缩短输入或清空会话后重试".into());
    }
    let sys_prompt = ai_tools::system_prompt(&tool_ctx);
    let tools = ai_tools::definitions(tool_ctx.mode);
    let mut items = build_initial_items(resolved_format, &sys_prompt, &messages, &attachments)?;
    let mut full_text = String::new();

    for round in 0..=MAX_TOOL_ROUNDS {
        if *cancel_rx.borrow() {
            return Ok(AgentResponse {
                text: full_text,
                stopped: true,
            });
        }
        let allow_tools = round < MAX_TOOL_ROUNDS && !tools.is_empty();
        let payload = build_payload(
            resolved_format,
            &model,
            &items,
            if allow_tools { &tools } else { &[] },
        );
        let turn = send_streaming_round(
            &client,
            url.clone(),
            &api_key,
            resolved_format,
            &payload,
            &mut cancel_rx,
            &mut on_event,
        )
        .await?;

        if !turn.text.is_empty() {
            if !full_text.is_empty() && !full_text.ends_with('\n') {
                full_text.push_str("\n\n");
            }
            full_text.push_str(&turn.text);
        }
        if turn.stopped {
            return Ok(AgentResponse {
                text: full_text,
                stopped: true,
            });
        }
        if turn.tool_calls.is_empty() || !allow_tools {
            break;
        }

        append_assistant_tool_calls(resolved_format, &mut items, &turn.text, &turn.tool_calls);
        for call in &turn.tool_calls {
            if *cancel_rx.borrow() {
                on_event(StreamEvent::ToolStatus(None));
                return Ok(AgentResponse {
                    text: full_text,
                    stopped: true,
                });
            }
            on_event(StreamEvent::ToolStatus(Some(format!(
                "正在调用工具：{}…",
                call.name
            ))));
            let execution = tokio::select! {
                res = ai_tools::execute_tool(&call.name, &call.arguments, &tool_ctx) => res,
                _ = cancel_rx.changed() => {
                    on_event(StreamEvent::ToolStatus(None));
                    return Ok(AgentResponse {
                        text: full_text,
                        stopped: true,
                    });
                }
            };
            if let Some(plan) = execution.prepared_plan {
                on_event(StreamEvent::PlanPrepared(plan));
            }
            let bounded_output = truncate_utf8(&execution.output, MAX_TOOL_OUTPUT_BYTES);
            append_tool_output(resolved_format, &mut items, call, bounded_output);
        }
        on_event(StreamEvent::ToolStatus(None));
        if !full_text.is_empty() {
            on_event(StreamEvent::NewRound);
        }
    }

    if full_text.trim().is_empty() {
        let label = match resolved_format {
            ResolvedApiFormat::Responses => "Responses",
            ResolvedApiFormat::ChatCompletions => "Chat Completions",
        };
        Err(format!(
            "API 没有返回有效的 {label} 文本；请检查接口协议或模型配置"
        ))
    } else {
        Ok(AgentResponse {
            text: full_text,
            stopped: false,
        })
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...(已截断)", &input[..end])
}

fn build_initial_items(
    format: ResolvedApiFormat,
    sys_prompt: &str,
    messages: &[ChatMessage],
    attachments: &[crate::attachments::Attachment],
) -> Result<Vec<Value>, String> {
    let mut items = vec![json!({"role": "system", "content": sys_prompt})];
    let mut history: Vec<Value> = messages.iter().map(|m| json!(m)).collect();
    if !attachments.is_empty() {
        let last = history.last_mut().ok_or("缺少附件对应的消息")?;
        let text_value = last["content"].as_str().unwrap_or_default().to_owned();
        let mut content = match format {
            ResolvedApiFormat::Responses => vec![json!({"type": "input_text", "text": text_value})],
            ResolvedApiFormat::ChatCompletions => vec![json!({"type": "text", "text": text_value})],
        };
        for file in attachments {
            match format {
                ResolvedApiFormat::Responses => {
                    if let Some(part) = file.part() {
                        content.push(part);
                    }
                }
                ResolvedApiFormat::ChatCompletions => {
                    if let Some(part) = file.chat_completion_part() {
                        content.push(part);
                    }
                }
            }
        }
        if content.len() > 1 {
            last["content"] = json!(content);
        }
    }
    items.extend(history);
    Ok(items)
}

fn build_payload(
    format: ResolvedApiFormat,
    model: &str,
    items: &[Value],
    tools: &[ToolDefinition],
) -> Value {
    let mut obj = Map::new();
    obj.insert("model".into(), json!(model));
    obj.insert("stream".into(), json!(true));
    match format {
        ResolvedApiFormat::Responses => {
            obj.insert("input".into(), json!(items));
            if !tools.is_empty() {
                let defs: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "type": "function",
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters
                        })
                    })
                    .collect();
                obj.insert("tools".into(), json!(defs));
            }
        }
        ResolvedApiFormat::ChatCompletions => {
            obj.insert("messages".into(), json!(items));
            if !tools.is_empty() {
                let defs: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.parameters
                            }
                        })
                    })
                    .collect();
                obj.insert("tools".into(), json!(defs));
            }
        }
    }
    Value::Object(obj)
}

fn append_assistant_tool_calls(
    format: ResolvedApiFormat,
    items: &mut Vec<Value>,
    text: &str,
    calls: &[ToolCallRequest],
) {
    match format {
        ResolvedApiFormat::Responses => {
            if !text.trim().is_empty() {
                items.push(json!({"role": "assistant", "content": text}));
            }
            for call in calls {
                items.push(json!({
                    "type": "function_call",
                    "call_id": call.id,
                    "name": call.name,
                    "arguments": call.arguments
                }));
            }
        }
        ResolvedApiFormat::ChatCompletions => {
            let tool_calls: Vec<Value> = calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.arguments
                        }
                    })
                })
                .collect();
            items.push(json!({
                "role": "assistant",
                "content": if text.is_empty() { Value::Null } else { json!(text) },
                "tool_calls": tool_calls
            }));
        }
    }
}

fn append_tool_output(
    format: ResolvedApiFormat,
    items: &mut Vec<Value>,
    call: &ToolCallRequest,
    output: String,
) {
    match format {
        ResolvedApiFormat::Responses => {
            items.push(json!({
                "type": "function_call_output",
                "call_id": call.id,
                "output": output
            }));
        }
        ResolvedApiFormat::ChatCompletions => {
            items.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": output
            }));
        }
    }
}

async fn send_streaming_round<F>(
    client: &reqwest::Client,
    url: Url,
    api_key: &str,
    format: ResolvedApiFormat,
    payload: &Value,
    cancel_rx: &mut watch::Receiver<bool>,
    on_event: &mut F,
) -> Result<TurnOutput, String>
where
    F: FnMut(StreamEvent),
{
    let mut request = client
        .post(url)
        .header("Accept", "text/event-stream, application/json")
        .json(payload);
    if !api_key.trim().is_empty() {
        request = request.bearer_auth(api_key.trim());
    }
    let response = tokio::select! {
        res = request.send() => res.map_err(|e| format!("API 请求失败: {e}"))?,
        _ = cancel_rx.changed() => {
            return Ok(TurnOutput { text: String::new(), tool_calls: vec![], stopped: true });
        }
    };
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !status.is_success() {
        let body_bytes = response.bytes().await.unwrap_or_default();
        let detail = extract_error_message(&body_bytes)
            .map(|msg| format!(": {msg}"))
            .unwrap_or_default();
        return Err(format!(
            "API 返回 HTTP {status}，请检查地址、模型和密钥{detail}"
        ));
    }
    let is_json_header = content_type.contains("application/json");
    let is_sse_header = content_type.contains("text/event-stream");
    let mut response = response;
    let mut raw_bytes = Vec::new();
    let mut line_buf = String::new();
    let mut parser = SseAccumulator::new(format);
    let mut detected_mode: Option<bool> = if is_sse_header {
        Some(true)
    } else if is_json_header {
        Some(false)
    } else {
        None
    };

    loop {
        let chunk = tokio::select! {
            next = response.chunk() => next.map_err(|e| format!("读取 API 回复失败: {e}"))?,
            _ = cancel_rx.changed() => {
                return Ok(TurnOutput {
                    text: parser.text,
                    tool_calls: vec![],
                    stopped: true,
                });
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        if raw_bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err("API 响应过大，已拒绝显示".into());
        }
        raw_bytes.extend_from_slice(&chunk);
        if detected_mode.is_none() {
            let trimmed = String::from_utf8_lossy(&raw_bytes);
            let first = trimmed.trim_start();
            if !first.is_empty() {
                detected_mode = Some(!first.starts_with('{') && !first.starts_with('['));
            }
        }
        if detected_mode == Some(true) {
            line_buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(pos) = line_buf.find('\n') {
                let line = line_buf[..pos].trim_end_matches('\r').to_owned();
                line_buf.drain(..=pos);
                parser.feed_line(&line, on_event)?;
            }
        }
    }

    if detected_mode == Some(true) {
        if !line_buf.trim().is_empty() {
            let line = line_buf.trim_end_matches('\r').to_owned();
            parser.feed_line(&line, on_event)?;
        }
        parser.finish_event(on_event)?;
        Ok(parser.into_turn_output())
    } else {
        parse_non_streaming_json(format, &raw_bytes, on_event)
    }
}

fn extract_error_message(bytes: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    value
        .get("error")
        .and_then(|e| e.get("message").or_else(|| e.as_str().map(|_| e)))
        .and_then(Value::as_str)
        .or_else(|| value.get("message").and_then(Value::as_str))
        .map(|s| s.chars().take(200).collect())
}

fn parse_non_streaming_json<F>(
    format: ResolvedApiFormat,
    bytes: &[u8],
    on_event: &mut F,
) -> Result<TurnOutput, String>
where
    F: FnMut(StreamEvent),
{
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| "API 响应不是有效 JSON".to_owned())?;
    if let Some(msg) = body
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
    {
        return Err(format!("API 返回错误：{msg}"));
    }
    match format {
        ResolvedApiFormat::Responses => {
            let mut text = String::new();
            let mut calls = Vec::new();
            if let Some(output) = body.get("output").and_then(Value::as_array) {
                for item in output {
                    match item.get("type").and_then(Value::as_str) {
                        Some("message") => {
                            if let Some(parts) = item.get("content").and_then(Value::as_array) {
                                for part in parts {
                                    if part["type"] == "output_text" {
                                        if let Some(chunk) = part["text"].as_str() {
                                            text.push_str(chunk);
                                        }
                                    }
                                }
                            }
                        }
                        Some("function_call") => {
                            if let (Some(call_id), Some(name)) = (
                                item.get("call_id")
                                    .or_else(|| item.get("id"))
                                    .and_then(Value::as_str),
                                item.get("name").and_then(Value::as_str),
                            ) {
                                let arguments = item
                                    .get("arguments")
                                    .and_then(Value::as_str)
                                    .unwrap_or("{}")
                                    .to_owned();
                                calls.push(ToolCallRequest {
                                    id: call_id.to_owned(),
                                    name: name.to_owned(),
                                    arguments,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            if !text.is_empty() {
                on_event(StreamEvent::TextDelta(text.clone()));
            }
            Ok(TurnOutput {
                text,
                tool_calls: calls,
                stopped: false,
            })
        }
        ResolvedApiFormat::ChatCompletions => {
            let message = &body["choices"][0]["message"];
            let text = message["content"].as_str().unwrap_or_default().to_owned();
            let mut calls = Vec::new();
            if let Some(raw_calls) = message.get("tool_calls").and_then(Value::as_array) {
                for (idx, call) in raw_calls.iter().enumerate() {
                    let id = call
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("call_{idx}"));
                    let name = call["function"]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let arguments = call["function"]["arguments"]
                        .as_str()
                        .unwrap_or("{}")
                        .to_owned();
                    if !name.is_empty() {
                        calls.push(ToolCallRequest {
                            id,
                            name,
                            arguments,
                        });
                    }
                }
            }
            if !text.is_empty() {
                on_event(StreamEvent::TextDelta(text.clone()));
            }
            Ok(TurnOutput {
                text,
                tool_calls: calls,
                stopped: false,
            })
        }
    }
}

struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

struct SseAccumulator {
    format: ResolvedApiFormat,
    event_name: Option<String>,
    data_lines: Vec<String>,
    text: String,
    chat_calls: BTreeMap<usize, PartialCall>,
    response_calls: BTreeMap<String, PartialCall>,
    response_call_order: Vec<String>,
}

impl SseAccumulator {
    fn new(format: ResolvedApiFormat) -> Self {
        Self {
            format,
            event_name: None,
            data_lines: Vec::new(),
            text: String::new(),
            chat_calls: BTreeMap::new(),
            response_calls: BTreeMap::new(),
            response_call_order: Vec::new(),
        }
    }

    fn feed_line<F>(&mut self, line: &str, on_event: &mut F) -> Result<(), String>
    where
        F: FnMut(StreamEvent),
    {
        if line.is_empty() {
            return self.finish_event(on_event);
        }
        if line.starts_with(':') {
            return Ok(());
        }
        if let Some(event) = line.strip_prefix("event:") {
            self.event_name = Some(event.trim().to_owned());
        } else if let Some(data) = line.strip_prefix("data:") {
            self.data_lines
                .push(data.strip_prefix(' ').unwrap_or(data).to_owned());
        }
        Ok(())
    }

    fn finish_event<F>(&mut self, on_event: &mut F) -> Result<(), String>
    where
        F: FnMut(StreamEvent),
    {
        let event_name = self.event_name.take();
        if self.data_lines.is_empty() {
            return Ok(());
        }
        let payload = self.data_lines.join("\n");
        self.data_lines.clear();
        let trimmed = payload.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(());
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        if let Some(msg) = value
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
        {
            return Err(format!("API 流式返回错误：{msg}"));
        }
        match self.format {
            ResolvedApiFormat::ChatCompletions => {
                let choice = &value["choices"][0];
                let delta = &choice["delta"];
                if let Some(chunk) = delta.get("content").and_then(Value::as_str) {
                    if !chunk.is_empty() {
                        self.text.push_str(chunk);
                        on_event(StreamEvent::TextDelta(chunk.to_owned()));
                    }
                }
                if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for (pos, call) in calls.iter().enumerate() {
                        let idx = call
                            .get("index")
                            .and_then(Value::as_u64)
                            .map(|v| v as usize)
                            .unwrap_or(pos);
                        let entry = self.chat_calls.entry(idx).or_insert_with(|| PartialCall {
                            id: format!("call_{idx}"),
                            name: String::new(),
                            arguments: String::new(),
                        });
                        if let Some(id) = call.get("id").and_then(Value::as_str) {
                            if !id.is_empty() {
                                entry.id = id.to_owned();
                            }
                        }
                        if let Some(name) = call
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                        {
                            entry.name.push_str(name);
                        }
                        if let Some(args) = call
                            .get("function")
                            .and_then(|f| f.get("arguments"))
                            .and_then(Value::as_str)
                        {
                            entry.arguments.push_str(args);
                        }
                    }
                }
            }
            ResolvedApiFormat::Responses => {
                let kind = value
                    .get("type")
                    .and_then(Value::as_str)
                    .or(event_name.as_deref())
                    .unwrap_or_default();
                match kind {
                    "response.output_text.delta" => {
                        if let Some(chunk) = value.get("delta").and_then(Value::as_str) {
                            if !chunk.is_empty() {
                                self.text.push_str(chunk);
                                on_event(StreamEvent::TextDelta(chunk.to_owned()));
                            }
                        }
                    }
                    "response.output_item.added" | "response.output_item.done" => {
                        let item = &value["item"];
                        if item["type"] == "function_call" {
                            let key = item
                                .get("id")
                                .or_else(|| item.get("call_id"))
                                .and_then(Value::as_str)
                                .unwrap_or("call_0")
                                .to_owned();
                            if !self.response_calls.contains_key(&key) {
                                self.response_call_order.push(key.clone());
                            }
                            let entry =
                                self.response_calls.entry(key.clone()).or_insert_with(|| {
                                    PartialCall {
                                        id: key.clone(),
                                        name: String::new(),
                                        arguments: String::new(),
                                    }
                                });
                            if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
                                entry.id = cid.to_owned();
                            }
                            if let Some(name) = item.get("name").and_then(Value::as_str) {
                                if !name.is_empty() {
                                    entry.name = name.to_owned();
                                }
                            }
                            if let Some(args) = item.get("arguments").and_then(Value::as_str) {
                                if !args.is_empty() {
                                    entry.arguments = args.to_owned();
                                }
                            }
                        }
                    }
                    "response.function_call_arguments.delta" => {
                        let key = value
                            .get("item_id")
                            .or_else(|| value.get("call_id"))
                            .and_then(Value::as_str)
                            .unwrap_or("call_0")
                            .to_owned();
                        if !self.response_calls.contains_key(&key) {
                            self.response_call_order.push(key.clone());
                        }
                        let entry = self.response_calls.entry(key.clone()).or_insert_with(|| {
                            PartialCall {
                                id: key,
                                name: String::new(),
                                arguments: String::new(),
                            }
                        });
                        if let Some(delta) = value.get("delta").and_then(Value::as_str) {
                            entry.arguments.push_str(delta);
                        }
                    }
                    "response.completed" => {
                        if self.text.is_empty() && self.response_calls.is_empty() {
                            if let Ok(bytes) = serde_json::to_vec(&value["response"]) {
                                if let Ok(done) = parse_non_streaming_json(
                                    ResolvedApiFormat::Responses,
                                    &bytes,
                                    on_event,
                                ) {
                                    self.text = done.text;
                                    for call in done.tool_calls {
                                        let k = call.id.clone();
                                        self.response_call_order.push(k.clone());
                                        self.response_calls.insert(
                                            k,
                                            PartialCall {
                                                id: call.id,
                                                name: call.name,
                                                arguments: call.arguments,
                                            },
                                        );
                                    }
                                }
                            }
                        }
                    }
                    "response.failed" => {
                        let msg = value["response"]["error"]["message"]
                            .as_str()
                            .unwrap_or("模型生成失败");
                        return Err(format!("API 返回错误：{msg}"));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn into_turn_output(mut self) -> TurnOutput {
        let tool_calls = match self.format {
            ResolvedApiFormat::ChatCompletions => self
                .chat_calls
                .into_values()
                .filter(|c| !c.name.is_empty())
                .map(|c| ToolCallRequest {
                    id: c.id,
                    name: c.name,
                    arguments: if c.arguments.trim().is_empty() {
                        "{}".into()
                    } else {
                        c.arguments
                    },
                })
                .collect(),
            ResolvedApiFormat::Responses => self
                .response_call_order
                .into_iter()
                .filter_map(|k| self.response_calls.remove(&k))
                .filter(|c| !c.name.is_empty())
                .map(|c| ToolCallRequest {
                    id: c.id,
                    name: c.name,
                    arguments: if c.arguments.trim().is_empty() {
                        "{}".into()
                    } else {
                        c.arguments
                    },
                })
                .collect(),
        };
        TurnOutput {
            text: self.text,
            tool_calls,
            stopped: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn url_validation_blocks_insecure_remote_transport() {
        assert!(completion_url("http://example.com/v1").is_err());
        assert!(completion_url("https://user:secret@example.com/v1").is_err());
        assert_eq!(
            completion_url("https://example.com/v1").unwrap().as_str(),
            "https://example.com/v1/responses"
        );
        assert_eq!(
            completion_url("http://127.0.0.1:8080/v1/responses")
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8080/v1/responses"
        );
        assert_eq!(
            resolve_endpoint("https://api.deepseek.com/v1/chat/completions", ApiFormat::Auto)
                .unwrap(),
            (
                Url::parse("https://api.deepseek.com/v1/chat/completions").unwrap(),
                ResolvedApiFormat::ChatCompletions
            )
        );
        assert_eq!(
            resolve_endpoint("https://api.deepseek.com/v1", ApiFormat::ChatCompletions).unwrap(),
            (
                Url::parse("https://api.deepseek.com/v1/chat/completions").unwrap(),
                ResolvedApiFormat::ChatCompletions
            )
        );
        assert_eq!(
            resolve_endpoint("https://example.com/v1/chat/completions", ApiFormat::Responses)
                .unwrap(),
            (
                Url::parse("https://example.com/v1/responses").unwrap(),
                ResolvedApiFormat::Responses
            )
        );
    }

    #[test]
    fn chat_completions_sse_parses_text_deltas_and_chunked_tool_calls() {
        let mut acc = SseAccumulator::new(ResolvedApiFormat::ChatCompletions);
        let mut events = vec![];
        let lines = [
            r#"data: {"choices":[{"delta":{"content":"你好"}}]}"#,
            "",
            r#"data: {"choices":[{"delta":{"content":"，玩家"}}]}"#,
            "",
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"minecraft_search","arguments":"{\"qu"}}]}}]}"#,
            "",
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"_mods","arguments":"ery\":\"sodium\"}"}}]}}]}"#,
            "",
            "data: [DONE]",
            "",
        ];
        for line in lines {
            acc.feed_line(line, &mut |e| events.push(e)).unwrap();
        }
        let out = acc.into_turn_output();
        assert_eq!(out.text, "你好，玩家");
        assert_eq!(out.tool_calls.len(), 1);
        assert_eq!(out.tool_calls[0].id, "call_1");
        assert_eq!(out.tool_calls[0].name, "minecraft_search_mods");
        assert_eq!(out.tool_calls[0].arguments, r#"{"query":"sodium"}"#);
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn responses_sse_parses_text_deltas_and_function_calls() {
        let mut acc = SseAccumulator::new(ResolvedApiFormat::Responses);
        let mut events = vec![];
        let lines = [
            "event: response.output_text.delta",
            r#"data: {"type":"response.output_text.delta","delta":"正在查询"}"#,
            "",
            r#"data: {"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","call_id":"call_abc","name":"minecraft_list_instances","arguments":""}}"#,
            "",
            r#"data: {"type":"response.function_call_arguments.delta","item_id":"fc_1","delta":"{}"}"#,
            "",
            r#"data: {"type":"response.output_item.done","item":{"id":"fc_1","type":"function_call","call_id":"call_abc","name":"minecraft_list_instances","arguments":"{}"}}"#,
            "",
        ];
        for line in lines {
            acc.feed_line(line, &mut |e| events.push(e)).unwrap();
        }
        let out = acc.into_turn_output();
        assert_eq!(out.text, "正在查询");
        assert_eq!(out.tool_calls.len(), 1);
        assert_eq!(out.tool_calls[0].id, "call_abc");
        assert_eq!(out.tool_calls[0].name, "minecraft_list_instances");
        assert_eq!(out.tool_calls[0].arguments, "{}");
    }

    #[test]
    fn chat_completions_payload_formats_tools_and_images_correctly() {
        let attachment = crate::attachments::Attachment {
            id: uuid::Uuid::new_v4(),
            name: "icon.png".into(),
            size: 4,
            content: crate::attachments::Content::Image {
                mime: "image/png",
                bytes: std::sync::Arc::new(vec![1, 2, 3, 4]),
            },
        };
        let items = build_initial_items(
            ResolvedApiFormat::ChatCompletions,
            "sys",
            &[ChatMessage::user("看图".into())],
            &[attachment],
        )
        .unwrap();
        assert_eq!(items[1]["content"][0]["type"], "text");
        assert_eq!(items[1]["content"][1]["type"], "image_url");
        assert!(items[1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        let tools = ai_tools::definitions(ai_tools::ToolMode::ReadOnly);
        let payload = build_payload(ResolvedApiFormat::ChatCompletions, "deepseek-chat", &items, &tools);
        assert_eq!(payload["stream"], true);
        assert_eq!(payload["messages"][0]["role"], "system");
        assert_eq!(payload["tools"][0]["type"], "function");
        assert!(payload["tools"][0]["function"]["name"].is_string());
    }
}
