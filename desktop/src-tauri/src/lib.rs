mod sync;

use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, FilePath};

#[cfg(target_os = "macos")]
fn build_macos_menu(app: &tauri::AppHandle) -> tauri::Result<(tauri::menu::Menu<tauri::Wry>, tauri::menu::MenuItem<tauri::Wry>)> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};

    let app_submenu = SubmenuBuilder::new(app, "时光手帐")
        .text("about", "关于时光手帐")
        .separator()
        .services()
        .separator()
        .item(&MenuItemBuilder::with_id("hide", "隐藏时光手帐")
            .accelerator("CmdOrCtrl+H")
            .build(app)?)
        .item(&MenuItemBuilder::with_id("hide_others", "隐藏其他")
            .accelerator("CmdOrCtrl+Alt+H")
            .build(app)?)
        .item(&MenuItemBuilder::with_id("show_all", "全部显示")
            .build(app)?)
        .separator()
        .item(&MenuItemBuilder::with_id("quit", "退出时光手帐")
            .accelerator("CmdOrCtrl+Q")
            .build(app)?)
        .build()?;

    let file_submenu = SubmenuBuilder::new(app, "文件")
        .item(&MenuItemBuilder::with_id("new_journal", "新建日记")
            .accelerator("CmdOrCtrl+N")
            .build(app)?)
        .separator()
        .item(&MenuItemBuilder::with_id("close_window", "关闭窗口")
            .accelerator("CmdOrCtrl+W")
            .build(app)?)
        .build()?;

    let edit_submenu = SubmenuBuilder::new(app, "编辑")
        .undo_with_text("撤销")
        .redo_with_text("重做")
        .separator()
        .cut_with_text("剪切")
        .copy_with_text("复制")
        .paste_with_text("粘贴")
        .select_all_with_text("全选")
        .build()?;

    let fullscreen_item = MenuItemBuilder::with_id("fullscreen", "进入全屏幕")
        .accelerator("CmdOrCtrl+Control+F")
        .build(app)?;
    let view_submenu = SubmenuBuilder::new(app, "视图")
        .item(&MenuItemBuilder::with_id("reload", "重新加载")
            .accelerator("CmdOrCtrl+R")
            .build(app)?)
        .separator()
        .item(&fullscreen_item)
        .build()?;

    let window_submenu = SubmenuBuilder::new(app, "窗口")
        .item(&MenuItemBuilder::with_id("minimize", "最小化")
            .accelerator("CmdOrCtrl+M")
            .build(app)?)
        .separator()
        .item(&MenuItemBuilder::with_id("close_window_2", "关闭窗口")
            .accelerator("CmdOrCtrl+W")
            .build(app)?)
        .build()?;

    let menu = MenuBuilder::new(app)
        .item(&app_submenu)
        .item(&file_submenu)
        .item(&edit_submenu)
        .item(&view_submenu)
        .item(&window_submenu)
        .build()?;

    Ok((menu, fullscreen_item))
}

const VAULT_ENV_VAR: &str = "LIFEOS_VAULT_DIR";
const DEFAULT_VISUAL_TEMPLATE_ID: &str = "template-1";
const APP_ICON: tauri::image::Image<'static> = tauri::include_image!("icons/icon.png");
const ICON_STAMP: &str = env!("LIFEOS_ICON_STAMP");



#[derive(Serialize, Deserialize, Clone)]
struct VisualTemplate {
    id: String,
    name: String,
    illustration: String,
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct AppSettings {
    #[serde(default)]
    vault_dir: Option<String>,
    #[serde(default)]
    vault_dir_bookmark: Option<String>,
    #[serde(default)]
    app_icon_source: Option<String>,
    #[serde(default)]
    visual_template_id: Option<String>,
    #[serde(default)]
    custom_templates: Vec<VisualTemplate>,
    #[serde(default)]
    journal_images_dir: Option<String>,
    #[serde(default)]
    wallpaper_dir: Option<String>,
}

#[derive(Serialize)]
struct VaultSettings {
    vault_dir: String,
    configured_vault_dir: Option<String>,
    source: String,
    env_override: bool,
    app_icon_source: Option<String>,
    visual_template_id: String,
    visual_templates: Vec<VisualTemplate>,
    journal_images_dir: String,
    configured_journal_images_dir: Option<String>,
    wallpaper_dir: Option<String>,
    configured_wallpaper_dir: Option<String>,
}

#[derive(Serialize)]
struct WallpaperImage {
    path: String,
    name: String,
}

#[derive(Serialize)]
struct JournalEntry {
    date: String,
    path: String,
    title: String,
    day_index: u32,
    updated_at: Option<u64>,
}

#[derive(Serialize)]
struct JournalMonth {
    vault_dir: String,
    entries: Vec<JournalEntry>,
    total_entries: usize,
    next_day_index: u32,
}

#[derive(Serialize)]
struct JournalFile {
    date: String,
    path: String,
    content: String,
    day_index: u32,
    created: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct FrogItem {
    slot: u8,
    text: String,
    done: bool,
    #[serde(default)]
    note: String,
    #[serde(default)]
    created_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct FrogDay {
    date: String,
    items: Vec<FrogItem>,
    updated_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone)]
struct FrogBacklogItem {
    date: String,
    slot: u8,
    text: String,
    done: bool,
    updated_at: Option<u64>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    created_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone)]
struct FrogDatabase {
    schema_version: u8,
    days: Vec<FrogDay>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct HabitDefinition {
    id: String,
    label: String,
    #[serde(default)]
    created_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct HabitDay {
    date: String,
    checks: HashMap<String, bool>,
    updated_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone)]
struct HabitDatabase {
    schema_version: u8,
    definitions: Vec<HabitDefinition>,
    days: Vec<HabitDay>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct PlanItem {
    id: String,
    text: String,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    note: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    period: String,
    #[serde(default)]
    parent_id: String,
    #[serde(default)]
    created_at: Option<u64>,
    #[serde(default)]
    updated_at: Option<u64>,
    #[serde(default)]
    sort_order: u64,
}

#[derive(Serialize, Deserialize, Clone)]
struct PlanItemDatabase {
    schema_version: u8,
    items: Vec<PlanItem>,
}

#[derive(Serialize, Deserialize, Clone)]
struct AnnualGoalItem {
    id: String,
    text: String,
    done: bool,
    created_at: Option<u64>,
    updated_at: Option<u64>,
    #[serde(default)]
    sort_order: u64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct AnnualGoalRecord {
    year: String,
    items: Vec<AnnualGoalItem>,
    updated_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone)]
struct AnnualGoalDatabase {
    schema_version: u8,
    years: Vec<AnnualGoalRecord>,
}

#[derive(Serialize)]
struct DatabasePaths {
    frogs: String,
    habits: String,
    items: String,
    annual_goals: String,
}

#[derive(Serialize)]
struct JournalDatabases {
    frogs: FrogDay,
    frog_backlog: Vec<FrogBacklogItem>,
    habits: HabitDay,
    habit_definitions: Vec<HabitDefinition>,
    plan_items: Option<Vec<PlanItem>>,
    annual_goals: AnnualGoalRecord,
    paths: DatabasePaths,
}

#[derive(Serialize)]
struct JournalDatabaseManager {
    frogs: FrogDatabase,
    habits: HabitDatabase,
    items: PlanItemDatabase,
    annual_goals: AnnualGoalDatabase,
    paths: DatabasePaths,
}

struct DailyFile {
    date: String,
    path: PathBuf,
    content: String,
    explicit_day_index: Option<u32>,
}

impl Default for FrogDatabase {
    fn default() -> Self {
        Self {
            schema_version: 1,
            days: Vec::new(),
        }
    }
}

impl Default for HabitDatabase {
    fn default() -> Self {
        Self {
            schema_version: 1,
            definitions: default_habit_definitions(),
            days: Vec::new(),
        }
    }
}

impl Default for AnnualGoalDatabase {
    fn default() -> Self {
        Self {
            schema_version: 1,
            years: Vec::new(),
        }
    }
}

fn debug_workspace_vault() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent()?.parent()?;
    Some(workspace_root.join("LifeOS-Vault"))
}

fn settings_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|err| format!("无法定位应用配置目录：{err}"))?
        .join("settings.json"))
}

fn read_app_settings(app: &tauri::AppHandle) -> Result<AppSettings, String> {
    let path = settings_path(app)?;
    if !path.exists() {
        return Ok(AppSettings::default());
    }

    let raw = fs::read_to_string(&path).map_err(|err| format!("读取设置失败：{err}"))?;
    if raw.trim().is_empty() {
        return Ok(AppSettings::default());
    }

    serde_json::from_str(&raw).map_err(|err| format!("解析设置失败：{err}"))
}

fn write_app_settings(app: &tauri::AppHandle, settings: &AppSettings) -> Result<(), String> {
    let path = settings_path(app)?;
    let content =
        serde_json::to_string_pretty(settings).map_err(|err| format!("序列化设置失败：{err}"))?;
    write_text_file_atomic(&path, &content, "保存设置")
}

fn default_visual_templates() -> Vec<VisualTemplate> {
    vec![VisualTemplate {
        id: DEFAULT_VISUAL_TEMPLATE_ID.to_string(),
        name: "模板 1：晨间花园".to_string(),
        illustration: "assets/晨间日记/少女读书伙伴.png".to_string(),
    }]
}

fn normalize_visual_templates(custom_templates: &[VisualTemplate]) -> Vec<VisualTemplate> {
    let mut templates = default_visual_templates();
    let mut ids: HashSet<String> = templates.iter().map(|item| item.id.clone()).collect();

    for template in custom_templates {
        let id = template.id.trim();
        let name = template.name.trim();
        let illustration = template.illustration.trim();
        if id.is_empty() || name.is_empty() || illustration.is_empty() || ids.contains(id) {
            continue;
        }

        ids.insert(id.to_string());
        templates.push(VisualTemplate {
            id: id.to_string(),
            name: name.to_string(),
            illustration: illustration.to_string(),
        });
    }

    templates
}

fn selected_visual_template_id(settings: &AppSettings, templates: &[VisualTemplate]) -> String {
    let selected = settings
        .visual_template_id
        .as_deref()
        .unwrap_or(DEFAULT_VISUAL_TEMPLATE_ID)
        .trim();

    if templates.iter().any(|template| template.id == selected) {
        selected.to_string()
    } else {
        DEFAULT_VISUAL_TEMPLATE_ID.to_string()
    }
}

fn configured_vault_path(value: &str) -> Result<Option<PathBuf>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("请填写完整的绝对路径，例如 E:\\LifeOS-Vault".to_string());
    }

    Ok(Some(path))
}

fn configured_app_icon_source(value: &str) -> Result<Option<PathBuf>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("请使用完整的绝对路径选择应用图标源图。".to_string());
    }
    if !path.is_file() {
        return Err("没有找到这个应用图标源图文件。".to_string());
    }

    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    let is_supported = matches!(
        extension.as_deref(),
        Some("png") | Some("jpg") | Some("jpeg") | Some("ico")
    );
    if !is_supported {
        return Err("应用图标源图只支持 PNG、JPG、JPEG 或 ICO。".to_string());
    }

    Ok(Some(path))
}

fn dialog_path_to_string(path: FilePath) -> Result<String, String> {
    let path = path
        .into_path()
        .map_err(|err| format!("无法读取选择路径：{err}"))?;
    Ok(path.display().to_string())
}

fn existing_dialog_dir(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return Some(path.to_path_buf());
    }

    path.parent()
        .filter(|parent| parent.is_dir())
        .map(Path::to_path_buf)
}

fn settings_vault_root(app: &tauri::AppHandle) -> Result<Option<PathBuf>, String> {
    let settings = read_app_settings(app)?;
    match settings.vault_dir {
        Some(value) => configured_vault_path(&value),
        None => Ok(None),
    }
}

fn env_vault_root() -> Option<PathBuf> {
    if let Ok(value) = env::var(VAULT_ENV_VAR) {
        let value = value.trim();
        if !value.is_empty() {
            return Some(PathBuf::from(value));
        }
    }

    None
}

/// MAS 构建判定：只有 scripts/build-appstore.sh 产出的包会嵌入
/// Contents/embedded.provisionprofile，DMG/开发构建均没有。
#[cfg(target_os = "macos")]
fn is_mas_distribution() -> bool {
    std::env::current_exe()
        .ok()
        // 可执行文件在 Contents/MacOS/，描述文件在 Contents/embedded.provisionprofile
        .and_then(|exe| exe.parent().and_then(|dir| dir.parent()).map(|dir| dir.join("embedded.provisionprofile")))
        .is_some_and(|path| path.is_file())
}

#[cfg(not(target_os = "macos"))]
fn is_mas_distribution() -> bool {
    false
}

#[tauri::command]
fn get_app_distribution() -> &'static str {
    if is_mas_distribution() {
        "mas"
    } else {
        "standard"
    }
}

/// 为用户选择的 Vault 目录创建 security-scoped bookmark（base64）。
#[cfg(target_os = "macos")]
fn mas_create_vault_bookmark(path: &Path) -> Result<String, String> {
    use objc2_foundation::{
        NSDataBase64EncodingOptions, NSString, NSURL, NSURLBookmarkCreationOptions,
    };

    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.display().to_string()));
    let data = url
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::WithSecurityScope,
            None,
            None,
        )
        .map_err(|error| format!("创建目录访问书签失败：{error:?}"))?;

    Ok(data.base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0)).to_string())
}

