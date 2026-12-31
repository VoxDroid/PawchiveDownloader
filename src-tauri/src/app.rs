//! The shell: window, tray icon, notifications, live updates to the
//! interface, start at login and the single-instance handoff. The tray,
//! start at login, close to tray and the clipboard watcher are desktop only;
//! Android has its own part in `android.rs`.

#[cfg(desktop)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
#[cfg(desktop)]
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem};
#[cfg(desktop)]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
#[cfg(desktop)]
use tauri::window::{ProgressBarState, ProgressBarStatus};
#[cfg(desktop)]
use tauri::WindowEvent;
use tauri::{AppHandle, Emitter, Manager, Runtime};
#[cfg(desktop)]
use tauri_plugin_autostart::AutoLaunchManager;
use tauri_plugin_notification::{Notification, NotificationBuilder};
#[cfg(desktop)]
use tauri_plugin_opener::Opener;

use crate::core::Core;
use crate::inside::Media;
use crate::jobs::engine::Hooks;
use crate::jobs::model::{Job, JobStatus};
use crate::net::remote;
use crate::settings::Settings;
use crate::store::records::HistoryEntry;
use crate::updates::{self, UpdateInfo};

pub const TRAY_ID: &str = "main";
/// The newest version a notification named.
const TOLD_KEY: &str = "update.told";
#[cfg(desktop)]
static TRAY_HINT_SHOWN: AtomicBool = AtomicBool::new(false);
static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn emit<R: Runtime, S: Serialize + Clone>(app: &AppHandle<R>, event: &str, payload: &S) {
    let _ = app.emit(event, payload.clone());
}

/// The few strings the native side shows (tray menu, notifications).
#[cfg_attr(mobile, allow(dead_code))]
struct Words {
    show: &'static str,
    pause: &'static str,
    resume: &'static str,
    check: &'static str,
    folder: &'static str,
    quit: &'static str,
    finished: &'static str,
    failed: &'static str,
    new_posts: &'static str,
    tray_title: &'static str,
    tray_body: &'static str,
    /// The same on a Mac, where the icon is in the menu bar.
    tray_body_mac: &'static str,
    update_title: &'static str,
    update_body: &'static str,
    all_done: &'static str,
    batch_body: &'static str,
    batch_failed: &'static str,
}

fn words(lang: &str) -> Words {
    match lang {
        "ja" => Words {
            show: "ウィンドウを表示",
            pause: "すべて一時停止",
            resume: "すべて再開",
            check: "ウォッチリストを確認",
            folder: "ダウンロードフォルダーを開く",
            quit: "終了",
            finished: "ダウンロード完了",
            failed: "エラーありで完了",
            new_posts: "{count} 件の新しい投稿",
            tray_title: "バックグラウンドで実行中",
            tray_body: "トレイアイコンから再度開けます。",
            all_done: "すべてのダウンロードが完了",
            batch_body: "{jobs} 件のダウンロード、{files} 個のファイルを保存",
            batch_failed: "{failed} 個のファイルをダウンロードできませんでした",
            tray_body_mac: "メニューバーのアイコンから再度開けます。",
            update_title: "バージョン {version} が利用できます",
            update_body: "公式ビルドは Ko-fi にあります。インストールは手動です。",
        },
        "ko" => Words {
            show: "창 표시",
            pause: "모두 일시 정지",
            resume: "모두 재개",
            check: "관심 목록 확인",
            folder: "다운로드 폴더 열기",
            quit: "종료",
            finished: "다운로드 완료",
            failed: "오류와 함께 완료",
            new_posts: "새 게시물 {count}개",
            tray_title: "백그라운드에서 실행 중",
            tray_body: "트레이 아이콘에서 다시 열 수 있습니다.",
            all_done: "모든 다운로드 완료",
            batch_body: "다운로드 {jobs}개, 파일 {files}개 저장",
            batch_failed: "파일 {failed}개를 다운로드하지 못했습니다",
            tray_body_mac: "메뉴 막대 아이콘에서 다시 열 수 있습니다.",
            update_title: "버전 {version}을 사용할 수 있습니다",
            update_body: "공식 빌드는 Ko-fi에 있습니다. 설치는 직접 합니다.",
        },
        "zh_CN" => Words {
            show: "显示窗口",
            pause: "全部暂停",
            resume: "全部继续",
            check: "检查关注列表",
            folder: "打开下载文件夹",
            quit: "退出",
            finished: "下载完成",
            failed: "完成但有错误",
            new_posts: "{count} 个新帖子",
            tray_title: "正在后台运行",
            tray_body: "可从托盘图标重新打开。",
            all_done: "全部下载完成",
            batch_body: "{jobs} 个下载，已保存 {files} 个文件",
            batch_failed: "{failed} 个文件无法下载",
            tray_body_mac: "可从菜单栏图标重新打开。",
            update_title: "版本 {version} 已发布",
            update_body: "官方构建在 Ko-fi 上，需要手动安装。",
        },
        "es" => Words {
            show: "Mostrar ventana",
            pause: "Pausar todo",
            resume: "Reanudar todo",
            check: "Revisar seguimiento",
            folder: "Abrir carpeta de descargas",
            quit: "Salir",
            finished: "Descarga terminada",
            failed: "Terminada con errores",
            new_posts: "Publicaciones nuevas: {count}",
            tray_title: "Sigue en segundo plano",
            tray_body: "Vuelve a abrirlo desde el icono de la bandeja.",
            all_done: "Todas las descargas terminaron",
            batch_body: "Descargas: {jobs}, archivos guardados: {files}",
            batch_failed: "Archivos que no se pudieron descargar: {failed}",
            tray_body_mac: "Vuelve a abrirlo desde el icono de la barra de menús.",
            update_title: "La versión {version} está disponible",
            update_body: "Las compilaciones oficiales están en Ko-fi. La instalas tú.",
        },
        "pt_BR" => Words {
            show: "Mostrar janela",
            pause: "Pausar tudo",
            resume: "Retomar tudo",
            check: "Verificar acompanhamento",
            folder: "Abrir pasta de downloads",
            quit: "Sair",
            finished: "Download concluído",
            failed: "Concluído com erros",
            new_posts: "Novas publicações: {count}",
            tray_title: "Rodando em segundo plano",
            tray_body: "Abra de novo pelo ícone da bandeja.",
            all_done: "Todos os downloads concluídos",
            batch_body: "Downloads: {jobs}, arquivos salvos: {files}",
            batch_failed: "Arquivos que não puderam ser baixados: {failed}",
            tray_body_mac: "Abra de novo pelo ícone da barra de menus.",
            update_title: "A versão {version} está disponível",
            update_body: "As versões oficiais estão no Ko-fi. A instalação é manual.",
        },
        "ru" => Words {
            show: "Показать окно",
            pause: "Приостановить все",
            resume: "Возобновить все",
            check: "Проверить отслеживание",
            folder: "Открыть папку загрузок",
            quit: "Выход",
            finished: "Загрузка завершена",
            failed: "Завершено с ошибками",
            new_posts: "Новых публикаций: {count}",
            tray_title: "Работает в фоне",
            tray_body: "Откройте снова через значок в трее.",
            all_done: "Все загрузки завершены",
            batch_body: "Загрузок: {jobs}, сохранено файлов: {files}",
            batch_failed: "Не удалось скачать файлов: {failed}",
            tray_body_mac: "Откройте снова через значок в строке меню.",
            update_title: "Доступна версия {version}",
            update_body: "Официальные сборки есть на Ko-fi. Устанавливать нужно вручную.",
        },
        "de" => Words {
            show: "Fenster anzeigen",
            pause: "Alle pausieren",
            resume: "Alle fortsetzen",
            check: "Beobachtungsliste prüfen",
            folder: "Download-Ordner öffnen",
            quit: "Beenden",
            finished: "Download fertig",
            failed: "Mit Fehlern beendet",
            new_posts: "Neue Beiträge: {count}",
            tray_title: "Läuft im Hintergrund",
            tray_body: "Über das Symbol im Infobereich wieder öffnen.",
            all_done: "Alle Downloads fertig",
            batch_body: "Downloads: {jobs}, gespeicherte Dateien: {files}",
            batch_failed: "Nicht geladene Dateien: {failed}",
            tray_body_mac: "Über das Symbol in der Menüleiste wieder öffnen.",
            update_title: "Version {version} ist verfügbar",
            update_body: "Offizielle Builds gibt es auf Ko-fi. Die Installation machst du selbst.",
        },
        "fr" => Words {
            show: "Afficher la fenêtre",
            pause: "Tout suspendre",
            resume: "Tout reprendre",
            check: "Vérifier la liste de suivi",
            folder: "Ouvrir le dossier de téléchargement",
            quit: "Quitter",
            finished: "Téléchargement terminé",
            failed: "Terminé avec des erreurs",
            new_posts: "Nouvelles publications : {count}",
            tray_title: "Toujours en arrière-plan",
            tray_body: "Rouvrez-le depuis l'icône de la zone de notification.",
            all_done: "Tous les téléchargements sont terminés",
            batch_body: "Téléchargements : {jobs}, fichiers enregistrés : {files}",
            batch_failed: "Fichiers non téléchargés : {failed}",
            tray_body_mac: "Rouvrez-le depuis l'icône de la barre des menus.",
            update_title: "La version {version} est disponible",
            update_body: "Les versions officielles sont sur Ko-fi. L'installation reste manuelle.",
        },
        "zh_TW" => Words {
            show: "顯示視窗",
            pause: "全部暫停",
            resume: "全部繼續",
            check: "立即檢查追蹤清單",
            folder: "開啟下載資料夾",
            quit: "結束",
            finished: "下載完成",
            failed: "已完成，但有錯誤",
            new_posts: "新貼文：{count}",
            tray_title: "仍在背景執行",
            tray_body: "可從系統匣圖示重新開啟。",
            all_done: "所有下載已完成",
            batch_body: "下載項目：{jobs}，已儲存檔案：{files}",
            batch_failed: "無法下載的檔案：{failed}",
            tray_body_mac: "可從選單列圖示重新開啟。",
            update_title: "版本 {version} 已推出",
            update_body: "官方版本在 Ko-fi 上，需要手動安裝。",
        },
        "it" => Words {
            show: "Mostra finestra",
            pause: "Metti tutto in pausa",
            resume: "Riprendi tutto",
            check: "Controlla ora i seguiti",
            folder: "Apri la cartella dei download",
            quit: "Esci",
            finished: "Download terminato",
            failed: "Terminato con errori",
            new_posts: "Nuovi post: {count}",
            tray_title: "L'app è ancora attiva in background",
            tray_body: "Riaprila dall'icona nell'area di notifica.",
            all_done: "Tutti i download sono terminati",
            batch_body: "Download: {jobs}, file salvati: {files}",
            batch_failed: "File che non è stato possibile scaricare: {failed}",
            tray_body_mac: "Riaprila dall'icona nella barra dei menu.",
            update_title: "È disponibile la versione {version}",
            update_body: "Le build ufficiali sono su Ko-fi. L’installazione è manuale.",
        },
        "fil" => Words {
            show: "Ipakita ang window",
            pause: "I-pause lahat",
            resume: "Ituloy lahat",
            check: "I-check ang watchlist ngayon",
            folder: "Buksan ang download folder",
            quit: "Isara ang app",
            finished: "Tapos na ang download",
            failed: "Tapos na, pero may mga error",
            new_posts: "Mga bagong post: {count}",
            tray_title: "Tumatakbo pa rin sa background",
            tray_body: "Buksan ulit mula sa icon sa tray.",
            all_done: "Tapos na lahat ng download",
            batch_body: "Mga download: {jobs}, mga na-save na file: {files}",
            batch_failed: "Mga file na hindi na-download: {failed}",
            tray_body_mac: "Buksan ulit mula sa icon sa menu bar.",
            update_title: "May bersyong {version} na",
            update_body: "Nasa Ko-fi ang mga official build. Ikaw ang mag-i-install.",
        },
        "id" => Words {
            show: "Tampilkan jendela",
            pause: "Jeda semua",
            resume: "Lanjutkan semua",
            check: "Periksa daftar pantauan sekarang",
            folder: "Buka folder unduhan",
            quit: "Keluar",
            finished: "Unduhan selesai",
            failed: "Selesai dengan kesalahan",
            new_posts: "Postingan baru: {count}",
            tray_title: "Masih berjalan di latar belakang",
            tray_body: "Buka lagi lewat ikon di area notifikasi.",
            all_done: "Semua unduhan selesai",
            batch_body: "Unduhan: {jobs}, file tersimpan: {files}",
            batch_failed: "File yang tidak bisa diunduh: {failed}",
            tray_body_mac: "Buka lagi lewat ikon di bilah menu.",
            update_title: "Versi {version} tersedia",
            update_body: "Build resmi ada di Ko-fi. Pemasangan dilakukan sendiri.",
        },
        "vi" => Words {
            show: "Hiện cửa sổ",
            pause: "Tạm dừng tất cả",
            resume: "Tiếp tục tất cả",
            check: "Kiểm tra danh sách theo dõi ngay",
            folder: "Mở thư mục tải xuống",
            quit: "Thoát",
            finished: "Đã tải xong",
            failed: "Đã xong, có lỗi",
            new_posts: "Bài đăng mới: {count}",
            tray_title: "Vẫn đang chạy nền",
            tray_body: "Mở lại từ biểu tượng ở khay hệ thống.",
            all_done: "Mọi lượt tải đã xong",
            batch_body: "Lượt tải: {jobs}, tệp đã lưu: {files}",
            batch_failed: "Tệp không tải được: {failed}",
            tray_body_mac: "Mở lại từ biểu tượng trên thanh menu.",
            update_title: "Đã có phiên bản {version}",
            update_body: "Bản dựng chính thức có trên Ko-fi. Bạn tự cài đặt.",
        },
        "th" => Words {
            show: "แสดงหน้าต่าง",
            pause: "หยุดชั่วคราวทั้งหมด",
            resume: "ทำต่อทั้งหมด",
            check: "ตรวจสอบรายการติดตามเลย",
            folder: "เปิดโฟลเดอร์ดาวน์โหลด",
            quit: "ออกจากแอป",
            finished: "ดาวน์โหลดเสร็จแล้ว",
            failed: "เสร็จแบบมีข้อผิดพลาด",
            new_posts: "โพสต์ใหม่: {count}",
            tray_title: "ยังทำงานอยู่เบื้องหลัง",
            tray_body: "เปิดอีกครั้งได้จากไอคอนในถาดระบบ",
            all_done: "ดาวน์โหลดเสร็จทั้งหมดแล้ว",
            batch_body: "ดาวน์โหลด: {jobs}, ไฟล์ที่บันทึก: {files}",
            batch_failed: "ไฟล์ที่ดาวน์โหลดไม่ได้: {failed}",
            tray_body_mac: "เปิดอีกครั้งได้จากไอคอนในแถบเมนู",
            update_title: "มีเวอร์ชัน {version} แล้ว",
            update_body: "บิลด์ทางการอยู่บน Ko-fi คุณต้องติดตั้งเอง",
        },
        _ => Words {
            show: "Show window",
            pause: "Pause all",
            resume: "Resume all",
            check: "Check watchlist now",
            folder: "Open download folder",
            quit: "Quit",
            finished: "Download finished",
            failed: "Finished with errors",
            new_posts: "New posts: {count}",
            tray_title: "Still running in the background",
            tray_body: "Open it again from the tray icon.",
            all_done: "All downloads finished",
            batch_body: "Downloads: {jobs}, files saved: {files}",
            batch_failed: "Files that could not be downloaded: {failed}",
            tray_body_mac: "Open it again from the menu bar icon.",
            update_title: "Version {version} is available",
            update_body: "Official builds are on Ko-fi. Installing is up to you.",
        },
    }
}

