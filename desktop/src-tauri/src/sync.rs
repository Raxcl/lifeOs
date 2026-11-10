//! Syncthing sidecar 管理模块
//!
//! 负责 Syncthing 进程的启动 / 停止，以及通过 REST API 完成
//! 设备配对、文件夹共享、同步状态查询等操作。

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use tauri::Manager;
use tauri_plugin_shell::process::CommandChild;
use tauri_plugin_shell::ShellExt;

/// 默认 folder ID（手动配对模式 / 向后兼容）
const DEFAULT_FOLDER_ID: &str = "lifeos-vault";
const GUI_PORT: u16 = 22520;
const STARTUP_WAIT_MS: u64 = 600;
const API_RETRY_COUNT: u32 = 25;
const API_RETRY_INTERVAL_MS: u64 = 400;
/// 放在 Vault 根目录的同步标记文件，会随 Syncthing 同步到所有设备。
/// 新设备只要 Vault 里有此文件就知道应该自动启动同步。
const SYNC_MARKER_FILE: &str = ".lifeos-sync";
/// Syncthing 进程 spawn 后写入的 PID 文件（位于 syncthing 配置目录）。
/// MAS 沙盒环境下无法用 pkill 按名字杀进程，依赖它精准终止孤儿进程。
const PID_FILE_NAME: &str = "syncthing.pid";

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

pub struct SyncState {
    inner: Mutex<Option<RunningSyncthing>>,
}

struct RunningSyncthing {
    /// 由本应用启动的进程为 Some；接管外部已有实例时为 None。
    child: Option<CommandChild>,
    /// PID 文件路径：无 child 句柄（接管场景）或进程崩溃残留时用于终止进程。
    pid_file: PathBuf,
    port: u16,
    api_key: String,
    device_id: String,
    /// 当前使用的 Syncthing 文件夹 ID（服务器模式为动态值，手动模式为 DEFAULT_FOLDER_ID）
    folder_id: String,
}

impl SyncState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }
}

/// 应用退出时调用，终止 Syncthing 子进程。
pub fn cleanup(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<SyncState>() {
        if let Ok(mut guard) = state.inner.lock() {
            if let Some(running) = guard.take() {
                if let Some(child) = running.child {
                    let _ = child.kill();
                }
            }
        }
    }
}

/// 应用启动时调用：如果之前配置过 Syncthing，自动拉起同步服务。
///
/// 判断逻辑（满足任一即自动启动）：
/// 1. 本机 app_config_dir/syncthing/config.xml 存在（本机曾开启过同步）
/// 2. Vault 根目录存在 `.lifeos-sync` 标记文件（其他设备已开启同步并同步过来）
pub fn auto_start_if_configured(app: &tauri::AppHandle) {
    // 等待应用初始化完成
    thread::sleep(Duration::from_secs(2));

    let state = match app.try_state::<SyncState>() {
        Some(s) => s,
        None => return,
    };

    // 解析 Vault 路径（复用主工程的设置）
    // 如果 settings.json 不存在或未配置 vault_dir，回退到默认数据目录
    let vault_path = resolve_vault_path(app);
    let vault_path = match vault_path {
        Some(p) => p,
        None => return,
    };

    // 判断是否应该自动启动同步
    let config_dir = match app.path().app_config_dir() {
        Ok(dir) => dir.join("syncthing"),
        Err(_) => return,
    };
    let has_local_config = config_dir.join("config.xml").exists();
    let has_sync_marker = vault_path.join(SYNC_MARKER_FILE).exists();

    // 自愈逻辑：无有效服务器账号时，清理所有残留文件和进程，防止同步服务误启动
    if read_sync_account(app).is_none() {
        if has_local_config || has_sync_marker {
            log::info!("无有效同步账号，清理残留的同步配置和进程");
            // 先终止可能残留的 Syncthing 进程
            kill_orphan_syncthing(&config_dir);
        }
        let _ = fs::remove_file(config_dir.join("config.xml"));
        let _ = fs::remove_file(config_dir.join("syncthing.lock"));
        let _ = fs::remove_file(vault_path.join(SYNC_MARKER_FILE));
        return;
    }

    if !has_local_config && !has_sync_marker {
        // 有账号但无配置文件和标记，可能是首次登录，等待用户手动启动
        return;
    }

    let folder_id = resolve_sync_folder_id(app);
    if let Err(e) = start_syncthing(app, &state, &vault_path, &folder_id) {
        log::warn!("自动恢复同步服务失败：{e}");
    } else {
        log::info!("同步服务已自动恢复");
    }
}

/// 解析 Vault 路径：优先 settings.json 中的配置，回退到默认数据目录。
fn resolve_vault_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    // 1. 环境变量覆盖
    if let Ok(value) = std::env::var("LIFEOS_VAULT_DIR") {
        let value = value.trim().to_string();
        if !value.is_empty() {
            return Some(std::path::PathBuf::from(value));
        }
    }
    // 2. settings.json 配置
    if let Ok(dir) = app.path().app_config_dir() {
        let settings_file = dir.join("settings.json");
        if let Some(v) = fs::read_to_string(&settings_file)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|json| json.get("vault_dir").and_then(|v| v.as_str()).map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
        {
            return Some(std::path::PathBuf::from(v));
        }
    }
    // 3. 默认路径
    app.path().app_data_dir().ok().map(|d| d.join("LifeOS-Vault"))
}

// ---------------------------------------------------------------------------
// 进程清理工具
// ---------------------------------------------------------------------------

/// 定位 macOS App Store 构建中位于 Contents/Helpers 的 Syncthing 可执行文件。
///
/// App Store 校验不允许 Contents/MacOS 中出现主程序之外的可执行文件，
/// scripts/build-appstore.sh 会把 sidecar 移到 Contents/Helpers/syncthing 并重签。
/// 普通构建（DMG/开发环境）没有该文件，返回 None 走 Tauri 的 sidecar 机制。
#[cfg(target_os = "macos")]
fn macos_helpers_syncthing() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.parent()?.join("Helpers").join("syncthing");
    candidate.is_file().then_some(candidate)
}

#[cfg(not(target_os = "macos"))]
fn macos_helpers_syncthing() -> Option<PathBuf> {
    None
}

/// 当前是否运行在 macOS App Sandbox 中（MAS 构建）。
/// 沙盒应用由 launchd 启动时会注入 APP_SANDBOX_CONTAINER_ID 环境变量。
#[cfg(target_os = "macos")]
fn running_in_app_sandbox() -> bool {
    std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
}

#[cfg(not(target_os = "macos"))]
fn running_in_app_sandbox() -> bool {
    false
}

/// 按 PID 文件终止 Syncthing 进程，返回是否实际发出了终止信号。
///
/// PID 存在被系统复用的理论风险，但 Syncthing 每次启动都会重写 PID 文件，
/// 误杀窗口极小，可以接受。
fn kill_syncthing_by_pidfile(pid_file: &Path) -> bool {
    let pid = match fs::read_to_string(pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        Some(pid) if pid > 0 => pid,
        _ => return false,
    };
    let killed = kill_pid(pid);
    let _ = fs::remove_file(pid_file);
    killed
}

