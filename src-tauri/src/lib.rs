use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_shell::ShellExt;
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use tokio::sync::Mutex;

// 消息类型
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CaptureMessage {
    pub ts: f64,
    pub url: Option<String>,
    pub status: Option<u16>,
    pub items: Option<Vec<MessageItem>>,
    pub error: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MessageItem {
    pub text: Option<String>,
    #[serde(rename = "msgId")]
    pub msg_id: Option<String>,
}

// 应用状态
pub struct AppState {
    pub mitmdump_child: Arc<Mutex<Option<CommandChild>>>,
    pub chrome_child: Arc<Mutex<Option<CommandChild>>>,
    pub proxy_port: Arc<Mutex<u16>>,
}

// 查找 Chrome 路径（macOS）
fn find_chrome() -> Option<String> {
    let candidates = vec![
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    ];
    for path in candidates {
        if std::path::Path::new(path).exists() {
            return Some(path.to_string());
        }
    }
    None
}

// 检查是否有隔离 Chrome 在运行（使用 --user-data-dir=/tmp/mitm-chrome）
fn is_chrome_running() -> bool {
    use std::process::Command;
    let output = Command::new("ps")
        .args(["aux"])
        .output()
        .unwrap_or_else(|_| std::process::Output {
            status: std::process::ExitStatus::default(),
            stdout: vec![],
            stderr: vec![],
        });

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.contains("user-data-dir=/tmp/mitm-chrome")
}

// 启动 mitmdump sidecar + 隔离 Chrome
#[tauri::command]
async fn start_capture(app: AppHandle, state: tauri::State<'_, AppState>) -> Result<u16, String> {
    // 1. 获取 OS 分配的端口
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("端口绑定失败: {}", e))?;
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    // 2. 获取 capture.py 路径
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| format!("资源目录获取失败: {}", e))?;
    let capture_py = resource_dir.join("capture.py");

    // 3. 启动 mitmdump sidecar
    let shell = app.shell();
    let (mut rx, child) = shell
        .sidecar("mitmdump-bundled")
        .map_err(|e| format!("sidecar 创建失败: {}", e))?
        .args([
            "-s",
            capture_py.to_str().unwrap(),
            "--listen-port",
            &port.to_string(),
            "-q",
        ])
        .spawn()
        .map_err(|e| format!("mitmdump 启动失败: {}", e))?;

    // 保存 mitmdump 子进程
    {
        let mut child_guard = state.mitmdump_child.lock().await;
        *child_guard = Some(child);
        *state.proxy_port.lock().await = port;
    }

    // 4. 读取 mitmdump 输出并转发到前端
    let app_handle = app.clone();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                CommandEvent::Stdout(line) => {
                    let line_str = String::from_utf8_lossy(&line).to_string();
                    if let Ok(msg) = serde_json::from_str::<CaptureMessage>(&line_str) {
                        let _ = app_handle.emit("capture-message", &msg);
                    }
                }
                CommandEvent::Stderr(line) => {
                    let line_str = String::from_utf8_lossy(&line).to_string();
                    log::error!("mitmdump stderr: {}", line_str);
                    let _ = app_handle.emit(
                        "capture-error",
                        CaptureMessage {
                            ts: chrono::Utc::now().timestamp_millis() as f64 / 1000.0,
                            url: None,
                            status: None,
                            items: None,
                            error: Some("mitmdump_error".to_string()),
                            detail: Some(line_str),
                        },
                    );
                }
                CommandEvent::Terminated(status) => {
                    log::warn!("mitmdump 退出: {:?}", status);
                    let _ = app_handle.emit(
                        "capture-status",
                        serde_json::json!({
                            "mitmdump": "stopped",
                            "exit_code": status.code
                        }),
                    );
                    break;
                }
                _ => {}
            }
        }
    });

    // 5. 启动隔离 Chrome 实例（如果还没运行）
    let chrome_already_running = {
        // 先检查进程列表，而不是只看内存引用
        if is_chrome_running() {
            true
        } else {
            let chrome_guard = state.chrome_child.lock().await;
            chrome_guard.is_some()
        }
    };

    if !chrome_already_running {
    let chrome_path = find_chrome();
    match chrome_path {
        Some(path) => {
            let profile_dir = "/tmp/mitm-chrome";
            let proxy_arg = format!("--proxy-server=127.0.0.1:{}", port);

            let (mut chrome_rx, chrome_child) = shell
                .command(&path)
                .args([
                    &proxy_arg,
                    &format!("--user-data-dir={}", profile_dir),
                    "--no-first-run",
                    "--no-default-browser-check",
                ])
                .spawn()
                .map_err(|e| format!("Chrome 启动失败: {}", e))?;

            // 保存 Chrome 子进程
            {
                let mut chrome_guard = state.chrome_child.lock().await;
                *chrome_guard = Some(chrome_child);
            }

            // 监听 Chrome 退出
            let app_handle = app.clone();
            tokio::spawn(async move {
                while let Some(event) = chrome_rx.recv().await {
                    if let CommandEvent::Terminated(status) = event {
                        log::info!("Chrome 退出: {:?}", status);
                        let _ = app_handle.emit(
                            "capture-status",
                            serde_json::json!({
                                "chrome": "stopped",
                                "exit_code": status.code
                            }),
                        );
                        break;
                    }
                }
            });

            log::info!("Chrome 已启动: {} (代理端口: {})", path, port);
        }
        None => {
            log::warn!("未找到 Chrome，请手动打开浏览器并设置代理: 127.0.0.1:{}", port);
            let _ = app.emit(
                "capture-status",
                serde_json::json!({
                    "mitmdump": "running",
                    "chrome": "not_found",
                    "proxy_port": port,
                    "message": format!("未找到 Chrome，请手动打开浏览器并设置代理: 127.0.0.1:{}", port)
                }),
            );
            return Ok(port);
        }
    }
    } // end if !chrome_already_running

    // 6. 发送状态事件
    let _ = app.emit(
        "capture-status",
        serde_json::json!({
            "mitmdump": "running",
            "chrome": "running",
            "proxy_port": port
        }),
    );

    Ok(port)
}

// 停止 mitmdump（保留 Chrome）
#[tauri::command]
async fn stop_capture(state: tauri::State<'_, AppState>) -> Result<(), String> {
    // 只停止 mitmdump，不关闭 Chrome，不清除 chrome_child 引用
    let mut child_guard = state.mitmdump_child.lock().await;
    if let Some(child) = child_guard.take() {
        child.kill().map_err(|e| format!("停止失败: {}", e))?;
    }
    Ok(())
}

// 获取代理端口
#[tauri::command]
async fn get_proxy_port(state: tauri::State<'_, AppState>) -> Result<u16, String> {
    Ok(*state.proxy_port.lock().await)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .manage(AppState {
            mitmdump_child: Arc::new(Mutex::new(None)),
            chrome_child: Arc::new(Mutex::new(None)),
            proxy_port: Arc::new(Mutex::new(0)),
        })
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            start_capture,
            stop_capture,
            get_proxy_port
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
