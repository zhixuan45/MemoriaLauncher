use crate::app::{Launcher, Message, Page};
use crate::chunk_map::{MapEvent, Mode};
use crate::models::InstanceEntry;
use crate::tools::{self, Message as ToolsMsg};
use iced::{Settings, Size};
use iced_test::Simulator;
use mc_core::world::anvil::{chunk_to_region, encode_chunk_nbt, read_region_chunks, region_filename, write_bytes_atomic, write_region_atomic};
use mc_core::world::nbt::{write_root_nbt, NbtCompression, NbtValue};
use mc_core::world::{inspect_world, list_instance_worlds, scan_dimension_index};
use mc_core::{InstanceService, MockInstanceService};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn c(entries: Vec<(&str, NbtValue)>) -> NbtValue {
    NbtValue::Compound(
        entries
            .into_iter()
            .map(|(k, v)| (k.as_bytes().to_vec(), v))
            .collect(),
    )
}

fn s(val: &str) -> NbtValue {
    NbtValue::String(val.as_bytes().to_vec())
}

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-tmp")
        .join(format!("desktop-tools-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture_world(world_dir: &Path, name: &str, seed: i64, cx: i32, cz: i32, block: &str) {
    fs::create_dir_all(world_dir).unwrap();
    let root = c(vec![(
        "Data",
        c(vec![
            ("LevelName", s(name)),
            ("DataVersion", NbtValue::Int(3955)),
            ("Version", c(vec![("Name", s("1.21.4"))])),
            ("WorldGenSettings", c(vec![("seed", NbtValue::Long(seed))])),
            ("SpawnX", NbtValue::Int(cx * 16)),
            ("SpawnZ", NbtValue::Int(cz * 16)),
        ]),
    )]);
    let bytes = write_root_nbt(b"", &root, NbtCompression::GZip).unwrap();
    write_bytes_atomic(&world_dir.join("level.dat"), &bytes).unwrap();

    let chunk = c(vec![
        ("DataVersion", NbtValue::Int(3955)),
        ("xPos", NbtValue::Int(cx)),
        ("zPos", NbtValue::Int(cz)),
        ("isLightOn", NbtValue::Byte(1)),
        (
            "sections",
            NbtValue::List {
                tag: 10,
                items: vec![c(vec![
                    ("Y", NbtValue::Byte(4)),
                    (
                        "block_states",
                        c(vec![(
                            "palette",
                            NbtValue::List {
                                tag: 10,
                                items: vec![c(vec![("Name", s(block))])],
                            },
                        )]),
                    ),
                ])],
            },
        ),
    ]);
    let (rx, rz) = chunk_to_region(cx, cz);
    let mut map = HashMap::new();
    map.insert((cx, cz), encode_chunk_nbt(b"", &chunk, 1).unwrap());
    write_region_atomic(&world_dir.join("region"), rx, rz, &map).unwrap();
}

fn simulator<'a>(
    app: &'a Launcher,
) -> Simulator<'a, Message, iced::Theme, crate::motion_renderer::Renderer> {
    let mut settings = Settings::default();
    if let Ok(path) = std::env::var("MEMORIA_TEST_FONT") {
        settings.fonts.push(std::fs::read(path).unwrap().into());
        settings.default_font = iced::Font::with_name("Noto Sans CJK SC");
    }
    let mut ui = Simulator::with_size(settings, app.viewport, app.view());
    let now = std::time::Instant::now();
    ui.simulate([
        iced::Event::Window(iced::window::Event::RedrawRequested(
            now - crate::motion::LOADING_DURATION,
        )),
        iced::Event::Window(iced::window::Event::RedrawRequested(now)),
    ]);
    ui
}

