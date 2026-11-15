use super::*;
fn page(offset: usize, id: &str) -> ResourcePage {
    ResourcePage {
        hits: vec![ResourceProject {
            project_id: id.into(),
            slug: id.into(),
            title: id.into(),
            description: "Fixture".into(),
            author: "author".into(),
            downloads: 1,
            categories: vec![],
            versions: vec![],
        }],
        offset,
        limit: 20,
        total_hits: 45,
    }
}
#[test]
fn switching_categories_rejects_old_search_and_detail_responses() {
    let mut state = State::default();
    let _ = state.category(1);
    let first = state.generation;
    let _ = state.update(Message::Loaded(first, Ok(page(0, "mod"))));
    let _ = state.update(Message::Select("mod".into()));
    let detail = state.detail_generation;
    assert!(state.detail_loading);
    let _ = state.category(4);
    let _ = state.update(Message::Loaded(first, Ok(page(0, "stale"))));
    let _ = state.update(Message::Versions(detail, "mod".into(), Ok(vec![])));
    assert!(state.loading);
    assert!(state.page.is_none());
    assert!(state.selected.is_none());
    let _ = state.update(Message::Loaded(state.generation, Ok(page(0, "shader"))));
    assert_eq!(state.page.as_ref().unwrap().hits[0].title, "shader");
    assert_eq!(state.kind, ResourceKind::Shader);
    assert!(!state.loading);
}
#[test]
fn pagination_and_details_use_the_applied_filters_and_retry_after_failure() {
    let mut state = State::default();
    let _ = state.update(Message::Query("sodium".into()));
    let _ = state.update(Message::Version("1.21.1".into()));
    let _ = state.update(Message::Loader("Fabric"));
    let _ = state.update(Message::Search);
    let _ = state.update(Message::Loaded(state.generation, Ok(page(0, "sodium"))));
    let _ = state.update(Message::Query("draft".into()));
    let _ = state.update(Message::Page(true));
    assert_eq!(state.applied.as_ref().unwrap().query, "sodium");
    assert_eq!(state.applied.as_ref().unwrap().offset, 20);
    assert_eq!(state.applied.as_ref().unwrap().loader, "fabric");
    let _ = state.update(Message::Loaded(state.generation, Err("HTTP 429".into())));
    assert!(!state.loading);
    assert!(state.notice.contains("429"));
    assert!(state.page.is_none());
    let _ = state.update(Message::Search);
    assert!(state.loading);
    assert_eq!(state.applied.as_ref().unwrap().query, "draft");
    assert_eq!(state.applied.as_ref().unwrap().offset, 0);
    let _ = state.update(Message::Loaded(state.generation, Ok(page(0, "current"))));
    assert_eq!(state.update(Message::Select("absent".into())).units(), 0);
    assert!(state.selected.is_none());
}