/// The download service's notification on Android.
pub struct ServiceWords {
    pub downloading: &'static str,
    /// The notification channel, as listed in the system settings.
    pub channel: &'static str,
    /// The channel of what tells that something is done.
    pub messages: &'static str,
}

pub fn service_words(lang: &str) -> ServiceWords {
    let (downloading, channel, messages) = match lang {
        "ja" => ("ダウンロード中", "ダウンロード", "通知"),
        "ko" => ("다운로드 중", "다운로드", "알림"),
        "zh_CN" => ("正在下载", "下载", "通知"),
        "es" => ("Descargando", "Descargas", "Notificaciones"),
        "pt_BR" => ("Baixando", "Downloads", "Notificações"),
        "ru" => ("Идёт загрузка", "Загрузки", "Уведомления"),
        "de" => ("Wird heruntergeladen", "Downloads", "Benachrichtigungen"),
        "fr" => (
            "Téléchargement en cours",
            "Téléchargements",
            "Notifications",
        ),
        "zh_TW" => ("下載中", "下載", "通知"),
        "it" => ("Download in corso", "Download", "Notifiche"),
        "fil" => ("Nagda-download", "Mga Download", "Mga Notification"),
        "id" => ("Mengunduh", "Unduhan", "Notifikasi"),
        "vi" => ("Đang tải", "Tải xuống", "Thông báo"),
        "th" => ("กำลังดาวน์โหลด", "ดาวน์โหลด", "การแจ้งเตือน"),
        _ => ("Downloading", "Downloads", "Notifications"),
    };
    ServiceWords {
        downloading,
        channel,
        messages,
    }
}

/// The system language where the environment does not tell it (Android
/// apps get no `LANG`): set once by the shell at start.
static SYSTEM_LOCALE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_system_locale(locale: String) {
    let _ = SYSTEM_LOCALE.set(locale);
}

/// The UI language from settings, resolving "auto" from the system locale.
pub fn language(core: &Core) -> String {
    let lang = core.settings().language;
    if lang != "auto" {
        return lang;
    }
    language_of(&sys_locale())
}

/// The language of the app closest to a system locale such as `pt-PT`.
fn language_of(locale: &str) -> String {
    let sys = locale.to_lowercase().replace('-', "_");
    let mut parts = sys.split(['_', '.', '@']);
    let base = parts.next().unwrap_or("en").to_string();
    let rest: Vec<&str> = parts.collect();
    // (The script says more than the place: `zh_Hans_HK` is simplified.)
    let traditional = rest.iter().any(|p| ["hant", "tw", "hk", "mo"].contains(p));
    // (`tl` and `in` are older names of the same languages.)
    let base = match base.as_str() {
        "zh" if traditional && !rest.contains(&"hans") => "zh_TW".into(),
        "zh" => "zh_CN".into(),
        "pt" => "pt_BR".into(),
        "tl" => "fil".into(),
        "in" => "id".into(),
        _ => base,
    };
    if crate::settings::LOCALES.contains(&base.as_str()) {
        base
    } else {
        "en".into()
    }
}

fn sys_locale() -> String {
    if let Some(locale) = SYSTEM_LOCALE.get() {
        return locale.clone();
    }
    env_locale(|var| std::env::var(var).ok()).unwrap_or_else(os_locale)
}

/// The locale the environment names, the most specific variable first.
fn env_locale(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(var)
        .find(|v| !v.is_empty())
}

fn os_locale() -> String {
    #[cfg(windows)]
    return culture_of(&crate::power::system_program(
        r"WindowsPowerShell\v1.0\powershell.exe",
    ));
    #[cfg(not(windows))]
    "en".into()
}

/// The system's language as `shell` (PowerShell) says it, else English.
#[cfg(windows)]
fn culture_of(shell: &std::path::Path) -> String {
    std::process::Command::new(shell)
        .args(["-NoProfile", "-Command", "(Get-Culture).Name"])
        .creation_flags(0x08000000)
        .output()
        .map_or_else(
            |_| "en".into(),
            |out| String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// The number of the notification about new posts, by which a click on it is
/// told apart.
const NEW_POSTS_ID: i32 = 7001;

pub fn notify<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    show_notification(app, title, body, None);
}

/// Tells of new posts. On a computer, a click on it opens the watchlist.
pub fn notify_new_posts<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    let id = new_posts_id(cfg!(target_os = "android"));
    show_notification(app, title, body, id);
}

/// A phone has no click to tell apart, and would replace the news of the check
/// before with a notification of the same number.
fn new_posts_id(phone: bool) -> Option<i32> {
    (!phone).then_some(NEW_POSTS_ID)
}

fn show_notification<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str, id: Option<i32>) {
    // Not `app.notification()`, which panics without the plugin (tests).
    if let Some(notification) = app.try_state::<Notification<R>>() {
        let message = numbered(notification.builder().title(title).body(body), id);
        #[cfg(target_os = "android")]
        let message = {
            use tauri_plugin_notification::Channel;
            // (Making it again only updates its name: the language may change.)
            let lang = app.try_state::<Arc<Core>>().map(|core| language(&core));
            let name = service_words(&lang.unwrap_or_default()).messages;
            let _ = notification.create_channel(Channel::builder("messages", name).build());
            message.channel_id("messages").icon("ic_stat_download")
        };
        let _ = message.show();
    }
}

/// Gives a notification its number, where it has one of its own.
fn numbered<R: Runtime>(
    message: NotificationBuilder<R>,
    id: Option<i32>,
) -> NotificationBuilder<R> {
    match id {
        Some(id) => message.id(id),
        None => message,
    }
}

/// Brings up the watchlist when the notification about new posts is clicked.
/// (Windows reports a click only while the notification is on screen.)
#[cfg(desktop)]
pub fn watch_notification_clicks<R: Runtime>(app: &AppHandle<R>) {
    if let Some(notification) = app.try_state::<Notification<R>>() {
        let app = app.clone();
        let _ =
            notification.on_action(move |done| clicked(&app, done.notification().map(|n| n.id())));
    }
}

