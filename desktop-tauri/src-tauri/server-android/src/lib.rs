//! Agent2API 网关的 Android 承载层。
//!
//! ── 这一层做什么 ────────────────────────────────────────────
//! 只有三件事：
//!   · 接住 Java 侧（`GatewayBridge`）的 JNI 调用；
//!   · 在进程内持住跑起来的网关句柄与它自己的 Tokio 运行时；
//!   · 把错误翻成 Java 能直接显示的中文字符串。
//!
//! 网关本身一个字都不在这里 —— 账号、API Key、面板登录、转发、插件、
//! 签到全在 `agent2api-server` 里。所以 Android 版与桌面版 / headless
//! 版的 HTTP 契约、数据目录结构、迁移逻辑逐字一致，不存在「手机版
//! 功能少一点」这种事。
//!
//! ── 启动顺序为什么必须是这样 ────────────────────────────────
//! `ServerState::bootstrap` 内部会读 `paths::config_dir()`（即
//! `AGENT2API_PROXY_HOME`）来开库、跑迁移、建插件目录。环境变量一旦
//! 在 bootstrap 之后才设，数据就会落到 `HOME/.agent2api` 这个在 Android
//! 上不可写（且被 SELinux 挡）的位置，表现为「启动成功但配置存不住」。
//! 所以 `set_var` 必须排在 bootstrap 之前，且只能在首次启动时做一次 ——
//! 之后进程里已经有 Tokio 工作线程在跑，再改环境变量属于并发读写未定义。
//!
//! ── 为什么面板闸门是开的 ────────────────────────────────────
//! 桌面端只监听 127.0.0.1，所以「一把 Key 都没配就全放行」是安全的。
//! 手机上的网关绑的是 0.0.0.0（局域网设备要连），同一份免鉴权语义
//! 就等于把额度对整段 Wi-Fi 开放。因此这里与 headless 形态同口径：
//! 管理面要求管理员账号，转发面在没配 Key 时 fail-closed。
//!
//! ── 为什么不托管面板 ──────────────────────────────────────
//! 桌面版会把 `ui/` 静态目录托管在 `/` 上。那套面板有 15MB，
//! 打进 APK 会让安装包大一倍多，而手机上的管理需求（看状态、
//! 建 Key、开关）App 自己的界面已经覆盖。所以这里不调
//! `set_ui_dir`，网关只出 API：局域网设备用 `http://<IP>:<port>/v1/*`
//! 配 Key 访问。真要看完整面板，用电脑端的网关。
//!
//! ── 日志 ────────────────────────────────────────────────────
//! Android 应用的 stdout/stderr 指向 /dev/null，`eprintln` 在 logcat 里
//! 看不到。关键节点额外走一次 `__android_log_write`，排查时
//! `adb logcat -s Agent2API` 即可。

use std::net::IpAddr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

use agent2api_server::server::{
    access, config, logging, start_managed, ServerHandle, ServerState,
};
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use tokio::runtime::Runtime;

/// 一次「已启动」的完整凭据：句柄用来等停机，运行时用来驱动它。
///
/// 运行时必须与句柄同生共死 —— `ServerHandle` 里的后台任务全部挂在
/// 这个运行时上，运行时先 drop 会让它们被静默取消，停机流程永远等不到
/// 完成信号。所以两者放在同一个结构里，由 `take()` 一起取走。
struct Running {
    runtime: Runtime,
    server: ServerHandle,
    port: u16,
}

static GATEWAY: Mutex<Option<Running>> = Mutex::new(None);

/// 停机等待上限。前台服务被系统杀之前只有几秒，超过这个时间就不再等，
/// 交给进程退出兜底（数据库是 SQLite WAL，被强杀不会写坏）。
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);

#[cfg(target_os = "android")]
mod logcat {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};

    extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    const INFO: c_int = 4;
    const ERROR: c_int = 6;

    pub fn info(message: &str) {
        write(INFO, message);
    }

    pub fn error(message: &str) {
        write(ERROR, message);
    }

    fn write(prio: c_int, message: &str) {
        let Ok(text) = CString::new(message.replace('\0', " ")) else {
            return;
        };
        let Ok(tag) = CString::new("Agent2API") else {
            return;
        };
        unsafe {
            __android_log_write(prio, tag.as_ptr(), text.as_ptr());
        }
    }
}

#[cfg(not(target_os = "android"))]
mod logcat {
    pub fn info(message: &str) {
        eprintln!("[Agent2API] {message}");
    }

    pub fn error(message: &str) {
        eprintln!("[Agent2API] {message}");
    }
}

/// 启动网关。返回 JSON：`{"ok":true,"port":3065}` 或 `{"ok":false,"error":"…"}`。
///
/// 重复调用是幂等的：已经在跑就直接回当前端口，不会起第二份监听。
#[no_mangle]
pub extern "system" fn Java_com_agent2api_mobile_GatewayBridge_nativeStart(
    mut env: JNIEnv,
    _class: JClass,
    home_dir: JString,
    port: i32,
    host: JString,
) -> jstring {
    let reply = catch_unwind(AssertUnwindSafe(|| {
        let home = read_string(&mut env, &home_dir)?;
        let bind = read_string(&mut env, &host)?;
        if !(1..=65535).contains(&port) {
            return Err(format!("端口不合法: {port}"));
        }
        start_gateway(&home, port as u16, &bind)
            .map(|port| format!("{{\"ok\":true,\"port\":{port}}}"))
    }))
    .unwrap_or_else(|_| Err("网关启动时发生 panic".to_string()));

    match reply {
        Ok(json) => new_string(&mut env, &json),
        Err(error) => {
            logcat::error(&format!("启动失败：{error}"));
            new_string(&mut env, &format!("{{\"ok\":false,\"error\":{}}}", quote(&error)))
        }
    }
}