/// 解析书签并启动安全作用域访问（进程生命周期内保持）。
/// 返回目录路径与书签是否过期。
#[cfg(target_os = "macos")]
fn mas_resolve_vault_bookmark(base64: &str) -> Result<(PathBuf, bool), String> {
    use objc2::{runtime::Bool, AnyThread};
    use objc2_foundation::{
        NSData, NSDataBase64DecodingOptions, NSString, NSURL, NSURLBookmarkResolutionOptions,
    };

    let encoded = NSString::from_str(base64);
    let data = NSData::initWithBase64EncodedString_options(
        NSData::alloc(),
        &encoded,
        NSDataBase64DecodingOptions(0),
    )
    .ok_or_else(|| "目录访问书签格式无效".to_string())?;

    let mut stale = Bool::new(false);
    let url = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &data,
            NSURLBookmarkResolutionOptions::WithSecurityScope,
            None,
            &mut stale,
        )
    }
    .map_err(|error| format!("解析目录访问书签失败：{error:?}"))?;

    unsafe {
        url.startAccessingSecurityScopedResource();
    }
    let path = url
        .path()
        .map(|value| PathBuf::from(value.to_string()))
        .ok_or_else(|| "目录访问书签缺少路径".to_string())?;
    Ok((path, stale.as_bool()))
}

/// MAS 启动时恢复用户选择的 Vault（2.4.5(i)：用户文档不得放在沙盒容器）。
/// 返回 true 表示 Vault 已就绪；false 表示需要通过对话框选择目录。
#[cfg(target_os = "macos")]
fn restore_mas_vault(app: &tauri::AppHandle) -> bool {
    // 隔离演示/截图 Vault 通过环境变量指定，不弹选择框
    if env_vault_root().is_some() {
        return true;
    }

    let settings = read_app_settings(app).unwrap_or_default();
    if let Some(value) = settings
        .vault_dir
        .clone()
        .filter(|value| !value.trim().is_empty())
    {
        let path = PathBuf::from(&value);
        match settings.vault_dir_bookmark.as_deref() {
            Some(bookmark) => match mas_resolve_vault_bookmark(bookmark) {
                Ok((resolved, stale)) => {
                    if stale || resolved != path {
                        let mut updated = settings.clone();
                        updated.vault_dir = Some(resolved.display().to_string());
                        match mas_create_vault_bookmark(&resolved) {
                            Ok(new_bookmark) => updated.vault_dir_bookmark = Some(new_bookmark),
                            Err(err) => log::warn!("MAS 更新书签失败：{err}"),
                        }
                        let _ = write_app_settings(app, &updated);
                    }
                    return true;
                }
                Err(err) => log::warn!("MAS 书签恢复失败，重新选择目录：{err}"),
            },
            // 历史版本配置没有书签：路径仍有效就补建
            None if path.is_dir() => {
                if let Ok(bookmark) = mas_create_vault_bookmark(&path) {
                    let mut updated = settings.clone();
                    updated.vault_dir_bookmark = Some(bookmark);
                    let _ = write_app_settings(app, &updated);
                    return true;
                }
            }
            None => {}
        }
    }

    false
}

/// 选择完成后：刷新前端、恢复/更新同步服务
#[cfg(target_os = "macos")]
fn mas_after_vault_selected(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.eval("location.reload()");
    }
    if let Some(state) = app.try_state::<sync::SyncState>() {
        if let Ok(path) = vault_root(app) {
            sync::notify_vault_path_changed(&state, &path);
        }
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        sync::auto_start_if_configured(&handle);
    });
}

/// 异步弹出目录选择（在事件循环运行后调用，避免 setup 阶段阻塞主线程）
#[cfg(target_os = "macos")]
fn mas_pick_and_save_vault(app: &tauri::AppHandle) {
    let mut dialog = app.dialog().file().set_title("选择日记本存储位置");
    if let Ok(documents) = app.path().document_dir() {
        dialog = dialog.set_directory(documents);
    }

    let app = app.clone();
    dialog.pick_folder(move |selected| {
        let Some(selected) = selected else {
            app.dialog()
                .message("时光手帐需要把日记保存在你选择的文件夹中。请重新启动应用并选择存储位置。")
                .title("需要选择存储位置")
                .blocking_show();
            std::process::exit(0);
        };
        let value = match dialog_path_to_string(selected) {
            Ok(value) => value,
            Err(err) => {
                log::warn!("读取选择路径失败：{err}");
                mas_pick_and_save_vault(&app);
                return;
            }
        };
        let path = PathBuf::from(&value);
        if let Err(err) = ensure_vault_dirs(&path) {
            app.dialog()
                .message(format!("无法在该位置创建日记本：{err}"))
                .title("存储位置不可用")
                .blocking_show();
            mas_pick_and_save_vault(&app);
            return;
        }

        let mut settings = read_app_settings(&app).unwrap_or_default();
        settings.vault_dir = Some(value);
        match mas_create_vault_bookmark(&path) {
            Ok(bookmark) => {
                let _ = mas_resolve_vault_bookmark(&bookmark);
                settings.vault_dir_bookmark = Some(bookmark);
            }
            Err(err) => log::warn!("MAS 创建书签失败：{err}"),
        }
        if let Err(err) = write_app_settings(&app, &settings) {
            app.dialog()
                .message(format!("保存存储位置失败：{err}"))
                .title("设置保存失败")
                .blocking_show();
            mas_pick_and_save_vault(&app);
            return;
        }
        mas_after_vault_selected(&app);
    });
}

fn default_vault_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    if cfg!(debug_assertions) {
        if let Some(path) = debug_workspace_vault() {
            return Ok(path);
        }
    }

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|err| format!("无法定位应用数据目录：{err}"))?;
    Ok(data_dir.join("LifeOS-Vault"))
}

fn vault_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    if let Some(path) = env_vault_root() {
        return Ok(path);
    }

    if let Some(path) = settings_vault_root(app)? {
        return Ok(path);
    }

    default_vault_root(app)
}

fn ensure_vault_dirs(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|err| format!("创建日记本目录失败：{err}"))?;
    fs::create_dir_all(path.join("00-Databases"))
        .map_err(|err| format!("创建数据库目录失败：{err}"))?;
    fs::create_dir_all(path.join("01-Daily")).map_err(|err| format!("创建日记目录失败：{err}"))?;
    Ok(())
}

fn configured_images_dir(settings: &AppSettings) -> Result<Option<PathBuf>, String> {
    match settings.journal_images_dir.as_deref() {
        Some(value) => configured_vault_path(value),
        None => Ok(None),
    }
}

fn configured_wallpaper_dir(settings: &AppSettings) -> Result<Option<PathBuf>, String> {
    match settings.wallpaper_dir.as_deref() {
        Some(value) => configured_vault_path(value),
        None => Ok(None),
    }
}

fn images_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let settings = read_app_settings(app)?;
    if let Some(path) = configured_images_dir(&settings)? {
        return Ok(path);
    }
    Ok(vault_root(app)?.join("02-Images"))
}

fn vault_settings(app: &tauri::AppHandle) -> Result<VaultSettings, String> {
    let settings = read_app_settings(app)?;
    let configured = settings
        .vault_dir
        .clone()
        .filter(|value| !value.trim().is_empty());
    let app_icon_source = settings
        .app_icon_source
        .clone()
        .filter(|value| !value.trim().is_empty());
    let visual_templates = normalize_visual_templates(&settings.custom_templates);
    let visual_template_id = selected_visual_template_id(&settings, &visual_templates);
    let journal_images_dir = images_root(app)?.display().to_string();
    let configured_journal_images_dir =
        configured_images_dir(&settings)?.map(|path| path.display().to_string());
    let configured_wallpaper_dir =
        configured_wallpaper_dir(&settings)?.map(|path| path.display().to_string());
    let wallpaper_dir = configured_wallpaper_dir.clone();

    if let Some(path) = env_vault_root() {
        return Ok(VaultSettings {
            vault_dir: path.display().to_string(),
            configured_vault_dir: configured,
            source: "环境变量".to_string(),
            env_override: true,
            app_icon_source: app_icon_source.clone(),
            visual_template_id,
            visual_templates,
            journal_images_dir,
            configured_journal_images_dir,
            wallpaper_dir,
            configured_wallpaper_dir,
        });
    }

    if let Some(path) = settings_vault_root(app)? {
        return Ok(VaultSettings {
            vault_dir: path.display().to_string(),
            configured_vault_dir: Some(path.display().to_string()),
            source: "自定义设置".to_string(),
            env_override: false,
            app_icon_source: app_icon_source.clone(),
            visual_template_id,
            visual_templates,
            journal_images_dir,
            configured_journal_images_dir,
            wallpaper_dir,
            configured_wallpaper_dir,
        });
    }

    let path = default_vault_root(app)?;
    Ok(VaultSettings {
        vault_dir: path.display().to_string(),
        configured_vault_dir: configured,
        source: if cfg!(debug_assertions) {
            "开发目录".to_string()
        } else {
            "应用数据目录".to_string()
        },
        env_override: false,
        app_icon_source,
        visual_template_id,
        visual_templates,
        journal_images_dir,
        configured_journal_images_dir,
        wallpaper_dir,
        configured_wallpaper_dir,
    })
}

fn databases_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(vault_root(app)?.join("00-Databases"))
}

fn database_paths(app: &tauri::AppHandle) -> Result<(PathBuf, PathBuf, PathBuf, PathBuf), String> {
    let dir = databases_dir(app)?;
    Ok((
        dir.join("frogs.csv"),
        dir.join("habits.csv"),
        dir.join("items.csv"),
        dir.join("annual-goals.csv"),
    ))
}

fn database_path_labels(frogs: &Path, habits: &Path, items: &Path, annual_goals: &Path) -> DatabasePaths {
    DatabasePaths {
        frogs: frogs.display().to_string(),
        habits: habits.display().to_string(),
        items: items.display().to_string(),
        annual_goals: annual_goals.display().to_string(),
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct AnchorCopy {
    title: String,
    lines: Vec<String>,
}

fn anchor_copy_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(databases_dir(app)?.join("anchor.json"))
}

fn sanitize_anchor_copy(title: &str, lines: &[String]) -> AnchorCopy {
    let title = title.trim().to_string();
    let lines: Vec<String> = lines
        .iter()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    AnchorCopy {
        title: if title.is_empty() { "今日心锚".to_string() } else { title },
        lines,
    }
}

#[tauri::command]
async fn get_anchor_copy(app: tauri::AppHandle) -> Result<Option<AnchorCopy>, String> {
    let path = anchor_copy_path(&app)?;
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|err| format!("读取心锚文字失败：{err}"))?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let parsed: AnchorCopy =
        serde_json::from_str(&raw).map_err(|err| format!("解析心锚文字失败：{err}"))?;
    Ok(Some(sanitize_anchor_copy(&parsed.title, &parsed.lines)))
}

#[tauri::command]
async fn save_anchor_copy(
    app: tauri::AppHandle,
    title: String,
    lines: Vec<String>,
) -> Result<AnchorCopy, String> {
    let path = anchor_copy_path(&app)?;
    let copy = sanitize_anchor_copy(&title, &lines);
    let output = serde_json::to_string_pretty(&copy)
        .map_err(|err| format!("序列化心锚文字失败：{err}"))?;
    ensure_database_parent(&path)?;
    write_text_file_atomic(&path, &output, "保存心锚文字")?;
    Ok(copy)
}

fn ensure_database_parent(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "无法定位数据库目录".to_string())?;
    fs::create_dir_all(parent).map_err(|err| format!("创建数据库目录失败：{err}"))
}

fn temp_write_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("lifeos-data");
    path.with_file_name(format!(".{file_name}.{}.tmp", write_nonce()))
}

fn replace_file_with_temp(path: &Path, temp_path: &Path, context: &str) -> Result<(), String> {
    match fs::rename(temp_path, path) {
        Ok(()) => Ok(()),
        Err(first_err) if path.exists() => {
            fs::remove_file(path).map_err(|err| {
                let _ = fs::remove_file(temp_path);
                format!("{context}失败：替换旧文件失败：{err}")
            })?;
            fs::rename(temp_path, path).map_err(|err| {
                let _ = fs::remove_file(temp_path);
                format!("{context}失败：{err}；初次替换失败：{first_err}")
            })
        }
        Err(err) => {
            let _ = fs::remove_file(temp_path);
            Err(format!("{context}失败：{err}"))
        }
    }
}

fn write_text_file_atomic(path: &Path, content: &str, context: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{context}失败：无法定位目标目录"))?;
    fs::create_dir_all(parent).map_err(|err| format!("{context}失败：创建目录失败：{err}"))?;

    let temp_path = temp_write_path(path);
    if temp_path.exists() {
        fs::remove_file(&temp_path)
            .map_err(|err| format!("{context}失败：清理临时文件失败：{err}"))?;
    }

    fs::write(&temp_path, content).map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        format!("{context}失败：写入临时文件失败：{err}")
    })?;

    replace_file_with_temp(path, &temp_path, context)
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn write_csv(path: &Path, headers: &[&str], rows: Vec<Vec<String>>) -> Result<(), String> {
    ensure_database_parent(path)?;
    let mut output = String::new();
    output.push_str(&headers.join(","));
    output.push('\n');
    for row in rows {
        let escaped = row
            .iter()
            .map(|value| csv_escape(value))
            .collect::<Vec<_>>()
            .join(",");
        output.push_str(&escaped);
        output.push('\n');
    }
    write_text_file_atomic(path, &output, "写入 CSV 数据库")
}

fn parse_csv_records(raw: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut chars = raw.chars().peekable();
    let mut in_quotes = false;

    while let Some(char) = chars.next() {
        match char {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => {
                in_quotes = !in_quotes;
            }
            ',' if !in_quotes => {
                record.push(field);
                field = String::new();
            }
            '\n' if !in_quotes => {
                record.push(field);
                field = String::new();
                records.push(record);
                record = Vec::new();
            }
            '\r' if !in_quotes => {}
            _ => field.push(char),
        }
    }

    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }

    records
}

