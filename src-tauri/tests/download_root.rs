//! The download folder a system hands the app. It can be set only once in a
//! process, so it is tested on its own.

use pawchive_downloader_lib::settings;

#[test]
fn the_folder_the_system_gives_is_where_downloads_go() {
    assert_eq!(settings::download_root(), None);
    let root = std::path::PathBuf::from("phone").join("Download");
    settings::set_download_root(root.clone());
    settings::set_download_root("another".into());
    assert_eq!(settings::download_root(), Some(root.clone()));
    assert_eq!(
        settings::default_download_dir(),
        root.join("Pawchive").to_string_lossy()
    );
}
