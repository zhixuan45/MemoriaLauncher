use super::*;
use crate::workspace;
use iced::{futures::StreamExt, window, Event, Task};
use std::{io::Write, path::PathBuf};

async fn complete(app: &mut Launcher, task: Task<Message>) {
    let mut pending = vec![task];
    while let Some(task) = pending.pop() {
        if let Some(mut stream) = iced_test::runtime::task::into_stream(task) {
            while let Some(action) = stream.next().await {
                if let iced_test::runtime::Action::Output(message) = action {
                    pending.push(app.update(message));
                }
            }
        }
    }
}

fn jar(path: &std::path::Path) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(br#"{"schemaVersion":1,"id":"drop_test","version":"1.0","name":"Drop test"}"#)
        .unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

async fn fixture() -> (Launcher, PathBuf) {
    let root = std::env::temp_dir().join(format!("memoria-drop-{}", uuid::Uuid::new_v4()));
    for id in ["first", "second"] {
        let directory = root.join("versions").join(id);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join(format!("{id}.json")),
            format!(r#"{{"id":"{id}","clientVersion":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.0"}}]}}"#),
        ).unwrap();
    }
    let mut app = populated().await;
    app.environment.game_root = root.clone();
    app.instances = crate::local::scan(root.clone()).await.unwrap().instances;
    app.active = "versions/second".into();
    app.workspace = workspace::State::default();
    let _ = app.update(Message::Workspace(workspace::Message::OpenProject(
        "versions/first".into(),
    )));
    (app, root)
}

fn dropped(app: &mut Launcher, path: PathBuf) -> Task<Message> {
    app.update(Message::Event(Event::Window(window::Event::FileDropped(
        path,
    ))))
}

#[tokio::test]
async fn native_drop_batches_mods_and_keeps_the_original_project_after_switching() {
    let (mut app, root) = fixture().await;
    let one = root.join("one.jar");
    let two = root.join("two.jar");
    let bytes = jar(&one);
    jar(&two);
    let stale = dropped(&mut app, one.clone());
    let latest = dropped(&mut app, two);
    assert!(app.instance_writing());
    let _ = app.update(Message::Workspace(workspace::Message::OpenProject(
        "versions/second".into(),
    )));
    complete(&mut app, stale).await;
    assert!(!root.join("versions/first/mods/one.jar").exists());
    complete(&mut app, latest).await;
    assert_eq!(
        std::fs::read(root.join("versions/first/mods/one.jar")).unwrap(),
        bytes
    );
    assert!(root.join("versions/first/mods/two.jar").is_file());
    assert!(!root.join("versions/second/mods").exists());
    assert!(!app.instance_writing());
    assert!(app.status.contains("2 个 Mod"), "{}", app.status);
    // Repeating a drop preserves the already installed bytes.
    let task = dropped(&mut app, one);
    complete(&mut app, task).await;
    // The second project was selected at the second drop.
    assert!(root.join("versions/second/mods/one.jar").is_file());
    let original = std::fs::read(root.join("versions/second/mods/one.jar")).unwrap();
    let task = dropped(&mut app, root.join("one.jar"));
    complete(&mut app, task).await;
    assert!(app.status.contains("已存在"), "{}", app.status);
    assert_eq!(
        std::fs::read(root.join("versions/second/mods/one.jar")).unwrap(),
        original
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn invalid_drop_batch_installs_nothing_and_running_game_blocks_drop() {
    let (mut app, root) = fixture().await;
    let one = root.join("one.jar");
    jar(&one);
    let invalid = root.join("broken.jar");
    std::fs::write(&invalid, b"not a mod").unwrap();
    let stale = dropped(&mut app, one.clone());
    let latest = dropped(&mut app, invalid);
    complete(&mut app, stale).await;
    complete(&mut app, latest).await;
    assert!(app.status.contains("失败"), "{}", app.status);
    assert!(!root.join("versions/first/mods/one.jar").exists());
    app.launching = true;
    let task = dropped(&mut app, one.clone());
    assert_eq!(task.units(), 0);
    assert!(!app.instance_writing());
    app.launching = false;
    let task = dropped(&mut app, root.clone());
    complete(&mut app, task).await;
    assert!(app.status.contains("失败"), "{}", app.status);
    assert!(!root.join("versions/first/mods/one.jar").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn project_name_pickers_open_and_select_projects_through_widgets() {
    for (picker, size) in [
        ("toolbar-project-picker", Size::new(1024., 680.)),
        ("composer-project-picker", Size::new(1024., 680.)),
        ("toolbar-project-picker", Size::new(1536., 921.)),
        ("composer-project-picker", Size::new(1536., 921.)),
    ] {
        let mut app = populated().await;
        app.viewport = size;
        app.workspace = workspace::State::default();
        app.instances[0].instance.name = "1.21.1-NeoForge_21.1.252".into();
        let first = app.instances[0].instance.id.clone();
        let second = app.instances[1].instance.id.clone();
        let _ = app.update(Message::Workspace(workspace::Message::OpenProject(
            first.clone(),
        )));
        let _ = app.update(Message::Animate(
            app.animation_time + crate::motion::PAGE_DURATION,
        ));
        let welcome = "你想让我们在1.21.1-NeoForge_21.1.252内做些什么？";
        assert!(simulator(&app).find(welcome).is_ok());
        if let Ok(directory) = std::env::var("MEMORIA_MOD_DROP_CAPTURE") {
            std::fs::create_dir_all(&directory).unwrap();
            simulator(&app)
                .snapshot(&app.theme())
                .unwrap()
                .matches_image(format!("{directory}/welcome-{}.png", size.width))
                .unwrap();
            let _ = app.update(Message::Event(Event::Window(window::Event::FileHovered(
                "sample.jar".into(),
            ))));
            assert!(app.mod_drop.hovered);
            simulator(&app)
                .snapshot(&app.theme())
                .unwrap()
                .matches_image(format!("{directory}/drop-{}.png", size.width))
                .unwrap();
            let _ = app.update(Message::Event(Event::Window(
                window::Event::FilesHoveredLeft,
            )));
            assert!(!app.mod_drop.hovered);
        }
        app.ai.prompt = "保留这个项目的草稿".into();
        let chat = app.workspace.current.id;
        let mut ui = simulator(&app);
        let bounds = ui
            .click(iced_test::selector::id(picker))
            .unwrap()
            .visible_bounds()
            .unwrap();
        let now = std::time::Instant::now();
        ui.simulate([
            Event::Window(window::Event::RedrawRequested(
                now - crate::motion::OPEN_DURATION,
            )),
            Event::Window(window::Event::RedrawRequested(now)),
        ]);
        if let Ok(directory) = std::env::var("MEMORIA_MOD_DROP_CAPTURE") {
            ui.snapshot(&app.theme())
                .unwrap()
                .matches_image(format!("{directory}/{picker}-{}.png", size.width))
                .unwrap();
        }
        // Native pick-list options are painted text, without text-selector nodes.
        // Move into the second option before pressing so the menu updates its hover.
        let option_y = if picker == "composer-project-picker" {
            // The composer's scroll viewport makes its native menu open upward.
            bounds.y - bounds.height * (app.instances.len() as f32 - 1.5)
        } else {
            bounds.y + bounds.height * 2.5
        };
        let position = iced::Point::new(bounds.center_x(), option_y);
        ui.point_at(position);
        ui.simulate([Event::Mouse(iced::mouse::Event::CursorMoved { position })]);
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(
            !messages.is_empty(),
            "{picker} {size:?}: {bounds:?}, click {position:?}"
        );
        for message in messages {
            let _ = app.update(message);
        }
        assert_eq!(
            app.workspace.current.project.as_ref().unwrap().instance_id,
            second
        );
        let _ = app.update(Message::Workspace(workspace::Message::OpenProject(first)));
        assert_eq!(app.workspace.current.id, chat);
        assert_eq!(app.ai.prompt, "保留这个项目的草稿");
    }
}