fn read_csv(path: &Path, headers: &[&str]) -> Result<Vec<HashMap<String, String>>, String> {
    if !path.exists() {
        write_csv(path, headers, Vec::new())?;
        return Ok(Vec::new());
    }

    let raw = fs::read_to_string(path).map_err(|err| format!("读取 CSV 数据库失败：{err}"))?;
    if raw.trim().is_empty() {
        write_csv(path, headers, Vec::new())?;
        return Ok(Vec::new());
    }

    let records = parse_csv_records(&raw);
    let Some(header_record) = records.first() else {
        return Ok(Vec::new());
    };
    let header_names: Vec<String> = header_record
        .iter()
        .map(|header| header.trim().to_string())
        .collect();
    let mut rows = Vec::new();

    for record in records.into_iter().skip(1) {
        if record.iter().all(|value| value.trim().is_empty()) {
            continue;
        }

        let mut row = HashMap::new();
        for (index, header) in header_names.iter().enumerate() {
            row.insert(
                header.clone(),
                record.get(index).cloned().unwrap_or_default(),
            );
        }
        rows.push(row);
    }

    Ok(rows)
}

fn csv_cell(row: &HashMap<String, String>, key: &str) -> String {
    row.get(key)
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

fn parse_csv_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "y" | "x" | "done"
    ) || matches!(value.trim(), "是" | "已完成" | "完成")
}

fn bool_csv(value: bool) -> String {
    if value {
        "Yes".to_string()
    } else {
        "No".to_string()
    }
}

fn parse_optional_u64(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

fn timestamp_csv(value: Option<u64>) -> String {
    value
        .map(|timestamp| timestamp.to_string())
        .unwrap_or_default()
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn write_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp as i64 + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

fn week_key(date: &str) -> Result<String, String> {
    let (year, month, day) = parse_date(date)?;
    let invalid = || "日期格式应为 YYYY-MM-DD".to_string();
    let year: i64 = year.parse().map_err(|_| invalid())?;
    let month: u32 = month.parse().map_err(|_| invalid())?;
    let day: u32 = day.parse().map_err(|_| invalid())?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(invalid());
    }
    let days = days_from_civil(year, month, day);
    // 1970-01-01 是周四，+3 后对 7 取模使周一为 0
    let offset_from_monday = (days + 3).rem_euclid(7);
    let (y, m, d) = civil_from_days(days - offset_from_monday);
    Ok(format!("{y:04}-{m:02}-{d:02}"))
}

fn validate_plan_item_scope(scope: &str, period: &str) -> Result<(), String> {
    match scope {
        "inbox" => {
            if period.is_empty() { Ok(()) } else { Err("收集箱事项不能带归属期".to_string()) }
        }
        "week" => {
            if week_key(period)? == period { Ok(()) } else { Err("周归属必须是周一日期".to_string()) }
        }
        "month" => parse_month(period),
        "year" => parse_year(period),
        other => Err(format!("未知的事项范围：{other}")),
    }
}

fn month_key(date: &str) -> Result<String, String> {
    let (year, month, _) = parse_date(date)?;
    Ok(format!("{year}-{month}"))
}

fn parse_month(month: &str) -> Result<(), String> {
    let parts: Vec<&str> = month.split('-').collect();
    if parts.len() != 2 {
        return Err("月份格式应为 YYYY-MM".to_string());
    }

    let year = parts[0];
    let month = parts[1];
    let valid = year.len() == 4
        && month.len() == 2
        && year.chars().all(|char| char.is_ascii_digit())
        && month.chars().all(|char| char.is_ascii_digit());

    if !valid {
        return Err("月份格式应为 YYYY-MM".to_string());
    }

    let month_num: u32 = month
        .parse()
        .map_err(|_| "月份格式应为 YYYY-MM".to_string())?;
    if !(1..=12).contains(&month_num) {
        return Err("月份应在 01 到 12 之间".to_string());
    }

    Ok(())
}

fn default_habit_definitions() -> Vec<HabitDefinition> {
    vec![
        HabitDefinition {
            id: "habit-journal".to_string(),
            label: "写了晨间日记".to_string(),
            created_at: None,
        },
        HabitDefinition {
            id: "habit-focus".to_string(),
            label: "推进了核心任务".to_string(),
            created_at: None,
        },
        HabitDefinition {
            id: "habit-review".to_string(),
            label: "晚上做了简短回看".to_string(),
            created_at: None,
        },
    ]
}

fn normalize_frog_items(items: Vec<FrogItem>) -> Vec<FrogItem> {
    let mut by_slot: HashMap<u8, FrogItem> = HashMap::new();
    for item in items {
        if (1..=3).contains(&item.slot) {
            by_slot.insert(
                item.slot,
                FrogItem {
                    slot: item.slot,
                    text: item.text.trim().to_string(),
                    done: item.done,
                    note: item.note.trim().to_string(),
                    created_at: item.created_at,
                },
            );
        }
    }

    (1..=3)
        .map(|slot| {
            by_slot.remove(&slot).unwrap_or(FrogItem {
                slot,
                text: String::new(),
                done: false,
                note: String::new(),
                created_at: None,
            })
        })
        .collect()
}

/// 比较两组青蛙条目是否有实质内容变化（忽略 created_at 等元数据）。
fn frog_items_content_eq(a: &[FrogItem], b: &[FrogItem]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| {
        x.slot == y.slot && x.text == y.text && x.done == y.done && x.note == y.note
    })
}

fn normalize_habit_definitions(
    definitions: Vec<HabitDefinition>,
    now: u64,
) -> Vec<HabitDefinition> {
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();

    for (index, definition) in definitions.into_iter().enumerate() {
        let label = definition.label.trim().to_string();
        if label.is_empty() {
            continue;
        }

        let mut id = definition.id.trim().to_string();
        if id.is_empty() {
            id = format!("habit-{}-{now}", index + 1);
        }
        if !seen.insert(id.clone()) {
            id = format!("{id}-{}", index + 1);
            seen.insert(id.clone());
        }

        normalized.push(HabitDefinition { id, label, created_at: definition.created_at.or(Some(now)) });
    }

    if normalized.is_empty() {
        default_habit_definitions()
    } else {
        normalized
    }
}

fn collect_frog_backlog(days: &[FrogDay]) -> Vec<FrogBacklogItem> {
    let mut backlog = Vec::new();
    for day in days {
        for item in &day.items {
            let text = item.text.trim();
            if text.is_empty() || item.done {
                continue;
            }

            backlog.push(FrogBacklogItem {
                date: day.date.clone(),
                slot: item.slot,
                text: text.to_string(),
                done: false,
                updated_at: day.updated_at,
                note: item.note.clone(),
                created_at: item.created_at,
            });
        }
    }

    backlog.sort_by(|left, right| left.date.cmp(&right.date).then(left.slot.cmp(&right.slot)));
    backlog
}

fn apply_frog_backlog(
    days: &mut Vec<FrogDay>,
    backlog: Vec<FrogBacklogItem>,
    now: u64,
) -> Result<bool, String> {
    let mut any_changed = false;
    for item in backlog {
        parse_date(&item.date)?;
        if !(1..=3).contains(&item.slot) {
            continue;
        }

        let text = item.text.trim().to_string();
        if text.is_empty() {
            continue;
        }

        if !days.iter().any(|day| day.date == item.date) {
            days.push(FrogDay {
                date: item.date.clone(),
                items: normalize_frog_items(Vec::new()),
                updated_at: Some(now),
            });
        }

        if let Some(day) = days.iter_mut().find(|day| day.date == item.date) {
            if let Some(frog) = day.items.iter_mut().find(|frog| frog.slot == item.slot) {
                // 前端 backlog 不携带 note，空 note 表示“未提供”，保留已有值
                let note = item.note.trim().to_string();
                let effective_note = if note.is_empty() { frog.note.clone() } else { note };
                let changed = frog.text != text || frog.done != item.done || frog.note != effective_note;
                frog.text = text;
                frog.done = item.done;
                frog.note = effective_note;
                if frog.created_at.is_none() {
                    frog.created_at = item.created_at;
                }
                if changed {
                    day.updated_at = Some(now);
                    any_changed = true;
                }
            } else {
                day.updated_at = Some(now);
                any_changed = true;
            }
        }
    }

    days.sort_by(|left, right| left.date.cmp(&right.date));
    Ok(any_changed)
}

const FROG_CSV_HEADERS: &[&str] = &["date", "slot", "text", "done", "note", "created_at", "updated_at"];
const HABIT_CSV_HEADERS: &[&str] = &["date", "habit_id", "habit_name", "checked", "created_at", "updated_at"];
const ANNUAL_GOAL_CSV_HEADERS: &[&str] = &[
    "year",
    "item_id",
    "text",
    "done",
    "created_at",
    "updated_at",
    "sort_order",
];

const PLAN_ITEM_CSV_HEADERS: &[&str] = &[
    "item_id", "text", "done", "note", "scope", "period", "parent_id", "created_at", "updated_at", "sort_order",
];
const LEGACY_MONTHLY_CSV_HEADERS: &[&str] = &[
    "month", "item_id", "text", "done", "note", "created_at", "updated_at",
];

fn read_frog_database(path: &Path) -> Result<FrogDatabase, String> {
    let rows = read_csv(path, FROG_CSV_HEADERS)?;
    let mut by_date: HashMap<String, Vec<FrogItem>> = HashMap::new();
    let mut updated_at: HashMap<String, u64> = HashMap::new();

    for row in rows {
        let date = csv_cell(&row, "date");
        parse_date(&date)?;
        let slot = csv_cell(&row, "slot").parse::<u8>().unwrap_or(0);
        if !(1..=3).contains(&slot) {
            continue;
        }

        if let Some(timestamp) = parse_optional_u64(&csv_cell(&row, "updated_at")) {
            updated_at
                .entry(date.clone())
                .and_modify(|value| *value = (*value).max(timestamp))
                .or_insert(timestamp);
        }

        by_date.entry(date).or_default().push(FrogItem {
            slot,
            text: csv_cell(&row, "text"),
            done: parse_csv_bool(&csv_cell(&row, "done")),
            note: csv_cell(&row, "note"),
            created_at: parse_optional_u64(&csv_cell(&row, "created_at")),
        });
    }

    let mut days = by_date
        .into_iter()
        .map(|(date, items)| FrogDay {
            updated_at: updated_at.get(&date).copied(),
            date,
            items: normalize_frog_items(items),
        })
        .collect::<Vec<_>>();
    days.sort_by(|left, right| left.date.cmp(&right.date));

    Ok(FrogDatabase {
        schema_version: 1,
        days,
    })
}

fn write_frog_database(path: &Path, database: &FrogDatabase) -> Result<(), String> {
    let mut rows = Vec::new();
    for day in &database.days {
        for item in normalize_frog_items(day.items.clone()) {
            if item.text.is_empty() {
                continue;
            }
            rows.push(vec![
                day.date.clone(),
                item.slot.to_string(),
                item.text,
                bool_csv(item.done),
                item.note,
                timestamp_csv(item.created_at),
                timestamp_csv(day.updated_at),
            ]);
        }
    }
    write_csv(path, FROG_CSV_HEADERS, rows)
}

fn read_habit_database(path: &Path) -> Result<HabitDatabase, String> {
    let rows = read_csv(path, HABIT_CSV_HEADERS)?;
    let mut definitions = Vec::new();
    let mut seen_definitions = HashSet::new();
    let mut day_map: HashMap<String, HashMap<String, bool>> = HashMap::new();
    let mut updated_at: HashMap<String, u64> = HashMap::new();

    for row in rows {
        let habit_id = csv_cell(&row, "habit_id");
        if habit_id.is_empty() {
            continue;
        }

        let habit_name = csv_cell(&row, "habit_name");
        if !habit_name.is_empty() && seen_definitions.insert(habit_id.clone()) {
            definitions.push(HabitDefinition {
                id: habit_id.clone(),
                label: habit_name,
                created_at: parse_optional_u64(&csv_cell(&row, "created_at")),
            });
        }

        let date = csv_cell(&row, "date");
        if date.is_empty() {
            continue;
        }

        parse_date(&date)?;
        // 稀疏存储：只保留勾选记录，历史遗留的 No 行不再入库
        if parse_csv_bool(&csv_cell(&row, "checked")) {
            day_map.entry(date.clone()).or_default().insert(habit_id, true);
        }

        if let Some(timestamp) = parse_optional_u64(&csv_cell(&row, "updated_at")) {
            updated_at
                .entry(date)
                .and_modify(|value| *value = (*value).max(timestamp))
                .or_insert(timestamp);
        }
    }

    let definitions = if definitions.is_empty() {
        default_habit_definitions()
    } else {
        definitions
    };

    let mut days = day_map
        .into_iter()
        .map(|(date, checks)| HabitDay {
            updated_at: updated_at.get(&date).copied(),
            date,
            checks,
        })
        .collect::<Vec<_>>();
    days.sort_by(|left, right| left.date.cmp(&right.date));

    Ok(HabitDatabase {
        schema_version: 1,
        definitions,
        days,
    })
}

fn write_habit_database(path: &Path, database: &HabitDatabase) -> Result<(), String> {
    let mut rows = Vec::new();
    for definition in &database.definitions {
        rows.push(vec![
            String::new(),
            definition.id.clone(),
            definition.label.clone(),
            String::new(),
            timestamp_csv(definition.created_at),
            String::new(),
        ]);
    }

    for day in &database.days {
        // 稀疏存储：只写勾选过的习惯，打一个卡只占一行
        for definition in &database.definitions {
            if !day.checks.get(&definition.id).copied().unwrap_or(false) {
                continue;
            }
            rows.push(vec![
                day.date.clone(),
                definition.id.clone(),
                definition.label.clone(),
                bool_csv(true),
                timestamp_csv(definition.created_at),
                timestamp_csv(day.updated_at),
            ]);
        }
    }

    write_csv(path, HABIT_CSV_HEADERS, rows)
}

