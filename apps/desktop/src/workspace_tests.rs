use super::*;
use crate::{ai, api_client::ChatMessage};

fn context(root: &str, id: &str) -> Project {
    Project {
        root: root.into(),
        instance_id: id.into(),
        name: id.into(),
        version: "1.21.1".into(),
        loader: "Fabric".into(),
    }
}
#[test]
fn switching_threads_retains_drafts_history_and_project_context() {
    let mut workspace = State::default();
    let mut ai = ai::State::default();
    workspace.new_chat(&mut ai, Some(context("/a", "one")));
    let first = workspace.current.id;
    ai.prompt = "draft one".into();
    ai.messages = vec![
        ChatMessage::user("question".into()),
        ChatMessage::assistant("reply".into()),
    ];
    workspace.new_chat(&mut ai, Some(context("/a", "two")));
    assert!(ai.prompt.is_empty());
    assert!(ai.messages.is_empty());
    assert!(ai.project_context.as_ref().unwrap().contains("two"));
    ai.prompt = "draft two".into();
    workspace.open(&mut ai, first);
    assert_eq!(ai.prompt, "draft one");
    assert_eq!(ai.messages.len(), 2);
    assert_eq!(workspace.others[0].state.prompt, "draft two");
    assert!(ai.project_context.as_ref().unwrap().contains("one"));
    assert!(!workspace
        .current
        .project
        .as_ref()
        .unwrap()
        .matches(std::path::Path::new("/b"), "one"));
}

#[test]
fn empty_new_threads_do_not_fill_the_sidebar_and_search_matches_project_names() {
    let mut workspace = State::default();
    let mut ai = ai::State::default();
    for _ in 0..20 {
        workspace.new_chat(&mut ai, Some(context("/a", "survival")));
    }
    assert!(workspace.others.is_empty());
    workspace.query = "SURVIVAL".into();
    assert!(workspace.visible(&workspace.current));
    workspace.query = "missing".into();
    assert!(!workspace.visible(&workspace.current));
}

#[tokio::test]
async fn late_reply_is_applied_to_its_original_conversation_and_cannot_scroll_the_new_one() {
    let (mut app, _) = Launcher::new();
    app.ai.connection.config.model = "fixture".into();
    let first = app.workspace.current.id;
    let _ = update_ai(
        &mut app,
        first,
        ai::Message::Prompt("original question".into()),
    );
    let _ = update_ai(&mut app, first, ai::Message::Submit);
    assert!(app.ai.busy);
    app.workspace
        .new_chat(&mut app.ai, Some(context("/a", "two")));
    app.ai.prompt = "new draft".into();
    let task = update_ai(
        &mut app,
        first,
        ai::Message::ApiReply(Ok("original answer".into())),
    );
    assert_eq!(task.units(), 0);
    assert_eq!(app.ai.prompt, "new draft");
    assert!(app.ai.messages.is_empty());
    let original = app
        .workspace
        .others
        .iter()
        .find(|c| c.info.id == first)
        .unwrap();
    assert_eq!(original.state.messages[1].content, "original answer");
    assert!(!original.state.busy);
    assert_eq!(original.info.title, "original question");
    app.workspace.open(&mut app.ai, first);
    assert_eq!(app.ai.messages[1].content, "original answer");
}
    #[test]
    fn workspace_document_restore_and_delete_chat_preserve_state() {
        let mut workspace = State::default();
        let mut ai = ai::State::default();
        workspace.new_chat(&mut ai, Some(context("/a", "one")));
        let first = workspace.current.id;
        ai.messages = vec![
            ChatMessage::user("问题1".into()),
            ChatMessage::assistant("回答1".into()),
        ];
        workspace.new_chat(&mut ai, Some(context("/a", "two")));
        let second = workspace.current.id;
        ai.prompt = "未发送草稿".into();

        let doc = workspace.to_document(&ai);
        assert_eq!(doc.conversations.len(), 2);
        assert_eq!(doc.current_id, Some(second));

        let mut restored_ws = State::default();
        let mut restored_ai = ai::State::default();
        restored_ws.restore_document(&mut restored_ai, doc);
        assert_eq!(restored_ws.current.id, second);
        assert_eq!(restored_ai.prompt, "未发送草稿");
        assert_eq!(restored_ws.others.len(), 1);
        assert_eq!(restored_ws.others[0].info.id, first);
        assert_eq!(restored_ws.others[0].state.messages.len(), 2);

        assert!(restored_ws.delete_chat(&mut restored_ai, second));
        assert_eq!(restored_ws.current.id, first);
        assert!(restored_ws.others.is_empty());
    }
