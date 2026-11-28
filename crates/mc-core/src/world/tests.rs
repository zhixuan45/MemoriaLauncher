use super::*;
use crate::world::anvil::{
    chunk_to_region, decode_chunk_nbt, encode_chunk_nbt, read_region_chunks, region_filename,
    write_bytes_atomic, write_region_atomic,
};
use crate::world::nbt::{write_root_nbt, NbtCompression, NbtValue};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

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
        .join(format!("memoria-world-test-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_test_level_dat(world_dir: &Path, name: &str, seed: i64, data_version: i32) {
    let root = c(vec![(
        "Data",
        c(vec![
            ("LevelName", s(name)),
            ("DataVersion", NbtValue::Int(data_version)),
            ("Version", c(vec![("Name", s("1.21.4"))])),
            (
                "WorldGenSettings",
                c(vec![
                    ("seed", NbtValue::Long(seed)),
                    (
                        "dimensions",
                        c(vec![(
                            "minecraft:overworld",
                            c(vec![(
                                "generator",
                                c(vec![
                                    ("seed", NbtValue::Long(seed)),
                                    ("biome_source", c(vec![("seed", NbtValue::Long(seed))])),
                                ]),
                            )]),
                        )]),
                    ),
                ]),
            ),
            ("SpawnX", NbtValue::Int(8)),
            ("SpawnZ", NbtValue::Int(-12)),
        ]),
    )]);
    let bytes = write_root_nbt(b"", &root, NbtCompression::GZip).unwrap();
    write_bytes_atomic(&world_dir.join("level.dat"), &bytes).unwrap();
}

fn make_modern_chunk(cx: i32, cz: i32, block_name: &str, sec_y: i32, data_version: i32) -> NbtValue {
    c(vec![
        ("DataVersion", NbtValue::Int(data_version)),
        ("xPos", NbtValue::Int(cx)),
        ("zPos", NbtValue::Int(cz)),
        ("isLightOn", NbtValue::Byte(1)),
        (
            "sections",
            NbtValue::List {
                tag: crate::world::nbt::TAG_COMPOUND,
                items: vec![c(vec![
                    ("Y", NbtValue::Byte(sec_y as i8)),
                    (
                        "block_states",
                        c(vec![(
                            "palette",
                            NbtValue::List {
                                tag: crate::world::nbt::TAG_COMPOUND,
                                items: vec![c(vec![("Name", s(block_name))])],
                            },
                        )]),
                    ),
                ])],
            },
        ),
        (
            "block_entities",
            NbtValue::List {
                tag: crate::world::nbt::TAG_COMPOUND,
                items: vec![c(vec![
                    ("id", s("minecraft:chest")),
                    ("x", NbtValue::Int(cx * 16 + 3)),
                    ("y", NbtValue::Int(64)),
                    ("z", NbtValue::Int(cz * 16 + 5)),
                ])],
            },
        ),
    ])
}

fn make_entities_chunk(cx: i32, cz: i32) -> NbtValue {
    c(vec![
        ("DataVersion", NbtValue::Int(3955)),
        ("Position", NbtValue::IntArray(vec![cx, cz])),
        (
            "Entities",
            NbtValue::List {
                tag: crate::world::nbt::TAG_COMPOUND,
                items: vec![c(vec![
                    ("id", s("minecraft:villager")),
                    (
                        "Pos",
                        NbtValue::List {
                            tag: crate::world::nbt::TAG_DOUBLE,
                            items: vec![
                                NbtValue::Double(cx as f64 * 16.0 + 2.5),
                                NbtValue::Double(65.0),
                                NbtValue::Double(cz as f64 * 16.0 + 7.5),
                            ],
                        },
                    ),
                    ("TileX", NbtValue::Int(cx * 16 + 2)),
                    ("TileZ", NbtValue::Int(cz * 16 + 7)),
                    (
                        "Passengers",
                        NbtValue::List {
                            tag: crate::world::nbt::TAG_COMPOUND,
                            items: vec![c(vec![(
                                "Pos",
                                NbtValue::List {
                                    tag: crate::world::nbt::TAG_DOUBLE,
                                    items: vec![
                                        NbtValue::Double(cx as f64 * 16.0 + 2.5),
                                        NbtValue::Double(66.0),
                                        NbtValue::Double(cz as f64 * 16.0 + 7.5),
                                    ],
                                },
                            )])],
                        },
                    ),
                ])],
            },
        ),
    ])
}

fn make_poi_chunk(cx: i32, cz: i32) -> NbtValue {
    c(vec![
        ("DataVersion", NbtValue::Int(3955)),
        (
            "Sections",
            c(vec![(
                "4",
                c(vec![(
                    "Records",
                    NbtValue::List {
                        tag: crate::world::nbt::TAG_COMPOUND,
                        items: vec![c(vec![
                            ("type", s("minecraft:home")),
                            (
                                "pos",
                                NbtValue::IntArray(vec![cx * 16 + 4, 65, cz * 16 + 9]),
                            ),
                        ])],
                    },
                )]),
            )]),
        ),
    ])
}

fn write_world_chunk(
    world_dir: &Path,
    cx: i32,
    cz: i32,
    block_name: &str,
    sec_y: i32,
    with_extras: bool,
) {
    let (rx, rz) = chunk_to_region(cx, cz);
    let reg_dir = world_dir.join("region");
    let mca = reg_dir.join(region_filename(rx, rz));
    let mut reg_map = if mca.is_file() {
        read_region_chunks(&mca).unwrap()
    } else {
        HashMap::new()
    };
    let nbt = make_modern_chunk(cx, cz, block_name, sec_y, 3955);
    reg_map.insert((cx, cz), encode_chunk_nbt(b"", &nbt, 100).unwrap());
    write_region_atomic(&reg_dir, rx, rz, &reg_map).unwrap();

    if with_extras {
        let ent_dir = world_dir.join("entities");
        let ent_mca = ent_dir.join(region_filename(rx, rz));
        let mut ent_map = if ent_mca.is_file() {
            read_region_chunks(&ent_mca).unwrap()
        } else {
            HashMap::new()
        };
        ent_map.insert(
            (cx, cz),
            encode_chunk_nbt(b"", &make_entities_chunk(cx, cz), 100).unwrap(),
        );
        write_region_atomic(&ent_dir, rx, rz, &ent_map).unwrap();

        let poi_dir = world_dir.join("poi");
        let poi_mca = poi_dir.join(region_filename(rx, rz));
        let mut poi_map = if poi_mca.is_file() {
            read_region_chunks(&poi_mca).unwrap()
        } else {
            HashMap::new()
        };
        poi_map.insert(
            (cx, cz),
            encode_chunk_nbt(b"", &make_poi_chunk(cx, cz), 100).unwrap(),
        );
        write_region_atomic(&poi_dir, rx, rz, &poi_map).unwrap();
    }
}

#[test]
fn nbt_roundtrip_and_seed_hashing() {
    assert_eq!(parse_minecraft_seed("1234567890"), 1234567890);
    assert_eq!(parse_minecraft_seed("-999"), -999);
    // Java "hello".hashCode() == 99162322
    assert_eq!(parse_minecraft_seed("hello"), 99162322);

    let root = c(vec![
        ("b", NbtValue::Byte(-12)),
        ("s", NbtValue::Short(1234)),
        ("i", NbtValue::Int(-567890)),
        ("l", NbtValue::Long(9876543210123)),
        ("f", NbtValue::Float(1.5)),
        ("d", NbtValue::Double(2.25)),
        ("ba", NbtValue::ByteArray(vec![1, -2, 3])),
        ("str", s("minecraft:grass_block")),
        (
            "empty_list",
            NbtValue::List {
                tag: crate::world::nbt::TAG_COMPOUND,
                items: vec![],
            },
        ),
        ("ia", NbtValue::IntArray(vec![10, 20, 30])),
        ("la", NbtValue::LongArray(vec![100, -200])),
    ]);
    let gz = write_root_nbt(b"Root", &root, NbtCompression::GZip).unwrap();
    let (name, decoded) = nbt::read_root_nbt(&gz, NbtCompression::GZip).unwrap();
    assert_eq!(name, b"Root");
    assert_eq!(decoded, root);
}

#[test]
fn merge_in_place_and_fill_empty_and_mcc_external() {
    let base = make_temp_dir("merge-basic");
    let saves = base.join("saves");
    let src = saves.join("src_world");
    let dst = saves.join("dst_world");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    write_test_level_dat(&src, "Source", 111, 3955);
    write_test_level_dat(&dst, "Target", 222, 3955);

    // Oversized external .mcc payload on (0, 0)
    let mut big_payload = encode_chunk_nbt(
        b"",
        &make_modern_chunk(0, 0, "minecraft:diamond_block", 4, 3955),
        55,
    )
    .unwrap();
    big_payload.external = true;
    let mut reg_map = HashMap::new();
    reg_map.insert((0, 0), big_payload);
    write_region_atomic(&src.join("region"), 0, 0, &reg_map).unwrap();
    assert!(src.join("region").join("c.0.0.mcc").is_file());

    write_world_chunk(&src, 1, 0, "minecraft:grass_block", 4, true);
    write_world_chunk(&dst, 1, 0, "minecraft:stone", 4, false);

    let report = execute_merge(MergeRequest {
        source_world: src.clone(),
        target_world: dst.clone(),
        dimension_rel: PathBuf::from("."),
        chunks: vec![(0, 0), (1, 0)],
        offset: (0, 0),
        include_entities: true,
        include_poi: true,
        clear_edge_light: false,
        conflict: ConflictPolicy::FillEmptyOnly,
        output: OutputMode::NewWorldCopy {
            new_folder_name: "dst_merged".into(),
        },
    })
    .unwrap();

    assert_eq!(report.affected_chunks, 1);
    assert_eq!(report.skipped_chunks, 1);
    let out = saves.join("dst_merged");
    assert!(out.join("region").join("c.0.0.mcc").is_file());
    let dst_idx = scan_dimension_index(&dst, Path::new(".")).unwrap();
    assert!(!dst_idx.chunks.contains(&(0, 0))); // Original target untouched!
    let out_idx = scan_dimension_index(&out, Path::new(".")).unwrap();
    assert!(out_idx.chunks.contains(&(0, 0)));
    assert!(out_idx.chunks.contains(&(1, 0)));

    let _ = fs::remove_dir_all(base);
}

#[test]
fn merge_with_cross_region_offset_translates_all_nbt_and_supports_same_world() {
    let base = make_temp_dir("merge-offset");
    let world = base.join("world");
    fs::create_dir_all(&world).unwrap();
    write_test_level_dat(&world, "Shared", 42, 3955);

    write_world_chunk(&world, 1, 2, "minecraft:gold_block", 4, true);

    // Same-world copy with offset (+35, -5) crossing region (0, 0) -> (1, -1)
    let report = execute_merge(MergeRequest {
        source_world: world.clone(),
        target_world: world.clone(),
        dimension_rel: PathBuf::from("."),
        chunks: vec![(1, 2)],
        offset: (35, -5),
        include_entities: true,
        include_poi: true,
        clear_edge_light: true,
        conflict: ConflictPolicy::Overwrite,
        output: OutputMode::InPlaceWithBackup,
    })
    .unwrap();

    assert_eq!(report.affected_chunks, 1);
    let backup = report.backup_dir.expect("backup dir");

    let target_coords = (36, -3);
    let (rx, rz) = chunk_to_region(target_coords.0, target_coords.1);
    assert_eq!((rx, rz), (1, -1));

    let reg_chunks = read_region_chunks(&world.join("region").join(region_filename(rx, rz))).unwrap();
    let (_, chunk_nbt) = decode_chunk_nbt(&reg_chunks[&target_coords]).unwrap();
    assert_eq!(chunk_nbt.get("xPos").and_then(|v| v.as_i32()), Some(36));
    assert_eq!(chunk_nbt.get("zPos").and_then(|v| v.as_i32()), Some(-3));
    assert_eq!(chunk_nbt.get("isLightOn").and_then(|v| v.as_i32()), Some(0));
    let be = &chunk_nbt.get("block_entities").unwrap().as_list().unwrap()[0];
    assert_eq!(be.get("x").and_then(|v| v.as_i32()), Some(36 * 16 + 3));
    assert_eq!(be.get("z").and_then(|v| v.as_i32()), Some(-3 * 16 + 5));

    let ent_chunks =
        read_region_chunks(&world.join("entities").join(region_filename(rx, rz))).unwrap();
    let (_, ent_nbt) = decode_chunk_nbt(&ent_chunks[&target_coords]).unwrap();
    let entity = &ent_nbt.get("Entities").unwrap().as_list().unwrap()[0];
    let pos = entity.get("Pos").unwrap().as_list().unwrap();
    assert!((pos[0].as_f64().unwrap() - (36.0 * 16.0 + 2.5)).abs() < 1e-6);
    assert!((pos[2].as_f64().unwrap() - (-3.0 * 16.0 + 7.5)).abs() < 1e-6);
    assert_eq!(entity.get("TileX").and_then(|v| v.as_i32()), Some(36 * 16 + 2));
    let passenger = &entity.get("Passengers").unwrap().as_list().unwrap()[0];
    let p_pos = passenger.get("Pos").unwrap().as_list().unwrap();
    assert!((p_pos[0].as_f64().unwrap() - (36.0 * 16.0 + 2.5)).abs() < 1e-6);

    let poi_chunks = read_region_chunks(&world.join("poi").join(region_filename(rx, rz))).unwrap();
    let (_, poi_nbt) = decode_chunk_nbt(&poi_chunks[&target_coords]).unwrap();
    let rec = &poi_nbt
        .get("Sections")
        .unwrap()
        .get("4")
        .unwrap()
        .get("Records")
        .unwrap()
        .as_list()
        .unwrap()[0];
    assert_eq!(
        rec.get("pos"),
        Some(&NbtValue::IntArray(vec![36 * 16 + 4, 65, -3 * 16 + 9]))
    );

    // Restore backup and verify newly created r.1.-1.mca is removed!
    restore_backup(&backup).unwrap();
    assert!(!world.join("region").join(region_filename(1, -1)).exists());
    assert!(!world.join("entities").join(region_filename(1, -1)).exists());
    assert!(!world.join("poi").join(region_filename(1, -1)).exists());

    let _ = fs::remove_dir_all(base);
}

#[test]
fn delete_chunks_updates_seed_and_restores_backup() {
    let base = make_temp_dir("delete-seed");
    let world = base.join("world");
    fs::create_dir_all(&world).unwrap();
    write_test_level_dat(&world, "Resettable", 100, 3955);
    write_world_chunk(&world, 0, 0, "minecraft:stone", 4, true);
    write_world_chunk(&world, 0, 1, "minecraft:sand", 4, true);

    let orig_mca = fs::read(world.join("region").join("r.0.0.mca")).unwrap();
    let new_seed = parse_minecraft_seed("memoria-seed-2026");

    let report = execute_delete(DeleteRequest {
        target_world: world.clone(),
        dimension_rel: PathBuf::from("."),
        chunks: vec![(0, 0)],
        include_entities: true,
        include_poi: true,
        override_seed: Some(new_seed),
        output: OutputMode::InPlaceWithBackup,
    })
    .unwrap();

    assert_eq!(report.affected_chunks, 1);
    let idx = scan_dimension_index(&world, Path::new(".")).unwrap();
    assert!(!idx.chunks.contains(&(0, 0)));
    assert!(idx.chunks.contains(&(0, 1)));
    let summary = inspect_world(&world).unwrap();
    assert_eq!(summary.seed, Some(new_seed));

    restore_backup(report.backup_dir.as_ref().unwrap()).unwrap();
    assert_eq!(
        fs::read(world.join("region").join("r.0.0.mca")).unwrap(),
        orig_mca
    );
    assert_eq!(inspect_world(&world).unwrap().seed, Some(100));

    let _ = fs::remove_dir_all(base);
}

#[test]
fn topdown_tile_renderer_produces_distinct_colors_and_alpha() {
    let base = make_temp_dir("render-tile");
    let world = base.join("world");
    fs::create_dir_all(&world).unwrap();
    write_world_chunk(&world, 0, 0, "minecraft:grass_block", 4, false);
    write_world_chunk(&world, 1, 0, "minecraft:water", 4, false);

    let tile = render_region_tile(&world, Path::new("."), 0, 0)
        .unwrap()
        .expect("tile");
    assert_eq!(tile.width, TILE_SIZE);
    assert_eq!(tile.height, TILE_SIZE);
    assert_eq!(tile.rgba.len(), (TILE_SIZE * TILE_SIZE * 4) as usize);

    // Chunk (0, 0) pixel (2, 2) -> green grass, alpha = 255
    let grass_idx = (2 * TILE_SIZE as usize + 2) * 4;
    assert_eq!(tile.rgba[grass_idx + 3], 255);
    assert!(tile.rgba[grass_idx + 1] > tile.rgba[grass_idx]);

    // Chunk (1, 0) pixel (10, 2) -> blue water, alpha = 255
    let water_idx = (2 * TILE_SIZE as usize + 10) * 4;
    assert_eq!(tile.rgba[water_idx + 3], 255);
    assert!(tile.rgba[water_idx + 2] > tile.rgba[water_idx]);

    // Unpopulated chunk (5, 5) -> transparent alpha = 0
    let empty_idx = (42 * TILE_SIZE as usize + 42) * 4;
    assert_eq!(tile.rgba[empty_idx + 3], 0);

    let _ = fs::remove_dir_all(base);
}
