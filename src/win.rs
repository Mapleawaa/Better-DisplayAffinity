//! Win32 封装：窗口枚举、显示亲和度（Display Affinity）读写、
//! 光标/前台窗口拾取、进程名查询、单实例互斥体。
//!
//! 核心思路：`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` 让窗口从
//! 所有屏幕捕获（OBS、录屏、截图）中完全消失；旧系统（Win10 2004 之前）
//! 不支持该值，自动降级为 `WDA_MONITOR`（捕获中显示黑块）。

use windows::core::{s, w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE, HWND, LPARAM,
    POINT, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, VirtualAllocEx, VirtualFreeEx,
    FILE_MAP_ALL_ACCESS, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_MAPPED_VIEW_ADDRESS,
    PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, CreateRemoteThread, GetCurrentProcessId, OpenProcess,
    QueryFullProcessImageNameW, ResetEvent, WaitForSingleObject, LPTHREAD_START_ROUTINE,
    PROCESS_CREATE_THREAD, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_WRITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowDisplayAffinity,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, SetWindowDisplayAffinity, WindowFromPoint, GA_ROOT, GWL_EXSTYLE,
    WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE, WINDOW_DISPLAY_AFFINITY, WS_EX_TOOLWINDOW,
};

/// 保护模式：从捕获中完全排除（Win10 2004+）
pub const MODE_EXCLUDE: u32 = WDA_EXCLUDEFROMCAPTURE.0;
/// 保护模式：捕获中显示黑块（旧系统降级）
pub const MODE_MONITOR: u32 = WDA_MONITOR.0;

/// 进程内只允许一个实例。
/// 返回 true 表示这是第一个实例；false 表示已有实例在运行，调用方应直接退出。
pub fn single_instance() -> bool {
    unsafe {
        let _ = CreateMutexW(None, false, w!("BetterDisplayAffinity_SingleInstance_Mutex"));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub process: String,
}

pub fn hwnd_from_isize(hwnd: isize) -> HWND {
    HWND(hwnd as *mut core::ffi::c_void)
}

pub fn isize_from_hwnd(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

pub fn window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

pub fn pid_of_hwnd(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

/// 窗口所属进程的可执行文件名（无需管理员权限）。
pub fn process_name_of(hwnd: HWND) -> String {
    let pid = pid_of_hwnd(hwnd);
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("pid:{pid}");
        };
        let mut buf = vec![0u16; 1024];
        let mut len: u32 = buf.len() as u32;
        let full = match QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
        {
            Ok(()) => {
                buf.truncate(len as usize);
                String::from_utf16_lossy(&buf)
            }
            Err(_) => String::new(),
        };
        let _ = CloseHandle(h);
        match full.rsplit(['\\', '/']).next() {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => format!("pid:{pid}"),
        }
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

/// 列表/绑定候选窗口的可用性过滤：
/// 可见、有标题、非工具窗、未被 DWM cloaked、不是本进程自己的窗口。
fn is_usable_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return false;
        }
        if is_cloaked(hwnd) {
            return false;
        }
        if pid_of_hwnd(hwnd) == GetCurrentProcessId() {
            return false;
        }
        true
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let out = &mut *(lparam.0 as *mut Vec<WindowInfo>);
    if is_usable_window(hwnd) {
        out.push(WindowInfo {
            hwnd: isize_from_hwnd(hwnd),
            title: window_title(hwnd),
            process: process_name_of(hwnd),
        });
    }
    true.into()
}

/// 桌面上所有可交互、可设置的顶层窗口（保持 Z 序，最上层在前）。
pub fn list_windows() -> Vec<WindowInfo> {
    let mut out: Vec<WindowInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

/// 光标所在点对应的根窗口（跳过自身所在进程的窗口）。
pub fn hwnd_under_cursor() -> Option<HWND> {
    unsafe {
        let mut p = POINT::default();
        if GetCursorPos(&mut p).is_err() {
            return None;
        }
        let h = WindowFromPoint(p);
        if h.is_invalid() {
            return None;
        }
        let root = GetAncestor(h, GA_ROOT);
        if root.is_invalid() {
            return None;
        }
        Some(root)
    }
}

pub fn foreground_window() -> Option<HWND> {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() {
            None
        } else {
            Some(h)
        }
    }
}

pub fn is_window_alive(hwnd: isize) -> bool {
    unsafe { IsWindow(Some(hwnd_from_isize(hwnd))).as_bool() }
}

/// 读取窗口当前的 Display Affinity（读取失败按 WDA_NONE 处理）。
pub fn get_affinity(hwnd: HWND) -> u32 {
    let mut a: u32 = 0;
    unsafe {
        if GetWindowDisplayAffinity(hwnd, &mut a).is_ok() {
            a
        } else {
            0
        }
    }
}

pub fn set_affinity(hwnd: HWND, affinity: u32) -> Result<(), windows::core::Error> {
    unsafe { SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(affinity)) }
}

/// 跨进程设置 affinity 的共享配置（与 helper/src/lib.rs 中的声明保持一致）。
#[repr(C)]
struct SharedCfg {
    magic: u32,
    hwnd: u64,
    affinity: u32,
    result: u32,
    last_err: u32,
}

const BDA_MAGIC: u32 = 0xBDA0_0001;
const BDA_WAIT_MS: u32 = 5000;

/// 注入过程持有的全部资源，Drop 时统一清理。
struct InjectRes {
    map: HANDLE,
    view: *mut SharedCfg,
    evt: HANDLE,
    process: Option<HANDLE>,
    remote_mem: Option<*mut core::ffi::c_void>,
}