/// 停止网关。返回 `{"ok":true}`；没在跑也算成功。
#[no_mangle]
pub extern "system" fn Java_com_agent2api_mobile_GatewayBridge_nativeStop(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let reply = catch_unwind(AssertUnwindSafe(stop_gateway))
        .unwrap_or_else(|_| Err("网关停止时发生 panic".to_string()));

    match reply {
        Ok(()) => new_string(&mut env, "{\"ok\":true}"),
        Err(error) => {
            logcat::error(&format!("停止失败：{error}"));
            new_string(&mut env, &format!("{{\"ok\":false,\"error\":{}}}", quote(&error)))
        }
    }
}

/// 查询状态。返回 `{"ok":true,"running":true,"port":3065}`。
#[no_mangle]
pub extern "system" fn Java_com_agent2api_mobile_GatewayBridge_nativeStatus(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let payload = match GATEWAY.lock() {
        Ok(guard) => match guard.as_ref() {
            Some(running) => format!("{{\"ok\":true,\"running\":true,\"port\":{}}}", running.port),
            None => "{\"ok\":true,\"running\":false}".to_string(),
        },
        Err(_) => "{\"ok\":false,\"error\":\"网关状态锁已中毒\"}".to_string(),
    };
    new_string(&mut env, &payload)
}

fn start_gateway(home: &str, port: u16, bind: &str) -> Result<u16, String> {
    let mut guard = GATEWAY
        .lock()
        .map_err(|_| "网关状态锁已中毒".to_string())?;
    if let Some(running) = guard.as_ref() {
        return Ok(running.port);
    }

    let host: IpAddr = bind
        .trim()
        .parse()
        .map_err(|_| format!("监听地址不合法: {bind}"))?;

    // 见模块头：这一行必须在 bootstrap 之前。
    std::env::set_var("AGENT2API_PROXY_HOME", home);

    let state = ServerState::bootstrap(port, host).map_err(|reason| format!("网关初始化失败: {reason}"))?;

    access::set_panel_gate(true);
    access::attach_db(state.db().cloned());
    access::load_refresh_tokens();
    access::load_access_tokens();
    access::sync_env_admin_to_store();
    apply_security_gates();

    let server = start_managed(&state).map_err(|conflict| format!("网关启动失败：{}", conflict.message))?;
    let runtime = agent2api_server::build_runtime().map_err(|error| format!("创建运行时失败: {error}"))?;

    logcat::info(&format!("网关已启动：{host}:{port}，数据目录 {home}"));
    *guard = Some(Running {
        runtime,
        server,
        port,
    });
    Ok(port)
}

fn stop_gateway() -> Result<(), String> {
    let mut guard = GATEWAY
        .lock()
        .map_err(|_| "网关状态锁已中毒".to_string())?;
    let Some(running) = guard.take() else {
        return Ok(());
    };

    // 原生会话（订阅类账号的长连接）不走 ServerHandle 的协调器，先单独收。
    let native = catch_unwind(|| {
        agent2api_server::server::core::providers::claude_subscription::shutdown();
    })
    .map_err(|_| "原生会话取消发生异常".to_string());

    running
        .server
        .request_shutdown_until(Instant::now() + SHUTDOWN_TIMEOUT);
    let managed = running
        .runtime
        .block_on(async { running.server.wait_shutdown().await });

    match (native, managed) {
        (Ok(()), Ok(())) => {
            logcat::info("网关已停止");
            Ok(())
        }
        (Err(a), Err(b)) => Err(format!("{a}；{b}")),
        (Err(reason), Ok(())) | (Ok(()), Err(reason)) => Err(reason),
    }
}

/// 与 headless 形态同一套闸门（见模块头「为什么面板闸门是开的」）。
fn apply_security_gates() {
    if !config::current().active_api_keys().is_empty() {
        logging::log("[Security]", "API Key 认证已启用");
        return;
    }
    access::set_v1_fail_closed(true);
    if access::panel_auth_enabled() {
        logging::log(
            "[Security]",
            "尚未配置 API Key：登录面板后在「网关 Key」页创建第一把，/v1/* 在此之前拒绝服务",
        );
    } else {
        logging::log(
            "[Security]",
            "尚未注册管理员：请打开面板完成首次注册；/v1/* 已进入 fail-closed",
        );
    }
}

fn read_string(env: &mut JNIEnv, value: &JString) -> Result<String, String> {
    env.get_string(value)
        .map(|text| text.to_string_lossy().into_owned())
        .map_err(|error| format!("读取字符串参数失败: {error}"))
}

fn new_string(env: &mut JNIEnv, value: &str) -> jstring {
    match env.new_string(value) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// JSON 字符串转义。只处理会破坏 JSON 的三个字符，错误信息里不会出现别的。
fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push(' '),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