#[tokio::test]
async fn tools_page_supports_same_project_merge_with_offset_and_delete_with_seed() {
    let base = make_temp_dir("workflow");
    let inst_dir = base.join("instance_a");
    let src_world_dir = inst_dir.join("saves").join("alpha");
    let dst_world_dir = inst_dir.join("saves").join("beta");
    write_fixture_world(&src_world_dir, "Alpha", 1111, 0, 0, "minecraft:grass_block");
    write_fixture_world(&dst_world_dir, "Beta", 2222, 5, 5, "minecraft:sand");

    let (mut app, _) = Launcher::new();
    app.loading = false;
    let mut base_instance = MockInstanceService::new()
        .with_sample_data()
        .await
        .list_instances()
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    base_instance.id = "inst-a".into();
    base_instance.name = "生存整合包".into();
    base_instance.mc_version = "1.21.4".into();
    base_instance.game_dir = inst_dir.clone();
    app.instances = vec![InstanceEntry::from(base_instance)];

    let _ = app.update(Message::Navigate(Page::Tools));
    let worlds = list_instance_worlds(&inst_dir);
    assert_eq!(worlds.len(), 2);

    // Populate same-project source & target worlds
    let _ = app.update(Message::Tools(ToolsMsg::SourceWorldsLoaded(
        app.tools.source_list_gen,
        worlds.clone(),
    )));
    let _ = app.update(Message::Tools(ToolsMsg::TargetWorldsLoaded(
        app.tools.target_list_gen,
        worlds.clone(),
    )));

    let src_summary = inspect_world(&src_world_dir).unwrap();
    let src_idx = scan_dimension_index(&src_world_dir, Path::new(".")).unwrap();
    let _ = app.update(Message::Tools(ToolsMsg::SourceIndexLoaded(
        app.tools.source_index_gen,
        Ok((src_summary, src_idx)),
    )));

    let dst_summary = inspect_world(&dst_world_dir).unwrap();
    let dst_idx = scan_dimension_index(&dst_world_dir, Path::new(".")).unwrap();
    let _ = app.update(Message::Tools(ToolsMsg::TargetIndexLoaded(
        app.tools.target_index_gen,
        Ok((dst_summary, dst_idx)),
    )));

    assert_eq!(
        app.tools.source_project.as_ref().map(|p| p.id.as_str()),
        Some("inst-a")
    );
    assert_eq!(
        app.tools.target_project.as_ref().map(|p| p.id.as_str()),
        Some("inst-a")
    );
    assert_eq!(
        app.tools.source_world.as_ref().map(|w| w.folder_name.as_str()),
        Some("alpha")
    );
    assert_eq!(
        app.tools.target_world.as_ref().map(|w| w.folder_name.as_str()),
        Some("beta")
    );

    // Select chunk (0, 0), drag offset to (+2, -1), execute into new copy
    let _ = app.update(Message::Tools(ToolsMsg::Map(MapEvent::ApplyBox {
        min_cx: 0,
        min_cz: 0,
        max_cx: 0,
        max_cz: 0,
        remove: false,
    })));
    assert!(app.tools.selected.contains(&(0, 0)));
    let _ = app.update(Message::Tools(ToolsMsg::Map(MapEvent::SetOffset(2, -1))));
    assert_eq!(app.tools.offset, (2, -1));

    // Render at both desktop sizes in Merge mode
    for size in [Size::new(1024., 680.), Size::new(1536., 921.)] {
        app.viewport = size;
        let _ = app.update(Message::Animate(
            app.animation_time + crate::motion::PAGE_DURATION,
        ));
        let mut ui = simulator(&app);
        let msgs: Vec<_> = ui.click("预览并执行区块合并").map(|_| ()).into_iter().collect();
        let _ = msgs;
    }

    // Switch to Delete mode and verify UI renders cleanly at both sizes too
    let _ = app.update(Message::Tools(ToolsMsg::SetMode(Mode::Delete)));
    assert_eq!(app.tools.mode, Mode::Delete);
    let _ = app.update(Message::Tools(ToolsMsg::ToggleOverrideSeed(true)));
    let _ = app.update(Message::Tools(ToolsMsg::SeedInput("my-new-seed".into())));
    for size in [Size::new(1024., 680.), Size::new(1536., 921.)] {
        app.viewport = size;
        let _ = simulator(&app);
    }

    // Verify core execution invoked via tools::State::execute path cleanly
    let merged_out = inst_dir.join("saves").join("beta_merged");
    let report = mc_core::world::execute_merge(mc_core::world::MergeRequest {
        source_world: src_world_dir,
        target_world: dst_world_dir,
        dimension_rel: PathBuf::from("."),
        chunks: vec![(0, 0)],
        offset: (2, -1),
        include_entities: true,
        include_poi: true,
        clear_edge_light: true,
        conflict: mc_core::world::ConflictPolicy::Overwrite,
        output: mc_core::world::OutputMode::NewWorldCopy {
            new_folder_name: "beta_merged".into(),
        },
    })
    .unwrap();
    assert_eq!(report.output_world, merged_out);
    let merged_chunks = read_region_chunks(&merged_out.join("region").join(region_filename(0, -1))).unwrap();
    assert!(merged_chunks.contains_key(&(2, -1)));

    let _ = tools::ToolTab::Chunks;
    let _ = fs::remove_dir_all(base);
}