fn year_key(date: &str) -> Result<String, String> {
    let (year, _, _) = parse_date(date)?;
    Ok(year)
}

fn parse_year(year: &str) -> Result<(), String> {
    if year.len() != 4 || !year.chars().all(|char| char.is_ascii_digit()) {
        return Err("年份格式应为 YYYY".to_string());
    }
    Ok(())
}

fn scope_rank(scope: &str) -> u8 {
    match scope { "year" => 0, "month" => 1, "week" => 2, _ => 3 }
}

fn sort_plan_items(items: &mut Vec<PlanItem>) {
    items.sort_by(|a, b| {
        scope_rank(&a.scope)
            .cmp(&scope_rank(&b.scope))
            .then(a.period.cmp(&b.period))
            .then(a.sort_order.cmp(&b.sort_order))
            .then(a.created_at.cmp(&b.created_at))
            .then(a.id.cmp(&b.id))
    });
}

fn migrate_monthly_to_items(legacy: &Path, target: &Path) -> Result<(), String> {
    let rows = read_csv(legacy, LEGACY_MONTHLY_CSV_HEADERS)?;
    let now = now_seconds();
    let mut items = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        let text = csv_cell(&row, "text");
        let month = csv_cell(&row, "month");
        if text.is_empty() || parse_month(&month).is_err() {
            continue;
        }
        let id = csv_cell(&row, "item_id");
        items.push(PlanItem {
            id: if id.is_empty() { format!("{month}-{}-{now}", index + 1) } else { id },
            text,
            done: parse_csv_bool(&csv_cell(&row, "done")),
            note: csv_cell(&row, "note"),
            scope: "month".to_string(),
            period: month,
            parent_id: String::new(),
            created_at: parse_optional_u64(&csv_cell(&row, "created_at")).or(Some(now)),
            updated_at: parse_optional_u64(&csv_cell(&row, "updated_at")).or(Some(now)),
            sort_order: 0,
        });
    }
    sort_plan_items(&mut items);
    write_plan_item_database(target, &PlanItemDatabase { schema_version: 1, items })
}

fn upsert_plan_items(items: &mut Vec<PlanItem>, incoming: Vec<PlanItem>, now: u64) -> Result<bool, String> {
    let mut changed = false;
    for item in incoming {
        let text = item.text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let note = item.note.trim().to_string();
        let scope = {
            let s = item.scope.trim();
            if s.is_empty() { "inbox".to_string() } else { s.to_string() }
        };
        let period = item.period.trim().to_string();
        validate_plan_item_scope(&scope, &period)?;
        let parent_id = item.parent_id.trim().to_string();
        let id = {
            let raw = item.id.trim();
            if raw.is_empty() { format!("item-{now}-{}", items.len() + 1) } else { raw.to_string() }
        };
        let sort_order = if item.sort_order == 0 {
            items.iter()
                .filter(|existing| existing.scope == scope && existing.period == period)
                .map(|existing| existing.sort_order)
                .max()
                .unwrap_or(0) + 1
        } else {
            item.sort_order
        };

        if let Some(existing) = items.iter_mut().find(|e| e.id == id) {
            let differs = existing.text != text
                || existing.done != item.done
                || existing.note != note
                || existing.scope != scope
                || existing.period != period
                || existing.parent_id != parent_id
                || existing.sort_order != item.sort_order;
            if differs {
                existing.text = text;
                existing.done = item.done;
                existing.note = note;
                existing.scope = scope;
                existing.period = period;
                existing.parent_id = parent_id;
                existing.sort_order = item.sort_order;
                existing.updated_at = Some(now);
                changed = true;
            }
        } else {
            items.push(PlanItem {
                id,
                text,
                done: item.done,
                note,
                scope,
                period,
                parent_id,
                created_at: item.created_at.or(Some(now)),
                updated_at: Some(now),
                sort_order,
            });
            changed = true;
        }
    }
    if changed {
        sort_plan_items(items);
    }
    Ok(changed)
}

fn select_journal_plan_items(items: &[PlanItem], week: &str, month: &str) -> Vec<PlanItem> {
    let mut picked: Vec<PlanItem> = items
        .iter()
        .filter(|item| {
            (item.scope == "week" && item.period == week) || (item.scope == "month" && item.period == month)
        })
        .cloned()
        .collect();
    sort_plan_items(&mut picked);
    picked
}

fn read_plan_item_database(path: &Path) -> Result<PlanItemDatabase, String> {
    let legacy = path.with_file_name("monthly-important.csv");
    if !path.exists() && legacy.exists() {
        migrate_monthly_to_items(&legacy, path)?;
    }
    let rows = read_csv(path, PLAN_ITEM_CSV_HEADERS)?;
    let now = now_seconds();
    let mut items = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        let text = csv_cell(&row, "text");
        if text.is_empty() {
            continue;
        }
        let scope = {
            let s = csv_cell(&row, "scope");
            if s.is_empty() { "inbox".to_string() } else { s }
        };
        let period = csv_cell(&row, "period");
        validate_plan_item_scope(&scope, &period)?;
        let id = csv_cell(&row, "item_id");
        items.push(PlanItem {
            id: if id.is_empty() { format!("item-{}-{now}", index + 1) } else { id },
            text,
            done: parse_csv_bool(&csv_cell(&row, "done")),
            note: csv_cell(&row, "note"),
            scope,
            period,
            parent_id: csv_cell(&row, "parent_id"),
            created_at: parse_optional_u64(&csv_cell(&row, "created_at")).or(Some(now)),
            updated_at: parse_optional_u64(&csv_cell(&row, "updated_at")).or(Some(now)),
            sort_order: csv_cell(&row, "sort_order").parse().unwrap_or(0),
        });
    }
    sort_plan_items(&mut items);
    Ok(PlanItemDatabase { schema_version: 1, items })
}

fn write_plan_item_database(path: &Path, database: &PlanItemDatabase) -> Result<(), String> {
    let rows = database
        .items
        .iter()
        .map(|item| vec![
            item.id.clone(),
            item.text.clone(),
            bool_csv(item.done),
            item.note.clone(),
            item.scope.clone(),
            item.period.clone(),
            item.parent_id.clone(),
            timestamp_csv(item.created_at),
            timestamp_csv(item.updated_at),
            item.sort_order.to_string(),
        ])
        .collect();
    write_csv(path, PLAN_ITEM_CSV_HEADERS, rows)
}

fn read_annual_goal_database(path: &Path) -> Result<AnnualGoalDatabase, String> {
    let rows = read_csv(path, ANNUAL_GOAL_CSV_HEADERS)?;
    let now = now_seconds();
    let mut by_year: HashMap<String, Vec<AnnualGoalItem>> = HashMap::new();
    let mut updated_at: HashMap<String, u64> = HashMap::new();

    for (index, row) in rows.into_iter().enumerate() {
        let year = csv_cell(&row, "year");
        parse_year(&year)?;
        let item_id = csv_cell(&row, "item_id");

        // Year metadata row — preserves updated_at for years with 0 items
        if item_id == "__YEAR__" {
            let updated = parse_optional_u64(&csv_cell(&row, "updated_at"));
            if let Some(timestamp) = updated {
                updated_at
                    .entry(year.clone())
                    .and_modify(|value| *value = (*value).max(timestamp))
                    .or_insert(timestamp);
            }
            by_year.entry(year.clone()).or_default();
            continue;
        }

        let text = csv_cell(&row, "text");
        if text.is_empty() {
            continue;
        }

        let updated = parse_optional_u64(&csv_cell(&row, "updated_at"));
        if let Some(timestamp) = updated {
            updated_at
                .entry(year.clone())
                .and_modify(|value| *value = (*value).max(timestamp))
                .or_insert(timestamp);
        }

        by_year
            .entry(year.clone())
            .or_default()
            .push(AnnualGoalItem {
                id: {
                    if item_id.is_empty() {
                        format!("{year}-{}-{now}", index + 1)
                    } else {
                        item_id
                    }
                },
                text,
                done: parse_csv_bool(&csv_cell(&row, "done")),
                created_at: parse_optional_u64(&csv_cell(&row, "created_at")).or(Some(now)),
                updated_at: updated.or(Some(now)),
                sort_order: csv_cell(&row, "sort_order").parse().unwrap_or(0),
            });
    }

    let mut years = by_year
        .into_iter()
        .map(|(year, mut items)| {
            items.sort_by(|left, right| {
                left.sort_order.cmp(&right.sort_order)
                    .then(left.created_at.cmp(&right.created_at))
                    .then(left.id.cmp(&right.id))
            });
            AnnualGoalRecord {
                updated_at: updated_at.get(&year).copied(),
                year,
                items,
            }
        })
        .collect::<Vec<_>>();
    years.sort_by(|left, right| left.year.cmp(&right.year));

    Ok(AnnualGoalDatabase {
        schema_version: 1,
        years,
    })
}

fn write_annual_goal_database(path: &Path, database: &AnnualGoalDatabase) -> Result<(), String> {
    let mut rows = Vec::new();
    for record in &database.years {
        // Always write a year metadata row to preserve updated_at through CSV round-trips
        rows.push(vec![
            record.year.clone(),
            "__YEAR__".to_string(),
            String::new(),
            String::new(),
            String::new(),
            timestamp_csv(record.updated_at),
            "0".to_string(),
        ]);
        for item in &record.items {
            rows.push(vec![
                record.year.clone(),
                item.id.clone(),
                item.text.clone(),
                bool_csv(item.done),
                timestamp_csv(item.created_at),
                timestamp_csv(item.updated_at.or(record.updated_at)),
                item.sort_order.to_string(),
            ]);
        }
    }
    write_csv(path, ANNUAL_GOAL_CSV_HEADERS, rows)
}

fn parse_date(date: &str) -> Result<(String, String, String), String> {
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 {
        return Err("日期格式应为 YYYY-MM-DD".to_string());
    }

    let year = parts[0];
    let month = parts[1];
    let day = parts[2];

    let valid = year.len() == 4
        && month.len() == 2
        && day.len() == 2
        && year.chars().all(|char| char.is_ascii_digit())
        && month.chars().all(|char| char.is_ascii_digit())
        && day.chars().all(|char| char.is_ascii_digit());

    if !valid {
        return Err("日期格式应为 YYYY-MM-DD".to_string());
    }

    Ok((year.to_string(), month.to_string(), day.to_string()))
}

fn daily_path(app: &tauri::AppHandle, date: &str) -> Result<PathBuf, String> {
    let (year, month, _) = parse_date(date)?;
    Ok(vault_root(app)?
        .join("01-Daily")
        .join(year)
        .join(month)
        .join(format!("{date}.md")))
}

fn default_template(date: &str, day_index: u32) -> String {
    format!(
        r#"---
type: daily
date: {date}
day_index: {day_index}
tags:
  - daily
  - morning
---

# 第 {day_index} 天

## 今天是什么日子


## 今天最重要的三件事

1. 
2. 
3. 

## 我现在的状态


## 今天想成为怎样的人


## 今天要避免什么


## 今日待办

- [ ] 

## 晚间回看


"#
    )
}

fn day_title(day_index: u32) -> String {
    format!("第 {day_index} 天")
}

fn is_legacy_title(title: &str, date: &str) -> bool {
    title == format!("{date} 晨间日记") || title.ends_with("晨间日记")
}

fn modified_seconds(path: &PathBuf) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn frontmatter_value(content: &str, key: &str) -> Option<String> {
    if !content.starts_with("---") {
        return None;
    }

    let end = content.find("\n---")?;
    content[3..end].lines().find_map(|line| {
        let (left, right) = line.split_once(':')?;
        if left.trim() == key {
            Some(right.trim().to_string())
        } else {
            None
        }
    })
}

fn day_index_from_content(content: &str) -> Option<u32> {
    frontmatter_value(content, "day_index")
        .or_else(|| frontmatter_value(content, "day"))
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
}

fn collect_daily_files(root: &Path) -> Result<Vec<DailyFile>, String> {
    let daily_dir = root.join("01-Daily");
    if !daily_dir.exists() {
        return Ok(Vec::new());
    }

    let mut files = Vec::new();
    for year_entry in fs::read_dir(&daily_dir).map_err(|err| format!("读取日记目录失败：{err}"))?
    {
        let year_entry = year_entry.map_err(|err| format!("读取日记目录失败：{err}"))?;
        let year_path = year_entry.path();
        if !year_path.is_dir() {
            continue;
        }

        for month_entry in
            fs::read_dir(&year_path).map_err(|err| format!("读取日记目录失败：{err}"))?
        {
            let month_entry = month_entry.map_err(|err| format!("读取日记目录失败：{err}"))?;
            let month_path = month_entry.path();
            if !month_path.is_dir() {
                continue;
            }

            for file_entry in
                fs::read_dir(&month_path).map_err(|err| format!("读取日记目录失败：{err}"))?
            {
                let file_entry = file_entry.map_err(|err| format!("读取日记文件失败：{err}"))?;
                let path = file_entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("md") {
                    continue;
                }

                let Some(date) = path.file_stem().and_then(|value| value.to_str()) else {
                    continue;
                };

                if parse_date(date).is_err() {
                    continue;
                }

                let content = fs::read_to_string(&path).unwrap_or_default();
                let explicit_day_index = day_index_from_content(&content);
                files.push(DailyFile {
                    date: date.to_string(),
                    path,
                    content,
                    explicit_day_index,
                });
            }
        }
    }

    files.sort_by(|left, right| left.date.cmp(&right.date));
    Ok(files)
}

