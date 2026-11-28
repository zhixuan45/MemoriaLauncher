use mc_core::{Instance, LoaderType, LocalClient};

#[derive(Debug, Clone)]
pub struct InstanceEntry {
    pub instance: Instance,
    pub loader: String,
    pub java: String,
    pub icon: usize,
    pub installed: bool,
    pub play_time: String,
    pub mods: String,
}

impl From<Instance> for InstanceEntry {
    fn from(instance: Instance) -> Self {
        let loader = instance
            .loader
            .as_ref()
            .map(|l| match l.loader_type {
                LoaderType::Fabric => "Fabric",
                LoaderType::Forge => "Forge",
                LoaderType::NeoForge => "NeoForge",
                LoaderType::Quilt => "Quilt",
                LoaderType::Vanilla => "Vanilla",
            })
            .unwrap_or("Vanilla")
            .to_owned();
        let icon = if matches!(
            instance.loader.as_ref().map(|l| &l.loader_type),
            Some(LoaderType::Forge | LoaderType::NeoForge)
        ) {
            1
        } else {
            0
        };
        Self {
            instance,
            loader,
            java: "Java 要求未知".into(),
            icon,
            installed: false,
            play_time: "未记录".into(),
            mods: "未统计".into(),
        }
    }
}

impl From<LocalClient> for InstanceEntry {
    fn from(client: LocalClient) -> Self {
        let mut entry = Self::from(client.instance);
        entry.installed = client.client_jar_present;
        entry.java = client
            .java_major
            .map(|v| format!("Java {v}"))
            .unwrap_or_else(|| "Java 要求未知".into());
        let mods = entry.instance.game_dir.join("mods");
        entry.mods = match std::fs::read_dir(&mods) {
            Ok(files) => {
                let count = files
                    .map(|file| {
                        file.and_then(|file| {
                            Ok(file.file_type()?.is_file()
                                && file
                                    .path()
                                    .extension()
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("jar")))
                        })
                    })
                    .collect::<Result<Vec<_>, _>>();
                match count {
                    Ok(files) => format!("{} 个", files.into_iter().filter(|v| *v).count()),
                    Err(_) => "读取失败".into(),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "0 个".into(),
            Err(_) => "读取失败".into(),
        };
        entry
    }
}