#[cfg(desktop)]
fn clicked<R: Runtime>(app: &AppHandle<R>, id: Option<i32>) {
    if id == Some(NEW_POSTS_ID) {
        show_main(app);
        emit(app, "open-watch", &());
    }
}

#[cfg(desktop)]
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Every change of settings ends here: what the system keeps beside them (the
/// entry for starting at sign-in, the words of the tray, how large the window
/// shows its content) moves along, and the window is told.
pub fn settings_changed<R: Runtime>(app: &AppHandle<R>, previous: &Settings, next: &Settings) {
    #[cfg(desktop)]
    {
        if previous.launch_at_login != next.launch_at_login {
            set_autostart(app, next.launch_at_login);
        }
        if previous.language != next.language {
            refresh_tray_menu(app);
        }
        if previous.text_size != next.text_size {
            if let Some(window) = app.get_webview_window("main") {
                crate::window::show_at(&window, previous.text_size, next.text_size);
            }
        }
    }
    #[cfg(mobile)]
    let _ = previous;
    emit(app, "settings", next);
}

/// Puts the entry for starting at sign-in in step with the setting when the
/// app starts. It can be left over from before a reset, be missing on a new
/// computer, or name a program that was moved or replaced since. An entry that
/// is right is left alone, and so is one switched off in the system: writing
/// it anew would switch it on again.
#[cfg(desktop)]
pub fn sync_autostart<R: Runtime>(app: &AppHandle<R>, core: &Core) {
    // An AppImage is named by its own file, not by where it unpacked itself.
    #[cfg(target_os = "linux")]
    let image = std::env::var_os("APPIMAGE").map(PathBuf::from);
    #[cfg(not(target_os = "linux"))]
    let image = None::<PathBuf>;
    let program = image.or_else(|| std::env::current_exe().ok());
    // (A Mac's entry names the program by its real path.)
    #[cfg(target_os = "macos")]
    let program = program.map(|p| p.canonicalize().unwrap_or(p));
    let name = &app.package_info().name;
    let entry = autostart_entry(name);
    let (wanted, off) = (core.settings().launch_at_login, switched_off(name));
    let fix =
        program.and_then(|p| autostart_fix(wanted, entry.as_deref(), &p.to_string_lossy(), off));
    if let Some(on) = fix {
        set_autostart(app, on);
    }
}

/// Whether to write the entry anew or to remove it; None leaves it. Only an
/// entry of this very program is removed: another copy keeps its own.
#[cfg(desktop)]
fn autostart_fix(wanted: bool, entry: Option<&str>, program: &str, off: bool) -> Option<bool> {
    let ours = entry.is_some_and(|e| e.contains(program));
    // (A Linux desktop writes into the entry that it is off.)
    let off = off
        || entry.is_some_and(|e| {
            e.lines()
                .any(|l| matches!(l.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false"))
        });
    match (wanted, ours) {
        (true, false) if !off => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// Whether Windows has the entry of `name` switched off (Task Manager, or
/// Settings > Apps > Startup). It keeps that beside the entry.
#[cfg(windows)]
fn switched_off(name: &str) -> bool {
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};
    const NOTES: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    [CURRENT_USER, LOCAL_MACHINE].iter().any(|root| {
        let note = root.open(NOTES).and_then(|key| key.get_value(name));
        says_off(note.as_deref().unwrap_or_default())
    })
}

/// Windows' note: it ends in the time the entry was switched off, or in zeros.
#[cfg(windows)]
fn says_off(note: &[u8]) -> bool {
    note.len() >= 8 && note[note.len() - 8..].iter().any(|b| *b != 0)
}

#[cfg(all(desktop, not(windows)))]
fn switched_off(_name: &str) -> bool {
    false
}

/// The system's entry for starting `name` at sign-in, where there is one. Read
/// only; the autostart plugin writes it.
#[cfg(windows)]
fn autostart_entry(name: &str) -> Option<String> {
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    [CURRENT_USER, LOCAL_MACHINE]
        .iter()
        .find_map(|root| root.open(RUN).and_then(|key| key.get_string(name)).ok())
}

#[cfg(all(desktop, not(windows)))]
fn autostart_entry(name: &str) -> Option<String> {
    let file = if cfg!(target_os = "macos") {
        format!("Library/LaunchAgents/{name}.plist")
    } else {
        format!(".config/autostart/{name}.desktop")
    };
    std::fs::read_to_string(dirs::home_dir()?.join(file)).ok()
}

#[cfg(desktop)]
pub fn set_autostart<R: Runtime>(app: &AppHandle<R>, on: bool) {
    #[cfg(test)]
    if let Some(core) = app.try_state::<Arc<Core>>() {
        seam!("autostart", format!("{} {on}", core.data_dir.display()));
    }
    let Some(launcher) = app.try_state::<AutoLaunchManager>() else {
        return;
    };
    let _ = if on {
        launcher.enable()
    } else {
        launcher.disable()
    };
}

pub fn quit<R: Runtime>(app: &AppHandle<R>) {
    QUITTING.store(true, Ordering::Relaxed);
    if let Some(core) = app.try_state::<Arc<Core>>() {
        core.shutdown();
    }
    app.exit(0);
}

#[cfg(desktop)]
fn tray_menu<R: Runtime>(app: &AppHandle<R>, lang: &str) -> tauri::Result<Menu<R>> {
    let w = words(lang);
    MenuBuilder::new(app)
        .item(&MenuItemBuilder::with_id("show", w.show).build(app)?)
        .item(&PredefinedMenuItem::separator(app)?)
        .item(&MenuItemBuilder::with_id("pause", w.pause).build(app)?)
        .item(&MenuItemBuilder::with_id("resume", w.resume).build(app)?)
        .item(&MenuItemBuilder::with_id("check", w.check).build(app)?)
        .item(&MenuItemBuilder::with_id("folder", w.folder).build(app)?)
        .item(&PredefinedMenuItem::separator(app)?)
        .item(&MenuItemBuilder::with_id("quit", w.quit).build(app)?)
        .build()
}

#[cfg(desktop)]
pub fn refresh_tray_menu<R: Runtime>(app: &AppHandle<R>) {
    let Some(core) = app.try_state::<Arc<Core>>() else {
        return;
    };
    seam!(
        "tray",
        format!("{} {}", core.data_dir.display(), core.settings().language)
    );
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Ok(menu) = tray_menu(app, &language(&core)) {
        let _ = tray.set_menu(Some(menu));
    }
}

#[cfg(desktop)]
pub fn build_tray(app: &AppHandle, core: &Arc<Core>) -> tauri::Result<()> {
    let menu = tray_menu(app, &language(core))?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Pawchive Downloader")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| menu_action(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if opens_window(&event) {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// A choice in the tray menu.
#[cfg(desktop)]
fn menu_action<R: Runtime>(app: &AppHandle<R>, id: &str) {
    let Some(core) = app.try_state::<Arc<Core>>() else {
        return;
    };
    match id {
        "show" => show_main(app),
        "pause" => core.engine.act_all(crate::jobs::engine::JobAction::Pause),
        "resume" => core.engine.act_all(crate::jobs::engine::JobAction::Resume),
        "check" => {
            let core = Arc::clone(&core);
            tauri::async_runtime::spawn(async move {
                let cancel = core.cancel.child_token();
                core.watcher.check(None, &cancel).await;
            });
        }
        "folder" => {
            let dir = core.settings().download_dir;
            let _ = std::fs::create_dir_all(&dir);
            if let Some(opener) = app.try_state::<Opener<R>>() {
                let _ = opener.open_path(dir, None::<&str>);
            }
        }
        "quit" => quit(app),
        _ => {}
    }
}

/// Whether this is a left click on the tray icon (on release).
#[cfg(desktop)]
fn opens_window(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

/// Whether tray icons are shown. Some Linux desktops (GNOME by itself) have no
/// place for them, and a window closed into it could not be brought back.
#[cfg(all(target_os = "linux", not(test)))]
fn has_tray() -> bool {
    let bus = "org.freedesktop.DBus";
    let asked = std::process::Command::new("gdbus")
        .args(["call", "--session", "--dest", bus, "--object-path"])
        .args(["/org/freedesktop/DBus", "--method"])
        .arg(format!("{bus}.NameHasOwner"))
        .arg("org.kde.StatusNotifierWatcher")
        .output();
    !asked.is_ok_and(|a| String::from_utf8_lossy(&a.stdout).contains("false"))
}

#[cfg(all(desktop, any(not(target_os = "linux"), test)))]
fn has_tray() -> bool {
    true
}

/// Whether an app started hidden stays so: without a tray its window could
/// not be brought up.
#[cfg(desktop)]
pub fn waits_in_tray(start_hidden: bool) -> bool {
    start_hidden && has_tray()
}

/// Keeps the window open in the tray when the user closes it, if asked to.
#[cfg(desktop)]
pub fn on_window_event<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    crate::window::on_change(window, event);
    if let WindowEvent::CloseRequested { api, .. } = event {
        if QUITTING.load(Ordering::Relaxed) {
            return;
        }
        let app = window.app_handle();
        let Some(core) = app.try_state::<Arc<Core>>() else {
            return;
        };
        if core.settings().close_to_tray && has_tray() {
            api.prevent_close();
            let _ = window.hide();
            if !TRAY_HINT_SHOWN.swap(true, Ordering::Relaxed) && core.engine.busy_count() > 0 {
                let w = words(&language(&core));
                // (On a Mac the icon is in the menu bar.)
                let body = [w.tray_body, w.tray_body_mac][usize::from(cfg!(target_os = "macos"))];
                notify(app, w.tray_title, body);
            }
        } else {
            quit(app);
        }
    }
}

pub struct AppHooks<R: Runtime = tauri::Wry> {
    pub app: AppHandle<R>,
    /// Jobs finished since the queue was last idle, for one summary.
    pub batch: parking_lot::Mutex<Batch>,
}

#[derive(Default)]
pub struct Batch {
    jobs: u32,
    files: u32,
    failed: u32,
}

impl<R: Runtime> AppHooks<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self {
            app,
            batch: parking_lot::Mutex::new(Batch::default()),
        }
    }
}

impl<R: Runtime> Hooks for AppHooks<R> {
    #[cfg(target_os = "android")]
    fn saved(&self, path: &std::path::Path) {
        crate::android::tell_of(path.into());
    }

    /// One notification per batch: while other downloads are still running,
    /// finished jobs are counted, and the summary comes when the queue is idle.
    /// Called with the engine locked, so the notification is shown from a
    /// separate task.
    fn job_finished(&self, job: &Job, entry: &HistoryEntry, still_running: usize) {
        let Some(core) = self.app.try_state::<Arc<Core>>() else {
            return;
        };
        let creators: std::collections::BTreeSet<(String, String)> = entry
            .refs
            .iter()
            .map(|r| (r.service.clone(), r.creator_id.clone()))
            .collect();
        let creators = creators.into_iter().collect();
        tauri::async_runtime::spawn(save_avatars(Arc::clone(core.inner()), creators));
        let Some((title, body)) = batch_notice(&core, &self.batch, job, entry, still_running)
        else {
            return;
        };
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move { notify(&app, &title, &body) });
    }
}

/// The notification a finished job raises, if any: none while others are still
/// running, then one for the whole batch.
fn batch_notice(
    core: &Core,
    batch: &parking_lot::Mutex<Batch>,
    job: &Job,
    entry: &HistoryEntry,
    still_running: usize,
) -> Option<(String, String)> {
    let level = core.settings().notifications;
    if level == "none" {
        return None;
    }
    let (jobs, files, failed) = {
        let mut batch = batch.lock();
        if job.status != JobStatus::Cancelled {
            batch.jobs += 1;
            batch.files += entry.files.done;
            batch.failed += entry.files.failed;
        }
        if still_running > 0 {
            return None;
        }
        let totals = (batch.jobs, batch.files, batch.failed);
        *batch = Batch::default();
        totals
    };
    if jobs == 0 || (level == "errors" && failed == 0) {
        return None;
    }
    let w = words(&language(core));
    // Private notifications never show titles or creator names.
    let private = core.settings().private_notifications;
    let notice = if jobs == 1 && !private {
        let title = if failed > 0 { w.failed } else { w.finished };
        let body = format!(
            "{} ({}/{})",
            job.title,
            entry.files.done,
            entry.files.done + entry.files.failed + entry.files.skipped
        );
        (title.to_string(), body)
    } else {
        let mut body = w
            .batch_body
            .replace("{jobs}", &jobs.to_string())
            .replace("{files}", &files.to_string());
        if failed > 0 {
            body.push('\n');
            body.push_str(&w.batch_failed.replace("{failed}", &failed.to_string()));
        }
        (w.all_done.to_string(), body)
    };
    Some(notice)
}

/// Looks for a newer version now and then while the app runs (the window looks
/// once when it opens). `tick` is how often it is asked whether a look is due.
pub fn spawn_update_checks<R: Runtime>(app: AppHandle<R>, core: Arc<Core>, tick: Duration) {
    tauri::async_runtime::spawn(async move {
        updates::keep_looking(
            &core.looked,
            (tick, updates::EVERY),
            &core.cancel,
            || core.settings().check_updates,
            || {
                let http = core.client.http();
                async move { updates::check(&http).await }
            },
            |info| tell_update(&app, &core, &info),
        )
        .await;
    });
}

/// What a look for a newer version found: the window hears it, and each new
/// version is said once in a notification. Installing stays by hand.
pub fn tell_update<R: Runtime>(app: &AppHandle<R>, core: &Core, info: &UpdateInfo) {
    emit(app, "update", info);
    let Some(latest) = info.latest.as_ref().filter(|_| info.available) else {
        return;
    };
    let told = core.store.get::<String>(TOLD_KEY);
    // (Not a problem, so not with "Only problems"; About shows it anyway.)
    if core.settings().notifications != "all" || told.as_ref() == Some(latest) {
        return;
    }
    seam!(
        "update-told",
        format!("{} {latest}", core.data_dir.display())
    );
    let w = words(&language(core));
    notify(
        app,
        &w.update_title.replace("{version}", latest),
        w.update_body,
    );
    // (Not written down: said again at the next look, no worse.)
    let _ = core.store.set(TOLD_KEY, latest);
}

/// Pushes the job list to the interface while anything changes, and mirrors
/// overall progress on the tray tooltip and the taskbar button.
pub fn spawn_live_updates<R: Runtime>(app: AppHandle<R>, core: Arc<Core>) {
    tauri::async_runtime::spawn(async move {
        let mut last = 0;
        let mut was_busy = false;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tick.tick().await;
            if core.cancel.is_cancelled() {
                break;
            }
            let version = core.engine.version();
            let busy = core.engine.busy_count() > 0;
            if version == last && !busy && !was_busy {
                continue;
            }
            last = version;
            was_busy = busy;
            let jobs = core.engine.summaries();
            emit(&app, "jobs", &jobs);
            #[cfg(desktop)]
            show_progress(&app, &jobs);
        }
    });
}

/// The tray tooltip and the percentage on the taskbar button for these jobs.
#[cfg(desktop)]
fn progress(jobs: &[crate::jobs::model::JobSummary]) -> (String, Option<u64>) {
    let (mut done, mut total, mut speed, mut running) = (0.0, 0.0, 0.0, 0);
    for j in jobs.iter().filter(|j| {
        matches!(
            j.status,
            JobStatus::Running | JobStatus::Queued | JobStatus::Resolving
        )
    }) {
        running += 1;
        done += f64::from(j.stats.done + j.stats.failed + j.stats.skipped) + j.stats.partial;
        total += f64::from(j.stats.total);
        speed += j.speed;
    }
    let tip = if running > 0 {
        format!(
            "Pawchive Downloader
{running} running, {:.0}%, {}/s",
            if total > 0.0 {
                done / total * 100.0
            } else {
                0.0
            },
            human_bytes(speed)
        )
    } else {
        "Pawchive Downloader".to_string()
    };
    let percent = (running > 0 && total > 0.0).then(|| ((done / total) * 100.0).round() as u64);
    (tip, percent)
}

/// Overall progress on the tray tooltip and the taskbar button.
#[cfg(desktop)]
fn show_progress<R: Runtime>(app: &AppHandle<R>, jobs: &[crate::jobs::model::JobSummary]) {
    let (tip, percent) = progress(jobs);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tip));
    }
    if let Some(window) = app.get_webview_window("main") {
        let status = match percent {
            Some(_) => ProgressBarStatus::Normal,
            None => ProgressBarStatus::None,
        };
        let _ = window.set_progress_bar(ProgressBarState {
            status: Some(status),
            progress: percent,
        });
    }
}