fn assigned_day_indices(files: &[DailyFile]) -> HashMap<String, u32> {
    let mut result = HashMap::new();
    let mut used = HashSet::new();

    for file in files {
        if let Some(index) = file.explicit_day_index {
            result.insert(file.date.clone(), index);
            used.insert(index);
        }
    }

    let mut next = 1;
    for file in files {
        if result.contains_key(&file.date) {
            continue;
        }

        while used.contains(&next) {
            next += 1;
        }

        result.insert(file.date.clone(), next);
        used.insert(next);
    }

    result
}

fn inferred_day_index(files: &[DailyFile], date: &str) -> u32 {
    assigned_day_indices(files)
        .get(date)
        .copied()
        .unwrap_or_else(|| next_day_index(files))
}

fn next_day_index(files: &[DailyFile]) -> u32 {
    assigned_day_indices(files)
        .values()
        .copied()
        .max()
        .unwrap_or(0)
        + 1
}

fn title_from_content(content: &str, date: &str, day_index: u32) -> String {
    let title = content
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("# "))
        .map(|line| line.trim_start_matches("# ").to_string());

    match title {
        Some(title) if !is_legacy_title(&title, date) => title,
        _ => day_title(day_index),
    }
}

#[tauri::command]
fn get_vault_settings(app: tauri::AppHandle) -> Result<VaultSettings, String> {
    vault_settings(&app)
}