fn target(id: &str, loader: &str) -> InstanceChoice {
    InstanceChoice {
        id: id.into(),
        name: id.into(),
        root: PathBuf::from("C:/games"),
        game_version: "1.21.1".into(),
        loader: loader.into(),
    }
}
fn version(id: &str, game: &str, loader: &str) -> ResourceVersion {
    ResourceVersion {
        id: id.into(),
        name: id.into(),
        version_number: "1".into(),
        version_type: "release".into(),
        game_versions: vec![game.into()],
        loaders: vec![loader.into()],
        files: vec![mc_core::service::resources::ResourceFile {
            filename: "sample.jar".into(),
            size: 100,
        }],
        dependencies: vec![],
    }
}
fn loaded_state(kind: ResourceKind) -> State {
    let mut state = State::default();
    state.kind = kind;
    let _ = state.set_instances(
        vec![target("fabric", "fabric"), target("vanilla", "")],
        Some("fabric"),
    );
    let _ = state.update(Message::Loaded(state.generation, Ok(page(0, "sample"))));
    state
}
#[test]
fn unmatched_mod_keeps_card_and_target_switch_rejects_stale_responses() {
    let mut state = loaded_state(ResourceKind::Mod);
    let generation = state.compatibility_generation;
    let _ = state.update(Message::Compatibility(
        generation,
        "sample".into(),
        Ok(vec![]),
    ));
    assert_eq!(state.page.as_ref().unwrap().hits.len(), 1);
    assert!(state.install_request("sample", None).is_none());
    assert_eq!(install_label(&state, "sample"), "无匹配版本");
    let _ = state.update(Message::Select("sample".into()));
    let detail = state.detail_generation;
    let _ = state.update(Message::Target(target("vanilla", "")));
    let _ = state.update(Message::Compatibility(
        generation,
        "sample".into(),
        Ok(vec![version("old", "1.21.1", "fabric")]),
    ));
    let _ = state.update(Message::Versions(
        detail,
        "sample".into(),
        Ok(vec![version("old", "1.21.1", "fabric")]),
    ));
    assert!(state.versions.is_empty());
    assert!(state.compatible.is_empty());
    assert!(state.install_request("sample", None).is_none());
    assert_eq!(state.page.as_ref().unwrap().hits.len(), 1);
}
#[test]
fn card_and_detail_requests_include_target_and_only_real_matching_versions() {
    let mut state = loaded_state(ResourceKind::Mod);
    let _ = state.update(Message::Select("sample".into()));
    let _ = state.update(Message::Versions(
        state.detail_generation,
        "sample".into(),
        Ok(vec![
            version("wrong-loader", "1.21.1", "forge"),
            version("wrong-game", "1.20.1", "fabric"),
            version("good", "1.21.1", "fabric"),
            version("other", "1.21.1", "fabric"),
        ]),
    ));
    assert_eq!(state.versions.len(), 2);
    let card = state.install_request("sample", None).unwrap();
    assert_eq!(card.instance, "fabric");
    assert_eq!(card.root, PathBuf::from("C:/games"));
    assert_eq!(card.version, "good");
    assert_eq!(
        state
            .install_request("sample", Some("other"))
            .unwrap()
            .version,
        "other"
    );
    assert!(state
        .install_request("sample", Some("wrong-loader"))
        .is_none());
    assert!(state.install_request("absent", None).is_none());
    let _ = state.update(Message::InstallVersion("other".into()));
    let _ = state.update(Message::Select("sample".into()));
    assert!(state.install_version.is_none());
}
#[test]
fn packs_and_shaders_allow_different_game_versions_on_vanilla_targets() {
    for kind in [ResourceKind::Resourcepack, ResourceKind::Shader] {
        let mut state = loaded_state(kind);
        let _ = state.update(Message::Target(target("vanilla", "")));
        assert_eq!(state.version_filters(), (String::new(), String::new()));
        let _ = state.update(Message::Select("sample".into()));
        let _ = state.update(Message::Versions(
            state.detail_generation,
            "sample".into(),
            Ok(vec![version("legacy", "1.8.9", "iris")]),
        ));
        let request = state.install_request("sample", None).unwrap();
        assert_eq!(request.kind, kind);
        assert_eq!(request.instance, "vanilla");
        assert_eq!(request.version, "legacy");
    }
}
#[test]
fn instance_refresh_preserves_root_identity_and_invalidates_changed_environment() {
    let mut state = loaded_state(ResourceKind::Mod);
    let before = state.compatibility_generation;
    let mut other_root = target("fabric", "forge");
    other_root.root = PathBuf::from("D:/other");
    let _ = state.set_instances(
        vec![other_root.clone(), target("fabric", "fabric")],
        Some("fabric"),
    );
    assert_eq!(state.compatibility_generation, before);
    assert_eq!(
        state.selected_instance().unwrap().root,
        PathBuf::from("C:/games")
    );
    let mut changed = target("fabric", "forge");
    changed.game_version = "1.20.1".into();
    let _ = state.set_instances(vec![other_root, changed], None);
    assert_eq!(state.version_filters(), ("1.20.1".into(), "forge".into()));
    assert!(state.compatibility_generation > before);
    let _ = state.set_instances(vec![], None);
    assert!(state.selected_instance().is_none());
    assert!(state.install_request("sample", None).is_none());
}
#[test]
fn icons_decode_png_jpeg_webp_svg_and_reject_invalid_or_oversized_images() {
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8));
    for format in [
        image::ImageFormat::Png,
        image::ImageFormat::Jpeg,
        image::ImageFormat::WebP,
    ] {
        let mut bytes = std::io::Cursor::new(vec![]);
        image.write_to(&mut bytes, format).unwrap();
        assert!(matches!(
            decode_icon(bytes.into_inner()),
            Some(ProjectIcon::Png(_))
        ));
    }
    assert!(matches!(
        decode_icon(b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()),
        Some(ProjectIcon::Svg(_))
    ));
    assert!(decode_icon(b"invalid".to_vec()).is_none());
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(1025, 1));
    let mut bytes = std::io::Cursor::new(vec![]);
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    assert!(decode_icon(bytes.into_inner()).is_none());
}

#[test]
fn vanilla_loader_never_emits_mod_install_even_with_cached_versions() {
    for loader in ["", "vanilla"] {
        let mut state = loaded_state(ResourceKind::Mod);
        let vanilla = target("vanilla", loader);
        let _ = state.set_instances(vec![vanilla], None);
        state.compatible.insert(
            "sample".into(),
            Ok(vec![version("mod", "1.21.1", "fabric")]),
        );
        assert!(state.install_request("sample", None).is_none());
        assert_eq!(state.page.as_ref().unwrap().hits.len(), 1);
    }
}
