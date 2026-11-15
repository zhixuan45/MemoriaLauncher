use crate::{
    ai_tools::{PendingPlan, ToolMode},
    api_client::ChatMessage,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const LIMIT: usize = 8 * 1024 * 1024;
const MAX_CONVERSATIONS: usize = 64;
const MAX_MESSAGES_PER_CHAT: usize = 120;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredProject {
    pub root: PathBuf,
    pub instance_id: String,
    pub name: String,
    pub version: String,
    pub loader: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredConversation {
    pub id: Uuid,
    pub title: String,
    pub project: Option<StoredProject>,
    pub messages: Vec<ChatMessage>,
    pub prompt: String,
    pub tool_mode: ToolMode,
    pub pending_plans: Vec<PendingPlan>,
}
impl Default for StoredConversation {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            title: "新对话".into(),
            project: None,
            messages: vec![],
            prompt: String::new(),
            tool_mode: ToolMode::default(),
            pending_plans: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Document {
    pub version: u32,
    pub current_id: Option<Uuid>,
    pub archived: Vec<Uuid>,
    pub conversations: Vec<StoredConversation>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            version: 1,
            current_id: None,
            archived: vec![],
            conversations: vec![],
        }
    }
}

pub fn default_path() -> PathBuf {
    crate::accounts::data_dir().join("conversations.json")
}

pub fn load_default() -> Result<Option<Document>, String> {
    if cfg!(test) {
        return Ok(None);
    }
    load_from(&default_path())
}

pub fn load_from(path: &Path) -> Result<Option<Document>, String> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("无法读取会话记录：{e}")),
        Ok(meta) => meta,
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > LIMIT as u64 {
        return Err("会话记录不是有效的普通文件或超出大小限制".into());
    }
    let mut bytes = vec![];
    fs::File::open(path)
        .map_err(|e| format!("打开会话记录失败：{e}"))?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("读取会话记录失败：{e}"))?;
    if bytes.len() > LIMIT {
        return Err("会话记录文件过大".into());
    }
    let mut document: Document =
        serde_json::from_slice(&bytes).map_err(|e| format!("会话记录格式无效：{e}"))?;
    if document.version != 1 {
        return Err("会话记录版本不受支持".into());
    }
    if document.conversations.len() > MAX_CONVERSATIONS {
        let excess = document.conversations.len() - MAX_CONVERSATIONS;
        document.conversations.drain(..excess);
    }
    for chat in &mut document.conversations {
        if chat.messages.len() > MAX_MESSAGES_PER_CHAT {
            let excess = chat.messages.len() - MAX_MESSAGES_PER_CHAT;
            chat.messages.drain(..excess);
        }
    }
    Ok(Some(document))
}

pub fn save_default(document: &Document) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    save_to(&default_path(), document)
}

pub fn save_to(path: &Path, document: &Document) -> Result<(), String> {
    let mut bounded = document.clone();
    if bounded.conversations.len() > MAX_CONVERSATIONS {
        let excess = bounded.conversations.len() - MAX_CONVERSATIONS;
        bounded.conversations.drain(..excess);
    }
    for chat in &mut bounded.conversations {
        if chat.messages.len() > MAX_MESSAGES_PER_CHAT {
            let excess = chat.messages.len() - MAX_MESSAGES_PER_CHAT;
            chat.messages.drain(..excess);
        }
    }
    let parent = path.parent().ok_or("会话存储路径无效")?;
    fs::create_dir_all(parent).map_err(|e| format!("创建会话目录失败：{e}"))?;
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let bytes = serde_json::to_vec(&bounded).map_err(|e| format!("序列化会话失败：{e}"))?;
    let write_result = (|| -> Result<(), String> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("写入会话记录失败：{err}"));
    }
    if let Err(err) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("更新会话记录失败：{err}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_client::Role;

    #[test]
    fn conversations_and_pending_plans_round_trip_and_reject_corrupt_files() {
        let dir = std::env::temp_dir().join(format!("memoria-chat-store-{}", Uuid::new_v4()));
        let path = dir.join("conversations.json");
        let chat_id = Uuid::new_v4();
        let doc = Document {
            version: 1,
            current_id: Some(chat_id),
            archived: vec![],
            conversations: vec![StoredConversation {
                id: chat_id,
                title: "排查模组冲突".into(),
                project: Some(StoredProject {
                    root: dir.join("game"),
                    instance_id: "versions/1.21.1".into(),
                    name: "1.21.1".into(),
                    version: "1.21.1".into(),
                    loader: "Fabric".into(),
                }),
                messages: vec![
                    ChatMessage::user("钠模组崩溃".into()),
                    ChatMessage::assistant("已排查日志".into()),
                ],
                prompt: "继续追问草稿".into(),
                tool_mode: ToolMode::ReadOnly,
                pending_plans: vec![PendingPlan {
                    plan_id: "00000000-0000-0000-0000-000000000001".into(),
                    plan_hash: "a".repeat(64),
                    root: dir.join("game"),
                    instance_id: "versions/1.21.1".into(),
                    summary: "修改 config/sodium.json".into(),
                    files: vec!["config/sodium.json".into()],
                    warnings: vec![],
                    status: crate::ai_tools::PlanStatus::Pending,
                    status_note: "等待批准".into(),
                }],
            }],
        };
        save_to(&path, &doc).unwrap();
        let loaded = load_from(&path).unwrap().unwrap();
        assert_eq!(loaded.current_id, Some(chat_id));
        assert_eq!(loaded.conversations.len(), 1);
        assert_eq!(loaded.conversations[0].messages[0].role, Role::User);
        assert_eq!(loaded.conversations[0].prompt, "继续追问草稿");
        assert_eq!(loaded.conversations[0].tool_mode, ToolMode::ReadOnly);
        assert_eq!(loaded.conversations[0].pending_plans.len(), 1);

        std::fs::write(&path, b"{invalid").unwrap();
        assert!(load_from(&path).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