/// 清理孤儿 Syncthing 进程（异常退出后的残留等场景）。
///
/// 优先按 PID 文件精准终止；PID 文件缺失且不在 App Sandbox 中时，回退到
/// 按名字清理（兼容未记录 PID 文件的旧版本留下的孤儿进程）。
/// MAS 沙盒内无法向沙盒外进程发信号，按名字清理不可用，直接跳过。
fn kill_orphan_syncthing(config_dir: &Path) {
    if kill_syncthing_by_pidfile(&config_dir.join(PID_FILE_NAME)) {
        return;
    }
    if running_in_app_sandbox() {
        log::info!("App Sandbox 环境内，跳过按名字清理 Syncthing 进程");
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::process::Command;
        let _ = Command::new("taskkill")
            .args(["/F", "/IM", "syncthing.exe"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("pkill")
            .args(["-f", "syncthing"])
            .status();
    }
}

/// 向指定 PID 发送终止信号（先用 kill(pid, 0) 探测进程是否存活）。
#[cfg(unix)]
fn kill_pid(pid: i32) -> bool {
    unsafe {
        if libc::kill(pid, 0) != 0 {
            return false;
        }
        log::info!("终止残留 Syncthing 进程 pid={pid}");
        libc::kill(pid, libc::SIGKILL) == 0
    }
}

#[cfg(windows)]
fn kill_pid(pid: i32) -> bool {
    use std::process::Command;
    log::info!("终止残留 Syncthing 进程 pid={pid}");
    Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Serialization types（返回给前端）
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct SyncStatus {
    pub running: bool,
    pub device_id: String,
    pub devices: Vec<SyncDevice>,
    pub folder_ok: bool,
    /// idle / scanning / syncing / error
    pub folder_state: String,
    /// 待同步文件数
    pub need_files: u64,
    /// 待同步字节数
    pub need_bytes: u64,
    /// 已同步文件数
    pub in_sync_files: u64,
}

#[derive(Serialize, Clone)]
pub struct SyncDevice {
    pub id: String,
    pub name: String,
    pub connected: bool,
    /// 同步完成度 0-100
    pub completion: f64,
    /// 入站速率 bytes/s
    pub in_bps: f64,
    /// 出站速率 bytes/s
    pub out_bps: f64,
}

// ---------------------------------------------------------------------------
// REST helpers（ureq → localhost Syncthing API）
// ---------------------------------------------------------------------------

fn api_base(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn api_get(port: u16, key: &str, path: &str) -> Result<serde_json::Value, String> {
    let resp = ureq::get(&format!("{}{path}", api_base(port)))
        .set("X-API-Key", key)
        .timeout(Duration::from_secs(5))
        .call()
        .map_err(|e| format!("请求 Syncthing API 失败：{e}"))?;
    let text = resp
        .into_string()
        .map_err(|e| format!("读取 Syncthing 响应失败：{e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("解析 Syncthing 响应失败：{e}"))
}

fn api_put(port: u16, key: &str, path: &str, body: &serde_json::Value) -> Result<(), String> {
    let json = serde_json::to_string(body).map_err(|e| format!("序列化请求失败：{e}"))?;
    ureq::put(&format!("{}{path}", api_base(port)))
        .set("X-API-Key", key)
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(10))
        .send_string(&json)
        .map_err(|e| format!("Syncthing API 请求失败：{e}"))?;
    Ok(())
}

fn api_post(port: u16, key: &str, path: &str, body: &serde_json::Value) -> Result<(), String> {
    let json = serde_json::to_string(body).map_err(|e| format!("序列化请求失败：{e}"))?;
    ureq::post(&format!("{}{path}", api_base(port)))
        .set("X-API-Key", key)
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(10))
        .send_string(&json)
        .map_err(|e| format!("Syncthing API 请求失败：{e}"))?;
    Ok(())
}

fn api_delete(port: u16, key: &str, path: &str) -> Result<(), String> {
    ureq::delete(&format!("{}{path}", api_base(port)))
        .set("X-API-Key", key)
        .timeout(Duration::from_secs(10))
        .call()
        .map_err(|e| format!("Syncthing API 请求失败：{e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 进程生命周期
// ---------------------------------------------------------------------------

/// 启动 Syncthing sidecar 并等待 REST API 就绪。
pub fn start_syncthing(
    app: &tauri::AppHandle,
    state: &SyncState,
    vault_path: &Path,
    folder_id: &str,
) -> Result<String, String> {
    let mut guard = state
        .inner
        .lock()
        .map_err(|_| "同步状态锁异常".to_string())?;
    if guard.is_some() {
        return Ok("Syncthing 已在运行中".to_string());
    }

    // 1. 准备独立的 Syncthing 配置目录
    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("无法定位配置目录：{e}"))?
        .join("syncthing");
    fs::create_dir_all(&config_dir)
        .map_err(|e| format!("创建 Syncthing 配置目录失败：{e}"))?;

    let config_xml = config_dir.join("config.xml");
    let port = GUI_PORT;

    // 2. 检测是否已有实例在运行（开发热重载 / 上次未正常关闭）
    if config_xml.exists() {
        if let Ok(xml) = fs::read_to_string(&config_xml) {
            if let Some(existing_key) = extract_xml_tag(&xml, "apikey") {
                if let Ok(resp) = ureq::get(&format!("http://127.0.0.1:{port}/rest/system/status"))
                    .set("X-API-Key", &existing_key)
                    .timeout(Duration::from_millis(800))
                    .call()
                {
                    if let Ok(text) = resp.into_string() {
                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                            if let Some(id) = json.get("myID").and_then(|v| v.as_str()) {
                                // 已有实例正常响应，直接接管
                                configure_vault_folder(port, &existing_key, id, vault_path, folder_id)?;
                                *guard = Some(RunningSyncthing {
                                    child: None,
                                    pid_file: config_dir.join(PID_FILE_NAME),
                                    port,
                                    api_key: existing_key,
                                    device_id: id.to_string(),
                                    folder_id: folder_id.to_string(),
                                });
                                return Ok(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        // 已有实例无响应，删除锁文件以便重新启动
        let _ = fs::remove_file(config_dir.join("syncthing.lock"));
    } else if config_dir.join("syncthing.lock").exists() {
        // config.xml 已被清理但锁文件残留 → 可能有旧的孤儿进程占用端口
        // 终止残留的 Syncthing 进程以便重新启动
        log::info!("检测到残留锁文件，尝试清理孤儿 Syncthing 进程");
        kill_orphan_syncthing(&config_dir);
        thread::sleep(Duration::from_millis(500));
        let _ = fs::remove_file(config_dir.join("syncthing.lock"));
    }

    // 3. 启动 sidecar 进程（固定 GUI 端口）
    let gui_addr = format!("127.0.0.1:{port}");
    let shell = app.shell();
    // MAS 构建时打包脚本会把 sidecar 移到 Contents/Helpers/（App Store 的 bundle
    // 结构要求），优先使用该路径；普通构建/开发环境走 Tauri sidecar 机制（主程序同目录）。
    let command = match macos_helpers_syncthing() {
        Some(path) => shell.command(path),
        None => shell
            .sidecar("syncthing")
            .map_err(|e| {
                format!("未找到 Syncthing 程序，请确认已正确安装：{e}")
            })?,
    };
    let (_rx, child) = command
        .args([
            "--no-browser",
            "--no-upgrade",
            &format!("--gui-address={gui_addr}"),
            "--home",
            config_dir.to_str().unwrap_or("."),
        ])
        .spawn()
        .map_err(|e| format!("启动 Syncthing 失败：{e}"))?;
    // 记录 PID：沙盒环境（MAS）禁止 pkill 按名字清理，孤儿进程依赖此文件精准终止
    let pid_file = config_dir.join(PID_FILE_NAME);
    let _ = fs::write(&pid_file, child.pid().to_string());

    // 4. 等待 config.xml 生成
    thread::sleep(Duration::from_millis(STARTUP_WAIT_MS));
    let mut waited = 0u64;
    while !config_xml.exists() && waited < 8000 {
        thread::sleep(Duration::from_millis(API_RETRY_INTERVAL_MS));
        waited += API_RETRY_INTERVAL_MS;
    }
    if !config_xml.exists() {
        let _ = child.kill();
        return Err("Syncthing 启动超时，未生成配置文件".to_string());
    }

    // 5. 从 config.xml 中提取 API Key
    let xml = fs::read_to_string(&config_xml)
        .map_err(|e| format!("读取 Syncthing 配置失败：{e}"))?;
    let api_key = extract_xml_tag(&xml, "apikey")
        .ok_or_else(|| "无法从配置中读取 API Key".to_string())?;

    // 6. 轮询 REST API 直到就绪
    let mut device_id = String::new();
    for _ in 0..API_RETRY_COUNT {
        if let Ok(resp) = ureq::get(&format!("http://127.0.0.1:{port}/rest/system/status"))
            .set("X-API-Key", &api_key)
            .timeout(Duration::from_millis(500))
            .call()
        {
            if let Ok(text) = resp.into_string() {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(id) = json.get("myID").and_then(|v| v.as_str()) {
                        device_id = id.to_string();
                        break;
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(API_RETRY_INTERVAL_MS));
    }

    if device_id.is_empty() {
        let _ = child.kill();
        return Err("无法连接 Syncthing REST API，请检查端口是否被占用".to_string());
    }

    // 7. 自动配置 Vault 同步文件夹（内部已确保标记文件存在）
    configure_vault_folder(port, &api_key, &device_id, vault_path, folder_id)?;

    // 8. 保存运行状态
    *guard = Some(RunningSyncthing {
        child: Some(child),
        pid_file,
        port,
        api_key,
        device_id: device_id.clone(),
        folder_id: folder_id.to_string(),
    });

    Ok(device_id)
}

/// 停止 Syncthing 进程。
pub fn stop_syncthing(state: &SyncState) -> Result<(), String> {
    let mut guard = state
        .inner
        .lock()
        .map_err(|_| "同步状态锁异常".to_string())?;
    if let Some(running) = guard.take() {
        if let Some(child) = running.child {
            child
                .kill()
                .map_err(|e| format!("停止 Syncthing 失败：{e}"))?;
            let _ = fs::remove_file(&running.pid_file);
        } else {
            // 接管的外部实例没有 child 句柄，通过 PID 文件终止
            kill_syncthing_by_pidfile(&running.pid_file);
        }
    }
    Ok(())
}

/// 日记本路径变更时调用：热更新 Syncthing 同步文件夹指向新路径。
/// 如果 Syncthing 未运行则静默跳过。
pub fn notify_vault_path_changed(state: &SyncState, new_vault_path: &Path) {
    let guard = match state.inner.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let running = match guard.as_ref() {
        Some(r) => r,
        None => return, // 同步未运行，无需处理
    };
    let port = running.port;
    let key = running.api_key.clone();
    let device_id = running.device_id.clone();
    let folder_id = running.folder_id.clone();
    drop(guard);

    if let Err(e) = configure_vault_folder(port, &key, &device_id, new_vault_path, &folder_id) {
        log::warn!("更新同步文件夹路径失败：{e}");
    } else {
        log::info!("同步文件夹路径已更新为：{}", new_vault_path.display());
    }
}

// ---------------------------------------------------------------------------
// Tauri Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_sync_status(_app: tauri::AppHandle, state: tauri::State<SyncState>) -> Result<SyncStatus, String> {
    let guard = state.inner.lock().map_err(|_| "同步状态锁异常".to_string())?;
    let running = match guard.as_ref() {
        Some(r) => r,
        None => {
            return Ok(SyncStatus {
                running: false,
                device_id: String::new(),
                devices: vec![],
                folder_ok: false,
                folder_state: String::new(),
                need_files: 0,
                need_bytes: 0,
                in_sync_files: 0,
            })
        }
    };

    let port = running.port;
    let key = &running.api_key;
    let my_id = running.device_id.clone();
    let folder_id = running.folder_id.clone();

    // 查询已配对设备
    let config = api_get(port, key, "/rest/config")?;
    let devices: Vec<SyncDevice> = config
        .get("devices")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|d| {
                    d.get("deviceID")
                        .and_then(|id| id.as_str())
                        .map(|id| id != my_id)
                        .unwrap_or(false)
                })
                .map(|d| SyncDevice {
                    id: d
                        .get("deviceID")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name: d
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    connected: false,
                    completion: 0.0,
                    in_bps: 0.0,
                    out_bps: 0.0,
                })
                .collect()
        })
        .unwrap_or_default();

    // 查询连接状态与传输速率
    let mut devices = devices;
    if let Ok(conns) = api_get(port, key, "/rest/system/connections") {
        for dev in &mut devices {
            if let Some(conn) = conns.get("connections").and_then(|c| c.get(&dev.id)) {
                dev.connected = conn.get("connected").and_then(|c| c.as_bool()).unwrap_or(false);
                dev.in_bps = conn.get("inBitsPerSecond").and_then(|v| v.as_f64()).unwrap_or(0.0) / 8.0;
                dev.out_bps = conn.get("outBitsPerSecond").and_then(|v| v.as_f64()).unwrap_or(0.0) / 8.0;
            }
            // 查询对该设备的同步完成度
            if dev.connected {
                if let Ok(comp) = api_get(port, key, &format!("/rest/db/completion?folder={folder_id}&device={}", dev.id)) {
                    dev.completion = comp.get("completion").and_then(|v| v.as_f64()).unwrap_or(0.0);
                }
            }
        }
    }

    // 查询文件夹状态
    let (folder_ok, folder_state, need_files, need_bytes, in_sync_files) =
        api_get(port, key, &format!("/rest/db/status?folder={folder_id}"))
            .map(|s| {
                let state = s.get("state").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();
                let ok = state == "idle" || state == "scanning" || state == "syncing";
                (
                    ok,
                    state,
                    s.get("needFiles").and_then(|v| v.as_u64()).unwrap_or(0)
                        + s.get("needDirectories").and_then(|v| v.as_u64()).unwrap_or(0),
                    s.get("needBytes").and_then(|v| v.as_u64()).unwrap_or(0),
                    s.get("inSyncFiles").and_then(|v| v.as_u64()).unwrap_or(0),
                )
            })
            .unwrap_or((false, "unknown".to_string(), 0, 0, 0));

    Ok(SyncStatus {
        running: true,
        device_id: my_id,
        devices,
        folder_ok,
        folder_state,
        need_files,
        need_bytes,
        in_sync_files,
    })
}

#[tauri::command]
pub fn start_sync(
    app: tauri::AppHandle,
    state: tauri::State<SyncState>,
    vault_path: String,
) -> Result<String, String> {
    let path = Path::new(&vault_path);
    // 读取服务器配置的 folder_id，否则用默认值
    let folder_id = resolve_sync_folder_id(&app);
    start_syncthing(&app, &state, path, &folder_id)
}

#[tauri::command]
pub fn stop_sync(state: tauri::State<SyncState>) -> Result<String, String> {
    stop_syncthing(&state)?;
    Ok("已停止同步".to_string())
}

#[tauri::command]
pub fn add_sync_device(
    state: tauri::State<SyncState>,
    device_id: String,
    device_name: Option<String>,
) -> Result<String, String> {
    let device_id = device_id.trim().to_string();
    if device_id.is_empty() {
        return Err("请输入对方设备码".to_string());
    }

    let guard = state.inner.lock().map_err(|_| "同步状态锁异常".to_string())?;
    let running = guard
        .as_ref()
        .ok_or_else(|| "Syncthing 未运行，请先开启同步".to_string())?;
    let port = running.port;
    let key = running.api_key.clone();
    let my_id = running.device_id.clone();
    // 把新设备加入 Vault 文件夹（文件夹级 API）
    let folder_id = running.folder_id.clone();
    drop(guard);

    if device_id == my_id {
        return Err("不能添加自己为本机设备".to_string());
    }

    // 检查设备是否已存在（设备级 API）
    let device_url = format!("/rest/config/devices/{device_id}");
    let check = ureq::get(&format!("{}{device_url}", api_base(port)))
        .set("X-API-Key", &key)
        .timeout(Duration::from_secs(5))
        .call();
    if check.is_ok() {
        return Err("该设备已配对，无需重复添加".to_string());
    }

    // 添加设备（设备级 API，不影响其他配置）
    let name = device_name.unwrap_or_else(|| "新设备".to_string());
    let new_device = serde_json::json!({
        "deviceID": device_id,
        "name": name,
        "addresses": ["dynamic"],
        "compression": "metadata",
        "introducer": false,
        "skipIntroductionRemovals": false,
        "introducedBy": "",
        "paused": false,
        "allowedNetworks": [],
        "autoAcceptFolders": true,
        "maxSendKbps": 0,
        "maxRecvKbps": 0,
        "maxRequestKiB": 0,
        "untrusted": false,
        "remoteGUIPort": 0
    });
    api_post(port, &key, "/rest/config/devices", &new_device)?;

    // 把新设备加入 Vault 文件夹（文件夹级 API）
    let folder_url = format!("/rest/config/folders/{folder_id}");
    if let Ok(folder_resp) = ureq::get(&format!("{}{folder_url}", api_base(port)))
        .set("X-API-Key", &key)
        .timeout(Duration::from_secs(5))
        .call()
    {
        if let Ok(text) = folder_resp.into_string() {
            if let Ok(mut folder) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(devs) = folder.get_mut("devices").and_then(|d| d.as_array_mut()) {
                    let already = devs.iter().any(|d| {
                        d.get("deviceID").and_then(|id| id.as_str()) == Some(device_id.as_str())
                    });
                    if !already {
                        devs.push(serde_json::json!({
                            "deviceID": device_id,
                            "introducedBy": "",
                            "encryptionPassword": ""
                        }));
                    }
                }
                let _ = api_put(port, &key, &folder_url, &folder);
            }
        }
    }

    Ok(format!("已添加设备「{name}」。请在对方设备上也输入本机设备码完成配对，之后数据将自动同步。"))
}

#[tauri::command]
pub fn remove_sync_device(
    state: tauri::State<SyncState>,
    device_id: String,
) -> Result<String, String> {
    let guard = state.inner.lock().map_err(|_| "同步状态锁异常".to_string())?;
    let running = guard
        .as_ref()
        .ok_or_else(|| "Syncthing 未运行".to_string())?;
    let port = running.port;
    let key = running.api_key.clone();
    let folder_id = running.folder_id.clone();
    drop(guard);

    // 删除设备（设备级 API）
    let device_url = format!("/rest/config/devices/{device_id}");
    api_delete(port, &key, &device_url)?;

    // 从 Vault 文件夹中移除该设备（文件夹级 API）
    let folder_url = format!("/rest/config/folders/{folder_id}");
    if let Ok(folder_resp) = ureq::get(&format!("{}{folder_url}", api_base(port)))
        .set("X-API-Key", &key)
        .timeout(Duration::from_secs(5))
        .call()
    {
        if let Ok(text) = folder_resp.into_string() {
            if let Ok(mut folder) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(devs) = folder.get_mut("devices").and_then(|d| d.as_array_mut()) {
                    devs.retain(|d| {
                        d.get("deviceID").and_then(|id| id.as_str()) != Some(device_id.as_str())
                    });
                }
                let _ = api_put(port, &key, &folder_url, &folder);
            }
        }
    }

    Ok("已移除该设备".to_string())
}

// ---------------------------------------------------------------------------
// 同步事件查询
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct SyncEvent {
    /// 事件时间（ISO 格式）
    pub time: String,
    /// 事件类型：file_synced / device_connected / device_disconnected / state_changed / folder_error
    pub kind: String,
    /// 人类可读描述
    pub description: String,
}

/// 查询最近的同步事件（最多 50 条）。
#[tauri::command]
pub fn get_sync_events(state: tauri::State<SyncState>) -> Result<Vec<SyncEvent>, String> {
    let guard = state.inner.lock().map_err(|_| "同步状态锁异常".to_string())?;
    let running = match guard.as_ref() {
        Some(r) => r,
        None => return Ok(vec![]),
    };
    let port = running.port;
    let key = running.api_key.clone();
    let my_id = running.device_id.clone();
    let folder_id = running.folder_id.clone();
    drop(guard);

    // 拉取最近事件（limit 调大，避免设备连接事件把文件事件挤出窗口）
    let events = api_get(port, &key, "/rest/events?limit=500")?;
    let arr = match events.as_array() {
        Some(a) => a,
        None => return Ok(vec![]),
    };

    // 预扫描：收集所有 ItemFinished 事件的文件名及时间戳
    // 用于判断 LIU 是否为下载触发的索引更新（时间间隔很短）还是真正的本地编辑
    let mut if_times: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for ev in arr.iter() {
        if ev.get("type").and_then(|t| t.as_str()) == Some("ItemFinished") {
            let data = ev.get("data").cloned().unwrap_or(serde_json::Value::Null);
            if is_successful_file_item(&data) {
                if let Some(item) = data.get("item").and_then(|v| v.as_str()) {
                    if !is_ignorable_path(item) {
                        let time = ev.get("time").and_then(|t| t.as_str()).unwrap_or("").to_string();
                        if_times.insert(file_name_from_path(item), time);
                    }
                }
            }
        }
    }

    let mut result: Vec<SyncEvent> = Vec::new();
    // 记录上一条设备连接事件，用于去除频繁重连产生的刷屏
    let mut last_device_event: Option<(String, String)> = None;
    // 已上报过的文件名：同一文件可能触发多次事件，需去重
    // 事件从新到旧处理，先遇到的事件优先展示，后续同文件事件自然被抑制
    let mut reported_files: std::collections::HashSet<String> = std::collections::HashSet::new();

    for ev in arr.iter().rev() {
        if result.len() >= 50 {
            break;
        }
        let ev_type = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let time = ev.get("time").and_then(|t| t.as_str()).unwrap_or("").to_string();
        let data = ev.get("data").cloned().unwrap_or(serde_json::Value::Null);

        match ev_type {
            // ItemFinished 只在本设备拉取（下载）文件时触发，上传侧不会产生此事件
            "ItemFinished" => {
                if !is_successful_file_item(&data) {
                    continue;
                }
                let item = match data.get("item").and_then(|v| v.as_str()) {
                    Some(i) if !is_ignorable_path(i) => i,
                    _ => continue,
                };
                let name = file_name_from_path(item);
                if reported_files.contains(&name) {
                    continue;
                }
                reported_files.insert(name.clone());
                result.push(SyncEvent {
                    time,
                    kind: "file_synced".to_string(),
                    description: format!("已从云端同步：{name}"),
                });
            }
            // 兜底：本地修改后用 LocalIndexUpdated 给出即时反馈
            // 如果同文件的 IF 事件与此 LIU 时间接近（≤10s），说明 LIU 是下载触发的索引更新，应抑制
            // 否则说明是真正的本地编辑，显示"本地变更"
            // 后续会根据远端完成度将"本地变更"升级为"已同步到云端"
            "LocalIndexUpdated" => {
                if let Some(filenames) = data.get("filenames").and_then(|v| v.as_array()) {
                    for f in filenames.iter().filter_map(|n| n.as_str()) {
                        if is_ignorable_path(f) {
                            continue;
                        }
                        let name = file_name_from_path(f);
                        if reported_files.contains(&name) {
                            continue;
                        }
                        // 判断是否为下载触发的索引更新：同文件 IF 与此 LIU 时间差≤10秒
                        if let Some(if_time) = if_times.get(&name) {
                            if is_within_threshold(&time, if_time, 10) {
                                continue;
                            }
                        }
                        reported_files.insert(name.clone());
                        result.push(SyncEvent {
                            time: time.clone(),
                            kind: "file_synced".to_string(),
                            description: format!("本地变更：{name}"),
                        });
                    }
                }
            }
            "DeviceConnected" => {
                let name = data.get("deviceName").and_then(|v| v.as_str()).unwrap_or("未知设备").to_string();
                // 去除连续重复的连接事件（频繁重连刷屏）
                if let Some((ref prev_kind, ref prev_name)) = last_device_event {
                    if prev_kind == "device_connected" && *prev_name == name {
                        continue;
                    }
                }
                last_device_event = Some(("device_connected".to_string(), name.clone()));
                result.push(SyncEvent {
                    time,
                    kind: "device_connected".to_string(),
                    description: format!("设备「{name}」已连接"),
                });
            }
            "DeviceDisconnected" => {
                let id = data.get("device").and_then(|v| v.as_str()).unwrap_or("");
                let short_id = &id[..id.len().min(7)];
                if let Some((ref prev_kind, ref prev_name)) = last_device_event {
                    if prev_kind == "device_disconnected" && *prev_name == short_id {
                        continue;
                    }
                }
                last_device_event = Some(("device_disconnected".to_string(), short_id.to_string()));
                result.push(SyncEvent {
                    time,
                    kind: "device_disconnected".to_string(),
                    description: format!("设备 {short_id}… 已断开"),
                });
            }
            "StateChanged" => {
                let to = data.get("to").and_then(|v| v.as_str()).unwrap_or("");
                if to == "error" {
                    let err = data.get("error").and_then(|v| v.as_str()).unwrap_or("未知错误");
                    result.push(SyncEvent {
                        time,
                        kind: "folder_error".to_string(),
                        description: format!("同步错误：{err}"),
                    });
                }
            }
            _ => {}
        }
    }

    // 根据远端同步完成度，将"本地变更"升级为更精确的描述
    let has_local_changes = result.iter().any(|e| e.description.starts_with("本地变更"));
    if has_local_changes {
        let desc = match check_remote_fully_synced(port, &key, &my_id, &folder_id) {
            Some(true) => "已同步到云端",
            Some(false) => "本地变更（同步中）",
            None => "本地变更",
        };
        for ev in &mut result {
            if ev.description.starts_with("本地变更") {
                // 提取文件名部分（"本地变更：xxx" → "xxx"）
                let file_part = ev.description.trim_start_matches("本地变更：").to_string();
                ev.description = format!("{desc}：{file_part}");
            }
        }
    }

    Ok(result)
}

/// 从路径中提取文件/文件夹名。
fn file_name_from_path(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name.is_empty() { path.to_string() } else { name.to_string() }
}

/// 判断 ItemFinished 事件是否为一次成功的文件同步（动作为更新或删除、类型为文件、无错误）。
fn is_successful_file_item(data: &serde_json::Value) -> bool {
    let action = data.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let ty = data.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let error_ok = data.get("error").map(|e| e.is_null()).unwrap_or(true);
    (action == "update" || action == "delete") && ty == "file" && error_ok
}

/// 判断两个 ISO 8601 时间戳的差值是否在 threshold_secs 秒内。
/// 用于判断 LIU 是否为下载触发的索引更新（与 IF 时间接近）。
/// 解析失败时保守返回 false（不抑制，显示为本地变更）。
fn is_within_threshold(time_a: &str, time_b: &str, threshold_secs: i64) -> bool {
    use std::str::FromStr;
    // 尝试解析 ISO 8601 格式（如 "2026-07-31T10:00:01Z" 或带时区偏移）
    let parse = |s: &str| -> Option<i64> {
        // 简化解析：取日期时间部分转为秒数（不需要精确的日期库）
        // 格式：YYYY-MM-DDTHH:MM:SS...
        let s = s.trim();
        let t_pos = s.find('T')?;
        let date_part = &s[..t_pos];
        let time_part = &s[t_pos + 1..];
        let mut date_iter = date_part.split('-');
        let year = i64::from_str(date_iter.next()?).ok()?;
        let month = i64::from_str(date_iter.next()?).ok()?;
        let day = i64::from_str(date_iter.next()?).ok()?;
        // 提取 HH:MM:SS
        let time_clean: String = time_part.chars().take_while(|c| *c != 'Z' && *c != '+' && *c != '.').collect();
        let mut time_iter = time_clean.split(':');
        let hour = i64::from_str(time_iter.next()?).ok()?;
        let min = i64::from_str(time_iter.next()?).ok()?;
        let sec = i64::from_str(time_iter.next().unwrap_or("0")).ok()?;
        // 转为绝对秒数（简化计算，不考虑闰年等）
        Some(((year * 366 + month * 31 + day) * 86400) + hour * 3600 + min * 60 + sec)
    };
    match (parse(time_a), parse(time_b)) {
        (Some(a), Some(b)) => (a - b).abs() <= threshold_secs,
        _ => false,
    }
}

/// 判断路径是否为应忽略的同步标记/临时文件。
fn is_ignorable_path(path: &str) -> bool {
    path.ends_with(SYNC_MARKER_FILE) || path.contains("~syncthing~")
}

/// 检查所有已连接的远端设备是否已 100% 同步完成（即本地文件已全部上传）。
///
/// 返回值：
/// - `Some(true)`  — 所有已连接远端设备 completion = 100，上传已完成
/// - `Some(false)` — 存在远端设备尚未同步完成
/// - `None`        — 无法判断（无远端设备 / 未连接 / API 失败）
fn check_remote_fully_synced(port: u16, key: &str, my_id: &str, folder_id: &str) -> Option<bool> {
    let config = api_get(port, key, "/rest/config").ok()?;
    let devices = config.get("devices")?.as_array()?;
    let remote_ids: Vec<&str> = devices
        .iter()
        .filter_map(|d| d.get("deviceID").and_then(|id| id.as_str()))
        .filter(|id| *id != my_id)
        .collect();
    if remote_ids.is_empty() {
        return None;
    }

    let conns = api_get(port, key, "/rest/system/connections").ok()?;
    let connections = conns.get("connections")?;

    let mut checked_any = false;
    for id in &remote_ids {
        let connected = connections
            .get(*id)
            .and_then(|c| c.get("connected"))
            .and_then(|c| c.as_bool())
            .unwrap_or(false);
        if !connected {
            continue;
        }
        checked_any = true;
        let comp = api_get(
            port,
            key,
            &format!("/rest/db/completion?folder={folder_id}&device={id}"),
        )
        .ok()?;
        let completion = comp.get("completion").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if completion < 100.0 {
            return Some(false);
        }
    }

    if checked_any { Some(true) } else { None }
}

// ---------------------------------------------------------------------------
// 服务器模式（注册/登录 + 自动配置）
// ---------------------------------------------------------------------------

/// 从 settings.json 读取服务器配置的 folder_id，否则返回默认值。
fn resolve_sync_folder_id(app: &tauri::AppHandle) -> String {
    if let Ok(dir) = app.path().app_config_dir() {
        let settings_file = dir.join("settings.json");
        if let Some(v) = fs::read_to_string(&settings_file)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|json| json.get("sync_folder_id").and_then(|v| v.as_str()).map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
        {
            return v;
        }
    }
    DEFAULT_FOLDER_ID.to_string()
}

/// 从 settings.json 读取服务器 API 配置。
fn read_sync_account(app: &tauri::AppHandle) -> Option<(String, String, String, String, String, String)> {
    let dir = app.path().app_config_dir().ok()?;
    let raw = fs::read_to_string(dir.join("settings.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let url = json.get("sync_server_url")?.as_str()?.to_string();
    let token = json.get("sync_token")?.as_str()?.to_string();
    let folder_id = json.get("sync_folder_id")?.as_str()?.to_string();
    let server_device_id = json.get("sync_server_device_id")?.as_str()?.to_string();
    let username = json.get("sync_username").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let password = json.get("sync_password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if url.is_empty() || token.is_empty() {
        return None;
    }
    Some((url, token, folder_id, server_device_id, username, password))
}

/// 将服务器配置写入 settings.json。
fn write_sync_account(
    app: &tauri::AppHandle,
    url: &str,
    token: &str,
    folder_id: &str,
    server_device_id: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let dir = app.path().app_config_dir().map_err(|e| format!("无法定位配置目录：{e}"))?;
    let path = dir.join("settings.json");
    let mut json: serde_json::Value = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    json["sync_server_url"] = serde_json::Value::String(url.to_string());
    json["sync_token"] = serde_json::Value::String(token.to_string());
    json["sync_folder_id"] = serde_json::Value::String(folder_id.to_string());
    json["sync_server_device_id"] = serde_json::Value::String(server_device_id.to_string());
    json["sync_username"] = serde_json::Value::String(username.to_string());
    json["sync_password"] = serde_json::Value::String(password.to_string());
    let content = serde_json::to_string_pretty(&json).map_err(|e| format!("序列化配置失败：{e}"))?;
    fs::write(&path, content).map_err(|e| format!("保存配置失败：{e}"))
}

/// 清除 settings.json 中的同步连接信息，但保留用户名、密码和服务器地址以便下次快速登录。
fn clear_sync_account(app: &tauri::AppHandle) -> Result<(), String> {
    let dir = app.path().app_config_dir().map_err(|e| format!("无法定位配置目录：{e}"))?;
    let path = dir.join("settings.json");
    let mut json: serde_json::Value = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    // 只清除连接状态信息，保留用户名/密码/服务器地址供下次预填
    for key in ["sync_token", "sync_folder_id", "sync_server_device_id"] {
        if let Some(obj) = json.as_object_mut() {
            obj.remove(key);
        }
    }
    let content = serde_json::to_string_pretty(&json).map_err(|e| format!("序列化配置失败：{e}"))?;
    fs::write(&path, content).map_err(|e| format!("保存配置失败：{e}"))
}

/// 保存登录凭证（用户名、密码、服务器地址）到 settings.json，供下次启动时预填。
#[tauri::command]
pub fn save_login_credentials(
    app: tauri::AppHandle,
    server_url: String,
    username: String,
    password: String,
) -> Result<(), String> {
    let dir = app.path().app_config_dir().map_err(|e| format!("无法定位配置目录：{e}"))?;
    let path = dir.join("settings.json");
    let mut json: serde_json::Value = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    json["sync_server_url"] = serde_json::Value::String(server_url);
    json["sync_username"] = serde_json::Value::String(username);
    json["sync_password"] = serde_json::Value::String(password);
    let content = serde_json::to_string_pretty(&json).map_err(|e| format!("序列化配置失败：{e}"))?;
    fs::write(&path, content).map_err(|e| format!("保存配置失败：{e}"))
}

#[derive(Serialize)]
pub struct SyncAccount {
    pub connected: bool,
    pub server_url: String,
    pub username: String,
    pub password: String,
    pub folder_id: String,
}

/// 查询当前服务器账号信息。即使未连接也返回已保存的用户名/密码/服务器地址。
#[tauri::command]
pub fn get_sync_account(app: tauri::AppHandle) -> Result<SyncAccount, String> {
    let dir = app.path().app_config_dir().map_err(|e| format!("{e}"))?;
    let raw = fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
    let json: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({}));
    let url = json.get("sync_server_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let token = json.get("sync_token").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let folder_id = json.get("sync_folder_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let username = json.get("sync_username").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let password = json.get("sync_password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let connected = !url.is_empty() && !token.is_empty();
    Ok(SyncAccount {
        connected,
        server_url: url,
        username,
        password,
        folder_id,
    })
}

/// 连接同步服务器：注册/登录 → 配置本地 Syncthing → 添加服务器设备 → 注册本机设备。
#[tauri::command]
pub fn connect_to_server(
    app: tauri::AppHandle,
    state: tauri::State<SyncState>,
    server_url: String,
    username: String,
    password: String,
    register: bool,
    vault_path: String,
) -> Result<String, String> {
    let server_url = server_url.trim().trim_end_matches('/').to_string();
    let username = username.trim().to_string();
    if server_url.is_empty() || username.is_empty() || password.is_empty() {
        return Err("请填写完整的服务器地址、用户名和密码".to_string());
    }

    // 1. 注册或登录
    let endpoint = if register { "/api/register" } else { "/api/login" };
    let body = serde_json::json!({ "username": username, "password": password });
    let resp = ureq::post(&format!("{server_url}{endpoint}"))
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(10))
        .send_string(&body.to_string());

    let account_json: serde_json::Value = match resp {
        Ok(r) => {
            let text = r.into_string().map_err(|e| format!("读取服务器响应失败：{e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("解析服务器响应失败：{e}"))?
        }
        Err(ureq::Error::Status(code, r)) => {
            let msg = r.into_string().ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|j| j.get("error").and_then(|e| e.as_str()).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("服务器返回错误 {code}"));
            return Err(msg);
        }
        Err(e) => return Err(format!("连接服务器失败：{e}")),
    };

    // 检查服务器返回的错误
    if let Some(err) = account_json.get("error").and_then(|e| e.as_str()) {
        return Err(err.to_string());
    }

    let token = account_json.get("token").and_then(|v| v.as_str()).ok_or("服务器未返回 token")?;
    let folder_id = account_json.get("folder_id").and_then(|v| v.as_str()).ok_or("服务器未返回 folder_id")?;
    let server_device_id = account_json.get("server_device_id").and_then(|v| v.as_str()).ok_or("服务器未返回设备 ID")?;

    // 2. 保存到 settings.json
    write_sync_account(&app, &server_url, token, folder_id, server_device_id, &username, &password)?;

    // 3. 启动本地 Syncthing
    let vault = Path::new(&vault_path);
    let device_id = start_syncthing(&app, &state, vault, folder_id)?;

    // 4. 添加服务器为设备
    let guard = state.inner.lock().map_err(|_| "同步状态锁异常".to_string())?;
    let running = guard.as_ref().ok_or("Syncthing 未运行")?;
    let port = running.port;
    let key = running.api_key.clone();
    drop(guard);

    // 从 server_url 推导 Syncthing 同步地址（API 端口 8385 → 同步端口 22000）
    let sync_addr = server_url
        .replace(":8385", ":22000")
        .replace("http://", "tcp://")
        .replace("https://", "tcp://");
    let sync_addr = if sync_addr.contains("://") { sync_addr } else { format!("tcp://{sync_addr}") };

    let server_device = serde_json::json!({
        "deviceID": server_device_id,
        "name": "LifeOS Server",
        "addresses": [sync_addr],
        "compression": "metadata",
        "introducer": false,
        "autoAcceptFolders": false
    });
    // 忽略“已存在”错误
    let _ = api_post(port, &key, "/rest/config/devices", &server_device);

    // 把服务器加入本地文件夹
    let folder_url = format!("/rest/config/folders/{folder_id}");
    if let Ok(resp) = ureq::get(&format!("{}{folder_url}", api_base(port)))
        .set("X-API-Key", &key)
        .timeout(Duration::from_secs(5))
        .call()
    {
        if let Ok(text) = resp.into_string() {
            if let Ok(mut folder) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(devs) = folder.get_mut("devices").and_then(|d| d.as_array_mut()) {
                    let already = devs.iter().any(|d| {
                        d.get("deviceID").and_then(|id| id.as_str()) == Some(server_device_id)
                    });
                    if !already {
                        devs.push(serde_json::json!({
                            "deviceID": server_device_id,
                            "introducedBy": "",
                            "encryptionPassword": ""
                        }));
                    }
                }
                let _ = api_put(port, &key, &folder_url, &folder);
            }
        }
    }

    // 5. 向服务器注册本机设备
    let reg_device_body = serde_json::json!({
        "device_id": device_id,
        "device_name": hostname_or_default()
    });
    let _ = ureq::post(&format!("{server_url}/api/device"))
        .set("Content-Type", "application/json")
        .set("Authorization", &format!("Bearer {token}"))
        .timeout(Duration::from_secs(10))
        .send_string(&reg_device_body.to_string());

    log::info!("已连接同步服务器，账号：{username}");
    Ok(format!("已连接服务器，账号「{username}」。数据将自动同步。"))
}

/// 断开服务器连接：停止同步 + 移除服务器设备 + 清除配置 + 删除本地 Syncthing 数据。
#[tauri::command]
pub fn disconnect_server(
    app: tauri::AppHandle,
    state: tauri::State<SyncState>,
) -> Result<String, String> {
    // 读取服务器设备 ID 和 vault 路径（在停止同步前读取）
    let server_device_id = read_sync_account(&app).map(|(_, _, _, sid, _, _)| sid);
    let vault_path = resolve_vault_path(&app);

    // 从 Syncthing 移除服务器设备
    if let Some(sid) = &server_device_id {
        let guard = state.inner.lock().map_err(|_| "同步状态锁异常".to_string())?;
        if let Some(running) = guard.as_ref() {
            let port = running.port;
            let key = running.api_key.clone();
            let folder_id = running.folder_id.clone();
            drop(guard);
            let _ = api_delete(port, &key, &format!("/rest/config/devices/{sid}"));
            // 从文件夹移除
            let folder_url = format!("/rest/config/folders/{folder_id}");
            if let Ok(resp) = ureq::get(&format!("{}{folder_url}", api_base(port)))
                .set("X-API-Key", &key)
                .timeout(Duration::from_secs(5))
                .call()
            {
                if let Ok(text) = resp.into_string() {
                    if let Ok(mut folder) = serde_json::from_str::<serde_json::Value>(&text) {
                        if let Some(devs) = folder.get_mut("devices").and_then(|d| d.as_array_mut()) {
                            devs.retain(|d| d.get("deviceID").and_then(|id| id.as_str()) != Some(sid.as_str()));
                        }
                        let _ = api_put(port, &key, &folder_url, &folder);
                    }
                }
            }
        }
    }

    // 停止 Syncthing 进程
    stop_syncthing(&state)?;

    // 删除 Syncthing 的 config.xml，使 auto_start_if_configured 的 has_local_config 判断为 false。
    // 保留 cert.pem / key.pem 等设备身份文件，重新登录时可保持同一设备 ID，无需重新配对。
    if let Ok(config_dir) = app.path().app_config_dir() {
        let config_xml = config_dir.join("syncthing").join("config.xml");
        if config_xml.exists() {
            if let Err(e) = fs::remove_file(&config_xml) {
                log::warn!("删除 Syncthing config.xml 失败：{e}");
            }
        }
        // 清理锁文件，避免残留
        let lock_file = config_dir.join("syncthing").join("syncthing.lock");
        if lock_file.exists() {
            let _ = fs::remove_file(&lock_file);
        }
    }

    // 删除 Vault 中的同步标记文件，使 auto_start_if_configured 的 has_sync_marker 判断为 false
    if let Some(ref vp) = vault_path {
        let marker = vp.join(SYNC_MARKER_FILE);
        if marker.exists() {
            if let Err(e) = fs::remove_file(&marker) {
                log::warn!("删除同步标记文件失败：{e}");
            }
        }
    }

    // 清除 settings.json 中的服务器配置
    clear_sync_account(&app)?;
    log::info!("已断开同步服务器连接，同步服务已停止");
    Ok("已断开服务器连接".to_string())
}

/// 获取本机主机名（用作设备名称）。
fn hostname_or_default() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "我的设备".to_string())
}

// ---------------------------------------------------------------------------
// 内部工具函数
// ---------------------------------------------------------------------------

/// 从 XML 文本中提取 `<tag>value</tag>` 的内容。
fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

/// 确保 Vault 目录存在并创建所有必需的标记文件：
/// - `.stfolder`：Syncthing 文件夹标记，缺失会导致 "folder marker missing" 错误
/// - `.lifeos-sync`：LifeOS 同步标记，其他设备同步到此文件后自动启动同步
fn ensure_vault_markers(vault_path: &Path) {
    let _ = fs::create_dir_all(vault_path);

    let stfolder = vault_path.join(".stfolder");
    if !stfolder.exists() {
        let _ = fs::create_dir_all(&stfolder);
    }

    let sync_marker = vault_path.join(SYNC_MARKER_FILE);
    if !sync_marker.exists() {
        let _ = fs::write(&sync_marker, "lifeos-sync-enabled\n");
    }
}

/// 确保 Vault 文件夹已注册为 Syncthing 共享文件夹。
/// 如果本地 Vault 是空的（新设备加入），设为 receiveonly 防止反向传播删除。
///
/// 使用文件夹级 API（/rest/config/folders/{id}）而非全量配置替换，
/// 避免在 Syncthing 重启过程中因配置未完全加载而丢失设备列表。
fn configure_vault_folder(
    port: u16,
    key: &str,
    my_device_id: &str,
    vault_path: &Path,
    folder_id: &str,
) -> Result<(), String> {
    // 确保 Vault 目录及所有标记文件存在
    ensure_vault_markers(vault_path);

    let vault_str = vault_path
        .to_str()
        .ok_or_else(|| "日记本路径包含无效字符".to_string())?;

    // 判断本地是否已有数据：有 CSV 文件则视为“已有数据设备”
    let has_data = vault_path.join("00-Databases").exists()
        && fs::read_dir(vault_path.join("00-Databases"))
            .map(|mut d| d.any(|e| {
                e.map(|e| {
                    e.path().extension().map(|ext| ext == "csv").unwrap_or(false)
                }).unwrap_or(false)
            }))
            .unwrap_or(false);

    // 新设备（空 Vault）用 receiveonly，防止空状态反向传播删除其他设备的数据
    let folder_type = if has_data { "sendreceive" } else { "receiveonly" };
    let folder_url = format!("/rest/config/folders/{folder_id}");

    // 用文件夹级 API 查询，避免 GET+POST 全量配置导致设备列表丢失
    let resp = ureq::get(&format!("{}{folder_url}", api_base(port)))
        .set("X-API-Key", key)
        .timeout(Duration::from_secs(5))
        .call();

    match resp {
        Ok(response) => {
            // 文件夹已存在 → 只更新路径和类型
            let text = response
                .into_string()
                .map_err(|e| format!("读取 Syncthing 响应失败：{e}"))?;
            let mut folder: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| format!("解析 Syncthing 响应失败：{e}"))?;

            folder["path"] = serde_json::Value::String(vault_str.to_string());
            // 安全策略：已配置为 receiveonly 时绝不自动升级为 sendreceive。
            // 因为设备接收了部分文件后 has_data 会变 true，但其他目录仍可能为空，
            // 此时切换会把“缺失”当作“删除”反向传播到其它设备。
            let current_type = folder.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if current_type != "receiveonly" {
                folder["type"] = serde_json::Value::String(folder_type.to_string());
            }

            api_put(port, key, &folder_url, &folder)
        }
        Err(ureq::Error::Status(404, _)) => {
            // 文件夹不存在 → 新建（仅包含自身设备）
            let new_folder = serde_json::json!({
                "id": folder_id,
                "label": "LifeOS Vault",
                "path": vault_str,
                "type": folder_type,
                "devices": [{ "deviceID": my_device_id, "introducedBy": "", "encryptionPassword": "" }],
                "rescanIntervalS": 60,
                "fsWatcherEnabled": true,
                "fsWatcherDelayS": 1,
                "ignorePerms": false,
                "autoNormalize": true,
                "paused": false,
                "versioning": {
                    "type": "simple",
                    "params": { "keep": "5", "cleanoutDays": "30" },
                    "cleanupIntervalS": 3600
                }
            });
            api_post(port, key, "/rest/config/folders", &new_folder)
        }
        Err(e) => Err(format!("请求 Syncthing API 失败：{e}")),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_name_from_path() {
        assert_eq!(file_name_from_path("00-Databases/frogs.csv"), "frogs.csv");
        assert_eq!(file_name_from_path("00-Databases\\frogs.csv"), "frogs.csv");
        assert_eq!(file_name_from_path("frogs.csv"), "frogs.csv");
    }

    #[test]
    fn test_is_ignorable_path() {
        assert!(is_ignorable_path(".lifeos-sync"));
        assert!(is_ignorable_path("sub/.lifeos-sync"));
        assert!(is_ignorable_path("00-Databases/~syncthing~frogs.csv"));
        assert!(!is_ignorable_path("00-Databases/frogs.csv"));
    }

    #[test]
    fn test_is_successful_file_item() {
        let ok = serde_json::json!({"action": "update", "type": "file", "error": null});
        assert!(is_successful_file_item(&ok));

        let del = serde_json::json!({"action": "delete", "type": "file", "error": null});
        assert!(is_successful_file_item(&del));

        let dir = serde_json::json!({"action": "update", "type": "dir", "error": null});
        assert!(!is_successful_file_item(&dir));

        let err = serde_json::json!({"action": "update", "type": "file", "error": "some error"});
        assert!(!is_successful_file_item(&err));
    }

    #[test]
    fn test_is_within_threshold() {
        // 相差 1 秒 → 在阈值内
        assert!(is_within_threshold("2026-07-31T10:00:02Z", "2026-07-31T10:00:01Z", 10));
        // 相差 10 秒 → 刚好在阈值内
        assert!(is_within_threshold("2026-07-31T10:00:11Z", "2026-07-31T10:00:01Z", 10));
        // 相差 11 秒 → 超出阈值
        assert!(!is_within_threshold("2026-07-31T10:00:12Z", "2026-07-31T10:00:01Z", 10));
        // 相差 1 小时 → 超出阈值
        assert!(!is_within_threshold("2026-07-31T11:00:00Z", "2026-07-31T10:00:00Z", 10));
        // 解析失败 → 保守返回 false
        assert!(!is_within_threshold("invalid", "2026-07-31T10:00:01Z", 10));
        // 带小数秒和时区偏移
        assert!(is_within_threshold("2026-07-31T10:00:02.5+08:00", "2026-07-31T10:00:01+08:00", 10));
    }

    /// 模拟事件处理逻辑：本地编辑 frogs.csv 后应看到"本地变更"日志
    #[test]
    fn test_local_edit_shows_upload_log() {
        // 实测：上传时只有 LIU，不会产生 ItemFinished
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:00Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("frogs.csv")),
            "编辑设备应显示'本地变更：frogs.csv'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
        let count = result.iter().filter(|e| e.description.contains("frogs.csv")).count();
        assert_eq!(count, 1, "同一文件不应重复显示");
    }

    /// 模拟事件处理逻辑：远端下载 frogs.csv 后应看到"已从云端同步"日志
    #[test]
    fn test_remote_download_shows_sync_log() {
        // 实测：下载时 IF 触发（无 local 字段），后跟 LIU
        let events = vec![
            serde_json::json!({
                "type": "ItemFinished",
                "time": "2026-07-31T10:00:01Z",
                "data": {"action": "update", "type": "file", "item": "00-Databases/frogs.csv", "error": null}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:02Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("已从云端同步") && e.description.contains("frogs.csv")),
            "接收设备应显示'已从云端同步：frogs.csv'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
        assert!(
            !result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("frogs.csv")),
            "接收设备不应显示'本地变更'");
    }

    /// 先下载后本地编辑：IF(下载@10:00) + LIU(编辑@11:00)，编辑更新所以显示本地变更
    #[test]
    fn test_download_then_local_edit_shows_edit() {
        // LIU 比 IF 新，说明用户在下载后又编辑了，应显示最新操作（本地变更）
        let events = vec![
            serde_json::json!({
                "type": "ItemFinished",
                "time": "2026-07-31T10:00:00Z",
                "data": {"action": "update", "type": "file", "item": "00-Databases/frogs.csv", "error": null}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:01Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T11:00:00Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("frogs.csv")),
            "编辑比下载新时应显示本地变更，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
        let count = result.iter().filter(|e| e.description.contains("frogs.csv")).count();
        assert_eq!(count, 1, "同一文件不应重复显示");
    }

    /// 先本地编辑后下载：LIU(编辑@10:00) + IF(下载@11:00)，下载更新所以显示已从云端同步
    #[test]
    fn test_local_edit_then_download_shows_download() {
        // IF 比 LIU 新，说明文件先被编辑又被远端覆盖，应显示最新操作（下载）
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:00Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
            serde_json::json!({
                "type": "ItemFinished",
                "time": "2026-07-31T11:00:00Z",
                "data": {"action": "update", "type": "file", "item": "00-Databases/frogs.csv", "error": null}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("已从云端同步") && e.description.contains("frogs.csv")),
            "下载比编辑新时应显示已从云端同步，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
        let count = result.iter().filter(|e| e.description.contains("frogs.csv")).count();
        assert_eq!(count, 1, "同一文件不应重复显示");
    }

    /// 远端删除文件：IF(action=delete) 应显示"已从云端同步"
    #[test]
    fn test_remote_delete_shows_download() {
        let events = vec![
            serde_json::json!({
                "type": "ItemFinished",
                "time": "2026-07-31T10:00:01Z",
                "data": {"action": "delete", "type": "file", "item": "晨间日记/2026-07-09.md", "error": null}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:02Z",
                "data": {"filenames": ["晨间日记/2026-07-09.md"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("已从云端同步") && e.description.contains("2026-07-09.md")),
            "远端删除应显示'已从云端同步'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
        assert!(
            !result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("2026-07-09.md")),
            "远端删除不应显示'本地变更'");
    }

    /// 下载事件（IF 无 local 字段）应显示"已从云端同步"
    #[test]
    fn test_if_without_local_field_shows_download() {
        // 实测：下载的 IF 事件没有 local 字段
        let events = vec![
            serde_json::json!({
                "type": "ItemFinished",
                "time": "2026-07-31T10:00:01Z",
                "data": {"action": "update", "type": "file", "item": "00-Databases\\frogs.csv", "error": null}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("已从云端同步") && e.description.contains("frogs.csv")),
            "IF 无 local 字段时应显示下载，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
    }

    /// 同一文件多次编辑，只有 LIU 没有 IF，应只显示一条"本地变更"
    #[test]
    fn test_multiple_edits_same_file_shows_upload() {
        // 实测：上传不会产生 IF，多次编辑只有多个 LIU
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:01Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:10Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:15Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("frogs.csv")),
            "多次编辑同一文件应显示'本地变更'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
        let count = result.iter().filter(|e| e.description.contains("frogs.csv")).count();
        assert_eq!(count, 1, "同一文件不应重复显示");
    }

    /// 多次编辑，只有 LIU 没有 IF，应显示本地变更
    #[test]
    fn test_multiple_edits_last_sync_pending_shows_upload() {
        // 实测：上传不会产生 IF，只有 LIU
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:01Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:10Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:15Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("frogs.csv")),
            "只有 LIU 时应显示'本地变更'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
    }

    /// 只有 LocalIndexUpdated 没有 ItemFinished（同步尚未完成），应通过 LIU 兜底显示日志
    #[test]
    fn test_liu_only_no_if_shows_upload() {
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:01Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, None);
        assert!(
            result.iter().any(|e| e.description.contains("本地变更") && e.description.contains("frogs.csv")),
            "同步未完成时应通过 LIU 兜底显示'本地变更'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
    }

    /// 远端已 100% 同步完成时，LIU 应显示"已同步到云端"
    #[test]
    fn test_liu_remote_synced_shows_uploaded() {
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:01Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, Some(true));
        assert!(
            result.iter().any(|e| e.description.contains("已同步到云端") && e.description.contains("frogs.csv")),
            "远端已同步完成时应显示'已同步到云端'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
    }

    /// 远端尚未同步完成时，LIU 应显示"本地变更（同步中）"
    #[test]
    fn test_liu_remote_syncing_shows_pending() {
        let events = vec![
            serde_json::json!({
                "type": "LocalIndexUpdated",
                "time": "2026-07-31T10:00:01Z",
                "data": {"filenames": ["00-Databases/frogs.csv"]}
            }),
        ];

        let result = simulate_event_processing(&events, Some(false));
        assert!(
            result.iter().any(|e| e.description.contains("本地变更（同步中）") && e.description.contains("frogs.csv")),
            "远端同步中时应显示'本地变更（同步中）'，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
    }

    /// 下载事件不受远端同步状态影响，始终显示"已从云端同步"
    #[test]
    fn test_download_not_affected_by_remote_status() {
        let events = vec![
            serde_json::json!({
                "type": "ItemFinished",
                "time": "2026-07-31T10:00:01Z",
                "data": {"action": "update", "type": "file", "item": "00-Databases/frogs.csv", "error": null}
            }),
        ];

        // 即使远端同步中，下载事件仍显示"已从云端同步"
        let result = simulate_event_processing(&events, Some(false));
        assert!(
            result.iter().any(|e| e.description.contains("已从云端同步") && e.description.contains("frogs.csv")),
            "下载事件不应受远端状态影响，实际事件：{:?}",
            result.iter().map(|e| &e.description).collect::<Vec<_>>()
        );
    }

    /// 提取 get_sync_events 中的核心事件处理逻辑用于测试（无需 Tauri State）
    /// `remote_fully_synced`: 模拟远端同步状态（Some(true)=已全部同步, Some(false)=同步中, None=无法判断）
    fn simulate_event_processing(arr: &[serde_json::Value], remote_fully_synced: Option<bool>) -> Vec<SyncEvent> {
        // 预扫描：收集 IF 事件的文件名及时间戳
        let mut if_times: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for ev in arr.iter() {
            if ev.get("type").and_then(|t| t.as_str()) == Some("ItemFinished") {
                let data = ev.get("data").cloned().unwrap_or(serde_json::Value::Null);
                if is_successful_file_item(&data) {
                    if let Some(item) = data.get("item").and_then(|v| v.as_str()) {
                        if !is_ignorable_path(item) {
                            let time = ev.get("time").and_then(|t| t.as_str()).unwrap_or("").to_string();
                            if_times.insert(file_name_from_path(item), time);
                        }
                    }
                }
            }
        }

        let mut result: Vec<SyncEvent> = Vec::new();
        let mut reported_files: std::collections::HashSet<String> = std::collections::HashSet::new();

        for ev in arr.iter().rev() {
            if result.len() >= 50 {
                break;
            }
            let ev_type = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let time = ev.get("time").and_then(|t| t.as_str()).unwrap_or("").to_string();
            let data = ev.get("data").cloned().unwrap_or(serde_json::Value::Null);

            if ev_type == "ItemFinished" {
                if !is_successful_file_item(&data) {
                    continue;
                }
                let item = match data.get("item").and_then(|v| v.as_str()) {
                    Some(i) if !is_ignorable_path(i) => i,
                    _ => continue,
                };
                let name = file_name_from_path(item);
                if reported_files.contains(&name) {
                    continue;
                }
                reported_files.insert(name.clone());
                result.push(SyncEvent { time, kind: "file_synced".to_string(), description: format!("已从云端同步：{name}") });
            } else if ev_type == "LocalIndexUpdated" {
                if let Some(filenames) = data.get("filenames").and_then(|v| v.as_array()) {
                    for f in filenames.iter().filter_map(|n| n.as_str()) {
                        if is_ignorable_path(f) {
                            continue;
                        }
                        let name = file_name_from_path(f);
                        if reported_files.contains(&name) {
                            continue;
                        }
                        // 同文件 IF 与此 LIU 时间差≤10秒 → 下载触发的索引更新，抑制
                        if let Some(if_time) = if_times.get(&name) {
                            if is_within_threshold(&time, if_time, 10) {
                                continue;
                            }
                        }
                        reported_files.insert(name.clone());
                        result.push(SyncEvent {
                            time: time.clone(),
                            kind: "file_synced".to_string(),
                            description: format!("本地变更：{name}"),
                        });
                    }
                }
            }
        }

        // 根据远端同步完成度升级"本地变更"描述
        let has_local_changes = result.iter().any(|e| e.description.starts_with("本地变更"));
        if has_local_changes {
            let desc = match remote_fully_synced {
                Some(true) => "已同步到云端",
                Some(false) => "本地变更（同步中）",
                None => "本地变更",
            };
            for ev in &mut result {
                if ev.description.starts_with("本地变更") {
                    let file_part = ev.description.trim_start_matches("本地变更：").to_string();
                    ev.description = format!("{desc}：{file_part}");
                }
            }
        }

        result
    }
}