impl Drop for InjectRes {
    fn drop(&mut self) {
        unsafe {
            if let Some(p) = self.process {
                if let Some(m) = self.remote_mem {
                    let _ = VirtualFreeEx(p, m, 0, MEM_RELEASE);
                }
                let _ = CloseHandle(p);
            }
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view as *mut core::ffi::c_void,
            });
            let _ = CloseHandle(self.map);
            let _ = CloseHandle(self.evt);
        }
    }
}

fn helper_dll_path() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("定位程序目录失败: {e}"))?;
    let dir = exe.parent().ok_or("定位程序目录失败")?;
    let p = dir.join("bda_helper.dll");
    if !p.exists() {
        return Err(format!("缺少辅助文件 {}", p.display()));
    }
    Ok(p)
}

/// 通过注入 bda_helper.dll 在目标进程内设置窗口 affinity。
/// 系统规定 SetWindowDisplayAffinity 只能作用于本进程的窗口（提权也无效），
/// 因此对其它进程的窗口必须由目标进程自己调用。
pub fn set_affinity_inject(hwnd: HWND, affinity: u32) -> Result<(), String> {
    let pid = pid_of_hwnd(hwnd);
    if pid == 0 {
        return Err("目标窗口已关闭".into());
    }
    // 本进程自己的窗口可直接调用
    if pid == unsafe { GetCurrentProcessId() } {
        return set_affinity(hwnd, affinity).map_err(|e| format!("设置失败: {e}"));
    }

    let dll = helper_dll_path()?;
    let mut path_w: Vec<u16> = dll.as_os_str().to_string_lossy().encode_utf16().collect();
    path_w.push(0);
    let cfg_name: Vec<u16> = format!("Local\\bda_cfg_{pid}").encode_utf16().chain([0]).collect();
    let evt_name: Vec<u16> = format!("Local\\bda_evt_{pid}").encode_utf16().chain([0]).collect();

    unsafe {
        let map = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            None,
            PAGE_READWRITE,
            0,
            64,
            PCWSTR(cfg_name.as_ptr()),
        )
        .map_err(|e| format!("创建共享配置失败: {e}"))?;
        let view_addr = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, 64);
        if view_addr.Value.is_null() {
            let err = GetLastError();
            let _ = CloseHandle(map);
            return Err(format!("映射共享配置失败 (Win32 错误码 {})", err.0));
        }
        let mut res = InjectRes {
            map,
            view: view_addr.Value as *mut SharedCfg,
            evt: HANDLE::default(),
            process: None,
            remote_mem: None,
        };

        // 写入配置
        (*res.view) = SharedCfg {
            magic: BDA_MAGIC,
            hwnd: hwnd.0 as u64,
            affinity,
            result: 0,
            last_err: 0,
        };

        res.evt = CreateEventW(None, true, false, PCWSTR(evt_name.as_ptr()))
            .map_err(|e| format!("创建完成事件失败: {e}"))?;
        let _ = ResetEvent(res.evt);

        let proc = OpenProcess(
            PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_WRITE,
            false,
            pid,
        )
        .map_err(|e| {
            format!("打开目标进程失败（可能需要以管理员身份运行本程序，或该进程受系统保护）: {e}")
        })?;
        res.process = Some(proc);

        let remote = VirtualAllocEx(
            proc,
            None,
            path_w.len() * 2,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            return Err(format!(
                "分配远程内存失败 (Win32 错误码 {})",
                GetLastError().0
            ));
        }
        res.remote_mem = Some(remote);

        WriteProcessMemory(
            proc,
            remote,
            path_w.as_ptr() as *const core::ffi::c_void,
            path_w.len() * 2,
            None,
        )
        .map_err(|e| format!("写入远程内存失败: {e}"))?;

        let k32 = GetModuleHandleW(PCWSTR(w!("kernel32.dll").as_ptr()))
            .map_err(|e| format!("定位 kernel32 失败: {e}"))?;
        let loadlib = GetProcAddress(k32, s!("LoadLibraryW")).ok_or("定位 LoadLibraryW 失败")?;
        let start: LPTHREAD_START_ROUTINE = std::mem::transmute(loadlib);

        let thread = CreateRemoteThread(proc, None, 0, start, Some(remote), 0, None)
            .map_err(|e| format!("创建远程线程失败（目标进程可能受保护）: {e}"))?;
        let _ = CloseHandle(thread);

        // 等待目标进程内的 DLL 回写结果
        if WaitForSingleObject(res.evt, BDA_WAIT_MS) != WAIT_OBJECT_0 {
            return Err("注入执行超时（目标进程无响应或未加载辅助 DLL）".into());
        }
        if (*res.view).result == 1 {
            Ok(())
        } else {
            Err(format!("目标进程内设置失败 (Win32 错误码 {})", (*res.view).last_err))
        }
    }
}

/// 开启保护：优先完全排除捕获，失败则降级为黑块模式。
/// 成功返回实际生效的模式值。
pub fn enable_protection(hwnd: HWND) -> Result<u32, String> {
    match set_affinity_inject(hwnd, MODE_EXCLUDE) {
        Ok(()) => Ok(MODE_EXCLUDE),
        Err(first) => match set_affinity_inject(hwnd, MODE_MONITOR) {
            Ok(()) => Ok(MODE_MONITOR),
            Err(_) => Err(first),
        },
    }
}

pub fn disable_protection(hwnd: HWND) -> Result<(), String> {
    set_affinity_inject(hwnd, WDA_NONE.0)
}