#[tauri::command]
async fn pick_vault_dir(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let mut dialog = app.dialog().file().set_title("选择日记本位置");
    if let Ok(path) = vault_root(&app) {
        if let Some(start_dir) = existing_dialog_dir(&path) {
            dialog = dialog.set_directory(start_dir);
        }
    }

    match dialog.blocking_pick_folder() {
        Some(path) => dialog_path_to_string(path).map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
async fn pick_app_icon_source(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Select app icon source")
        .add_filter("Images and icons", &["png", "jpg", "jpeg", "ico"]);

    if let Ok(settings) = read_app_settings(&app) {
        if let Some(source) = settings.app_icon_source.as_deref() {
            let path = PathBuf::from(source.trim());
            if let Some(start_dir) = existing_dialog_dir(&path) {
                dialog = dialog.set_directory(start_dir);
            }
        }
    }

    match dialog.blocking_pick_file() {
        Some(path) => dialog_path_to_string(path).map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
fn set_vault_dir(app: tauri::AppHandle, path: String) -> Result<VaultSettings, String> {
    let path =
        configured_vault_path(&path)?.ok_or_else(|| "请填写日记本目录的完整路径".to_string())?;
    ensure_vault_dirs(&path)?;
    let mut settings = read_app_settings(&app)?;
    settings.vault_dir = Some(path.display().to_string());
    #[cfg(target_os = "macos")]
    if is_mas_distribution() {
        match mas_create_vault_bookmark(&path) {
            Ok(bookmark) => {
                let _ = mas_resolve_vault_bookmark(&bookmark);
                settings.vault_dir_bookmark = Some(bookmark);
            }
            Err(err) => log::warn!("MAS 创建日记本访问书签失败：{err}"),
        }
    }
    write_app_settings(&app, &settings)?;
    // 通知正在运行的 Syncthing 更新同步文件夹路径
    if let Some(state) = app.try_state::<sync::SyncState>() {
        sync::notify_vault_path_changed(&state, &path);
    }
    vault_settings(&app)
}

#[tauri::command]
fn reset_vault_dir(app: tauri::AppHandle) -> Result<VaultSettings, String> {
    let mut settings = read_app_settings(&app)?;
    settings.vault_dir = None;
    settings.vault_dir_bookmark = None;
    write_app_settings(&app, &settings)?;
    // MAS 不允许回落到沙盒容器，重置后立即重新选择目录
    #[cfg(target_os = "macos")]
    if is_mas_distribution() {
        mas_pick_and_save_vault(&app);
    }
    // 通知正在运行的 Syncthing 更新为当前生效路径
    if let Some(state) = app.try_state::<sync::SyncState>() {
        if let Ok(path) = vault_root(&app) {
            sync::notify_vault_path_changed(&state, &path);
        }
    }
    vault_settings(&app)
}

#[tauri::command]
fn set_app_icon_source(app: tauri::AppHandle, path: String) -> Result<VaultSettings, String> {
    let path =
        configured_app_icon_source(&path)?.ok_or_else(|| "请选择应用图标源图。".to_string())?;
    let mut settings = read_app_settings(&app)?;
    settings.app_icon_source = Some(path.display().to_string());
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

#[tauri::command]
fn reset_app_icon_source(app: tauri::AppHandle) -> Result<VaultSettings, String> {
    let mut settings = read_app_settings(&app)?;
    settings.app_icon_source = None;
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

#[tauri::command]
async fn pick_journal_images_dir(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let mut dialog = app.dialog().file().set_title("选择日记图片目录");
    if let Ok(path) = images_root(&app) {
        if let Some(start_dir) = existing_dialog_dir(&path) {
            dialog = dialog.set_directory(start_dir);
        }
    }

    match dialog.blocking_pick_folder() {
        Some(path) => dialog_path_to_string(path).map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
fn set_journal_images_dir(app: tauri::AppHandle, path: String) -> Result<VaultSettings, String> {
    let path =
        configured_vault_path(&path)?.ok_or_else(|| "请填写图片目录的完整路径".to_string())?;
    fs::create_dir_all(&path).map_err(|err| format!("创建图片目录失败：{err}"))?;
    let mut settings = read_app_settings(&app)?;
    settings.journal_images_dir = Some(path.display().to_string());
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

#[tauri::command]
fn reset_journal_images_dir(app: tauri::AppHandle) -> Result<VaultSettings, String> {
    let mut settings = read_app_settings(&app)?;
    settings.journal_images_dir = None;
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

fn is_wallpaper_image(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());

    matches!(
        extension.as_deref(),
        Some("png") | Some("jpg") | Some("jpeg") | Some("webp") | Some("gif") | Some("bmp")
    )
}

fn collect_wallpaper_images(root: &Path) -> Result<Vec<WallpaperImage>, String> {
    if !root.is_dir() {
        return Err("没有找到这个应用背景目录。".to_string());
    }

    let mut folders = vec![root.to_path_buf()];
    let mut images = Vec::new();

    while let Some(folder) = folders.pop() {
        let entries =
            fs::read_dir(&folder).map_err(|err| format!("读取应用背景目录失败：{err}"))?;
        for entry in entries {
            let entry = entry.map_err(|err| format!("读取应用背景目录失败：{err}"))?;
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.is_file() && is_wallpaper_image(&path) {
                let name = path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("wallpaper")
                    .to_string();
                images.push(WallpaperImage {
                    path: path.display().to_string(),
                    name,
                });
            }
        }

        if images.len() >= 3000 {
            break;
        }
    }

    images.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(images)
}

#[tauri::command]
async fn pick_wallpaper_dir(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let mut dialog = app.dialog().file().set_title("选择应用背景目录");
    if let Ok(settings) = read_app_settings(&app) {
        if let Some(path) = configured_wallpaper_dir(&settings)? {
            if let Some(start_dir) = existing_dialog_dir(&path) {
                dialog = dialog.set_directory(start_dir);
            }
        }
    }

    match dialog.blocking_pick_folder() {
        Some(path) => dialog_path_to_string(path).map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
async fn pick_wallpaper_image(app: tauri::AppHandle) -> Result<Option<WallpaperImage>, String> {
    let mut dialog = app
        .dialog()
        .file()
        .set_title("选择应用背景图片")
        .add_filter("图片", &["png", "jpg", "jpeg", "webp", "gif", "bmp"]);

    if let Ok(settings) = read_app_settings(&app) {
        if let Some(path) = configured_wallpaper_dir(&settings)? {
            if let Some(start_dir) = existing_dialog_dir(&path) {
                dialog = dialog.set_directory(start_dir);
            }
        }
    }

    let Some(picked) = dialog.blocking_pick_file() else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|err| format!("无法读取选择路径：{err}"))?;
    if !path.is_file() || !is_wallpaper_image(&path) {
        return Err("请选择 PNG、JPG、JPEG、WEBP、GIF 或 BMP 图片。".to_string());
    }

    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("wallpaper")
        .to_string();

    Ok(Some(WallpaperImage {
        path: path.display().to_string(),
        name,
    }))
}

#[tauri::command]
fn set_wallpaper_dir(app: tauri::AppHandle, path: String) -> Result<VaultSettings, String> {
    let path = configured_vault_path(&path)?
        .ok_or_else(|| "请填写应用背景目录的完整路径。".to_string())?;
    if !path.is_dir() {
        return Err("没有找到这个应用背景目录。".to_string());
    }

    let mut settings = read_app_settings(&app)?;
    settings.wallpaper_dir = Some(path.display().to_string());
    write_app_settings(&app, &settings)?;
    log::info!("application background directory set to {}", path.display());
    vault_settings(&app)
}

#[tauri::command]
fn reset_wallpaper_dir(app: tauri::AppHandle) -> Result<VaultSettings, String> {
    let mut settings = read_app_settings(&app)?;
    settings.wallpaper_dir = None;
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

#[tauri::command]
fn list_wallpaper_images(app: tauri::AppHandle) -> Result<Vec<WallpaperImage>, String> {
    let settings = read_app_settings(&app)?;
    let Some(path) = configured_wallpaper_dir(&settings)? else {
        log::info!("application background directory is not configured");
        return Ok(Vec::new());
    };

    let images = collect_wallpaper_images(&path)?;
    log::info!(
        "application background scan found {} images in {}",
        images.len(),
        path.display()
    );
    Ok(images)
}

fn sanitize_image_file_name(name: &str) -> String {
    let trimmed = name.trim();
    let base = trimmed
        .rsplit(|character| character == '/' || character == '\\')
        .next()
        .unwrap_or(trimmed)
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|&character| {
            !matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{0}')
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "image.png".to_string()
    } else {
        cleaned.to_string()
    }
}

#[tauri::command]
async fn save_journal_image_bytes(
    app: tauri::AppHandle,
    date: String,
    file_name: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    let (year, month, _) = parse_date(&date)?;
    if bytes.is_empty() {
        return Err("图片内容为空".to_string());
    }

    let target_dir = images_root(&app)?.join(year).join(month);
    fs::create_dir_all(&target_dir).map_err(|err| format!("创建图片目录失败：{err}"))?;

    let safe_name = sanitize_image_file_name(&file_name);
    let target = target_dir.join(format!("{date}-{}-{safe_name}", write_nonce()));
    fs::write(&target, &bytes).map_err(|err| format!("保存图片失败：{err}"))?;
    Ok(target.display().to_string())
}

#[tauri::command]
async fn pick_journal_image(app: tauri::AppHandle, date: String) -> Result<Option<String>, String> {
    let (year, month, _) = parse_date(&date)?;
    let dialog = app
        .dialog()
        .file()
        .set_title("选择要插入的图片")
        .add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp", "bmp"]);

    let Some(picked) = dialog.blocking_pick_file() else {
        return Ok(None);
    };
    let source = picked
        .into_path()
        .map_err(|err| format!("无法读取选择路径：{err}"))?;

    let target_dir = images_root(&app)?.join(year).join(month);
    fs::create_dir_all(&target_dir).map_err(|err| format!("创建图片目录失败：{err}"))?;

    let file_name = source
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("image.png");
    let target = target_dir.join(format!("{date}-{}-{file_name}", write_nonce()));
    fs::copy(&source, &target).map_err(|err| format!("复制图片失败：{err}"))?;
    Ok(Some(target.display().to_string()))
}

#[tauri::command]
fn set_visual_template(
    app: tauri::AppHandle,
    template_id: String,
) -> Result<VaultSettings, String> {
    let mut settings = read_app_settings(&app)?;
    let templates = normalize_visual_templates(&settings.custom_templates);
    let template_id = template_id.trim();

    if !templates.iter().any(|template| template.id == template_id) {
        return Err("没有找到这个视觉模板。".to_string());
    }

    settings.visual_template_id = Some(template_id.to_string());
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

#[tauri::command]
fn add_visual_template(
    app: tauri::AppHandle,
    name: String,
    illustration: String,
) -> Result<VaultSettings, String> {
    let name = name.trim();
    let illustration = illustration.trim();
    if name.is_empty() {
        return Err("请填写模板名称。".to_string());
    }
    if illustration.is_empty() {
        return Err("请填写插画图片路径。".to_string());
    }

    let mut settings = read_app_settings(&app)?;
    let id = format!(
        "custom-{}-{}",
        now_seconds(),
        settings.custom_templates.len() + 1
    );
    settings.custom_templates.push(VisualTemplate {
        id: id.clone(),
        name: name.to_string(),
        illustration: illustration.to_string(),
    });
    settings.visual_template_id = Some(id);
    write_app_settings(&app, &settings)?;
    vault_settings(&app)
}

#[tauri::command]
async fn get_database_manager(app: tauri::AppHandle) -> Result<JournalDatabaseManager, String> {
    let (frogs_path, habits_path, items_path, annual_goals_path) = database_paths(&app)?;
    let mut habits = read_habit_database(&habits_path)?;
    if habits.definitions.is_empty() {
        habits.definitions = default_habit_definitions();
        write_habit_database(&habits_path, &habits)?;
    }

    Ok(JournalDatabaseManager {
        frogs: read_frog_database(&frogs_path)?,
        habits,
        items: read_plan_item_database(&items_path)?,
        annual_goals: read_annual_goal_database(&annual_goals_path)?,
        paths: database_path_labels(&frogs_path, &habits_path, &items_path, &annual_goals_path),
    })
}

#[tauri::command]
async fn save_frog_database(
    app: tauri::AppHandle,
    days: Vec<FrogDay>,
) -> Result<FrogDatabase, String> {
    let (frogs_path, _, _, _) = database_paths(&app)?;
    let now = now_seconds();
    let existing_db = read_frog_database(&frogs_path)?;
    let mut normalized_days = Vec::new();
    let mut seen = HashSet::new();

    for day in days {
        parse_date(&day.date)?;
        if !seen.insert(day.date.clone()) {
            continue;
        }
        let items = normalize_frog_items(day.items);
        let prev = existing_db.days.iter().find(|d| d.date == day.date);
        let changed = match prev {
            Some(p) => {
                p.items.len() != items.len()
                    || p.items.iter().zip(items.iter()).any(|(a, b)| {
                        a.text != b.text || a.done != b.done || a.note != b.note
                    })
            }
            None => true,
        };
        normalized_days.push(FrogDay {
            date: day.date,
            items,
            updated_at: if changed { Some(now) } else { prev.and_then(|p| p.updated_at) },
        });
    }

    normalized_days.sort_by(|left, right| left.date.cmp(&right.date));
    let database = FrogDatabase {
        schema_version: 1,
        days: normalized_days,
    };
    write_frog_database(&frogs_path, &database)?;
    Ok(database)
}

#[tauri::command]
async fn save_habit_database(
    app: tauri::AppHandle,
    definitions: Vec<HabitDefinition>,
    days: Vec<HabitDay>,
) -> Result<HabitDatabase, String> {
    let (_, habits_path, _, _) = database_paths(&app)?;
    let now = now_seconds();
    let existing_db = read_habit_database(&habits_path)?;
    // 前端可能不传 created_at，优先沿用磁盘上已有的创建时间，
    // 避免把它回填成当前时间后导致整个 CSV 每一行都被重写。
    let definitions = definitions
        .into_iter()
        .map(|definition| {
            if definition.created_at.is_none() {
                let existing = existing_db
                    .definitions
                    .iter()
                    .find(|item| item.id == definition.id)
                    .and_then(|item| item.created_at);
                if let Some(created_at) = existing {
                    return HabitDefinition { created_at: Some(created_at), ..definition };
                }
            }
            definition
        })
        .collect();
    let definitions = normalize_habit_definitions(definitions, now);
    let definition_ids: HashSet<String> = definitions.iter().map(|d| d.id.clone()).collect();

    let mut normalized_days = Vec::new();
    let mut seen = HashSet::new();
    let mut any_day_changed = false;
    for day in days {
        parse_date(&day.date)?;
        if !seen.insert(day.date.clone()) {
            continue;
        }
        let checks: HashMap<String, bool> = day
            .checks
            .into_iter()
            .filter(|(id, checked)| *checked && definition_ids.contains(id))
            .collect();
        // 全部取消勾选时这一天不再入库
        if checks.is_empty() {
            continue;
        }
        let prev = existing_db.days.iter().find(|d| d.date == day.date);
        let changed = match prev {
            Some(p) => p.checks != checks,
            None => true,
        };
        if changed {
            any_day_changed = true;
        }
        normalized_days.push(HabitDay {
            date: day.date,
            checks,
            updated_at: if changed { Some(now) } else { prev.and_then(|p| p.updated_at) },
        });
    }

    normalized_days.sort_by(|left, right| left.date.cmp(&right.date));
    let database = HabitDatabase {
        schema_version: 1,
        days: normalized_days,
        definitions,
    };
    // 无实质变化则不落盘，避免整文件重写触发无谓同步
    let definitions_changed = existing_db.definitions.len() != database.definitions.len()
        || existing_db
            .definitions
            .iter()
            .zip(&database.definitions)
            .any(|(old, new)| old != new);
    let days_removed = existing_db.days.len() != database.days.len();
    if definitions_changed || days_removed || any_day_changed {
        write_habit_database(&habits_path, &database)?;
    }
    Ok(database)
}

#[tauri::command]
async fn save_plan_item_database(
    app: tauri::AppHandle,
    items: Vec<PlanItem>,
) -> Result<PlanItemDatabase, String> {
    let (_, _, items_path, _) = database_paths(&app)?;
    let now = now_seconds();
    let existing = read_plan_item_database(&items_path)?;
    let mut normalized: Vec<PlanItem> = Vec::new();
    let mut seen = HashSet::new();

    for item in items {
        let text = item.text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let scope = {
            let s = item.scope.trim();
            if s.is_empty() { "inbox".to_string() } else { s.to_string() }
        };
        let period = item.period.trim().to_string();
        validate_plan_item_scope(&scope, &period)?;
        let id = {
            let raw = item.id.trim();
            if raw.is_empty() { format!("item-{now}-{}", normalized.len() + 1) } else { raw.to_string() }
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let note = item.note.trim().to_string();
        let parent_id = item.parent_id.trim().to_string();
        let prev = existing.items.iter().find(|p| p.id == id);
        let differs = match prev {
            Some(p) => p.text != text || p.done != item.done || p.note != note
                || p.scope != scope || p.period != period || p.parent_id != parent_id,
            None => true,
        };
        normalized.push(PlanItem {
            id,
            text,
            done: item.done,
            note,
            scope,
            period,
            parent_id,
            created_at: prev.and_then(|p| p.created_at).or(item.created_at).or(Some(now)),
            updated_at: if differs { Some(now) } else { prev.and_then(|p| p.updated_at) },
            sort_order: item.sort_order,
        });
    }

    sort_plan_items(&mut normalized);
    let database = PlanItemDatabase { schema_version: 1, items: normalized };
    write_plan_item_database(&items_path, &database)?;
    Ok(database)
}

#[tauri::command]
async fn get_journal_databases(
    app: tauri::AppHandle,
    date: String,
) -> Result<JournalDatabases, String> {
    parse_date(&date)?;
    let month = month_key(&date)?;
    let year = year_key(&date)?;
    let week = week_key(&date)?;
    let (frogs_path, habits_path, items_path, annual_goals_path) = database_paths(&app)?;
    let plan_items_present = items_path.exists()
        || items_path.with_file_name("monthly-important.csv").exists();

    let frogs_db = read_frog_database(&frogs_path)?;
    let habits_db = read_habit_database(&habits_path)?;
    let items_db = read_plan_item_database(&items_path)?;

    let frogs = frogs_db
        .days
        .iter()
        .find(|day| day.date == date)
        .cloned()
        .unwrap_or(FrogDay {
            date: date.clone(),
            items: Vec::new(),
            updated_at: None,
        });

    let habits = habits_db
        .days
        .iter()
        .find(|day| day.date == date)
        .cloned()
        .unwrap_or(HabitDay {
            date: date.clone(),
            checks: HashMap::new(),
            updated_at: None,
        });

    let annual_goals_db = read_annual_goal_database(&annual_goals_path)?;
    let annual_goals = annual_goals_db
        .years
        .iter()
        .find(|record| record.year == year)
        .cloned()
        .unwrap_or(AnnualGoalRecord {
            year: year.clone(),
            items: Vec::new(),
            updated_at: None,
        });

    Ok(JournalDatabases {
        frogs,
        frog_backlog: collect_frog_backlog(&frogs_db.days),
        habits,
        habit_definitions: habits_db.definitions,
        plan_items: plan_items_present
            .then(|| select_journal_plan_items(&items_db.items, &week, &month)),
        annual_goals,
        paths: database_path_labels(&frogs_path, &habits_path, &items_path, &annual_goals_path),
    })
}

#[tauri::command]
async fn save_journal_databases(
    app: tauri::AppHandle,
    date: String,
    frogs: Vec<FrogItem>,
    habits: HashMap<String, bool>,
    plan_items: Vec<PlanItem>,
    frog_backlog: Option<Vec<FrogBacklogItem>>,
    annual_goals: Option<Vec<AnnualGoalItem>>,
) -> Result<JournalDatabases, String> {
    parse_date(&date)?;
    let month = month_key(&date)?;
    let week = week_key(&date)?;
    let now = now_seconds();
    let (frogs_path, habits_path, items_path, annual_goals_path) = database_paths(&app)?;

    let mut frogs_db = read_frog_database(&frogs_path)?;
    let normalized_frogs = normalize_frog_items(frogs);
    let has_frog_content = normalized_frogs.iter().any(|item| !item.text.is_empty());
    // 变更检测：比较传入数据与已存储数据，无变化则不写文件（避免触发无谓同步）
    let existing_frog_day = frogs_db.days.iter().find(|day| day.date == date);
    let frogs_changed = if has_frog_content {
        match existing_frog_day {
            Some(day) => !frog_items_content_eq(&day.items, &normalized_frogs),
            None => true,
        }
    } else {
        existing_frog_day.is_some()
    };
    if frogs_changed {
        frogs_db.days.retain(|day| day.date != date);
        if has_frog_content {
            frogs_db.days.push(FrogDay {
                date: date.clone(),
                items: normalized_frogs,
                updated_at: Some(now),
            });
        }
        frogs_db.days.sort_by(|left, right| left.date.cmp(&right.date));
    }
    let backlog_items = frog_backlog.unwrap_or_default();
    let backlog_changed = if backlog_items.is_empty() {
        false
    } else {
        apply_frog_backlog(&mut frogs_db.days, backlog_items, now)?
    };
    if frogs_changed || backlog_changed {
        write_frog_database(&frogs_path, &frogs_db)?;
    }

    let mut habits_db = read_habit_database(&habits_path)?;
    if habits_db.definitions.is_empty() {
        habits_db.definitions = default_habit_definitions();
    }
    // 稀疏存储：只保留勾选的习惯，未勾选不入库
    let habits: HashMap<String, bool> = habits.into_iter().filter(|(_, checked)| *checked).collect();
    let has_habit_content = !habits.is_empty();
    let existing_habit_day = habits_db.days.iter().find(|day| day.date == date);
    let habits_changed = if has_habit_content {
        match existing_habit_day {
            Some(day) => day.checks != habits,
            None => true,
        }
    } else {
        existing_habit_day.is_some()
    };
    if habits_changed {
        habits_db.days.retain(|day| day.date != date);
        if has_habit_content {
            habits_db.days.push(HabitDay {
                date: date.clone(),
                checks: habits,
                updated_at: Some(now),
            });
        }
        habits_db.days.sort_by(|left, right| left.date.cmp(&right.date));
        write_habit_database(&habits_path, &habits_db)?;
    }

    let mut items_db = read_plan_item_database(&items_path)?;
    if upsert_plan_items(&mut items_db.items, plan_items, now)? {
        write_plan_item_database(&items_path, &items_db)?;
    }

    let mut annual_goals_db = read_annual_goal_database(&annual_goals_path)?;
    let year = year_key(&date)?;
    log::info!("[save_journal_databases] annual_goals param: {:?} items", annual_goals.as_ref().map(|v| v.len()));
    if let Some(goal_items) = annual_goals {
        let existing_record = annual_goals_db.years.iter().find(|r| r.year == year);
        let prev_updated_at = existing_record.and_then(|r| r.updated_at);
        let (normalized, any_changed) = normalize_annual_goal_items(&year, goal_items, now, existing_record);
        log::info!("[save_journal_databases] normalized {} annual goal items for year {}, changed={}", normalized.len(), year, any_changed);
        let record = AnnualGoalRecord {
            year: year.clone(),
            items: normalized,
            updated_at: if any_changed { Some(now) } else { prev_updated_at },
        };
        annual_goals_db.years.retain(|r| r.year != year);
        annual_goals_db.years.push(record);
        annual_goals_db
            .years
            .sort_by(|left, right| left.year.cmp(&right.year));
        if any_changed {
            write_annual_goal_database(&annual_goals_path, &annual_goals_db)?;
        }
    }

    let saved_frogs = frogs_db
        .days
        .iter()
        .find(|day| day.date == date)
        .cloned()
        .unwrap_or(FrogDay {
            date: date.clone(),
            items: Vec::new(),
            updated_at: None,
        });
    let saved_annual_goals = annual_goals_db
        .years
        .iter()
        .find(|record| record.year == year)
        .cloned()
        .unwrap_or(AnnualGoalRecord {
            year: year.clone(),
            items: Vec::new(),
            updated_at: None,
        });

    let saved_habits = habits_db
        .days
        .iter()
        .find(|day| day.date == date)
        .cloned()
        .unwrap_or(HabitDay {
            date: date.clone(),
            checks: HashMap::new(),
            updated_at: None,
        });

    Ok(JournalDatabases {
        frogs: saved_frogs,
        frog_backlog: collect_frog_backlog(&frogs_db.days),
        habits: saved_habits,
        habit_definitions: habits_db.definitions,
        plan_items: Some(select_journal_plan_items(&items_db.items, &week, &month)),
        annual_goals: saved_annual_goals,
        paths: database_path_labels(&frogs_path, &habits_path, &items_path, &annual_goals_path),
    })
}

#[tauri::command]
async fn save_annual_goal_database(
    app: tauri::AppHandle,
    years: Vec<AnnualGoalRecord>,
) -> Result<AnnualGoalDatabase, String> {
    let (_, _, _, annual_goals_path) = database_paths(&app)?;
    let now = now_seconds();
    let existing_db = read_annual_goal_database(&annual_goals_path)?;
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();
    for record in years {
        parse_year(&record.year)?;
        if !seen.insert(record.year.clone()) {
            continue;
        }
        let existing_record = existing_db.years.iter().find(|r| r.year == record.year);
        let prev_updated_at = existing_record.and_then(|r| r.updated_at);
        let (items, any_changed) = normalize_annual_goal_items(&record.year, record.items, now, existing_record);
        normalized.push(AnnualGoalRecord {
            year: record.year,
            items,
            updated_at: if any_changed { Some(now) } else { prev_updated_at },
        });
    }
    normalized.sort_by(|left, right| left.year.cmp(&right.year));
    let database = AnnualGoalDatabase {
        schema_version: 1,
        years: normalized,
    };
    write_annual_goal_database(&annual_goals_path, &database)?;
    Ok(database)
}

fn normalize_annual_goal_items(
    year: &str,
    items: Vec<AnnualGoalItem>,
    now: u64,
    existing: Option<&AnnualGoalRecord>,
) -> (Vec<AnnualGoalItem>, bool) {
    let mut any_changed = existing.is_none();
    let mut next_order = existing
        .and_then(|record| record.items.iter().map(|item| item.sort_order).max())
        .unwrap_or(0) + 1;
    let mut normalized = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let text = item.text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let id = if item.id.trim().is_empty() {
            format!("{year}-{}-{now}", index + 1)
        } else {
            item.id
        };
        let prev = existing.and_then(|record| record.items.iter().find(|i| i.id == id));
        let sort_order = if prev.is_none() && item.sort_order == 0 {
            let order = next_order;
            next_order += 1;
            order
        } else {
            item.sort_order
        };
        let changed = match prev {
            Some(p) => p.text != text || p.done != item.done || p.sort_order != item.sort_order,
            None => true,
        };
        if changed {
            any_changed = true;
        }
        normalized.push(AnnualGoalItem {
            id,
            text,
            done: item.done,
            created_at: item.created_at.or(prev.and_then(|p| p.created_at)).or(Some(now)),
            updated_at: if changed { Some(now) } else { prev.and_then(|p| p.updated_at) },
            sort_order,
        });
    }
    (normalized, any_changed)
}

#[tauri::command]
async fn get_journal_month(
    app: tauri::AppHandle,
    year: i32,
    month: u32,
) -> Result<JournalMonth, String> {
    if !(1..=12).contains(&month) {
        return Err("月份应在 1 到 12 之间".to_string());
    }

    let vault_dir = vault_root(&app)?;
    let month_dir = vault_dir
        .join("01-Daily")
        .join(format!("{year:04}"))
        .join(format!("{month:02}"));

    fs::create_dir_all(&month_dir).map_err(|err| format!("创建日记目录失败：{err}"))?;

    let daily_files = collect_daily_files(&vault_dir)?;
    let total_entries = daily_files.len();
    let next_day_index = next_day_index(&daily_files);
    let day_indices = assigned_day_indices(&daily_files);
    let entries = daily_files
        .iter()
        .filter(|file| file.path.starts_with(&month_dir))
        .map(|file| {
            let day_index = day_indices
                .get(&file.date)
                .copied()
                .unwrap_or(next_day_index);
            JournalEntry {
                date: file.date.clone(),
                path: file.path.display().to_string(),
                title: title_from_content(&file.content, &file.date, day_index),
                day_index,
                updated_at: modified_seconds(&file.path),
            }
        })
        .collect::<Vec<_>>();

    Ok(JournalMonth {
        vault_dir: vault_dir.display().to_string(),
        entries,
        total_entries,
        next_day_index,
    })
}

#[tauri::command]
async fn open_or_create_journal(
    app: tauri::AppHandle,
    date: String,
) -> Result<JournalFile, String> {
    let path = daily_path(&app, &date)?;
    let created = !path.exists();
    let vault_dir = vault_root(&app)?;

    if created {
        let day_index = next_day_index(&collect_daily_files(&vault_dir)?);
        let parent = path
            .parent()
            .ok_or_else(|| "无法定位日记文件夹".to_string())?;
        fs::create_dir_all(parent).map_err(|err| format!("创建日记文件夹失败：{err}"))?;
        write_text_file_atomic(&path, &default_template(&date, day_index), "创建日记")?;
    }

    let content = fs::read_to_string(&path).map_err(|err| format!("读取日记失败：{err}"))?;
    let daily_files = collect_daily_files(&vault_dir)?;
    let day_index = inferred_day_index(&daily_files, &date);

    Ok(JournalFile {
        date,
        path: path.display().to_string(),
        content,
        day_index,
        created,
    })
}

#[tauri::command]
async fn read_journal(app: tauri::AppHandle, date: String) -> Result<Option<JournalFile>, String> {
    let path = daily_path(&app, &date)?;
    if !path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&path).map_err(|err| format!("读取日记失败：{err}"))?;
    let vault_dir = vault_root(&app)?;
    let daily_files = collect_daily_files(&vault_dir)?;
    let day_index = inferred_day_index(&daily_files, &date);

    Ok(Some(JournalFile {
        date,
        path: path.display().to_string(),
        content,
        day_index,
        created: false,
    }))
}

#[tauri::command]
async fn save_journal(
    app: tauri::AppHandle,
    date: String,
    content: String,
) -> Result<JournalFile, String> {
    let path = daily_path(&app, &date)?;
    let parent = path
        .parent()
        .ok_or_else(|| "无法定位日记文件夹".to_string())?;
    fs::create_dir_all(parent).map_err(|err| format!("创建日记文件夹失败：{err}"))?;
    write_text_file_atomic(&path, &content, "保存日记")?;
    let vault_dir = vault_root(&app)?;
    let daily_files = collect_daily_files(&vault_dir)?;
    let day_index = inferred_day_index(&daily_files, &date);

    Ok(JournalFile {
        date,
        path: path.display().to_string(),
        content,
        day_index,
        created: false,
    })
}

#[tauri::command]
async fn delete_journal(app: tauri::AppHandle, date: String) -> Result<(), String> {
    parse_date(&date)?;

    let path = daily_path(&app, &date)?;
    if path.exists() {
        fs::remove_file(&path).map_err(|err| format!("删除日记失败：{err}"))?;
    }

    let (frogs_path, habits_path, _, _) = database_paths(&app)?;

    let mut frogs_db = read_frog_database(&frogs_path)?;
    if frogs_db.days.iter().any(|day| day.date == date) {
        frogs_db.days.retain(|day| day.date != date);
        write_frog_database(&frogs_path, &frogs_db)?;
    }

    let mut habits_db = read_habit_database(&habits_path)?;
    if habits_db.days.iter().any(|day| day.date == date) {
        habits_db.days.retain(|day| day.date != date);
        write_habit_database(&habits_path, &habits_db)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("lifeos-{name}-{}", write_nonce()));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn csv_round_trips_commas_quotes_and_newlines() {
        let dir = temp_dir("csv-round-trip");
        let path = dir.join("sample.csv");
        write_csv(
            &path,
            &["name", "note"],
            vec![vec![
                "三只青蛙, 第一只".to_string(),
                "跨行\n备注和\"引号\"".to_string(),
            ]],
        )
        .expect("write csv");

        let rows = read_csv(&path, &["name", "note"]).expect("read csv");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get("name").unwrap(), "三只青蛙, 第一只");
        assert_eq!(rows[0].get("note").unwrap(), "跨行\n备注和\"引号\"");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn habit_database_stores_only_checked_rows() {
        let dir = temp_dir("habit-sparse");
        let path = dir.join("habits.csv");
        let database = HabitDatabase {
            schema_version: 1,
            definitions: vec![
                HabitDefinition {
                    id: "habit-a".to_string(),
                    label: "喝水".to_string(),
                    created_at: Some(100),
                },
                HabitDefinition {
                    id: "habit-b".to_string(),
                    label: "健身".to_string(),
                    created_at: Some(100),
                },
            ],
            days: vec![HabitDay {
                date: "2026-08-04".to_string(),
                checks: HashMap::from([
                    ("habit-a".to_string(), true),
                    ("habit-b".to_string(), false),
                ]),
                updated_at: Some(200),
            }],
        };
        write_habit_database(&path, &database).expect("write habits");

        let raw = fs::read_to_string(&path).expect("read raw");
        let data_rows: Vec<&str> = raw
            .lines()
            .skip(1)
            .filter(|line| !line.trim().is_empty())
            .collect();
        // 2 条定义行 + 当天仅 1 条打卡行（未勾选的习惯不入库）
        assert_eq!(data_rows.len(), 3);
        assert!(data_rows
            .iter()
            .any(|row| row.starts_with("2026-08-04,habit-a,") && row.contains(",Yes,")));
        assert!(!data_rows.iter().any(|row| row.starts_with("2026-08-04,habit-b,")));

        let loaded = read_habit_database(&path).expect("read habits");
        let day = loaded
            .days
            .iter()
            .find(|day| day.date == "2026-08-04")
            .expect("day exists");
        assert_eq!(day.checks.get("habit-a"), Some(&true));
        assert_eq!(day.checks.get("habit-b"), None);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn atomic_write_replaces_file() {
        let dir = temp_dir("atomic-write");
        let path = dir.join("2026-06-08.md");

        write_text_file_atomic(&path, "first", "测试写入").expect("first write");
        write_text_file_atomic(&path, "second", "测试写入").expect("second write");

        assert_eq!(fs::read_to_string(&path).unwrap(), "second");

        let temp_files = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
            .count();
        assert_eq!(temp_files, 0);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn app_settings_round_trips_vault_bookmark() {
        let settings = AppSettings {
            vault_dir: Some("/tmp/demo-vault".to_string()),
            vault_dir_bookmark: Some("Ym9va21hcms=".to_string()),
            ..Default::default()
        };
        let raw = serde_json::to_string(&settings).expect("serialize settings");
        let parsed: AppSettings = serde_json::from_str(&raw).expect("deserialize settings");
        assert_eq!(parsed.vault_dir_bookmark.as_deref(), Some("Ym9va21hcms="));

        let legacy: AppSettings = serde_json::from_str(r#"{"vault_dir":"/tmp/demo"}"#)
            .expect("legacy settings without bookmark");
        assert!(legacy.vault_dir_bookmark.is_none());
    }

    #[test]
    fn cargo_test_is_not_mas_distribution() {
        assert!(!is_mas_distribution());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mas_vault_bookmark_round_trip() {
        let dir = temp_dir("mas-bookmark");
        let bookmark = mas_create_vault_bookmark(&dir).expect("create bookmark");
        let (resolved, _stale) = mas_resolve_vault_bookmark(&bookmark).expect("resolve bookmark");
        assert_eq!(
            fs::canonicalize(&resolved).expect("canonical resolved"),
            fs::canonicalize(&dir).expect("canonical original")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mas_vault_bookmark_rejects_invalid_base64() {
        assert!(mas_resolve_vault_bookmark("not base64 !!!").is_err());
    }

    #[test]
    fn configured_vault_path_requires_absolute_path() {
        assert!(configured_vault_path("LifeOS-Vault").is_err());
        assert!(configured_vault_path("   ").unwrap().is_none());

        let dir = temp_dir("vault-path");
        let parsed = configured_vault_path(&dir.display().to_string())
            .expect("parse path")
            .expect("path value");
        assert_eq!(parsed, dir);

        let _ = fs::remove_dir_all(parsed);
    }

    #[test]
    fn configured_app_icon_source_accepts_supported_absolute_file() {
        assert!(configured_app_icon_source("icon.png").is_err());
        assert!(configured_app_icon_source("   ").unwrap().is_none());

        let dir = temp_dir("app-icon-source");
        let png = dir.join("icon.PNG");
        let txt = dir.join("icon.txt");
        fs::write(&png, b"not-a-real-png").expect("write png source");
        fs::write(&txt, b"not an icon").expect("write txt source");

        let parsed = configured_app_icon_source(&png.display().to_string())
            .expect("parse icon source")
            .expect("icon source value");
        assert_eq!(parsed, png);
        assert!(configured_app_icon_source(&txt.display().to_string()).is_err());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn frog_backlog_updates_original_date_and_slot() {
        let mut days = vec![FrogDay {
            date: "2026-06-01".to_string(),
            items: normalize_frog_items(vec![FrogItem {
                slot: 2,
                text: "整理开源清单".to_string(),
                done: false,
                note: String::new(),
                created_at: None,
            }]),
            updated_at: Some(1),
        }];

        apply_frog_backlog(
            &mut days,
            vec![FrogBacklogItem {
                date: "2026-06-01".to_string(),
                slot: 2,
                text: "整理开源清单".to_string(),
                done: true,
                updated_at: Some(1),
                note: String::new(),
                created_at: None,
            }],
            2,
        )
        .expect("apply backlog");

        let day = days.iter().find(|day| day.date == "2026-06-01").unwrap();
        let frog = day.items.iter().find(|item| item.slot == 2).unwrap();
        assert!(frog.done);
        assert!(collect_frog_backlog(&days).is_empty());
    }

    #[test]
    fn markdown_frontmatter_drives_day_index_and_title() {
        let content = r#"---
type: daily
date: 2026-06-08
day_index: 42
---

# 第 42 天

## 三只青蛙
"#;

        assert_eq!(day_index_from_content(content), Some(42));
        assert_eq!(title_from_content(content, "2026-06-08", 42), "第 42 天");
        assert_eq!(
            title_from_content("# 2026-06-08 晨间日记\n", "2026-06-08", 42),
            "第 42 天"
        );
    }

    #[test]
    fn week_key_snaps_to_monday() {
        assert_eq!(week_key("2026-10-26").unwrap(), "2026-10-26");
        assert_eq!(week_key("2026-10-27").unwrap(), "2026-10-26");
        assert_eq!(week_key("2026-11-01").unwrap(), "2026-10-26");
        assert_eq!(week_key("2027-01-01").unwrap(), "2026-12-28");
        assert!(week_key("2026-13-01").is_err());
    }

    #[test]
    fn plan_item_scope_validation() {
        assert!(validate_plan_item_scope("inbox", "").is_ok());
        assert!(validate_plan_item_scope("inbox", "2026-10").is_err());
        assert!(validate_plan_item_scope("week", "2026-10-26").is_ok());
        assert!(validate_plan_item_scope("week", "2026-10-27").is_err());
        assert!(validate_plan_item_scope("month", "2026-10").is_ok());
        assert!(validate_plan_item_scope("month", "2026-10-26").is_err());
        assert!(validate_plan_item_scope("year", "2026").is_ok());
        assert!(validate_plan_item_scope("quarter", "2026-Q4").is_err());
    }

    #[test]
    fn plan_item_database_round_trip() {
        let dir = temp_dir("plan-items-rt");
        let path = dir.join("items.csv");
        let db = PlanItemDatabase {
            schema_version: 1,
            items: vec![
                PlanItem {
                    id: "a".into(), text: "周事".into(), done: false, note: "".into(),
                    scope: "week".into(), period: "2026-10-26".into(), parent_id: "m1".into(),
                    created_at: Some(10), updated_at: Some(20), sort_order: 0,
                },
                PlanItem {
                    id: "b".into(), text: "收集箱".into(), done: true, note: "备注, 带逗号".into(),
                    scope: "inbox".into(), period: "".into(), parent_id: "".into(),
                    created_at: Some(1), updated_at: Some(2), sort_order: 0,
                },
            ],
        };
        write_plan_item_database(&path, &db).unwrap();
        let read = read_plan_item_database(&path).unwrap();
        assert_eq!(read.items.len(), 2);
        let a = read.items.iter().find(|i| i.id == "a").unwrap();
        assert_eq!(a.scope, "week");
        assert_eq!(a.period, "2026-10-26");
        assert_eq!(a.parent_id, "m1");
        assert_eq!(a.updated_at, Some(20));
        let b = read.items.iter().find(|i| i.id == "b").unwrap();
        assert_eq!(b.note, "备注, 带逗号");
        assert!(b.done);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn plan_item_sort_order_round_trip_and_legacy_default() {
        let dir = temp_dir("plan-item-sort-order");
        let path = dir.join("items.csv");
        write_csv(
            &path,
            &["item_id", "text", "done", "note", "scope", "period", "parent_id", "created_at", "updated_at"],
            vec![vec!["m1".into(), "月事项".into(), "No".into(), "".into(), "month".into(), "2026-10".into(), "".into(), "1".into(), "1".into()]],
        ).unwrap();
        let legacy = read_plan_item_database(&path).unwrap();
        assert_eq!(legacy.items[0].sort_order, 0);

        let mut database = legacy;
        database.items[0].sort_order = 7;
        write_plan_item_database(&path, &database).unwrap();
        assert_eq!(read_plan_item_database(&path).unwrap().items[0].sort_order, 7);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn upsert_sort_order_assigns_new_item_and_tracks_reorder() {
        let mut items = vec![sample_item("a", "month", "2026-10", false)];
        items[0].sort_order = 4;
        let mut incoming = sample_item("b", "month", "2026-10", false);
        incoming.sort_order = 0;
        assert!(upsert_plan_items(&mut items, vec![incoming], 10).unwrap());
        assert_eq!(items.iter().find(|item| item.id == "b").unwrap().sort_order, 5);

        let mut reordered = sample_item("a", "month", "2026-10", false);
        reordered.sort_order = 9;
        assert!(upsert_plan_items(&mut items, vec![reordered], 20).unwrap());
        let a = items.iter().find(|item| item.id == "a").unwrap();
        assert_eq!(a.sort_order, 9);
        assert_eq!(a.updated_at, Some(20));
    }

    #[test]
    fn annual_goal_sort_order_defaults_and_round_trips() {
        let dir = temp_dir("annual-goal-sort-order");
        let path = dir.join("annual-goals.csv");
        write_csv(
            &path,
            &["year", "item_id", "text", "done", "created_at", "updated_at"],
            vec![vec!["2026".into(), "y1".into(), "旧目标".into(), "No".into(), "1".into(), "1".into()]],
        ).unwrap();
        let database = read_annual_goal_database(&path).unwrap();
        assert_eq!(database.years[0].items[0].sort_order, 0);

        let (items, changed) = normalize_annual_goal_items(
            "2026",
            vec![AnnualGoalItem {
                id: "y2".into(), text: "新目标".into(), done: false,
                created_at: Some(2), updated_at: Some(2), sort_order: 0,
            }],
            10,
            database.years.first(),
        );
        assert!(changed);
        assert_eq!(items[0].sort_order, 1);
    }

    #[test]
    fn annual_goal_reorder_updates_timestamp() {
        let existing = AnnualGoalRecord {
            year: "2026".into(),
            items: vec![AnnualGoalItem {
                id: "y1".into(), text: "年度目标".into(), done: false,
                created_at: Some(1), updated_at: Some(1), sort_order: 1,
            }],
            updated_at: Some(1),
        };
        let (items, changed) = normalize_annual_goal_items(
            "2026",
            vec![AnnualGoalItem {
                id: "y1".into(), text: "年度目标".into(), done: false,
                created_at: Some(1), updated_at: Some(1), sort_order: 3,
            }],
            10,
            Some(&existing),
        );
        assert!(changed);
        assert_eq!(items[0].updated_at, Some(10));
    }

    #[test]
    fn plan_item_database_migrates_legacy_monthly() {
        let dir = temp_dir("plan-items-migrate");
        let legacy = dir.join("monthly-important.csv");
        write_csv(
            &legacy,
            &["month", "item_id", "text", "done", "note", "created_at", "updated_at"],
            vec![
                vec!["2026-09".into(), "m-1".into(), "九月事".into(), "false".into(), "".into(), "100".into(), "200".into()],
                vec!["2026-10".into(), "m-2".into(), "十月事".into(), "true".into(), "n".into(), "300".into(), "400".into()],
                vec!["2026-10".into(), "m-3".into(), "".into(), "false".into(), "".into(), "".into(), "".into()],
            ],
        ).unwrap();
        let items_path = dir.join("items.csv");
        let db = read_plan_item_database(&items_path).unwrap();
        assert_eq!(db.items.len(), 2);
        assert!(db.items.iter().all(|i| i.scope == "month"));
        let m1 = db.items.iter().find(|i| i.id == "m-1").unwrap();
        assert_eq!(m1.period, "2026-09");
        assert_eq!(m1.created_at, Some(100));
        assert!(items_path.exists());
        assert!(legacy.exists(), "老文件应原地保留");
        let again = read_plan_item_database(&items_path).unwrap();
        assert_eq!(again.items.len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    fn sample_item(id: &str, scope: &str, period: &str, done: bool) -> PlanItem {
        PlanItem {
            id: id.into(), text: format!("事项 {id}"), done, note: String::new(),
            scope: scope.into(), period: period.into(), parent_id: String::new(),
            created_at: Some(1), updated_at: Some(1), sort_order: 0,
        }
    }

    #[test]
    fn upsert_only_touches_changed_items() {
        let mut items = vec![
            sample_item("a", "month", "2026-10", false),
            sample_item("b", "month", "2026-10", false),
        ];
        let mut incoming = sample_item("a", "month", "2026-10", true);
        incoming.created_at = None;
        let changed = upsert_plan_items(&mut items, vec![incoming], 999).unwrap();
        assert!(changed);
        let a = items.iter().find(|i| i.id == "a").unwrap();
        assert!(a.done);
        assert_eq!(a.updated_at, Some(999));
        assert_eq!(a.created_at, Some(1), "created_at 保留原值");
        let b = items.iter().find(|i| i.id == "b").unwrap();
        assert_eq!(b.updated_at, Some(1), "未传入的不动");
    }

    #[test]
    fn upsert_with_empty_payload_deletes_nothing() {
        let mut items = vec![sample_item("a", "week", "2026-10-26", false)];
        let changed = upsert_plan_items(&mut items, vec![], 5).unwrap();
        assert!(!changed);
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn upsert_adds_new_and_rejects_bad_period() {
        let mut items = vec![];
        let changed = upsert_plan_items(&mut items, vec![sample_item("n", "week", "2026-10-26", false)], 7).unwrap();
        assert!(changed);
        assert_eq!(items[0].created_at, Some(1));
        assert_eq!(items[0].updated_at, Some(7));
        assert!(upsert_plan_items(&mut items, vec![sample_item("x", "week", "2026-10-27", false)], 8).is_err());
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn select_journal_plan_items_filters_by_current_week_and_month() {
        let items = vec![
            sample_item("w1", "week", "2026-10-26", false),
            sample_item("w0", "week", "2026-10-19", false),
            sample_item("m1", "month", "2026-10", true),
            sample_item("m0", "month", "2026-09", false),
            sample_item("i", "inbox", "", false),
        ];
        let picked = select_journal_plan_items(&items, "2026-10-26", "2026-10");
        let ids: Vec<&str> = picked.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "w1"]);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 已有实例运行时，聚焦到现有窗口
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .manage(sync::SyncState::new())
        .setup(|app| {
            app.handle().plugin(
                tauri_plugin_log::Builder::default()
                    .level(log::LevelFilter::Info)
                    .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                    .build(),
            )?;
            let _ = ICON_STAMP;
            // MAS：用户文档不得存入沙盒容器，先尝试恢复用户选择的 Vault 目录
            #[cfg(target_os = "macos")]
            let mas_vault_ready = if is_mas_distribution() {
                restore_mas_vault(app.handle())
            } else {
                true
            };
            #[cfg(not(target_os = "macos"))]
            let mas_vault_ready = true;
            if let Some(window) = app.get_webview_window("main") {
                // macOS: 启用原生标题栏（红绿灯按钮）
                #[cfg(target_os = "macos")]
                {
                    let _ = window.set_decorations(true);
                }
                if let Err(err) = window.set_icon(APP_ICON) {
                    log::warn!("failed to set main window icon: {err}");
                }

                let _ = window.show();
            }

            // macOS: 设置中文菜单栏
            #[cfg(target_os = "macos")]
            {
                if let Ok((menu, fullscreen_item)) = build_macos_menu(app.handle()) {
                    let _ = app.handle().set_menu(menu);

                    // 监听窗口大小变化事件，同步更新全屏菜单项文本
                    // 覆盖通过菜单点击和 macOS 绿色按钮两种入口
                    let app_for_fs = app.handle().clone();
                    let fs_item = fullscreen_item.clone();
                    if let Some(window) = app.get_webview_window("main") {
                        window.on_window_event(move |event| {
                            if let tauri::WindowEvent::Resized(_) = event {
                                if let Some(w) = app_for_fs.get_webview_window("main") {
                                    let is_fs = w.is_fullscreen().unwrap_or(false);
                                    let _ = fs_item.set_text(
                                        if is_fs { "退出全屏幕" } else { "进入全屏幕" }
                                    );
                                }
                            }
                        });
                    }
                }
                let handle = app.handle().clone();
                app.handle().on_menu_event(move |app, event| {
                    match event.id.as_ref() {
                        "about" => {
                            let version = env!("CARGO_PKG_VERSION");
                            app.dialog()
                                .message(format!("版本 {}\n\n一款本地优先的晨间日记与人生管理工具。\n\n基于 Tauri 构建，数据存储在你的设备上。", version))
                                .title("关于时光手帐")
                                .show(|_| {});
                        }
                        "hide" => { let _ = app.hide(); }
                        "quit" => { std::process::exit(0); }
                        "hide_others" => {
                            #[cfg(target_os = "macos")]
                            { use std::process::Command; let _ = Command::new("osascript").args(["-e", "tell application \"System Events\" to set visible of every process whose frontmost is false to false"]).output(); }
                        }
                        "show_all" => {
                            #[cfg(target_os = "macos")]
                            { use std::process::Command; let _ = Command::new("osascript").args(["-e", "tell application \"System Events\" to set visible of every process to true"]).output(); }
                        }
                        "close_window" | "close_window_2" => {
                            if let Some(w) = app.get_webview_window("main") { let _ = w.close(); }
                        }
                        "minimize" => {
                            if let Some(w) = app.get_webview_window("main") { let _ = w.minimize(); }
                        }
                        "fullscreen" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.set_fullscreen(!w.is_fullscreen().unwrap_or(false));
                            }
                        }
                        "reload" => {
                            if let Some(w) = app.get_webview_window("main") { let _ = w.eval("location.reload()"); }
                        }
                        "new_journal" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.eval("window.dispatchEvent(new CustomEvent('lifeos:new-journal'))");
                            }
                        }
                        _ => {}
                    }
                });
                let _ = handle;
            }

            // 自动恢复同步服务：如果之前配置过 Syncthing，应用启动时自动拉起
            // MAS 首次启动需先选择 Vault 目录，选择完成后再恢复同步
            if mas_vault_ready {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    sync::auto_start_if_configured(&handle);
                });
            } else {
                #[cfg(target_os = "macos")]
                mas_pick_and_save_vault(app.handle());
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_distribution,
            get_vault_settings,
            pick_vault_dir,
            pick_app_icon_source,
            set_vault_dir,
            reset_vault_dir,
            set_app_icon_source,
            reset_app_icon_source,
            pick_journal_images_dir,
            set_journal_images_dir,
            reset_journal_images_dir,
            pick_wallpaper_dir,
            pick_wallpaper_image,
            set_wallpaper_dir,
            reset_wallpaper_dir,
            list_wallpaper_images,
            pick_journal_image,
            save_journal_image_bytes,
            set_visual_template,
            add_visual_template,
            get_database_manager,
            save_frog_database,
            save_habit_database,
            save_plan_item_database,
            save_annual_goal_database,
            get_anchor_copy,
            save_anchor_copy,
            get_journal_databases,
            save_journal_databases,
            get_journal_month,
            open_or_create_journal,
            read_journal,
            save_journal,
            delete_journal,
            sync::get_sync_status,
            sync::start_sync,
            sync::stop_sync,
            sync::add_sync_device,
            sync::remove_sync_device,
            sync::get_sync_events,
            sync::get_sync_account,
            sync::save_login_credentials,
            sync::connect_to_server,
            sync::disconnect_server
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                sync::cleanup(app_handle);
            }
        });
}