pub fn human_bytes(n: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n.max(0.0);
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Pawchive links passed on the command line (or by a second launch).
pub fn links_in_args(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| !a.starts_with("--"))
        .filter(|a| {
            url::Url::parse(a)
                .ok()
                .and_then(|u| u.host_str().map(crate::pawchive::urls::is_site_host))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

pub fn new_posts_text(core: &Core, count: usize, names: &str) -> (String, String) {
    let w = words(&language(core));
    let names = if core.settings().private_notifications {
        String::new()
    } else {
        names.to_string()
    };
    (w.new_posts.replace("{count}", &count.to_string()), names)
}

/// Watches the clipboard while the setting is on and tells the window about
/// newly copied links to a supported site. Only the text is read, every 1.5 s,
/// and nothing leaves the computer. Desktop only: Android shows a notice for
/// every read and offers sharing a link to the app instead.
#[cfg(desktop)]
pub fn spawn_clipboard_watch(app: AppHandle, core: Arc<Core>) {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let handle = app.clone();
    let read = move || handle.clipboard().read_text().unwrap_or_default();
    tauri::async_runtime::spawn(watch_clipboard(app, core, read));
}

/// The watch itself, with the clipboard behind `read`, which is only called
/// while the setting is on.
#[cfg(desktop)]
async fn watch_clipboard<R: Runtime>(
    app: AppHandle<R>,
    core: Arc<Core>,
    mut read: impl FnMut() -> String + Send + 'static,
) {
    let mut last = String::new();
    let mut was_on = false;
    let mut tick = tokio::time::interval(Duration::from_millis(1500));
    loop {
        tick.tick().await;
        if core.cancel.is_cancelled() {
            break;
        }
        let on = core.settings().watch_clipboard;
        let text = if on { read() } else { String::new() };
        // What was already copied when watching starts is not new.
        if on && !was_on {
            last = text.clone();
        }
        was_on = on;
        if !on || text == last {
            continue;
        }
        last = text.clone();
        let links = copied_links(&text);
        if !links.is_empty() {
            emit(
                &app,
                "clipboard-links",
                &links.join(
                    "
",
                ),
            );
        }
    }
}

/// The links in copied text that the app offers to open: of the sites, and of
/// shares on the hosts it knows. (A plain file address is copied too often to
/// be worth a notice.)
#[cfg(desktop)]
fn copied_links(text: &str) -> Vec<String> {
    let sites = crate::pawchive::urls::extract_links(text);
    let sites = sites.into_iter().map(|(url, _)| url);
    let shares = crate::hosts::share_links(text).into_iter();
    let shares = shares.filter(|l| crate::hosts::detect(l) != Some(crate::hosts::Host::Direct));
    sites.chain(shares).take(200).collect()
}

// ------------------------------------------------------------ library media

/// Thumbnails being made at once: half the processor's cores, two to six
/// (decoding a big image takes memory as well as time).
fn thumbnailing() -> &'static tokio::sync::Semaphore {
    static TURNS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    TURNS.get_or_init(|| tokio::sync::Semaphore::new(thumbnails_at_once()))
}

fn thumbnails_at_once() -> usize {
    // Each takes a whole picture's worth of memory: two are enough for a phone.
    #[cfg(target_os = "android")]
    let cores = 4;
    #[cfg(not(target_os = "android"))]
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    (cores / 2).clamp(2, 6)
}

/// Makes the thumbnail of a recorded image unless it exists; true when it is
/// there afterwards.
pub async fn ensure_thumbnail(core: &Arc<Core>, hash: &str, media: &Media) -> bool {
    use crate::gallery;
    if !gallery::can_thumbnail(media.name()) {
        return false;
    }
    let dest = gallery::thumb_path(&core.data_dir.join("thumbs"), hash);
    if dest.exists() {
        return true;
    }
    // Held until the end; the semaphore is never closed.
    let _turn = thumbnailing().acquire().await;
    if dest.exists() {
        return true;
    }
    #[cfg(target_os = "android")]
    let made = {
        // (A video is read where it is, also in an archive: it can be larger
        // than the memory, and than the room left for a copy.)
        let part = match media.piece.as_ref().map(|p| (p.at, p.size)) {
            Some((crate::inside::At::Byte(first), size)) => (first, size),
            _ => (0, 0),
        };
        let size = gallery::THUMB_SIZE;
        Ok::<_, String>(
            if gallery::kind_of(media.name()) == Some(gallery::MediaKind::Video) {
                crate::android::video_thumbnail(&media.path, part, &dest, size).await
            } else {
                match on_disk(core, media).await {
                    Some(file) => crate::android::make_thumbnail(&file.path, &dest, size).await,
                    None => Err("it cannot be read".into()),
                }
            },
        )
    };
    #[cfg(not(target_os = "android"))]
    let made = {
        let (src, out) = (media.clone(), dest.clone());
        tauri::async_runtime::spawn_blocking(move || gallery::make_thumbnail(&src, &out)).await
    };
    if let Ok(Err(e)) = made {
        core.log
            .debug(format!("No thumbnail for {}: {e}", media.name().display()));
    }
    dest.exists()
}

/// Android's decoders read files only.
#[cfg(target_os = "android")]
async fn on_disk(core: &Arc<Core>, media: &Media) -> Option<crate::inside::OnDisk> {
    let (folder, media) = (core.data_dir.join("thumbs"), media.clone());
    tauri::async_runtime::spawn_blocking(move || media.on_disk(&folder).ok())
        .await
        .ok()?
}

/// Thumbnails the page is waiting for right now.
static ASKED: AtomicUsize = AtomicUsize::new(0);

/// Makes the Library's missing thumbnails in the background, newest first,
/// one at a time, so scrolling finds them ready. Only one runs at a time.
pub fn warm_thumbnails(core: Arc<Core>, files: Vec<(String, Media)>) {
    static WARMING: AtomicBool = AtomicBool::new(false);
    if files.is_empty() || WARMING.swap(true, Ordering::SeqCst) {
        return;
    }
    let dir = core.data_dir.join("thumbs");
    // (One look at the folder, not one for each of thousands of files.)
    let missing = move || {
        let there = std::fs::read_dir(&dir).into_iter().flatten().flatten();
        let there: std::collections::HashSet<_> = there.map(|e| e.file_name()).collect();
        let made = |hash: &str| {
            let path = crate::gallery::thumb_path(&dir, hash);
            path.file_name().is_some_and(|name| there.contains(name))
        };
        let missing = |(hash, media): &(String, Media)| {
            crate::gallery::can_thumbnail(media.name()) && !made(hash)
        };
        files.into_iter().filter(missing).collect::<Vec<_>>()
    };
    tauri::async_runtime::spawn(async move {
        let todo = tauri::async_runtime::spawn_blocking(missing).await;
        for (hash, media) in todo.unwrap_or_default() {
            // The ones on screen first: they are what someone waits for.
            while ASKED.load(Ordering::SeqCst) > 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            ensure_thumbnail(&core, &hash, &media).await;
        }
        WARMING.store(false, Ordering::SeqCst);
    });
}

/// Reads the texts of the Library's posts in the background, for its search,
/// and tells the page when there were new ones. Only one reads at a time: the
/// newest list that comes meanwhile is read after it.
pub fn learn_words<R: Runtime>(
    app: AppHandle<R>,
    core: Arc<Core>,
    texts: Vec<(String, crate::gallery::Found)>,
) {
    {
        let mut reading = core.reading.lock();
        if reading.busy {
            reading.next = Some(texts);
            return;
        }
        reading.busy = true;
    }
    tauri::async_runtime::spawn(async move {
        let mut next = Some(texts);
        while let Some(texts) = next {
            let of = Arc::clone(&core);
            let learn = move || crate::words::learn(&of.store.index, &texts);
            let learned = tauri::async_runtime::spawn_blocking(learn).await;
            {
                let mut reading = core.reading.lock();
                next = reading.next.take();
                reading.busy = next.is_some();
            }
            if learned.unwrap_or(false) {
                emit(&app, "library-words", &());
            }
        }
    });
}

/// Answers the `pdl-media` protocol: `/<hash>` is a downloaded image or
/// video (with byte ranges), `/<hash>?thumb=1` its thumbnail.
pub async fn media_response<R: Runtime>(
    app: &AppHandle<R>,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let served = match app.try_state::<Arc<Core>>() {
        Some(core) => serve_media(Arc::clone(core.inner()), request).await,
        None => crate::gallery::Served {
            status: 503,
            headers: vec![],
            body: vec![],
        },
    };
    answer(served)
}

fn answer(served: crate::gallery::Served) -> tauri::http::Response<Vec<u8>> {
    let mut response = tauri::http::Response::builder().status(served.status);
    for (name, value) in served.headers {
        response = response.header(name, value);
    }
    response
        .body(served.body)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

/// Answers the `pdl-site` protocol: a picture or video of one of the sites,
/// fetched with the app's own client.
pub async fn site_response<R: Runtime>(
    app: &AppHandle<R>,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let Some(core) = app.try_state::<Arc<Core>>() else {
        return answer(crate::gallery::Served {
            status: 503,
            headers: vec![],
            body: vec![],
        });
    };
    let range = request.headers().get("range").and_then(|v| v.to_str().ok());
    let query = request.uri().query();
    let avatars = core.data_dir.join("avatars");
    if remote::only_saved(query) {
        return answer(remote::saved(&avatars, query));
    }
    let served = core.media.serve(&core.client, query, range).await;
    // Looked at while their files are here: their picture is saved.
    if let Some((service, id)) = remote::creator_of_icon(query) {
        if core.store.has_files_of(&service, &id) {
            remote::save(&avatars, &service, &id, &served);
        }
    }
    answer(served)
}

/// Fetches and saves the pictures of these creators, where their files are
/// here and no picture is saved yet: after a download, with the connection it
/// used.
async fn save_avatars(core: Arc<Core>, creators: Vec<(String, String)>) {
    let avatars = core.data_dir.join("avatars");
    for (service, id) in creators {
        if remote::has_saved(&avatars, &service, &id) || !core.store.has_files_of(&service, &id) {
            continue;
        }
        let query = remote::icon_query(&service, &id);
        let served = core.media.serve(&core.client, Some(&query), None).await;
        remote::save(&avatars, &service, &id, &served);
    }
}

async fn serve_media(
    core: Arc<Core>,
    request: &tauri::http::Request<Vec<u8>>,
) -> crate::gallery::Served {
    use crate::gallery;
    let missing = || gallery::Served {
        status: 404,
        headers: vec![],
        body: vec![],
    };
    let hash = request
        .uri()
        .path()
        .trim_start_matches('/')
        .to_ascii_lowercase();
    if !gallery::is_hash(&hash) {
        return missing();
    }
    let Some(media) = core.media_of(&hash) else {
        return missing();
    };
    let thumb = request
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|p| p == "thumb=1"));
    if thumb {
        ASKED.fetch_add(1, Ordering::SeqCst);
        let made = ensure_thumbnail(&core, &hash, &media).await;
        ASKED.fetch_sub(1, Ordering::SeqCst);
        if made {
            let dest = gallery::thumb_path(&core.data_dir.join("thumbs"), &hash);
            return tauri::async_runtime::spawn_blocking(move || {
                seam!("serve-thumb", dest.display());
                gallery::serve_thumb(&dest)
            })
            .await
            .unwrap_or_else(|_| missing());
        }
    }
    // A phone has neither the memory for a whole big picture in the web view
    // nor, in a grid, for the file itself where a thumbnail failed.
    #[cfg(target_os = "android")]
    if gallery::kind_of(media.name()) == Some(gallery::MediaKind::Image) {
        if let Some(file) = on_disk(&core, &media).await {
            if !gallery::is_animated(&file.path) {
                if let Some(copy) = crate::android::view_copy(&file.path, &hash).await {
                    let serve = move || gallery::serve_thumb(&copy);
                    return tauri::async_runtime::spawn_blocking(serve)
                        .await
                        .unwrap_or_else(|_| missing());
                }
            }
        }
        const MOST: u64 = 48 * 1024 * 1024;
        let len = media.size().unwrap_or(0);
        if len > if thumb { MOST / 12 } else { MOST } {
            return gallery::Served {
                status: 413,
                headers: vec![],
                body: vec![],
            };
        }
    } else if thumb {
        return missing();
    }
    let range = request
        .headers()
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    tauri::async_runtime::spawn_blocking(move || {
        seam!("serve-file", media.path.display());
        gallery::serve_file(&media, range.as_deref())
    })
    .await
    .unwrap_or_else(|_| missing())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{json, Value};

    use super::*;
    use crate::jobs::model::{JobOptions, JobRequest, JobStats, JobSummary, PostRef};
    use crate::testing::*;

    #[test]
    fn formats_and_filters() {
        assert_eq!(human_bytes(-4.0), "0 B");
        assert_eq!(human_bytes(512.0), "512 B");
        assert_eq!(human_bytes(1536.0), "1.5 KB");
        assert_eq!(human_bytes(3.0 * 1024.0 * 1024.0), "3.0 MB");
        assert_eq!(human_bytes(2.0 * 1024f64.powi(5)), "2048.0 TB");
        assert_eq!(
            links_in_args(&[
                "--minimized".into(),
                "https://pawchive.pw/a/user/1".into(),
                "x".into()
            ])
            .len(),
            1
        );
    }

    #[test]
    fn every_language_has_all_its_words() {
        for lang in crate::settings::LOCALES {
            let w = words(lang);
            let all = [
                w.show,
                w.pause,
                w.resume,
                w.check,
                w.folder,
                w.quit,
                w.finished,
                w.failed,
                w.tray_title,
                w.tray_body,
                w.tray_body_mac,
                w.update_body,
                w.all_done,
            ];
            assert!(all.iter().all(|s| !s.is_empty()), "{lang}");
            assert!(w.new_posts.contains("{count}"), "{lang}");
            assert!(w.update_title.contains("{version}"), "{lang}");
            assert!(w.batch_body.contains("{jobs}"), "{lang}");
            assert!(w.batch_body.contains("{files}"), "{lang}");
            assert!(w.batch_failed.contains("{failed}"), "{lang}");
            let service = service_words(lang);
            assert!(!service.downloading.is_empty() && !service.channel.is_empty());
            // A translation, not the English text again.
            if lang != "en" {
                assert_ne!(w.quit, words("en").quit, "{lang}");
                assert_ne!(service.downloading, service_words("en").downloading);
            }
        }
    }

    #[test]
    fn a_newer_version_is_said_once() {
        use crate::updates::{evaluate, UpdateInfo};
        let rig = rig();
        let app = rig.app.handle();
        let heard = events(&rig.app, "update");
        let told = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let _listening = {
            let told = Arc::clone(&told);
            let mine = rig.dir.path().display();
            crate::seam::testing::at("update-told", mine, move |line| {
                told.lock()
                    .push(line.rsplit(' ').next().unwrap().to_string());
            })
        };
        let found = |tag: &str| evaluate("1.0.0", &format!(r#"[{{"tag_name":"{tag}"}}]"#));
        let tell = |info: &UpdateInfo| tell_update(app, &rig.core, info);

        tell(&found("v1.0.0"));
        assert_eq!(heard.try_recv().unwrap()["available"], false);
        tell(&found("v2.0.0"));
        tell(&found("v2.0.0"));
        assert_eq!(heard.try_iter().count(), 2, "the window hears every look");
        tell(&found("v2.1.0"));
        assert_eq!(*told.lock(), ["2.0.0", "2.1.0"]);
        // With notifications off or only for problems nothing is said, and it is
        // not held as told.
        for quiet in ["none", "errors"] {
            set(&rig.core, |s| s.notifications = quiet.into());
            tell(&found("v3.0.0"));
        }
        assert_eq!(*told.lock(), ["2.0.0", "2.1.0"]);
        set(&rig.core, |s| s.notifications = "all".into());
        tell(&found("v3.0.0"));
        assert_eq!(*told.lock(), ["2.0.0", "2.1.0", "3.0.0"]);
    }

    #[test]
    fn the_app_looks_for_a_newer_version_while_it_runs() {
        let rig = rig();
        // Nothing leaves this computer.
        rig.core.client.set_http(crate::net::http::blocked_client());
        let heard = events(&rig.app, "update");
        let tick = Duration::from_millis(5);
        spawn_update_checks(rig.app.handle().clone(), Arc::clone(&rig.core), tick);
        let info = heard.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(info["error"].is_string(), "{info}");
    }

    #[cfg(desktop)]
    #[test]
    fn the_sign_in_entry_is_put_in_step_at_start() {
        let with =
            |wanted, entry: Option<&str>, off| autostart_fix(wanted, entry, "/apps/new/pdl", off);
        let fix = |wanted, entry| with(wanted, entry, false);
        let ours = Some("Exec=/apps/new/pdl --minimized");
        let other = Some("Exec=/apps/old/pdl --minimized");
        // Right as it is: left alone, also when the system has it switched off.
        assert_eq!(fix(true, ours), None);
        assert_eq!(fix(false, None), None);
        // Missing, or of a program that was moved or replaced.
        assert_eq!(fix(true, None), Some(true));
        assert_eq!(fix(true, other), Some(true));
        // Left over from before a reset; another copy keeps its own.
        assert_eq!(fix(false, ours), Some(false));
        assert_eq!(fix(false, other), None);
        // Switched off in the system: not written anew, which would switch it
        // on again. Removing our own goes on.
        assert_eq!(with(true, other, true), None);
        assert_eq!(with(true, None, true), None);
        assert_eq!(with(false, ours, true), Some(false));
        for line in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            let off = format!("[Desktop Entry]\nExec=/apps/old/pdl\n{line}\n");
            let fixed = autostart_fix(true, Some(&off), "/apps/new/pdl", false);
            assert_eq!(fixed, None, "{line}");
        }

        // No entry of the test app is on any computer: it is written when
        // wanted, which the mock app can only say.
        let rig = rig();
        let said = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let _listening = {
            let said = Arc::clone(&said);
            let mine = rig.dir.path().display();
            crate::seam::testing::at("autostart", mine, move |line| {
                said.lock().push(line.ends_with("true"));
            })
        };
        sync_autostart(rig.app.handle(), &rig.core);
        assert_eq!(*said.lock(), [false; 0]);
        set(&rig.core, |s| s.launch_at_login = true);
        sync_autostart(rig.app.handle(), &rig.core);
        assert_eq!(*said.lock(), [true]);
    }

    #[cfg(desktop)]
    #[test]
    fn an_app_stays_hidden_only_where_there_is_a_tray() {
        assert!(waits_in_tray(true));
        assert!(!waits_in_tray(false));
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_entry_is_no_entry() {
        assert_eq!(autostart_entry("Pawchive Downloader test entry"), None);
        assert!(!switched_off("Pawchive Downloader test entry"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_notes_beside_an_entry_when_it_was_switched_off() {
        assert!(!says_off(&[]));
        assert!(!says_off(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(says_off(&[
            3, 0, 0, 0, 0x5e, 0x1a, 0x44, 0x9c, 0x0b, 0x5a, 0xdc, 1
        ]));
    }

    #[cfg(desktop)]
    #[test]
    fn a_change_of_size_leaves_a_window_without_a_screen_be() {
        let rig = rig();
        let window = rig.app.get_webview_window("main").unwrap();
        let window = window.as_ref().window();
        // (A change of scaling cannot be made here: Tauri keeps that event to
        // itself.)
        let event = WindowEvent::Resized(tauri::PhysicalSize::new(800, 600));
        on_window_event(&window, &event);
    }

    #[test]
    fn the_language_follows_the_system_when_set_to_auto() {
        for (locale, language) in [
            ("ja-JP", "ja"),
            ("ko_KR.UTF-8", "ko"),
            ("zh-TW", "zh_TW"),
            ("zh-Hant-HK", "zh_TW"),
            ("zh_TW.UTF-8", "zh_TW"),
            ("zh-Hans-HK", "zh_CN"),
            ("zh-CN", "zh_CN"),
            ("tl_PH", "fil"),
            ("in-ID", "id"),
            ("pt-PT", "pt_BR"),
            ("de_DE", "de"),
            ("sv-SE", "en"),
            ("", "en"),
        ] {
            assert_eq!(language_of(locale), language, "{locale}");
        }
        let env = |pairs: &[(&str, &str)]| {
            env_locale(|var| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == var)
                    .map(|(_, v)| v.to_string())
            })
        };
        assert_eq!(env(&[("LANG", "de"), ("LC_ALL", "fr")]), Some("fr".into()));
        assert_eq!(env(&[("LC_ALL", ""), ("LANG", "es")]), Some("es".into()));
        assert_eq!(env(&[]), None);
        assert!(!sys_locale().is_empty(), "the system always has one");

        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        let mut settings = core.settings();
        settings.language = "auto".into();
        core.apply_settings(settings.clone()).unwrap();
        // What the shell reads on Android wins over the environment.
        set_system_locale("fr-CA".into());
        assert_eq!(language(&core), "fr");
        settings.language = "ru".into();
        core.apply_settings(settings).unwrap();
        assert_eq!(language(&core), "ru");
    }

    fn set(core: &Core, change: impl FnOnce(&mut crate::settings::Settings)) {
        let mut settings = core.settings();
        change(&mut settings);
        core.apply_settings(settings).unwrap();
    }

    #[test]
    fn new_posts_name_the_creators_unless_private() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        assert_eq!(
            new_posts_text(&core, 3, "Aster, Bo"),
            ("New posts: 3".into(), "Aster, Bo".into())
        );
        set(&core, |s| s.private_notifications = true);
        assert_eq!(new_posts_text(&core, 1, "Aster").1, "");
    }

    fn job(core: &Core, title: &str, status: &str) -> Job {
        let options = JobOptions::from_settings(&core.settings(), &Default::default());
        serde_json::from_value(json!({
            "id": title, "createdAt": 0, "title": title, "subtitle": "", "creator": null,
            "status": status, "options": options, "postCount": 1, "items": [], "refs": [],
        }))
        .unwrap()
    }

    fn entry(done: u32, failed: u32, skipped: u32) -> HistoryEntry {
        let mut entry = HistoryEntry::sample("h", 1);
        entry.files.done = done;
        entry.files.failed = failed;
        entry.files.skipped = skipped;
        entry
    }

    #[test]
    fn one_notification_sums_up_a_batch_of_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        let batch = parking_lot::Mutex::new(Batch::default());
        let done = job(&core, "Spring", "done");
        let notice = |job: &Job, entry: HistoryEntry, running: usize| {
            batch_notice(&core, &batch, job, &entry, running)
        };
        let text = |title: &str, body: &str| Some((title.to_string(), body.to_string()));

        assert_eq!(
            notice(&done, entry(3, 0, 1), 0),
            text("Download finished", "Spring (3/4)")
        );
        assert_eq!(
            notice(&done, entry(1, 2, 0), 0),
            text(
                "All downloads finished",
                "Downloads: 1, files saved: 1\nFiles that could not be downloaded: 2"
            )
            .map(|_| (
                "Finished with errors".to_string(),
                "Spring (1/3)".to_string()
            ))
        );

        // Nothing while others run; then all of them together. A cancelled
        // job is not counted.
        assert_eq!(notice(&done, entry(2, 0, 0), 2), None);
        assert_eq!(
            notice(&job(&core, "x", "cancelled"), entry(9, 9, 9), 1),
            None
        );
        assert_eq!(
            notice(&done, entry(5, 1, 0), 0),
            text(
                "All downloads finished",
                "Downloads: 2, files saved: 7\nFiles that could not be downloaded: 1"
            )
        );
        // The count started over, and only a cancelled job says nothing.
        assert_eq!(
            notice(&job(&core, "x", "cancelled"), entry(1, 0, 0), 0),
            None
        );

        // Errors only.
        set(&core, |s| s.notifications = "errors".into());
        assert_eq!(notice(&done, entry(4, 0, 0), 0), None);
        assert!(notice(&done, entry(4, 1, 0), 0).is_some());

        // Private: no titles.
        set(&core, |s| {
            s.notifications = "all".into();
            s.private_notifications = true;
        });
        assert_eq!(
            notice(&done, entry(2, 0, 0), 0),
            text("All downloads finished", "Downloads: 1, files saved: 2")
        );
    }

    #[test]
    fn jobs_are_counted_only_while_notifications_are_on() {
        let rig = rig();
        let hooks = AppHooks::new(rig.app.handle().clone());
        let done = job(&rig.core, "Spring", "done");
        set(&rig.core, |s| s.notifications = "none".into());
        hooks.job_finished(&done, &entry(1, 0, 0), 1);
        assert_eq!(hooks.batch.lock().jobs, 0);
        set(&rig.core, |s| s.notifications = "all".into());
        hooks.job_finished(&done, &entry(1, 0, 0), 1);
        assert_eq!(hooks.batch.lock().jobs, 1);
        // The last one of the batch ends it.
        hooks.job_finished(&done, &entry(1, 0, 0), 0);
        assert_eq!(hooks.batch.lock().jobs, 0);
        // Without a core there is nothing to tell.
        let bare = app();
        let hooks = AppHooks::new(bare.handle().clone());
        hooks.job_finished(&done, &entry(1, 0, 0), 1);
        assert_eq!(hooks.batch.lock().jobs, 0);
    }

    /// (Not on macOS, where a menu can only be made on the main thread, and
    /// tests run on others.)
    #[cfg(all(desktop, not(target_os = "macos")))]
    #[test]
    fn the_tray_menu_is_in_the_chosen_language() {
        let app = app();
        let menu = tray_menu(app.handle(), "de").unwrap();
        let items: Vec<(String, String)> = menu
            .items()
            .unwrap()
            .iter()
            .filter_map(|i| i.as_menuitem())
            .map(|i| (i.id().as_ref().to_string(), i.text().unwrap()))
            .collect();
        let expected = [
            ("show", "Fenster anzeigen"),
            ("pause", "Alle pausieren"),
            ("resume", "Alle fortsetzen"),
            ("check", "Beobachtungsliste prüfen"),
            ("folder", "Download-Ordner öffnen"),
            ("quit", "Beenden"),
        ];
        assert_eq!(items.len(), expected.len());
        for ((id, text), (want_id, want_text)) in items.iter().zip(expected) {
            assert_eq!((id.as_str(), text.as_str()), (want_id, want_text));
        }
    }

    fn one_job(core: &Arc<Core>) -> String {
        core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: Some("Spring".into()),
            creator: None,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: Default::default(),
        })
    }

    #[cfg(desktop)]
    #[test]
    fn the_tray_menu_acts_on_the_downloads() {
        let _one = PROCESS.lock();
        let rig = rig();
        let handle = rig.app.handle();
        // Without a core the menu does nothing.
        menu_action(app().handle(), "quit");
        one_job(&rig.core);
        let status = || rig.core.engine.summaries()[0].status;
        menu_action(handle, "pause");
        assert_eq!(status(), JobStatus::Paused);
        menu_action(handle, "resume");
        assert_eq!(status(), JobStatus::Resolving);
        menu_action(handle, "show");
        menu_action(handle, "something else");
        assert_eq!(status(), JobStatus::Resolving);

        assert!(!rig.out().exists());
        menu_action(handle, "folder");
        assert!(rig.out().is_dir(), "the folder is there to be opened");

        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        rig.serve("/api/v1/patreon/user/7/posts", json!([]));
        menu_action(handle, "check");
        wait_until("the check", || {
            rig.core.watcher.list()[0].last_checked_at.is_some()
        });

        let left =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| menu_action(handle, "quit")));
        assert!(left.is_err(), "the mock runtime cannot exit");
        assert!(rig.core.cancel.is_cancelled());
        QUITTING.store(false, Ordering::Relaxed);
    }

    #[cfg(desktop)]
    #[test]
    fn a_click_on_the_new_posts_notification_opens_the_watchlist() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let app = mock_builder()
            .plugin(tauri_plugin_notification::init())
            .build(mock_context(noop_assets()))
            .unwrap();
        let handle = app.handle();
        let window = window(&app);
        let opened = events(&app, "open-watch");
        watch_notification_clicks(handle);
        // (Made, not shown.)
        let builder = || {
            app.state::<Notification<tauri::test::MockRuntime>>()
                .builder()
        };
        let _ = numbered(builder(), Some(NEW_POSTS_ID));
        let _ = numbered(builder(), None);
        // Another notification says nothing about new posts.
        for other in [None, Some(NEW_POSTS_ID + 1)] {
            clicked(handle, other);
        }
        assert!(opened.try_recv().is_err());
        clicked(handle, Some(NEW_POSTS_ID));
        assert!(opened
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_ok());
        drop(window);
    }

    #[test]
    fn a_phone_keeps_the_news_of_the_check_before() {
        assert_eq!(new_posts_id(true), None);
        assert_eq!(new_posts_id(false), Some(NEW_POSTS_ID));
    }

    /// Without the plugin, as here, telling of new posts does nothing.
    #[cfg(desktop)]
    #[test]
    fn new_posts_are_told_of_only_with_a_notification_plugin() {
        let app = app();
        notify_new_posts(app.handle(), "title", "body");
        watch_notification_clicks(app.handle());
    }

    #[cfg(desktop)]
    #[test]
    fn a_left_click_on_the_tray_icon_opens_the_window() {
        let click = |button, button_state| TrayIconEvent::Click {
            id: TRAY_ID.into(),
            position: Default::default(),
            rect: Default::default(),
            button,
            button_state,
        };
        assert!(opens_window(&click(
            MouseButton::Left,
            MouseButtonState::Up
        )));
        assert!(!opens_window(&click(
            MouseButton::Left,
            MouseButtonState::Down
        )));
        assert!(!opens_window(&click(
            MouseButton::Right,
            MouseButtonState::Up
        )));
    }

    /// Asks to close the window and says whether it stayed open.
    #[cfg(desktop)]
    fn close_stays(core: Option<Arc<Core>>) -> (bool, bool) {
        let app = app();
        if let Some(core) = core {
            app.manage(core);
        }
        window(&app);
        let outcome = Arc::new(parking_lot::Mutex::new((false, false)));
        let seen = Arc::clone(&outcome);
        app.run_return(move |app, event| {
            let Some(webview) = app.get_webview_window("main") else {
                return;
            };
            // The mock loop only takes an asking to close made while it runs.
            if matches!(event, tauri::RunEvent::Ready) {
                webview.close().unwrap();
            }
            let tauri::RunEvent::WindowEvent { event, .. } = event else {
                return;
            };
            let window = webview.as_ref().window();
            // Not an asking to close: passed over.
            on_window_event(&window, &WindowEvent::Focused(true));
            let quit = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                on_window_event(&window, &event)
            }))
            .is_err();
            *seen.lock() = (true, quit);
            // Ends the mock event loop.
            let _ = webview.destroy();
        });
        let (asked, quit) = *outcome.lock();
        assert!(asked, "the close was asked for");
        (!quit, quit)
    }

    #[cfg(desktop)]
    #[test]
    fn closing_the_window_hides_it_or_quits_as_set() {
        let _one = PROCESS.lock();
        QUITTING.store(false, Ordering::Relaxed);
        TRAY_HINT_SHOWN.store(false, Ordering::Relaxed);
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");

        // Close to tray: nothing quits, with downloads running or not.
        assert_eq!(close_stays(Some(Arc::clone(&core))), (true, false));
        TRAY_HINT_SHOWN.store(false, Ordering::Relaxed);
        one_job(&core);
        assert_eq!(close_stays(Some(Arc::clone(&core))), (true, false));
        assert!(!core.cancel.is_cancelled());

        // Without a core there is no setting to follow.
        assert_eq!(close_stays(None), (true, false));

        set(&core, |s| s.close_to_tray = false);
        assert_eq!(close_stays(Some(Arc::clone(&core))), (false, true));
        assert!(core.cancel.is_cancelled());

        // Already quitting: the close goes through, nothing quits twice.
        assert_eq!(close_stays(Some(core)), (true, false));
        QUITTING.store(false, Ordering::Relaxed);
    }

    fn summary(status: JobStatus, done: u32, total: u32, speed: f64) -> JobSummary {
        JobSummary {
            id: "j".into(),
            title: "T".into(),
            subtitle: String::new(),
            creator: None,
            status,
            mode: crate::settings::DownloadMode::Individual,
            created_at: 0,
            started_at: None,
            finished_at: None,
            post_count: 1,
            stats: JobStats {
                done,
                total,
                ..Default::default()
            },
            scan: None,
            lookup_left: false,
            error: None,
            speed,
            current: vec![],
            folder: String::new(),
            browse_url: None,
        }
    }

    #[cfg(desktop)]
    #[test]
    fn progress_counts_what_is_still_going() {
        assert_eq!(progress(&[]), ("Pawchive Downloader".into(), None));
        // Finished and paused jobs are left out.
        let jobs = [
            summary(JobStatus::Done, 9, 9, 10.0),
            summary(JobStatus::Paused, 0, 9, 10.0),
        ];
        assert_eq!(progress(&jobs), ("Pawchive Downloader".into(), None));
        let jobs = [
            summary(JobStatus::Running, 1, 4, 1024.0),
            summary(JobStatus::Queued, 2, 2, 512.0),
        ];
        assert_eq!(
            progress(&jobs),
            (
                "Pawchive Downloader\n2 running, 50%, 1.5 KB/s".into(),
                Some(50)
            )
        );
        // Posts still being looked up: no total yet.
        assert_eq!(
            progress(&[summary(JobStatus::Resolving, 0, 0, 0.0)]),
            ("Pawchive Downloader\n1 running, 0%, 0 B/s".into(), None)
        );
    }

    /// (The mock window has no taskbar button: that nothing goes wrong is all
    /// there is to see.)
    #[cfg(desktop)]
    #[test]
    fn progress_is_shown_with_a_window_and_without() {
        let bare = app();
        let running = [summary(JobStatus::Running, 1, 4, 1024.0)];
        show_progress(bare.handle(), &running);
        let _window = window(&bare);
        show_progress(bare.handle(), &running);
        show_progress(bare.handle(), &[]);
        // Before the core is there, the tray keeps its menu.
        refresh_tray_menu(bare.handle());
    }

    /// Two ask for one thumbnail: the second finds it made.
    #[test]
    fn a_thumbnail_made_while_waiting_is_not_made_again() {
        let rig = rig();
        let hash = "a".repeat(64);
        let dest = crate::gallery::thumb_path(&rig.core.data_dir.join("thumbs"), &hash);
        let all = thumbnails_at_once() as u32;
        let turns = block(thumbnailing().acquire_many(all)).unwrap();
        let gone = Media::file("gone.png");
        let mut asked = Box::pin(ensure_thumbnail(&rig.core, &hash, &gone));
        // It has begun, and waits for its turn.
        let early = async { tokio::time::timeout(Duration::from_millis(1), &mut asked).await };
        assert!(block(early).is_err());
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"made").unwrap();
        drop(turns);
        assert!(block(asked));
        assert_eq!(std::fs::read(&dest).unwrap(), b"made");
    }

    #[test]
    fn the_job_list_is_pushed_to_the_window_as_it_changes() {
        let rig = rig();
        let jobs = events(&rig.app, "jobs");
        spawn_live_updates(rig.app.handle().clone(), Arc::clone(&rig.core));
        let id = one_job(&rig.core);
        let next = || {
            jobs.recv_timeout(Duration::from_secs(20))
                .expect("a job list")
        };
        // (The first list may still be empty.)
        while next()[0]["id"] != Value::String(id.clone()) {}
        rig.core
            .engine
            .act(&id, crate::jobs::engine::JobAction::Cancel);
        while next()[0]["status"] != "cancelled" {}
        // Nothing goes on: nothing is sent.
        while jobs.recv_timeout(Duration::from_millis(900)).is_ok() {}
        assert!(jobs.recv_timeout(Duration::from_millis(600)).is_err());
        rig.core.shutdown();
    }

    /// The clipboard watch with a stand-in clipboard: the real one is never
    /// read here.
    #[cfg(desktop)]
    #[tokio::test(start_paused = true)]
    async fn only_newly_copied_site_links_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        let app = app();
        let links = events(&app, "clipboard-links");
        let link = "https://pawchive.pw/patreon/user/1";
        let copied = Arc::new(parking_lot::Mutex::new((link.to_string(), 0)));
        let clipboard = Arc::clone(&copied);
        let watch = tokio::spawn(watch_clipboard(
            app.handle().clone(),
            Arc::clone(&core),
            move || {
                let mut c = clipboard.lock();
                c.1 += 1;
                c.0.clone()
            },
        ));
        let ticks = || tokio::time::sleep(Duration::from_millis(3100));
        let copy = |text: &str| copied.lock().0 = text.to_string();

        ticks().await;
        assert_eq!(copied.lock().1, 0, "off: the clipboard is not read");
        set(&core, |s| s.watch_clipboard = true);
        ticks().await;
        assert!(copied.lock().1 > 0);
        assert!(links.try_recv().is_err(), "copied before watching started");

        copy("see https://pawchive.pw/patreon/user/2 and https://example.com");
        ticks().await;
        assert_eq!(
            links.try_recv().unwrap(),
            json!("https://pawchive.pw/patreon/user/2")
        );
        assert!(links.try_recv().is_err(), "reported once");
        copy("no links here");
        ticks().await;
        assert!(links.try_recv().is_err());
        // Shares on the hosts the app knows count, a plain picture does not.
        copy("https://mega.nz/folder/a#k https://example.com/cat.jpg");
        ticks().await;
        assert_eq!(
            links.try_recv().unwrap(),
            json!("https://mega.nz/folder/a#k")
        );

        core.shutdown();
        watch.await.unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn without_powershell_the_system_language_is_english() {
        assert_eq!(
            culture_of(std::path::Path::new("pawchive-no-such-shell")),
            "en"
        );
        assert!(!culture_of(std::path::Path::new("powershell")).is_empty());
    }

    /// A fault while reading answers this one request with "not found"; the
    /// app goes on.
    #[test]
    fn a_fault_while_serving_the_library_is_contained() {
        let rig = rig();
        let (hash, path) = record(&rig.core, rig.dir.path(), "faulty.png", &png());
        let thumbs = rig.core.data_dir.join("thumbs");
        let thumb = crate::gallery::thumb_path(&thumbs, &hash);
        let _file = crate::seam::testing::at("serve-file", path.display(), |_| panic!("read"));
        let _thumb = crate::seam::testing::at("serve-thumb", thumb.display(), |_| panic!("read"));
        for query in ["", "?thumb=1"] {
            let request = get(format!("pdl-media://localhost/{hash}{query}"), None);
            let answer = block(media_response(rig.app.handle(), &request));
            assert_eq!(answer.status(), 404, "{query}");
        }
    }

    /// A downloaded file the library knows, by a made-up content hash.
    fn record(core: &Core, dir: &std::path::Path, name: &str, bytes: &[u8]) -> (String, PathBuf) {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(name.as_bytes()));
        core.store
            .record_file(&hash, "patreon:7:1", &path.to_string_lossy(), 1)
            .unwrap();
        (hash, path)
    }

    fn png() -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 10, 10]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    fn get(uri: String, range: Option<&str>) -> tauri::http::Request<Vec<u8>> {
        let mut request = tauri::http::Request::builder().uri(uri);
        if let Some(range) = range {
            request = request.header("range", range);
        }
        request.body(Vec::new()).unwrap()
    }

    #[test]
    fn downloaded_media_is_served_by_its_hash_only() {
        let rig = rig();
        let (hash, _) = record(&rig.core, rig.dir.path(), "a.png", &png());
        let (clip, _) = record(&rig.core, rig.dir.path(), "b.mp4", b"0123456789");
        let ask = |path: &str, range: Option<&str>| {
            let request = get(format!("pdl-media://localhost/{path}"), range);
            block(media_response(rig.app.handle(), &request))
        };
        let whole = ask(&hash, None);
        assert_eq!(whole.status(), 200);
        assert_eq!(whole.headers()["content-type"], "image/png");
        assert_eq!(whole.body(), &png());
        let part = ask(&clip.to_ascii_uppercase(), Some("bytes=2-4"));
        assert_eq!(part.status(), 206);
        assert_eq!(part.body(), b"234");
        let thumb = ask(&format!("{hash}?thumb=1"), None);
        assert_eq!(thumb.status(), 200);
        assert!(crate::gallery::thumb_path(&rig.core.data_dir.join("thumbs"), &hash).exists());
        // A video has no thumbnail: the file itself is answered.
        assert_eq!(ask(&format!("{clip}?thumb=1"), None).body(), b"0123456789");

        assert_eq!(ask("../../data/library.db", None).status(), 404);
        assert_eq!(ask(&"0".repeat(64), None).status(), 404);
        // Before the core is there.
        let bare = app();
        let request = get(format!("pdl-media://localhost/{hash}"), None);
        assert_eq!(block(media_response(bare.handle(), &request)).status(), 503);
        assert_eq!(block(site_response(bare.handle(), &request)).status(), 503);
    }

    #[test]
    fn pictures_of_the_sites_come_through_the_app_and_no_other_address() {
        let rig = rig();
        block(
            wiremock::Mock::given(wiremock::matchers::path("/t.png"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_raw(png(), "image/png"))
                .mount(&rig.server),
        );
        let ask = |address: &str| {
            let request = get(
                format!("pdl-site://localhost/?u={address}"),
                Some("bytes=0-"),
            );
            block(site_response(rig.app.handle(), &request))
        };
        let ok = ask("https%3A%2F%2Fimg.pawchive.pw%2Ft.png");
        assert_eq!(ok.status(), 200);
        assert_eq!(ok.body(), &png());
        assert_eq!(ask("https%3A%2F%2Fexample.com%2Ft.png").status(), 403);
    }

    /// Saved when they are looked at or downloaded, for creators whose files
    /// are here, and given without asking the site again.
    #[test]
    fn pictures_of_creators_are_saved_for_the_library() {
        let rig = rig();
        block(
            wiremock::Mock::given(wiremock::matchers::path_regex("^/icons/"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_raw(png(), "image/png"))
                .mount(&rig.server),
        );
        let ask = |query: String| {
            let request = get(format!("pdl-site://localhost/?{query}"), None);
            block(site_response(rig.app.handle(), &request)).status()
        };
        let icon = |id: &str| remote::icon_query("patreon", id);
        let kept = |id: &str| format!("{}&kept=1", icon(id));
        // Only looked at, with no files of theirs: nothing is saved.
        assert_eq!(ask(icon("7")), 200);
        assert_eq!(ask(kept("7")), 404);
        record(&rig.core, rig.dir.path(), "a.png", &png());
        assert_eq!(ask(icon("7")), 200);
        assert_eq!(ask(kept("7")), 200);

        // A download saves them itself.
        let hash = "c".repeat(64);
        let store = &rig.core.store;
        store
            .record_file(&hash, "patreon:9:1", "/x.png", 1)
            .unwrap();
        let mut done = entry(1, 0, 0);
        done.refs = ["9", "11"]
            .map(|creator| PostRef {
                service: "patreon".into(),
                creator_id: creator.into(),
                post_id: "1".into(),
            })
            .to_vec();
        let hooks = AppHooks::new(rig.app.handle().clone());
        hooks.job_finished(&job(&rig.core, "Spring", "done"), &done, 0);
        let avatars = rig.core.data_dir.join("avatars");
        wait_until("the picture", || {
            remote::has_saved(&avatars, "patreon", "9")
        });
        assert!(!remote::has_saved(&avatars, "patreon", "11"));
        // Once saved, it is not fetched again by a later download.
        block(save_avatars(
            Arc::clone(&rig.core),
            vec![("patreon".into(), "9".into())],
        ));
        let asked = block(rig.server.received_requests()).unwrap();
        let of_9 = asked.iter().filter(|r| r.url.path().ends_with("/9"));
        assert_eq!(of_9.count(), 1);
    }

    #[test]
    fn the_words_of_the_library_are_read_by_one_at_a_time() {
        let rig = rig();
        let told = events(&rig.app, "library-words");
        let path = rig.dir.path().join("content.txt");
        std::fs::write(&path, "Pines").unwrap();
        let texts = || {
            let look = crate::gallery::look(&[rig.dir.path().to_path_buf()]).texts;
            look.into_iter()
                .map(|f| ("p:1:1".to_string(), f))
                .collect::<Vec<_>>()
        };
        let learn = |texts| learn_words(rig.app.handle().clone(), Arc::clone(&rig.core), texts);
        // Another list is being read: only the last that came is read after.
        rig.core.reading.lock().busy = true;
        learn(vec![]);
        learn(texts());
        assert!(told.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(rig.core.reading.lock().next.as_ref().unwrap().len(), 1);
        rig.core.reading.lock().busy = false;
        learn(vec![]);
        assert!(told.recv_timeout(Duration::from_secs(20)).is_ok());
        wait_until("the end", || !rig.core.reading.lock().busy);
        assert_eq!(rig.core.store.index.with_word("pines").len(), 1);
        assert!(told.try_recv().is_err());
    }

    #[test]
    fn a_header_that_cannot_be_sent_gives_an_empty_answer() {
        let response = answer(crate::gallery::Served {
            status: 206,
            headers: vec![("Content-Type", "bad\nvalue".into())],
            body: vec![1],
        });
        assert_eq!(response.status(), 200);
        assert!(response.body().is_empty());
    }

    #[test]
    fn thumbnails_are_made_once_and_only_for_readable_images() {
        let rig = rig();
        rig.core.log.set_level(crate::logs::Level::Debug);
        let (good, good_path) = record(&rig.core, rig.dir.path(), "good.png", &png());
        let (bad, bad_path) = record(&rig.core, rig.dir.path(), "bad.png", b"not a picture");
        let (text, text_path) = record(&rig.core, rig.dir.path(), "note.txt", b"text");
        let thumb =
            |hash: &str| crate::gallery::thumb_path(&rig.core.data_dir.join("thumbs"), hash);
        // In the background, for what is missing and can be made. (One is there.)
        let there = thumb(&"0".repeat(64));
        std::fs::create_dir_all(there.parent().unwrap()).unwrap();
        std::fs::write(there, b"-").unwrap();
        let todo = vec![
            (bad.clone(), Media::file(&bad_path)),
            (text.clone(), Media::file(&text_path)),
            (good.clone(), Media::file(&good_path)),
        ];
        // Not while someone waits for one on the screen.
        ASKED.fetch_add(1, Ordering::SeqCst);
        for _ in 0..10 {
            warm_thumbnails(Arc::clone(&rig.core), todo.clone());
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!thumb(&good).exists());
        ASKED.fetch_sub(1, Ordering::SeqCst);
        wait_until("the thumbnail", || {
            // Another run may be going on; then this one is left for later.
            warm_thumbnails(Arc::clone(&rig.core), todo.clone());
            thumb(&good).exists()
        });
        assert!(!thumb(&text).exists());
        assert!(block(ensure_thumbnail(
            &rig.core,
            &good,
            &Media::file(&good_path)
        )));
        assert!(!block(ensure_thumbnail(
            &rig.core,
            &text,
            &Media::file(&text_path)
        )));
        assert!(!block(ensure_thumbnail(
            &rig.core,
            &bad,
            &Media::file(&bad_path)
        )));
        assert!(rig
            .core
            .log
            .entries()
            .iter()
            .any(|e| e.message.starts_with("No thumbnail for")));
    }
}
